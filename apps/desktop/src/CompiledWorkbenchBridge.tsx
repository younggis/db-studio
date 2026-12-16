// Bridges the compiled SQL shell to the shared Workbench components.
// Only ADDs shared class names to compiled DOM nodes (never moves/replaces
// nodes), renders a real WbStatusBar, and provides draggable splitters for
// sidebar width and connection-list height.
import { useEffect, useRef, useState } from "react";
import ReactDOM from "react-dom/client";
import { WbStatusBar } from "./workbench/Workbench";
import { createEdgeTracker, setRootVar, subscribeRootMutations, type WorkbenchPageState } from "./dom-watch";
import { selectHasSidebar, selectQueryWorkspace, selectStatusText, useWorkbenchPage } from "./dom-watch-react";

const selectSidebar = (state: WorkbenchPageState) => state.sidebar;
const selectConnectionList = (state: WorkbenchPageState) => state.connectionList;

const ADOPTIONS: Array<[string, string]> = [
  [".statusbar", "wb-statusbar"],
  [".query-table", "wb-table"],
  [".query-workspace", "wb-app"],
  [".document-tab", "wb-tab-container"],
  [".panel-toolbar .ant-btn", "wb-tool-btn"],
  [".results-toolbar .ant-btn", "wb-tool-btn"],
  [".head-actions .ant-btn", "wb-tool-btn"],
];

const SIDEBAR_WIDTH_KEY = "db-studio:sidebar-width";
const CONN_HEIGHT_KEY = "db-studio:conn-list-height";
const DEFAULT_SIDEBAR_WIDTH = 258;
const DEFAULT_CONN_HEIGHT = 220;

function readClampedNumber(key: string, fallback: number, min: number, max: number): number {
  try {
    const raw = window.localStorage.getItem(key);
    const value = raw === null ? NaN : Number(raw);
    return Number.isFinite(value) ? Math.min(max, Math.max(min, Math.round(value))) : fallback;
  } catch {
    return fallback;
  }
}

