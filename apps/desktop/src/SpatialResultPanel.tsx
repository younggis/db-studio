// Spatial result viewer: renders geometry columns from a QueryResult on a
// lightweight offline canvas. Mirrors SSMS's "Spatial Results" tab, with
// geometry-aware row sampling and a hard vertex budget for responsive rendering.
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Button, Drawer, Input, Modal, Select, Tag } from "antd";
import { Crosshair, Maximize2, Ruler, ZoomIn, ZoomOut } from "lucide-react";
import { isSpatialPreviewValue, parseWktGeometry, type GeoJSONGeometry, type QueryResult } from "@db-studio/shared";
import { WbToolButton } from "./workbench/Workbench";
import { parseWkbBrowser } from "./wkb-browser";
import {
  classifySpatialGeometryType,
  sampleSpatialPreviewRowIndices,
  spatialPreviewFeatureLimit,
  spatialPreviewVerticesPerFeature,
  type SpatialPreviewGeometryClass,
} from "./spatial-preview-sampling";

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

function parseGeometry(value: unknown, maxVertices = 8): { geometry: GeoJSONGeometry; srid?: number | null; truncated: boolean } | undefined {
  if (isSpatialPreviewValue(value)) {
    return { geometry: value.geometry, srid: value.srid, truncated: value.truncated };
  }
  const parsedWkb = parseWkbBrowser(value, { maxVertices });
  if (parsedWkb) {
    return { geometry: parsedWkb.geometry as GeoJSONGeometry, srid: parsedWkb.srid, truncated: parsedWkb.truncated };
  }
  const parsedWkt = parseWktGeometry(value, { maxVertices });
  if (parsedWkt) {
    return { geometry: parsedWkt.geometry, srid: parsedWkt.srid, truncated: parsedWkt.truncated };
  }
  const parsedGeoJson = parseGeoJsonValue(value);
  if (parsedGeoJson) {
    return { geometry: parsedGeoJson, truncated: false };
  }
  return undefined;
}

