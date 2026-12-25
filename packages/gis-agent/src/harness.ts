/**
 * Spatial Harness core protocol, spatial perception (SpatialManifest),
 * pre-flight spatial physics guardrails, post-flight deterministic verifier,
 * multi-turn 3-layer memory, Paused-on-Error failure frames, and clean lineage
 * extraction for GP template compilation.
 *
 * Aligned 1-to-1 with `crates/gis-agent/src/harness.rs` per
 * `docs/spatial-harness-architecture-and-spec.md`.
 */

import type { DatasetHandle, DatasetHandleId, RiskLevel, SessionScope } from "./types.js";

export type ExecutionTier = "T1_NATIVE" | "T2_SPATIAL_SQL" | "T3_MICRO_OP" | "MAP_EXPORT";

/** Maps a tool name to its execution tier (mirrors the Rust `execution_tier_for_tool`). */
export function executionTierForTool(toolName: string): ExecutionTier {
  if (toolName === "gis_spatial_sql") return "T2_SPATIAL_SQL";
  if (toolName === "gis_micro_op") return "T3_MICRO_OP";
  if (
    toolName === "gis_map_auto_style" ||
    toolName === "gis_map_render_preview" ||
    toolName === "gis_map_export_highres"
  ) {
    return "MAP_EXPORT";
  }
  return "T1_NATIVE";
}

export interface ManifestCrs {
  epsg?: number;
  code?: string;
  unit: "degree" | "meter" | "unknown";
}

export interface ManifestEncoding {
  detected: string;
  suspicious: boolean;
}

export interface ManifestField {
  name: string;
  dataType: string;
  nullRate: number;
}

export interface SpatialManifest {
  handleId: string;
  displayName: string;
  sourceKind: "vector_file" | "raster_file" | "postgis_table" | "temp_layer";
  crs: ManifestCrs;
  bbox?: [number, number, number, number];
  geometryType?: string;
  featureCount?: number;
  invalidGeometryCount?: number;
  nullGeometryCount?: number;
  encoding?: ManifestEncoding;
  fields: ManifestField[];
  crossLayerWarnings: string[];
}

export type GuardrailAction = "allow" | "warn" | "require_approval" | "block_with_hint";

export interface GuardrailDecision {
  action: GuardrailAction;
  approvalLevel?: RiskLevel;
  ruleCode: string;
  message: string;
  suggestedFix?: string;
}

export type VerifierStatus = "pass" | "warn" | "fail";

export interface VerifierCheck {
  name: string;
  status: VerifierStatus;
  detail: string;
}

export interface VerifierReport {
  passed: boolean;
  checks: VerifierCheck[];
  previewImagePath?: string;
}

export interface FailureFrame {
  failedStepId: string;
  stepTitle: string;
  tier: ExecutionTier;
  toolName: string;
  inputHandles: string[];
  params: Record<string, unknown>;
  errorCode: string;
  errorMessage: string;
  preservedHandles: string[];
  remainingStepIds: string[];
  autoRepairAttempts: number;
}

export interface TurnMemoryEntry {
  turnId: string;
  userPrompt: string;
  summary: string;
  createdHandles: string[];
  status: "completed" | "paused_on_error" | "aborted";
  timestamp: string;
}

export interface HandleLineage {
  handleId: string;
  stepId: string;
  stepTitle: string;
  toolName: string;
  tier: ExecutionTier;
  parentHandles: string[];
  params: Record<string, unknown>;
  succeeded: boolean;
}

export type HarnessEvent =
  | { type: "manifest_ready"; manifest: SpatialManifest }
  | { type: "step_started"; stepId: string; tier: ExecutionTier; title: string; inputHandles: string[] }
  | { type: "guardrail_triggered"; stepId: string; decision: GuardrailDecision }
  | { type: "step_verified"; stepId: string; outputHandle?: string; report: VerifierReport }
  | { type: "paused_on_error"; frame: FailureFrame }
  | { type: "map_preview_ready"; stepId: string; imagePath: string; specSummary?: string }
  | { type: "turn_completed"; turnId: string; summary: string; activeHandles: string[] };

