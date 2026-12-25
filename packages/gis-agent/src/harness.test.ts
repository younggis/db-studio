import { describe, expect, it } from "vitest";
import {
  SpatialHarnessMemory,
  buildSessionManifests,
  buildSpatialManifest,
  evaluateSpatialPreflight,
  verifyPostflightHandle,
} from "./harness.js";
import { buildAutoStyle, buildPrintJobSpec, renderThematicMapPng, renderThematicMapSvg } from "./cartography.js";
import type { DatasetHandle, SessionScope } from "./types.js";

function makeHandle(
  handleId: "L1" | "L2" | "T1" | "T2" | "T3",
  opts: {
    crsCode?: string | null;
    crsUnit?: "degree" | "meter" | "unknown";
    bbox?: [number, number, number, number] | null;
    featureCount?: number;
    kind?: DatasetHandle["kind"];
  } = {},
): DatasetHandle {
  return {
    handleId,
    kind: opts.kind ?? (handleId.startsWith("T") ? "temp_layer" : "local_file"),
    displayName: `${handleId}.gpkg`,
    metadata: {
      driver: "GPKG",
      geometryType: "Polygon",
      featureCount: opts.featureCount ?? 100,
      crsCode: opts.crsCode === undefined ? "EPSG:4326" : opts.crsCode,
      crsUnit: opts.crsUnit ?? "degree",
      bbox: opts.bbox === undefined ? [116.0, 39.0, 117.0, 40.0] : opts.bbox,
      fields: [{ name: "name", type: "String" }],
    },
  };
}

function makeScope(inputs: DatasetHandle[], temps: DatasetHandle[] = []): SessionScope {
  return {
    sessionId: "sess-1",
    createdAt: "2026-12-24T12:00:00Z",
    activeInputs: new Map(inputs.map((h) => [h.handleId, h])),
    tempLayers: new Map(temps.map((h) => [h.handleId, h])),
    allowedOutputDir: "/tmp/out",
    sessionTempDir: "/tmp/sess-1",
    authorizedConnections: {},
    allowOverwrite: false,
  };
}

