import assert from "node:assert/strict";
import { randomBytes } from "node:crypto";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { PostgresAdapter } from "../../packages/database/dist/index.js";
import { GdalService } from "../../packages/gis/dist/index.js";
import { BuiltinTsAgentEngine, createSessionScope } from "../../packages/gis-agent/dist/index.js";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const envPath = path.join(root, "docker", ".env");
function parseEnvFile(file) {
  if (!existsSync(file)) return {};
  return Object.fromEntries(readFileSync(file, "utf8").split(/\r?\n/)
    .map((line) => line.match(/^\s*([^#=]+)=(.*)$/)).filter(Boolean)
    .map((match) => [match[1].trim(), match[2].trim().replace(/^(["'])(.*)\1$/, "$2")]));
}
const dockerEnv = parseEnvFile(envPath);
const gdalBin = process.env.DBSTUDIO_GDAL_BIN || path.join(root, "apps", "desktop", "resources", "gdal", "bin");
const env = {
  ...process.env,
  DBSTUDIO_GDAL_BIN: gdalBin,
  GDAL_DATA: process.env.GDAL_DATA || path.join(root, "apps", "desktop", "resources", "gdal", "data"),
  PROJ_DATA: process.env.PROJ_DATA || path.join(root, "apps", "desktop", "resources", "gdal", "proj"),
};
env.PROJ_LIB ||= env.PROJ_DATA;
assert.ok(existsSync(path.join(gdalBin, "ogrinfo.exe")), "Bundled GDAL/OGR binaries are required.");
const database = dockerEnv.DBSTUDIO_PG_DATABASE;
const user = dockerEnv.DBSTUDIO_PG_USER;
const password = dockerEnv.DBSTUDIO_PG_PASSWORD;
const port = Number(dockerEnv.DBSTUDIO_POSTGIS_PORT || 25432);
assert.ok(database && user && password, "Configure the authorized project PostGIS service in docker/.env.");

const connection = { host: "127.0.0.1", port, database, user, password };
const gdal = new GdalService(env);
const runId = `${Date.now().toString(36)}_${randomBytes(3).toString("hex")}`;
const table = `dbstudio_tmp_pushdown_${runId}`;
const outputDir = path.join(root, ".cache", `postgis-pushdown-smoke-${runId}`);
mkdirSync(outputDir, { recursive: true });
const tempDirectory = mkdtempSync(path.join(os.tmpdir(), "dbstudio-postgis-pushdown-"));
const admin = new PostgresAdapter({ host: connection.host, port: connection.port, database: connection.database, user: connection.user, password: connection.password, connectionTimeoutMillis: 8_000 });

async function postgisHandle(handleId, connectionId, schema, tableName) {
  const layer = await gdal.inspectPostgresTable(`${schema}.${tableName}`, connection);
  const extent = layer.extent;
  return {
    handleId,
    kind: "postgis_table",
    displayName: `${schema}.${tableName}`,
    connectionId,
    schema,
    tableName,
    layerName: layer.name,
    metadata: {
      driver: "PostgreSQL",
      geometryType: layer.geometryType ?? "Unknown",
      featureCount: layer.featureCount ?? 0,
      crsCode: layer.crs,
      crsUnit: layer.crs === "EPSG:4326" ? "degree" : "meter",
      bbox: extent ? [extent.minX, extent.minY, extent.maxX, extent.maxY] : null,
      geometryColumn: layer.geometryFields?.[0]?.name ?? "geom",
      fields: layer.fields.map((field) => ({ name: field.name, type: field.type, ...(field.width !== undefined ? { width: field.width } : {}) })),
    },
  };
}

const scope = createSessionScope({
  sessionId: `postgis-pushdown-${runId}`,
  allowedOutputDir: outputDir,
  sessionTempDir: tempDirectory,
  authorizedConnections: { "pg-live": { mode: "read_write", allowedSchemas: ["public"] } },
});
scope.activeInputs.set("L1", await postgisHandle("L1", "pg-live", "public", "sample_polygons"));
scope.activeInputs.set("L2", await postgisHandle("L2", "pg-live", "public", "sample_points"));

const events = [];
let turn = 0;
const modelClient = async () => {
  turn += 1;
  if (turn === 1) {
    return {
      content: "PostGIS pushdown clip, stats and filter",
      toolCalls: [
        { id: "c1", type: "function", function: { name: "gis_clip", arguments: JSON.stringify({ inputHandle: "L2", maskHandle: "L1" }) } },
        { id: "c2", type: "function", function: { name: "gis_group_stats", arguments: JSON.stringify({ sourceHandle: "L1", groupByFields: ["NAME"], metrics: [{ op: "count", alias: "cnt" }] }) } },
        { id: "c3", type: "function", function: { name: "gis_spatial_filter", arguments: JSON.stringify({ targetHandle: "L2", predicateHandle: "L1", predicate: "intersects" }) } },
      ],
    };
  }
  if (turn === 2) {
    return {
      content: "PostGIS temp table output",
      toolCalls: [{ id: "c4", type: "function", function: { name: "gis_clip", arguments: JSON.stringify({ inputHandle: "L2", maskHandle: "L1", outputMode: "temp_table", outputTable: table }) } }],
    };
  }
  return { content: "done", toolCalls: [] };
};
let primaryError;
const summary = { operations: [], tempTableRows: null, sqlLogCount: 0, secretLeaked: false };
try {
  const engine = new BuiltinTsAgentEngine({
    env,
    modelClient,
    resolveConnection: async (id) => id === "pg-live" ? connection : undefined,
    createPostgisExecutor: async () => {
      const adapter = new PostgresAdapter({ host: connection.host, port: connection.port, database: connection.database, user: connection.user, password: connection.password, connectionTimeoutMillis: 8_000 });
      return {
        async query(sql, options) {
          const result = await adapter.query(sql, [], { signal: options?.signal });
          return { columns: result.columns, rows: result.rows, rowCount: result.rowCount };
        },
        async close() { await adapter.close(); },
      };
    },
  });
  engine.onEvent((event) => {
    events.push(event);
    if (event.type === "checkpoint_requested") {
      void engine.resolveCheckpoint(event.runId, event.checkpointId, { checkpointId: event.checkpointId, decision: "approved" });
    }
  });
  const { runId: agentRunId } = await engine.startRun({
    sessionId: scope.sessionId,
    userPrompt: "PostGIS 原生下推分析",
    scopeSnapshot: {
      sessionId: scope.sessionId, createdAt: scope.createdAt,
      activeInputs: [...scope.activeInputs.values()].map((handle) => ({ handleId: handle.handleId, kind: handle.kind, displayName: handle.displayName, metadata: handle.metadata })),
      tempLayers: [], allowedOutputDir: scope.allowedOutputDir, sessionTempDir: scope.sessionTempDir,
      authorizedConnections: scope.authorizedConnections, allowOverwrite: false, autoApproveTempSteps: true,
    },
    scope,
    autoApproveTempSteps: true,
  });
  await engine.waitForRun(agentRunId);
  const snapshot = engine.getRunSnapshot(agentRunId);
  assert.equal(snapshot.status, "completed", "PostGIS pushdown run must complete.");
  assert.equal(snapshot.plan.length, 4);
  assert.ok(snapshot.plan.every((step) => step.status === "completed"), "All pushed-down plan steps must complete.");
  const clipStep = snapshot.plan[0];
  const filterStep = snapshot.plan[2];
  const tempStep = snapshot.plan[3];
  assert.ok(clipStep.outputHandle && existsSync(scope.tempLayers.get(clipStep.outputHandle).resolvedPath));
  assert.ok(filterStep.outputHandle && existsSync(scope.tempLayers.get(filterStep.outputHandle).resolvedPath));
  assert.equal(tempStep.risk, "L3");
  assert.equal(clipStep.args.outputMode, undefined);
  const count = await admin.query(`SELECT COUNT(*)::int AS count, COUNT(DISTINCT ST_SRID(geom))::int AS srids FROM public."${table}"`);
  summary.tempTableRows = count.rows[0]?.count;
  summary.tempTableSrids = count.rows[0]?.srids;
  assert.ok(Number(count.rows[0]?.count) > 0, "Pushed-down temp table must contain features.");
  assert.equal(Number(count.rows[0]?.srids), 1);
  summary.operations = snapshot.plan.map((step) => ({ toolName: step.toolName, status: step.status, risk: step.risk, outputHandle: step.outputHandle, summary: step.summary }));
  summary.sqlLogCount = events.filter((event) => event.type === "log_chunk" && event.source === "sql").length;
  assert.ok(summary.sqlLogCount >= 5, "Pushed-down SQL must be visible in the sanitized log stream.");
  summary.secretLeaked = JSON.stringify({ events, snapshot }).includes(password);
  assert.equal(summary.secretLeaked, false, "Database credentials must not leak into events or snapshots.");
  assert.ok(events.some((event) => event.type === "tool_result" && /PostGIS 下推/.test(event.summary)));
  assert.ok(events.some((event) => event.type === "checkpoint_requested" && event.kind === "risk_confirmation"));
  await engine.abortRun(agentRunId).catch(() => undefined);
} catch (error) {
  primaryError = error;
} finally {
  try { await admin.query(`DROP TABLE IF EXISTS public."${table}"`); } catch { /* cleanup best effort */ }
  await admin.close().catch(() => undefined);
  rmSync(tempDirectory, { recursive: true, force: true });
  rmSync(outputDir, { recursive: true, force: true });
}
if (primaryError) {
  console.error(primaryError);
  process.exitCode = 1;
} else {
  console.log(JSON.stringify({ ok: true, runId, port, ...summary }, null, 2));
}
