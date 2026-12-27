// One shared, frame-coalesced observer over the compiled App (#root).
//
// The overlays, the workbench bridge, the Phase 3 launcher and the SQL page
// used to install their own MutationObserver on `document.body` (subtree).
// Every keystroke in the SQL editor, every GIS progress tick and every map
// pointer move therefore woke up seven callbacks, several of which read layout
// synchronously (forced reflow) and rewrote body classes / root CSS variables
// (full-document style invalidation). On WebView2 109 with software raster
// (typical Windows Server 2012 R2 / RDP) that cascade is visible stutter.
//
// Rules enforced here:
//   * only `#root` is observed — the overlay roots live beside it, so their own
//     renders never trigger page detection;
//   * a mutation batch is processed at most once per animation frame;
//   * no layout is read in the mutation path — positions are measured by
//     ResizeObserver callbacks, where layout is already clean;
//   * body classes and root CSS variables are written only when they change.

export interface DomBatch {
  /** True when nodes were added/removed since the previous frame. */
  structural: boolean;
}

type BatchListener = (batch: DomBatch) => void;

const batchListeners = new Set<BatchListener>();
let observer: MutationObserver | null = null;
let observedRoot: Element | null = null;
let frame = 0;
let pendingStructural = false;

function observedElement(): Element {
  return document.getElementById("root") ?? document.body;
}

function flush(): void {
  frame = 0;
  const batch: DomBatch = { structural: pendingStructural };
  pendingStructural = false;
  for (const listener of Array.from(batchListeners)) {
    try {
      listener(batch);
    } catch (error) {
      console.error("[dom-watch] listener failed", error);
    }
  }
}

function scheduleFlush(): void {
  if (frame) return;
  frame = window.requestAnimationFrame(flush);
}

function onMutations(records: MutationRecord[]): void {
  if (!pendingStructural) {
    for (const record of records) {
      if (record.type === "childList") { pendingStructural = true; break; }
    }
  }
  scheduleFlush();
}

function ensureObserver(): void {
  const target = observedElement();
  if (observer && observedRoot === target) return;
  observer?.disconnect();
  observer = new MutationObserver(onMutations);
  observedRoot = target;
  observer.observe(target, {
    subtree: true,
    childList: true,
    attributes: true,
    attributeFilter: ["class", "data-connection-id"],
  });
}

/** Subscribe to coalesced mutation batches of the compiled App. */
export function subscribeRootMutations(listener: BatchListener, options: { immediate?: boolean } = {}): () => void {
  ensureObserver();
  batchListeners.add(listener);
  if (options.immediate !== false) listener({ structural: true });
  return () => {
    batchListeners.delete(listener);
    if (batchListeners.size === 0 && pageListeners.size === 0) {
      observer?.disconnect();
      observer = null;
      observedRoot = null;
      if (frame) { window.cancelAnimationFrame(frame); frame = 0; }
    }
  };
}

/** Request a batch on the next frame (e.g. after external data changed). */
export function requestDomBatch(): void {
  pendingStructural = true;
  scheduleFlush();
}

// ---------------------------------------------------------------------------
// Cached DOM writes
// ---------------------------------------------------------------------------

const rootVars = new Map<string, string>();

/** Write a CSS custom property on <html> only when its value changes. */
export function setRootVar(name: string, value: string | null): void {
  const previous = rootVars.get(name) ?? null;
  if (previous === value) return;
  const style = document.documentElement.style;
  if (value === null) {
    rootVars.delete(name);
    style.removeProperty(name);
  } else {
    rootVars.set(name, value);
    style.setProperty(name, value);
  }
}

/** Toggle a <body> class only when the state actually changes. */
export function setBodyClass(name: string, on: boolean): void {
  const list = document.body.classList;
  if (list.contains(name) !== on) list.toggle(name, on);
}

// ---------------------------------------------------------------------------
// Element position tracking without forced reflow
// ---------------------------------------------------------------------------

/**
 * Keep a CSS variable in sync with an element edge. Measurement happens in a
 * ResizeObserver callback (layout is clean there) and on window resize, never
 * in the mutation path. Returns a function that re-targets the element.
 */
export function createEdgeTracker(
  variable: string,
  edge: (rect: DOMRect) => number,
  extra: () => Element[] = () => [],
): { track(element: Element | null): void; dispose(): void } {
  let current: Element | null = null;
  let resizeFrame = 0;
  const measure = () => {
    resizeFrame = 0;
    if (!current || !current.isConnected) return;
    setRootVar(variable, `${Math.ceil(edge(current.getBoundingClientRect()))}px`);
  };
  const resize = new ResizeObserver(measure);
  const onWindowResize = () => {
    if (!resizeFrame) resizeFrame = window.requestAnimationFrame(measure);
  };
  window.addEventListener("resize", onWindowResize);
  return {
    track(element) {
      if (element === current) return;
      resize.disconnect();
      current = element;
      if (element) {
        resize.observe(element);
        for (const other of extra()) resize.observe(other);
      }
    },
    dispose() {
      resize.disconnect();
      window.removeEventListener("resize", onWindowResize);
      if (resizeFrame) window.cancelAnimationFrame(resizeFrame);
      current = null;
    },
  };
}

// ---------------------------------------------------------------------------
// Derived page state of the compiled shell
// ---------------------------------------------------------------------------

