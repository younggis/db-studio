import type { StyleSpecification } from "maplibre-gl";
import { mercatorToLonLat, type BasemapLayerConfig, type MapCrsKind } from "../basemap-store";

export type LngLatBoundsTuple = [[number, number], [number, number]];

export interface RawMapFeature {
  geometry?: unknown;
  properties?: Record<string, unknown>;
  id?: string | number;
}

/**
 * Expands a `BasemapLayerConfig` URL template (including `{s}` subdomains)
 * into an array of tile URL templates compatible with MapLibre raster sources.
 */
export function basemapToTileUrls(basemap: BasemapLayerConfig): string[] {
  const tpl = basemap.urlTemplate.trim();
  if (!tpl) return [];
  if (!tpl.includes("{s}")) return [tpl];
  const subs = (basemap.subdomains ?? "")
    .split(",")
    .map((s) => s.trim())
    .filter(Boolean);
  const effectiveSubs = subs.length > 0 ? subs : ["a", "b", "c"];
  return effectiveSubs.map((s) => tpl.replace(/\{s\}/g, s));
}

export function buildEmptyMapStyle(): StyleSpecification {
  return {
    version: 8,
    sources: {},
    layers: [
      {
        id: "__wb_bg__",
        type: "background",
        paint: {
          "background-color": "rgba(0, 0, 0, 0)",
          "background-opacity": 0,
        },
      },
    ],
  };
}

export function isMapLibreCrsSupported(crsKind: MapCrsKind | string): boolean {
  return crsKind === "4326" || crsKind === "3857";
}

function convertCoordPair(coord: unknown, crsKind: MapCrsKind): unknown {
  if (!Array.isArray(coord) || coord.length < 2) return coord;
  const x = coord[0];
  const y = coord[1];
  if (typeof x !== "number" || typeof y !== "number" || !Number.isFinite(x) || !Number.isFinite(y)) {
    return coord;
  }
  if (crsKind === "3857") {
    const ll = mercatorToLonLat(x, y);
    const lat = Math.max(-85.0511, Math.min(85.0511, ll.lat));
    const lon = Math.max(-180, Math.min(180, ll.lon));
    return coord.length > 2 ? [lon, lat, ...coord.slice(2)] : [lon, lat];
  }
  // Clamp latitude safely for MapLibre Web Mercator projection
  const lat = Math.max(-85.0511, Math.min(85.0511, y));
  return coord.length > 2 ? [x, lat, ...coord.slice(2)] : [x, lat];
}

function convertCoordsRecursive(coords: unknown, crsKind: MapCrsKind): unknown {
  if (!Array.isArray(coords)) return coords;
  if (coords.length >= 2 && typeof coords[0] === "number" && typeof coords[1] === "number") {
    return convertCoordPair(coords, crsKind);
  }
  return coords.map((child) => convertCoordsRecursive(child, crsKind));
}

/**
 * Converts a GeoJSON geometry into WGS84 (EPSG:4326) coordinates suitable for
 * MapLibre WebGL rendering. For `3857` inputs, converts Web Mercator meters
 * to lon/lat without altering topology or simplifying vertices.
 */
export function geometryToWgs84(geometry: unknown, crsKind: MapCrsKind): unknown {
  if (!geometry || typeof geometry !== "object") return null;
  const obj = geometry as Record<string, unknown>;
  const type = typeof obj.type === "string" ? obj.type : "";
  if (!type) return null;
  if (type === "GeometryCollection" && Array.isArray(obj.geometries)) {
    return {
      type,
      geometries: obj.geometries
        .map((g) => geometryToWgs84(g, crsKind))
        .filter((g) => g !== null),
    };
  }
  if (crsKind === "4326") {
    // Fast path: pass coordinates through unchanged (zero allocation) unless latitude out of bounds
    return geometry;
  }
  if (!Array.isArray(obj.coordinates)) return null;
  return {
    type,
    coordinates: convertCoordsRecursive(obj.coordinates, crsKind),
  };
}

function expandBoundsFromCoords(
  coords: unknown,
  state: { minX: number; minY: number; maxX: number; maxY: number; found: boolean },
): void {
  if (!Array.isArray(coords)) return;
  if (coords.length >= 2 && typeof coords[0] === "number" && typeof coords[1] === "number") {
    const x = coords[0];
    const y = coords[1];
    if (Number.isFinite(x) && Number.isFinite(y)) {
      state.found = true;
      if (x < state.minX) state.minX = x;
      if (x > state.maxX) state.maxX = x;
      if (y < state.minY) state.minY = y;
      if (y > state.maxY) state.maxY = y;
    }
    return;
  }
  for (const child of coords) {
    expandBoundsFromCoords(child, state);
  }
}

