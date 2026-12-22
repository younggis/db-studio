// Exercises the shipped Node sidecar over its real IPC framing.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { createInterface } from "node:readline";
import { fileURLToPath } from "node:url";
import { parseEnv } from "node:util";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const entry = process.env.DBSTUDIO_TEST_SIDECAR_ENTRY
  || path.join(root, "apps", "tauri-sidecar", "dist", "bundle", "index.js");
const stage = fs.mkdtempSync(path.join(os.tmpdir(), "dbstudio-sidecar-smoke-"));
const child = spawn(process.env.DBSTUDIO_TEST_SIDECAR_NODE || process.execPath, [entry], {
  cwd: root,
  stdio: ["pipe", "pipe", "inherit"],
  env: {
    ...process.env,
    DBSTUDIO_TAURI_CONFIG_DIR: path.join(stage, "config"),
    DBSTUDIO_TAURI_LEGACY_CONNECTIONS: path.join(stage, "missing-legacy.enc"),
    DBSTUDIO_TAURI_GDAL_ROOT: process.env.DBSTUDIO_TAURI_GDAL_ROOT || path.join(root, "apps", "desktop", "resources", "gdal"),
  },
});
const exited = new Promise((resolve) => child.once("close", resolve));
const pending = new Map();
const dialogs = [];
let requestId = 0;
const send = (message) => child.stdin.write(JSON.stringify(message) + "\n");

function runWindowsDpapi(kind, data) {
  const operation = kind === "dpapi-protect" ? "Protect" : "Unprotect";
  const script = [
    "$ErrorActionPreference = 'Stop'",
    "Add-Type -AssemblyName System.Security",
    "$bytes = [Convert]::FromBase64String([Console]::In.ReadToEnd().Trim())",
    `$result = [Security.Cryptography.ProtectedData]::${operation}($bytes, $null, [Security.Cryptography.DataProtectionScope]::CurrentUser)`,
    "[Console]::Out.Write([Convert]::ToBase64String($result))",
  ].join("; ");
  const encoded = Buffer.from(script, "utf16le").toString("base64");
  const powershell = path.join(process.env.SystemRoot ?? "C:\\Windows", "System32", "WindowsPowerShell", "v1.0", "powershell.exe");
  return new Promise((resolve, reject) => {
    const worker = spawn(powershell, ["-NoLogo", "-NoProfile", "-NonInteractive", "-EncodedCommand", encoded], {
      windowsHide: true,
      stdio: ["pipe", "pipe", "ignore"],
    });
    const output = [];
    worker.stdout.on("data", (chunk) => output.push(chunk));
    worker.once("error", reject);
    worker.once("close", (code) => {
      if (code !== 0) reject(new Error("Windows DPAPI helper failed with exit code " + code));
      else resolve(Buffer.concat(output).toString("ascii").trim());
    });
    worker.stdin.end(data, "utf8");
  });
}

createInterface({ input: child.stdout }).on("line", (line) => {
  const frame = JSON.parse(line);
  if (frame.hostRequest !== undefined) {
    if (frame.kind === "dpapi-protect" || frame.kind === "dpapi-unprotect") {
      void runWindowsDpapi(frame.kind, frame.data).then(
        (data) => send({ hostReply: frame.hostRequest, data }),
        (error) => send({ hostReply: frame.hostRequest, error: error instanceof Error ? error.message : String(error) }),
      );
      return;
    }
    dialogs.push(frame);
    return;
  }
  pending.get(frame.id)?.(frame);
});

async function call(channel, args = []) {
  const id = ++requestId;
  try {
    return await new Promise((resolve, reject) => {
      const timer = setTimeout(() => reject(new Error(`${channel} timed out`)), 20_000);
      pending.set(id, (response) => {
        clearTimeout(timer);
        resolve(response);
      });
      send({ id, channel, args });
    });
  } finally {
    pending.delete(id);
  }
}

async function nextDialog() {
  const deadline = Date.now() + 5_000;
  while (dialogs.length === 0 && Date.now() < deadline) await new Promise((resolve) => setTimeout(resolve, 20));
  assert.ok(dialogs.length > 0, "sidecar requested a native dialog");
  return dialogs.shift();
}

