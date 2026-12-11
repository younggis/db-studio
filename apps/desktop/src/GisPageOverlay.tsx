// Render GIS in a persistent fixed overlay so switching between SQL Editor and
// GIS Exchange preserves in-progress imports/exports, selected files, and previews.
import { useEffect, useState } from "react";
import ReactDOM from "react-dom/client";
import GisExchangePage from "./GisExchangePage";
import PanelErrorBoundary from "./PanelErrorBoundary";

function Overlay() {
  const [visible, setVisible] = useState(false);
  const [mounted, setMounted] = useState(false);

  useEffect(() => {
    let rafId = 0;
    let header: Element | null = null;
    const measureHeader = () => {
      if (!header) return;
      const top = Math.ceil(header.getBoundingClientRect().bottom);
      document.documentElement.style.setProperty("--sql-workbench-top", `${top}px`);
    };
    const resize = new ResizeObserver(measureHeader);
    const evaluate = () => {
      rafId = 0;
      const nextHeader = document.querySelector("#root .workspace-head");
      if (nextHeader !== header) {
        resize.disconnect();
        header = nextHeader;
        if (header) resize.observe(header);
      }
      measureHeader();
      const target = document.querySelector("#root .gis-workspace")?.closest(".workspace") ?? null;
      const isVisible = target !== null;
      setVisible((current) => (current === isVisible ? current : isVisible));
      if (isVisible) setMounted(true);
      document.body.classList.toggle("gis-page-active", isVisible);
    };
    const schedule = () => {
      if (rafId) return;
      rafId = window.requestAnimationFrame(evaluate);
    };
    evaluate();
    const observer = new MutationObserver(schedule);
    observer.observe(document.body, { subtree: true, childList: true, attributes: true, attributeFilter: ["class"] });
    return () => {
      if (rafId) window.cancelAnimationFrame(rafId);
      observer.disconnect();
      resize.disconnect();
    };
  }, []);

  if (!mounted) return null;
  return (
    <div
      className="gis-exchange-overlay"
      style={{ display: visible ? "block" : "none" }}
      aria-hidden={!visible || undefined}
    >
      <PanelErrorBoundary context="GIS 数据交换">
        <GisExchangePage />
      </PanelErrorBoundary>
    </div>
  );
}

export function mountGisPageOverlay(): void {
  const host = document.createElement("div");
  host.id = "gis-page-overlay-root";
  document.body.appendChild(host);
  ReactDOM.createRoot(host).render(
    <PanelErrorBoundary context="GIS 页面容器">
      <Overlay />
    </PanelErrorBoundary>,
  );
}