const METRIC_TOOLS = new Set([
  "gis_buffer",
  "gis_calc_geometry",
  "gis_split_lines",
  "gis_points_along_lines",
  "gis_create_grid",
  "gis_nearest_neighbor",
  "gis_simplify",
]);

const OVERLAY_TOOLS = new Set([
  "gis_clip",
  "gis_intersect",
  "gis_difference",
  "gis_spatial_join",
  "gis_spatial_filter",
  "gis_identity",
]);

export function parseEpsgCode(crsCode: string | null | undefined): number | undefined {
  if (!crsCode) return undefined;
  const upper = crsCode.trim().toUpperCase();
  const match = upper.match(/EPSG:(\d+)/);
  if (match) return Number(match[1]);
  if (upper.includes("4326")) return 4326;
  if (upper.includes("3857")) return 3857;
  return undefined;
}

export function bboxesOverlap(
  a: [number, number, number, number],
  b: [number, number, number, number],
): boolean {
  return a[0] <= b[2] && a[2] >= b[0] && a[1] <= b[3] && a[3] >= b[1];
}

export function buildSpatialManifest(handle: DatasetHandle): SpatialManifest {
  const sourceKind: SpatialManifest["sourceKind"] =
    handle.kind === "temp_layer"
      ? "temp_layer"
      : handle.kind === "postgis_table"
        ? "postgis_table"
        : handle.metadata.raster
          ? "raster_file"
          : "vector_file";

  const epsg = parseEpsgCode(handle.metadata.crsCode);
  const encoding = handle.metadata.encoding
    ? {
        detected: handle.metadata.encoding,
        suspicious: /unknown|latin1|iso-8859/i.test(handle.metadata.encoding),
      }
    : undefined;

  return {
    handleId: handle.handleId,
    displayName: handle.displayName,
    sourceKind,
    crs: {
      epsg,
      code: handle.metadata.crsCode ?? undefined,
      unit: handle.metadata.crsUnit,
    },
    bbox: handle.metadata.bbox ?? undefined,
    geometryType: handle.metadata.geometryType,
    featureCount: handle.metadata.featureCount,
    encoding,
    fields: handle.metadata.fields.map((field) => ({
      name: field.name,
      dataType: field.type,
      nullRate: 0,
    })),
    crossLayerWarnings: [],
  };
}

export function computeCrossLayerWarningsMap(
  manifests: SpatialManifest[],
): Map<string, string[]> {
  const map = new Map<string, string[]>();
  const addWarning = (id: string, msg: string) => {
    const list = map.get(id) ?? [];
    list.push(msg);
    map.set(id, list);
  };

  // Only compare original input layers (L1, L2...); derived temp layers (T1, T2...)
  // are intentionally reprojected intermediates and are already checked per-step when used.
  const inputs = manifests.filter((m) => !m.handleId.startsWith("T"));

  const byCrs = new Map<string, string[]>();
  for (const m of inputs) {
    const crs = m.crs.code?.trim().toUpperCase() ?? "";
    if (crs) {
      const ids = byCrs.get(crs) ?? [];
      ids.push(m.handleId);
      byCrs.set(crs, ids);
    }
  }
  if (byCrs.size > 1) {
    const groups = [...byCrs.entries()].map(
      ([crs, ids]) => `${ids.join("、")} (${crs})`,
    );
    const msg = `输入图层坐标系不一致：${groups.join(" 与 ")}，叠加分析前需先重投影对齐`;
    for (const ids of byCrs.values()) {
      for (const id of ids) {
        addWarning(id, msg);
      }
    }
  }

  for (let i = 0; i < inputs.length; i += 1) {
    for (let j = i + 1; j < inputs.length; j += 1) {
      const a = inputs[i]!;
      const b = inputs[j]!;
      const crsA = a.crs.code?.trim().toUpperCase() ?? "";
      const crsB = b.crs.code?.trim().toUpperCase() ?? "";
      if (crsA && crsB && crsA !== crsB) {
        continue;
      }
      if (a.bbox && b.bbox && !bboxesOverlap(a.bbox, b.bbox)) {
        const msg = `${a.handleId} 与 ${b.handleId} 空间范围（BBox）不相交，直接裁剪/求交将返回空结果`;
        addWarning(a.handleId, msg);
        addWarning(b.handleId, msg);
      }
    }
  }
  return map;
}

