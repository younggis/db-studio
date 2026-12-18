import { createReadStream, createWriteStream } from "node:fs";
import { createInterface } from "node:readline";
import { loadGisNativeAddon, resolveGisEngineMode } from "./native.js";

export type ChinaCrsKind = "WGS84" | "GCJ02" | "BD09";
export type ChinaCustomCrsKind = "GCJ02" | "BD09";

export interface ChinaCrsTransformPlan {
  fromKind: ChinaCrsKind;
  toKind: ChinaCrsKind;
  /** True when the coordinate values themselves must be mathematically shifted (fromKind !== toKind). */
  needsCoordinateShift: boolean;
  /** True when the source dataset has a non-WGS84 projected/geographic CRS that GDAL should reproject to EPSG:4326 before shifting. */
  preReprojectToWgs84: boolean;
  /** Optional explicit non-China source CRS to pass to GDAL during pre-staging (e.g. EPSG:3857). */
  preStageSourceCrs?: string;
  /** Optional final target CRS for GDAL after shifting (e.g. EPSG:3857 or EPSG:4490); defaults to EPSG:4326. */
  postStageTargetCrs: string;
  /** Human-readable summary of the conversion. */
  summary: string;
}

const PI = Math.PI;
const X_PI = (PI * 3000.0) / 180.0;
const KRASOVSKY_A = 6378245.0;
const KRASOVSKY_EE = 0.00669342162296594323;

const GCJ02_PATTERN = /^(?:gcj[-_\s]?02|mars|火星(?:坐标系)?)$/i;
const BD09_PATTERN = /^(?:bd[-_\s]?09(?:ll)?|baidu|百度(?:坐标系)?)$/i;
const WGS84_LIKE_PATTERN = /^(?:epsg:4326|epsg:4490|wgs[-_\s]?84|cgcs[-_\s]?2000|(?:ogc:)?crs:?84)$/i;

export function parseChinaCustomCrs(crs?: string | null): ChinaCustomCrsKind | null {
  const trimmed = crs?.trim();
  if (!trimmed) return null;
  if (GCJ02_PATTERN.test(trimmed)) return "GCJ02";
  if (BD09_PATTERN.test(trimmed)) return "BD09";
  return null;
}

export function isWgs84LikeCrs(crs?: string | null): boolean {
  const trimmed = crs?.trim();
  if (!trimmed) return false;
  return WGS84_LIKE_PATTERN.test(trimmed);
}

export function planChinaCrsTransform(
  sourceCrs?: string,
  targetCrs?: string,
  detectedSourceCrs?: string | null,
): ChinaCrsTransformPlan | null {
  const srcCustom = parseChinaCustomCrs(sourceCrs);
  const dstCustom = parseChinaCustomCrs(targetCrs);
  if (!srcCustom && !dstCustom) return null;

  const fromKind: ChinaCrsKind = srcCustom ?? "WGS84";
  const toKind: ChinaCrsKind = dstCustom ?? (targetCrs?.trim() ? "WGS84" : fromKind);
  const needsCoordinateShift = fromKind !== toKind;

  const explicitNonCustomSource = !srcCustom && sourceCrs?.trim() ? sourceCrs.trim() : undefined;
  const effectiveSource = explicitNonCustomSource ?? detectedSourceCrs?.trim() ?? undefined;
  const preReprojectToWgs84 = !srcCustom && Boolean(effectiveSource) && !isWgs84LikeCrs(effectiveSource);

  const postStageTargetCrs = dstCustom
    ? "EPSG:4326"
    : (targetCrs?.trim() || "EPSG:4326");

  const label = (kind: ChinaCrsKind, raw?: string): string => {
    if (kind === "GCJ02") return "GCJ02 (火星坐标系)";
    if (kind === "BD09") return "BD09 (百度坐标系)";
    return raw && !parseChinaCustomCrs(raw) ? raw : "EPSG:4326 (WGS84)";
  };

  const summary = needsCoordinateShift
    ? `${label(fromKind, effectiveSource)} -> ${label(toKind, targetCrs?.trim())}`
    : `${label(fromKind)} (metadata assigned as EPSG:4326)`;

  return {
    fromKind,
    toKind,
    needsCoordinateShift,
    preReprojectToWgs84,
    ...(explicitNonCustomSource ? { preStageSourceCrs: explicitNonCustomSource } : {}),
    postStageTargetCrs,
    summary,
  };
}

