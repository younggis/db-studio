import path from "node:path";
import { formatConversionWarnings, normalizeCrsCode } from "@db-studio/gis";
import { recommendProjectedCrs, crsUnitOf } from "@db-studio/gis";
import type { CheckpointOption, DatasetHandle, DatasetHandleId, SessionScope } from "./types.js";
import { ScopeGuard, isRasterHandle } from "./scope.js";

export type OverlayToolName =
  | "gis_clip"
  | "gis_intersect"
  | "gis_difference"
  | "gis_union"
  | "gis_dissolve"
  | "gis_spatial_join"
  | "gis_spatial_filter"
  | "gis_merge_layers";

const OVERLAY_HANDLE_ROLES: Record<string, string[]> = {
  gis_clip: ["inputHandle", "maskHandle"],
  gis_intersect: ["leftHandle", "rightHandle"],
  gis_difference: ["inputHandle", "eraseHandle"],
  gis_union: ["leftHandle", "rightHandle"],
  gis_spatial_join: ["targetHandle", "joinHandle"],
  gis_spatial_filter: ["targetHandle", "predicateHandle"],
  gis_merge_layers: ["sourceHandles"],
  gis_dissolve: ["sourceHandle"],
  gis_identity: ["inputHandle", "identityHandle"],
  gis_sym_difference: ["leftHandle", "rightHandle"],
  gis_split_line_at_point: ["lineHandle", "pointHandle"],
  gis_split_polygon_by_line: ["polygonHandle", "lineHandle"],
};

/** Tools whose geometries must be inspected for validity before overlay. */
export const TOPOLOGY_GUARDED_TOOLS = new Set([
  "gis_clip", "gis_intersect", "gis_difference", "gis_union", "gis_dissolve",
]);

const METRIC_TOOLS: Record<string, { roles: string[]; reason: string }> = {
  gis_buffer: { roles: ["sourceHandle"], reason: "缓冲距离以米为单位" },
  gis_split_lines: { roles: ["sourceHandle"], reason: "按米分段需要投影坐标系" },
  gis_points_along_lines: { roles: ["sourceHandle"], reason: "沿线点间距以米为单位" },
  gis_create_grid: { roles: ["sourceHandle"], reason: "格网尺寸以米为单位" },
  gis_calc_geometry: { roles: ["sourceHandle"], reason: "面积/长度/周长以米制单位计算" },
  gis_nearest_neighbor: { roles: ["targetHandle", "nearHandle"], reason: "最近邻距离以米为单位" },
};

export interface GuardrailReprojection {
  handleId: DatasetHandleId;
  targetCrs: string;
  reason: string;
  recommendation: ReturnType<typeof recommendProjectedCrs>;
}

export interface GuardrailAmbiguity {
  id: string;
  title: string;
  description: string;
  options: CheckpointOption[];
}

export interface GuardrailInput {
  toolName: string;
  args: Record<string, unknown>;
  scope: SessionScope;
  /** Optional precomputed checkGeometry issueCount per handle. */
  geometryIssues?: Partial<Record<DatasetHandleId, number>>;
  formatWarnings?: string[];
}

export interface GuardrailEvaluation {
  toolName: string;
  reprojections: GuardrailReprojection[];
  warnings: string[];
  ambiguities: GuardrailAmbiguity[];
  topologyIssues: Array<{ handleId: DatasetHandleId; issueCount: number }>;
  formatWarnings: string[];
  blockedReason?: string;
}

function stringValue(value: unknown): string | null {
  return typeof value === "string" && value.trim() ? value.trim() : null;
}

function handlesForRoles(
  scope: SessionScope,
  args: Record<string, unknown>,
  roles: string[],
): Array<{ role: string; handle: DatasetHandle }> {
  const guard = new ScopeGuard(scope);
  const result: Array<{ role: string; handle: DatasetHandle }> = [];
  for (const role of roles) {
    const value = args[role];
    if (Array.isArray(value)) {
      for (const item of value) {
        if (typeof item === "string") result.push({ role, handle: guard.resolveHandle(item) });
      }
    } else if (typeof value === "string") {
      result.push({ role, handle: guard.resolveHandle(value) });
    }
  }
  return result;
}

