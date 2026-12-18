import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

const apiTarget = process.env.GIS_AGENT_API_URL || "http://127.0.0.1:4173";

export default defineConfig({
  plugins: [react()],
  server: {
    port: Number(process.env.GIS_AGENT_WEB_PORT || 5178),
    strictPort: false,
    proxy: {
      "/api": {
        target: apiTarget,
        changeOrigin: true,
      },
    },
  },
  build: {
    outDir: "dist/web",
    emptyOutDir: true,
  },
});