export function isOutOfChina(lng: number, lat: number): boolean {
  return lng < 72.004 || lng > 137.8347 || lat < 0.8293 || lat > 55.8271;
}

function transformLatDelta(x: number, y: number): number {
  let ret = -100.0 + 2.0 * x + 3.0 * y + 0.2 * y * y + 0.1 * x * y + 0.2 * Math.sqrt(Math.abs(x));
  ret += ((20.0 * Math.sin(6.0 * x * PI) + 20.0 * Math.sin(2.0 * x * PI)) * 2.0) / 3.0;
  ret += ((20.0 * Math.sin(y * PI) + 40.0 * Math.sin((y / 3.0) * PI)) * 2.0) / 3.0;
  ret += ((160.0 * Math.sin((y / 12.0) * PI) + 320.0 * Math.sin((y * PI) / 30.0)) * 2.0) / 3.0;
  return ret;
}

function transformLngDelta(x: number, y: number): number {
  let ret = 300.0 + x + 2.0 * y + 0.1 * x * x + 0.1 * x * y + 0.1 * Math.sqrt(Math.abs(x));
  ret += ((20.0 * Math.sin(6.0 * x * PI) + 20.0 * Math.sin(2.0 * x * PI)) * 2.0) / 3.0;
  ret += ((20.0 * Math.sin(x * PI) + 40.0 * Math.sin((x / 3.0) * PI)) * 2.0) / 3.0;
  ret += ((150.0 * Math.sin((x / 12.0) * PI) + 300.0 * Math.sin((x / 30.0) * PI)) * 2.0) / 3.0;
  return ret;
}

export function wgs84ToGcj02(lng: number, lat: number): [number, number] {
  if (!Number.isFinite(lng) || !Number.isFinite(lat) || isOutOfChina(lng, lat)) {
    return [lng, lat];
  }
  let dLat = transformLatDelta(lng - 105.0, lat - 35.0);
  let dLng = transformLngDelta(lng - 105.0, lat - 35.0);
  const radLat = (lat / 180.0) * PI;
  let magic = Math.sin(radLat);
  magic = 1 - KRASOVSKY_EE * magic * magic;
  const sqrtMagic = Math.sqrt(magic);
  dLat = (dLat * 180.0) / (((KRASOVSKY_A * (1 - KRASOVSKY_EE)) / (magic * sqrtMagic)) * PI);
  dLng = (dLng * 180.0) / ((KRASOVSKY_A / sqrtMagic) * Math.cos(radLat) * PI);
  return [lng + dLng, lat + dLat];
}

/** High-precision iterative inverse of GCJ-02 -> WGS-84 (sub-millimeter accuracy). */
export function gcj02ToWgs84(lng: number, lat: number): [number, number] {
  if (!Number.isFinite(lng) || !Number.isFinite(lat) || isOutOfChina(lng, lat)) {
    return [lng, lat];
  }
  let wgsLng = lng;
  let wgsLat = lat;
  for (let i = 0; i < 12; i += 1) {
    const [estLng, estLat] = wgs84ToGcj02(wgsLng, wgsLat);
    const diffLng = estLng - lng;
    const diffLat = estLat - lat;
    wgsLng -= diffLng;
    wgsLat -= diffLat;
    if (Math.abs(diffLng) < 1e-11 && Math.abs(diffLat) < 1e-11) break;
  }
  return [wgsLng, wgsLat];
}

export function gcj02ToBd09(lng: number, lat: number): [number, number] {
  if (!Number.isFinite(lng) || !Number.isFinite(lat)) return [lng, lat];
  const z = Math.sqrt(lng * lng + lat * lat) + 0.00002 * Math.sin(lat * X_PI);
  const theta = Math.atan2(lat, lng) + 0.000003 * Math.cos(lng * X_PI);
  return [z * Math.cos(theta) + 0.0065, z * Math.sin(theta) + 0.006];
}

