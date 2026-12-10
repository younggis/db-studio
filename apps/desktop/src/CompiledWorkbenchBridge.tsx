// Bridges the compiled SQL shell to the shared Workbench components.
// Only ADDs shared class names to compiled DOM nodes (never moves/replaces
// nodes), renders a real WbStatusBar, and provides draggable splitters for
// sidebar width and connection-list height.
import { useCallback, useEffect, useState } from "react";
import ReactDOM from "react-dom/client";
import { WbStatusBar } from "./workbench/Workbench";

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
  const [sqlActive, setSqlActive] = useState(false);
  const [hasSidebar, setHasSidebar] = useState(false);
  const [status, setStatus] = useState("就绪");
  const [sidebarWidth, setSidebarWidth] = useState(() =>
    readClampedNumber(SIDEBAR_WIDTH_KEY, DEFAULT_SIDEBAR_WIDTH, 180, 520),
  );
  const [connHeight, setConnHeight] = useState(() =>
    readClampedNumber(CONN_HEIGHT_KEY, DEFAULT_CONN_HEIGHT, 72, 600),
  );
  const [draggingWidth, setDraggingWidth] = useState(false);
  const [draggingConnHeight, setDraggingConnHeight] = useState(false);

  const syncLayoutMetrics = useCallback(() => {
    const sidebar = document.querySelector<HTMLElement>(".shell .sidebar");
    const connectionList = document.querySelector<HTMLElement>(".shell .sidebar .connection-list");
    if (sidebar) {
      const top = Math.ceil(sidebar.getBoundingClientRect().top);
      document.documentElement.style.setProperty("--wb-sidebar-top", `${top}px`);
    }
    if (connectionList) {
      const bottom = Math.ceil(connectionList.getBoundingClientRect().bottom);
      document.documentElement.style.setProperty("--sql-tree-top", `${bottom + 6}px`);
    }
  }, []);

  useEffect(() => {
    document.documentElement.style.setProperty("--wb-sidebar-w", `${sidebarWidth}px`);
    try { window.localStorage.setItem(SIDEBAR_WIDTH_KEY, String(sidebarWidth)); } catch { /* ignore */ }
    syncLayoutMetrics();
  }, [sidebarWidth, syncLayoutMetrics]);

  useEffect(() => {
    document.documentElement.style.setProperty("--wb-conn-list-h", `${connHeight}px`);
    try { window.localStorage.setItem(CONN_HEIGHT_KEY, String(connHeight)); } catch { /* ignore */ }
    // Measure on the next frame after the browser applies the new height.
    const raf = window.requestAnimationFrame(syncLayoutMetrics);
    return () => window.cancelAnimationFrame(raf);
  }, [connHeight, syncLayoutMetrics]);

  useEffect(() => {
    let disposed = false;
    const apply = () => {
      if (disposed) return;
      for (const [selector, sharedClass] of ADOPTIONS) {
        document.querySelectorAll(selector).forEach((element) => {
          if (!element.classList.contains(sharedClass)) element.classList.add(sharedClass);
        });
      }
      document.querySelectorAll<HTMLElement>(".connection-card[data-connection-id]").forEach((card) => {
        const engine = connectionEngines.get(card.dataset.connectionId ?? "");
        if (engine && card.dataset.engine !== engine) card.dataset.engine = engine;
      });
      const isSql = !!document.querySelector(".query-workspace");
      setSqlActive(isSql);
      setHasSidebar(!!document.querySelector(".shell .sidebar .connection-list"));
      syncLayoutMetrics();
      const state = document.querySelector(".status-left")?.textContent?.trim()
        || document.querySelector(".status-ready")?.textContent?.trim();
      if (state) setStatus(state.slice(0, 80));
    };

    let connectionEngines = new Map<string, string>();
    const refreshConnectionEngines = async () => {
      try {
        const items = await window.dbStudio.connections.list();
        if (disposed) return;
        connectionEngines = new Map(items.map((item) => [item.id, String(item.engine).toLowerCase()]));
        apply();
      } catch { /* Keep generic database icons available if profile listing fails. */ }
    };

    apply();
    // `apply` walks the whole document and reads a layout box, so running it
    // synchronously for every class mutation makes a busy page (large object
    // tree, animated popups) stutter. Coalesce a mutation batch into one frame.
    let scheduled = false;
    const schedule = () => {
      if (disposed || scheduled) return;
      scheduled = true;
      requestAnimationFrame(() => {
        scheduled = false;
        apply();
      });
    };
    const observer = new MutationObserver(schedule);
    observer.observe(document.body, { subtree: true, childList: true, attributes: true, attributeFilter: ["class"] });
    window.addEventListener("resize", schedule);
    void refreshConnectionEngines();
    window.addEventListener("db-studio:profiles-changed", refreshConnectionEngines);
    return () => {
      disposed = true;
      observer.disconnect();
      window.removeEventListener("resize", schedule);
      window.removeEventListener("db-studio:profiles-changed", refreshConnectionEngines);
    };
  }, [syncLayoutMetrics]);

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
