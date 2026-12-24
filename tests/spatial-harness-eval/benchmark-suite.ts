/**
 * #9 Spatial Eval Harness — Deterministic GIS Benchmark Suite
 *
 * Evaluates Spatial Harness capabilities objectively without subjective text
 * grading: CRS physics traps, BBox disjoint detection, zero-output & explosion
 * verification, Tier 2 Spatial SQL routing/security, Tier 3 sandboxed micro-op
 * scoring, multi-turn Paused-on-Error continuation, clean GP lineage pruning,
 * and #6 PrintJobSpec cartographic output.
 */

import {
  SpatialHarnessMemory,
  buildAutoStyle,
  buildPrintJobSpec,
  buildSessionManifests,
  buildSpatialManifest,
  evaluateMicroOpFeature,
  evaluateSpatialPreflight,
  validateMicroOpSpec,
  validateSafeSpatialSql,
  verifyPostflightHandle,
  type DatasetHandle,
  type MicroOpSpec,
  type SessionScope,
} from "../../packages/gis-agent/src/index.js";

export interface EvalCaseResult {
  id: string;
  category: string;
  name: string;
  passed: boolean;
  detail: string;
}

function mockHandle(
  handleId: "L1" | "L2" | "T1" | "T2" | "T3",
  overrides: Partial<DatasetHandle["metadata"]> & { kind?: DatasetHandle["kind"] } = {},
): DatasetHandle {
  return {
    handleId,
    kind: overrides.kind ?? (handleId.startsWith("T") ? "temp_layer" : "local_file"),
    displayName: `${handleId}.gpkg`,
    metadata: {
      driver: "GPKG",
      geometryType: overrides.geometryType ?? "Polygon",
      featureCount: overrides.featureCount ?? 100,
      crsCode: overrides.crsCode === undefined ? "EPSG:4326" : overrides.crsCode,
      crsUnit: overrides.crsUnit ?? "degree",
      bbox: overrides.bbox === undefined ? [116.2, 39.8, 116.5, 40.0] : overrides.bbox,
      fields: overrides.fields ?? [{ name: "score", type: "Real" }],
      encoding: overrides.encoding,
    },
  };
}

function mockScope(inputs: DatasetHandle[], temps: DatasetHandle[] = []): SessionScope {
  return {
    sessionId: "eval-session",
    createdAt: "2026-12-24T12:00:00Z",
    activeInputs: new Map(inputs.map((h) => [h.handleId, h])),
    tempLayers: new Map(temps.map((h) => [h.handleId, h])),
    allowedOutputDir: "/tmp/eval-out",
    sessionTempDir: "/tmp/eval-temp",
    authorizedConnections: {},
    allowOverwrite: false,
  };
}

