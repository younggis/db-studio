// C3: Spatial Quality Check (Spatial QA)
// Rules (v1.0.0):
// 1. null-geometry: missing geometry
// 2. invalid-geometry: malformed coordinates, NaN/Inf, unclosed polygon ring, < 4 ring vertices, < 2 line vertices
// 3. duplicate-feature: identical geometry fingerprint (within optional rounding tolerance)
// 4. anomalous-srid: missing or mismatched SRID vs expectedSrid
// 5. required-fields: null or blank required attribute fields
// Every issue links to (resultId, sourceRowIndex) and exports as CSV/JSON/GeoJSON.

import { makeFeatureUid, type GeoJsonGeometry, type SpatialFeatureRecord } from "./spatial-sync";

export const SPATIAL_QA_RULE_VERSION = "1.0.0";

export type SpatialQaRuleId =
  | "null-geometry"
  | "invalid-geometry"
  | "duplicate-feature"
  | "anomalous-srid"
  | "required-fields";

export interface SpatialQaConfig {
  expectedSrid?: number;
  requiredFields?: string[];
  tolerance?: number;
  unit?: string;
  scope?: string;
  enabledRules?: SpatialQaRuleId[];
}

export interface SpatialQaIssue {
  id: string;
  ruleId: SpatialQaRuleId;
  ruleVersion: string;
  severity: "error" | "warning";
  resultId: string;
  sourceRowIndex: number;
  featureUid: string;
  message: string;
  tolerance: number;
  unit: string;
  scope: string;
}

export interface SpatialQaReport {
  ruleVersion: string;
  checkedCount: number;
  issueCount: number;
  tolerance: number;
  unit: string;
  scope: string;
  issues: SpatialQaIssue[];
  countsByRule: Record<SpatialQaRuleId, number>;
}

function validateCoords(coords: unknown): string | null {
  if (!Array.isArray(coords) || coords.length === 0) return "坐标数组为空";
  if (typeof coords[0] === "number") {
    if (coords.length < 2 || typeof coords[1] !== "number") return "点坐标缺少 X/Y";
    if (!Number.isFinite(coords[0]) || !Number.isFinite(coords[1])) return "坐标包含 NaN 或 Infinity";
    return null;
  }
  for (const child of coords) {
    const err = validateCoords(child);
    if (err) return err;
  }
  return null;
}

function validateGeometry(geom: GeoJsonGeometry): string | null {
  const coordErr = validateCoords(geom.coordinates);
  if (coordErr) return coordErr;

  if (geom.type === "LineString") {
    const pts = geom.coordinates as number[][];
    if (pts.length < 2) return "折线至少需要 2 个顶点";
  } else if (geom.type === "Polygon") {
    const rings = geom.coordinates as number[][][];
    for (const ring of rings) {
      if (!Array.isArray(ring) || ring.length < 4) return "多边形环至少需要 4 个闭合顶点";
      const first = ring[0]!;
      const last = ring[ring.length - 1]!;
      if (first[0] !== last[0] || first[1] !== last[1]) return "多边形环未闭合";
    }
  }
  return null;
}

function fingerprintGeometry(geom: GeoJsonGeometry, decimals: number): string {
  const roundDeep = (val: unknown): unknown => {
    if (typeof val === "number") return Number(val.toFixed(decimals));
    if (Array.isArray(val)) return val.map(roundDeep);
    return val;
  };
  return `${geom.type}:${JSON.stringify(roundDeep(geom.coordinates))}`;
}

