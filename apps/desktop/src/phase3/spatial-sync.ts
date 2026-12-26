// C1: SQL, Table & Map Bidirectional Synchronization
// - Each query execution has an independent `resultId`
// - Row identity is bound to `(resultId, sourceRowIndex)` so sorting/filtering/layer switching never mis-selects
// - Same business key across different results never collides
// - Shared selection set with origin guard to prevent map<->table feedback loops

export interface SpatialFeatureRecord {
  resultId: string;
  sourceRowIndex: number;
  businessKey?: string;
  properties: Record<string, unknown>;
  /** GeoJSON geometry or null if missing */
  geometry: GeoJsonGeometry | null;
  srid?: number | null;
  bbox?: [number, number, number, number];
}

export interface GeoJsonGeometry {
  type: "Point" | "LineString" | "Polygon" | "MultiPoint" | "MultiLineString" | "MultiPolygon";
  coordinates: unknown;
}

export interface SpatialLayerOverlay {
  resultId: string;
  name: string;
  color: string;
  visible: boolean;
  features: SpatialFeatureRecord[];
  sampled: boolean;
  totalSourceRows: number;
  nullGeometryCount: number;
}

export function makeFeatureUid(resultId: string, sourceRowIndex: number): string {
  return `${resultId}::${sourceRowIndex}`;
}

export interface SpatialSelectionState {
  selectedUids: Set<string>;
  showSelectedOnly: boolean;
  lastOrigin: "table" | "map" | "qa" | "clear";
  revision: number;
}

export function createSpatialSelectionState(): SpatialSelectionState {
  return {
    selectedUids: new Set<string>(),
    showSelectedOnly: false,
    lastOrigin: "clear",
    revision: 0,
  };
}

export function selectFeatures(
  state: SpatialSelectionState,
  uids: string[],
  origin: "table" | "map" | "qa",
  mode: "replace" | "add" | "toggle" = "replace",
): SpatialSelectionState {
  const next = new Set(mode === "replace" ? [] : state.selectedUids);
  for (const uid of uids) {
    if (mode === "toggle") {
      if (next.has(uid)) next.delete(uid);
      else next.add(uid);
    } else {
      next.add(uid);
    }
  }
  return {
    ...state,
    selectedUids: next,
    lastOrigin: origin,
    revision: state.revision + 1,
  };
}

export function boxSelectFeatures(
  layers: SpatialLayerOverlay[],
  box: [number, number, number, number], // [minX, minY, maxX, maxY]
): string[] {
  const [minX, minY, maxX, maxY] = box;
  const hit: string[] = [];
  for (const layer of layers) {
    if (!layer.visible) continue;
    for (const f of layer.features) {
      if (!f.geometry || !f.bbox) continue;
      const [fx0, fy0, fx1, fy1] = f.bbox;
      const overlaps = fx0 <= maxX && fx1 >= minX && fy0 <= maxY && fy1 >= minY;
      if (overlaps) {
        hit.push(makeFeatureUid(f.resultId, f.sourceRowIndex));
      }
    }
  }
  return hit;
}

export function filterVisibleRowsBySelection<T extends { sourceRowIndex: number }>(
  resultId: string,
  rows: T[],
  selection: SpatialSelectionState,
): T[] {
  if (!selection.showSelectedOnly) return rows;
  return rows.filter((r) => selection.selectedUids.has(makeFeatureUid(resultId, r.sourceRowIndex)));
}

export function summarizeLayerSamplingNotice(layer: SpatialLayerOverlay): string | null {
  const parts: string[] = [];
  if (layer.sampled) {
    parts.push(`当前地图仅展示采样 ${layer.features.length} / ${layer.totalSourceRows} 条要素`);
  }
  if (layer.nullGeometryCount > 0) {
    parts.push(`${layer.nullGeometryCount} 条记录为空几何，未在地图绘制`);
  }
  return parts.length > 0 ? parts.join("；") : null;
}