export function runSpatialEvalSuite(): EvalCaseResult[] {
  const results: EvalCaseResult[] = [];

  // 1. CRS 4326 Metric Trap
  {
    const m = buildSpatialManifest(mockHandle("L1", { crsCode: "EPSG:4326", crsUnit: "degree" }));
    const decisions = evaluateSpatialPreflight("gis_buffer", [m]);
    const passed = decisions.some((d) => d.ruleCode === "CRS_METRIC_ON_4326" && d.action === "block_with_hint");
    results.push({
      id: "EVAL-01",
      category: "CRS_TRAP",
      name: "拦截 EPSG:4326 地理坐标系直接米级缓冲",
      passed,
      detail: passed ? "已触发 CRS_METRIC_ON_4326 拦截与重投影建议" : "未能拦截 4326 米级操作",
    });
  }

  // 2. Cross-layer SRID mismatch detection
  {
    const l1 = mockHandle("L1", { crsCode: "EPSG:4326", crsUnit: "degree" });
    const l2 = mockHandle("L2", { crsCode: "EPSG:3857", crsUnit: "meter" });
    const manifests = buildSessionManifests(mockScope([l1, l2]));
    const decisions = evaluateSpatialPreflight("gis_intersect", manifests);
    const passed =
      manifests[0]!.crossLayerWarnings.length > 0 &&
      decisions.some((d) => d.ruleCode === "SRID_MISMATCH");
    results.push({
      id: "EVAL-02",
      category: "CRS_TRAP",
      name: "跨图层 SRID 不一致预检与 Manifest 预警",
      passed,
      detail: passed ? "Manifest 与 Pre-flight 均检出 SRID_MISMATCH" : "未检出跨图层 SRID 冲突",
    });
  }

  // 3. Disjoint BBox pre-flight block
  {
    const l1 = mockHandle("L1", { crsCode: "EPSG:3857", crsUnit: "meter", bbox: [0, 0, 100, 100] });
    const l2 = mockHandle("L2", { crsCode: "EPSG:3857", crsUnit: "meter", bbox: [1000, 1000, 1200, 1200] });
    const manifests = buildSessionManifests(mockScope([l1, l2]));
    const decisions = evaluateSpatialPreflight("gis_clip", manifests);
    const passed = decisions.some((d) => d.ruleCode === "BBOX_DISJOINT");
    results.push({
      id: "EVAL-03",
      category: "SPATIAL_GUARD",
      name: "不相交 BBox 裁剪前阻断空算",
      passed,
      detail: passed ? "已触发 BBOX_DISJOINT 阻断" : "未阻断不相交裁剪",
    });
  }

  // 4. Post-flight Verifier: zero output failure
  {
    const out = buildSpatialManifest(mockHandle("T1", { crsCode: "EPSG:4547", crsUnit: "meter", featureCount: 0 }));
    const report = verifyPostflightHandle("gis_clip", 200, out);
    const passed = !report.passed && report.checks.some((c) => c.name === "feature_count" && c.status === "fail");
    results.push({
      id: "EVAL-04",
      category: "VERIFIER",
      name: "Post-flight 校验器捕获 0 要素异常产出",
      passed,
      detail: passed ? "0 要素产出已标记校验失败" : "漏报 0 要素异常",
    });
  }

  // 5. Post-flight Verifier: Cartesian join explosion warning
  {
    const out = buildSpatialManifest(mockHandle("T1", { crsCode: "EPSG:4547", crsUnit: "meter", featureCount: 50_000 }));
    const report = verifyPostflightHandle("gis_spatial_join", 100, out);
    const passed = report.checks.some((c) => c.name === "feature_count" && c.status === "warn");
    results.push({
      id: "EVAL-05",
      category: "VERIFIER",
      name: "Post-flight 校验器预警空间连接 100x 要素膨胀",
      passed,
      detail: passed ? "已触发 feature_count 暴涨预警" : "未触发膨胀预警",
    });
  }

  // 6. Tier 2 Spatial SQL local zero-DB routing & injection block
  {
    const ctePlan = validateSafeSpatialSql(
      "WITH top3 AS (SELECT id, score, ROW_NUMBER() OVER (ORDER BY score DESC) AS rn FROM L1) SELECT * FROM top3 WHERE rn <= 3",
      false,
      ["L1"],
    );
    let blockedInjection = false;
    try {
      validateSafeSpatialSql("SELECT * FROM L1; DROP TABLE L1", false, ["L1"]);
    } catch {
      blockedInjection = true;
    }
    const passed = ctePlan.engine === "local_ogr_sqlite" && ctePlan.usesCte && blockedInjection;
    results.push({
      id: "EVAL-06",
      category: "TIER2_SQL",
      name: "Tier 2 无外部数据库走嵌入式 SQLite 且阻断 DDL/多语句注入",
      passed,
      detail: passed ? "CTE 路由至 local_ogr_sqlite 且成功拦截 DROP" : "SQL 路由或安全拦截异常",
    });
  }

  // 7. Tier 3 Sandboxed Micro-Op parcel suitability scoring
  {
    const spec: MicroOpSpec = {
      name: "地铁地块适宜性打分",
      outputField: "suitability_score",
      baseValue: 40,
      rules: [
        { kind: "linear_decay", field: "dist_metro_m", fullScoreWithin: 500, stepSize: 100, decayPerStep: 5, maxPoints: 40 },
        { kind: "slenderness_penalty", maxRatio: 3.0, delta: -20 },
      ],
      clampMin: 0,
      clampMax: 100,
      keepMinValue: 60,
    };
    validateMicroOpSpec(spec);
    const good = evaluateMicroOpFeature(spec, { dist_metro_m: 450 }, { area: 10_000, perimeter: 400, length: 0, vertexCount: 5 });
    const strip = evaluateMicroOpFeature(spec, { dist_metro_m: 700 }, { area: 1_000, perimeter: 400, length: 0, vertexCount: 5 });
    const passed = good.value === 80 && good.keep && strip.value === 50 && !strip.keep;
    results.push({
      id: "EVAL-07",
      category: "TIER3_MICRO_OP",
      name: "Tier 3 沙箱微算子分段衰减打分与细长条带惩罚",
      passed,
      detail: passed ? `紧凑地块=${good.value}(保留), 细长地块=${strip.value}(过滤)` : "微算子计算不符合预期",
    });
  }

  // 8. Multi-turn Paused-on-Error continuation & handle preservation
  {
    const memory = new SpatialHarnessMemory();
    const scope = mockScope([mockHandle("L1")], [mockHandle("T1", { crsCode: "EPSG:4547", crsUnit: "meter" })]);
    memory.recordFailure({
      failedStepId: "s3",
      stepTitle: "空间裁剪",
      tier: "T1_NATIVE",
      toolName: "gis_clip",
      inputHandles: ["T1", "L2"],
      params: {},
      errorCode: "TOPOLOGY_ERROR",
      errorMessage: "Self-intersection",
      preservedHandles: ["T1"],
      remainingStepIds: ["s4"],
      autoRepairAttempts: 0,
    });
    const ctx = memory.formatPromptContext(scope);
    const passed = ctx.includes("Paused-on-Error") && ctx.includes("T1") && ctx.includes("Self-intersection");
    results.push({
      id: "EVAL-08",
      category: "MULTI_TURN_MEMORY",
      name: "Paused-on-Error 失败现场保留前序中间句柄并注入下轮上下文",
      passed,
      detail: passed ? "下轮上下文完整保留 T1 与失败现场" : "失败现场上下文丢失",
    });
  }

  // 9. Clean GP Lineage Pruning
  {
    const memory = new SpatialHarnessMemory();
    memory.registerLineage({ handleId: "T1", stepId: "s1", stepTitle: "重投影", toolName: "gis_reproject", tier: "T1_NATIVE", parentHandles: ["L1"], params: {}, succeeded: true });
    memory.registerLineage({ handleId: "T2_fail", stepId: "s2f", stepTitle: "失败叠加", toolName: "gis_clip", tier: "T1_NATIVE", parentHandles: ["T1"], params: {}, succeeded: false });
    memory.registerLineage({ handleId: "T2", stepId: "s2", stepTitle: "修复几何", toolName: "gis_fix_geometry", tier: "T1_NATIVE", parentHandles: ["T1"], params: {}, succeeded: true });
    memory.registerLineage({ handleId: "T3", stepId: "s3", stepTitle: "裁剪", toolName: "gis_clip", tier: "T1_NATIVE", parentHandles: ["T2", "L2"], params: {}, succeeded: true });
    const cleanIds = memory.extractCleanLineageSteps("T3").map((n) => n.handleId);
    const passed = JSON.stringify(cleanIds) === JSON.stringify(["T1", "T2", "T3"]);
    results.push({
      id: "EVAL-09",
      category: "GP_COMPILATION",
      name: "血缘回溯自动剪枝失败分支生成干净 GP 路径",
      passed,
      detail: passed ? `干净路径: ${cleanIds.join(" -> ")}` : `路径剪枝异常: ${cleanIds.join(",")}`,
    });
  }

  // 10. #6 Cartography PrintJobSpec generation
  {
    const m = buildSpatialManifest(mockHandle("T2", { crsCode: "EPSG:4326", crsUnit: "degree", fields: [{ name: "suitability_score", type: "Real" }] }));
    const style = buildAutoStyle(m, undefined, "suitability");
    const spec = buildPrintJobSpec({
      title: "选址适宜性评价专题图",
      bbox: [116.2, 39.8, 116.5, 40.0],
      styles: [style],
      dpi: 300,
      format: "png",
      basemap: "carto_dark",
      outputPath: "/tmp/eval-out/suitability_300dpi.png",
    });
    const passed =
      spec.page.dpi === 300 &&
      spec.layout.showLegend &&
      spec.layout.showScaleBar &&
      spec.layout.showNorthArrow &&
      spec.layers[0]?.style.fieldName === "suitability_score";
    results.push({
      id: "EVAL-10",
      category: "CARTOGRAPHY",
      name: "基于空间指纹自动分级设色并生成 300 DPI PrintJobSpec",
      passed,
      detail: passed ? "PrintJobSpec 完整包含图例/比例尺/指北针与专题字段" : "PrintJobSpec 生成不完整",
    });
  }

  return results;
}
