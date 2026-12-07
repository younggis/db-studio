// Verifies the packaged application layout, not just the build output.
//
// The shell must serve its embedded frontend and find the bundled sidecar
// when launched from outside the workspace, as it does after installation.
// This smoke test uses the host's WebView2 runtime.
//
// This copies the release build into a scratch directory and drives it
// over CDP, the same way the desktop E2E suite drives the Electron app.
import { execFile, spawn } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { pathToFileURL } from "node:url";
import { fileURLToPath } from "node:url";
import { promisify } from "node:util";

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

// Stage each run in a fresh directory outside the workspace.
const stage = fs.mkdtempSync(path.join(os.tmpdir(), "dbstudio-tauri-layout-"));
const stagedApplication = path.join(stage, "db-studio-desktop.exe");
fs.copyFileSync(application, stagedApplication);
fs.cpSync(path.join(releaseDir, "sidecar"), path.join(stage, "sidecar"), { recursive: true });
const gdal = path.join(releaseDir, "gdal");
if (fs.existsSync(gdal)) fs.cpSync(gdal, path.join(stage, "gdal"), { recursive: true });

check("the staged layout holds the application", fs.existsSync(path.join(stage, "db-studio-desktop.exe")));
check("the staged layout holds the sidecar bundle", fs.existsSync(path.join(stage, "sidecar", "index.js")));

const cdpPort = Number(process.env.DBSTUDIO_E2E_CDP_PORT || 9253);
const cdpBase = `http://127.0.0.1:${cdpPort}`;
const powershell = path.join(process.env.SystemRoot ?? "C:/Windows", "System32", "WindowsPowerShell", "v1.0", "powershell.exe");