export function toolInputHandles(scope: SessionScope, toolName: string, args: Record<string, unknown>): DatasetHandle[] {
  const guard = new ScopeGuard(scope);
  const handles: DatasetHandle[] = [];
  const seen = new Set<string>();
  for (const [key, value] of Object.entries(args)) {
    if (!/(handle|handles)$/i.test(key) || key.toLowerCase() === "outputhandle") continue;
    const candidates = Array.isArray(value) ? value : [value];
    for (const candidate of candidates) {
      if (typeof candidate !== "string" || !/^[LT]\d+$/.test(candidate)) continue;
      if (seen.has(candidate)) continue;
      seen.add(candidate);
      try {
        handles.push(guard.resolveHandle(candidate));
      } catch { /* unknown handles are reported by tool execution */ }
    }
  }
  return handles;
}

export function previewFormatGuardrailWarnings(
  outputFilename: unknown,
  targetFormat: unknown,
  sourceHandles: DatasetHandle[],
): string[] {
  const name = typeof outputFilename === "string" ? outputFilename : "";
  const format = typeof targetFormat === "string" ? targetFormat : "";
  const extension = path.extname(name).toLowerCase() || (format.startsWith(".") ? format.toLowerCase() : "");
  if (![".shp", ".tab", ".kml"].includes(extension)) return [];
  const layers = sourceHandles.map((handle) => ({
    name: handle.layerName ?? handle.displayName,
    fidColumnName: null as string | null,
    geometryType: handle.metadata.geometryType,
    crs: handle.metadata.crsCode,
    featureCount: handle.metadata.featureCount,
    extent: handle.metadata.bbox
      ? { minX: handle.metadata.bbox[0], minY: handle.metadata.bbox[1], maxX: handle.metadata.bbox[2], maxY: handle.metadata.bbox[3] }
      : null,
    fields: handle.metadata.fields.map((field) => ({ name: field.name, type: field.type, width: field.width })),
  }));
  const warnings = formatConversionWarnings(name || `output${extension}`, layers, []);
  return [...warnings, "建议优先改用 GeoPackage（.gpkg）以避免字段名截断、2GB 体积限制或坐标系丢失风险。"];
}

/**
 * Deterministic GIS domain guardrails (not dependent on the LLM):
 * 1. CRS unit guard for meter/area tools and CRS consistency for multi-layer tools.
 * 2. Topology guard before overlay operations.
 * 3. Target format limitation warnings before export.
 */
