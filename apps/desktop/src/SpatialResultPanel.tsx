// Spatial result viewer: renders geometry columns from a QueryResult on a
// lightweight offline canvas. Mirrors SSMS's "Spatial Results" tab, with
// geometry-aware row sampling and a hard vertex budget for responsive rendering.
import { memo, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Button, Drawer, Input, Modal, Select, Spin, Tag, message } from "antd";
import { Crosshair, Download, Maximize2, Minimize2, Printer, Ruler, Scan, Sparkles, ZoomIn, ZoomOut } from "lucide-react";
import {
  extractMercatorEnvelopeFromSql,
  extractTileZxyFromSql,
  isMvtPreviewValue,
  isSpatialPreviewValue,
  parseMvtTile,
  parseWktGeometry,
  projectMvtGeometry,
  type GeoJSONGeometry,
  type QueryResult,
} from "@db-studio/shared";
import { WbToolButton } from "./workbench/Workbench";
import { isEmptyWkbBrowser, parseWkbBrowser } from "./wkb-browser";
import {
  classifySpatialGeometryType,
  sampleSpatialPreviewRowIndices,
  spatialPreviewFeatureLimit,
  type SpatialPreviewGeometryClass,
} from "./spatial-preview-sampling";
import {
  BASEMAPS_CHANGED_EVENT,
  computeVisibleXyzTiles,
  detectMapCrsKind,
  loadActiveBasemapId,
  loadBasemaps,
  lonLatToMercator,
  mercatorToLonLat,
  saveActiveBasemapId,
  type BasemapLayerConfig,
} from "./basemap-store";
import {
  formatGeodesicArea,
  formatGeodesicDistance,
  geodesicPolygonAreaSqMeters,
  geodesicPolylineMeters,
} from "./geodesic-measure";
import { splitSqlStatements } from "./sql-statements";
import type { MapPrintLaunchContext, PrintExtentSpec } from "./map-print-types";
import {
  basemapConfigToPrintSpec,
  createDefaultLayerSpec,
  extractViewfinderSamplesFromGeoJson,
  WEB_INLINE_MAX_BYTES,
  WEB_INLINE_MAX_FEATURES,
} from "./map-print-utils";
import { MapLibreSpatialResultMap } from "./map/MapLibreSpatialResultMap";

type Feature = {
  geometry: GeoJSONGeometry;
  properties: Record<string, unknown>;
  srid?: number | null;
  rowIndex: number;
  geometryTruncated: boolean;
};

type Bounds = { minX: number; minY: number; maxX: number; maxY: number };
type RendererMode = "single" | "categorized" | "graduated" | "heatmap";
type MeasureMode = "select" | "distance" | "area";
type FeatureStyle = { stroke: string; fill: string; width?: number };

const CATEGORY_COLORS = ["#1677ff", "#13a8a8", "#52c41a", "#fa8c16", "#eb2f96", "#722ed1", "#13c2c2", "#fa541c", "#2f54eb"];
const GRADUATED_COLORS = ["#dbeafe", "#93c5fd", "#3b82f6", "#1d4ed8", "#1e3a8a"];
const PREVIEW_CLASS_LABEL: Record<SpatialPreviewGeometryClass, string> = {
  point: "点",
  multipoint: "多点",
  line: "线",
  polygon: "面",
  mixed: "混合几何",
};

const GEOJSON_TYPES = new Set([
  "Point", "LineString", "Polygon", "MultiPoint", "MultiLineString", "MultiPolygon", "GeometryCollection",
]);

function parseGeoJsonValue(value: unknown): GeoJSONGeometry | undefined {
  let candidate: unknown = value;
  if (typeof value === "string") {
    const trimmed = value.trim();
    if (!trimmed.startsWith("{") || trimmed.length > 512_000) return undefined;
    try { candidate = JSON.parse(trimmed); } catch { return undefined; }
  }
  if (!candidate || typeof candidate !== "object") return undefined;
  const obj = candidate as { type?: unknown; coordinates?: unknown; geometries?: unknown };
  if (typeof obj.type !== "string" || !GEOJSON_TYPES.has(obj.type)) return undefined;
  if (obj.type === "GeometryCollection" && Array.isArray(obj.geometries)) {
    return { type: "GeometryCollection", coordinates: obj.geometries as unknown as never };
  }
  if (Array.isArray(obj.coordinates)) {
    return obj as GeoJSONGeometry;
  }
  return undefined;
}

function parseGeometry(value: unknown, maxVertices?: number): { geometry: GeoJSONGeometry; srid?: number | null; truncated: boolean } | undefined {
  if (isSpatialPreviewValue(value)) {
    return { geometry: value.geometry, srid: value.srid, truncated: value.truncated };
  }
  const parsedWkb = parseWkbBrowser(value, maxVertices === undefined ? {} : { maxVertices });
  if (parsedWkb) {
    return { geometry: parsedWkb.geometry as GeoJSONGeometry, srid: parsedWkb.srid, truncated: parsedWkb.truncated };
  }
  const parsedWkt = parseWktGeometry(value, maxVertices === undefined ? {} : { maxVertices });
  if (parsedWkt) {
    return { geometry: parsedWkt.geometry, srid: parsedWkt.srid, truncated: parsedWkt.truncated };
  }
  const parsedGeoJson = parseGeoJsonValue(value);
  if (parsedGeoJson) {
    return { geometry: parsedGeoJson, truncated: false };
  }
  return undefined;
}

/** Columns that actually contain renderable geometry or MVT vector tiles. */
export function findGeometryColumns(result?: QueryResult): string[] {
  if (!result) return [];
  const declared = (result.columnMetadata ?? [])
    .filter((column) => column.geometryType)
    .map((column) => column.name);
  const sampled = result.columns.filter((name) =>
    sampleSpatialPreviewRowIndices(result.rows.length, 20).some((index) => {
      const value = result.rows[index]?.[name];
      return !!parseGeometry(value, 4) || isMvtPreviewValue(value) || !!parseMvtTile(value);
    }));
  return Array.from(new Set([...declared, ...sampled]));
}

function readRowTileZxy(row: Record<string, unknown>): { z: number; x: number; y: number } | undefined {
  const keys = Object.keys(row);
  const findNum = (candidates: string[]): { key: string; value: number } | undefined => {
    const key = keys.find((k) => candidates.includes(k.toLowerCase()));
    if (!key) return undefined;
    const n = Number(row[key]);
    return Number.isInteger(n) && n >= 0 ? { key: key.toLowerCase(), value: n } : undefined;
  };
  const zHit = findNum(["z", "zoom", "tile_z", "zoom_level"]);
  const xHit = findNum(["x", "tile_x", "col", "tile_column"]);
  const yHit = findNum(["y", "tile_y", "row", "tile_row"]);
  if (!zHit || !xHit || !yHit || zHit.value > 22) return undefined;
  const max = 2 ** zHit.value;
  if (xHit.value >= max || yHit.value >= max) return undefined;
  // MBTiles stores TMS-origin `tile_row` (Y-up); convert to Google XYZ (Y-down).
  const isMbtilesTms = zHit.key === "zoom_level" && xHit.key === "tile_column" && yHit.key === "tile_row";
  const y = isMbtilesTms ? max - 1 - yHit.value : yHit.value;
  return { z: zHit.value, x: xHit.value, y };
}

function visitPositions(value: unknown, visit: (x: number, y: number) => void): void {
  if (!Array.isArray(value)) return;
  if (typeof value[0] === "number" && typeof value[1] === "number") {
    visit(value[0] as number, value[1] as number);
    return;
  }
  for (const child of value) visitPositions(child, visit);
}

function visitGeometryPositions(geometry: GeoJSONGeometry, visit: (x: number, y: number) => void): void {
  if (geometry.type === "GeometryCollection") {
    const extra = geometry as unknown as { geometries?: GeoJSONGeometry[] };
    const children = extra.geometries ?? (geometry.coordinates as unknown as GeoJSONGeometry[]) ?? [];
    for (const child of children) if (child?.type) visitGeometryPositions(child, visit);
    return;
  }
  visitPositions(geometry.coordinates, visit);
}

function boundsOf(features: Feature[]): Bounds | undefined {
  let allMinX = Infinity, allMinY = Infinity, allMaxX = -Infinity, allMaxY = -Infinity;
  let nzMinX = Infinity, nzMinY = Infinity, nzMaxX = -Infinity, nzMaxY = -Infinity;
  for (const feature of features) {
    let fMinX = Infinity, fMinY = Infinity, fMaxX = -Infinity, fMaxY = -Infinity;
    visitGeometryPositions(feature.geometry, (x, y) => {
      if (!Number.isFinite(x) || !Number.isFinite(y)) return;
      fMinX = Math.min(fMinX, x); fMinY = Math.min(fMinY, y);
      fMaxX = Math.max(fMaxX, x); fMaxY = Math.max(fMaxY, y);
    });
    if (!Number.isFinite(fMinX)) continue;
    allMinX = Math.min(allMinX, fMinX); allMinY = Math.min(allMinY, fMinY);
    allMaxX = Math.max(allMaxX, fMaxX); allMaxY = Math.max(allMaxY, fMaxY);
    const isNullIsland =
      Math.abs(fMinX) < 1e-6 && Math.abs(fMaxX) < 1e-6 &&
      Math.abs(fMinY) < 1e-6 && Math.abs(fMaxY) < 1e-6;
    if (!isNullIsland) {
      nzMinX = Math.min(nzMinX, fMinX); nzMinY = Math.min(nzMinY, fMinY);
      nzMaxX = Math.max(nzMaxX, fMaxX); nzMaxY = Math.max(nzMaxY, fMaxY);
    }
  }
  const minX = Number.isFinite(nzMinX) ? nzMinX : allMinX;
  const minY = Number.isFinite(nzMinY) ? nzMinY : allMinY;
  const maxX = Number.isFinite(nzMaxX) ? nzMaxX : allMaxX;
  const maxY = Number.isFinite(nzMaxY) ? nzMaxY : allMaxY;
  if (!Number.isFinite(minX)) return undefined;
  const padX = (maxX - minX) * 0.06 || 0.5;
  const padY = (maxY - minY) * 0.06 || 0.5;
  return { minX: minX - padX, minY: minY - padY, maxX: maxX + padX, maxY: maxY + padY };
}

