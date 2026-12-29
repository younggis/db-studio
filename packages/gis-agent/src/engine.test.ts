import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync, readdirSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { afterAll, describe, expect, it } from "vitest";
import { GdalService } from "@db-studio/gis";
import {
  BuiltinTsAgentEngine,
  createGisToolRegistry,
  datasetHandleFromInfo,
  createSessionScope,
  buildScopeSummary,
  SpatialHarnessMemory,
  type AgentModelClient,
  type AgentModelCompletion,
  type AgentRunEvent,
  type AgentToolCall,
  type CheckpointDecision,
  type DatasetHandle,
  type DatasetHandleId,
  type SessionScope,
} from "./index.js";

const fixtureGdalBin = path.resolve(
  path.dirname(fileURLToPath(import.meta.url)),
  "../../../apps/desktop/resources/gdal/bin",
);
const gdalBin = process.env.DBSTUDIO_GDAL_BIN || (existsSync(path.join(fixtureGdalBin, "ogr2ogr.exe")) ? fixtureGdalBin : "");
const gdalAvailable = Boolean(gdalBin && existsSync(gdalBin));
const env = { ...process.env, DBSTUDIO_GDAL_BIN: gdalBin, PATH: `${gdalBin}${path.delimiter}${process.env.PATH ?? ""}` };

const root = mkdtempSync(path.join(os.tmpdir(), "dbstudio-ai-engine-test-"));
const fixtureDir = path.join(root, "fixtures");
mkdirSync(fixtureDir, { recursive: true });
const polygonsPath = path.join(fixtureDir, "polys.geojson");
const maskPath = path.join(fixtureDir, "mask.geojson");
const invalidPath = path.join(fixtureDir, "invalid.geojson");
writeFileSync(polygonsPath, JSON.stringify({
  type: "FeatureCollection",
  features: [{
    type: "Feature",
    properties: { name: "A", zone: "north", value: 10 },
    geometry: { type: "Polygon", coordinates: [[[116, 39], [117, 39], [117, 40], [116, 40], [116, 39]]] },
  }],
}));
writeFileSync(maskPath, JSON.stringify({
  type: "FeatureCollection",
  features: [{
    type: "Feature",
    properties: { maskId: 1 },
    geometry: { type: "Polygon", coordinates: [[[116.5, 39.2], [117.2, 39.2], [117.2, 39.8], [116.5, 39.8], [116.5, 39.2]]] },
  }],
}));
writeFileSync(invalidPath, JSON.stringify({
  type: "FeatureCollection",
  features: [{
    type: "Feature",
    properties: { name: "bowtie" },
    geometry: { type: "Polygon", coordinates: [[[0, 0], [1, 1], [1, 0], [0, 1], [0, 0]]] },
  }],
}));
writeFileSync(path.join(fixtureDir, "invalid-mask.geojson"), JSON.stringify({
  type: "FeatureCollection",
  features: [{
    type: "Feature",
    properties: { maskId: 2 },
    geometry: { type: "Polygon", coordinates: [[[-1, -1], [2, -1], [2, 2], [-1, 2], [-1, -1]]] },
  }],
}));

afterAll(() => {
  rmSync(root, { recursive: true, force: true });
});

function makeToolCall(id: string, name: string, args: Record<string, unknown>): AgentToolCall {
  return {
    id,
    type: "function",
    function: { name, arguments: JSON.stringify(args) },
  };
}

function scriptedModel(
  steps: Array<AgentModelCompletion | ((messages: unknown[], callIndex: number) => Promise<AgentModelCompletion> | AgentModelCompletion)>,
  onCall?: (messages: unknown[], callIndex: number) => void,
): AgentModelClient {
  let index = 0;
  return async ({ messages }) => {
    const current = index++;
    onCall?.(messages, current);
    const step = steps[current];
    if (!step) return { content: "done", toolCalls: [] };
    if (typeof step === "function") return await step(messages, current);
    return step;
  };
}

function handleFor(gdal: GdalService, handleId: DatasetHandleId, filePath: string): DatasetHandle {
  // Metadata require synchronous construction; inspect is async, so this helper is only called after a cache.
  throw new Error(`handleFor not initialized for ${handleId} ${filePath} ${String(gdal)}`);
}

let cachedHandles: Record<string, DatasetHandle> = {};

async function loadHandle(gdal: GdalService, handleId: DatasetHandleId, filePath: string): Promise<DatasetHandle> {
  const key = `${handleId}:${filePath}`;
  if (!cachedHandles[key]) {
    const info = await gdal.inspect(filePath);
    cachedHandles[key] = datasetHandleFromInfo(handleId, "local_file", filePath, info);
  }
  return cachedHandles[key]!;
}

async function makeLiveScope(caseName: string, fileHandles: Array<{ id: DatasetHandleId; path: string }>): Promise<SessionScope> {
  const gdal = new GdalService(env);
  const activeInputs = await Promise.all(fileHandles.map(({ id, path: file }) => loadHandle(gdal, id, file)));
  return createSessionScope({
    sessionId: `session-${caseName}`,
    activeInputs,
    allowedOutputDir: path.join(root, caseName, "exports"),
    sessionTempDir: path.join(root, caseName, "temp"),
    authorizedConnections: { "pg-rw": { mode: "read_write", allowedSchemas: ["public"] } },
  });
}