export function buildSessionManifests(scope: SessionScope): SpatialManifest[] {
  const handles = [...scope.activeInputs.values(), ...scope.tempLayers.values()];
  const manifests = handles.map(buildSpatialManifest);
  const warnings = computeCrossLayerWarningsMap(manifests);
  for (const manifest of manifests) {
    manifest.crossLayerWarnings = warnings.get(manifest.handleId) ?? [];
  }
  return manifests;
}

export function evaluateSpatialPreflight(
  toolName: string,
  inputManifests: SpatialManifest[],
): GuardrailDecision[] {
  const decisions: GuardrailDecision[] = [];

  if (METRIC_TOOLS.has(toolName)) {
    for (const m of inputManifests) {
      if (m.crs.unit === "degree") {
        const crsLabel = m.crs.code ?? "EPSG:4326";
        decisions.push({
          action: "block_with_hint",
          ruleCode: "CRS_METRIC_ON_4326",
          message: `工具 \`${toolName}\` 需要米制投影坐标系，但输入图层 ${m.handleId} 当前为地理坐标系 ${crsLabel}（单位：度），直接执行将导致严重空间尺度错误。`,
          suggestedFix: `先对 ${m.handleId} 执行 gis_reproject 转换至推荐投影坐标系，再执行 ${toolName}。`,
        });
      }
    }
  }

  if (OVERLAY_TOOLS.has(toolName) && inputManifests.length >= 2) {
    const a = inputManifests[0]!;
    const b = inputManifests[1]!;
    const crsA = a.crs.code?.trim().toUpperCase() ?? "";
    const crsB = b.crs.code?.trim().toUpperCase() ?? "";
    if (crsA && crsB && crsA !== crsB) {
      decisions.push({
        action: "block_with_hint",
        ruleCode: "SRID_MISMATCH",
        message: `叠加工具 \`${toolName}\` 的两个输入图层坐标系不一致：${a.handleId}=${crsA}，${b.handleId}=${crsB}。`,
        suggestedFix: `先使用 gis_reproject 将 ${b.handleId} 统一转换至 ${crsA}。`,
      });
    } else if (a.bbox && b.bbox && !bboxesOverlap(a.bbox, b.bbox)) {
      decisions.push({
        action: "block_with_hint",
        ruleCode: "BBOX_DISJOINT",
        message: `输入图层 ${a.handleId} 与 ${b.handleId} 的空间范围（BBox）完全不相交，执行 \`${toolName}\` 必然产生空结果。`,
        suggestedFix: "请检查是否选错图层，或存在坐标系定义/偏移错误（可使用 gis_define_projection 或 gis_reproject 修复）。",
      });
    }
  }

  return decisions;
}

