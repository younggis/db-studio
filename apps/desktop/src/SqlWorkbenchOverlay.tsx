// Mounts the source-ized SQL workspace over the compiled .query-workspace.
// Only hides the compiled node (never moves/injects into React's tree), so the
// compiled App keeps its state and all E2E selectors on the new page are ours.
//
// Page detection, the `sql-wb-active` / `sql-tree-overlay-active` body classes
// and the `--sql-workbench-top` variable are maintained by the shared
// dom-watch store: one frame-coalesced observer over #root, layout measured
// only by ResizeObserver, DOM writes only on change.
import { memo } from "react";
import ReactDOM from "react-dom/client";
import SqlWorkbenchPage from "./SqlWorkbenchPage";
import PanelErrorBoundary from "./PanelErrorBoundary";
import { useWorkbenchPage } from "./dom-watch-react";
import type { WorkbenchPageState } from "./dom-watch";

const selectActive = (state: WorkbenchPageState) => state.showSql || state.showTreeOnly;

const StableSqlPage = memo(function StableSqlPage() {
  return (
    <PanelErrorBoundary context="SQL 工作台">
      <SqlWorkbenchPage />
    </PanelErrorBoundary>
  );
});

function Overlay() {
  const active = useWorkbenchPage(selectActive);
  if (!active) return null;
  return <StableSqlPage />;
}

export function mountSqlWorkbenchOverlay(): void {
  const host = document.createElement("div");
  host.id = "sql-wb-overlay-root";
  document.body.appendChild(host);
  ReactDOM.createRoot(host).render(
    <PanelErrorBoundary context="SQL 工作台容器">
      <Overlay />
    </PanelErrorBoundary>,
  );
}