let app;
try {
  try {
    await fetch(`${cdpBase}/json/list`);
    throw new Error(`CDP port ${cdpPort} already in use`);
  } catch (error) {
    if (error instanceof Error && error.message.includes("already in use")) throw error;
  }

  app = spawn(stagedApplication, [], {
    cwd: stage,
    stdio: ["ignore", "pipe", "pipe"],
    env: {
      ...process.env,
      DBSTUDIO_TAURI_CONFIG_DIR: path.join(stage, "app-config"),
      DBSTUDIO_TAURI_LEGACY_CONNECTIONS: path.join(stage, "missing-legacy.enc"),
      WEBVIEW2_USER_DATA_FOLDER: path.join(stage, "webview-profile"),
      WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${cdpPort}`,
    },
  });
  let stderr = "";
  app.stderr.on("data", (chunk) => { stderr += chunk.toString(); });

  const deadline = Date.now() + 60_000;
  let found = false;
  while (Date.now() < deadline) {
    if (app.exitCode !== null) throw new Error(`Packaged app exited (${app.exitCode}): ${stderr}`);
    try {
      const targets = await (await fetch(`${cdpBase}/json/list`)).json();
      if (targets.some((target) => target.type === "page")) { found = true; break; }
    } catch { /* not ready yet */ }
    await new Promise((resolve) => setTimeout(resolve, 500));
  }
  check("the packaged application opens a window", found, stderr.slice(0, 400));

  const verifyConsole = `
    $ErrorActionPreference = 'Stop'
    $sidecar = Get-CimInstance Win32_Process -Filter ("ParentProcessId = " + [int]$env:DBSTUDIO_APP_PID) |
      Where-Object Name -eq 'node.exe' | Select-Object -First 1
    if (!$sidecar) { throw "Node sidecar process not found." }
    Add-Type -TypeDefinition @'
using System.Runtime.InteropServices;
public static class SidecarConsole {
    [DllImport("kernel32.dll", SetLastError = true)]
    public static extern bool FreeConsole();
    [DllImport("kernel32.dll", SetLastError = true)]
    public static extern bool AttachConsole(uint processId);
}
'@
    [void][SidecarConsole]::FreeConsole()
    $attached = [SidecarConsole]::AttachConsole([uint32]$sidecar.ProcessId)
    $lastError = [Runtime.InteropServices.Marshal]::GetLastWin32Error()
    if ($attached) {
      [void][SidecarConsole]::FreeConsole()
      throw "Node sidecar has a console."
    }
    if ($lastError -ne 6) { throw "Could not verify the sidecar console (Win32 error $lastError)." }
  `;
  await promisify(execFile)(powershell, ["-NoProfile", "-NonInteractive", "-EncodedCommand",
    Buffer.from(verifyConsole, "utf16le").toString("base64")], {
    windowsHide: true,
    timeout: 15_000,
    env: { ...process.env, DBSTUDIO_APP_PID: String(app.pid) },
  });
  check("the Node sidecar runs without a Windows console", true);

  const playwrightEntry = pathToFileURL(
    path.join(root, "apps", "desktop", "node_modules", "@playwright", "test", "index.js"),
  ).href;
  const playwrightModule = await import(playwrightEntry);
  const chromium = playwrightModule.chromium ?? playwrightModule.default?.chromium;
  const browser = await chromium.connectOverCDP(cdpBase);
  const page = browser.contexts()[0].pages()[0];
  const rendererErrors = [];
  page.on("pageerror", (error) => rendererErrors.push(error.stack ?? error.message));
  page.on("requestfailed", (request) => {
    const reason = request.failure()?.errorText;
    // Reloading can abort an IPC request from the previous document.
    if (reason === "net::ERR_ABORTED" && new URL(request.url()).hostname === "ipc.localhost") return;
    rendererErrors.push(`${request.url()}: ${reason}`);
  });
  await page.reload({ waitUntil: "domcontentloaded", timeout: 30_000 });

  const monaco = await page.evaluate(async () => {
    const response = await fetch("/monaco/vs/editor/editor.main.js");
    return { ok: response.ok, type: response.headers.get("content-type") };
  });
  check("the embedded Monaco script is served as JavaScript",
    monaco.ok && /javascript/.test(monaco.type ?? ""), JSON.stringify(monaco));

  try {
    await page.locator("#root .workspace-head").waitFor({ state: "visible", timeout: 15_000 });
    await page.locator(".sql-workbench textarea[aria-label='SQL 编辑器']")
      .waitFor({ state: "visible", timeout: 15_000 });
  } catch (error) {
    console.error(JSON.stringify({ rendererErrors, url: page.url(), body: (await page.locator("body").innerText()).slice(0, 500) }));
    throw error;
  }
  check("the packaged workbench and SQL editor render", true);
  check("the renderer starts without script errors", rendererErrors.length === 0, rendererErrors.join("\n"));
  await page.getByText("还没有连接", { exact: true }).waitFor({ state: "visible", timeout: 15_000 });
  check("a fresh profile store shows the empty state", true);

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
    result.initialProfiles = (await window.dbStudio.connections.list()).length;
    const id = "tauri-layout-smoke";
    result.draft = await window.dbStudio.connections.testDraft({ name: "", engine: "sqlite", path: ":memory:" });
    await window.dbStudio.connections.save({ id, name: "Tauri SQLite smoke", engine: "sqlite", path: ":memory:" });
    result.savedProfile = (await window.dbStudio.connections.list()).find((item) => item.id === id);
    const copy = await window.dbStudio.connections.duplicate(id);
    await window.dbStudio.connections.remove(copy.id);
    result.duplicateRemoved = copy.name === "Tauri SQLite smoke 副本"
      && !(await window.dbStudio.connections.list()).some((item) => item.id === copy.id);
    const query = await window.dbStudio.database.query(id, "SELECT ? AS answer", [42]);
    result.answer = query.rows[0].answer;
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
    typeof info.call === "string" && info.call.includes("连接不存在或已被删除"),
    info.call,
  );
  check("a SQLite query succeeds through the renderer bridge", info.answer === 42);
  check("a connection draft can be tested before a name is given", Boolean(info.draft?.serverVersion));
  check("a saved profile can be duplicated and removed", info.duplicateRemoved);
  check("an empty config loads and the saved profile is listed",
    info.initialProfiles === 0 && info.savedProfile?.name === "Tauri SQLite smoke");
  const profileHeader = Buffer.from("DBSTUDIO\0CONNECTIONS\0V1\0DPAPI\0");
  check("saved profiles use the DPAPI format",
    fs.readFileSync(path.join(stage, "app-config", "connections.enc"))
      .subarray(0, profileHeader.length).equals(profileHeader));
  await page.reload({ waitUntil: "domcontentloaded", timeout: 30_000 });
  await page.locator(".connection-card").filter({ hasText: "Tauri SQLite smoke" })
    .waitFor({ state: "visible", timeout: 15_000 });
  check("the saved profile appears in the connection sidebar", true);
  check("the configuration read error is absent", await page.getByText("读取连接配置失败").count() === 0);

  const history = await page.evaluate(async () => {
    const now = new Date().toISOString();
    const row = { id: "desktop-history", connectionId: "tauri-layout-smoke", connectionName: "Tauri SQLite smoke",
      engine: "sqlite", sql: "SELECT 42", outcome: "success", durationMs: 1, executedAt: now };
    await window.dbStudio.queryHistory.record(row);
    return (await window.dbStudio.queryHistory.list()).history.some((item) => item.id === row.id);
  });
  check("query history can be written and read in the packaged app", history);
  await page.locator(".sql-workbench").getByRole("button", { name: "历史", exact: true }).click();
  await page.getByRole("dialog", { name: /查询历史与收藏/ }).getByText("SELECT 42", { exact: true })
    .first().waitFor({ state: "visible", timeout: 15_000 });
  check("the history drawer displays recorded SQL", true);
  await page.keyboard.press("Escape");

  const file = path.join(stage, "tauri-vector-smoke.geojson");
  fs.writeFileSync(file, JSON.stringify({
    type: "FeatureCollection", name: "native_dialog_layer",
    features: [{ type: "Feature", properties: { label: "native picker feature" },
      geometry: { type: "Point", coordinates: [120, 31] } }],
  }), "utf8");
  await page.getByRole("button", { name: "GIS 交换", exact: true }).first().click();
  await page.evaluate(async (fixture) => {
    await window.dbStudio.files.rememberPath(fixture);
    const openVector = window.dbStudio.files.openVector;
    window.dbStudio.files.openVector = async () => {
      window.__pickerStatus = "pending";
      try {
        const file = await openVector();
        window.__pickerStatus = file ? "selected" : "canceled";
        return file;
      } catch (error) {
        window.__pickerStatus = String(error);
        throw error;
      }
    };
  }, file);
  await page.getByRole("button", { name: "选择矢量文件", exact: true }).click();
  const selectFile = fs.readFileSync(path.join(root, "tests/integration/tauri-native-dialog.ps1"), "utf8");
  try {
    await promisify(execFile)(powershell, ["-NoProfile", "-NonInteractive", "-EncodedCommand",
      Buffer.from(selectFile, "utf16le").toString("base64")], {
      windowsHide: true,
      timeout: 30_000,
      env: { ...process.env, DBSTUDIO_DIALOG_PID: String(app.pid), DBSTUDIO_DIALOG_FILE: file },
    });
  } catch (error) {
    const status = await page.evaluate(() => window.__pickerStatus);
    throw new Error(`Native picker (${status ?? "click not received"}, ${error.killed ? "timeout" : error.code}): ${error.stdout || ""}\n${error.stderr || ""}`);
  }
  await page.locator(".gx-dropzone").getByText(path.basename(file), { exact: true })
    .waitFor({ state: "visible", timeout: 15_000 });
  await page.getByText("native picker feature", { exact: true }).first()
    .waitFor({ state: "visible", timeout: 30_000 });
  check("the native GIS picker loads GeoJSON and displays its attributes", true);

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