export function bd09ToGcj02(lng: number, lat: number): [number, number] {
  if (!Number.isFinite(lng) || !Number.isFinite(lat)) return [lng, lat];
  const x = lng - 0.0065;
  const y = lat - 0.006;
  const z = Math.sqrt(x * x + y * y) - 0.00002 * Math.sin(y * X_PI);
  const theta = Math.atan2(y, x) - 0.000003 * Math.cos(x * X_PI);
  return [z * Math.cos(theta), z * Math.sin(theta)];
}

export function wgs84ToBd09(lng: number, lat: number): [number, number] {
  const [gcjLng, gcjLat] = wgs84ToGcj02(lng, lat);
  return gcj02ToBd09(gcjLng, gcjLat);
}

export function bd09ToWgs84(lng: number, lat: number): [number, number] {
  const [gcjLng, gcjLat] = bd09ToGcj02(lng, lat);
  return gcj02ToWgs84(gcjLng, gcjLat);
}

export function transformChinaCoordinate(
  lng: number,
  lat: number,
  from: ChinaCrsKind,
  to: ChinaCrsKind,
): [number, number] {
  if (from === to) return [lng, lat];
  if (from === "WGS84" && to === "GCJ02") return wgs84ToGcj02(lng, lat);
  if (from === "WGS84" && to === "BD09") return wgs84ToBd09(lng, lat);
  if (from === "GCJ02" && to === "WGS84") return gcj02ToWgs84(lng, lat);
  if (from === "GCJ02" && to === "BD09") return gcj02ToBd09(lng, lat);
  if (from === "BD09" && to === "GCJ02") return bd09ToGcj02(lng, lat);
  if (from === "BD09" && to === "WGS84") return bd09ToWgs84(lng, lat);
  return [lng, lat];
}

function transformPosition(pos: unknown, from: ChinaCrsKind, to: ChinaCrsKind): unknown {
  if (!Array.isArray(pos) || pos.length < 2) return pos;
  const lng = Number(pos[0]);
  const lat = Number(pos[1]);
  if (!Number.isFinite(lng) || !Number.isFinite(lat)) return pos;
  const [nextLng, nextLat] = transformChinaCoordinate(lng, lat, from, to);
  if (pos.length === 2) return [nextLng, nextLat];
  return [nextLng, nextLat, ...pos.slice(2)];
}

function transformPositionList(list: unknown, from: ChinaCrsKind, to: ChinaCrsKind): unknown {
  if (!Array.isArray(list)) return list;
  return list.map((item) => transformPosition(item, from, to));
}

function transformRingList(rings: unknown, from: ChinaCrsKind, to: ChinaCrsKind): unknown {
  if (!Array.isArray(rings)) return rings;
  return rings.map((ring) => transformPositionList(ring, from, to));
}

function transformPolygonList(polygons: unknown, from: ChinaCrsKind, to: ChinaCrsKind): unknown {
  if (!Array.isArray(polygons)) return polygons;
  return polygons.map((polygon) => transformRingList(polygon, from, to));
}

/**
 * Recursively transforms any GeoJSON Geometry (Point, MultiPoint, LineString,
 * MultiLineString, Polygon with holes, MultiPolygon, GeometryCollection) while
 * preserving Z/M coordinates and leaving null/empty geometries untouched.
 */