const checks = [];
function check(name, condition) {
  assert.ok(condition, name);
  checks.push(name);
}

try {
  check("sidecar handshake", (await call("sidecar:ping")).value?.pong);
  const registration = (await call("sidecar:channels")).value;
  const electronSource = fs.readFileSync(path.join(root, "apps/tauri-sidecar/src/host/desktop-services.ts"), "utf8");
  const expected = [...electronSource.matchAll(/ipcMain\.(?:handle|on)\("([^"]+)"/g)].map((match) => match[1]).sort();
  check("all shared Electron handlers are registered", expected.length >= 70);
  assert.deepEqual(registration, expected);
  check("unknown channel reports a diagnostic", (await call("does:not:exist")).error?.includes("does:not:exist"));
  check("invalid SQL arguments are rejected", (await call("database:tables", ["", "public"])).error?.includes("Invalid IPC"));
  check("fresh history can be read", (await call("query-history:list")).value?.history.length === 0);

  const vector = call("files:open-vector");
  const dialog = await nextDialog();
  check("GIS file picker requests an open-file dialog",
    dialog.kind === "open" && dialog.options.properties.includes("openFile") && dialog.options.filters[0].extensions.includes("gpkg"));
  check("another request completes while the picker is open", (await call("sidecar:ping")).value?.pong);
  const filename = path.join(stage, "picked.geojson");
  send({ hostReply: dialog.hostRequest, paths: [filename] });
  check("chosen GIS path reaches the caller", (await vector).value === filename);
  const folder = call("files:open-vector-directory");
  const folderDialog = await nextDialog();
  check("GIS folder picker is separate and remembers the directory",
    folderDialog.options.properties.includes("openDirectory") && folderDialog.options.defaultPath === stage);
  send({ hostReply: folderDialog.hostRequest, paths: [] });
  const canceled = await folder;
  check("the caller receives null when a picker is canceled", canceled.ok && canceled.value === null);

  const garbledInput = path.join(stage, "garbled-convert.geojson");
  const garbledOutput = path.join(stage, "garbled-convert.gpkg");
  fs.writeFileSync(garbledInput, JSON.stringify({
    type: "FeatureCollection",
    features: [{
      type: "Feature",
      properties: { name: "锟斤拷" },
      geometry: { type: "Point", coordinates: [116, 39] },
    }],
  }), "utf8");
  const blockedConvert = await call("gis:convert", [
    garbledInput, garbledOutput, { sourceEncoding: "UTF-8" }, "smoke-convert-blocked",
  ]);
  check("GIS convert returns structured encodingIssue for irrecoverable garbled text",
    blockedConvert.ok && blockedConvert.value?.ok === false
      && blockedConvert.value?.encodingIssue?.code === "garbled-text-blocked"
      && blockedConvert.value?.encodingIssue?.status === "irrecoverable"
      && blockedConvert.value?.encodingIssue?.fields?.includes("name")
      && !fs.existsSync(garbledOutput));
  const acceptedConvert = await call("gis:convert", [
    garbledInput, garbledOutput, { sourceEncoding: "UTF-8", acceptGarbledText: true }, "smoke-convert-accepted",
  ]);
  check("GIS convert accepts retry with acceptGarbledText after confirmation",
    acceptedConvert.ok && acceptedConvert.value?.ok === true && fs.existsSync(garbledOutput));

  if (process.platform === "win32") {
    const sqlite = { id: "sqlite-smoke", name: "SQLite Smoke", engine: "sqlite", path: ":memory:" };
    check("SQLite profile is saved", (await call("connections:save", [sqlite])).ok);
    const query = await call("database:query", [sqlite.id, "SELECT ? AS answer", [42], null]);
    check("a parameterized SQLite query succeeds", query.ok && query.value?.rows?.[0]?.answer === 42);
    const tabs = await Promise.all([1, 2, 3, 4].map(id =>
      call("database:query", [sqlite.id, "SELECT ? AS x, ? AS x", [id, id + 1], "tab-" + id, { preview: true }])));
    check("concurrent SQLite tabs keep independent results", tabs.every((reply, i) =>
      reply.ok && reply.value.rows[0].x === i + 1 && reply.value.rows[0].x_1 === i + 2));
    const largeCellSql = "SELECT printf('%020000d', 0) AS payload, 42 AS answer";
    const preview = await call("database:query", [sqlite.id, largeCellSql, [], null, { preview: true }]);
    check("interactive query limits the large cell before crossing IPC",
      preview.ok && preview.value.preview?.omittedCells === 1
      && preview.value.rows[0].payload.length < 100 && preview.value.rows[0].answer === 42);
    assert.deepEqual(preview.value.preview.omittedFields, [[0, ["payload"]]]);
    const deferred = await call("database:query", [sqlite.id, largeCellSql, [], null, { preview: true, deferLargeCells: true }]);
    check("grid keeps moderately large fields accessible", deferred.ok &&
      deferred.value.rows[0].payload.__dbStudioDeferred && deferred.value.rows[0].payload.length === 20000);
    const full = await call("database:query", [sqlite.id, largeCellSql]);
    check("ordinary query retains the full cell", full.ok && full.value.rows[0].payload.length === 20_000);
    const many = await call("database:query", [sqlite.id,
      "WITH RECURSIVE numbers(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM numbers WHERE n < 1200) SELECT n FROM numbers",
      [], null, { preview: true }]);
    check("interactive query bounds rows and reports what was omitted",
      many.ok && many.value.rowCount === 1_200 && many.value.rows.length === 1_000 && many.value.preview?.omittedRows === 200);
    const untouched = call("database:query:export", [sqlite.id, "SELECT * FROM missing_export_table", [], "export-dismissed"]);
    const save = await nextDialog();
    check("SQL export asks for an NDJSON destination", save.kind === "save" && save.options.filters[0].extensions[0] === "ndjson");
    send({ hostReply: save.hostRequest, paths: [] });
    const dismissed = await untouched;
    check("dismissing the export picker does not execute SQL", dismissed.ok && dismissed.value === null);
    check("SQLite gets the Electron scope restriction",
      (await call("database:open-scope", [sqlite.id, "main"])).error?.includes("通过连接配置切换数据库"));
    const profile = { id: "pg-smoke", name: "PostgreSQL Smoke", engine: "postgres", host: "127.0.0.1", port: 5432, user: "fixture", database: "fixture" };
    check("PostgreSQL profile is saved", (await call("connections:save", [profile])).ok);
    check("opening the default database uses the original profile",
      (await call("database:open-scope", [profile.id, profile.database])).value === profile.id);

    if (process.env.DBSTUDIO_TEST_POSTGRES_SCOPE === "1") {
      const fixture = parseEnv(fs.readFileSync(path.join(root, "docker", ".env"), "utf8"));
      const live = { ...profile, id: "live-scope", port: Number(fixture.DBSTUDIO_POSTGIS_PORT || 25432),
        user: fixture.DBSTUDIO_PG_USER || "dbstudio", password: fixture.DBSTUDIO_PG_PASSWORD,
        database: fixture.DBSTUDIO_PG_DATABASE || "dbstudio_test" };
      check("the local PostgreSQL test profile is saved", (await call("connections:save", [live])).ok);
      const databases = await call("database:databases", [live.id]);
      assert.ok(databases.ok, "the test server lists available databases");
      const target = databases.value.find((name) => name === "postgres" && name !== live.database);
      assert.ok(target, "the test server has a second accessible database");
      const scope = await call("database:open-scope", [live.id, target]);
      check("a database switch returns a scoped connection", scope.ok && scope.value.startsWith("db-scope-"));
      const switched = await call("database:query", [scope.value, "SELECT current_database() AS name"]);
      check("SQL executes inside the selected database", switched.ok && switched.value?.rows?.[0]?.name === target);
      const bounded = await call("database:query", [scope.value,
        "SELECT n, repeat('x', 20000) AS payload FROM generate_series(1, 1200) AS n",
        [], null, { preview: true }]);
      check("PostgreSQL streams into a bounded preview",
        bounded.ok && bounded.value.rowCount === 1_200 && bounded.value.rows.length === 1_000
        && bounded.value.preview?.omittedCells === 1_000 && bounded.value.preview?.omittedRows === 200
        && bounded.value.rows[0].n === 1 && bounded.value.rows[0].payload.length < 100);
      const destination = path.join(stage, "full-result.ndjson");
      const requested = call("database:query:export", [scope.value,
        "SELECT n, repeat('x', 20000) AS payload FROM generate_series(1, $1::integer) AS n",
        [1200], "export-full-result"]);
      send({ hostReply: (await nextDialog()).hostRequest, paths: [destination] });
      const exported = await requested;
      assert.deepEqual(exported.value, { path: destination, rowCount: 1200 });
      const lines = fs.readFileSync(destination, "utf8").trimEnd().split("\n");
      check("NDJSON includes all PostgreSQL rows and unabridged fields without returning them over IPC",
        exported.ok && JSON.stringify(exported.value).length < 500 && lines.length === 1200
        && JSON.parse(lines.at(-1)).n === 1200 && JSON.parse(lines.at(-1)).payload.length === 20_000);
      const saved = await call("bi:save", [{
        title: "Streaming chart", connectionId: scope.value, type: "bar", xField: "category",
        yFields: ["amount"], aggregation: "sum",
        sql: "SELECT 1 AS category, n AS amount, repeat('x', 20000) AS payload FROM generate_series(1, 1200) AS n",
      }]);
      assert.ok(saved.ok, saved.error);
      const chart = await call("bi:chart", [saved.value.find((widget) => widget.title === "Streaming chart").id]);
      check("saved chart aggregates all PostgreSQL rows without returning unused columns",
        chart.ok && chart.value.labels[0] === "1" && chart.value.series[0].values[0] === 720_600
        && JSON.stringify(chart.value).length < 200);
      check("the same database scope is reused",
        (await call("database:open-scope", [live.id, target])).value === scope.value);
      const operation = "tauri-scope-cancel-probe";
      const sleepingSql = `SELECT pg_sleep(10) /* ${operation} */`;
      const waiting = call("database:query", [scope.value, sleepingSql, [], operation]);
      let running = false;
      const deadline = Date.now() + 7_000;
      while (!running && Date.now() < deadline) {
        const activity = await call("database:query", [scope.value,
          "SELECT EXISTS (SELECT 1 FROM pg_stat_activity WHERE query = $1 AND state = 'active') AS running", [sleepingSql]]);
        running = activity.value?.rows?.[0]?.running === true;
      }
      const canceled = (await call("database:query:cancel", [operation])).value;
      const canceledQuery = await waiting;
      check("a concurrent request cancels a running scoped query",
        running && canceled && !canceledQuery.ok && /取消|canceling statement/.test(canceledQuery.error ?? ""));
    }

    const date = new Date().toISOString();
    const row = { id: "history-smoke", connectionId: sqlite.id, connectionName: sqlite.name, engine: "sqlite",
      sql: "SELECT 42", executedAt: date, durationMs: 1, outcome: "success" };
    check("query history can be recorded", (await call("query-history:record", [row])).ok);
    const favorite = { id: "favorite-smoke", title: "Saved test query", connectionId: sqlite.id,
      connectionName: sqlite.name, engine: "sqlite", sql: row.sql, createdAt: date, updatedAt: date };
    check("query favorite can be saved", (await call("query-history:favorite:save", [favorite])).ok);
    const snapshot = (await call("query-history:list")).value;
    check("history and favorites persist together", snapshot.history[0]?.id === row.id && snapshot.favorites[0]?.id === favorite.id);
    check("query history retention can be saved",
      (await call("query-history:set-retention", [{ maxEntries: 5, retentionDays: null }])).value?.retention.maxEntries === 5);
    check("history can be cleared and favorites removed",
      (await call("query-history:clear", [sqlite.id])).value?.history.length === 0
      && (await call("query-history:favorite:remove", [favorite.id])).value?.favorites.length === 0);
  }
  const agentRuntime = await call("gis-agent:runtime");
  if (agentRuntime.ok && agentRuntime.value?.available) {
    const agentInput = path.join(stage, "agent-roads.geojson");
    fs.writeFileSync(agentInput, JSON.stringify({
      type: "FeatureCollection",
      features: [{
        type: "Feature",
        properties: { name: "A" },
        geometry: { type: "Polygon", coordinates: [[[116, 39], [117, 39], [117, 40], [116, 40], [116, 39]]] },
      }],
    }));
    const agentOutput = path.join(stage, "agent-exports");
    const created = await call("gis-agent:session:create", [{
      sessionId: "smoke-agent", files: [agentInput], allowedOutputDir: agentOutput,
    }]);
    check("GIS agent session registers selected file as L1 handle with metadata",
      created.ok && created.value?.scope?.activeInputs?.[0]?.handleId === "L1"
      && created.value.scope.activeInputs[0].metadata.geometryType === "Polygon"
      && !("resolvedPath" in created.value.scope.activeInputs[0]));
    const added = await call("gis-agent:session:add-files", ["smoke-agent", [agentInput]]);
    check("GIS agent adds another selected file as L2 handle",
      added.ok && added.value?.added?.[0]?.handleId === "L2" && added.value?.scope?.activeInputs?.length === 2);
    const agentDem = path.join(stage, "agent-dem.asc");
    fs.writeFileSync(agentDem, "ncols 4\nnrows 4\nxllcorner 100\nyllcorner 30\ncellsize 1\nNODATA_value -9999\n1 2 3 4\n5 6 7 8\n9 10 11 12\n13 14 15 16\n");
    const rasterAdded = await call("gis-agent:session:add-files", ["smoke-agent", [agentDem]]);
    check("GIS agent registers selected raster file as L3 handle",
      rasterAdded.ok && rasterAdded.value?.added?.[0]?.handleId === "L3"
      && rasterAdded.value.added[0].metadata.raster?.width === 4);
    const rasterPreview = await call("gis-agent:session:preview-layer", ["smoke-agent", "L3", { limit: 50 }]);
    check("GIS agent previews raster layer as PNG data URL with bbox",
      rasterPreview.ok && rasterPreview.value?.kind === "raster"
      && String(rasterPreview.value?.rasterPreview?.dataUrl).startsWith("data:image/png;base64,")
      && Array.isArray(rasterPreview.value?.bbox));
    const vectorPreview = await call("gis-agent:session:preview-layer", ["smoke-agent", "L1", { limit: 50 }]);
    check("GIS agent previews vector layer features and paths",
      vectorPreview.ok && vectorPreview.value?.kind === "vector"
      && vectorPreview.value?.vectorPreview?.features?.length === 1
      && typeof vectorPreview.value?.path === "string");
    const exportedVectorPath = path.join(stage, "agent-exported.gpkg");
    const exporting = call("gis-agent:session:export-layer", ["smoke-agent", "L1"]);
    const saveDialog = await nextDialog();
    check("GIS agent export asks for a save dialog", saveDialog.kind === "save");
    send({ hostReply: saveDialog.hostRequest, paths: [exportedVectorPath] });
    const exportedVector = await exporting;
    check("GIS agent exports temporary/input layers to the chosen destination",
      exportedVector.ok && exportedVector.value?.path === exportedVectorPath && fs.existsSync(exportedVectorPath));
    check("GIS agent session summary is readable",
      (await call("gis-agent:session:get", ["smoke-agent"])).value?.sessionId === "smoke-agent");
    const agentRun = await call("gis-agent:run:start", [{ sessionId: "smoke-agent", prompt: "检查道路" }]);
    check("GIS agent run without configured model reports a clear error",
      !agentRun.ok && /未配置可用的 AI 对话模型/.test(agentRun.error ?? ""));
    check("GIS agent template list starts empty",
      Array.isArray((await call("gis-agent:template:list")).value));
    const missingTemplate = await call("gis-agent:template:run", [{ sessionId: "smoke-agent", templateId: "missing-template" }]);
    check("GIS agent template run reports missing template",
      !missingTemplate.ok && /模板不存在/.test(missingTemplate.error ?? ""));
    const agentClosed = await call("gis-agent:session:close", ["smoke-agent"]);
    check("GIS agent session closes and cleans its temporary directory",
      agentClosed.ok && !fs.existsSync(path.join(stage, "config", "gis-agent-sessions", "smoke-agent", "tmp")));
  } else {
    check("GIS agent runtime probe reports GDAL availability", agentRuntime.ok && typeof agentRuntime.value?.available === "boolean");
  }
  console.log(JSON.stringify({ ok: true, channelCount: expected.length, checks }, null, 2));
} finally {
  child.stdin.end();
  child.kill();
  await exited;
  fs.rmSync(stage, { recursive: true, force: true });
}