export function evaluateGuardrails(input: GuardrailInput): GuardrailEvaluation {
  const { toolName, args, scope } = input;
  const warnings: string[] = [];
  const ambiguities: GuardrailAmbiguity[] = [];
  const reprojections: GuardrailReprojection[] = [];
  const topologyIssues: Array<{ handleId: DatasetHandleId; issueCount: number }> = [];
  let blockedReason: string | undefined;

  const rasterHandles = toolInputHandles(scope, toolName, args).filter(isRasterHandle);
  const rasterAwareTools = new Set([
    "gis_inspect", "gis_preview", "gis_clip",
    "gis_raster_terrain", "gis_raster_contour", "gis_vector_to_raster",
    "gis_raster_resample", "gis_raster_mosaic", "gis_raster_reclassify",
    "gis_raster_to_polygon", "gis_zonal_statistics",
    "gis_extract_raster_values", "gis_interpolate_raster",
  ]);
  if (rasterHandles.length > 0 && !rasterAwareTools.has(toolName)) {
    blockedReason = `工具 '${toolName}' 仅支持矢量图层；栅格图层请使用栅格分析工具（gis_raster_* / gis_zonal_statistics / gis_extract_raster_values / gis_interpolate_raster）或 gis_clip。`;
  }

  // Rule 1a: meter/area/distance tools on geographic CRS.
  const metricRule = METRIC_TOOLS[toolName];
  if (metricRule) {
    let roleHandles: Array<{ role: string; handle: DatasetHandle }> = [];
    try {
      roleHandles = handlesForRoles(scope, args, metricRule.roles);
    } catch (error) {
      blockedReason = error instanceof Error ? error.message : String(error);
    }
    const needsReprojection = roleHandles.filter(({ handle }) => handle.metadata.crsUnit === "degree");
    if (needsReprojection.length > 0) {
      const primary = needsReprojection[0]!.handle;
      const recommendation = recommendProjectedCrs(primary.metadata.bbox, primary.metadata.crsCode);
      for (const { handle } of needsReprojection) {
        if (reprojections.some((step) => step.handleId === handle.handleId)) continue;
        reprojections.push({
          handleId: handle.handleId,
          targetCrs: recommendation.epsg,
          reason: `${metricRule.reason}，但 ${handle.handleId}（${handle.displayName}）使用地理坐标系 ${handle.metadata.crsCode ?? "unknown"}。`,
          recommendation,
        });
      }
      warnings.push(
        `${metricRule.reason}需要投影坐标系：已规划先将 ${needsReprojection.map(({ handle }) => `${handle.handleId}(${handle.metadata.crsCode ?? "unknown"})`).join("、")} 重投影至 ${recommendation.epsg}（${recommendation.reason}）。`,
      );
      if (recommendation.kind === "fallback") {
        ambiguities.push({
          id: "ambiguous_projection",
          title: "缺少图层范围，无法精确选择投影带",
          description: `${primary.handleId} 为地理坐标系但没有有效 bbox，无法确定合适的局部投影带。`,
          options: [
            { id: "use_epsg_3857", label: "使用 EPSG:3857（Web Mercator）继续", recommended: true, value: { targetCrs: "EPSG:3857" } },
            { id: "cancel", label: "取消并手动指定投影坐标系" },
          ],
        });
      }
    }
    for (const { handle } of roleHandles) {
      if (handle.metadata.crsUnit === "unknown") {
        ambiguities.push({
          id: `missing_crs_${handle.handleId}`,
          title: `${handle.handleId} 缺少坐标系定义（CRS）`,
          description: `${handle.displayName} 没有可识别的 CRS，无法可靠换算米制距离/面积。请先确认 CRS 后重投影。`,
          options: [
            { id: "specify_source_crs", label: "提供源 CRS 后重投影", recommended: true },
            { id: "cancel", label: "取消执行" },
          ],
        });
      }
    }
  }

  // Rule 1b: dwithin filters/joins with meter distance also require projected CRS.
  if ((toolName === "gis_spatial_filter" || toolName === "gis_spatial_join") && args.predicate === "dwithin") {
    let roleHandles: Array<{ role: string; handle: DatasetHandle }> = [];
    try {
      roleHandles = handlesForRoles(scope, args, OVERLAY_HANDLE_ROLES[toolName] ?? []);
    } catch (error) {
      blockedReason = error instanceof Error ? error.message : String(error);
    }
    const degreeHandles = roleHandles.filter(({ handle }) => handle.metadata.crsUnit === "degree");
    if (degreeHandles.length > 0) {
      const primary = degreeHandles[0]!.handle;
      const recommendation = recommendProjectedCrs(primary.metadata.bbox, primary.metadata.crsCode);
      for (const { handle } of degreeHandles) {
        if (!reprojections.some((step) => step.handleId === handle.handleId)) {
          reprojections.push({
            handleId: handle.handleId,
            targetCrs: recommendation.epsg,
            reason: `dwithin 距离以米为单位，需将 ${handle.handleId} 重投影至投影坐标系。`,
            recommendation,
          });
        }
      }
      warnings.push(`dwithin 距离为米制：已规划将 ${degreeHandles.map(({ handle }) => handle.handleId).join("、")} 重投影至 ${recommendation.epsg}。`);
    }
  }

  // Rule 1c: CRS consistency for multi-layer tools.
  const overlayRoles = OVERLAY_HANDLE_ROLES[toolName];
  if (overlayRoles) {
    try {
      const roleHandles = handlesForRoles(scope, args, overlayRoles);
      const unique = [...new Map(roleHandles.map(({ handle }) => [handle.handleId, handle])).values()];
      if (unique.length > 1 && !unique.some((handle) => isRasterHandle(handle))) {
        const known = unique.filter((handle) => handle.metadata.crsCode);
        const missing = unique.filter((handle) => !handle.metadata.crsCode);
        for (const handle of missing) {
          ambiguities.push({
            id: `missing_crs_${handle.handleId}`,
            title: `${handle.handleId} 缺少坐标系定义（CRS）`,
            description: `${handle.displayName} 没有坐标系定义，无法保证多图层叠置/连接结果正确。`,
            options: [
              { id: "specify_source_crs", label: "提供源 CRS 后继续", recommended: true },
              { id: "cancel", label: "取消执行" },
            ],
          });
        }
        const codes = [...new Set(known.map((handle) => normalizeCrsCode(handle.metadata.crsCode)!.toUpperCase()))];
        if (codes.length > 1 && known.length > 0) {
          const primary = known[0]!;
          const targetCrs = normalizeCrsCode(primary.metadata.crsCode)!;
          for (const handle of known.slice(1)) {
            if (normalizeCrsCode(handle.metadata.crsCode)!.toUpperCase() === targetCrs.toUpperCase()) continue;
            const recommendation = recommendProjectedCrs(handle.metadata.bbox ?? primary.metadata.bbox, handle.metadata.crsCode);
            reprojections.push({
              handleId: handle.handleId,
              targetCrs,
              reason: `CRS 不一致：${handle.handleId} 为 ${handle.metadata.crsCode}，需与主图层 ${primary.handleId}（${targetCrs}）保持一致。`,
              recommendation,
            });
          }
          warnings.push(
            `多图层输入 CRS 不一致（${known.map((handle) => `${handle.handleId}:${handle.metadata.crsCode}`).join("、")}），已自动规划将不一致图层重投影至 ${targetCrs}。`,
          );
        }
      }
    } catch (error) {
      blockedReason = blockedReason ?? (error instanceof Error ? error.message : String(error));
    }
  }

  // Rule 2: topology validity before overlay operations.
  if (TOPOLOGY_GUARDED_TOOLS.has(toolName)) {
    const handles = toolInputHandles(scope, toolName, args);
    for (const handle of handles) {
      const issueCount = input.geometryIssues?.[handle.handleId] ?? 0;
      if (issueCount > 0) {
        topologyIssues.push({ handleId: handle.handleId, issueCount });
      }
    }
    if (topologyIssues.length > 0) {
      warnings.push(
        `叠置前几何检查发现非法几何：${topologyIssues.map((item) => `${item.handleId}(${item.issueCount} 处)`).join("、")}。`,
      );
    }
  }

  // Rule 3: format limitation warnings.
  const formatWarnings = [...(input.formatWarnings ?? [])];

  return {
    toolName,
    reprojections,
    warnings,
    ambiguities,
    topologyIssues,
    formatWarnings,
    ...(blockedReason ? { blockedReason } : {}),
  };
}