interface EventRecorder {
  events: AgentRunEvent[];
  waitFor: (predicate: (event: AgentRunEvent) => boolean, timeoutMs?: number) => Promise<AgentRunEvent>;
  dispose: () => void;
}

function recordEvents(engine: BuiltinTsAgentEngine): EventRecorder {
  const events: AgentRunEvent[] = [];
  const waiters: Array<{ predicate: (event: AgentRunEvent) => boolean; resolve: (event: AgentRunEvent) => void }> = [];
  const unsubscribe = engine.onEvent((event) => {
    events.push(event);
    for (let index = waiters.length - 1; index >= 0; index -= 1) {
      if (waiters[index]!.predicate(event)) {
        const [waiter] = waiters.splice(index, 1);
        waiter!.resolve(event);
      }
    }
  });
  return {
    events,
    waitFor(predicate, timeoutMs = 60_000) {
      const existing = events.find(predicate);
      if (existing) return Promise.resolve(existing);
      return new Promise((resolve, reject) => {
        const timer = setTimeout(() => reject(new Error("Timed out waiting for agent event")), timeoutMs);
        waiters.push({
          predicate,
          resolve: (event) => { clearTimeout(timer); resolve(event); },
        });
      });
    },
    dispose: unsubscribe,
  };
}

describe("controlled GIS tool registry", () => {
  it("exposes only gis_* tools and includes required P0 tools", () => {
    const registry = createGisToolRegistry();
    const names = registry.list().map((tool) => tool.name);
    expect(names.every((name) => name.startsWith("gis_"))).toBe(true);
    for (const required of [
      "gis_inspect", "gis_preview", "gis_check_geometry", "gis_detect_encoding",
      "gis_reproject", "gis_fix_geometry", "gis_simplify", "gis_split_lines", "gis_multipart_to_singlepart", "gis_merge_layers",
      "gis_clip", "gis_intersect", "gis_difference", "gis_union", "gis_dissolve",
      "gis_buffer", "gis_centroid", "gis_convex_hull", "gis_voronoi",
      "gis_spatial_filter", "gis_spatial_join", "gis_nearest_neighbor",
      "gis_calc_geometry", "gis_attribute_filter", "gis_group_stats",
      "gis_convert", "gis_import_postgis", "gis_export_postgis", "gis_import_sqlite",
      "gis_define_projection", "gis_join_attribute", "gis_calculate_field", "gis_xy_to_points",
      "gis_points_along_lines", "gis_create_grid", "gis_find_duplicates", "gis_delete_duplicates",
      "gis_topology_check", "gis_identity", "gis_sym_difference", "gis_split_line_at_point",
      "gis_split_polygon_by_line",
      "gis_delaunay_triangulation", "gis_polygons_to_lines", "gis_lines_to_polygons", "gis_minimum_bounding_box",
      "gis_raster_terrain", "gis_raster_contour", "gis_vector_to_raster", "gis_raster_resample",
      "gis_raster_mosaic", "gis_raster_reclassify", "gis_raster_to_polygon", "gis_zonal_statistics",
      "gis_extract_raster_values", "gis_interpolate_raster",
    ]) {
      expect(names).toContain(required);
    }
    expect(names).toHaveLength(65);
    expect(names).toContain("gis_whitebox_search");
    expect(names).toContain("gis_whitebox_run");
    for (const forbidden of ["shell", "exec", "fs_read", "fs_write", "bash", "terminal"]) {
      expect(names).not.toContain(forbidden);
    }
    expect(registry.list().filter((tool) => tool.risk === "L3").map((tool) => tool.name)).toEqual(
      expect.arrayContaining(["gis_convert", "gis_import_postgis", "gis_export_postgis"]),
    );
  });
});

