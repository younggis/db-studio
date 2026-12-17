import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { afterAll, describe, expect, it, vi } from "vitest";
import {
  GdalService,
  PostgisPushdownError,
  SpatialAnalysisService,
  type GdalPostgresConnection,
  type PostgisQueryExecutor,
} from "@db-studio/gis";
import {
  BuiltinTsAgentEngine,
  ScopeGuard,
  buildScopeSummary,
  createGisToolRegistry,
  createSessionScope,
  type AgentRunEvent,
  type DatasetHandle,
  type DatasetHandleId,
  type GisToolRuntime,
  type SessionScope,
} from "./index.js";
import type { AgentModelClient } from "./engine.js";

const fixtureGdalBin = path.resolve(
  path.dirname(fileURLToPath(import.meta.url)),
  "../../../../apps/desktop/resources/gdal/bin",
);
const gdalBin = process.env.DBSTUDIO_GDAL_BIN || (existsSync(path.join(fixtureGdalBin, "ogr2ogr.exe")) ? fixtureGdalBin : "");
const gdalAvailable = Boolean(gdalBin && existsSync(gdalBin));
const env = { ...process.env, DBSTUDIO_GDAL_BIN: gdalBin, PATH: `${gdalBin}${path.delimiter}${process.env.PATH ?? ""}` };

const root = mkdtempSync(path.join(os.tmpdir(), "dbstudio-ai-postgis-pushdown-"));
afterAll(() => rmSync(root, { recursive: true, force: true }));

const polygonGeoJson = JSON.stringify({
  type: "Polygon",
  coordinates: [[[500000, 4000000], [510000, 4000000], [510000, 4010000], [500000, 4010000], [500000, 4000000]]],
});

function postgisHandle(
  handleId: DatasetHandleId,
  connectionId: string,
  tableName: string,
  overrides: Partial<DatasetHandle> = {},
  meta: Partial<DatasetHandle["metadata"]> = {},
): DatasetHandle {
  return {
    handleId,
    kind: "postgis_table",
    displayName: `gis.${tableName}`,
    layerName: tableName,
    connectionId,
    schema: "gis",
    tableName,
    metadata: {
      driver: "PostgreSQL",
      geometryType: "Polygon",
      featureCount: 100,
      crsCode: "EPSG:4547",
      crsUnit: "meter",
      bbox: [500000, 4000000, 510000, 4010000],
      geometryColumn: "geom",
      fields: [
        { name: "name", type: "String" },
        { name: "kind", type: "String" },
        { name: "lanes", type: "Integer" },
      ],
      ...meta,
    },
    ...overrides,
  };
}

function makeScope(handles: DatasetHandle[], authorizedConnections: SessionScope["authorizedConnections"]): SessionScope {
  return createSessionScope({
    sessionId: "postgis-session",
    activeInputs: handles,
    allowedOutputDir: path.join(root, "exports"),
    sessionTempDir: path.join(root, "temp"),
    authorizedConnections,
  });
}

const secretConnection: GdalPostgresConnection = {
  host: "db.internal",
  port: 5432,
  database: "gisdb",
  user: "gis_agent",
  password: "super-secret-pg-password",
};

interface FakeExecutorHandle {
  factory: ReturnType<typeof vi.fn>;
  calls: string[];
  closed: () => boolean;
}

function fakeExecutor(handler: (sql: string) => { columns: string[]; rows: Array<Record<string, unknown>> } = () => ({
  columns: ["name", "kind", "__dbstudio_geojson", "__dbstudio_srid"],
  rows: [{ name: "A", kind: "primary", __dbstudio_geojson: polygonGeoJson, __dbstudio_srid: 4547 }],
})): FakeExecutorHandle {
  const calls: string[] = [];
  let closed = false;
  const factory = vi.fn(async (connection: GdalPostgresConnection) => {
    expect(connection).toEqual(secretConnection);
    const executor: PostgisQueryExecutor = {
      async query(sql) {
        calls.push(sql);
        const result = handler(sql);
        return { ...result, rowCount: result.rows.length };
      },
      async close() { closed = true; },
    };
    return executor;
  });
  return { factory, calls, closed: () => closed };
}

