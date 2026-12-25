import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { afterAll, describe, expect, it, vi } from "vitest";
import type { AgentModelClient, AgentRunEvent } from "./index.js";
import { GdalService, resolveGdalRuntimeEnvironment } from "@db-studio/gis";
import { GisAgentSessionManager } from "./session.js";

const fixtureGdalBin = path.resolve(
  path.dirname(fileURLToPath(import.meta.url)),
  "../../../apps/desktop/resources/gdal/bin",
);
const gdalBin = process.env.DBSTUDIO_GDAL_BIN || (existsSync(path.join(fixtureGdalBin, "ogr2ogr.exe")) ? fixtureGdalBin : "");
const gdalAvailable = Boolean(gdalBin && existsSync(gdalBin));
const env = { ...process.env, DBSTUDIO_GDAL_BIN: gdalBin, PATH: `${gdalBin}${path.delimiter}${process.env.PATH ?? ""}` };

const root = mkdtempSync(path.join(os.tmpdir(), "dbstudio-sidecar-gis-agent-"));
const fixture = path.join(root, "roads.geojson");
writeFileSync(fixture, JSON.stringify({
  type: "FeatureCollection",
  features: [{
    type: "Feature",
    properties: { name: "A", zone: "north", value: 10 },
    geometry: { type: "Polygon", coordinates: [[[116, 39], [117, 39], [117, 40], [116, 40], [116, 39]]] },
  }],
}));

afterAll(() => {
  rmSync(root, { recursive: true, force: true });
});

function toolCall(id: string, name: string, args: Record<string, unknown>) {
  return { id, type: "function" as const, function: { name, arguments: JSON.stringify(args) } };
}