/** Columns that actually contain renderable geometry (metadata or sampled values). */
export function findGeometryColumns(result?: QueryResult): string[] {
  if (!result) return [];
  const declared = (result.columnMetadata ?? [])
    .filter((column) => column.geometryType)
    .map((column) => column.name);
  const sampled = result.columns.filter((name) =>
    sampleSpatialPreviewRowIndices(result.rows.length, 20).some((index) => !!parseGeometry(result.rows[index]?.[name], 4)));
  return Array.from(new Set([...declared, ...sampled]));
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
  let minX = Infinity, minY = Infinity, maxX = -Infinity, maxY = -Infinity;
  for (const feature of features) {
    visitGeometryPositions(feature.geometry, (x, y) => {
      if (!Number.isFinite(x) || !Number.isFinite(y)) return;
      minX = Math.min(minX, x); minY = Math.min(minY, y);
      maxX = Math.max(maxX, x); maxY = Math.max(maxY, y);
    });
  }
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

export default function SpatialResultPanel({
  open, result, onClose, canSaveLayer = false, onSaveLayer,
}: {
  open: boolean;
  result?: QueryResult;
  onClose: () => void;
  canSaveLayer?: boolean;
  onSaveLayer?: (name: string) => void;
}) {
  const geometryColumns = useMemo(() => findGeometryColumns(result), [result]);
  const [column, setColumn] = useState("");
  useEffect(() => {
    if (!geometryColumns.includes(column)) setColumn(geometryColumns[0] ?? "");
  }, [geometryColumns, column]);

  const sourceRows = result?.rows.length ?? 0;
  const geometryClass = useMemo<SpatialPreviewGeometryClass>(() => {
    if (!result || !column) return "mixed";
    const declared = result.columnMetadata?.find((item) => item.name === column)?.geometryType;
    if (declared && declared !== "Unknown") return classifySpatialGeometryType(declared);
    const sampleIndexes = sampleSpatialPreviewRowIndices(result.rows.length, 32);
    const detected = new Set<SpatialPreviewGeometryClass>();
    for (const index of sampleIndexes) {
      const parsed = parseGeometry(result.rows[index]?.[column], 4);
      if (parsed) detected.add(classifySpatialGeometryType(parsed.geometry.type));
      if (detected.size > 1) return "mixed";
    }
    return detected.values().next().value ?? "mixed";
  }, [result, column]);
  const previewLimit = spatialPreviewFeatureLimit(geometryClass);
  const previewRowIndexes = useMemo(
    () => sampleSpatialPreviewRowIndices(sourceRows, previewLimit),
    [sourceRows, previewLimit],
  );
  const perFeatureVertexBudget = spatialPreviewVerticesPerFeature(previewRowIndexes.length);
  const features = useMemo<Feature[]>(() => {
    if (!result || !column) return [];
    const values: Feature[] = [];
    for (const index of previewRowIndexes) {
      const row = result.rows[index];
      if (!row) continue;
      const parsed = parseGeometry(row[column], perFeatureVertexBudget);
      if (!parsed) continue;
      const properties: Record<string, unknown> = {};
      for (const name of result.columns) {
        if (name !== column) properties[name] = row[name];
      }
      values.push({ geometry: parsed.geometry, srid: parsed.srid, properties, rowIndex: index + 1, geometryTruncated: parsed.truncated });
    }
    return values;
  }, [result, column, previewRowIndexes, perFeatureVertexBudget]);
  const geometryTruncated = useMemo(() => features.some((feature) => feature.geometryTruncated), [features]);

  const bounds = useMemo(() => boundsOf(features), [features]);
  const [selected, setSelected] = useState<Feature | null>(null);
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

  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const wheelCleanupRef = useRef<(() => void) | null>(null);
  const wheelHandlerRef = useRef<(event: WheelEvent) => void>(() => undefined);
  const wrapObserver = useRef<ResizeObserver | null>(null);
  // The drawer portal mounts after our effects, so measure via a callback ref.
  const setWrapRef = useCallback((node: HTMLDivElement | null) => {
    wrapObserver.current?.disconnect();
    wrapObserver.current = null;
    if (!node) return;
    const measure = () => setSize({ width: node.clientWidth, height: node.clientHeight });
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
  const [view, setView] = useState({ zoom: 1, panX: 0, panY: 0 });
  const dragRef = useRef<{ pointerId: number; x: number; y: number; panX: number; panY: number } | null>(null);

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

  const project = useMemo(() => {
    if (!bounds || size.width === 0 || size.height === 0) return undefined;
    const dx = bounds.maxX - bounds.minX || 1;
    const dy = bounds.maxY - bounds.minY || 1;
    const scale = Math.min((size.width - 48) / dx, (size.height - 48) / dy);
    const centerX = (bounds.minX + bounds.maxX) / 2;
    const centerY = (bounds.minY + bounds.maxY) / 2;
    return (x: number, y: number) => ({
      x: (x - centerX) * scale * view.zoom + size.width / 2 + view.panX,
      y: (centerY - y) * scale * view.zoom + size.height / 2 + view.panY,
    });
  }, [bounds, size, view]);

  const unproject = useMemo(() => {
    if (!bounds || size.width === 0 || size.height === 0) return undefined;
    const dx = bounds.maxX - bounds.minX || 1;
    const dy = bounds.maxY - bounds.minY || 1;
    const scale = Math.min((size.width - 48) / dx, (size.height - 48) / dy);
    const centerX = (bounds.minX + bounds.maxX) / 2;
    const centerY = (bounds.minY + bounds.maxY) / 2;
    return (point: ScreenPoint) => ({
      x: centerX + (point.x - size.width / 2 - view.panX) / (scale * view.zoom),
      y: centerY - (point.y - size.height / 2 - view.panY) / (scale * view.zoom),
    });
  }, [bounds, size, view]);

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
    ctx.strokeStyle = token("--wb-border", "#e2e4e8");
    ctx.lineWidth = 1;
    for (let x = 0; x <= size.width; x += 64) {
      ctx.beginPath(); ctx.moveTo(x, 0); ctx.lineTo(x, size.height); ctx.stroke();
    }
    for (let y = 0; y <= size.height; y += 64) {
      ctx.beginPath(); ctx.moveTo(0, y); ctx.lineTo(size.width, y); ctx.stroke();
    }
    if (!project) return;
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
      }
    }
    if (selected) drawGeometry(ctx, selected.geometry, project, { stroke: "#f59e0b", fill: "rgba(245,158,11,0.24)", width: 2.8 });

    if (measurePoints.length > 0) {
      const screenPoints = measurePoints.map((point) => project(point.x, point.y));
      ctx.beginPath();
      screenPoints.forEach((point, index) => index === 0 ? ctx.moveTo(point.x, point.y) : ctx.lineTo(point.x, point.y));
      if (toolMode === "area" && measurementFinished && screenPoints.length > 2) ctx.closePath();
      ctx.strokeStyle = "#d97706";
      ctx.lineWidth = 2;
      ctx.setLineDash([6, 4]);
      ctx.stroke();
      ctx.setLineDash([]);
      if (toolMode === "area" && measurementFinished && screenPoints.length > 2) {
        ctx.fillStyle = "rgba(245,158,11,0.18)";
        ctx.fill();
      }
      for (const point of screenPoints) {
        ctx.beginPath(); ctx.arc(point.x, point.y, 3.5, 0, Math.PI * 2);
        ctx.fillStyle = "#f59e0b"; ctx.fill();
      }
    }
  }, [features, open, project, size, renderer, styleField, categoryColors, graduated, heatPoints, selected, measurePoints, toolMode, measurementFinished]);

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

  const mapUnit = features.some((feature) => feature.srid === 4326 || feature.srid === 4269) ? "°" : "地图单位";
  const measured = toolMode === "area" ? polygonArea(measurePoints) : lineLength(measurePoints);
  const measuredText = toolMode === "area"
    ? `${measured.toLocaleString(undefined, { maximumFractionDigits: 3 })} ${mapUnit}²`
    : `${measured.toLocaleString(undefined, { maximumFractionDigits: 3 })} ${mapUnit}`;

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
      width={1120}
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
            style={{ width: 240 }}
            placeholder="无可渲染字段"
            options={geometryColumns.map((name) => ({ value: name, label: name }))}
          />
          <Select
            aria-label="渲染方式"
            value={renderer}
            onChange={(value: RendererMode) => setRenderer(value)}
            style={{ width: 142 }}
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
              style={{ width: 150 }}
              placeholder="选择专题字段"
              options={styleFields.map((name) => ({ value: name, label: name }))}
            />
          )}
          <Select
            aria-label="测量工具"
            value={toolMode}
            onChange={(value: MeasureMode) => setMeasureMode(value)}
            style={{ width: 122 }}
            options={[
              { value: "select", label: "选择要素" },
              { value: "distance", label: "测量距离" },
              { value: "area", label: "测量面积" },
            ]}
          />
          <Tag>{features.length} / {sourceRows} 行</Tag>
          {canSaveLayer && <Button size="small" disabled={!result || !onSaveLayer} onClick={saveAsLayer}>保存为命名图层…</Button>}
          {sourceRows > previewLimit && <Tag color="warning">已跨全结果均匀抽样至 {previewLimit.toLocaleString()} 行</Tag>}
          {geometryTruncated && <Tag color="warning">复杂几何已简化 · 总顶点预算 20 万</Tag>}
          {renderer === "heatmap" && heatPoints.length === 0 && <Tag color="warning">热力图需要点几何</Tag>}
          <span className="spatial-spacer" />
          {toolMode !== "select" && <Tag color="gold">{measurePoints.length < 2 ? "点击地图添加测量点" : measuredText}</Tag>}
          {toolMode !== "select" && <Button size="small" disabled={toolMode === "area" ? measurePoints.length < 3 : measurePoints.length < 2} onClick={() => setMeasurementFinished(true)}>完成测量</Button>}
          {toolMode !== "select" && <Button size="small" onClick={() => { setMeasurePoints([]); setMeasurementFinished(false); }}>清除</Button>}
          <WbToolButton icon={<Ruler size={14} />} ariaLabel="切换距离测量" tooltip="切换距离测量" active={toolMode === "distance"} onClick={() => setMeasureMode(toolMode === "distance" ? "select" : "distance")} />
          <WbToolButton icon={<Crosshair size={14} />} ariaLabel="缩放到选中要素" tooltip="缩放到选中要素" disabled={!selected} onClick={zoomToSelected} />
          <Tag title="当前缩放级别（支持 Z2–Z20，每级 2 倍）">Z{currentZoomLevel}</Tag>
          <WbToolButton icon={<ZoomIn size={14} />} ariaLabel="放大" tooltip="放大一级（以地图中心缩放）" onClick={() => zoomByLevel(1)} />
          <WbToolButton icon={<ZoomOut size={14} />} ariaLabel="缩小" tooltip="缩小一级（以地图中心缩放）" onClick={() => zoomByLevel(-1)} />
          <WbToolButton icon={<Maximize2 size={14} />} ariaLabel="适应窗口" tooltip="适应窗口" onClick={() => setView({ zoom: 1, panX: 0, panY: 0 })} />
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
          <div className="spatial-canvas-wrap" ref={setWrapRef}>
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
                setView((current) => ({
                  ...current,
                  panX: active.panX + (point.x - active.x),
                  panY: active.panY + (point.y - active.y),
                }));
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
            {features.length === 0 && (
              <div className="spatial-empty">当前结果没有可渲染的空间几何（支持 WKB / EWKB 字段）。</div>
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
          {toolMode === "select" ? "滚轮缩放 · 拖动平移 · 单击选择要素" : toolMode === "distance" ? "单击地图添加折线节点，测量平面距离。" : "单击地图添加多边形顶点，完成后显示平面面积。"}
          {` · ${PREVIEW_CLASS_LABEL[geometryClass]}最多预览 ${previewLimit.toLocaleString()} 行 · 总几何顶点预算 20 万`}
          {column && ` · 字段 ${column}`}
        </div>
      </div>
    </Drawer>
  );
}