describe.skipIf(!gdalAvailable)("PostGIS pushdown through GisToolRegistry", () => {
  it("routes all-PostGIS clip handles through the credential-bound executor and logs sanitized SQL", async () => {
    const scope = makeScope(
      [postgisHandle("L1", "pg-ro", "roads"), postgisHandle("L2", "pg-ro", "districts")],
      { "pg-ro": { mode: "read_only", allowedSchemas: ["gis"] } },
    );
    const executor = fakeExecutor();
    const resolveSpy = vi.fn(async () => secretConnection);
    const logs: string[] = [];
    const gdal = new GdalService(env);
    const analysis = new SpatialAnalysisService({ gdal, onLog: (entry) => logs.push(`${entry.source}:${entry.level}:${entry.text}`), tempRoot: scope.sessionTempDir });
    const ctx: GisToolRuntime = {
      scope,
      guard: new ScopeGuard(scope),
      gdal,
      analysis,
      resolveConnection: resolveSpy,
      createPostgisExecutor: executor.factory,
    };
    const registry = createGisToolRegistry();
    const outcome = await registry.execute("gis_clip", { inputHandle: "L1", maskHandle: "L2" }, ctx);
    expect(outcome.outputHandle).toBe("T1");
    expect(resolveSpy).toHaveBeenCalledWith("pg-ro");
    expect(executor.factory).toHaveBeenCalledTimes(1);
    expect(executor.closed()).toBe(true);
    expect(executor.calls).toHaveLength(1);
    expect(executor.calls[0]).toContain('"gis"."roads"');
    expect(executor.calls[0]).toContain('"gis"."districts"');
    expect(executor.calls[0]).toContain("ST_Intersection");
    expect(executor.calls[0]).toContain("ST_AsGeoJSON");
    expect(outcome.data).toMatchObject({ pushdown: true, operation: "clip", outputHandle: "T1", featureCount: 1 });
    expect(JSON.stringify(outcome)).not.toContain("super-secret-pg-password");
    expect(logs.some((line) => line.startsWith("sql:") && line.includes("ST_Intersection"))).toBe(true);
    expect(logs.some((line) => line.includes("[PostgreSQL/PostGIS]"))).toBe(true);
    expect(logs.join("\n")).not.toContain("super-secret-pg-password");
    const temp = scope.tempLayers.get("T1");
    expect(temp?.kind).toBe("temp_layer");
    expect(temp?.resolvedPath && existsSync(temp.resolvedPath)).toBe(true);
    expect(temp?.metadata.crsCode).toBe("EPSG:4547");
    expect(temp?.metadata.featureCount).toBe(1);
  }, 90_000);

  it("enforces connection write authorization for temp_table output and compiles CREATE TABLE AS", async () => {
    const readOnlyScope = makeScope(
      [postgisHandle("L1", "pg-ro", "roads")],
      { "pg-ro": { mode: "read_only", allowedSchemas: ["gis"] } },
    );
    const deniedExecutor = fakeExecutor();
    const baseCtx = (scope: SessionScope): GisToolRuntime => ({
      scope,
      guard: new ScopeGuard(scope),
      gdal: new GdalService(env),
      analysis: new SpatialAnalysisService({ env, tempRoot: scope.sessionTempDir }),
      resolveConnection: async () => secretConnection,
      createPostgisExecutor: deniedExecutor.factory,
    });
    const registry = createGisToolRegistry();
    expect(registry.get("gis_buffer")?.riskForArgs?.({ outputMode: "temp_table" })).toBe("L3");
    expect(registry.get("gis_buffer")?.riskForArgs?.({})).toBe("L2");
    await expect(registry.execute("gis_buffer", {
      sourceHandle: "L1",
      distanceMeters: 1000,
      outputMode: "temp_table",
      outputTable: "roads_buf",
    }, baseCtx(readOnlyScope))).rejects.toMatchObject({ code: "CONNECTION_READ_ONLY" });
    expect(deniedExecutor.factory).not.toHaveBeenCalled();

    const writeScope = makeScope(
      [postgisHandle("L1", "pg-rw", "roads")],
      { "pg-rw": { mode: "read_write", allowedSchemas: ["gis"] } },
    );
    const executor = fakeExecutor(() => ({ columns: [], rows: [] }));
    const ctx = baseCtx(writeScope);
    ctx.createPostgisExecutor = executor.factory;
    const outcome = await registry.execute("gis_buffer", {
      sourceHandle: "L1",
      distanceMeters: 1000,
      outputMode: "temp_table",
      outputTable: "roads_buf",
    }, ctx);
    expect(executor.factory).toHaveBeenCalledTimes(1);
    expect(executor.calls).toHaveLength(1);
    expect(executor.calls[0]).toMatch(/^CREATE TABLE "gis"\."roads_buf" AS SELECT /);
    expect(executor.calls[0]).toContain('ST_Buffer(s."geom", 1000, 8)');
    expect(outcome.outputHandle).toBeUndefined();
    expect(outcome.data).toMatchObject({
      pushdown: true,
      operation: "buffer",
      tempTable: { schema: "gis", table: "roads_buf" },
    });
    expect(executor.closed()).toBe(true);
  }, 60_000);

  it("pushes group_stats down to PostGIS and writes the CSV export", async () => {
    const scope = makeScope(
      [postgisHandle("L1", "pg-ro", "roads")],
      { "pg-ro": { mode: "read_only", allowedSchemas: ["gis"] } },
    );
    const executor = fakeExecutor(() => ({
      columns: ["kind", "cnt"],
      rows: [{ kind: "primary", cnt: 12 }, { kind: "secondary", cnt: 5 }],
    }));
    const ctx: GisToolRuntime = {
      scope,
      guard: new ScopeGuard(scope),
      gdal: new GdalService(env),
      analysis: new SpatialAnalysisService({ env, tempRoot: scope.sessionTempDir }),
      resolveConnection: async () => secretConnection,
      createPostgisExecutor: executor.factory,
    };
    const registry = createGisToolRegistry();
    const outcome = await registry.execute("gis_group_stats", {
      sourceHandle: "L1",
      groupByFields: ["kind"],
      metrics: [{ op: "count", alias: "cnt" }],
      outputCsvFilename: "postgis-stats.csv",
    }, ctx);
    expect(executor.calls[0]).toContain('SELECT "kind", COUNT(*) AS "cnt"');
    expect(executor.calls[0]).toContain('GROUP BY "kind"');
    expect(executor.calls[0]).not.toContain("ST_AsGeoJSON");
    expect(outcome.data).toMatchObject({
      pushdown: true,
      operation: "group_stats",
      rowCount: 2,
      exportedFile: "postgis-stats.csv",
    });
    const csvPath = path.join(scope.allowedOutputDir, "postgis-stats.csv");
    expect(existsSync(csvPath)).toBe(true);
    expect(readFileSync(csvPath, "utf8")).toContain("primary,12");
    expect(executor.closed()).toBe(true);
  }, 60_000);

  it("supports spatial join pushdown and rejects mixed/schema/connection mismatches before execution", async () => {
    const scope = makeScope(
      [
        postgisHandle("L1", "pg-ro", "roads"),
        postgisHandle("L2", "pg-ro", "districts", {}, {
          fields: [{ name: "district", type: "String" }, { name: "code", type: "String" }],
        }),
      ],
      { "pg-ro": { mode: "read_only", allowedSchemas: ["gis", "other"] } },
    );
    const executor = fakeExecutor(() => ({
      columns: ["name", "d_district", "__dbstudio_geojson", "__dbstudio_srid"],
      rows: [{ name: "A", d_district: "N", __dbstudio_geojson: polygonGeoJson, __dbstudio_srid: 4547 }],
    }));
    const ctx: GisToolRuntime = {
      scope,
      guard: new ScopeGuard(scope),
      gdal: new GdalService(env),
      analysis: new SpatialAnalysisService({ env, tempRoot: scope.sessionTempDir }),
      resolveConnection: async () => secretConnection,
      createPostgisExecutor: executor.factory,
    };
    const registry = createGisToolRegistry();
    const joined = await registry.execute("gis_spatial_join", {
      targetHandle: "L1",
      joinHandle: "L2",
      predicate: "intersects",
      joinFields: ["district"],
      joinFieldPrefix: "d_",
    }, ctx);
    expect(joined.outputHandle).toBe("T1");
    expect(executor.calls[0]).toContain("ST_Intersects");
    expect(executor.calls[0]).toContain('"d_district"');
    expect(executor.factory).toHaveBeenCalledTimes(1);

    const mixedScope = makeScope(
      [postgisHandle("L1", "pg-ro", "roads"), postgisHandle("L2", "pg-ro", "districts", { schema: "other" })],
      { "pg-ro": { mode: "read_only", allowedSchemas: ["gis", "other"] } },
    );
    const mixedFactory = vi.fn();
    const mixedCtx: GisToolRuntime = {
      ...ctx,
      scope: mixedScope,
      guard: new ScopeGuard(mixedScope),
      createPostgisExecutor: mixedFactory as never,
    };
    await expect(registry.execute("gis_clip", { inputHandle: "L1", maskHandle: "L2" }, mixedCtx))
      .rejects.toMatchObject({ code: "SCHEMA_MISMATCH" });
    expect(mixedFactory).not.toHaveBeenCalled();

    const mixedKinds = makeScope([
      postgisHandle("L1", "pg-ro", "roads"),
      {
        handleId: "L2", kind: "local_file", displayName: "mask.geojson", resolvedPath: path.join(root, "mask.geojson"),
        layerName: "mask",
        metadata: {
          driver: "GeoJSON", geometryType: "Polygon", featureCount: 1, crsCode: "EPSG:4547", crsUnit: "meter",
          bbox: [0, 0, 1, 1], fields: [],
        },
      },
    ], { "pg-ro": { mode: "read_only", allowedSchemas: ["gis"] } });
    const mixedKindCtx: GisToolRuntime = {
      ...ctx,
      scope: mixedKinds,
      guard: new ScopeGuard(mixedKinds),
      createPostgisExecutor: mixedFactory as never,
    };
    await expect(registry.execute("gis_clip", { inputHandle: "L1", maskHandle: "L2" }, mixedKindCtx))
      .rejects.toMatchObject({ code: "MIXED_SOURCE" });

    const noFactoryCtx: GisToolRuntime = { ...ctx, createPostgisExecutor: undefined };
    await expect(registry.execute("gis_clip", { inputHandle: "L1", maskHandle: "L2" }, noFactoryCtx))
      .rejects.toMatchObject({ code: "EXECUTOR_NOT_CONFIGURED" });
    expect(mixedFactory).not.toHaveBeenCalled();
  }, 90_000);
});

