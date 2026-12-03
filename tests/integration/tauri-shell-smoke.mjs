// End-to-end check of the Tauri shell.
//
// The shell has to do three things for the existing renderer to work
// unchanged:
//
//   1. load the renderer bundle,
//   2. inject the `window.dbStudio` bridge before the page's scripts run,
//   3. answer a call that travels renderer -> Rust -> Node sidecar and back.
//
// This drives the built Tauri binary over CDP, the same way the Electron
// E2E suite drives the Electron app, so the two shells can be compared on
// the same footing.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const targetDir = process.env.DBSTUDIO_TAURI_TARGET
  || path.join(process.env.LOCALAPPDATA || "C:/Users/young/AppData/Local", "temp", "dbstudio-tauri-target");
const binary = path.join(targetDir, "debug", "db-studio-desktop.exe");
const cdpPort = Number(process.env.DBSTUDIO_E2E_CDP_PORT || 9244);
const cdpBase = `http://127.0.0.1:${cdpPort}`;

if (!fs.existsSync(binary)) {
  console.error(`Tauri binary not found: ${binary}`);
  console.error("Build it with: cargo build (CARGO_TARGET_DIR pointing at the target above)");
  process.exit(2);
}

const checks = [];
function check(name, condition, detail) {
  checks.push({ name, ok: Boolean(condition), detail });
  if (!condition) throw new Error(`${name} failed${detail ? `: ${detail}` : ""}`);
}

let app;
try {
  // Free the port before starting.
  try {
    await fetch(`${cdpBase}/json/list`);
    throw new Error(`CDP port ${cdpPort} already in use`);
  } catch (error) {
    if (error instanceof Error && error.message.includes("already in use")) throw error;
  }

  app = spawn(binary, [], {
    cwd: root,
    stdio: "inherit",
    env: {
      ...process.env,
      // The Tauri webview does not open a CDP port on its own; WebView2
      // reads the debugging port from its own environment.
      WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${cdpPort}`,
    },
  });

  // Wait for the webview to expose a page target.
  let targets = [];
  const deadline = Date.now() + 60_000;
  while (Date.now() < deadline) {
    try {
      const response = await fetch(`${cdpBase}/json/list`);
      targets = await response.json();
      if (Array.isArray(targets) && targets.some((target) => target.type === "page")) break;
    } catch {
      /* not ready yet */
    }
    await new Promise((resolve) => setTimeout(resolve, 500));
  }
  check("the webview exposes a page target",
    Array.isArray(targets) && targets.some((target) => target.type === "page"),
    JSON.stringify(targets.map((target) => target.type)));

  // Playwright is a dependency of the desktop package, not the repository
  // root, so it is imported through that package's directory. A Windows
  // drive path is not a valid ES module specifier; it has to be a file URL.
  const { pathToFileURL } = await import("node:url");
  const playwrightEntry = pathToFileURL(
    path.join(root, "apps", "desktop", "node_modules", "@playwright", "test", "index.js"),
  ).href;
  const playwrightModule = await import(playwrightEntry);
  // The package is CommonJS; the named exports live on `default`.
  const chromium = playwrightModule.chromium ?? playwrightModule.default?.chromium;
  if (!chromium) throw new Error("Playwright 的 chromium 导出不可用。");
  const browser = await chromium.connectOverCDP(cdpBase);
  const context = browser.contexts()[0];
  const page = context.pages()[0] ?? await context.newPage();

  const consoleErrors = [];
  page.on("console", (message) => {
    if (message.type() === "error") consoleErrors.push(message.text());
  });
  // Collect the URLs the page failed to fetch so a failing asset can be
  // told apart from a failing IPC call.
  const failedResources = [];
  page.on("response", (response) => {
    if (response.status() >= 400) failedResources.push(`${response.status()} ${response.url()}`);
  });

  await page.waitForLoadState("domcontentloaded", { timeout: 30_000 });

  // The bridge must exist before the renderer's own scripts run.
  const bridgePresent = await page.evaluate(() => typeof window.dbStudio === "object" && window.dbStudio !== null);
  check("the dbStudio bridge is installed", bridgePresent === true);

  const namespaces = await page.evaluate(() => (window.dbStudio ? Object.keys(window.dbStudio) : []));
  check("the bridge exposes the renderer namespaces",
    ["database", "connections", "queryHistory", "ai", "gis", "files", "mongo"]
      .every((name) => namespaces.includes(name)),
    namespaces.join(","));

  // A call must travel renderer -> Rust -> sidecar and come back with the
  // sidecar's error, which proves the whole chain is connected.
  const reply = await page.evaluate(async () => {
    try {
      await window.dbStudio.database.tables("no-such-connection", "public");
      return { ok: true };
    } catch (error) {
      return { ok: false, message: String(error && error.message ? error.message : error) };
    }
  });
  check("an IPC call reaches the sidecar and returns its error",
    reply.ok === false && typeof reply.message === "string" && reply.message.length > 0,
    JSON.stringify(reply));

  // Tauri answers a command that returns an error with HTTP 500 on the
  // `ipc.localhost` pseudo-URL. The deliberate bad call above is exactly
  // that, so only a failure on a real asset counts.
  const unexpectedFailures = failedResources.filter(
    (failure) => !failure.includes("ipc.localhost/invoke_ipc"),
  );
  check("no asset failed to load", unexpectedFailures.length === 0, unexpectedFailures.join(" | "));
  const unexpectedConsoleErrors = consoleErrors.filter(
    (message) => !message.includes("500 (Internal Server Error)"),
  );
  check("no unexpected console errors were logged",
    unexpectedConsoleErrors.length === 0, unexpectedConsoleErrors.join(" | "));

  console.log(JSON.stringify({ ok: true, checks }, null, 2));
  await browser.close();
} finally {
  if (app) app.kill();
}