export interface WorkbenchPageState {
  /** Compiled App shows the GIS workspace. */
  gis: boolean;
  /** Mongo page marker (body class kept for compatibility). */
  mongo: boolean;
  /** Header "SQL" button is the primary (active) one. */
  sqlButtonActive: boolean;
  /** Compiled `.query-workspace` node exists. */
  queryWorkspace: boolean;
  /** SQL workbench should be fully visible. */
  showSql: boolean;
  /** SQL overlay should render only the object tree (GIS page). */
  showTreeOnly: boolean;
  header: Element | null;
  topbar: Element | null;
  sidebar: HTMLElement | null;
  connectionList: HTMLElement | null;
  selectedCardId: string | undefined;
  selectedCardName: string | undefined;
  /** `|`-joined ids of all connection cards in DOM order. */
  cardSignature: string;
  statusText: string | undefined;
}

const EMPTY_STATE: WorkbenchPageState = {
  gis: false,
  mongo: false,
  sqlButtonActive: false,
  queryWorkspace: false,
  showSql: false,
  showTreeOnly: false,
  header: null,
  topbar: null,
  sidebar: null,
  connectionList: null,
  selectedCardId: undefined,
  selectedCardName: undefined,
  cardSignature: "",
  statusText: undefined,
};

let pageState: WorkbenchPageState = EMPTY_STATE;
const pageListeners = new Set<() => void>();
let unsubscribePageBatch: (() => void) | null = null;
let headerTracker: ReturnType<typeof createEdgeTracker> | null = null;

function shallowEqual(a: WorkbenchPageState, b: WorkbenchPageState): boolean {
  for (const key of Object.keys(a) as Array<keyof WorkbenchPageState>) {
    if (a[key] !== b[key]) return false;
  }
  return true;
}

/** Pure derivation, exported for tests. */
export function computeWorkbenchPageState(root: ParentNode, body: { classList: DOMTokenList }): WorkbenchPageState {
  const header = root.querySelector(".workspace-head");
  const gis = (root.querySelector(".gis-workspace")?.closest(".workspace") ?? null) !== null;
  const queryWorkspace = root.querySelector(".query-workspace") !== null;
  const mongo = !queryWorkspace && body.classList.contains("mongo-page-active");
  let sqlButtonActive = false;
  if (header) {
    const buttons = header.querySelectorAll("button");
    for (let index = 0; index < buttons.length; index++) {
      const button = buttons[index];
      if ((button.textContent ?? "").includes("SQL")) {
        sqlButtonActive = button.className.includes("primary");
        break;
      }
    }
  }
  const otherPage = gis || mongo;
  const cards = root.querySelectorAll<HTMLElement>(".connection-card[data-connection-id]");
  const ids: string[] = [];
  let selectedCardId: string | undefined;
  let selectedCard: HTMLElement | undefined;
  for (let index = 0; index < cards.length; index++) {
    const card = cards[index];
    const id = card.dataset.connectionId ?? "";
    if (id) ids.push(id);
    if (!selectedCard && card.classList.contains("selected")) {
      selectedCard = card;
      selectedCardId = id || undefined;
    }
  }
  const selectedCardName = selectedCard?.querySelector(".connection-name b")?.textContent?.trim() || undefined;
  const statusText = (root.querySelector(".status-left")?.textContent?.trim()
    || root.querySelector(".status-ready")?.textContent?.trim()
    || undefined)?.slice(0, 80);
  return {
    gis,
    mongo,
    sqlButtonActive,
    queryWorkspace,
    showSql: !otherPage && (sqlButtonActive || queryWorkspace),
    showTreeOnly: gis && !mongo,
    header,
    topbar: root.querySelector(".topbar"),
    sidebar: root.querySelector<HTMLElement>(".shell .sidebar"),
    connectionList: root.querySelector<HTMLElement>(".shell .sidebar .connection-list"),
    selectedCardId,
    selectedCardName,
    cardSignature: ids.join("|"),
    statusText,
  };
}

function recomputePageState(): void {
  const next = computeWorkbenchPageState(observedElement(), document.body);
  // Body classes are consumed by CSS. <body> is outside #root, so these writes
  // never feed back into the observer.
  setBodyClass("gis-page-active", next.gis);
  setBodyClass("sql-wb-active", next.showSql);
  setBodyClass("sql-tree-overlay-active", next.showTreeOnly);
  headerTracker?.track(next.header);
  if (shallowEqual(pageState, next)) return;
  pageState = next;
  for (const listener of Array.from(pageListeners)) {
    try {
      listener();
    } catch (error) {
      console.error("[dom-watch] page listener failed", error);
    }
  }
}

function ensurePageState(): void {
  if (unsubscribePageBatch) return;
  headerTracker = createEdgeTracker("--sql-workbench-top", (rect) => rect.bottom);
  unsubscribePageBatch = subscribeRootMutations(recomputePageState);
}

/** Subscribe to page-state changes (useSyncExternalStore compatible). */
export function subscribeWorkbenchPage(listener: () => void): () => void {
  ensurePageState();
  pageListeners.add(listener);
  return () => {
    pageListeners.delete(listener);
    if (pageListeners.size === 0 && unsubscribePageBatch) {
      const stop = unsubscribePageBatch;
      unsubscribePageBatch = null;
      headerTracker?.dispose();
      headerTracker = null;
      setRootVar("--sql-workbench-top", null);
      stop();
    }
  };
}

export function getWorkbenchPageState(): WorkbenchPageState {
  ensurePageState();
  return pageState;
}

/** Test hook: reset module state. */
export function __resetDomWatchForTests(): void {
  observer?.disconnect();
  observer = null;
  observedRoot = null;
  batchListeners.clear();
  pageListeners.clear();
  unsubscribePageBatch = null;
  headerTracker = null;
  pageState = EMPTY_STATE;
  rootVars.clear();
  frame = 0;
  pendingStructural = false;
}