export function runSpatialQaCheck(
  features: SpatialFeatureRecord[],
  config: SpatialQaConfig = {},
): SpatialQaReport {
  const enabled = new Set<SpatialQaRuleId>(
    config.enabledRules ?? [
      "null-geometry",
      "invalid-geometry",
      "duplicate-feature",
      "anomalous-srid",
      "required-fields",
    ],
  );
  const tolerance = config.tolerance ?? 1e-6;
  const unit = config.unit ?? (config.expectedSrid === 4326 ? "degrees" : "meters");
  const scope = config.scope ?? `当前结果集 (${features.length} 条)`;
  const decimals = tolerance > 0 ? Math.min(8, Math.max(0, Math.round(-Math.log10(tolerance)))) : 6;

  const issues: SpatialQaIssue[] = [];
  const seenFingerprints = new Map<string, number>();
  const countsByRule: Record<SpatialQaRuleId, number> = {
    "null-geometry": 0,
    "invalid-geometry": 0,
    "duplicate-feature": 0,
    "anomalous-srid": 0,
    "required-fields": 0,
  };

  const pushIssue = (
    f: SpatialFeatureRecord,
    ruleId: SpatialQaRuleId,
    severity: "error" | "warning",
    message: string,
  ) => {
    countsByRule[ruleId] += 1;
    issues.push({
      id: `${ruleId}:${f.resultId}:${f.sourceRowIndex}:${issues.length}`,
      ruleId,
      ruleVersion: SPATIAL_QA_RULE_VERSION,
      severity,
      resultId: f.resultId,
      sourceRowIndex: f.sourceRowIndex,
      featureUid: makeFeatureUid(f.resultId, f.sourceRowIndex),
      message,
      tolerance,
      unit,
      scope,
    });
  };

  for (const f of features) {
    if (enabled.has("null-geometry") && !f.geometry) {
      pushIssue(f, "null-geometry", "error", "几何为空 (NULL)");
    }

    if (f.geometry) {
      if (enabled.has("invalid-geometry")) {
        const err = validateGeometry(f.geometry);
        if (err) pushIssue(f, "invalid-geometry", "error", `无效几何：${err}`);
      }
      if (enabled.has("duplicate-feature")) {
        const fp = fingerprintGeometry(f.geometry, decimals);
        const firstIdx = seenFingerprints.get(fp);
        if (firstIdx !== undefined) {
          pushIssue(f, "duplicate-feature", "warning", `与第 ${firstIdx + 1} 行存在重复几何`);
        } else {
          seenFingerprints.set(fp, f.sourceRowIndex);
        }
      }
    }

    if (enabled.has("anomalous-srid") && config.expectedSrid !== undefined) {
      if (f.srid === null || f.srid === undefined || f.srid !== config.expectedSrid) {
        pushIssue(
          f,
          "anomalous-srid",
          "error",
          `SRID 异常：当前 ${f.srid ?? "未知"}，期望 ${config.expectedSrid}`,
        );
      }
    }

    if (enabled.has("required-fields") && config.requiredFields?.length) {
      for (const field of config.requiredFields) {
        const val = f.properties[field];
        if (val === null || val === undefined || (typeof val === "string" && val.trim() === "")) {
          pushIssue(f, "required-fields", "error", `必填字段 "${field}" 为空`);
        }
      }
    }
  }

  return {
    ruleVersion: SPATIAL_QA_RULE_VERSION,
    checkedCount: features.length,
    issueCount: issues.length,
    tolerance,
    unit,
    scope,
    issues,
    countsByRule,
  };
}

export function exportQaIssuesToGeoJson(
  features: SpatialFeatureRecord[],
  report: SpatialQaReport,
): string {
  const byUid = new Map<string, SpatialFeatureRecord>();
  for (const f of features) byUid.set(makeFeatureUid(f.resultId, f.sourceRowIndex), f);

  const geoFeatures = report.issues.map((issue) => {
    const src = byUid.get(issue.featureUid);
    return {
      type: "Feature",
      geometry: src?.geometry ?? null,
      properties: {
        ...(src?.properties ?? {}),
        __qa_rule: issue.ruleId,
        __qa_version: issue.ruleVersion,
        __qa_severity: issue.severity,
        __qa_message: issue.message,
        __source_row_index: issue.sourceRowIndex,
      },
    };
  });

  return JSON.stringify({ type: "FeatureCollection", features: geoFeatures }, null, 2);
}
