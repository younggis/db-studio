// Render GIS in a persistent fixed overlay so switching between SQL Editor and
// GIS Exchange preserves in-progress imports/exports, selected files, and previews.
//
// Performance notes (Windows Server 2012 R2 / WebView2 109 / software raster):
//   * Page detection comes from the shared, frame-coalesced dom-watch store —
//     no per-overlay body observer and no layout reads in the mutation path.
//   * Once mounted, the overlay keeps its fixed box and is hidden with
//     `visibility: hidden` + `content-visibility: hidden` instead of
//     `display: none`. The browser keeps the subtree's style/layout cache, so
//     switching back to GIS does not re-layout the whole page from scratch,
//     the canvas bitmaps survive, and the scroll position is preserved.
//   * The page component is memoised and has no props, so changes elsewhere
//     never re-render it while it is hidden.
import { memo, useLayoutEffect, useState } from "react";
import ReactDOM from "react-dom/client";
import GisExchangePage from "./GisExchangePage";
import GisAgentPanel from "./GisAgentPanel";
import PanelErrorBoundary from "./PanelErrorBoundary";
import { selectGis, useWorkbenchPage } from "./dom-watch-react";

const StableGisPage = memo(function StableGisPage() {
  return (
    <PanelErrorBoundary context="GIS 数据交换">
      <GisExchangePage />
    </PanelErrorBoundary>
  );
});

function Overlay({ host }: { host: HTMLElement }) {
  const visible = useWorkbenchPage(selectGis);
  const [mounted, setMounted] = useState(false);
  if (visible && !mounted) setMounted(true);

  useLayoutEffect(() => {
    host.classList.toggle("gis-overlay-mounted", mounted);
    host.classList.toggle("gis-overlay-visible", visible);
  }, [host, mounted, visible]);

  if (!mounted) return null;
  return (
    <>
      <div
        className={`gis-exchange-overlay${visible ? "" : " is-hidden"}`}
        aria-hidden={!visible || undefined}
      >
        <StableGisPage />
      </div>
      <GisAgentPanel active={visible} />
    </>
  );
}

export function mountGisPageOverlay(): void {
  const host = document.createElement("div");
  host.id = "gis-page-overlay-root";
  document.body.appendChild(host);
  ReactDOM.createRoot(host).render(
    <PanelErrorBoundary context="GIS 页面容器">
      <Overlay host={host} />
    </PanelErrorBoundary>,
  );
}