export function verifyPostflightHandle(
  toolName: string,
  inputFeatureCount: number | undefined,
  outputManifest: SpatialManifest,
): VerifierReport {
  const checks: VerifierCheck[] = [];
  let passed = true;

  // Raster handles carry no feature count (metadata uses featureCount=0 as a
  // placeholder); a zero count is only a failure for vector outputs.
  const isRasterOutput =
    outputManifest.sourceKind === "raster_file" ||
    (outputManifest.geometryType ?? "").toLowerCase() === "raster";
  if (!isRasterOutput && typeof outputManifest.featureCount === "number") {
    if (outputManifest.featureCount === 0) {
      passed = false;
      checks.push({
        name: "feature_count",
        status: "fail",
        detail: `\`${toolName}\` 产出 0 个要素，请检查空间范围、坐标系或过滤条件。`,
      });
    } else if (
      typeof inputFeatureCount === "number" &&
      inputFeatureCount > 0 &&
      outputManifest.featureCount > inputFeatureCount * 100
    ) {
      checks.push({
        name: "feature_count",
        status: "warn",
        detail: `产出要素数（${outputManifest.featureCount}）较输入（${inputFeatureCount}）暴涨超过 100 倍，可能存在多对多空间连接膨胀。`,
      });
    } else {
      checks.push({
        name: "feature_count",
        status: "pass",
        detail: `产出 ${outputManifest.featureCount} 个要素。`,
      });
    }
  }

  if (!outputManifest.crs.code) {
    checks.push({
      name: "crs_preserved",
      status: "warn",
      detail: "产出图层缺少坐标系定义（CRS 为空）。",
    });
  } else {
    checks.push({
      name: "crs_preserved",
      status: "pass",
      detail: `坐标系保留完好：${outputManifest.crs.code} (${outputManifest.crs.unit})。`,
    });
  }

  if (typeof outputManifest.invalidGeometryCount === "number") {
    if (outputManifest.invalidGeometryCount > 0) {
      passed = false;
      checks.push({
        name: "geometry_valid",
        status: "fail",
        detail: `检测到 ${outputManifest.invalidGeometryCount} 个无效几何，建议执行 gis_fix_geometry 修复。`,
      });
    } else {
      checks.push({
        name: "geometry_valid",
        status: "pass",
        detail: "全部几何拓扑有效。",
      });
    }
  }

  return { passed, checks };
}

/**
 * Session-scoped 3-layer Spatial Harness memory & lineage tracker.
 */
export class SpatialHarnessMemory {
  private readonly maxTurns = 12;
  private readonly turnMemory: TurnMemoryEntry[] = [];
  private readonly handleLineage = new Map<string, HandleLineage>();
  private failureFrame: FailureFrame | undefined;

  getFailureFrame(): FailureFrame | undefined {
    return this.failureFrame ? { ...this.failureFrame } : undefined;
  }

  getTurnMemory(): TurnMemoryEntry[] {
    return [...this.turnMemory];
  }

  getHandleLineage(handleId: string): HandleLineage | undefined {
    return this.handleLineage.get(handleId);
  }

  getAllLineage(): HandleLineage[] {
    return [...this.handleLineage.values()];
  }

  serialize(): {
    version: 1;
    turnMemory: TurnMemoryEntry[];
    handleLineage: HandleLineage[];
    failureFrame?: FailureFrame;
  } {
    return {
      version: 1,
      turnMemory: this.getTurnMemory(),
      handleLineage: this.getAllLineage(),
      ...(this.failureFrame ? { failureFrame: { ...this.failureFrame } } : {}),
    };
  }

  restore(snapshot: {
    turnMemory?: TurnMemoryEntry[];
    handleLineage?: HandleLineage[];
    failureFrame?: FailureFrame;
  }): void {
    this.turnMemory.length = 0;
    if (Array.isArray(snapshot.turnMemory)) {
      for (const entry of snapshot.turnMemory.slice(-this.maxTurns)) {
        this.turnMemory.push(entry);
      }
    }
    this.handleLineage.clear();
    if (Array.isArray(snapshot.handleLineage)) {
      for (const node of snapshot.handleLineage) {
        if (node && typeof node.handleId === "string") {
          this.handleLineage.set(node.handleId, node);
        }
      }
    }
    this.failureFrame = snapshot.failureFrame ? { ...snapshot.failureFrame } : undefined;
  }