describe("Spatial Harness P0 Core", () => {
  it("blocks metric buffer on EPSG:4326 with CRS_METRIC_ON_4326", () => {
    const m = buildSpatialManifest(makeHandle("L1", { crsCode: "EPSG:4326", crsUnit: "degree" }));
    const decisions = evaluateSpatialPreflight("gis_buffer", [m]);
    expect(decisions).toHaveLength(1);
    expect(decisions[0]!.action).toBe("block_with_hint");
    expect(decisions[0]!.ruleCode).toBe("CRS_METRIC_ON_4326");
  });

  it("detects cross-layer SRID mismatch and BBox disjoint in manifests & preflight", () => {
    const l1 = makeHandle("L1", { crsCode: "EPSG:3857", crsUnit: "meter", bbox: [0, 0, 100, 100] });
    const l2 = makeHandle("L2", { crsCode: "EPSG:3857", crsUnit: "meter", bbox: [500, 500, 600, 600] });
    const manifests = buildSessionManifests(makeScope([l1, l2]));
    expect(manifests[0]!.crossLayerWarnings.some((w) => w.includes("BBox"))).toBe(true);

    const decisions = evaluateSpatialPreflight("gis_clip", manifests);
    expect(decisions.some((d) => d.ruleCode === "BBOX_DISJOINT")).toBe(true);
  });

  it("fails post-flight verification on zero output features", () => {
    const out = buildSpatialManifest(makeHandle("T1", { crsCode: "EPSG:4547", crsUnit: "meter", featureCount: 0 }));
    const report = verifyPostflightHandle("gis_intersect", 100, out);
    expect(report.passed).toBe(false);
    expect(report.checks.some((c) => c.name === "feature_count" && c.status === "fail")).toBe(true);
  });

  it("does not treat a raster featureCount placeholder of 0 as zero-output failure", () => {
    const raster = makeHandle("T1", { featureCount: 0 });
    raster.metadata.geometryType = "Raster";
    raster.metadata.raster = {
      width: 4,
      height: 4,
      bandCount: 1,
      bands: [],
    } as never;
    const manifest = buildSpatialManifest(raster);
    const report = verifyPostflightHandle("gis_raster_terrain", undefined, manifest);
    expect(report.passed).toBe(true);
    expect(report.checks.some((c) => c.name === "feature_count")).toBe(false);
  });

  it("preserves Paused-on-Error failure frame across turns and clears upon completion", () => {
    const memory = new SpatialHarnessMemory();
    const l1 = makeHandle("L1", { crsCode: "EPSG:4326", crsUnit: "degree" });
    const t1 = makeHandle("T1", { crsCode: "EPSG:4547", crsUnit: "meter", featureCount: 95 });
    const scope = makeScope([l1], [t1]);

    memory.recordFailure({
      failedStepId: "step-3",
      stepTitle: "裁剪图层",
      tier: "T1_NATIVE",
      toolName: "gis_clip",
      inputHandles: ["T1", "L2"],
      params: {},
      errorCode: "TOPOLOGY_ERROR",
      errorMessage: "Self-intersection detected",
      preservedHandles: ["T1"],
      remainingStepIds: ["step-4"],
      autoRepairAttempts: 0,
    });

    const promptCtx = memory.formatPromptContext(scope);
    expect(promptCtx).toContain("Paused-on-Error");
    expect(promptCtx).toContain("T1");
    expect(promptCtx).toContain("Self-intersection detected");

    memory.recordTurn({
      turnId: "run-2",
      userPrompt: "先修复几何再重新裁剪",
      summary: "已修复 T1 几何并完成裁剪输出 T2",
      createdHandles: ["T2"],
      status: "completed",
      timestamp: "2026-12-24T12:05:00Z",
    });

    expect(memory.getFailureFrame()).toBeUndefined();
    const nextCtx = memory.formatPromptContext(scope);
    expect(nextCtx).toContain("多轮会话记忆");
    expect(nextCtx).not.toContain("Paused-on-Error");
  });

  it("extracts clean lineage steps while pruning failed trial branches", () => {
    const memory = new SpatialHarnessMemory();
    memory.registerLineage({
      handleId: "T1",
      stepId: "s1",
      stepTitle: "重投影",
      toolName: "gis_reproject",
      tier: "T1_NATIVE",
      parentHandles: ["L1"],
      params: {},
      succeeded: true,
    });
    memory.registerLineage({
      handleId: "T2_bad",
      stepId: "s2_bad",
      stepTitle: "失败裁剪",
      toolName: "gis_clip",
      tier: "T1_NATIVE",
      parentHandles: ["T1"],
      params: {},
      succeeded: false,
    });
    memory.registerLineage({
      handleId: "T2",
      stepId: "s2",
      stepTitle: "修复几何",
      toolName: "gis_fix_geometry",
      tier: "T1_NATIVE",
      parentHandles: ["T1"],
      params: {},
      succeeded: true,
    });
    memory.registerLineage({
      handleId: "T3",
      stepId: "s3",
      stepTitle: "裁剪",
      toolName: "gis_clip",
      tier: "T1_NATIVE",
      parentHandles: ["T2", "L2"],
      params: {},
      succeeded: true,
    });

    const clean = memory.extractCleanLineageSteps("T3");
    expect(clean.map((n) => n.handleId)).toEqual(["T1", "T2", "T3"]);
  });

  it("renders real valid PNG and SVG thematic maps in Web runtime without native dependencies", () => {
    const m = buildSpatialManifest(makeHandle("T1", { crsCode: "EPSG:4326", crsUnit: "degree", bbox: [100, 30, 102, 32] }));
    const style = buildAutoStyle(m, undefined, "suitability");
    const spec = buildPrintJobSpec({
      title: "318国道专题缓冲图",
      bbox: [100, 30, 102, 32],
      extentCrs: "EPSG:4326",
      styles: [style],
      dpi: 96,
      format: "png",
      basemap: "osm_light",
      outputPath: "preview.png",
    });
    const layers = [
      {
        handleId: "T1",
        features: [
          {
            properties: { name: "seg-1" },
            geometry: {
              type: "Polygon",
              coordinates: [[[100.2, 30.2], [101.6, 30.2], [101.6, 31.6], [100.2, 31.6], [100.2, 30.2]]],
            },
          },
        ],
      },
    ];
    const png = renderThematicMapPng(spec, layers);
    expect(png.byteLength).toBeGreaterThan(200);
    // Standard PNG magic bytes: 89 50 4E 47 0D 0A 1A 0A
    expect(Array.from(png.subarray(0, 8))).toEqual([137, 80, 78, 71, 13, 10, 26, 10]);
    const svg = renderThematicMapSvg(spec, layers);
    expect(svg).toContain("<svg");
    expect(svg).toContain("<polygon");
    expect(svg).toContain("318国道专题缓冲图");
  });
});