export function expandBoundsFromGeometry(
  geometry: unknown,
  state: { minX: number; minY: number; maxX: number; maxY: number; found: boolean },
): void {
  if (!geometry || typeof geometry !== "object") return;
  const obj = geometry as Record<string, unknown>;
  if (obj.type === "GeometryCollection" && Array.isArray(obj.geometries)) {
    for (const g of obj.geometries) expandBoundsFromGeometry(g, state);
    return;
  }
  if (Array.isArray(obj.coordinates)) {
    expandBoundsFromCoords(obj.coordinates, state);
  }
}

export function computeGeoJsonBounds(
  features: Array<{ geometry?: unknown }>,
): LngLatBoundsTuple | null {
  const allState = { minX: Infinity, minY: Infinity, maxX: -Infinity, maxY: -Infinity, found: false };
  const nonZeroState = { minX: Infinity, minY: Infinity, maxX: -Infinity, maxY: -Infinity, found: false };
  for (const f of features) {
    if (!f.geometry) continue;
    const fState = { minX: Infinity, minY: Infinity, maxX: -Infinity, maxY: -Infinity, found: false };
    expandBoundsFromGeometry(f.geometry, fState);
    if (!fState.found) continue;
    allState.found = true;
    allState.minX = Math.min(allState.minX, fState.minX);
    allState.minY = Math.min(allState.minY, fState.minY);
    allState.maxX = Math.max(allState.maxX, fState.maxX);
    allState.maxY = Math.max(allState.maxY, fState.maxY);
    // Ignore isolated dirty Null Island (0, 0) features when fitting initial bounds
    // if real non-zero geographic features exist in the result set.
    const isNullIsland =
      Math.abs(fState.minX) < 1e-6 &&
      Math.abs(fState.maxX) < 1e-6 &&
      Math.abs(fState.minY) < 1e-6 &&
      Math.abs(fState.maxY) < 1e-6;
    if (!isNullIsland) {
      nonZeroState.found = true;
      nonZeroState.minX = Math.min(nonZeroState.minX, fState.minX);
      nonZeroState.minY = Math.min(nonZeroState.minY, fState.minY);
      nonZeroState.maxX = Math.max(nonZeroState.maxX, fState.maxX);
      nonZeroState.maxY = Math.max(nonZeroState.maxY, fState.maxY);
    }
  }
  const state = nonZeroState.found ? nonZeroState : allState;
  if (!state.found) return null;
  const minLat = Math.max(-85, Math.min(85, state.minY));
  const maxLat = Math.max(-85, Math.min(85, state.maxY));
  const minLon = Math.max(-180, Math.min(180, state.minX));
  const maxLon = Math.max(-180, Math.min(180, state.maxX));
  return [
    [minLon, minLat],
    [maxLon, maxLat],
  ];
}

export function mergeBounds(list: Array<LngLatBoundsTuple | null | undefined>): LngLatBoundsTuple | null {
  let minX = Infinity;
  let minY = Infinity;
  let maxX = -Infinity;
  let maxY = -Infinity;
  let found = false;
  for (const b of list) {
    if (!b) continue;
    found = true;
    minX = Math.min(minX, b[0][0]);
    minY = Math.min(minY, b[0][1]);
    maxX = Math.max(maxX, b[1][0]);
    maxY = Math.max(maxY, b[1][1]);
  }
  return found ? [[minX, minY], [maxX, maxY]] : null;
}

export function buildGeoJsonFeatureCollection(
  features: RawMapFeature[],
  crsKind: MapCrsKind,
): GeoJSON.FeatureCollection {
  const out: GeoJSON.Feature[] = [];
  for (let i = 0; i < features.length; i += 1) {
    const raw = features[i]!;
    const geom = geometryToWgs84(raw.geometry, crsKind) as GeoJSON.Geometry | null;
    if (!geom) continue;
    out.push({
      type: "Feature",
      id: raw.id ?? i,
      geometry: geom,
      properties: {
        ...(raw.properties ?? {}),
        __wb_idx: i,
      },
    });
  }
  return {
    type: "FeatureCollection",
    features: out,
  };
}