describe.skipIf(!gdalAvailable)("PostGIS pushdown through BuiltinTsAgentEngine", () => {
  it("runs a scripted clip on PostGIS handles, propagates executor injection and keeps secrets out of events/logs", async () => {
    const scope = makeScope(
      [postgisHandle("L1", "pg-rw", "roads"), postgisHandle("L2", "pg-rw", "districts")],
      { "pg-rw": { mode: "read_write", allowedSchemas: ["gis"] } },
    );
    const executor = fakeExecutor();
    const model: AgentModelClient = (() => {
      let turn = 0;
      return async () => {
        turn += 1;
        if (turn === 1) {
          return {
            content: "数据库内裁剪",
            toolCalls: [{
              id: "c1", type: "function",
              function: { name: "gis_clip", arguments: JSON.stringify({ inputHandle: "L1", maskHandle: "L2" }) },
            }],
          };
        }
        return { content: "PostGIS 裁剪完成", toolCalls: [] };
      };
    })();
    const engine = new BuiltinTsAgentEngine({
      env,
      modelClient: model,
      resolveConnection: async () => secretConnection,
      createPostgisExecutor: executor.factory,
    });
    const events: AgentRunEvent[] = [];
    engine.onEvent((event) => events.push(event));
    const { runId } = await engine.startRun({
      sessionId: scope.sessionId,
      userPrompt: "在数据库内裁剪",
      scopeSnapshot: buildScopeSummary(scope, { autoApproveTempSteps: true }),
      scope,
      autoApproveTempSteps: true,
    });
    await engine.waitForRun(runId);
    const snapshot = engine.getRunSnapshot(runId);
    expect(snapshot.status).toBe("completed");
    expect(snapshot.plan).toHaveLength(1);
    expect(snapshot.plan[0]).toMatchObject({ toolName: "gis_clip", status: "completed", outputHandle: "T1" });
    expect(executor.calls[0]).toContain("ST_Intersection");
    expect(events.some((event) => event.type === "tool_result" && event.summary.includes("PostGIS 下推"))).toBe(true);
    expect(events.some((event) => event.type === "log_chunk" && event.source === "sql" && event.text.includes("ST_Intersection"))).toBe(true);
    expect(JSON.stringify(events)).not.toContain("super-secret-pg-password");
    expect(JSON.stringify(snapshot)).not.toContain("super-secret-pg-password");
    expect(executor.closed()).toBe(true);
    expect(scope.tempLayers.get("T1")?.metadata.featureCount).toBe(1);
  }, 90_000);
});