describe.skipIf(!gdalAvailable)("GisAgentSessionManager", () => {
  it("registers selected files as handles, supports adding files, and persists/replays sessions", async () => {
    const dataDirectory = path.join(root, "data-create");
    mkdirSync(dataDirectory, { recursive: true });
    const manager = new GisAgentSessionManager({ dataDirectory, env });
    const created = await manager.createSession({
      sessionId: "session-a",
      files: [{ path: fixture }],
      allowOverwrite: false,
    });
    expect(created.sessionId).toBe("session-a");
    expect(created.engineId).toBe("builtin-ts");
    expect(created.scope.activeInputs).toHaveLength(1);
    expect(created.scope.activeInputs[0]).toMatchObject({
      handleId: "L1",
      displayName: "roads.geojson",
      metadata: { geometryType: "Polygon", crsCode: "EPSG:4326", crsUnit: "degree", featureCount: 1 },
    });
    expect(created.scope.activeInputs[0]).not.toHaveProperty("resolvedPath");
    expect(created.scope.allowedOutputDir).toBe(path.join(root, "roads-export"));
    expect(manager.runtimeInfo().available).toBe(true);
    expect(manager.runtimeInfo().spatialAnalysisMode).toBe("full");

    const added = await manager.addInputFiles("session-a", [fixture]);
    expect(added.added[0]).toMatchObject({ handleId: "L2", displayName: "roads.geojson" });
    expect(added.scope.activeInputs).toHaveLength(2);
    expect(manager.summarizeSession("session-a").activeInputs.map((handle) => handle.handleId)).toEqual(["L1", "L2"]);

    const closed = await manager.closeSession("session-a");
    expect(closed.closed).toBe(true);
    expect(existsSync(path.join(dataDirectory, "gis-agent-sessions", "session-a", "tmp"))).toBe(false);
    expect(() => manager.getSession("session-a")).toThrow(/不存在或已关闭/);
    await manager.dispose();
  }, 300_000);
  it("supports knowledge-only Q&A on an empty session with no data tools exposed", async () => {
    const dataDirectory = path.join(root, "data-empty");
    mkdirSync(dataDirectory, { recursive: true });
    let exposedTools: unknown[] | undefined;
    const manager = new GisAgentSessionManager({
      dataDirectory,
      env,
      modelClient: async ({ tools }) => {
        exposedTools = tools;
        return { content: "GIS 知识回答：SpatiaLite 基于 SQLite 扩展空间函数。", toolCalls: [] };
      },
    });
    const created = await manager.createSession({ sessionId: "empty-session" });
    expect(created.scope.activeInputs).toEqual([]);
    const { runId } = await manager.startRun({ sessionId: "empty-session", prompt: "什么是 SpatiaLite？" });
    await manager.waitForRun(runId);
    expect(exposedTools).toEqual([]);
    expect(manager.getRunSnapshot(runId).status).toBe("completed");
    expect(manager.getRunSnapshot(runId).plan).toEqual([]);
    await manager.dispose();
  }, 300_000);

  it("streams batched events, resolves checkpoints by runId, and exports sanitized logs", async () => {
    const dataDirectory = path.join(root, "data-run");
    mkdirSync(dataDirectory, { recursive: true });
    const delivered: Array<{ sessionId: string; event: AgentRunEvent }> = [];
    let call = 0;
    const modelClient: AgentModelClient = async () => {
      call += 1;
      if (call === 1) {
        return {
          content: "执行裁剪与缓冲",
          toolCalls: [
            toolCall("c1", "gis_inspect", { handle: "L1" }),
            toolCall("c2", "gis_buffer", { sourceHandle: "L1", distanceMeters: 1000 }),
          ],
        };
      }
      return { content: "完成", toolCalls: [] };
    };
    const manager = new GisAgentSessionManager({
      dataDirectory,
      env,
      modelClient,
      throttleMs: 20,
      onEvent: (sessionId, event) => {
        delivered.push({ sessionId, event });
        if (event.type === "checkpoint_requested" && event.kind === "plan_approval") {
          void manager.resolveCheckpoint(event.runId, event.checkpointId, {
            checkpointId: event.checkpointId,
            decision: "modified",
            modifiedArgs: { distanceMeters: 1200 },
          });
        }
      },
    });
    const created = await manager.createSession({
      sessionId: "run-session",
      files: [fixture],
      authorizedConnections: { "pg-ro": { mode: "read_only", allowedSchemas: ["public"] } },
    });
    expect(created.scope.authorizedConnections).toEqual({ "pg-ro": { mode: "read_only", allowedSchemas: ["public"] } });
    const started = await manager.startRun({ sessionId: "run-session", prompt: "检查并缓冲道路图层" });
    expect(started.sessionId).toBe("run-session");
    await manager.waitForRun(started.runId);
    manager.flushEvents();
    await new Promise((resolve) => setTimeout(resolve, 20));

    expect(delivered.every((entry) => entry.sessionId === "run-session")).toBe(true);
    const events = delivered.map((entry) => entry.event);
    expect(events.some((event) => event.type === "run_started")).toBe(true);
    expect(events.some((event) => event.type === "checkpoint_resolved" && event.decision === "modified")).toBe(true);
    expect(events.some((event) => event.type === "run_completed" && event.finalOutputs.map((handle) => handle.handleId).includes("T2"))).toBe(true);
    expect(events.some((event) => event.type === "log_chunk" && event.source === "guard" && /EPSG:4527/.test(event.text))).toBe(true);
    const snapshot = manager.getRunSnapshot(started.runId);
    expect(snapshot.plan.find((step) => step.toolName === "gis_buffer")?.args?.distanceMeters).toBe(1200);
    const runTempNames = new Map(manager.summarizeSession("run-session").tempLayers.map((handle) => [handle.handleId, handle.displayName]));
    expect(runTempNames.get("T1")).toMatch(/· 重投影 EPSG:\d+/);
    expect(runTempNames.get("T2")).toContain("1200m 缓冲（圆端头）");

    const exportedJson = await manager.exportRunLog(started.runId, "json");
    expect(exportedJson.filename).toBe(`${started.runId}.json`);
    expect(JSON.parse(exportedJson.content).events.length).toBeGreaterThan(5);
    const exportedLog = await manager.exportRunLog(started.runId, "log");
    expect(exportedLog.content).toContain("[GUARD]");
    expect(exportedLog.content).toContain("ogr2ogr");
    expect(exportedLog.content).toContain("EPSG:4527");
    expect(exportedLog.content).not.toMatch(/password=|sk-[A-Za-z0-9]{12,}/);
    const persisted = await manager.readPersistedRunLog(started.runId);
    expect(persisted.trim().split(/\r?\n/).length).toBeGreaterThanOrEqual(manager.getRunEvents(started.runId).length);

    await manager.dispose();
  }, 300_000);

  it("aborts an active run and reports an aborted status", async () => {
    const dataDirectory = path.join(root, "data-abort");
    mkdirSync(dataDirectory, { recursive: true });
    const events: AgentRunEvent[] = [];
    const modelClient: AgentModelClient = async ({ signal }) => new Promise((_, reject) => {
      signal.addEventListener("abort", () => {
        const error = new Error("aborted");
        error.name = "AbortError";
        reject(error);
      }, { once: true });
    });
    const manager = new GisAgentSessionManager({
      dataDirectory,
      env,
      modelClient,
      onEvent: (_sessionId, event) => events.push(event),
    });
    await manager.createSession({ sessionId: "abort-session", files: [fixture] });
    const { runId } = await manager.startRun({ sessionId: "abort-session", prompt: "慢操作" });
    await new Promise((resolve) => setTimeout(resolve, 30));
    await manager.abortRun(runId, "用户点击停止");
    await manager.waitForRun(runId);
    manager.flushEvents();
    expect(events.some((event) => event.type === "run_aborted" && event.reason.includes("用户点击停止"))).toBe(true);
    expect(events.some((event) => event.type === "run_completed")).toBe(false);
    await manager.dispose();
  }, 300_000);

  it("saves a completed pipeline as a reusable template, replays it deterministically and persists it across sessions", async () => {
    const dataDirectory = path.join(root, "data-templates");
    mkdirSync(dataDirectory, { recursive: true });
    let modelCalls = 0;
    const modelClient: AgentModelClient = async () => {
      modelCalls += 1;
      if (modelCalls === 1) {
        return {
          content: "裁剪",
          toolCalls: [toolCall("c1", "gis_clip", { inputHandle: "L1", maskHandle: "L2" })],
        };
      }
      return { content: "完成", toolCalls: [] };
    };
    const manager = new GisAgentSessionManager({
      dataDirectory,
      env,
      modelClient,
      onEvent: (sessionId, event) => {
        if (event.type === "checkpoint_requested" && event.kind === "plan_approval") {
          void manager.resolveCheckpoint(event.runId, event.checkpointId, {
            checkpointId: event.checkpointId,
            decision: "approved",
          });
        }
      },
    });
    await manager.createSession({ sessionId: "template-source", files: [fixture, fixture] });
    const { runId } = await manager.startRun({ sessionId: "template-source", prompt: "裁剪" });
    await manager.waitForRun(runId);
    expect(modelCalls).toBe(2);
    const saved = await manager.saveRunTemplate(runId, { name: "裁剪复用模板", description: "两图层裁剪", id: "tpl-clip-session" });
    expect(saved).toMatchObject({ id: "tpl-clip-session", name: "裁剪复用模板", outputs: ["T1"] });
    expect(saved.inputs.map((input) => input.handleId)).toEqual(["L1", "L2"]);
    const listed = await manager.listTemplates();
    expect(listed).toHaveLength(1);
    expect(listed[0]).toMatchObject({ id: "tpl-clip-session", stepCount: saved.steps.length, inputHandles: ["L1", "L2"] });
    expect((await manager.getTemplate("tpl-clip-session")).steps[0]).toMatchObject({ toolName: "gis_clip" });

    await manager.createSession({ sessionId: "template-replay", files: [fixture, fixture] });
    const beforeReplayCalls = modelCalls;
    const replay = await manager.startTemplateRun({
      sessionId: "template-replay",
      templateId: "tpl-clip-session",
      autoApproveTempSteps: true,
    });
    await manager.waitForRun(replay.runId);
    expect(modelCalls).toBe(beforeReplayCalls);
    const snapshot = manager.getRunSnapshot(replay.runId);
    expect(snapshot.status).toBe("completed");
    expect(snapshot.plan[0]).toMatchObject({ toolName: "gis_clip", status: "completed", outputHandle: "T1" });
    expect(snapshot.finalOutputs.map((handle) => handle.handleId)).toContain("T1");
    const exported = await manager.exportRunLog(replay.runId, "log");
    expect(exported.content).toContain("gis_clip");

    expect(await manager.deleteTemplate("tpl-clip-session")).toEqual({ deleted: true, templateId: "tpl-clip-session" });
    expect(await manager.listTemplates()).toEqual([]);
    await expect(manager.getTemplate("tpl-clip-session")).rejects.toThrow(/模板不存在/);
    await expect(manager.getTemplate("../escape")).rejects.toThrow(/模板 ID/);
    await manager.dispose();
  }, 300_000);

  it("adds an authorized PostGIS table as a handle and routes engine tools through the injected PostGIS executor", async () => {
    const dataDirectory = path.join(root, "data-postgis");
    mkdirSync(dataDirectory, { recursive: true });
    const connection = { host: "db.internal", port: 5432, database: "gisdb", user: "agent", password: "sidecar-secret" };
    const inspectSpy = vi.fn(async (table: string) => ({
      name: table.split(".")[1],
      geometryType: "Polygon",
      geometryFields: [{ name: "geom", type: "Polygon" }],
      crs: "EPSG:4547",
      featureCount: 25,
      extent: { minX: 500000, minY: 4000000, maxX: 510000, maxY: 4010000 },
      fields: [{ name: "name", type: "String" }],
    }));
    const executorFactory = vi.fn(async () => {
      const calls: string[] = [];
      return {
        calls,
        async query(sql: string) {
          calls.push(sql);
          return {
            columns: ["name", "__dbstudio_geojson", "__dbstudio_srid"],
            rows: [{
              name: "A",
              __dbstudio_geojson: JSON.stringify({
                type: "Polygon",
                coordinates: [[[500000, 4000000], [510000, 4000000], [510000, 4010000], [500000, 4010000], [500000, 4000000]]],
              }),
              __dbstudio_srid: 4547,
            }],
          };
        },
        async close() {},
      };
    });
    let turn = 0;
    const events: AgentRunEvent[] = [];
    const manager = new GisAgentSessionManager({
      dataDirectory,
      env,
      modelClient: async () => {
        turn += 1;
        if (turn === 1) {
          return {
            content: "数据库内裁剪",
            toolCalls: [toolCall("c1", "gis_clip", { inputHandle: "L1", maskHandle: "L2" })],
          };
        }
        return { content: "完成", toolCalls: [] };
      },
      resolveConnection: async (connectionId: string) => connectionId === "pg-ro" ? connection : undefined,
      inspectPostgresTable: inspectSpy as never,
      createPostgisExecutor: executorFactory as never,
      onEvent: (_sessionId, event) => events.push(event),
    });
    await manager.createSession({
      sessionId: "postgis-session",
      authorizedConnections: { "pg-ro": { mode: "read_only", allowedSchemas: ["gis"] } },
    });
    const addedRoads = await manager.addPostgisTable("postgis-session", {
      connectionId: "pg-ro", schema: "gis", tableName: "roads",
    });
    expect(addedRoads.added).toMatchObject({
      handleId: "L1",
      kind: "postgis_table",
      connectionId: "pg-ro",
      schema: "gis",
      tableName: "roads",
      displayName: "gis.roads",
      metadata: { geometryType: "Polygon", crsCode: "EPSG:4547", crsUnit: "meter", geometryColumn: "geom" },
    });
    expect(addedRoads.added).not.toHaveProperty("resolvedPath");
    const addedDistricts = await manager.addPostgisTable("postgis-session", {
      connectionId: "pg-ro", schema: "gis", tableName: "districts",
    });
    expect(addedDistricts.added.handleId).toBe("L2");
    expect(addedDistricts.scope.activeInputs).toHaveLength(2);
    expect(inspectSpy).toHaveBeenCalledWith("gis.roads", connection);

    await expect(manager.addPostgisTable("postgis-session", {
      connectionId: "unknown-conn", schema: "gis", tableName: "roads",
    })).rejects.toMatchObject({ code: "CONNECTION_NOT_AUTHORIZED" });
    await expect(manager.addPostgisTable("postgis-session", {
      connectionId: "pg-ro", schema: "secret", tableName: "roads",
    })).rejects.toMatchObject({ code: "SCHEMA_NOT_AUTHORIZED" });

    // Dynamic authorization update & revoke on active session.
    const upgraded = manager.authorizeConnection("postgis-session", {
      connectionId: "pg-ro",
      mode: "read_write",
      allowedSchemas: ["gis", "public"],
    });
    expect(upgraded.scope.authorizedConnections["pg-ro"]).toEqual({
      mode: "read_write",
      allowedSchemas: ["gis", "public"],
    });
    const revoked = manager.revokeConnection("postgis-session", "pg-ro");
    expect(revoked.scope.authorizedConnections["pg-ro"]).toBeUndefined();
    // Re-authorize read_only for the subsequent pushdown run test.
    manager.authorizeConnection("postgis-session", {
      connectionId: "pg-ro",
      mode: "read_only",
      allowedSchemas: ["gis"],
    });

    const { runId } = await manager.startRun({
      sessionId: "postgis-session",
      prompt: "在数据库内裁剪",
      autoApproveTempSteps: true,
    });
    await manager.waitForRun(runId);
    manager.flushEvents();
    const snapshot = manager.getRunSnapshot(runId);
    expect(snapshot.status).toBe("completed");
    expect(snapshot.plan[0]).toMatchObject({ toolName: "gis_clip", status: "completed", outputHandle: "T1" });
    expect(executorFactory).toHaveBeenCalledTimes(1);
    expect(events.some((event) => event.type === "log_chunk" && event.source === "sql" && event.text.includes("ST_Intersection"))).toBe(true);
    expect(JSON.stringify(events)).not.toContain("sidecar-secret");
    expect(snapshot.finalOutputs.map((handle) => handle.handleId)).toContain("T1");
    await manager.dispose();
  }, 300_000);

  it("registers raster inputs, previews raster/vector layers, and exports converted formats", async () => {
    const dataDirectory = path.join(root, "data-raster");
    mkdirSync(dataDirectory, { recursive: true });
    const ascPath = path.join(root, "dem.asc");
    writeFileSync(ascPath, "ncols 4\nnrows 4\nxllcorner 100\nyllcorner 30\ncellsize 1\nNODATA_value -9999\n1 2 3 4\n5 6 7 8\n9 10 11 12\n13 14 15 16\n");
    const manager = new GisAgentSessionManager({ dataDirectory, env });
    const created = await manager.createSession({ sessionId: "raster-session", files: [ascPath, fixture] });
    expect(created.scope.sessionTempDir).toBe(path.join(dataDirectory, "gis-agent-sessions", "raster-session", "tmp"));
    expect(created.scope.activeInputs[0]).toMatchObject({
      handleId: "L1",
      displayName: "dem.asc",
      metadata: { geometryType: "Raster", raster: { width: 4, height: 4, bandCount: 1 } },
    });

    const rasterPreview = await manager.previewLayer("raster-session", "L1");
    expect(rasterPreview.kind).toBe("raster");
    expect((rasterPreview.rasterPreview as { dataUrl: string }).dataUrl).toMatch(/^data:image\/png;base64,/);
    expect(rasterPreview.bbox).toEqual([100, 30, 104, 34]);
    const vectorPreview = await manager.previewLayer("raster-session", "L2", { limit: 10 });
    expect(vectorPreview.kind).toBe("vector");
    expect((vectorPreview.vectorPreview as { features: unknown[] }).features).toHaveLength(1);

    const tifPath = path.join(root, "exported-dem.tif");
    expect(await manager.exportLayer("raster-session", "L1", tifPath)).toEqual({ path: tifPath, handleId: "L1" });
    expect(["49492a00", "4d4d002a"]).toContain(readFileSync(tifPath).subarray(0, 4).toString("hex"));
    const gpkgPath = path.join(root, "exported-roads.gpkg");
    expect(await manager.exportLayer("raster-session", "L2", gpkgPath)).toEqual({ path: gpkgPath, handleId: "L2" });
    expect(existsSync(gpkgPath)).toBe(true);
    await manager.dispose();
  }, 300_000);

  it("clips a raster with a vector mask through the agent and previews/exports the temporary raster layer", async () => {
    const suffix = process.platform === "win32" ? ".exe" : "";
    const translateExe = path.join(gdalBin, `gdal_translate${suffix}`);
    const warpExe = path.join(gdalBin, `gdalwarp${suffix}`);
    if (!existsSync(translateExe) || !existsSync(warpExe)) return;
    const dataDirectory = path.join(root, "data-raster-clip");
    mkdirSync(dataDirectory, { recursive: true });
    const ascPath = path.join(root, "dem-clip.asc");
    writeFileSync(ascPath, "ncols 4\nnrows 4\nxllcorner 100\nyllcorner 30\ncellsize 1\nNODATA_value -9999\n1 2 3 4\n5 6 7 8\n9 10 11 12\n13 14 15 16\n");
    const tifPath = path.join(root, "dem-clip.tif");
    execFileSync(translateExe, ["-q", "-a_srs", "EPSG:4326", ascPath, tifPath], {
      env: resolveGdalRuntimeEnvironment(env),
    });
    const maskPath = path.join(root, "mask.geojson");
    writeFileSync(maskPath, JSON.stringify({
      type: "FeatureCollection",
      features: [{
        type: "Feature",
        properties: { name: "mask" },
        geometry: { type: "Polygon", coordinates: [[[101, 31], [103, 31], [103, 33], [101, 33], [101, 31]]] },
      }],
    }));
    let turn = 0;
    const manager = new GisAgentSessionManager({
      dataDirectory,
      env,
      modelClient: async () => {
        turn += 1;
        if (turn === 1) {
          return {
            content: "裁剪栅格",
            toolCalls: [toolCall("c1", "gis_clip", { inputHandle: "L1", maskHandle: "L2" })],
          };
        }
        return { content: "完成", toolCalls: [] };
      },
    });
    await manager.createSession({ sessionId: "raster-clip-session", files: [tifPath, maskPath] });
    const { runId } = await manager.startRun({ sessionId: "raster-clip-session", prompt: "用掩膜裁剪 DEM", autoApproveTempSteps: true });
    await manager.waitForRun(runId);
    const snapshot = manager.getRunSnapshot(runId);
    expect(snapshot.status).toBe("completed");
    expect(snapshot.finalOutputs.map((handle) => handle.handleId)).toContain("T1");
    const tempHandle = snapshot.finalOutputs.find((handle) => handle.handleId === "T1")!;
    expect(tempHandle.displayName).toBe("T1_raster_clip.tif");
    expect(tempHandle.metadata).toMatchObject({ geometryType: "Raster", crsCode: "EPSG:4326" });
    expect(tempHandle.metadata.raster?.width).toBeGreaterThan(0);
    expect(tempHandle.metadata.raster?.height).toBeGreaterThan(0);
    const descriptor = manager.describeLayer("raster-clip-session", "T1");
    expect(descriptor.kind).toBe("raster");
    expect(descriptor.path.startsWith(path.join(dataDirectory, "gis-agent-sessions", "raster-clip-session", "tmp"))).toBe(true);
    const tempPreview = await manager.previewLayer("raster-clip-session", "T1");
    expect(tempPreview.kind).toBe("raster");
    expect((tempPreview.rasterPreview as { dataUrl: string }).dataUrl).toMatch(/^data:image\/png;base64,/);
    const exportedPath = path.join(root, "clip-exported.tif");
    expect(await manager.exportLayer("raster-clip-session", "T1", exportedPath)).toEqual({ path: exportedPath, handleId: "T1" });
    expect(readFileSync(exportedPath).subarray(0, 4).toString("hex")).toMatch(/^(49492a00|4d4d002a)$/);
    await manager.dispose();
  }, 300_000);

  it("runs local raster terrain analysis through the agent and previews/exports the temporary raster", async () => {
    const suffix = process.platform === "win32" ? ".exe" : "";
    const translateExe = path.join(gdalBin, `gdal_translate${suffix}`);
    const demExe = path.join(gdalBin, `gdaldem${suffix}`);
    if (!existsSync(translateExe) || !existsSync(demExe)) return;
    const dataDirectory = path.join(root, "data-raster-terrain");
    mkdirSync(dataDirectory, { recursive: true });
    const ascPath = path.join(root, "dem-terrain.asc");
    writeFileSync(ascPath, "ncols 4\nnrows 4\nxllcorner 0\nyllcorner 0\ncellsize 100\nNODATA_value -9999\n100 110 120 130\n110 120 130 140\n120 130 140 150\n130 140 150 160\n");
    const tifPath = path.join(root, "dem-terrain.tif");
    execFileSync(translateExe, ["-q", "-of", "GTiff", "-a_srs", "EPSG:3857", ascPath, tifPath], {
      env: resolveGdalRuntimeEnvironment(env),
    });
    let turn = 0;
    const manager = new GisAgentSessionManager({
      dataDirectory,
      env,
      modelClient: async () => {
        turn += 1;
        if (turn === 1) {
          return {
            content: "计算坡度",
            toolCalls: [toolCall("c1", "gis_raster_terrain", { sourceHandle: "L1", mode: "slope", percent: true })],
          };
        }
        return { content: "完成", toolCalls: [] };
      },
    });
    await manager.createSession({ sessionId: "raster-terrain-session", files: [tifPath] });
    const { runId } = await manager.startRun({ sessionId: "raster-terrain-session", prompt: "计算 DEM 坡度", autoApproveTempSteps: true });
    await manager.waitForRun(runId);
    const snapshot = manager.getRunSnapshot(runId);
    expect(snapshot.status).toBe("completed");
    expect(snapshot.plan[0]).toMatchObject({ toolName: "gis_raster_terrain", status: "completed", outputHandle: "T1" });
    expect(snapshot.finalOutputs.map((handle) => handle.handleId)).toContain("T1");
    const tempHandle = snapshot.finalOutputs.find((handle) => handle.handleId === "T1")!;
    expect(tempHandle.displayName).toBe("T1_raster_terrain.tif");
    expect(tempHandle.metadata).toMatchObject({ geometryType: "Raster", crsCode: "EPSG:3857" });
    expect(tempHandle.metadata.raster?.width).toBe(4);
    const preview = await manager.previewLayer("raster-terrain-session", "T1");
    expect(preview.kind).toBe("raster");
    expect((preview.rasterPreview as { dataUrl: string }).dataUrl).toMatch(/^data:image\/png;base64,/);
    const exportedPath = path.join(root, "slope-exported.tif");
    expect(await manager.exportLayer("raster-terrain-session", "T1", exportedPath)).toEqual({ path: exportedPath, handleId: "T1" });
    expect(readFileSync(exportedPath).subarray(0, 4).toString("hex")).toMatch(/^(49492a00|4d4d002a)$/);
    await manager.dispose();
  }, 300_000);

  it("requires a configured chat model when no custom client is injected", async () => {
    const dataDirectory = path.join(root, "data-model");
    mkdirSync(dataDirectory, { recursive: true });
    const manager = new GisAgentSessionManager({
      dataDirectory,
      env,
      resolveModelClient: async () => undefined,
    });
    await manager.createSession({ sessionId: "model-session", files: [fixture] });
    await expect(manager.startRun({ sessionId: "model-session", prompt: "检查" }))
      .rejects.toThrow(/未配置可用的 AI 对话模型/);
    await manager.dispose();
  }, 300_000);

  it("persists harness memory (turn, lineage) to harness-memory.json and restores it for a reopened session", async () => {
    const dataDirectory = path.join(root, "data-harness-memory");
    mkdirSync(dataDirectory, { recursive: true });
    let calls = 0;
    const modelClient: AgentModelClient = async () => {
      calls += 1;
      if (calls === 1) {
        return {
          content: "空间 SQL",
          toolCalls: [toolCall("c1", "gis_spatial_sql", { sourceHandle: "L1", sql: "SELECT * FROM L1 WHERE value > 5" })],
        };
      }
      return { content: "已完成查询。", toolCalls: [] };
    };
    const manager = new GisAgentSessionManager({ dataDirectory, env, modelClient });
    await manager.createSession({ sessionId: "harness-persist", files: [fixture] });
    const { runId } = await manager.startRun({ sessionId: "harness-persist", prompt: "空间 SQL 查询", autoApproveTempSteps: true });
    await manager.waitForRun(runId);

    const memoryFile = path.join(dataDirectory, "gis-agent-sessions", "harness-persist", "harness-memory.json");
    await vi.waitFor(() => expect(existsSync(memoryFile)).toBe(true), { timeout: 5_000 });
    const snapshot = JSON.parse(readFileSync(memoryFile, "utf8")) as {
      turnMemory: Array<{ status: string }>;
      handleLineage: Array<{ handleId: string; tier: string }>;
    };
    expect(snapshot.turnMemory.at(-1)?.status).toBe("completed");
    expect(snapshot.handleLineage.find((node) => node.handleId === "T1")?.tier).toBe("T2_SPATIAL_SQL");
    const live = manager.getSessionHarnessState("harness-persist");
    expect(live.lineage.some((node) => node.handleId === "T1")).toBe(true);
    const compiled = manager.compileLineageToTemplate("harness-persist", { name: "空间 SQL 血缘模板", targetHandle: "T1" });
    expect(compiled.steps.map((step) => step.toolName)).toEqual(["gis_spatial_sql"]);
    expect(compiled.steps[0]?.inputHandles).toContain("L1");

    await manager.dispose();
    const reopened = new GisAgentSessionManager({ dataDirectory, env });
    await reopened.createSession({ sessionId: "harness-persist", files: [fixture] });
    const restored = reopened.getSessionHarnessState("harness-persist");
    expect(restored.turnMemory.length).toBeGreaterThan(0);
    expect(restored.lineage.some((node) => node.handleId === "T1" && node.tier === "T2_SPATIAL_SQL")).toBe(true);
    expect(reopened.extractCleanLineage("harness-persist", "T1").map((node) => node.handleId)).toContain("T1");
    await reopened.dispose();
  }, 300_000);

  it("normalizes projected layer preview geometry to EPSG:4326 so mixed-CRS overlays keep a sane extent", async () => {
    const dataDirectory = path.join(root, "data-preview-crs");
    mkdirSync(dataDirectory, { recursive: true });
    const line = path.join(root, "preview-line.geojson");
    writeFileSync(line, JSON.stringify({
      type: "FeatureCollection",
      features: [{
        type: "Feature",
        properties: { name: "line" },
        geometry: { type: "LineString", coordinates: [[116, 39], [117, 40]] },
      }],
    }));
    const projected = path.join(root, "preview-line-4547.gpkg");
    const gdal = new GdalService(env);
    await gdal.convert(line, projected, { targetCrs: "EPSG:4547", targetLayerName: "line_4547" });

    const manager = new GisAgentSessionManager({ dataDirectory, env });
    const created = await manager.createSession({ sessionId: "preview-crs", files: [line, projected] });
    expect(created.scope.activeInputs[0]?.metadata.crsUnit).toBe("degree");
    expect(created.scope.activeInputs[1]?.metadata.crsUnit).toBe("meter");

    const preview = await manager.previewLayer("preview-crs", "L2", { limit: 5 }) as {
      vectorPreview: { features: Array<{ geometry?: { type: string; coordinates: unknown } }> };
    };
    const geometry = preview.vectorPreview.features[0]?.geometry;
    expect(geometry?.type).toBe("LineString");
    const coordinates = geometry?.coordinates as number[][];
    expect(coordinates.length).toBeGreaterThan(0);
    for (const [lon, lat] of coordinates) {
      // Must stay in the original degree region (not tens of millions of UTM metres).
      expect(lon).toBeGreaterThan(115);
      expect(lon).toBeLessThan(118);
      expect(lat).toBeGreaterThan(38);
      expect(lat).toBeLessThan(41);
    }

    // Display normalization must not change the source layer's real metadata/CRS.
    const after = manager.getSession("preview-crs");
    expect(after.scope.activeInputs[1]?.metadata.crsCode).toBe("EPSG:4547");
    expect(after.scope.activeInputs[1]?.metadata.crsUnit).toBe("meter");
    await manager.dispose();
  }, 300_000);
});
