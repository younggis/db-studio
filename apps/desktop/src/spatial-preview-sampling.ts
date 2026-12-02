export type SpatialPreviewGeometryClass = "point" | "multipoint" | "line" | "polygon" | "mixed";

export const SPATIAL_PREVIEW_VERTEX_BUDGET = 200_000;
const MAX_VERTICES_PER_FEATURE = 16_000;

export function classifySpatialGeometryType(type?: string | null): SpatialPreviewGeometryClass {
  const normalized = (type ?? "").replace(/[\s_-]/g, "").toLowerCase();
  if (normalized === "point") return "point";
  if (normalized === "multipoint") return "multipoint";
  if (normalized === "linestring" || normalized === "multilinestring") return "line";
  if (normalized === "polygon" || normalized === "multipolygon") return "polygon";
  return "mixed";
}

export function spatialPreviewFeatureLimit(geometryClass: SpatialPreviewGeometryClass): number {
  switch (geometryClass) {
    case "point": return 100_000;
    case "multipoint": return 50_000;
    case "line": return 40_000;
    case "polygon": return 10_000;
    case "mixed": return 10_000;
  }
}

/** Evenly spaced row indices preserve coverage across the complete result set. */
export function sampleSpatialPreviewRowIndices(rowCount: number, limit: number): number[] {
  const total = Math.max(0, Math.floor(rowCount));
  const count = Math.min(total, Math.max(0, Math.floor(limit)));
  if (count === 0) return [];
  if (count === total) return Array.from({ length: count }, (_, index) => index);
  if (count === 1) return [Math.floor((total - 1) / 2)];
  return Array.from({ length: count }, (_, index) => Math.round(index * (total - 1) / (count - 1)));
}

/** Per-feature cap apportions the global vertex budget instead of letting one polygon consume it. */
export function spatialPreviewVerticesPerFeature(featureCount: number): number {
  if (featureCount <= 0) return MAX_VERTICES_PER_FEATURE;
  return Math.max(1, Math.min(MAX_VERTICES_PER_FEATURE, Math.floor(SPATIAL_PREVIEW_VERTEX_BUDGET / featureCount)));
}
