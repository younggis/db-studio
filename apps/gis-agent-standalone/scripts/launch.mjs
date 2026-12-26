import { fileURLToPath } from "node:url";
import { join } from "node:path";
import { spawn } from "node:child_process";
import { createStandaloneGisAgentServer } from "./server.mjs";

const home = fileURLToPath(new URL("../", import.meta.url));
const env = {
  ...process.env,
  GIS_AGENT_RUNTIME_BIN: join(home, "spatial-harness.exe"),
  GIS_AGENT_WEB_EXECUTION: "1",
  DBSTUDIO_GDAL_BIN: join(home, "gdal", "bin"),
  GDAL_DATA: join(home, "gdal", "data"),
  PROJ_DATA: join(home, "gdal", "proj"),
};
const app = await createStandaloneGisAgentServer({
  env, host: "127.0.0.1", port: 0, localOnly: true, staticDir: join(home, "web"),
});
const url = app.url + "/#rust";
console.log("Spatial Harness " + url);
if (!process.argv.includes("--no-browser")) {
  spawn(join(process.env.SystemRoot, "System32", "rundll32.exe"),
    ["url.dll,FileProtocolHandler", url], { windowsHide: true, stdio: "ignore" })
    .on("error", () => console.log("Open the URL above in a browser."));
}
for (const signal of ["SIGINT", "SIGTERM"]) {
  process.once(signal, () => app.close().finally(() => process.exit(0)));
}