  registerLineage(node: HandleLineage): void {
    this.handleLineage.set(node.handleId, node);
  }

  recordFailure(frame: FailureFrame): void {
    this.failureFrame = frame;
  }

  clearFailure(): void {
    this.failureFrame = undefined;
  }

  recordTurn(entry: TurnMemoryEntry): void {
    if (entry.status === "completed") {
      this.failureFrame = undefined;
    }
    this.turnMemory.push(entry);
    if (this.turnMemory.length > this.maxTurns) {
      this.turnMemory.splice(0, this.turnMemory.length - this.maxTurns);
    }
  }

  /**
   * Backtracks `handleLineage` from `targetHandle` in topological order,
   * automatically pruning failed/abandoned trial branches for GP compilation.
   */
  extractCleanLineageSteps(targetHandle: DatasetHandleId | string): HandleLineage[] {
    const visited = new Set<string>();
    const ordered: HandleLineage[] = [];
    const visit = (id: string) => {
      if (visited.has(id)) return;
      visited.add(id);
      const node = this.handleLineage.get(id);
      if (!node || !node.succeeded) return;
      for (const parent of node.parentHandles) {
        visit(parent);
      }
      ordered.push(node);
    };
    visit(targetHandle);
    return ordered;
  }

  /**
   * Formats 3-layer Spatial Harness context (Spatial Manifests + cross-layer
   * warnings + Turn Memory + active FailureFrame) for prompt injection.
   */
  formatPromptContext(scope: SessionScope): string {
    const lines: string[] = [];
    const manifests = buildSessionManifests(scope);
    if (manifests.length > 0) {
      lines.push("【Spatial Manifest 空间指纹】");
      const globalWarnings = new Set<string>();
      for (const m of manifests) {
        const crs = m.crs.code ?? "UNKNOWN_CRS";
        const bboxStr = m.bbox
          ? `BBox=[${m.bbox.map((v) => v.toFixed(4)).join(",")}]`
          : "BBox=未知";
        lines.push(
          `- ${m.handleId} (${m.displayName}, ${m.sourceKind}): ${m.geometryType ?? "Unknown"}, ${m.featureCount ?? 0} 要素, CRS=${crs} (${m.crs.unit}), ${bboxStr}`,
        );
        for (const warning of m.crossLayerWarnings) {
          globalWarnings.add(warning);
        }
      }
      if (globalWarnings.size > 0) {
        lines.push("【跨图层空间冲突预警】");
        for (const warning of globalWarnings) {
          lines.push(`- WARNING: ${warning}`);
        }
      }
    }

    if (this.turnMemory.length > 0) {
      lines.push("【多轮会话记忆（近期轮次摘要）】");
      for (const entry of this.turnMemory.slice(-6)) {
        const outputs = entry.createdHandles.length ? entry.createdHandles.join(", ") : "无新句柄";
        lines.push(
          `- [${entry.turnId}] 用户: "${truncate(entry.userPrompt, 80)}" -> ${truncate(entry.summary, 120)} (状态: ${entry.status}, 产出: ${outputs})`,
        );
      }
    }

    if (this.failureFrame) {
      const f = this.failureFrame;
      lines.push("【Paused-on-Error 失败现场快照（请优先从断点续跑，不要重复已成功步骤）】");
      lines.push(`- 失败步骤: ${f.stepTitle} (${f.toolName}, 层级=${f.tier})`);
      lines.push(`- 错误信息 [${f.errorCode}]: ${f.errorMessage}`);
      lines.push(
        `- 已保留的前序中间句柄（可直接复用）: ${f.preservedHandles.length ? f.preservedHandles.join(", ") : "无"}`,
      );
    }

    return lines.join("\n");
  }
}

function truncate(text: string, maxLen: number): string {
  return text.length > maxLen ? `${text.slice(0, maxLen)}…` : text;
}