function valueKey(value: unknown): string {
  if (value === null || value === undefined) return "null:";
  if (typeof value === "object") {
    try { return `object:${JSON.stringify(value)}`; } catch { return "object:[value]"; }
  }
  return `${typeof value}:${String(value)}`;
}

function displayValue(value: unknown): string {
  if (value === null || value === undefined) return "NULL";
  if (isSpatialPreviewValue(value)) return value.wktExcerpt;
  if (value instanceof Uint8Array) return `<二进制 ${value.length} 字节>`;
  if (typeof value === "bigint") return value.toString();
  if (typeof value === "object") {
    try { return JSON.stringify(value); } catch { return "[对象]"; }
  }
  return String(value);
}

function numericValue(value: unknown): number | undefined {
  if (typeof value !== "number" && typeof value !== "string") return undefined;
  if (typeof value === "string" && value.trim() === "") return undefined;
  const number = Number(value);
  return Number.isFinite(number) ? number : undefined;
}

function collectPointCoordinates(geometry: GeoJSONGeometry, points: Array<{ x: number; y: number }>): void {
  if (geometry.type === "GeometryCollection") {
    const extra = geometry as unknown as { geometries?: GeoJSONGeometry[] };
    const children = extra.geometries ?? (geometry.coordinates as unknown as GeoJSONGeometry[]) ?? [];
    for (const child of children) if (child?.type) collectPointCoordinates(child, points);
    return;
  }
  const type = geometry.type.toLowerCase();
  if (type !== "point" && type !== "multipoint") return;
  visitPositions(geometry.coordinates, (x, y) => points.push({ x, y }));
}

function lineLength(points: Array<{ x: number; y: number }>): number {
  let length = 0;
  for (let index = 1; index < points.length; index += 1) {
    length += Math.hypot(points[index].x - points[index - 1].x, points[index].y - points[index - 1].y);
  }
  return length;
}

function polygonArea(points: Array<{ x: number; y: number }>): number {
  if (points.length < 3) return 0;
  let twiceArea = 0;
  for (let index = 0; index < points.length; index += 1) {
    const current = points[index];
    const next = points[(index + 1) % points.length];
    twiceArea += current.x * next.y - next.x * current.y;
  }
  return Math.abs(twiceArea) / 2;
}

function token(name: string, fallback: string): string {
  if (typeof window === "undefined") return fallback;
  return getComputedStyle(document.documentElement).getPropertyValue(name).trim() || fallback;
}

type ScreenPoint = { x: number; y: number };
type Project = (x: number, y: number) => ScreenPoint;

function distanceToSegment(px: number, py: number, a: ScreenPoint, b: ScreenPoint): number {
  const dx = b.x - a.x;
  const dy = b.y - a.y;
  if (dx === 0 && dy === 0) return Math.hypot(px - a.x, py - a.y);
  const t = Math.max(0, Math.min(1, ((px - a.x) * dx + (py - a.y) * dy) / (dx * dx + dy * dy)));
  return Math.hypot(px - (a.x + t * dx), py - (a.y + t * dy));
}

function screenLine(value: unknown, project: Project): ScreenPoint[] {
  const points: ScreenPoint[] = [];
  visitPositions(value, (x, y) => points.push(project(x, y)));
  return points;
}

function nearLine(line: ScreenPoint[], x: number, y: number, threshold: number): boolean {
  if (line.length === 1) {
    return Math.abs(line[0].x - x) <= threshold && Math.abs(line[0].y - y) <= threshold;
  }
  for (let index = 1; index < line.length; index += 1) {
    if (distanceToSegment(x, y, line[index - 1], line[index]) <= threshold) return true;
  }
  return false;
}

function pointInRing(point: ScreenPoint, ring: ScreenPoint[]): boolean {
  let inside = false;
  for (let i = 0, j = ring.length - 1; i < ring.length; j = i, i += 1) {
    const a = ring[i];
    const b = ring[j];
    if ((a.y > point.y) !== (b.y > point.y)
      && point.x < ((b.x - a.x) * (point.y - a.y)) / (b.y - a.y) + a.x) {
      inside = !inside;
    }
  }
  return inside;
}

function polygonHit(rings: ScreenPoint[][], x: number, y: number, threshold: number): boolean {
  if (rings.some((ring) => nearLine(ring, x, y, threshold))) return true;
  const point = { x, y };
  if (!rings.length || !pointInRing(point, rings[0])) return false;
  // Inner rings are holes: a point inside a hole does not hit the polygon.
  return !rings.slice(1).some((hole) => pointInRing(point, hole));
}

/** Hit-test the whole geometry, including polygon interiors and line segments. */
function geometryHits(geometry: GeoJSONGeometry, x: number, y: number, project: Project, threshold: number): boolean {
  if (geometry.type === "GeometryCollection") {
    const extra = geometry as unknown as { geometries?: GeoJSONGeometry[] };
    const children = extra.geometries ?? (geometry.coordinates as unknown as GeoJSONGeometry[]) ?? [];
    return children.some((child) => child && child.type && geometryHits(child, x, y, project, threshold));
  }
  const type = geometry.type.toLowerCase();
  if (type === "point" || type === "multipoint") {
    const positions = type === "point" ? [geometry.coordinates] : (geometry.coordinates as unknown[]);
    return positions.some((position) => {
      const point = screenLine(position, project);
      return point.length > 0 && nearLine(point, x, y, threshold);
    });
  }
  if (type === "linestring") return nearLine(screenLine(geometry.coordinates, project), x, y, threshold);
  if (type === "multilinestring") {
    return (geometry.coordinates as unknown[]).some((line) => nearLine(screenLine(line, project), x, y, threshold));
  }
  if (type === "polygon") {
    return polygonHit((geometry.coordinates as unknown[]).map((ring) => screenLine(ring, project)), x, y, threshold);
  }
  if (type === "multipolygon") {
    return (geometry.coordinates as unknown[]).some((polygon) =>
      polygonHit((polygon as unknown[]).map((ring) => screenLine(ring, project)), x, y, threshold));
  }
  return false;
}

function drawGeometry(
  ctx: CanvasRenderingContext2D,
  geometry: GeoJSONGeometry,
  project: (x: number, y: number) => { x: number; y: number },
  style: FeatureStyle,
): void {
  if (geometry.type === "GeometryCollection") {
    const extra = geometry as unknown as { geometries?: GeoJSONGeometry[] };
    const children = extra.geometries ?? (geometry.coordinates as unknown as GeoJSONGeometry[]) ?? [];
    for (const child of children) {
      if (child && child.type) drawGeometry(ctx, child, project, style);
    }
    return;
  }
  const type = geometry.type.toLowerCase();
  ctx.strokeStyle = style.stroke;
  ctx.fillStyle = style.fill;
  ctx.lineWidth = style.width ?? 1.6;
  ctx.lineJoin = "round";
  ctx.lineCap = "round";

  const ring = (positions: unknown) => {
    ctx.beginPath();
    let started = false;
    visitPositions(positions, (x, y) => {
      const point = project(x, y);
      if (!started) { ctx.moveTo(point.x, point.y); started = true; }
      else ctx.lineTo(point.x, point.y);
    });
  };

  if (type === "point" || type === "multipoint") {
    visitPositions(geometry.coordinates, (x, y) => {
      const point = project(x, y);
      ctx.beginPath();
      ctx.arc(point.x, point.y, 3.2, 0, Math.PI * 2);
      ctx.fillStyle = style.stroke;
      ctx.fill();
      ctx.strokeStyle = "#ffffff";
      ctx.lineWidth = 1;
      ctx.stroke();
      ctx.strokeStyle = style.stroke;
      ctx.lineWidth = style.width ?? 1.6;
    });
    return;
  }
  if (type === "linestring" || type === "multilinestring") {
    const lines = type === "linestring" ? [geometry.coordinates] : (geometry.coordinates as unknown[]);
    for (const line of lines) { ring(line); ctx.stroke(); }
    return;
  }
  if (type === "polygon" || type === "multipolygon") {
    const polygons = type === "polygon" ? [geometry.coordinates] : (geometry.coordinates as unknown[]);
    for (const polygon of polygons) {
      const rings = polygon as unknown[];
      ctx.beginPath();
      for (const positions of rings) {
        let started = false;
        visitPositions(positions, (x, y) => {
          const point = project(x, y);
          if (!started) { ctx.moveTo(point.x, point.y); started = true; }
          else ctx.lineTo(point.x, point.y);
        });
        ctx.closePath();
      }
      ctx.fill();
      ctx.stroke();
    }
  }
}

