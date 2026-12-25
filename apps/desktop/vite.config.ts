import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import path from "node:path";
import { fileURLToPath } from "node:url";

// Phase-0 vendor React bridges removed: app now compiles cleanly against a
// single npm React 19 instance. Only the Ant Design Select/AutoComplete
// portal-free shim remains for Windows Server 2012 R2 (WebView2 109).
const workspaceRoot = path.dirname(fileURLToPath(import.meta.url));
const compat = (name: string) => path.resolve(workspaceRoot, "src", name);

export default defineConfig(({ mode }) => ({
  plugins: [react()],
  base: "./",
  server: { strictPort: true },
  resolve: {
    alias: [
      { find: /^antd$/, replacement: compat("antd-compat.ts") },
    ],
  },
  build: {
    outDir: "dist/renderer",
    emptyOutDir: true,
    ...(mode === "tauri" || process.env.DBSTUDIO_LEGACY_BUILD === "1"
      ? { target: "chrome108", cssTarget: "chrome108" }
      : {}),
  },
}));