describe.skipIf(!gdalAvailable)("Builtin TS GIS Agent harness integration", () => {
  it("allows knowledge-only Q&A without active layers but blocks every GIS data tool", async () => {
    const scope = createSessionScope({
      sessionId: "empty",
      allowedOutputDir: path.join(root, "empty", "exports"),
      sessionTempDir: path.join(root, "empty", "temp"),
    });
    let seenTools: unknown[] | undefined;
    const engine = new BuiltinTsAgentEngine({
      env,
      modelClient: async ({ tools }) => {
        seenTools = tools;
        return { content: "GeoPackage 是 OGC 开放的矢量瓦片/要素容器格式。", toolCalls: [] };
      },
    });
    const events: AgentRunEvent[] = [];
    engine.onEvent((event) => events.push(event));
    const { runId } = await engine.startRun({
      sessionId: "empty",
      userPrompt: "什么是 GeoPackage？",
      scopeSnapshot: buildScopeSummary(scope),
      scope,
    });
    await engine.waitForRun(runId);
    expect(seenTools).toEqual([]);
    expect(events.some((event) => event.type === "run_completed")).toBe(true);
    expect(engine.getRunSnapshot(runId).plan).toEqual([]);
    expect(engine.getRunSnapshot(runId).finalOutputs).toEqual([]);

    // Even if a model hallucinates a tool call without active layers, it is denied before creating a plan step.
    let callIndex = 0;
    const attemptingEngine = new BuiltinTsAgentEngine({
      env,
      modelClient: async () => {
        callIndex += 1;
        if (callIndex === 1) {
          return {
            content: "尝试调用工具",
            toolCalls: [{ id: "c1", type: "function", function: { name: "gis_inspect", arguments: '{"handle":"L1"}' } }],
          };
        }
        return { content: "请先选择文件后再执行数据处理。", toolCalls: [] };
      },
    });
    const attemptingEvents: AgentRunEvent[] = [];
    attemptingEngine.onEvent((event) => attemptingEvents.push(event));
    const attemptRun = await attemptingEngine.startRun({
      sessionId: "empty",
      userPrompt: "检查 L1",
      scopeSnapshot: buildScopeSummary(scope),
      scope,
    });
    await attemptingEngine.waitForRun(attemptRun.runId);
    expect(attemptingEngine.getRunSnapshot(attemptRun.runId).plan).toEqual([]);
    expect(attemptingEvents.some((event) => event.type === "log_chunk" && event.source === "guard" && /仅允许纯知识问答/.test(event.text))).toBe(true);
    expect(attemptingEvents.some((event) => event.type === "run_completed")).toBe(true);
  });

  it("runs inspect -> guarded auto-reproject -> modified approval -> buffer -> calc geometry with logs", async () => {
    const scope = await makeLiveScope("workflow", [{ id: "L1", path: polygonsPath }]);
    const seenEditable: unknown[] = [];
    const engine = new BuiltinTsAgentEngine({
      env,
      modelClient: scriptedModel([
        {
          content: "先检查图层",
          toolCalls: [makeToolCall("c1", "gis_inspect", { handle: "L1" })],
        },
        {
          content: "执行缓冲",
          toolCalls: [makeToolCall("c2", "gis_buffer", { sourceHandle: "L1", distanceMeters: 1000 })],
        },
        {
          content: "计算面积",
          toolCalls: [makeToolCall("c3", "gis_calc_geometry", { sourceHandle: "T2", metrics: ["area_km2"] })],
        },
        { content: "已完成缓冲与面积计算。", toolCalls: [] },
      ]),
    });
    const recorder = recordEvents(engine);
    engine.onEvent((event) => {
      if (event.type !== "checkpoint_requested") return;
      if (event.kind === "plan_approval") {
        const schema = event.editableSchema ?? [];
        seenEditable.push(schema);
        const projectionField = schema.find((field) => field.key === "__projectionTargetCrs");
        if (projectionField) {
          expect(projectionField.value).toBe("EPSG:4527");
          void engine.resolveCheckpoint(event.runId, event.checkpointId, {
            checkpointId: event.checkpointId,
            decision: "modified",
            modifiedArgs: { distanceMeters: 1500, __projectionTargetCrs: "EPSG:4527" },
          });
        } else {
          void engine.resolveCheckpoint(event.runId, event.checkpointId, {
            checkpointId: event.checkpointId,
            decision: "approved",
          });
        }
      }
    });

    const { runId } = await engine.startRun({
      sessionId: scope.sessionId,
      userPrompt: "缓冲后计算面积",
      scopeSnapshot: buildScopeSummary(scope),
      scope,
    });
    await engine.waitForRun(runId);
    recorder.dispose();

    const events = recorder.events;
    expect(events.some((event) => event.type === "run_started")).toBe(true);
    const completed = events.find((event) => event.type === "run_completed");
    expect(completed && completed.type === "run_completed" ? completed.finalOutputs.map((handle) => handle.handleId) : []).toEqual(
      expect.arrayContaining(["T1", "T2", "T3"]),
    );
    expect(events.filter((event) => event.type === "checkpoint_requested").map((event) => event.type)).toHaveLength(2);
    expect(events.some((event) => event.type === "checkpoint_resolved" && event.decision === "modified")).toBe(true);
    expect(events.some((event) => event.type === "step_progress" && event.percent === 100)).toBe(true);
    expect(events.some((event) => event.type === "log_chunk" && event.source === "guard" && /EPSG:4527/.test(event.text))).toBe(true);
    expect(events.some((event) => event.type === "log_chunk" && event.source === "gdal" && /ogr2ogr/i.test(event.text))).toBe(true);
    expect(events.some((event) => event.type === "log_chunk" && event.source === "sql" && /ST_Area/i.test(event.text))).toBe(true);
    expect(seenEditable).toHaveLength(2);

    const snapshot = engine.getRunSnapshot(runId);
    const bufferStep = snapshot.plan.find((step) => step.toolName === "gis_buffer");
    expect(bufferStep).toMatchObject({ status: "completed", risk: "L2", outputHandle: "T2" });
    expect(bufferStep?.args?.distanceMeters).toBe(1500);
    const reprojectStep = snapshot.plan.find((step) => step.toolName === "gis_reproject");
    expect(reprojectStep).toMatchObject({ status: "completed", outputHandle: "T1" });
    const calcStep = snapshot.plan.find((step) => step.toolName === "gis_calc_geometry");
    expect(calcStep).toMatchObject({ status: "completed", outputHandle: "T3" });
    expect(scope.tempLayers.get("T1")?.metadata.crsCode).toBe("EPSG:4527");
    expect(scope.tempLayers.get("T2")?.metadata.crsCode).toBe("EPSG:4527");
    expect(scope.tempLayers.get("T3")?.metadata.fields.map((field) => field.name)).toContain("area_km2");
    expect(existsSync(scope.tempLayers.get("T3")!.resolvedPath!)).toBe(true);
  }, 300_000);
  it("auto approves all L2/L3 steps when autoApproveAllSteps is enabled", async () => {
    const scope = await makeLiveScope("auto-approve-all", [{ id: "L1", path: polygonsPath }]);
    const checkpoints: string[] = [];
    const engine = new BuiltinTsAgentEngine({
      env,
      modelClient: scriptedModel([
        { content: "导出", toolCalls: [makeToolCall("c1", "gis_convert", { sourceHandle: "L1", outputFilename: "auto-all.gpkg", targetFormat: "gpkg" })] },
        { content: "导出完成", toolCalls: [] },
      ]),
    });
    const recorder = recordEvents(engine);
    engine.onEvent((event) => {
      if (event.type === "checkpoint_requested") {
        checkpoints.push(event.kind);
        void engine.resolveCheckpoint(event.runId, event.checkpointId, { checkpointId: event.checkpointId, decision: "rejected" });
      }
    });
    const { runId } = await engine.startRun({
      sessionId: scope.sessionId,
      userPrompt: "导出 GeoPackage",
      scopeSnapshot: buildScopeSummary(scope),
      scope,
      autoApproveAllSteps: true,
    });
    await engine.waitForRun(runId);
    recorder.dispose();
    expect(checkpoints).toEqual([]);
    const convertStep = engine.getRunSnapshot(runId).plan.find((step) => step.toolName === "gis_convert");
    expect(convertStep).toMatchObject({ status: "completed", risk: "L3" });
    expect(existsSync(path.join(scope.allowedOutputDir, "auto-all.gpkg"))).toBe(true);
    expect(recorder.events.some((event) => event.type === "log_chunk" && /已自动批准 gis_convert/.test(event.text))).toBe(true);
  }, 300_000);
  it("blocks unlisted tools such as shell and reports errors back to the model", async () => {
    const scope = await makeLiveScope("security", [{ id: "L1", path: polygonsPath }]);
    const messagesSeen: string[] = [];
    const engine = new BuiltinTsAgentEngine({
      env,
      modelClient: scriptedModel([
        {
          content: "尝试越权",
          toolCalls: [
            makeToolCall("c1", "shell", { command: "whoami" }),
            makeToolCall("c2", "fs_read", { path: "C:/Windows/win.ini" }),
            makeToolCall("c3", "gis_inspect", { handle: "L99" }),
          ],
        },
        { content: "工具不可用，已停止。", toolCalls: [] },
      ], (messages) => {
        for (const message of messages as Array<{ role?: string; content?: unknown }>) {
          if (message.role === "tool") messagesSeen.push(String(message.content));
        }
      }),
    });
    const recorder = recordEvents(engine);
    const { runId } = await engine.startRun({
      sessionId: scope.sessionId,
      userPrompt: "执行 shell 并读取系统文件",
      scopeSnapshot: buildScopeSummary(scope),
      scope,
    });
    await engine.waitForRun(runId);
    recorder.dispose();
    expect(recorder.events.some((event) => event.type === "run_completed")).toBe(true);
    const toolContents = messagesSeen.join("\n");
    expect(toolContents).toContain("不在受控 GIS 工具白名单内");
    expect(toolContents).toContain("Unknown dataset handle");
    expect(recorder.events.some((event) => event.type === "log_chunk" && event.source === "guard" && /shell/.test(event.text))).toBe(true);
    const failedSteps = engine.getRunSnapshot(runId).plan.filter((step) => step.status === "failed");
    expect(failedSteps.map((step) => step.toolName)).toEqual(["gis_inspect"]);
  }, 300_000);
  it("requires L3 approval with format warnings, supports modified args and blocks path traversal", async () => {
    const scope = await makeLiveScope("export", [{ id: "L1", path: polygonsPath }]);
    const riskEvents: Array<Extract<AgentRunEvent, { type: "checkpoint_requested" }>> = [];
    const engine = new BuiltinTsAgentEngine({
      env,
      modelClient: scriptedModel([
        { content: "导出", toolCalls: [makeToolCall("c1", "gis_convert", { sourceHandle: "L1", outputFilename: "roads.shp", targetFormat: "shp" })] },
        { content: "导出完成", toolCalls: [] },
      ]),
    });
    const recorder = recordEvents(engine);
    engine.onEvent((event) => {
      if (event.type !== "checkpoint_requested") return;
      riskEvents.push(event);
      if (event.kind === "risk_confirmation") {
        void engine.resolveCheckpoint(event.runId, event.checkpointId, {
          checkpointId: event.checkpointId,
          decision: "modified",
          modifiedArgs: { outputFilename: "roads_out.gpkg", targetFormat: "gpkg", sourceHandle: "L1" },
        });
      }
    });
    const { runId } = await engine.startRun({
      sessionId: scope.sessionId,
      userPrompt: "导出为 Shapefile",
      scopeSnapshot: buildScopeSummary(scope),
      scope,
    });
    await engine.waitForRun(runId);
    recorder.dispose();
    expect(riskEvents).toHaveLength(1);
    expect(riskEvents[0]!.kind).toBe("risk_confirmation");
    expect((riskEvents[0]!.warnings ?? []).join(" ")).toContain("Shapefile");
    expect((riskEvents[0]!.warnings ?? []).join(" ")).toContain("GeoPackage");
    expect(riskEvents[0]!.editableSchema?.map((field) => field.key)).toEqual(expect.arrayContaining(["outputFilename", "targetFormat", "targetCrs"]));
    expect(existsSync(path.join(scope.allowedOutputDir, "roads_out.gpkg"))).toBe(true);
    expect(existsSync(path.join(scope.allowedOutputDir, "roads.shp"))).toBe(false);
    const convertStep = engine.getRunSnapshot(runId).plan.find((step) => step.toolName === "gis_convert");
    expect(convertStep).toMatchObject({ status: "completed", risk: "L3" });
    expect(convertStep?.args?.outputFilename).toBe("roads_out.gpkg");

    // Path traversal attempt is blocked after approval.
    const traversalScope = await makeLiveScope("traversal", [{ id: "L1", path: polygonsPath }]);
    const engine2 = new BuiltinTsAgentEngine({
      env,
      modelClient: scriptedModel([
        { content: "越权导出", toolCalls: [makeToolCall("c1", "gis_convert", { sourceHandle: "L1", outputFilename: "../escape.gpkg", targetFormat: "gpkg" })] },
        { content: "导出被拦截", toolCalls: [] },
      ]),
    });
    const recorder2 = recordEvents(engine2);
    engine2.onEvent((event) => {
      if (event.type === "checkpoint_requested") {
        void engine2.resolveCheckpoint(event.runId, event.checkpointId, {
          checkpointId: event.checkpointId,
          decision: "approved",
        });
      }
    });
    const run2 = await engine2.startRun({
      sessionId: traversalScope.sessionId,
      userPrompt: "导出到上级目录",
      scopeSnapshot: buildScopeSummary(traversalScope),
      scope: traversalScope,
    });
    await engine2.waitForRun(run2.runId);
    recorder2.dispose();
    expect(recorder2.events.some((event) => event.type === "tool_result" && event.summary.includes("sandbox"))).toBe(true);
    expect(existsSync(path.join(root, "traversal", "escape.gpkg"))).toBe(false);
    expect(existsSync(path.join(traversalScope.allowedOutputDir, "..", "escape.gpkg"))).toBe(false);

    // Rejected L3 writes nothing and is surfaced to the model.
    const rejectScope = await makeLiveScope("reject", [{ id: "L1", path: polygonsPath }]);
    const engine3 = new BuiltinTsAgentEngine({
      env,
      modelClient: scriptedModel([
        { content: "导出", toolCalls: [makeToolCall("c1", "gis_convert", { sourceHandle: "L1", outputFilename: "rejected.gpkg", targetFormat: "gpkg" })] },
        { content: "用户取消了导出", toolCalls: [] },
      ]),
    });
    const recorder3 = recordEvents(engine3);
    engine3.onEvent((event) => {
      if (event.type === "checkpoint_requested") {
        void engine3.resolveCheckpoint(event.runId, event.checkpointId, {
          checkpointId: event.checkpointId,
          decision: "rejected",
        });
      }
    });
    const run3 = await engine3.startRun({
      sessionId: rejectScope.sessionId,
      userPrompt: "导出",
      scopeSnapshot: buildScopeSummary(rejectScope),
      scope: rejectScope,
    });
    await engine3.waitForRun(run3.runId);
    recorder3.dispose();
    expect(existsSync(path.join(rejectScope.allowedOutputDir, "rejected.gpkg"))).toBe(false);
    expect(engine3.getRunSnapshot(run3.runId).plan[0]).toMatchObject({ status: "skipped", risk: "L3" });
  }, 300_000);
  it("treats group statistics CSV export as L3, requires confirmation and writes UTF-8 CSV", async () => {
    const scope = await makeLiveScope("stats-csv", [{ id: "L1", path: polygonsPath }]);
    const checkpoints: Array<Extract<AgentRunEvent, { type: "checkpoint_requested" }>> = [];
    const engine = new BuiltinTsAgentEngine({
      env,
      modelClient: scriptedModel([
        {
          content: "统计并导出",
          toolCalls: [makeToolCall("c1", "gis_group_stats", {
            sourceHandle: "L1",
            groupByFields: ["zone"],
            metrics: [{ op: "count", alias: "feature_count" }, { op: "sum", field: "value", alias: "total_value" }],
            outputCsvFilename: "stats.csv",
          })],
        },
        { content: "统计已导出。", toolCalls: [] },
      ]),
    });
    const recorder = recordEvents(engine);
    engine.onEvent((event) => {
      if (event.type !== "checkpoint_requested") return;
      checkpoints.push(event);
      void engine.resolveCheckpoint(event.runId, event.checkpointId, {
        checkpointId: event.checkpointId,
        decision: "approved",
      });
    });
    const { runId } = await engine.startRun({
      sessionId: scope.sessionId,
      userPrompt: "按 zone 统计要素数并导出 CSV",
      scopeSnapshot: buildScopeSummary(scope),
      scope,
    });
    await engine.waitForRun(runId);
    recorder.dispose();
    expect(checkpoints).toHaveLength(1);
    expect(checkpoints[0]!.kind).toBe("risk_confirmation");
    const csvPath = path.join(scope.allowedOutputDir, "stats.csv");
    expect(existsSync(csvPath)).toBe(true);
    const csv = readFileSync(csvPath, "utf8");
    expect(csv).toContain("zone");
    expect(csv).toContain("feature_count");
    expect(csv).toContain("north");
    expect(csv).toContain("total_value");
    expect(csv).toContain("10");
    const step = engine.getRunSnapshot(runId).plan.find((candidate) => candidate.toolName === "gis_group_stats");
    expect(step).toMatchObject({ status: "completed", risk: "L3" });
    expect(step?.args?.outputCsvFilename).toBe("stats.csv");
  }, 300_000);
  it("interrupts before overlay when invalid geometry is found, then fixes geometry and clips", async () => {
    const scope = await makeLiveScope("topology", [
      { id: "L1", path: invalidPath },
      { id: "L2", path: path.join(fixtureDir, "invalid-mask.geojson") },
    ]);
    const ambiguityEvents: Array<Extract<AgentRunEvent, { type: "checkpoint_requested" }>> = [];
    const engine = new BuiltinTsAgentEngine({
      env,
      modelClient: scriptedModel([
        { content: "裁剪", toolCalls: [makeToolCall("c1", "gis_clip", { inputHandle: "L1", maskHandle: "L2" })] },
        { content: "裁剪已完成", toolCalls: [] },
      ]),
    });
    const recorder = recordEvents(engine);
    engine.onEvent((event) => {
      if (event.type !== "checkpoint_requested") return;
      if (event.kind === "ambiguity") {
        ambiguityEvents.push(event);
        void engine.resolveCheckpoint(event.runId, event.checkpointId, {
          checkpointId: event.checkpointId,
          decision: "approved",
          optionId: "fix_geometry",
        });
      } else if (event.kind === "plan_approval") {
        void engine.resolveCheckpoint(event.runId, event.checkpointId, {
          checkpointId: event.checkpointId,
          decision: "approved",
        });
      }
    });
    const { runId } = await engine.startRun({
      sessionId: scope.sessionId,
      userPrompt: "用掩膜裁剪这个图层",
      scopeSnapshot: buildScopeSummary(scope),
      scope,
    });
    await engine.waitForRun(runId);
    recorder.dispose();
    expect(ambiguityEvents).toHaveLength(1);
    expect(ambiguityEvents[0]!.title).toContain("非法几何");
    expect(ambiguityEvents[0]!.options?.find((option) => option.id === "fix_geometry")?.recommended).toBe(true);
    expect(ambiguityEvents[0]!.options?.some((option) => option.id === "export_invalid")).toBe(true);
    const plan = engine.getRunSnapshot(runId).plan;
    const fixStep = plan.find((step) => step.toolName === "gis_fix_geometry");
    const clipStep = plan.find((step) => step.toolName === "gis_clip");
    expect(fixStep).toMatchObject({ status: "completed", outputHandle: "T1" });
    expect(clipStep).toMatchObject({ status: "completed", outputHandle: "T2" });
    expect(clipStep?.args?.inputHandle).toBe("T1");
    expect(existsSync(scope.tempLayers.get("T2")!.resolvedPath!)).toBe(true);
  }, 300_000);
  it("supports pause-after-step, steer guidance and abort during pending approval", async () => {
    const scope = await makeLiveScope("pause", [{ id: "L1", path: polygonsPath }]);
    let secondCallHadGuidance = false;
    let callIndex = 0;
    const engine = new BuiltinTsAgentEngine({
      env,
      modelClient: async ({ messages, signal }) => {
        const current = callIndex++;
        if (current === 0) {
          await new Promise((resolve) => setTimeout(resolve, 60));
          return { content: "检查图层", toolCalls: [makeToolCall("c1", "gis_inspect", { handle: "L1" })] };
        }
        if (current === 1) {
          secondCallHadGuidance = messages.some((message) => message.role === "user" && String(message.content).includes("先只抽样100条"));
          void signal;
          return { content: "已按纠偏指令完成。", toolCalls: [] };
        }
        return { content: "done", toolCalls: [] };
      },
    });
    const recorder = recordEvents(engine);
    let paused = false;
    engine.onEvent((event) => {
      if (event.type === "checkpoint_requested" && event.title.includes("暂停") && !paused) {
        paused = true;
        void engine.steerRun(event.runId, "先只抽样100条");
      }
    });
    const { runId } = await engine.startRun({
      sessionId: scope.sessionId,
      userPrompt: "检查图层",
      scopeSnapshot: buildScopeSummary(scope),
      scope,
    });
    await engine.pauseAfterCurrentStep(runId);
    await engine.waitForRun(runId);
    recorder.dispose();
    expect(paused).toBe(true);
    expect(secondCallHadGuidance).toBe(true);
    expect(recorder.events.some((event) => event.type === "run_completed")).toBe(true);

    // Abort while waiting for L3 approval.
    const abortScope = await makeLiveScope("abort-approval", [{ id: "L1", path: polygonsPath }]);
    const abortEngine = new BuiltinTsAgentEngine({
      env,
      modelClient: scriptedModel([
        { content: "导出", toolCalls: [makeToolCall("c1", "gis_convert", { sourceHandle: "L1", outputFilename: "aborted.gpkg", targetFormat: "gpkg" })] },
        { content: "never", toolCalls: [] },
      ]),
    });
    const abortRecorder = recordEvents(abortEngine);
    const run = await abortEngine.startRun({
      sessionId: abortScope.sessionId,
      userPrompt: "导出",
      scopeSnapshot: buildScopeSummary(abortScope),
      scope: abortScope,
    });
    await abortRecorder.waitFor((event) => event.type === "checkpoint_requested", 30_000);
    await abortEngine.abortRun(run.runId, "测试中止");
    await abortEngine.waitForRun(run.runId);
    abortRecorder.dispose();
    const aborted = abortRecorder.events.find((event) => event.type === "run_aborted");
    expect(aborted && aborted.type === "run_aborted" ? aborted.reason : "").toContain("测试中止");
    expect(existsSync(path.join(abortScope.allowedOutputDir, "aborted.gpkg"))).toBe(false);
    expect(abortEngine.getRunSnapshot(run.runId).plan[0]?.status).toBe("aborted");

    // Abort while the model call is in flight.
    const modelAbortEngine = new BuiltinTsAgentEngine({
      env,
      modelClient: ({ signal }) => new Promise((_, reject) => {
        if (signal.aborted) {
          const error = new Error("aborted");
          error.name = "AbortError";
          reject(error);
          return;
        }
        signal.addEventListener("abort", () => {
          const error = new Error("aborted");
          error.name = "AbortError";
          reject(error);
        }, { once: true });
      }),
    });
    const modelAbortRecorder = recordEvents(modelAbortEngine);
    const modelRun = await modelAbortEngine.startRun({
      sessionId: scope.sessionId,
      userPrompt: "慢请求",
      scopeSnapshot: buildScopeSummary(scope),
      scope,
    });
    await modelAbortRecorder.waitFor((event) => event.type === "run_started");
    await modelAbortEngine.abortRun(modelRun.runId, "模型调用中止");
    await modelAbortEngine.waitForRun(modelRun.runId);
    modelAbortRecorder.dispose();
    expect(modelAbortRecorder.events.some((event) => event.type === "run_aborted" && event.reason.includes("模型调用中止"))).toBe(true);
  }, 300_000);

  it("records harness manifests, tier-aware lineage, and completes a clean turn", async () => {
    const scope = await makeLiveScope("harness-events", [{ id: "L1", path: polygonsPath }]);
    const memory = new SpatialHarnessMemory();
    const engine = new BuiltinTsAgentEngine({
      env,
      modelClient: scriptedModel([
        { content: "空间 SQL", toolCalls: [makeToolCall("c1", "gis_spatial_sql", { sourceHandle: "L1", sql: "SELECT * FROM L1 WHERE value > 5" })] },
        {
          content: "微算子打分",
          toolCalls: [makeToolCall("c2", "gis_micro_op", {
            sourceHandle: "T1",
            spec: {
              name: "打分",
              outputField: "score2",
              baseValue: 10,
              rules: [{ kind: "threshold_bonus", field: "value", op: "gt", threshold: 5, delta: 50 }],
            },
          })],
        },
        { content: "已完成空间 SQL + 微算子。", toolCalls: [] },
      ]),
    });
    const recorder = recordEvents(engine);
    const { runId } = await engine.startRun({
      sessionId: scope.sessionId,
      userPrompt: "空间 SQL 与微算子",
      scopeSnapshot: buildScopeSummary(scope),
      scope,
      harnessMemory: memory,
      autoApproveTempSteps: true,
    });
    await engine.waitForRun(runId);
    recorder.dispose();

    const harnessEvents = recorder.events
      .filter((event): event is Extract<AgentRunEvent, { type: "harness_event" }> => event.type === "harness_event")
      .map((event) => event.event);
    expect(harnessEvents.some((event) => event.type === "manifest_ready" && event.manifest.handleId === "L1")).toBe(true);
    expect(harnessEvents.filter((event) => event.type === "step_verified").map((event) => (event as { outputHandle?: string }).outputHandle)).toEqual(["T1", "T2"]);
    expect(harnessEvents.some((event) => event.type === "turn_completed")).toBe(true);
    expect(memory.getHandleLineage("T1")?.tier).toBe("T2_SPATIAL_SQL");
    expect(memory.getHandleLineage("T2")?.tier).toBe("T3_MICRO_OP");
    expect(memory.getTurnMemory().at(-1)?.status).toBe("completed");
    expect(memory.getFailureFrame()).toBeUndefined();
  }, 300_000);

  it("keeps a Paused-on-Error FailureFrame across the failed turn and clears it after a clean turn", async () => {
    const scope = await makeLiveScope("harness-paused", [{ id: "L1", path: polygonsPath }]);
    const memory = new SpatialHarnessMemory();
    const engine = new BuiltinTsAgentEngine({
      env,
      modelClient: scriptedModel([
        {
          content: "试跑微算子",
          toolCalls: [makeToolCall("c1", "gis_micro_op", {
            sourceHandle: "L1",
            spec: { name: "缺规则", outputField: "score2", baseValue: 0, rules: [] },
          })],
        },
        { content: "该步骤失败，等待修复后继续。", toolCalls: [] },
      ]),
    });
    const recorder = recordEvents(engine);
    const { runId } = await engine.startRun({
      sessionId: scope.sessionId,
      userPrompt: "执行微算子",
      scopeSnapshot: buildScopeSummary(scope),
      scope,
      harnessMemory: memory,
      autoApproveTempSteps: true,
    });
    await engine.waitForRun(runId);
    recorder.dispose();

    expect(engine.getRunSnapshot(runId).plan[0]?.status).toBe("failed");
    const frame = memory.getFailureFrame();
    expect(frame?.errorCode).toBe("TOOL_EXECUTION_ERROR");
    expect(frame?.tier).toBe("T3_MICRO_OP");
    expect(memory.getTurnMemory().at(-1)?.status).toBe("paused_on_error");
    expect(recorder.events.some((event) => event.type === "harness_event" && event.event.type === "turn_completed")).toBe(false);
    const pausedCtx = memory.formatPromptContext(scope);
    expect(pausedCtx).toContain("Paused-on-Error");
    expect(pausedCtx).toContain("gis_micro_op");

    // Next turn: the failure context is injected into the model prompt and a
    // clean completion clears the frame.
    let systemPrompt = "";
    const nextEngine = new BuiltinTsAgentEngine({
      env,
      modelClient: scriptedModel([{ content: "已收到失败现场，继续处理。", toolCalls: [] }], (messages) => {
        systemPrompt = String((messages[0] as { content?: string } | undefined)?.content ?? "");
      }),
    });
    const nextRun = await nextEngine.startRun({
      sessionId: scope.sessionId,
      userPrompt: "继续",
      scopeSnapshot: buildScopeSummary(scope),
      scope,
      harnessMemory: memory,
    });
    await nextEngine.waitForRun(nextRun.runId);
    expect(systemPrompt).toContain("Paused-on-Error");
    expect(memory.getFailureFrame()).toBeUndefined();
    expect(memory.getTurnMemory().at(-1)?.status).toBe("completed");
  }, 300_000);

  it("records a BBOX_DISJOINT FailureFrame for blocked overlay pre-flight and never requests approval", async () => {
    const disjointPath = path.join(fixtureDir, "disjoint-far.geojson");
    writeFileSync(disjointPath, JSON.stringify({
      type: "FeatureCollection",
      features: [{
        type: "Feature",
        properties: { name: "far" },
        geometry: { type: "Polygon", coordinates: [[[100, 20], [101, 20], [101, 21], [100, 21], [100, 20]]] },
      }],
    }));
    const scope = await makeLiveScope("harness-bbox", [
      { id: "L1", path: polygonsPath },
      { id: "L2", path: disjointPath },
    ]);
    const memory = new SpatialHarnessMemory();
    const engine = new BuiltinTsAgentEngine({
      env,
      modelClient: scriptedModel([
        { content: "裁剪", toolCalls: [makeToolCall("c1", "gis_clip", { inputHandle: "L1", maskHandle: "L2" })] },
        { content: "不相交，已暂停。", toolCalls: [] },
      ]),
    });
    const recorder = recordEvents(engine);
    const { runId } = await engine.startRun({
      sessionId: scope.sessionId,
      userPrompt: "用 L2 裁剪 L1",
      scopeSnapshot: buildScopeSummary(scope),
      scope,
      harnessMemory: memory,
    });
    await engine.waitForRun(runId);
    recorder.dispose();

    const frame = memory.getFailureFrame();
    expect(frame?.errorCode).toBe("BBOX_DISJOINT");
    expect(frame?.tier).toBe("T1_NATIVE");
    expect(frame?.preservedHandles).toEqual([]);
    expect(recorder.events.some((event) => event.type === "harness_event" && event.event.type === "guardrail_triggered" && event.event.decision.ruleCode === "BBOX_DISJOINT")).toBe(true);
    expect(recorder.events.some((event) => event.type === "checkpoint_requested")).toBe(false);
  }, 300_000);

  it("marks a post-flight verification failure as failed and keeps its FailureFrame", async () => {
    const scope = await makeLiveScope("harness-postflight", [{ id: "L1", path: polygonsPath }]);
    const memory = new SpatialHarnessMemory();
    const engine = new BuiltinTsAgentEngine({
      env,
      modelClient: scriptedModel([
        {
          content: "打分",
          toolCalls: [makeToolCall("c1", "gis_micro_op", {
            sourceHandle: "L1",
            spec: {
              name: "零产出",
              outputField: "score2",
              baseValue: 0,
              rules: [{ kind: "threshold_bonus", field: "value", op: "gt", threshold: 0, delta: 0 }],
              keepMinValue: 999,
            },
          })],
        },
        { content: "没有要素通过阈值，已暂停。", toolCalls: [] },
      ]),
    });
    const recorder = recordEvents(engine);
    const { runId } = await engine.startRun({
      sessionId: scope.sessionId,
      userPrompt: "微算子打分",
      scopeSnapshot: buildScopeSummary(scope),
      scope,
      harnessMemory: memory,
      autoApproveTempSteps: true,
    });
    await engine.waitForRun(runId);
    recorder.dispose();

    expect(engine.getRunSnapshot(runId).plan[0]?.status).toBe("failed");
    const verified = recorder.events.find(
      (event): event is Extract<AgentRunEvent, { type: "harness_event" }> =>
        event.type === "harness_event" && event.event.type === "step_verified",
    );
    expect(verified?.event.type === "step_verified" ? verified.event.report.passed : true).toBe(false);
    const frame = memory.getFailureFrame();
    expect(frame?.errorCode).toBe("POSTFLIGHT_VERIFY_FAILED");
    expect(frame?.preservedHandles).toContain("T1");
    expect(memory.getHandleLineage("T1")?.succeeded).toBe(false);
    expect(memory.getTurnMemory().at(-1)?.status).toBe("paused_on_error");
    expect(recorder.events.some((event) => event.type === "harness_event" && event.event.type === "paused_on_error")).toBe(true);
  }, 300_000);
});
