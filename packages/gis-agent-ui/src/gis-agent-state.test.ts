import { describe, expect, it } from "vitest";
import type { AgentRunEvent, EditableFieldSpec } from "@db-studio/gis-agent";
import {
  MAX_LOG_LINES,
  MAX_RENDERED_LOG_LINES,
  activeHandleSummary,
  buildCheckpointDecision,
  createInitialGisAgentState,
  filterGisAgentLogs,
  findCopyableOgrCommand,
  formatGisAgentLogLine,
  reduceGisAgentEvent,
  renderableLogTail,
  shortCrsLabel,
  type PendingGisCheckpoint,
} from "./gis-agent-state";

function event<T extends AgentRunEvent["type"]>(type: T, payload: Omit<Extract<AgentRunEvent, { type: T }>, "type" | "timestamp">): Extract<AgentRunEvent, { type: T }> {
  return { type, timestamp: "2026-01-01T00:00:00.000Z", ...payload } as Extract<AgentRunEvent, { type: T }>;
}

describe("GIS Agent UI state reducer", () => {
  it("tracks plan, progress, checkpoints, logs and final outputs from AgentRunEvents", () => {
    let state = createInitialGisAgentState();
    state = reduceGisAgentEvent(state, event("run_started", { runId: "run-1", sessionId: "s1" }));
    expect(state.running).toBe(true);
    state = reduceGisAgentEvent(state, event("plan_updated", {
      runId: "run-1",
      steps: [{ stepId: "step-1", title: "裁剪", toolName: "gis_clip", risk: "L2", status: "pending", inputHandles: ["L1", "L2"] }],
    }));
    state = reduceGisAgentEvent(state, event("step_started", { runId: "run-1", stepId: "step-1", title: "裁剪", toolName: "gis_clip" }));
    expect(state.plan[0]).toMatchObject({ status: "running", toolName: "gis_clip" });
    state = reduceGisAgentEvent(state, event("step_progress", { runId: "run-1", stepId: "step-1", percent: 45 }));
    expect(state.plan[0]?.percent).toBe(45);
    state = reduceGisAgentEvent(state, event("tool_called", {
      runId: "run-1", stepId: "step-1", toolName: "gis_clip", sanitizedArgs: { inputHandle: "L1", maskHandle: "L2" },
    }));
    expect(state.plan[0]?.args).toEqual({ inputHandle: "L1", maskHandle: "L2" });
    state = reduceGisAgentEvent(state, event("tool_result", {
      runId: "run-1", stepId: "step-1", outputHandle: "T1", durationMs: 120, summary: "裁剪完成", warnings: ["w"],
    }));
    expect(state.plan[0]).toMatchObject({ status: "completed", outputHandle: "T1", durationMs: 120, summary: "裁剪完成", warnings: ["w"] });

    state = reduceGisAgentEvent(state, event("checkpoint_requested", {
      runId: "run-1", checkpointId: "cp-1", kind: "risk_confirmation", title: "确认导出",
      editableSchema: [{ key: "outputFilename", label: "输出文件", type: "text", value: "roads.gpkg" }],
      warnings: ["Shapefile 风险"],
    }));
    expect(state.pendingCheckpoints).toHaveLength(1);
    state = reduceGisAgentEvent(state, event("log_chunk", { runId: "run-1", stepId: "step-1", level: "info", source: "gdal", text: "ogr2ogr -f GPKG out.gpkg in.geojson" }));
    expect(state.logs).toHaveLength(1);
    state = reduceGisAgentEvent(state, event("checkpoint_resolved", { runId: "run-1", checkpointId: "cp-1", decision: "modified" }));
    expect(state.pendingCheckpoints).toHaveLength(0);

    state = reduceGisAgentEvent(state, event("run_completed", {
      runId: "run-1",
      finalOutputs: [{
        handleId: "T1", kind: "temp_layer", displayName: "T1_clip.gpkg",
        metadata: { driver: "GPKG", geometryType: "Polygon", featureCount: 2, crsCode: "EPSG:4326", crsUnit: "degree", bbox: null, fields: [] },
      }],
      durationMs: 500,
    }));
    expect(state.running).toBe(false);
    expect(state.finalOutputs.map((handle) => handle.handleId)).toEqual(["T1"]);
    expect(state.lastMessage).toContain("运行完成");
  });

  it("keeps the live log ring buffer bounded at 5000 lines and renders only the tail", () => {
    let state = createInitialGisAgentState();
    state = reduceGisAgentEvent(state, event("run_started", { runId: "run-2", sessionId: "s1" }));
    for (let index = 0; index < MAX_LOG_LINES + 250; index += 1) {
      state = reduceGisAgentEvent(state, event("log_chunk", {
        runId: "run-2", level: "warn", source: "gdal", text: `line-${index}`,
      }));
    }
    expect(state.logs).toHaveLength(MAX_LOG_LINES);
    expect(state.logs[0]!.text).toBe("line-250");
    expect(state.logs.at(-1)!.text).toBe(`line-${MAX_LOG_LINES + 249}`);
    expect(state.logSequence).toBe(MAX_LOG_LINES + 250);
    const tail = renderableLogTail(state.logs);
    expect(tail).toHaveLength(MAX_RENDERED_LOG_LINES);
    expect(tail.at(-1)!.text).toBe(`line-${MAX_LOG_LINES + 249}`);
  });

  it("filters logs by step, level, source and search text and extracts copyable ogr2ogr commands", () => {
    const state = [
      { id: 1, timestamp: "t", level: "info" as const, source: "agent" as const, text: "开始" },
      { id: 2, timestamp: "t", level: "warn" as const, source: "guard" as const, text: "CRS 护栏提示", stepId: "step-1" },
      { id: 3, timestamp: "t", level: "debug" as const, source: "gdal" as const, text: "ogr2ogr -f GPKG out.gpkg in.geojson", stepId: "step-1" },
      { id: 4, timestamp: "t", level: "debug" as const, source: "sql" as const, text: "[SQLite/SpatiaLite] SELECT ST_Area(geom) FROM src", stepId: "step-2" },
    ];
    expect(filterGisAgentLogs(state, { stepId: "step-1" })).toHaveLength(2);
    expect(filterGisAgentLogs(state, { level: "warn" }).map((line) => line.id)).toEqual([2]);
    expect(filterGisAgentLogs(state, { source: "sql" }).map((line) => line.id)).toEqual([4]);
    expect(filterGisAgentLogs(state, { search: "ST_AREA" }).map((line) => line.id)).toEqual([4]);
    expect(findCopyableOgrCommand(state)).toBe("ogr2ogr -f GPKG out.gpkg in.geojson");
    expect(formatGisAgentLogLine(state[1]!)).toContain("[GUARD] WARN");
  });

  it("builds approved/modified/rejected checkpoint decisions from editable fields", () => {
    const fields: EditableFieldSpec[] = [
      { key: "outputFilename", label: "输出文件", type: "text", value: "roads.shp", required: true },
      { key: "targetFormat", label: "格式", type: "select", value: "shp", options: [{ label: "Shapefile", value: "shp" }, { label: "GeoPackage", value: "gpkg" }] },
      { key: "distanceMeters", label: "距离", type: "number", value: 1000 },
      { key: "makeValid", label: "修复几何", type: "boolean", value: false },
    ];
    const checkpoint: PendingGisCheckpoint = {
      runId: "run-1", checkpointId: "cp-2", kind: "risk_confirmation", title: "确认导出", editableSchema: fields,
      options: [{ id: "continue", label: "继续" }],
    };
    expect(buildCheckpointDecision(checkpoint, "approve", {})).toEqual({ checkpointId: "cp-2", decision: "approved" });
    expect(buildCheckpointDecision(checkpoint, "approve", {
      outputFilename: "roads.shp", targetFormat: "shp", distanceMeters: "1000", makeValid: false,
    })).toEqual({ checkpointId: "cp-2", decision: "approved" });
    const modified = buildCheckpointDecision(checkpoint, "option", {
      outputFilename: "roads.gpkg", targetFormat: "gpkg", distanceMeters: "1500", makeValid: "true",
    }, "continue");
    expect(modified).toEqual({
      checkpointId: "cp-2",
      decision: "modified",
      modifiedArgs: { outputFilename: "roads.gpkg", targetFormat: "gpkg", distanceMeters: 1500, makeValid: true },
      optionId: "continue",
    });
    expect(buildCheckpointDecision(checkpoint, "reject")).toEqual({ checkpointId: "cp-2", decision: "rejected" });
  });

  it("formats active layer handle labels and error states", () => {
    expect(activeHandleSummary({
      handleId: "L1", displayName: "roads.shp",
      metadata: { geometryType: "LineString", crsCode: "EPSG:4326", featureCount: 12480 },
    })).toBe("L1: roads.shp · LineString · EPSG:4326 · 12,480 要素");
    const wkt = 'GEOGCRS["WGS 84",DATUM["World Geodetic System 1984",ELLIPSOID["WGS 84",6378137,298.257223563,LENGTHUNIT["metre",1]]],CS[ellipsoidal,2],ID["EPSG",4326]]';
    expect(shortCrsLabel(wkt)).toBe("EPSG:4326");
    expect(shortCrsLabel('PROJCRS["CGCS2000 / 3-degree Gauss-Kruger zone 35",AUTHORITY["EPSG","4527"]]')).toBe("EPSG:4527");
    const mapInfoWkt = 'GEOGCRS["unnamed",DATUM["World Geodetic System 1984",ELLIPSOID["WGS 84",6378137,298.257223563,LENGTHUNIT["metre",1,ID["EPSG",9001]]]],PRIMEM["Greenwich",0,ANGLEUNIT["degree",0.0174532925199433,ID["EPSG",9122]]],CS[ellipsoidal,2],AXIS["latitude",north,ORDER[1],ANGLEUNIT["degree",0.0174532925199433,ID["EPSG",9122]]],AXIS["longitude",east,ORDER[2],ANGLEUNIT["degree",0.0174532925199433,ID["EPSG",9122]]]]';
    expect(shortCrsLabel(mapInfoWkt)).toBe("EPSG:4326");
    expect(shortCrsLabel(null)).toBe("CRS 未知");
    expect(activeHandleSummary({
      handleId: "L2", displayName: "t_gis_county.tab",
      metadata: { geometryType: "Polygon", crsCode: wkt, featureCount: 193 },
    })).toBe("L2: t_gis_county.tab · Polygon · EPSG:4326 · 193 要素");
    let state = reduceGisAgentEvent(createInitialGisAgentState(), event("run_started", { runId: "r", sessionId: "s" }));
    state = reduceGisAgentEvent(state, event("run_aborted", { runId: "r", reason: "用户停止" }));
    expect(state).toMatchObject({ running: false, error: "已中止：用户停止" });
    state = reduceGisAgentEvent(state, event("run_failed", { runId: "r", error: "boom", recoverable: true }));
    expect(state).toMatchObject({ running: false, error: "boom" });
  });
});
