// Render GIS through a portal so it participates in the workspace layout.
import { useEffect, useState } from "react";
import ReactDOM from "react-dom/client";
import { createPortal } from "react-dom";
import GisExchangePage from "./GisExchangePage";
import PanelErrorBoundary from "./PanelErrorBoundary";

function Overlay() {
  const [workspace, setWorkspace] = useState<Element | null>(null);

  useEffect(() => {
    let rafId = 0;
    const evaluate = () => {
      rafId = 0;
      const target = document.querySelector("#root .gis-workspace")?.closest(".workspace") ?? null;
      setWorkspace((current) => (current === target ? current : target));
      document.body.classList.toggle("gis-page-active", target !== null);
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
    };
  }, []);

  if (!workspace || !workspace.isConnected) return null;
  return createPortal(
    <div className="gis-exchange-overlay">
      <PanelErrorBoundary context="GIS 数据交换">
        <GisExchangePage />
      </PanelErrorBoundary>
    </div>,
    workspace,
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
