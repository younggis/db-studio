// Verifies the packaged application layout, not just the build output.
//
// The bundle puts three things next to the executable: the application
// itself, the sidecar bundle and the WebView2 runtime. The shell finds
// the sidecar relative to its own directory, so the layout has to work
// when the application is started from a directory that holds nothing
// else — the way it is after an installation.
//
// This copies the release build into a scratch directory and drives it
// over CDP, the same way the desktop E2E suite drives the Electron app.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { pathToFileURL } from "node:url";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const targetDir = process.env.DBSTUDIO_TAURI_TARGET
  || path.join(process.env.LOCALAPPDATA || os.tmpdir(), "temp", "dbstudio-tauri-target");
const releaseDir = path.join(targetDir, "release");

const checks = [];
function check(name, condition, detail) {
  checks.push({ name, ok: Boolean(condition), detail });
  if (!condition) throw new Error(`${name} failed${detail ? `: ${detail}` : ""}`);
}

const application = path.join(releaseDir, "db-studio-desktop.exe");
if (!fs.existsSync(application)) {
  console.error(`release build not found: ${application}`);
  console.error("Build it with: npx tauri build --config src-tauri/tauri.conf.json --no-bundle");
  process.exit(2);
}

// Stage the layout the way an installation produces it. The scratch
// directory is inside the repository's cache so the path is known and the
// cleanup below cannot reach anything else.
const stage = path.join(root, ".cache", "tauri-layout-check");
fs.rmSync(stage, { recursive: true, force: true });
fs.mkdirSync(stage, { recursive: true });
fs.copyFileSync(application, path.join(stage, "db-studio-desktop.exe"));
fs.cpSync(path.join(releaseDir, "sidecar"), path.join(stage, "sidecar"), { recursive: true });

check("the staged layout holds the application", fs.existsSync(path.join(stage, "db-studio-desktop.exe")));
check("the staged layout holds the sidecar bundle", fs.existsSync(path.join(stage, "sidecar", "index.js")));

const cdpPort = Number(process.env.DBSTUDIO_E2E_CDP_PORT || 9253);
const cdpBase = `http://127.0.0.1:${cdpPort}`;

let app;
try {
  try {
    await fetch(`${cdpBase}/json/list`);
    throw new Error(`CDP port ${cdpPort} already in use`);
  } catch (error) {
    if (error instanceof Error && error.message.includes("already in use")) throw error;
  }

  app = spawn(application, [], {
    cwd: stage,
    stdio: ["ignore", "pipe", "pipe"],
    env: {
      ...process.env,
      WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${cdpPort}`,
    },
  });
  let stderr = "";
  app.stderr.on("data", (chunk) => { stderr += chunk.toString(); });

  const deadline = Date.now() + 60_000;
  let found = false;
  while (Date.now() < deadline) {
    try {
      const targets = await (await fetch(`${cdpBase}/json/list`)).json();
      if (targets.some((target) => target.type === "page")) { found = true; break; }
    } catch { /* not ready yet */ }
    await new Promise((resolve) => setTimeout(resolve, 500));
  }
  check("the packaged application opens a window", found, stderr.slice(0, 400));

  const playwrightEntry = pathToFileURL(
    path.join(root, "apps", "desktop", "node_modules", "@playwright", "test", "index.js"),
  ).href;
  const playwrightModule = await import(playwrightEntry);
  const chromium = playwrightModule.chromium ?? playwrightModule.default?.chromium;
  const browser = await chromium.connectOverCDP(cdpBase);
  const page = browser.contexts()[0].pages()[0];
  await page.waitForLoadState("domcontentloaded", { timeout: 30_000 });

  const info = await page.evaluate(async () => {
    const result = {
      title: document.title,
      hasBridge: typeof window.dbStudio === "object" && window.dbStudio !== null,
      namespaces: window.dbStudio ? Object.keys(window.dbStudio) : [],
    };
    try {
      await window.dbStudio.database.tables("no-such-connection", "public");
      result.call = "resolved";
    } catch (error) {
      // The sidecar answers with its own message, which proves the whole
      // chain works: renderer -> shell -> sidecar.
      result.call = String(error && error.message ? error.message : error);
    }
    return result;
  });

  check("the packaged renderer loads", info.title === "DB Studio", info.title);
  check("the bridge is installed in the packaged build", info.hasBridge === true);
  check(
    "the bridge exposes the renderer namespaces",
    ["database", "connections", "queryHistory", "ai", "gis", "files", "mongo"]
      .every((name) => info.namespaces.includes(name)),
    info.namespaces.join(","),
  );
  check(
    "the packaged sidecar answers through the bridge",
    typeof info.call === "string" && info.call.includes("no-such-connection"),
    info.call,
  );

  console.log(JSON.stringify({ ok: true, checks }, null, 2));
  await browser.close();
} finally {
  if (app) {
    // The application has to release the files it is running from before
    // the scratch directory can be removed.
    const exited = new Promise((resolve) => app.once("exit", resolve));
    app.kill();
    await Promise.race([exited, new Promise((resolve) => setTimeout(resolve, 5_000))]);
  }
  try {
    fs.rmSync(stage, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 });
  } catch {
    // A leftover scratch directory is not worth failing the run over.
  }
}