export function transformGeoJsonGeometry(
  geometry: unknown,
  from: ChinaCrsKind,
  to: ChinaCrsKind,
): unknown {
  if (!geometry || typeof geometry !== "object") return geometry;
  const geom = geometry as Record<string, unknown>;
  const type = typeof geom.type === "string" ? geom.type : "";
  if (from === to) return geometry;

  switch (type) {
    case "Point": {
      const next: Record<string, unknown> = { ...geom, coordinates: transformPosition(geom.coordinates, from, to) };
      delete next.bbox;
      return next;
    }
    case "MultiPoint":
    case "LineString": {
      const next: Record<string, unknown> = { ...geom, coordinates: transformPositionList(geom.coordinates, from, to) };
      delete next.bbox;
      return next;
    }
    case "MultiLineString":
    case "Polygon": {
      const next: Record<string, unknown> = { ...geom, coordinates: transformRingList(geom.coordinates, from, to) };
      delete next.bbox;
      return next;
    }
    case "MultiPolygon": {
      const next: Record<string, unknown> = { ...geom, coordinates: transformPolygonList(geom.coordinates, from, to) };
      delete next.bbox;
      return next;
    }
    case "GeometryCollection": {
      const geometries = Array.isArray(geom.geometries)
        ? geom.geometries.map((child) => transformGeoJsonGeometry(child, from, to))
        : geom.geometries;
      const next: Record<string, unknown> = { ...geom, geometries };
      delete next.bbox;
      return next;
    }
    default:
      return geometry;
  }
}

export function transformGeoJsonFeature(
  feature: unknown,
  from: ChinaCrsKind,
  to: ChinaCrsKind,
): unknown {
  if (!feature || typeof feature !== "object") return feature;
  const record = feature as Record<string, unknown>;
  if (record.type === "Feature") {
    const next: Record<string, unknown> = {
      ...record,
      geometry: transformGeoJsonGeometry(record.geometry, from, to),
    };
    delete next.bbox;
    return next;
  }
  return transformGeoJsonGeometry(feature, from, to);
}

/**
 * Stream-transforms a GeoJSONSeq (.geojsonl) file line-by-line with O(1) memory,
 * supporting arbitrarily large datasets and AbortSignal cancellation.
 */
export async function transformGeoJsonSeqFile(
  inputPath: string,
  outputPath: string,
  from: ChinaCrsKind,
  to: ChinaCrsKind,
  signal?: AbortSignal,
): Promise<void> {
  if (signal?.aborted) throw new Error("GIS operation cancelled.");
  const native = loadGisNativeAddon();
  if (native?.transformGeoJsonSeqFileAsync) {
    try {
      await native.transformGeoJsonSeqFileAsync(JSON.stringify({
        inputPath,
        outputPath,
        from,
        to,
      }));
      if (signal?.aborted) throw new Error("GIS operation cancelled.");
      return;
    } catch (error) {
      if (signal?.aborted || resolveGisEngineMode() === "rust") throw error;
      // Graceful fallback to JS streaming path in auto mode.
    }
  }
  const readStream = createReadStream(inputPath, { encoding: "utf8" });
  const writeStream = createWriteStream(outputPath, { encoding: "utf8" });
  const rl = createInterface({ input: readStream, crlfDelay: Infinity });

  const onAbort = () => {
    rl.close();
    readStream.destroy(new Error("GIS operation cancelled."));
    writeStream.destroy(new Error("GIS operation cancelled."));
  };
  signal?.addEventListener("abort", onAbort, { once: true });

  try {
    for await (const rawLine of rl) {
      if (signal?.aborted) throw new Error("GIS operation cancelled.");
      const cleaned = rawLine.replace(/^\u001e/, "").trim();
      if (!cleaned) continue;
      const parsed = JSON.parse(cleaned);
      const transformed = transformGeoJsonFeature(parsed, from, to);
      const outLine = `${JSON.stringify(transformed)}\n`;
      if (!writeStream.write(outLine)) {
        await new Promise<void>((resolve, reject) => {
          const onDrain = () => { cleanup(); resolve(); };
          const onErr = (err: Error) => { cleanup(); reject(err); };
          const cleanup = () => {
            writeStream.off("drain", onDrain);
            writeStream.off("error", onErr);
          };
          writeStream.once("drain", onDrain);
          writeStream.once("error", onErr);
        });
      }
    }
    await new Promise<void>((resolve, reject) => {
      writeStream.once("error", reject);
      writeStream.end(() => resolve());
    });
  } finally {
    signal?.removeEventListener("abort", onAbort);
    rl.close();
  }
}
