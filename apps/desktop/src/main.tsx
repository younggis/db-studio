// Pure source composition root (Phase-0 vendor shell removed).
// Single real React 19 instance shared by AppSource and all workbench overlays.
import "./legacy-base.css";
import "./phase3-launcher.css";
import "./object-tree.css";
import "./design-system.css";
import "./gis-layout-fix.css";
import "./gis-page.css";
import "@db-studio/gis-agent-ui/styles.css";
import "./mongo-page.css";
import "./db-tools.css";
import "./workbench-theme.css";
import "./workbench/workbench.css";
import "./workbench/page-migrations.css";
import "./workbench/compiled-shell.css";
import "./sql-workbench.css";
import "./navicat-workbench.css";
import "./bi-panel.css";
import "./spatial-result.css";
import "./connection-form.css";
import "./safe-select.css";
import "./product-skin.css";
import "./window-menu.css";
import "./legacy-lite.css";
import "./phase1/phase1.css";

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { ConfigProvider } from "antd";
import zhCN from "antd/locale/zh_CN";
import ReactDOM from "react-dom/client";
import App from "./AppSource";
import PanelErrorBoundary from "./PanelErrorBoundary";
import { mountWindowMenu } from "./window-menu";
import { installGlobalCrashHandlers } from "./crash-guard";
import { applyLegacyLiteClass } from "./legacy-lite";

installGlobalCrashHandlers();
applyLegacyLiteClass();
mountWindowMenu();

const queryClient = new QueryClient({
  defaultOptions: {
    queries: {
      staleTime: 15_000,
      refetchOnWindowFocus: false,
      retry: 1,
    },
  },
});

const rootEl = document.getElementById("root")!;
ReactDOM.createRoot(rootEl).render(
  <QueryClientProvider client={queryClient}>
    <ConfigProvider locale={zhCN}>
      <PanelErrorBoundary context="DB Studio 工作台">
        <App />
      </PanelErrorBoundary>
    </ConfigProvider>
  </QueryClientProvider>,
);

// Mount workbench overlays cleanly on the same React instance.
void import("./Phase3Launcher").then(({ mountPhase3Launcher }) => mountPhase3Launcher());
void import("./GisPageOverlay").then(({ mountGisPageOverlay }) => mountGisPageOverlay());
void import("./RemoteNetDiagOverlay").then(({ mountRemoteNetDiagOverlay }) => mountRemoteNetDiagOverlay());
void import("./CompiledWorkbenchBridge").then(({ mountCompiledWorkbenchBridge }) => mountCompiledWorkbenchBridge());
void import("./SqlWorkbenchOverlay").then(({ mountSqlWorkbenchOverlay }) => mountSqlWorkbenchOverlay());
