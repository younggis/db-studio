// Persistent full-workspace overlay for Remote Ops (SSH/FTP) and Network
// Diagnostics so clicking either item in the topbar "更多" menu works directly
// in the live desktop shell without requiring replacement of the Phase-0 vendor
// shell. Mirrors the pattern of GisPageOverlay.tsx.
import { Suspense, lazy, useEffect, useLayoutEffect, useState } from "react";
import ReactDOM from "react-dom/client";
import { Button, Spin } from "antd";
import { ArrowLeft, Radar, TerminalSquare } from "lucide-react";
import PanelErrorBoundary from "./PanelErrorBoundary";
import { useWorkspaceStore } from "./workspace-store";

const RemoteWorkspacePage = lazy(() =>
  import("./remote/RemoteWorkspacePage").then((m) => ({ default: m.RemoteWorkspacePage })),
);
const NetDiagPage = lazy(() =>
  import("./netdiag/NetDiagPage").then((m) => ({ default: m.NetDiagPage })),
);

function Overlay({ host }: { host: HTMLElement }) {
  const page = useWorkspaceStore((s) => s.page);
  const netdiagPrefill = useWorkspaceStore((s) => s.netdiagPrefill);
  const setPage = useWorkspaceStore((s) => s.setPage);

  const [remoteMounted, setRemoteMounted] = useState(false);
  const [netdiagMounted, setNetdiagMounted] = useState(false);

  const remoteVisible = page === "remote";
  const netdiagVisible = page === "netdiag";
  const anyVisible = remoteVisible || netdiagVisible;

  if (remoteVisible && !remoteMounted) setRemoteMounted(true);
  if (netdiagVisible && !netdiagMounted) setNetdiagMounted(true);

  useLayoutEffect(() => {
    host.classList.toggle("is-visible", anyVisible);
  }, [host, anyVisible]);

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape" && (remoteVisible || netdiagVisible)) {
        // Ignore Escape when AntD modals/popups are open above the overlay
        if (document.querySelector(".ant-modal-wrap:not([style*='display: none'])")) return;
        setPage("query");
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [remoteVisible, netdiagVisible, setPage]);

  if (!remoteMounted && !netdiagMounted) return null;

  return (
    <div
      className="rn-overlay-backdrop"
      style={{
        position: "fixed",
        top: "var(--sql-workbench-top, 90px)",
        left: "var(--wb-sidebar-w, 258px)",
        right: 0,
        bottom: "var(--wb-statusbar-h, 24px)",
        zIndex: 540,
        display: anyVisible ? "flex" : "none",
        flexDirection: "column",
        background: "var(--wb-bg-app, #f4f6f2)",
        color: "var(--wb-text, #232925)",
        overflow: "hidden",
      }}
    >
      <header
        style={{
          height: 46,
          flexShrink: 0,
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          padding: "0 16px",
          background: "var(--wb-bg-toolbar, #f8faf8)",
          borderBottom: "1px solid var(--wb-border, #cfd7d1)",
          gap: 12,
        }}
      >
        <div style={{ display: "flex", alignItems: "center", gap: 10 }}>
          <div
            style={{
              width: 28,
              height: 28,
              borderRadius: 6,
              background: "var(--wb-brand-soft, #e8eff6)",
              color: "var(--wb-brand, #315e87)",
              display: "grid",
              placeItems: "center",
              flex: "none",
            }}
          >
            {remoteVisible ? <TerminalSquare size={16} /> : <Radar size={16} />}
          </div>
          <div style={{ display: "flex", flexDirection: "column", lineHeight: 1.25 }}>
            <strong style={{ fontSize: 14, fontWeight: 600 }}>
              {remoteVisible ? "远程运维 (SSH / FTP)" : "网络诊断工具箱"}
            </strong>
            <span style={{ fontSize: 11, color: "var(--wb-text-muted, #66736a)" }}>
              {remoteVisible
                ? "轻量级 SSH 终端与 SFTP / FTP(S) 文件传输"
                : "TCPing / Ping、HTTP 瀑布图、DNS / TLS / CORS、端口与 Webhook 调试"}
            </span>
          </div>
        </div>
        <Button size="small" icon={<ArrowLeft size={13} />} onClick={() => setPage("query")}>
          返回工作区
        </Button>
      </header>

      <div style={{ flex: 1, minHeight: 0, position: "relative", overflow: "hidden" }}>
        {remoteMounted && (
          <div
            style={{
              position: "absolute",
              inset: 0,
              display: remoteVisible ? "flex" : "none",
              flexDirection: "column",
              overflow: "hidden",
            }}
            aria-hidden={!remoteVisible || undefined}
          >
            <PanelErrorBoundary context="远程运维 (SSH / FTP)">
              <Suspense
                fallback={
                  <div style={{ display: "grid", placeItems: "center", height: "100%" }}>
                    <Spin size="small" />
                  </div>
                }
              >
                <RemoteWorkspacePage />
              </Suspense>
            </PanelErrorBoundary>
          </div>
        )}
        {netdiagMounted && (
          <div
            style={{
              position: "absolute",
              inset: 0,
              display: netdiagVisible ? "flex" : "none",
              flexDirection: "column",
              overflow: "auto",
            }}
            aria-hidden={!netdiagVisible || undefined}
          >
            <PanelErrorBoundary context="网络诊断工具箱">
              <Suspense
                fallback={
                  <div style={{ display: "grid", placeItems: "center", height: "100%" }}>
                    <Spin size="small" />
                  </div>
                }
              >
                <NetDiagPage prefill={netdiagPrefill} />
              </Suspense>
            </PanelErrorBoundary>
          </div>
        )}
      </div>
    </div>
  );
}

export function mountRemoteNetDiagOverlay(): void {
  const host = document.createElement("div");
  host.id = "remote-netdiag-overlay-root";
  document.body.appendChild(host);
  ReactDOM.createRoot(host).render(
    <PanelErrorBoundary context="远程运维 / 网络诊断容器">
      <Overlay host={host} />
    </PanelErrorBoundary>,
  );
}
