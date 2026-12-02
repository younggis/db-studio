export interface GisPreviewLayerShape {
  geometryType?: string | null;
  baseGeometryType?: string | null;
  geometryFields?: Array<{ type: string | null }>;
  extent?: { minX: number; minY: number; maxX: number; maxY: number } | null;
}

function normalizedPreviewType(value: string | null | undefined): string | null {
  if (!value) return null;
  return value.trim()
    .replace(/^3D\s+/i, "")
    .replace(/^Measured\s+/i, "")
    .replace(/\s+(ZM|Z|M|25D)\s*$/i, "")
    .replace(/[\s_-]/g, "")
    .toLowerCase();
}

/** Preview ceilings balance coverage with interactive map rendering cost. */
export function gisPreviewFeatureLimit(layer: GisPreviewLayerShape | null | undefined): number {
  const types = [
    layer?.baseGeometryType,
    layer?.geometryType,
    ...(layer?.geometryFields ?? []).map((field) => field.type),
  ].filter((type): type is string => Boolean(type))
    .map((type) => normalizedPreviewType(type) ?? "unknown");
  if (types.length === 0) return 10_000;
  if (types.some((type) => type === "geometrycollection" || type === "unknown")) return 10_000;
  if (types.every((type) => type === "point")) return 100_000;
  if (types.every((type) => type === "multipoint")) return 50_000;
  if (types.every((type) => type === "linestring" || type === "multilinestring")) return 40_000;
  if (types.every((type) => type === "polygon" || type === "multipolygon")) return 10_000;
  return 10_000;
}

/** Simplification tolerance that stays below roughly half a screen pixel at the map overview scale. */
export function gisPreviewSimplifyTolerance(layer: GisPreviewLayerShape | null | undefined): number | undefined {
  const geometryType = normalizedPreviewType(layer?.baseGeometryType ?? layer?.geometryType);
  if (geometryType === "point" || geometryType === "multipoint") return undefined;
  const extent = layer?.extent;
  if (!extent) return undefined;
  const span = Math.max(Math.abs(extent.maxX - extent.minX), Math.abs(extent.maxY - extent.minY));
  return Number.isFinite(span) && span > 0 ? span / 2_048 : undefined;
}