/** Replaces handle ID references in tool arguments after automatic reprojection/repair. */
export function substituteHandles<T>(value: T, mapping: Record<string, DatasetHandleId>): T {
  if (typeof value === "string") {
    const mapped = mapping[value];
    return (mapped ?? value) as T;
  }
  if (Array.isArray(value)) {
    return value.map((item) => substituteHandles(item, mapping)) as T;
  }
  if (value && typeof value === "object") {
    const output: Record<string, unknown> = {};
    for (const [key, entry] of Object.entries(value as Record<string, unknown>)) {
      output[key] = substituteHandles(entry, mapping);
    }
    return output as T;
  }
  return value;
}

export function topologyCheckpointOptions(): CheckpointOption[] {
  return [
    {
      id: "fix_geometry",
      label: "先执行 MakeValid 修复非法几何再叠置",
      description: "对存在拓扑错误的图层运行 gis_fix_geometry 生成临时修复图层，再继续当前操作。",
      recommended: true,
    },
    {
      id: "export_invalid",
      label: "导出错误要素单独核查",
      description: "保留当前操作结果并导出非法几何样例供人工核查。",
    },
    { id: "continue", label: "忽略警告并继续执行" },
    { id: "cancel", label: "取消该步骤" },
  ];
}

export function crsUnitForHandle(handle: DatasetHandle): "degree" | "meter" | "unknown" {
  const fromCode = crsUnitOf(handle.metadata.crsCode);
  return handle.metadata.crsUnit ?? fromCode;
}