function Bridge() {
  const sqlActive = useWorkbenchPage(selectQueryWorkspace);
  const hasSidebar = useWorkbenchPage(selectHasSidebar);
  const status = useWorkbenchPage(selectStatusText) ?? "就绪";
  const sidebarEl = useWorkbenchPage(selectSidebar);
  const connectionListEl = useWorkbenchPage(selectConnectionList);
  const [sidebarWidth, setSidebarWidth] = useState(() =>
    readClampedNumber(SIDEBAR_WIDTH_KEY, DEFAULT_SIDEBAR_WIDTH, 180, 520),
  );
  const [connHeight, setConnHeight] = useState(() =>
    readClampedNumber(CONN_HEIGHT_KEY, DEFAULT_CONN_HEIGHT, 72, 600),
  );
  const [draggingWidth, setDraggingWidth] = useState(false);
  const [draggingConnHeight, setDraggingConnHeight] = useState(false);

  // Edge positions are measured by ResizeObserver (layout already clean) and
  // window resize — never in the mutation path, so no forced reflow.
  const sidebarElRef = useRef<HTMLElement | null>(null);
  const trackersRef = useRef<{
    sidebar: ReturnType<typeof createEdgeTracker>;
    connectionList: ReturnType<typeof createEdgeTracker>;
  } | null>(null);
  useEffect(() => {
    const trackers = {
      sidebar: createEdgeTracker("--wb-sidebar-top", (rect) => rect.top),
      // The list's bottom also moves when the sidebar around it resizes.
      connectionList: createEdgeTracker(
        "--sql-tree-top",
        (rect) => rect.bottom + 6,
        () => (sidebarElRef.current ? [sidebarElRef.current] : []),
      ),
    };
    trackersRef.current = trackers;
    return () => {
      trackers.sidebar.dispose();
      trackers.connectionList.dispose();
      trackersRef.current = null;
    };
  }, []);
  useEffect(() => {
    sidebarElRef.current = sidebarEl;
    const trackers = trackersRef.current;
    if (!trackers) return;
    trackers.sidebar.track(sidebarEl);
    trackers.connectionList.track(null);
    trackers.connectionList.track(connectionListEl);
  }, [sidebarEl, connectionListEl]);

  useEffect(() => {
    setRootVar("--wb-sidebar-w", `${sidebarWidth}px`);
  }, [sidebarWidth]);
  useEffect(() => {
    setRootVar("--wb-conn-list-h", `${connHeight}px`);
  }, [connHeight]);
  // Persist only when a drag ends (localStorage is synchronous I/O; writing it
  // on every pointermove adds jank to the drag itself).
  useEffect(() => {
    if (draggingWidth) return;
    try { window.localStorage.setItem(SIDEBAR_WIDTH_KEY, String(sidebarWidth)); } catch { /* ignore */ }
  }, [sidebarWidth, draggingWidth]);
  useEffect(() => {
    if (draggingConnHeight) return;
    try { window.localStorage.setItem(CONN_HEIGHT_KEY, String(connHeight)); } catch { /* ignore */ }
  }, [connHeight, draggingConnHeight]);

  useEffect(() => {
    let disposed = false;
    let connectionEngines = new Map<string, string>();
    const root = document.getElementById("root") ?? document.body;
    const apply = () => {
      if (disposed) return;
      for (const [selector, sharedClass] of ADOPTIONS) {
        root.querySelectorAll(selector).forEach((element) => {
          if (!element.classList.contains(sharedClass)) element.classList.add(sharedClass);
        });
      }
      if (connectionEngines.size === 0) return;
      root.querySelectorAll<HTMLElement>(".connection-card[data-connection-id]").forEach((card) => {
        const engine = connectionEngines.get(card.dataset.connectionId ?? "");
        if (engine && card.dataset.engine !== engine) card.dataset.engine = engine;
      });
    };
    const refreshConnectionEngines = async () => {
      try {
        const items = await window.dbStudio.connections.list();
        if (disposed) return;
        connectionEngines = new Map(items.map((item) => [item.id, String(item.engine).toLowerCase()]));
        apply();
      } catch { /* Keep generic database icons available if profile listing fails. */ }
    };

    // One shared, frame-coalesced observer over #root (see dom-watch.ts).
    const unsubscribe = subscribeRootMutations(apply);
    void refreshConnectionEngines();
    window.addEventListener("db-studio:profiles-changed", refreshConnectionEngines);
    return () => {
      disposed = true;
      unsubscribe();
      window.removeEventListener("db-studio:profiles-changed", refreshConnectionEngines);
    };
  }, []);

  const startWidthDrag = (event: React.PointerEvent<HTMLDivElement>) => {
    event.preventDefault();
    event.currentTarget.setPointerCapture?.(event.pointerId);
    const startX = event.clientX;
    const startWidth = sidebarWidth;
    setDraggingWidth(true);
    document.body.style.cursor = "col-resize";
    const onMove = (moveEvent: PointerEvent) => {
      const maxWidth = Math.min(520, Math.max(260, Math.floor(window.innerWidth * 0.45)));
      setSidebarWidth(Math.min(maxWidth, Math.max(180, Math.round(startWidth + (moveEvent.clientX - startX)))));
    };
    const onUp = () => {
      setDraggingWidth(false);
      if (document.body.style.cursor === "col-resize") document.body.style.cursor = "";
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onUp);
      window.removeEventListener("pointercancel", onUp);
      window.removeEventListener("blur", onUp);
    };
    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onUp);
    window.addEventListener("pointercancel", onUp);
    window.addEventListener("blur", onUp);
  };

  const startConnHeightDrag = (event: React.PointerEvent<HTMLDivElement>) => {
    event.preventDefault();
    event.currentTarget.setPointerCapture?.(event.pointerId);
    const startY = event.clientY;
    const startHeight = connHeight;
    setDraggingConnHeight(true);
    document.body.style.cursor = "row-resize";
    const onMove = (moveEvent: PointerEvent) => {
      const maxHeight = Math.max(120, window.innerHeight - 240);
      setConnHeight(Math.min(maxHeight, Math.max(72, Math.round(startHeight + (moveEvent.clientY - startY)))));
    };
    const onUp = () => {
      setDraggingConnHeight(false);
      if (document.body.style.cursor === "row-resize") document.body.style.cursor = "";
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onUp);
      window.removeEventListener("pointercancel", onUp);
      window.removeEventListener("blur", onUp);
    };
    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onUp);
    window.addEventListener("pointercancel", onUp);
    window.addEventListener("blur", onUp);
  };

  return (
    <>
      {hasSidebar && (
        <>
          <div
            className={`wb-conn-splitter${draggingConnHeight ? " is-dragging" : ""}`}
            role="separator"
            aria-label="调整连接列表与对象浏览器高度"
            aria-orientation="horizontal"
            title="上下拖动调整连接列表高度，双击恢复默认"
            onPointerDown={startConnHeightDrag}
            onDoubleClick={() => setConnHeight(DEFAULT_CONN_HEIGHT)}
          >
            <span />
          </div>
          <div
            className={`wb-sidebar-width-splitter${draggingWidth ? " is-dragging" : ""}`}
            role="separator"
            aria-label="调整左侧边栏宽度"
            aria-orientation="vertical"
            title="左右拖动调整侧边栏宽度，双击恢复默认"
            onPointerDown={startWidthDrag}
            onDoubleClick={() => setSidebarWidth(DEFAULT_SIDEBAR_WIDTH)}
          />
        </>
      )}
      {sqlActive && <div className="compiled-wb-statusbar"><WbStatusBar left={status} right="SQL 编辑器" /></div>}
    </>
  );
}

export function mountCompiledWorkbenchBridge(): void {
  const host = document.createElement("div");
  host.id = "compiled-wb-bridge-root";
  document.body.appendChild(host);
  ReactDOM.createRoot(host).render(<Bridge />);
}
