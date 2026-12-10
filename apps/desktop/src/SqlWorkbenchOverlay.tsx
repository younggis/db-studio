// Mounts the source-ized SQL workspace over the compiled .query-workspace.
// Only hides the compiled node (never moves/injects into React's tree), so the
// compiled App keeps its state and all E2E selectors on the new page are ours.
import { useEffect, useState } from "react";
import ReactDOM from "react-dom/client";
import SqlWorkbenchPage from "./SqlWorkbenchPage";
import PanelErrorBoundary from "./PanelErrorBoundary";

function Overlay() {
  const [active, setActive] = useState(false);

  useEffect(() => {
    let disposed = false;
    let header: Element | null = null;
    const measure = () => {
      if (!header) return;
      const top = Math.ceil(header.getBoundingClientRect().bottom);
      document.documentElement.style.setProperty("--sql-workbench-top", `${top}px`);
    };
    const resize = new ResizeObserver(measure);
    const evaluate = () => {
      if (disposed) return;
      const nextHeader = document.querySelector("#root .workspace-head");
      if (nextHeader !== header) {
        resize.disconnect();
        header = nextHeader;
        if (header) resize.observe(header);
      }
      measure();
      const isGisActive = document.body.classList.contains("gis-page-active");
      const isMongoActive = document.body.classList.contains("mongo-page-active");
      const otherPage = isGisActive || isMongoActive;
      const sqlButton = Array.from(header?.querySelectorAll("button") ?? [])
        .find((b) => (b.textContent ?? "").includes("SQL"));
      const isSqlActive = !!sqlButton && sqlButton.className.includes("primary");
      const shouldShowSql = !otherPage && isSqlActive;
      const shouldShowTreeOnly = isGisActive && !isMongoActive;
      setActive(shouldShowSql || shouldShowTreeOnly);
      document.body.classList.toggle("sql-wb-active", shouldShowSql);
      document.body.classList.toggle("sql-tree-overlay-active", shouldShowTreeOnly);
    };
    evaluate();
    const observer = new MutationObserver(evaluate);
    observer.observe(document.body, { subtree: true, childList: true, attributes: true, attributeFilter: ["class"] });
    return () => {
      disposed = true;
      observer.disconnect();
      resize.disconnect();
      document.documentElement.style.removeProperty("--sql-workbench-top");
    };
  }, []);

  if (!active) return null;
  return (
    <PanelErrorBoundary context="SQL 工作台">
      <SqlWorkbenchPage />
    </PanelErrorBoundary>
  );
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
