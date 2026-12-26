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
import { memo, useEffect, useLayoutEffect, useState } from "react";
import { createPortal } from "react-dom";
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
  const [harnessMounted, setHarnessMounted] = useState(false);
  const [harnessOpen, setHarnessOpen] = useState(false);
  if (visible && !mounted) setMounted(true);

  useEffect(() => {
    const onOpenHarness = () => {
      setHarnessMounted(true);
      setHarnessOpen(true);
    };
    const onCloseHarness = () => {
      setHarnessOpen(false);
    };
    const onHarnessOpenChanged = (event: Event) => {
      const detail = (event as CustomEvent<{ open?: boolean }>).detail;
      if (typeof detail?.open === "boolean") setHarnessOpen(detail.open);
    };
    window.addEventListener("db-studio:open-spatial-harness", onOpenHarness);
    window.addEventListener("db-studio:close-spatial-harness", onCloseHarness);
    window.addEventListener("db-studio:spatial-harness-open-changed", onHarnessOpenChanged);
    return () => {
      window.removeEventListener("db-studio:open-spatial-harness", onOpenHarness);
      window.removeEventListener("db-studio:close-spatial-harness", onCloseHarness);
      window.removeEventListener("db-studio:spatial-harness-open-changed", onHarnessOpenChanged);
    };
  }, []);

  useLayoutEffect(() => {
    host.classList.toggle("gis-overlay-mounted", mounted || harnessMounted);
    host.classList.toggle("gis-overlay-visible", visible || harnessOpen);
  }, [host, mounted, visible, harnessMounted, harnessOpen]);

  if (!mounted && !harnessMounted) return null;
  return (
    <>
      {mounted && (
        <div
          className={`gis-exchange-overlay${visible ? "" : " is-hidden"}`}
          aria-hidden={!visible || undefined}
        >
          <StableGisPage />
        </div>
      )}
      {createPortal(<GisAgentPanel active={visible || harnessOpen} initialOpen={harnessOpen} />, document.body)}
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