function SpatialResultPanel({
  open, result, sql, connectionId, executedSql, executedParameters, onClose, canSaveLayer = false, onSaveLayer, scoreLabels = false,
}: {
  open: boolean;
  result?: QueryResult;
  sql?: string;
  connectionId?: string;
  executedSql?: string;
  executedParameters?: unknown[];
  onClose: () => void;
  canSaveLayer?: boolean;
  scoreLabels?: boolean;
  onSaveLayer?: (name: string) => void;
}) {
  const [hydratedResult, setHydratedResult] = useState<QueryResult | undefined>(undefined);
  const [hydrating, setHydrating] = useState(false);

  useEffect(() => {
    if (!open || !result?.deferredLargeValues || !result.resultId) {
      setHydratedResult(undefined);
      setHydrating(false);
      return;
    }
    let cancelled = false;
    setHydratedResult(undefined);
    setHydrating(true);
    void window.dbStudio.database.getCachedResult(result.resultId)
      .then((full) => {
        if (cancelled) return;
        setHydratedResult(full ?? result);
      })
      .catch(() => {
        if (!cancelled) setHydratedResult(result);
      })
      .finally(() => {
        if (!cancelled) setHydrating(false);
      });
    return () => { cancelled = true; };
  }, [open, result]);

  const effectiveResult = result?.deferredLargeValues && result.resultId ? hydratedResult : result;
  const geometryColumns = useMemo(() => {
    if (scoreLabels && effectiveResult?.columns.includes("geometry")) return ["geometry"];
    return findGeometryColumns(effectiveResult);
  }, [effectiveResult, scoreLabels]);
  const emptyGeometryColumn = useMemo(() => {
    if (!effectiveResult || geometryColumns.length > 0) return undefined;
    const sampleIndexes = sampleSpatialPreviewRowIndices(effectiveResult.rows.length, 20);
    return effectiveResult.columns.find((name) =>
      sampleIndexes.some((index) => {
        const value = effectiveResult.rows[index]?.[name];
        if (isEmptyWkbBrowser(value)) return true;
        return typeof value === "string" && /^(?:SRID=\d+;)?\s*(?:POINT|LINESTRING|POLYGON|MULTIPOINT|MULTILINESTRING|MULTIPOLYGON|GEOMETRYCOLLECTION)\s*(?:Z|M|ZM)?\s*EMPTY$/i.test(value.trim());
      }),
    );
  }, [effectiveResult, geometryColumns]);
  const [column, setColumn] = useState("");
  useEffect(() => {
    if (!geometryColumns.includes(column)) setColumn(geometryColumns[0] ?? "");
  }, [geometryColumns, column]);

  const sourceRows = effectiveResult?.rows.length ?? 0;
  const geometryClass = useMemo<SpatialPreviewGeometryClass>(() => {
    if (!effectiveResult || !column) return "mixed";
    const declared = effectiveResult.columnMetadata?.find((item) => item.name === column)?.geometryType;
    if (declared && declared !== "Unknown") return classifySpatialGeometryType(declared);
    const sampleIndexes = sampleSpatialPreviewRowIndices(effectiveResult.rows.length, 32);
    const detected = new Set<SpatialPreviewGeometryClass>();
    for (const index of sampleIndexes) {
      const parsed = parseGeometry(effectiveResult.rows[index]?.[column], 4);
      if (parsed) detected.add(classifySpatialGeometryType(parsed.geometry.type));
      if (detected.size > 1) return "mixed";
    }
    return detected.values().next().value ?? "mixed";
  }, [effectiveResult, column]);
  const previewLimit = spatialPreviewFeatureLimit(geometryClass);
  const previewRowIndexes = useMemo(
    () => sampleSpatialPreviewRowIndices(sourceRows, previewLimit),
    [sourceRows, previewLimit],
  );
  const isMvtColumn = useMemo(() => {
    if (!effectiveResult || !column) return false;
    const sampleIndexes = sampleSpatialPreviewRowIndices(effectiveResult.rows.length, 10);
    return sampleIndexes.some((idx) => {
      const value = effectiveResult.rows[idx]?.[column];
      return isMvtPreviewValue(value) || !!parseMvtTile(value);
    });
  }, [effectiveResult, column]);

  const sqlEnvelope = useMemo(() => extractMercatorEnvelopeFromSql(sql), [sql]);
  const sqlZxy = useMemo(() => extractTileZxyFromSql(sql), [sql]);
  const [mvtRowIndex, setMvtRowIndex] = useState(0);
  const [mvtLayerFilter, setMvtLayerFilter] = useState("");
  const [mvtZInput, setMvtZInput] = useState(() => (sqlZxy ? String(sqlZxy.z) : ""));
  const [mvtXInput, setMvtXInput] = useState(() => (sqlZxy ? String(sqlZxy.x) : ""));
  const [mvtYInput, setMvtYInput] = useState(() => (sqlZxy ? String(sqlZxy.y) : ""));

  useEffect(() => {
    setMvtRowIndex(0);
    setMvtLayerFilter("");
    setMvtZInput(sqlZxy ? String(sqlZxy.z) : "");
    setMvtXInput(sqlZxy ? String(sqlZxy.x) : "");
    setMvtYInput(sqlZxy ? String(sqlZxy.y) : "");
  }, [effectiveResult, column, sqlZxy]);

  const manualMvtZxy = useMemo(() => {
    if (!mvtZInput.trim() || !mvtXInput.trim() || !mvtYInput.trim()) return undefined;
    const z = Number(mvtZInput.trim());
    const x = Number(mvtXInput.trim());
    const y = Number(mvtYInput.trim());
    if (!Number.isInteger(z) || z < 0 || z > 22) return undefined;
    const max = 2 ** z;
    if (!Number.isInteger(x) || !Number.isInteger(y) || x < 0 || y < 0 || x >= max || y >= max) return undefined;
    return { z, x, y };
  }, [mvtZInput, mvtXInput, mvtYInput]);

  const mvtHasRowZxy = useMemo(() => {
    if (!isMvtColumn || !effectiveResult) return false;
    return effectiveResult.rows.some((row) => !!readRowTileZxy(row));
  }, [isMvtColumn, effectiveResult]);

  const mvtParsed = useMemo(() => {
    if (!open || !isMvtColumn || !effectiveResult || !column) return { features: [] as Feature[], layers: [] as string[], tileExtent: 4096, isGeoReferenced: false };
    const layerSet = new Set<string>();
    const out: Feature[] = [];
    let tileExtent = 4096;
    let isGeoReferenced = false;
    const rowIndices = mvtHasRowZxy
      ? Array.from({ length: Math.min(effectiveResult.rows.length, 64) }, (_, i) => i)
      : [Math.min(mvtRowIndex, Math.max(0, effectiveResult.rows.length - 1))];

    for (const idx of rowIndices) {
      const row = effectiveResult.rows[idx];
      if (!row) continue;
      const tile = parseMvtTile(row[column]);
      if (!tile) continue;
      const zxy = readRowTileZxy(row) ?? manualMvtZxy;
      const env = zxy ? undefined : sqlEnvelope;
      if (zxy || env) isGeoReferenced = true;
      for (const layer of tile.layers) {
        layerSet.add(layer.name);
        tileExtent = layer.extent || 4096;
        if (mvtLayerFilter && layer.name !== mvtLayerFilter) continue;
        for (const feat of layer.features) {
          out.push({
            geometry: projectMvtGeometry(feat.geometry, layer.extent, zxy, env),
            srid: (zxy || env) ? 3857 : undefined,
            properties: {
              _layer: layer.name,
              ...(feat.id !== undefined ? { _id: feat.id } : {}),
              ...(zxy ? { _tile: `${zxy.z}/${zxy.x}/${zxy.y}` } : {}),
              ...feat.properties,
            },
            rowIndex: idx + 1,
            geometryTruncated: false,
          });
        }
      }
    }
    return { features: out, layers: Array.from(layerSet), tileExtent, isGeoReferenced };
  }, [open, isMvtColumn, effectiveResult, column, mvtHasRowZxy, mvtRowIndex, manualMvtZxy, mvtLayerFilter]);

  const [parsedWkbFeatures, setParsedWkbFeatures] = useState<Feature[]>([]);
  const [parsingProgress, setParsingProgress] = useState<{ loading: boolean; processed: number; total: number }>({
    loading: false,
    processed: 0,
    total: 0,
  });

  useEffect(() => {
    if (!open || hydrating || isMvtColumn || !effectiveResult || !column || previewRowIndexes.length === 0) {
      setParsedWkbFeatures([]);
      setParsingProgress({ loading: false, processed: 0, total: 0 });
      return;
    }

    let cancelled = false;
    let rafId = 0;
    const total = previewRowIndexes.length;
    const CHUNK_SIZE = 1500;
    const accumulated: Feature[] = [];
    let cursor = 0;

    // Immediately show loading overlay so the Drawer opens and paints on frame 1
    // before heavy WKB parsing begins.
    setParsedWkbFeatures([]);
    setParsingProgress({ loading: true, processed: 0, total });

    const processChunk = () => {
      if (cancelled) return;
      const end = Math.min(cursor + CHUNK_SIZE, total);
      for (; cursor < end; cursor += 1) {
        const index = previewRowIndexes[cursor]!;
        const row = effectiveResult.rows[index];
        if (!row) continue;
        const parsed = parseGeometry(row[column]);
        if (!parsed) continue;
        const properties: Record<string, unknown> = {};
        for (const name of effectiveResult.columns) {
          if (name !== column) properties[name] = row[name];
        }
        accumulated.push({
          geometry: parsed.geometry,
          srid: parsed.srid,
          properties,
          rowIndex: index + 1,
          geometryTruncated: parsed.truncated,
        });
      }

      if (cursor < total) {
        setParsingProgress({ loading: true, processed: cursor, total });
        rafId = window.requestAnimationFrame(processChunk);
      } else {
        setParsedWkbFeatures(accumulated);
        setParsingProgress({ loading: false, processed: total, total });
      }
    };

    // Defer first chunk by 1 animation frame so the Drawer visibly appears first.
    rafId = window.requestAnimationFrame(processChunk);

    return () => {
      cancelled = true;
      if (rafId) window.cancelAnimationFrame(rafId);
    };
  }, [open, hydrating, isMvtColumn, effectiveResult, column, previewRowIndexes]);

  const features = isMvtColumn ? mvtParsed.features : parsedWkbFeatures;
  const geometryTruncated = useMemo(() => features.some((feature) => feature.geometryTruncated), [features]);

  const bounds = useMemo(() => boundsOf(features), [features]);
  const [basemaps, setBasemaps] = useState<BasemapLayerConfig[]>(() => loadBasemaps().filter((b) => b.enabled));
  const [activeBasemapId, setActiveBasemapId] = useState<string>(() => loadActiveBasemapId());
  const [tileRevision, setTileRevision] = useState(0);
  const tileCacheRef = useRef<Map<string, HTMLImageElement | "loading" | "error">>(new Map());
  const tileRedrawRafRef = useRef<number | null>(null);

  useEffect(() => {
    const sync = () => setBasemaps(loadBasemaps().filter((b) => b.enabled));
    sync();
    window.addEventListener(BASEMAPS_CHANGED_EVENT, sync);
    return () => {
      window.removeEventListener(BASEMAPS_CHANGED_EVENT, sync);
      if (tileRedrawRafRef.current !== null) {
        cancelAnimationFrame(tileRedrawRafRef.current);
        tileRedrawRafRef.current = null;
      }
    };
  }, []);

  const activeBasemap = useMemo(
    () => basemaps.find((b) => b.id === activeBasemapId),
    [basemaps, activeBasemapId],
  );
  const sampleSrid = useMemo(() => features.find((f) => f.srid !== undefined && f.srid !== null)?.srid, [features]);
  const crsKind = useMemo(() => {
    if (isMvtColumn) return mvtParsed.isGeoReferenced ? "3857" : "other";
    return detectMapCrsKind({ srid: sampleSrid, bounds });
  }, [isMvtColumn, mvtParsed.isGeoReferenced, sampleSrid, bounds]);
  const useMercatorProjection = Boolean(activeBasemap && (crsKind === "4326" || crsKind === "3857"));

  const renderBounds = useMemo<Bounds | undefined>(() => {
    if (!bounds) return undefined;
    if (useMercatorProjection && crsKind === "4326") {
      const sw = lonLatToMercator(bounds.minX, bounds.minY);
      const ne = lonLatToMercator(bounds.maxX, bounds.maxY);
      return { minX: sw.x, minY: sw.y, maxX: ne.x, maxY: ne.y };
    }
    return bounds;
  }, [bounds, useMercatorProjection, crsKind]);
  const [selected, setSelected] = useState<Feature | null>(null);
  const [webglFailed, setWebglFailed] = useState(false);
  const styleFields = useMemo(() => result?.columns.filter((name) => name !== column) ?? [], [result, column]);
  const [renderer, setRenderer] = useState<RendererMode>("single");
  const [styleField, setStyleField] = useState("");
  const [toolMode, setToolMode] = useState<MeasureMode>("select");
  const [measurePoints, setMeasurePoints] = useState<Array<{ x: number; y: number }>>([]);
  const [measurementFinished, setMeasurementFinished] = useState(false);
  useEffect(() => {
    if (!styleFields.includes(styleField)) setStyleField(styleFields[0] ?? "");
  }, [styleFields, styleField]);
  useEffect(() => {
    setSelected(null);
    setMeasurePoints([]);
    setMeasurementFinished(false);
    setToolMode("select");
  }, [result, column]);
  useEffect(() => {
    const onLocateFeature = (event: Event) => {
      const detail = (event as CustomEvent<{ sourceRowIndex?: number }>).detail;
      if (typeof detail?.sourceRowIndex !== "number") return;
      const hit = features.find((f) => f.rowIndex === detail.sourceRowIndex);
      if (hit) setSelected(hit);
    };
    window.addEventListener("db-studio:locate-spatial-feature", onLocateFeature);
    return () => window.removeEventListener("db-studio:locate-spatial-feature", onLocateFeature);
  }, [features]);

  const categories = useMemo(() => {
    if (renderer !== "categorized" || !styleField) return [];
    const values = new Map<string, { key: string; label: string }>();
    let hasOther = false;
    for (const feature of features) {
      const value = feature.properties[styleField];
      const key = valueKey(value);
      if (values.has(key)) continue;
      if (values.size < CATEGORY_COLORS.length) values.set(key, { key, label: displayValue(value) });
      else hasOther = true;
    }
    const list = Array.from(values.values());
    if (hasOther) list.push({ key: "__other__", label: "其他" });
    return list;
  }, [features, renderer, styleField]);
  const categoryColors = useMemo(() => new Map(categories.map((category, index) => [category.key, CATEGORY_COLORS[index % CATEGORY_COLORS.length]])), [categories]);

  const graduated = useMemo(() => {
    if (renderer !== "graduated" || !styleField) return { breaks: [] as number[], values: [] as number[] };
    const values = features.map((feature) => numericValue(feature.properties[styleField])).filter((value): value is number => value !== undefined).sort((a, b) => a - b);
    const breaks = values.length > 1
      ? [0.2, 0.4, 0.6, 0.8].map((quantile) => values[Math.min(values.length - 1, Math.floor((values.length - 1) * quantile))])
      : [];
    return { breaks, values };
  }, [features, renderer, styleField]);

  const heatPoints = useMemo(() => {
    if (renderer !== "heatmap") return [];
    const points: Array<{ x: number; y: number }> = [];
    for (const feature of features) collectPointCoordinates(feature.geometry, points);
    return points;
  }, [features, renderer]);

  const useMapLibre = !webglFailed && (!isMvtColumn || mvtParsed.isGeoReferenced) && (crsKind === "4326" || crsKind === "3857") && features.length > 0;
  const mapLibreFeatures = useMemo(() => {
    if (!useMapLibre) return [];
    return features.map((f) => {
      let color = "#2563eb";
      if (renderer === "categorized" && styleField) {
        const key = String(f.properties[styleField] ?? "(空)");
        color = categoryColors.get(key) ?? "#64748b";
      } else if (renderer === "graduated" && styleField && graduated.breaks.length > 0) {
        const num = numericValue(f.properties[styleField]);
        if (num !== undefined) {
          let bin = 0;
          for (const br of graduated.breaks) {
            if (num > br) bin += 1;
          }
          color = GRADUATED_COLORS[Math.min(bin, GRADUATED_COLORS.length - 1)] ?? "#2563eb";
        }
      }
      return {
        rowIndex: f.rowIndex,
        geometry: f.geometry,
        color,
        properties: f.properties,
      };
    });
  }, [useMapLibre, features, renderer, styleField, categoryColors, graduated]);

  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const wheelCleanupRef = useRef<(() => void) | null>(null);
  const wheelHandlerRef = useRef<(event: WheelEvent) => void>(() => undefined);
  const wrapObserver = useRef<ResizeObserver | null>(null);
  // The drawer portal mounts after our effects, so measure via a callback ref.
  const setWrapRef = useCallback((node: HTMLDivElement | null) => {
    wrapObserver.current?.disconnect();
    wrapObserver.current = null;
    if (!node) return;
    const measure = () => {
      const width = node.clientWidth;
      const height = node.clientHeight;
      if (width === 0 || height === 0) return;
      setSize((previous) => (previous.width === width && previous.height === height ? previous : { width, height }));
    };
    measure();
    wrapObserver.current = new ResizeObserver(measure);
    wrapObserver.current.observe(node);
  }, []);
  const setCanvasRef = useCallback((node: HTMLCanvasElement | null) => {
    wheelCleanupRef.current?.();
    wheelCleanupRef.current = null;
    canvasRef.current = node;
    if (!node) return;
    const listener = (event: WheelEvent) => wheelHandlerRef.current(event);
    node.addEventListener("wheel", listener, { passive: false });
    wheelCleanupRef.current = () => node.removeEventListener("wheel", listener);
  }, []);
  const [size, setSize] = useState({ width: 0, height: 0 });
  const sizeRef = useRef(size);
  sizeRef.current = size;
  const [maximized, setMaximized] = useState(false);
  const [view, setView] = useState({ zoom: 1, panX: 0, panY: 0 });
  const dragRef = useRef<{ pointerId: number; x: number; y: number; panX: number; panY: number } | null>(null);
  const panRafRef = useRef<number>(0);
  const pendingPanRef = useRef<{ panX: number; panY: number } | null>(null);
  useEffect(() => () => {
    if (panRafRef.current) window.cancelAnimationFrame(panRafRef.current);
  }, []);

  const baseZoomLevel = useMemo(() => {
    if (!bounds) return 10;
    const isGeographic = bounds.minX >= -185 && bounds.maxX <= 185 && bounds.minY >= -95 && bounds.maxY <= 95;
    if (!isGeographic) return 10;
    const span = Math.max(bounds.maxX - bounds.minX, bounds.maxY - bounds.minY, 1e-6);
    return Math.max(2, Math.min(18, Math.round(Math.log2(360 / span))));
  }, [bounds]);
  const minZoom = Math.pow(2, 2 - baseZoomLevel);
  const maxZoom = Math.pow(2, 20 - baseZoomLevel);
  const currentZoomLevel = Math.max(2, Math.min(20, Math.round(baseZoomLevel + Math.log2(Math.max(view.zoom, 1e-6)))));

  const zoomByLevel = useCallback((deltaLevel: number, anchor?: ScreenPoint) => {
    setView((current) => {
      const factor = Math.pow(2, deltaLevel);
      const nextZoom = Math.min(maxZoom, Math.max(minZoom, current.zoom * factor));
      if (nextZoom === current.zoom) return current;
      const ratio = nextZoom / current.zoom;
      const ax = anchor ? anchor.x - sizeRef.current.width / 2 : 0;
      const ay = anchor ? anchor.y - sizeRef.current.height / 2 : 0;
      return {
        zoom: nextZoom,
        panX: ax - (ax - current.panX) * ratio,
        panY: ay - (ay - current.panY) * ratio,
      };
    });
  }, [minZoom, maxZoom]);

  const projectMercator = useMemo(() => {
    if (!renderBounds || size.width === 0 || size.height === 0) return undefined;
    const dx = renderBounds.maxX - renderBounds.minX || 1;
    const dy = renderBounds.maxY - renderBounds.minY || 1;
    const scale = Math.min((size.width - 48) / dx, (size.height - 48) / dy);
    const centerX = (renderBounds.minX + renderBounds.maxX) / 2;
    const centerY = (renderBounds.minY + renderBounds.maxY) / 2;
    return (mx: number, my: number) => ({
      x: (mx - centerX) * scale * view.zoom + size.width / 2 + view.panX,
      y: (centerY - my) * scale * view.zoom + size.height / 2 + view.panY,
    });
  }, [renderBounds, size, view]);

  const unprojectMercator = useMemo(() => {
    if (!renderBounds || size.width === 0 || size.height === 0) return undefined;
    const dx = renderBounds.maxX - renderBounds.minX || 1;
    const dy = renderBounds.maxY - renderBounds.minY || 1;
    const scale = Math.min((size.width - 48) / dx, (size.height - 48) / dy);
    const centerX = (renderBounds.minX + renderBounds.maxX) / 2;
    const centerY = (renderBounds.minY + renderBounds.maxY) / 2;
    return (point: ScreenPoint) => ({
      x: centerX + (point.x - size.width / 2 - view.panX) / (scale * view.zoom),
      y: centerY - (point.y - size.height / 2 - view.panY) / (scale * view.zoom),
    });
  }, [renderBounds, size, view]);

  const project = useMemo(() => {
    if (!projectMercator) return undefined;
    if (useMercatorProjection && crsKind === "4326") {
      return (x: number, y: number) => {
        const m = lonLatToMercator(x, y);
        return projectMercator(m.x, m.y);
      };
    }
    return projectMercator;
  }, [projectMercator, useMercatorProjection, crsKind]);

  const unproject = useMemo(() => {
    if (!unprojectMercator) return undefined;
    if (useMercatorProjection && crsKind === "4326") {
      return (point: ScreenPoint) => {
        const m = unprojectMercator(point);
        const ll = mercatorToLonLat(m.x, m.y);
        return { x: ll.lon, y: ll.lat };
      };
    }
    return unprojectMercator;
  }, [unprojectMercator, useMercatorProjection, crsKind]);

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas || !open || size.width === 0 || size.height === 0) return;
    canvas.width = size.width;
    canvas.height = size.height;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;
    ctx.clearRect(0, 0, size.width, size.height);
    ctx.fillStyle = token("--wb-bg-subtle", "#f7f8fa");
    ctx.fillRect(0, 0, size.width, size.height);
    if (useMercatorProjection && activeBasemap && projectMercator && unprojectMercator) {
      const topLeft = unprojectMercator({ x: 0, y: 0 });
      const bottomRight = unprojectMercator({ x: size.width, y: size.height });
      const visibleTiles = computeVisibleXyzTiles(
        activeBasemap,
        {
          minX: Math.min(topLeft.x, bottomRight.x),
          maxX: Math.max(topLeft.x, bottomRight.x),
          minY: Math.min(topLeft.y, bottomRight.y),
          maxY: Math.max(topLeft.y, bottomRight.y),
        },
        size.width,
        size.height,
      );
      const scheduleRedraw = () => {
        if (tileRedrawRafRef.current !== null) return;
        tileRedrawRafRef.current = window.requestAnimationFrame(() => {
          tileRedrawRafRef.current = null;
          setTileRevision((n) => n + 1);
        });
      };
      ctx.save();
      ctx.globalAlpha = activeBasemap.opacity ?? 1;
      for (const tile of visibleTiles) {
        const cached = tileCacheRef.current.get(tile.url);
        if (cached instanceof HTMLImageElement) {
          const nw = projectMercator(tile.minMx, tile.maxMy);
          const se = projectMercator(tile.maxMx, tile.minMy);
          ctx.drawImage(cached, nw.x, nw.y, se.x - nw.x + 0.5, se.y - nw.y + 0.5);
        } else if (!cached) {
          tileCacheRef.current.set(tile.url, "loading");
          const img = new Image();
          img.referrerPolicy = "no-referrer";
          img.onload = () => {
            if (tileCacheRef.current.size > 400) tileCacheRef.current.clear();
            tileCacheRef.current.set(tile.url, img);
            scheduleRedraw();
          };
          img.onerror = () => {
            tileCacheRef.current.set(tile.url, "error");
          };
          img.src = tile.url;
        }
      }
      ctx.restore();
    } else {
      ctx.strokeStyle = token("--wb-border", "#e2e4e8");
      ctx.lineWidth = 1;
      for (let x = 0; x <= size.width; x += 64) {
        ctx.beginPath(); ctx.moveTo(x, 0); ctx.lineTo(x, size.height); ctx.stroke();
      }
      for (let y = 0; y <= size.height; y += 64) {
        ctx.beginPath(); ctx.moveTo(0, y); ctx.lineTo(size.width, y); ctx.stroke();
      }
    }
    if (!project) return;
    if (isMvtColumn && !mvtParsed.isGeoReferenced) {
      // Draw dashed tile boundary (0..extent) in local MVT coordinate space.
      const tl = project(0, mvtParsed.tileExtent);
      const br = project(mvtParsed.tileExtent, 0);
      ctx.save();
      ctx.strokeStyle = "#94a3b8";
      ctx.lineWidth = 1.2;
      ctx.setLineDash([5, 4]);
      ctx.strokeRect(tl.x, tl.y, br.x - tl.x, br.y - tl.y);
      ctx.restore();
    }
    const brand = token("--wb-brand", "#1677ff");
    if (renderer === "heatmap") {
      const cellSize = 16;
      const columns = Math.ceil(size.width / cellSize) + 5;
      const bins = new Map<number, { x: number; y: number; count: number }>();
      for (const point of heatPoints) {
        const screen = project(point.x, point.y);
        if (screen.x < -32 || screen.y < -32 || screen.x > size.width + 32 || screen.y > size.height + 32) continue;
        const cellX = Math.floor(screen.x / cellSize) + 2;
        const cellY = Math.floor(screen.y / cellSize) + 2;
        const key = cellY * columns + cellX;
        const bin = bins.get(key);
        if (bin) { bin.x += screen.x; bin.y += screen.y; bin.count += 1; }
        else bins.set(key, { x: screen.x, y: screen.y, count: 1 });
      }
      let maximumDensity = 1;
      for (const bin of bins.values()) maximumDensity = Math.max(maximumDensity, bin.count);
      for (const bin of bins.values()) {
        const x = bin.x / bin.count;
        const y = bin.y / bin.count;
        const intensity = Math.sqrt(bin.count / maximumDensity);
        const radius = 30;
        const gradient = ctx.createRadialGradient(x, y, 0, x, y, radius);
        gradient.addColorStop(0, `rgba(220,38,38,${0.36 + intensity * 0.48})`);
        gradient.addColorStop(0.42, `rgba(245,158,11,${0.18 + intensity * 0.3})`);
        gradient.addColorStop(1, "rgba(22,119,255,0)");
        ctx.fillStyle = gradient;
        ctx.fillRect(x - radius, y - radius, radius * 2, radius * 2);
      }
    } else {
      for (const feature of features) {
        let color = brand;
        if (renderer === "categorized" && styleField) {
          const key = valueKey(feature.properties[styleField]);
          color = categoryColors.get(key) ?? categoryColors.get("__other__") ?? brand;
        } else if (renderer === "graduated" && styleField) {
          const value = numericValue(feature.properties[styleField]);
          if (value !== undefined) {
            const band = graduated.breaks.findIndex((limit) => value <= limit);
            color = GRADUATED_COLORS[band < 0 ? GRADUATED_COLORS.length - 1 : band];
          }
        }
        drawGeometry(ctx, feature.geometry, project, { stroke: color, fill: `${color}2e` });
        const score = feature.properties.score;
        if (scoreLabels && typeof score === "number" && Number.isFinite(score) && feature.geometry.type === "Point") {
          const [x, y] = feature.geometry.coordinates as number[];
          const anchor = project(x, y);
          ctx.save();
          const label = score.toFixed(4);
          ctx.font = "12px sans-serif";
          ctx.strokeStyle = "#fff";
          ctx.lineWidth = 3;
          ctx.strokeText(label, anchor.x + 6, anchor.y - 5);
          ctx.fillStyle = "#172554";
          ctx.fillText(label, anchor.x + 6, anchor.y - 5);
          ctx.restore();
        }
      }
    }
    if (selected) drawGeometry(ctx, selected.geometry, project, { stroke: "#f59e0b", fill: "rgba(245,158,11,0.24)", width: 2.8 });

    if (measurePoints.length > 0) {
      const screenPoints = measurePoints.map((point) => project(point.x, point.y));
      const isClosedArea = toolMode === "area" && screenPoints.length >= 3;
      ctx.beginPath();
      screenPoints.forEach((point, index) => index === 0 ? ctx.moveTo(point.x, point.y) : ctx.lineTo(point.x, point.y));
      if (isClosedArea) ctx.closePath();
      if (isClosedArea) {
        ctx.fillStyle = measurementFinished ? "rgba(245,158,11,0.24)" : "rgba(245,158,11,0.16)";
        ctx.fill();
      }
      ctx.strokeStyle = "#d97706";
      ctx.lineWidth = 2;
      if (!measurementFinished) ctx.setLineDash([6, 4]);
      ctx.stroke();
      ctx.setLineDash([]);
      for (const point of screenPoints) {
        ctx.beginPath(); ctx.arc(point.x, point.y, 4, 0, Math.PI * 2);
        ctx.fillStyle = "#f59e0b"; ctx.fill();
        ctx.lineWidth = 1.5;
        ctx.strokeStyle = "#ffffff"; ctx.stroke();
      }
    }
  }, [features, open, scoreLabels, project, projectMercator, unprojectMercator, useMercatorProjection, activeBasemap, tileRevision, size, renderer, styleField, categoryColors, graduated, heatPoints, selected, measurePoints, toolMode, measurementFinished]);

  wheelHandlerRef.current = (event: WheelEvent) => {
    event.preventDefault();
    const canvas = canvasRef.current;
    const rect = canvas?.getBoundingClientRect();
    const anchor = rect ? { x: event.clientX - rect.left, y: event.clientY - rect.top } : undefined;
    zoomByLevel(event.deltaY < 0 ? 1 : -1, anchor);
  };

  function localPoint(event: React.PointerEvent<HTMLCanvasElement>) {
    const rect = event.currentTarget.getBoundingClientRect();
    return { x: event.clientX - rect.left, y: event.clientY - rect.top };
  }

  function hitTest(x: number, y: number): Feature | null {
    if (!project) return null;
    // Topmost first; polygon interiors and line segments are hit as well as vertices.
    for (let index = features.length - 1; index >= 0; index -= 1) {
      const feature = features[index];
      if (geometryHits(feature.geometry, x, y, project, 6)) return feature;
    }
    return null;
  }

  const isGeodesicMeasurable = crsKind === "4326" || crsKind === "3857";
  const measuredText = isGeodesicMeasurable
    ? (toolMode === "area"
      ? formatGeodesicArea(geodesicPolygonAreaSqMeters(measurePoints, crsKind))
      : formatGeodesicDistance(geodesicPolylineMeters(measurePoints, crsKind)))
    : (toolMode === "area"
      ? `${polygonArea(measurePoints).toLocaleString(undefined, { maximumFractionDigits: 3 })} 地图单位²`
      : `${lineLength(measurePoints).toLocaleString(undefined, { maximumFractionDigits: 3 })} 地图单位`);

  function zoomToSelected() {
    if (!selected || !bounds || !project || size.width === 0 || size.height === 0) return;
    let minX = Infinity, minY = Infinity, maxX = -Infinity, maxY = -Infinity;
    visitGeometryPositions(selected.geometry, (x, y) => {
      const point = project(x, y);
      minX = Math.min(minX, point.x); minY = Math.min(minY, point.y);
      maxX = Math.max(maxX, point.x); maxY = Math.max(maxY, point.y);
    });
    if (!Number.isFinite(minX)) return;
    const featureWidth = Math.max((maxX - minX) / view.zoom, 12);
    const featureHeight = Math.max((maxY - minY) / view.zoom, 12);
    const zoom = Math.max(minZoom, Math.min(maxZoom, Math.min((size.width - 72) / featureWidth, (size.height - 72) / featureHeight)));
    const midX = (minX + maxX) / 2;
    const midY = (minY + maxY) / 2;
    const baseCenterX = (midX - size.width / 2 - view.panX) / view.zoom + size.width / 2;
    const baseCenterY = (midY - size.height / 2 - view.panY) / view.zoom + size.height / 2;
    setView({ zoom, panX: -(baseCenterX - size.width / 2) * zoom, panY: -(baseCenterY - size.height / 2) * zoom });
  }

  function setMeasureMode(mode: MeasureMode) {
    setToolMode(mode);
    setMeasurePoints([]);
    setMeasurementFinished(false);
  }

  function buildGeoJsonPayload(): { defaultName: string; content: string } {
    const sanitizeProps = (props: Record<string, unknown>) => {
      const out: Record<string, unknown> = {};
      for (const [k, v] of Object.entries(props)) {
        if (typeof v === "bigint") out[k] = v.toString();
        else if (v !== undefined) out[k] = v;
      }
      return out;
    };
    const collection = {
      type: "FeatureCollection",
      features: features.map((feature) => ({
        type: "Feature",
        geometry: feature.geometry,
        properties: sanitizeProps(feature.properties),
      })),
    };
    const defaultName = `${(column || "spatial_result").replace(/[^a-zA-Z0-9_-]/g, "_")}_${Date.now()}.geojson`;
    return { defaultName, content: JSON.stringify(collection, null, 2) };
  }

  function sendToGisAgent() {
    if (features.length === 0) return;
    const { defaultName, content } = buildGeoJsonPayload();
    window.dispatchEvent(new CustomEvent("db-studio:gis-agent-ingest-geojson", {
      detail: { filename: defaultName, content },
    }));
    message.success(`已发送 ${features.length} 个空间要素到 GIS AI 助手`);
  }

  async function launchMapPrint() {
    if (features.length === 0) return;
    const sanitizeProps = (props: Record<string, unknown>) => {
      const out: Record<string, unknown> = {};
      for (const [k, v] of Object.entries(props)) {
        if (typeof v === "bigint") out[k] = v.toString();
        else if (v instanceof Uint8Array) out[k] = `<binary ${v.length} bytes>`;
        else if (isSpatialPreviewValue(v)) out[k] = v.wktExcerpt;
        else if (v !== undefined) out[k] = v;
      }
      return out;
    };
    const toGeoJsonGeometry = (geometry: GeoJSONGeometry): Record<string, unknown> => {
      if (geometry.type === "GeometryCollection") {
        const extra = geometry as unknown as { geometries?: GeoJSONGeometry[] };
        const children = extra.geometries ?? (geometry.coordinates as unknown as GeoJSONGeometry[]) ?? [];
        return { type: "GeometryCollection", geometries: children.map(toGeoJsonGeometry) };
      }
      return { type: geometry.type, coordinates: geometry.coordinates };
    };
    const fc: Record<string, unknown> = {
      type: "FeatureCollection",
      features: features.map((f) => ({
        type: "Feature",
        id: f.rowIndex,
        geometry: toGeoJsonGeometry(f.geometry),
        properties: sanitizeProps(f.properties),
      })),
    };
    const extracted = extractViewfinderSamplesFromGeoJson(fc);
    const geomKind: "point" | "line" | "polygon" =
      geometryClass === "line" ? "line" : geometryClass === "polygon" ? "polygon" : "point";

    let initialExtent: Partial<PrintExtentSpec> | undefined;
    if (bounds && (crsKind === "4326" || crsKind === "3857")) {
      initialExtent = {
        mode: "bbox",
        crs: crsKind === "3857" ? "EPSG:3857" : "EPSG:4326",
        minX: bounds.minX,
        minY: bounds.minY,
        maxX: bounds.maxX,
        maxY: bounds.maxY,
      };
    }

    const buildLaunchContext = (
      source: { kind: "inlineGeojson"; featureCollection: Record<string, unknown>; sourceCrs?: string | null }
        | { kind: "geojsonFile"; path: string; sourceCrs?: string | null },
      isSessionTemp: boolean,
      extraWarnings: string[] = [],
    ): MapPrintLaunchContext => {
      const layer = createDefaultLayerSpec(source, column || "SQL 空间结果", geomKind);
      if ((renderer === "categorized" || renderer === "graduated") && styleField) {
        layer.style.kind = renderer;
        layer.style.field = styleField;
        if (renderer === "graduated") layer.style.classificationMethod = "quantile";
      }
      return {
        sourceLabel: "SQL 空间结果",
        title: column ? `SQL 空间出图 · ${column}` : "SQL 空间出图",
        extent: initialExtent,
        basemap: activeBasemap ? basemapConfigToPrintSpec(activeBasemap) : undefined,
        layers: [{
          layer,
          isSessionTemp,
          sampleFeatures: extracted.samples,
          bounds: crsKind === "4326" && bounds ? [bounds.minX, bounds.minY, bounds.maxX, bounds.maxY] : extracted.bounds,
        }],
        warnings: extraWarnings,
      };
    };

    const launchWithPreviewSamples = async (warnings: string[] = []) => {
      const serialized = JSON.stringify(fc);
      const byteLength = new TextEncoder().encode(serialized).byteLength;
      const sourceCrs = sampleSrid && Number.isFinite(sampleSrid) ? `EPSG:${sampleSrid}` : null;
      if (features.length <= WEB_INLINE_MAX_FEATURES && byteLength <= WEB_INLINE_MAX_BYTES) {
        window.dispatchEvent(new CustomEvent("db-studio:open-map-print", {
          detail: buildLaunchContext({ kind: "inlineGeojson", featureCollection: fc, sourceCrs }, false, warnings),
        }));
        return;
      }
      const stagedPath = await window.dbStudio.mapPrint.stageTempGeojson(serialized);
      window.dispatchEvent(new CustomEvent("db-studio:open-map-print", {
        detail: buildLaunchContext({ kind: "geojsonFile", path: stagedPath, sourceCrs }, true, warnings),
      }));
    };

    const isTruncated = Boolean(
      effectiveResult?.preview?.hasMore
      || (effectiveResult?.preview?.omittedRows ?? 0) > 0
      || sourceRows > previewLimit,
    );
    const rawTargetSql = (executedSql ?? sql ?? "").trim();
    const statements = rawTargetSql ? splitSqlStatements(rawTargetSql) : [];
    const targetSql = statements[0] ?? rawTargetSql.replace(/;+\s*$/, "");

    if (isTruncated && connectionId && targetSql) {
      Modal.confirm({
        title: "选择出图数据源",
        className: "wb-surface",
        width: 520,
        content: (
          <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
            <div>
              当前 SQL 空间结果在前端仅预览了抽样/截断子集（{features.length.toLocaleString()} 个要素）。
            </div>
            <div>
              推荐由后台流式导出完整 SQL 结果为临时 GeoJSONL 文件供高清出图使用，确保大图不缺漏任何要素。
            </div>
          </div>
        ),
        okText: "导出完整 SQL 结果用于出图（推荐）",
        cancelText: "仅使用当前预览样本",
        onOk: async () => {
          try {
            const opId = globalThis.crypto?.randomUUID?.() ?? `mp-sql-${Date.now()}`;
            const exported = await window.dbStudio.database.exportQueryGeoJsonTemp(
              connectionId,
              targetSql,
              executedParameters ?? [],
              column || undefined,
              opId,
            );
            if (exported.rowCount === 0) {
              if (exported.path) {
                void window.dbStudio.mapPrint.cleanupTemp([exported.path]).catch(() => undefined);
              }
              message.warning("完整 SQL 查询未返回可导出的有效空间几何，请改用预览样本或检查 SQL 条件。");
              return;
            }
            const sourceCrs = sampleSrid && Number.isFinite(sampleSrid) ? `EPSG:${sampleSrid}` : null;
            const warns = exported.skippedRows > 0
              ? [`后台流式导出完成（${exported.rowCount.toLocaleString()} 个要素），已跳过 ${exported.skippedRows.toLocaleString()} 行空/无效几何。`]
              : [];
            window.dispatchEvent(new CustomEvent("db-studio:open-map-print", {
              detail: buildLaunchContext({ kind: "geojsonFile", path: exported.path, sourceCrs }, true, warns),
            }));
          } catch (err) {
            const errMsg = err instanceof Error ? err.message : String(err);
            message.error(`导出完整 SQL 空间结果失败：${errMsg}`);
            throw err;
          }
        },
        onCancel: () => {
          void launchWithPreviewSamples(["当前出图仅使用前端预览样本，部分行未包含在内。"]).catch((err) => {
            message.error(err instanceof Error ? err.message : "准备预览样本失败。");
          });
        },
      });
      return;
    }

    try {
      await launchWithPreviewSamples();
    } catch (err) {
      message.error(err instanceof Error ? err.message : "打开高清出图失败。");
    }
  }

  async function exportGeoJson() {
    if (features.length === 0) return;
    try {
      const sanitizeProps = (props: Record<string, unknown>) => {
        const out: Record<string, unknown> = {};
        for (const [k, v] of Object.entries(props)) {
          if (typeof v === "bigint") out[k] = v.toString();
          else if (v instanceof Uint8Array) out[k] = `<binary ${v.length} bytes>`;
          else if (isSpatialPreviewValue(v)) out[k] = v.wktExcerpt;
          else out[k] = v;
        }
        return out;
      };
      const toGeoJsonGeometry = (geometry: GeoJSONGeometry): Record<string, unknown> => {
        if (geometry.type === "GeometryCollection") {
          const extra = geometry as unknown as { geometries?: GeoJSONGeometry[] };
          const children = extra.geometries ?? (geometry.coordinates as unknown as GeoJSONGeometry[]) ?? [];
          return { type: "GeometryCollection", geometries: children.map(toGeoJsonGeometry) };
        }
        return { type: geometry.type, coordinates: geometry.coordinates };
      };
      const fc = {
        type: "FeatureCollection",
        features: features.map((f) => ({
          type: "Feature",
          id: f.rowIndex,
          geometry: toGeoJsonGeometry(f.geometry),
          properties: sanitizeProps(f.properties),
        })),
      };
      const text = JSON.stringify(fc, null, 2);
      const defaultName = `${column || "spatial_result"}.geojson`;
      const blob = new Blob([text], { type: "application/geo+json;charset=utf-8" });
      const url = URL.createObjectURL(blob);
      const a = document.createElement("a");
      a.href = url;
      a.download = defaultName;
      a.click();
      URL.revokeObjectURL(url);
      message.success(`已导出 ${features.length} 个要素为 ${defaultName}`);
    } catch (cause) {
      message.error(cause instanceof Error ? cause.message : "导出 GeoJSON 失败。");
    }
  }

  function saveAsLayer() {
    if (!onSaveLayer || !canSaveLayer) return;
    let name = "spatial_query_layer";
    Modal.confirm({
      title: "保存为命名图层",
      className: "wb-surface",
      content: <div>
        <p>根据当前 SQL 生成 PostGIS 视图草稿。草稿会在 SQL 编辑器中打开，检查后再执行。</p>
        <Input aria-label="命名图层名称" value={name} onChange={(event) => { name = event.target.value; }} />
      </div>,
      okText: "生成视图草稿",
      cancelText: "取消",
      onOk: () => {
        if (!name.trim() || name.includes("\0")) throw new Error("请输入有效的图层名称。");
        onSaveLayer(name.trim());
        onClose();
      },
    });
  }

  return (
    <Drawer
      title="空间结果预览"
      width={maximized ? "100vw" : 1120}
      open={open}
      onClose={onClose}
      rootClassName="wb-app-drawer spatial-drawer"
      styles={{ body: { padding: 0 } }}
    >
      <div className="spatial-panel">
        <div className="spatial-toolbar">
          <span className="spatial-label">空间字段</span>
          <Select
            aria-label="空间字段"
            value={column || undefined}
            onChange={setColumn}
            style={{ width: 185 }}
            placeholder="无可渲染字段"
            options={geometryColumns.map((name) => ({ value: name, label: name }))}
          />
          <Select
            aria-label="渲染方式"
            value={renderer}
            onChange={(value: RendererMode) => setRenderer(value)}
            style={{ width: 112 }}
            options={[
              { value: "single", label: "单一符号" },
              { value: "categorized", label: "分类渲染" },
              { value: "graduated", label: "分级渲染" },
              { value: "heatmap", label: "热力图" },
            ]}
          />
          {renderer !== "single" && renderer !== "heatmap" && (
            <Select
              aria-label="专题字段"
              value={styleField || undefined}
              onChange={setStyleField}
              style={{ width: 136 }}
              placeholder="选择专题字段"
              options={styleFields.map((name) => ({ value: name, label: name }))}
            />
          )}
          <Select
            aria-label="测量工具"
            value={toolMode}
            onChange={(value: MeasureMode) => setMeasureMode(value)}
            style={{ width: 108 }}
            options={[
              { value: "select", label: "选择要素" },
              { value: "distance", label: "测量距离" },
              { value: "area", label: "测量面积" },
            ]}
          />
          {basemaps.length > 0 && (
            <Select
              aria-label="底图叠加"
              value={activeBasemap?.id ?? ""}
              onChange={(value: string) => {
                setActiveBasemapId(value);
                saveActiveBasemapId(value);
              }}
              style={{ width: 140 }}
              options={[
                { value: "", label: "无底图" },
                ...basemaps.map((b) => ({ value: b.id, label: b.name })),
              ]}
            />
          )}
          {activeBasemap && crsKind === "other" && <Tag color="warning">非 4326/3857 坐标系，无法叠加底图</Tag>}
          <Tag>{isMvtColumn ? `MVT · ${features.length.toLocaleString()} 要素` : `${features.length.toLocaleString()} / ${sourceRows.toLocaleString()} 行`}</Tag>
          {isMvtColumn && mvtParsed.layers.length > 0 && (
            <Select
              aria-label="MVT 图层"
              value={mvtLayerFilter}
              onChange={setMvtLayerFilter}
              style={{ width: 130 }}
              options={[
                { value: "", label: `全部图层 (${mvtParsed.layers.length})` },
                ...mvtParsed.layers.map((name) => ({ value: name, label: name })),
              ]}
            />
          )}
          {isMvtColumn && !mvtHasRowZxy && sourceRows > 1 && (
            <Select
              aria-label="MVT 切片行"
              value={mvtRowIndex}
              onChange={setMvtRowIndex}
              style={{ width: 108 }}
              options={Array.from({ length: Math.min(sourceRows, 200) }, (_, idx) => ({ value: idx, label: `切片 #${idx + 1}` }))}
            />
          )}
          {isMvtColumn && !mvtHasRowZxy && (
            <span style={{ display: "inline-flex", alignItems: "center", gap: 3 }} title="填写切片 Z/X/Y 后可自动配准并叠加 Web 墨卡托底图">
              <Input size="small" placeholder="Z" value={mvtZInput} onChange={(e) => setMvtZInput(e.target.value)} style={{ width: 42 }} />
              <Input size="small" placeholder="X" value={mvtXInput} onChange={(e) => setMvtXInput(e.target.value)} style={{ width: 54 }} />
              <Input size="small" placeholder="Y" value={mvtYInput} onChange={(e) => setMvtYInput(e.target.value)} style={{ width: 54 }} />
            </span>
          )}
          {!isMvtColumn && sourceRows > previewLimit && <Tag color="warning">按{PREVIEW_CLASS_LABEL[geometryClass]}上限显示 {previewLimit.toLocaleString()} 行</Tag>}
          <Button size="small" icon={<Download size={12} />} disabled={features.length === 0} onClick={() => void exportGeoJson()}>导出 GeoJSON</Button>
          <Button size="small" icon={<Printer size={12} />} disabled={features.length === 0} onClick={() => void launchMapPrint()}>高清出图</Button>
          <Button size="small" icon={<Sparkles size={12} />} disabled={features.length === 0} onClick={sendToGisAgent}>发送到 GIS AI 助手</Button>
          <Button
            size="small"
            disabled={features.length === 0}
            onClick={() => {
              const resultId = `spatial-${Date.now()}`;
              const payloadFeatures = features.map((f) => ({
                resultId,
                sourceRowIndex: f.rowIndex,
                properties: f.properties,
                geometry: f.geometry.type === "GeometryCollection" ? null : {
                  type: f.geometry.type,
                  coordinates: f.geometry.coordinates,
                },
                srid: f.srid ?? null,
              }));
              const b = boundsOf(features);
              const bbox: [number, number, number, number] | null = b ? [b.minX, b.minY, b.maxX, b.maxY] : null;
              window.dispatchEvent(new CustomEvent("db-studio:open-spatial-governance", {
                detail: { features: payloadFeatures, bbox },
              }));
            }}
          >
            空间治理 (C1-C5)
          </Button>
          {canSaveLayer && <Button size="small" disabled={!result || !onSaveLayer} onClick={saveAsLayer}>保存为命名图层…</Button>}
          {geometryTruncated && <Tag color="warning">部分超大几何已被源端截断</Tag>}
          {renderer === "heatmap" && heatPoints.length === 0 && <Tag color="warning">热力图需要点几何</Tag>}
          <span className="spatial-spacer" />
          {toolMode !== "select" && (
            <Tag color="gold">
              {(toolMode === "area" ? measurePoints.length < 3 : measurePoints.length < 2)
                ? (toolMode === "area" ? "点击地图添加测量点（至少 3 点）" : "点击地图添加测量点（至少 2 点）")
                : measuredText}
            </Tag>
          )}
          {toolMode !== "select" && <Button size="small" disabled={toolMode === "area" ? measurePoints.length < 3 : measurePoints.length < 2} onClick={() => setMeasurementFinished(true)}>完成测量</Button>}
          {toolMode !== "select" && <Button size="small" onClick={() => { setMeasurePoints([]); setMeasurementFinished(false); }}>清除</Button>}
          <WbToolButton icon={<Ruler size={14} />} ariaLabel="切换距离测量" tooltip="切换距离测量" active={toolMode === "distance"} onClick={() => setMeasureMode(toolMode === "distance" ? "select" : "distance")} />
          <WbToolButton icon={<Crosshair size={14} />} ariaLabel="缩放到选中要素" tooltip="缩放到选中要素" disabled={!selected} onClick={zoomToSelected} />
          <Tag title="当前缩放级别（支持 Z2–Z20，每级 2 倍）">Z{currentZoomLevel}</Tag>
          <WbToolButton icon={<ZoomIn size={14} />} ariaLabel="放大" tooltip="放大一级（以地图中心缩放）" onClick={() => zoomByLevel(1)} />
          <WbToolButton icon={<ZoomOut size={14} />} ariaLabel="缩小" tooltip="缩小一级（以地图中心缩放）" onClick={() => zoomByLevel(-1)} />
          <WbToolButton icon={<Scan size={14} />} ariaLabel="缩放至全图" tooltip="缩放至全图（重置视图）" onClick={() => setView({ zoom: 1, panX: 0, panY: 0 })} />
          <WbToolButton
            icon={maximized ? <Minimize2 size={14} /> : <Maximize2 size={14} />}
            ariaLabel={maximized ? "退出全屏" : "全屏查看"}
            tooltip={maximized ? "退出全屏" : "全屏查看"}
            active={maximized}
            onClick={() => setMaximized((current) => !current)}
          />
        </div>
        {(renderer === "categorized" || renderer === "graduated") && (
          <div className="spatial-legend" aria-label="地图图例">
            {renderer === "categorized" ? categories.map((category, index) => (
              <span className="spatial-legend-item" key={category.key} title={category.label}>
                <i style={{ backgroundColor: CATEGORY_COLORS[index % CATEGORY_COLORS.length] }} />{category.label}
              </span>
            )) : GRADUATED_COLORS.map((color, index) => {
              const lower = index === 0 ? graduated.values[0] : graduated.breaks[index - 1];
              const upper = index === GRADUATED_COLORS.length - 1 ? graduated.values.at(-1) : graduated.breaks[index];
              return <span className="spatial-legend-item" key={color} title={`${lower ?? "–"} ~ ${upper ?? "–"}`}><i style={{ backgroundColor: color }} />{lower ?? "–"} – {upper ?? "–"}</span>;
            })}
            {renderer === "categorized" && categories.length === 0 && <span>暂无可分类的字段值</span>}
          </div>
        )}
        <div className="spatial-body">
          <div className="spatial-canvas-wrap" ref={setWrapRef} style={{ position: "relative" }}>
            {(hydrating || parsingProgress.loading) && (
              <div
                role="status"
                aria-live="polite"
                style={{
                  position: "absolute",
                  inset: 0,
                  zIndex: 10,
                  display: "flex",
                  flexDirection: "column",
                  alignItems: "center",
                  justifyContent: "center",
                  gap: 10,
                  background: "rgba(255, 255, 255, 0.78)",
                  backdropFilter: "blur(2px)",
                  color: "var(--wb-text, #1f2937)",
                  fontSize: 13,
                }}
              >
                <Spin />
                <span>
                  {hydrating
                    ? "正在从缓存加载完整空间几何…"
                    : parsingProgress.total > 0
                      ? `正在解析与渲染空间要素（${parsingProgress.processed.toLocaleString()} / ${parsingProgress.total.toLocaleString()}）…`
                      : "正在解析与渲染空间要素…"}
                </span>
              </div>
            )}
            {useMapLibre ? (
              <MapLibreSpatialResultMap
                features={mapLibreFeatures}
                crsKind={crsKind}
                basemap={activeBasemap}
                renderer={renderer}
                toolMode={toolMode}
                selectedRowIndex={selected?.rowIndex ?? null}
                measurePoints={measurePoints}
                onSelectRow={(row) => {
                  setSelected(row === null ? null : (features.find((f) => f.rowIndex === row) ?? null));
                }}
                onMeasureClick={(pt) => {
                  setMeasurementFinished(false);
                  setMeasurePoints((points) => measurementFinished ? [pt] : [...points, pt]);
                }}
                onUnsupported={() => setWebglFailed(true)}
              />
            ) : (
            <canvas
              ref={setCanvasRef}
              className="spatial-canvas"
              aria-label="空间结果地图"
              data-tool-mode={toolMode}
              onPointerDown={(event) => {
                if (event.button !== 0 || toolMode !== "select") return;
                event.currentTarget.setPointerCapture(event.pointerId);
                const point = localPoint(event);
                dragRef.current = { pointerId: event.pointerId, ...point, panX: view.panX, panY: view.panY };
              }}
              onPointerMove={(event) => {
                if (toolMode !== "select") return;
                const active = dragRef.current;
                if (!active || active.pointerId !== event.pointerId) return;
                const point = localPoint(event);
                pendingPanRef.current = {
                  panX: active.panX + (point.x - active.x),
                  panY: active.panY + (point.y - active.y),
                };
                if (!panRafRef.current) {
                  panRafRef.current = window.requestAnimationFrame(() => {
                    panRafRef.current = 0;
                    const nextPan = pendingPanRef.current;
                    pendingPanRef.current = null;
                    if (!nextPan) return;
                    setView((current) => (
                      current.panX === nextPan.panX && current.panY === nextPan.panY
                        ? current
                        : { ...current, panX: nextPan.panX, panY: nextPan.panY }
                    ));
                  });
                }
              }}
              onPointerUp={(event) => {
                if (toolMode !== "select") {
                  if (event.button !== 0 || !unproject) return;
                  const world = unproject(localPoint(event));
                  setMeasurementFinished(false);
                  setMeasurePoints((points) => measurementFinished ? [world] : [...points, world]);
                  return;
                }
                const active = dragRef.current;
                dragRef.current = null;
                if (!active) return;
                const point = localPoint(event);
                if (Math.abs(point.x - active.x) < 3 && Math.abs(point.y - active.y) < 3) {
                  setSelected(hitTest(point.x, point.y));
                }
              }}
              onPointerCancel={() => { dragRef.current = null; }}
            />
            )}
            {!hydrating && !parsingProgress.loading && features.length === 0 && (
              <div className="spatial-empty">
                {emptyGeometryColumn || column
                  ? `检测到空间字段「${column || emptyGeometryColumn}」，但当前结果中的所有几何均为空几何（如 POLYGON EMPTY），没有可绘制的坐标。`
                  : "当前结果没有可渲染的空间几何（支持 WKB / EWKB / WKT / GeoJSON / MVT 矢量切片）。"}
              </div>
            )}
          </div>
          <aside className="spatial-inspector">
            <div className="spatial-inspector-head">要素属性</div>
            {selected ? (
              <>
                <div className="spatial-inspector-row"><span>行号</span><b>{selected.rowIndex}</b></div>
                <div className="spatial-inspector-row"><span>几何</span><b>{selected.geometry.type}</b></div>
                {selected.srid !== undefined && selected.srid !== null && (
                  <div className="spatial-inspector-row"><span>SRID</span><b>{selected.srid}</b></div>
                )}
                {Object.entries(selected.properties).map(([name, value]) => (
                  <div className="spatial-inspector-row" key={name}>
                    <span>{name}</span><b title={displayValue(value)}>{displayValue(value)}</b>
                  </div>
                ))}
              </>
            ) : (
              <div className="spatial-inspector-hint">点击地图上的几何要素查看属性。</div>
            )}
          </aside>
        </div>
        <div className="spatial-footer">
          {toolMode === "select"
            ? "滚轮缩放 · 拖动平移 · 单击选择要素"
            : toolMode === "distance"
              ? (isGeodesicMeasurable ? "单击地图添加折线节点，实时计算椭球面距离（WGS-84）。" : "单击地图添加折线节点，测量平面距离。")
              : (isGeodesicMeasurable ? "单击地图添加多边形顶点（自动闭合），实时计算椭球面面积（WGS-84）。" : "单击地图添加多边形顶点（自动闭合），显示平面面积。")}
          {` · ${PREVIEW_CLASS_LABEL[geometryClass]}最多预览 ${previewLimit.toLocaleString()} 行（原始几何不简化，当前 ${features.length.toLocaleString()} 个要素）`}
          {column && ` · 字段 ${column}`}
        </div>
      </div>
    </Drawer>
  );
}

export default memo(SpatialResultPanel);
