import { memo, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { Alert, Button, Select, Space, Tag, message } from "antd";
import { Check, Layers, Minus, Plus, Scan, X } from "lucide-react";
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
  panEditorExtent,
  pixelToMap,
  snapCursorInState,
  zoomEditorExtent,
  type EditFeature,
  type GeoJsonGeometry,
  type GeorefSolution,
  type GisEditorState,
  type SnapResult,
  type ViewExtent,
} from "./gis-edit-state";
import type { Map as MapLibreMap } from "maplibre-gl";
import { MapLibreCanvas } from "./map/MapLibreCanvas";

interface GisEditMapProps {
  state: GisEditorState;
  canUndo: boolean;
  canRedo: boolean;
  hasActiveLayer?: boolean;
  toolbarLeft?: ReactNode;
  footerLeft?: ReactNode;
  emptyLayerOverlay?: ReactNode;
  onViewExtentChange: (extent: ViewExtent) => void;
  onFitLayer: () => void;
  onSelectFeature: (featureIndex: number | null) => void;
  onSelectVertex: (vertex: { partIndex: number; vertexIndex: number } | null) => void;
  onAddFeature: (geometry: GeoJsonGeometry) => boolean | void;
  onDeleteFeature: (featureIndex: number) => boolean | void;
  onMoveFeature: (featureIndex: number, dx: number, dy: number) => boolean | void;
  onMoveVertex: (featureIndex: number, partIndex: number, vertexIndex: number, newXy: [number, number]) => boolean | void;
  onInsertVertex: (featureIndex: number, partIndex: number, segmentIndex: number, newXy: [number, number]) => boolean | void;
  onDeleteVertex: (featureIndex: number, partIndex: number, vertexIndex: number) => boolean | void;
  onAdjustEdge: (featureIndex: number, partIndex: number, segmentIndex: number, dx: number, dy: number) => boolean | void;
  onPickGcpPoint: (mapX: number, mapY: number) => void;
  onUndo: () => void;
  onRedo: () => void;
}

interface ScreenPt {
  x: number;
  y: number;
}

interface PartPolyline {
  partIndex: number;
  isPoint: boolean;
  isClosed: boolean;
  coords: Array<[number, number]>;
}

interface Projection {
  width: number;
  height: number;
  scale: number;
  offsetX: number;
  offsetY: number;
  extent: ViewExtent;
  toSvg: (wx: number, wy: number) => ScreenPt;
  toWorld: (sx: number, sy: number) => [number, number];
}

function createProjection(extent: ViewExtent, width: number, height: number): Projection {
  const dx = Math.max(extent.maxX - extent.minX, 1e-9);
  const dy = Math.max(extent.maxY - extent.minY, 1e-9);
  const padW = Math.max(36, width - 36);
  const padH = Math.max(36, height - 36);
  const scale = Math.min(padW / dx, padH / dy);
  const offsetX = (width - dx * scale) / 2;
  const offsetY = (height - dy * scale) / 2;
  return {
    width,
    height,
    scale,
    offsetX,
    offsetY,
    extent,
    toSvg(wx: number, wy: number): ScreenPt {
      return {
        x: offsetX + (wx - extent.minX) * scale,
        y: offsetY + (extent.maxY - wy) * scale,
      };
    },
    toWorld(sx: number, sy: number): [number, number] {
      return [
        extent.minX + (sx - offsetX) / scale,
        extent.maxY - (sy - offsetY) / scale,
      ];
    },
  };
}

function extractParts(geom: GeoJsonGeometry | null | undefined): PartPolyline[] {
  if (!geom) return [];
  const parts: PartPolyline[] = [];
  let partIdx = 0;
  const toXy = (c: number[]): [number, number] => [c[0]!, c[1]!];

  switch (geom.type) {
    case "Point":
      if (geom.coordinates.length >= 2) {
        parts.push({ partIndex: partIdx++, isPoint: true, isClosed: false, coords: [toXy(geom.coordinates)] });
      }
      break;
    case "MultiPoint":
      for (const c of geom.coordinates) {
        if (c.length >= 2) {
          parts.push({ partIndex: partIdx++, isPoint: true, isClosed: false, coords: [toXy(c)] });
        }
      }
      break;
    case "LineString":
      parts.push({ partIndex: partIdx++, isPoint: false, isClosed: false, coords: geom.coordinates.map(toXy) });
      break;
    case "MultiLineString":
      for (const line of geom.coordinates) {
        parts.push({ partIndex: partIdx++, isPoint: false, isClosed: false, coords: line.map(toXy) });
      }
      break;
    case "Polygon":
      for (const ring of geom.coordinates) {
        parts.push({ partIndex: partIdx++, isPoint: false, isClosed: true, coords: ring.map(toXy) });
      }
      break;
    case "MultiPolygon":
      for (const poly of geom.coordinates) {
        for (const ring of poly) {
          parts.push({ partIndex: partIdx++, isPoint: false, isClosed: true, coords: ring.map(toXy) });
        }
      }
      break;
    case "GeometryCollection":
      for (const sub of geom.geometries) {
        for (const p of extractParts(sub)) {
          parts.push({ ...p, partIndex: partIdx++ });
        }
      }
      break;
  }
  return parts;
}

function distToSegment(p: ScreenPt, a: ScreenPt, b: ScreenPt): number {
  const dx = b.x - a.x;
  const dy = b.y - a.y;
  const len2 = dx * dx + dy * dy;
  if (len2 <= 1e-12) return Math.hypot(p.x - a.x, p.y - a.y);
  const t = Math.max(0, Math.min(1, ((p.x - a.x) * dx + (p.y - a.y) * dy) / len2));
  return Math.hypot(p.x - (a.x + t * dx), p.y - (a.y + t * dy));
}

function pointInRing(pt: ScreenPt, ring: ScreenPt[]): boolean {
  let inside = false;
  for (let i = 0, j = ring.length - 1; i < ring.length; j = i++) {
    const a = ring[i]!;
    const b = ring[j]!;
    if ((a.y > pt.y) !== (b.y > pt.y) && pt.x < ((b.x - a.x) * (pt.y - a.y)) / ((b.y - a.y) || 1e-12) + a.x) {
      inside = !inside;
    }
  }
  return inside;
}

function hitTestFeature(
  pt: ScreenPt,
  features: ReadonlyArray<EditFeature>,
  proj: Projection,
  tolerance = 10,
): number | null {
  let bestIdx: number | null = null;
  let bestDist = tolerance;
  for (let fIdx = 0; fIdx < features.length; fIdx += 1) {
    const feat = features[fIdx];
    if (!feat || feat.state === "deleted" || !feat.geometry) continue;
    const parts = extractParts(feat.geometry);
    let dist = Infinity;
    for (const part of parts) {
      const screenPts = part.coords.map(([wx, wy]) => proj.toSvg(wx, wy));
      if (part.isPoint && screenPts[0]) {
        dist = Math.min(dist, Math.hypot(pt.x - screenPts[0].x, pt.y - screenPts[0].y));
        continue;
      }
      if (part.isClosed && screenPts.length >= 3 && pointInRing(pt, screenPts)) {
        dist = 0;
        break;
      }
      for (let i = 0; i < screenPts.length - 1; i += 1) {
        dist = Math.min(dist, distToSegment(pt, screenPts[i]!, screenPts[i + 1]!));
      }
    }
    if (dist <= bestDist) {
      bestDist = dist;
      bestIdx = fIdx;
    }
  }
  return bestIdx;
}

function buildSvgPathForGeometry(
  geom: GeoJsonGeometry | null | undefined,
  proj: Projection,
  dx = 0,
  dy = 0,
): { points: ScreenPt[]; pathD: string; kind: "point" | "line" | "polygon" } {
  const parts = extractParts(geom);
  const points: ScreenPt[] = [];
  const dParts: string[] = [];
  let kind: "point" | "line" | "polygon" = "point";
  for (const part of parts) {
    if (part.isPoint) {
      for (const [wx, wy] of part.coords) {
        points.push(proj.toSvg(wx + dx, wy + dy));
      }
    } else {
      kind = part.isClosed ? "polygon" : "line";
      const seg = part.coords
        .map(([wx, wy], idx) => {
          const sp = proj.toSvg(wx + dx, wy + dy);
          return `${idx === 0 ? "M" : "L"} ${sp.x.toFixed(2)} ${sp.y.toFixed(2)}`;
        })
        .join(" ");
      if (seg) dParts.push(part.isClosed ? `${seg} Z` : seg);
    }
  }
  return { points, pathD: dParts.join(" "), kind };
}

function solveAffineTriangle(
  u0: number, v0: number, x0: number, y0: number,
  u1: number, v1: number, x1: number, y1: number,
  u2: number, v2: number, x2: number, y2: number,
): [number, number, number, number, number, number] | null {
  const det = u0 * (v1 - v2) - v0 * (u1 - u2) + (u1 * v2 - u2 * v1);
  if (!Number.isFinite(det) || Math.abs(det) < 1e-9) return null;
  const a = (x0 * (v1 - v2) + x1 * (v2 - v0) + x2 * (v0 - v1)) / det;
  const c = (x0 * (u2 - u1) + x1 * (u0 - u2) + x2 * (u1 - u0)) / det;
  const e = (x0 * (u1 * v2 - u2 * v1) + x1 * (u2 * v0 - u0 * v2) + x2 * (u0 * v1 - u1 * v0)) / det;
  const b = (y0 * (v1 - v2) + y1 * (v2 - v0) + y2 * (v0 - v1)) / det;
  const d = (y0 * (u2 - u1) + y1 * (u0 - u2) + y2 * (u1 - u0)) / det;
  const f = (y0 * (u1 * v2 - u2 * v1) + y1 * (u2 * v0 - u0 * v2) + y2 * (u0 * v1 - u1 * v0)) / det;
  return [a, b, c, d, e, f];
}

function renderPoly2WarpedDataUrl(
  imgEl: HTMLImageElement,
  imgW: number,
  imgH: number,
  solution: GeorefSolution,
  proj: Projection,
): string | null {
  const canvas = document.createElement("canvas");
  canvas.width = Math.max(1, Math.round(proj.width));
  canvas.height = Math.max(1, Math.round(proj.height));
  const ctx = canvas.getContext("2d");
  if (!ctx) return null;

  const grid = 8;
  const screenGrid: ScreenPt[][] = [];
  for (let iy = 0; iy <= grid; iy += 1) {
    const row: ScreenPt[] = [];
    const v = (iy / grid) * imgH;
    for (let ix = 0; ix <= grid; ix += 1) {
      const u = (ix / grid) * imgW;
      const [wx, wy] = pixelToMap(solution, u, v);
      row.push(proj.toSvg(wx, wy));
    }
    screenGrid.push(row);
  }

  const drawTri = (
    u0: number, v0: number, s0: ScreenPt,
    u1: number, v1: number, s1: ScreenPt,
    u2: number, v2: number, s2: ScreenPt,
  ) => {
    const m = solveAffineTriangle(u0, v0, s0.x, s0.y, u1, v1, s1.x, s1.y, u2, v2, s2.x, s2.y);
    if (!m) return;
    ctx.save();
    ctx.beginPath();
    ctx.moveTo(s0.x, s0.y);
    ctx.lineTo(s1.x, s1.y);
    ctx.lineTo(s2.x, s2.y);
    ctx.closePath();
    ctx.clip();
    ctx.setTransform(m[0], m[1], m[2], m[3], m[4], m[5]);
    ctx.drawImage(imgEl, 0, 0, imgW, imgH);
    ctx.restore();
  };

  for (let iy = 0; iy < grid; iy += 1) {
    for (let ix = 0; ix < grid; ix += 1) {
      const u0 = (ix / grid) * imgW;
      const u1 = ((ix + 1) / grid) * imgW;
      const v0 = (iy / grid) * imgH;
      const v1 = ((iy + 1) / grid) * imgH;
      const s00 = screenGrid[iy]![ix]!;
      const s10 = screenGrid[iy]![ix + 1]!;
      const s11 = screenGrid[iy + 1]![ix + 1]!;
      const s01 = screenGrid[iy + 1]![ix]!;
      drawTri(u0, v0, s00, u1, v0, s10, u1, v1, s11);
      drawTri(u0, v0, s00, u1, v1, s11, u0, v1, s01);
    }
  }

  try {
    return canvas.toDataURL("image/png");
  } catch {
    return null;
  }
}

type DragOperation =
  | { kind: "pan"; pointerId: number; startClient: ScreenPt; startExtent: ViewExtent; moved: boolean }
  | { kind: "moveFeature"; pointerId: number; featureIndex: number; startWorld: [number, number]; dx: number; dy: number; moved: boolean }
  | { kind: "moveVertex"; pointerId: number; featureIndex: number; partIndex: number; vertexIndex: number; origXy: [number, number]; targetXy: [number, number]; moved: boolean }
  | { kind: "adjustEdge"; pointerId: number; featureIndex: number; partIndex: number; segmentIndex: number; startWorld: [number, number]; dx: number; dy: number; moved: boolean };

function fmtCoord(v: number): string {
  if (!Number.isFinite(v)) return "—";
  return Number(v.toPrecision(7)).toString();
}

function GisEditMap({
  state,
  canUndo,
  canRedo,
  hasActiveLayer = true,
  toolbarLeft,
  footerLeft,
  emptyLayerOverlay,
  onViewExtentChange,
  onFitLayer,
  onSelectFeature,
  onSelectVertex,
  onAddFeature,
  onDeleteFeature,
  onMoveFeature,
  onMoveVertex,
  onInsertVertex,
  onDeleteVertex,
  onAdjustEdge,
  onPickGcpPoint,
  onUndo,
  onRedo,
}: GisEditMapProps) {
  const containerRef = useRef<HTMLDivElement | null>(null);
  const svgRef = useRef<SVGSVGElement | null>(null);
  const dragRef = useRef<DragOperation | null>(null);

  const [size, setSize] = useState<{ width: number; height: number }>({ width: 760, height: 440 });
  const [basemaps, setBasemaps] = useState<BasemapLayerConfig[]>(() => loadBasemaps().filter((b) => b.enabled));
  const [activeBasemapId, setActiveBasemapId] = useState<string>(() => loadActiveBasemapId());
  const [webglFailed, setWebglFailed] = useState(false);
  const mlMapRef = useRef<MapLibreMap | null>(null);
  const [mlReady, setMlReady] = useState(false);
  const [draftPoints, setDraftPoints] = useState<Array<[number, number]>>([]);
  const [cursorWorld, setCursorWorld] = useState<[number, number] | null>(null);
  const [snapPreview, setSnapPreview] = useState<SnapResult | null>(null);
  const [dragPreview, setDragPreview] = useState<DragOperation | null>(null);
  const [hoveredEdge, setHoveredEdge] = useState<{ partIndex: number; segmentIndex: number } | null>(null);
  const [warpedPoly2Url, setWarpedPoly2Url] = useState<string | null>(null);
  const loadedImageRef = useRef<{ dataUrl: string; img: HTMLImageElement } | null>(null);
  const [imageReadySeq, setImageReadySeq] = useState(0);

  useEffect(() => {
    const el = containerRef.current;
    if (!el || typeof ResizeObserver === "undefined") return;
    const ro = new ResizeObserver((entries) => {
      const rect = entries[0]?.contentRect;
      if (rect && rect.width >= 200 && rect.height >= 200) {
        const w = Math.round(rect.width);
        const h = Math.round(rect.height);
        setSize((prev) => (prev.width === w && prev.height === h ? prev : { width: w, height: h }));
      }
    });
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  useEffect(() => {
    const sync = () => setBasemaps(loadBasemaps().filter((b) => b.enabled));
    sync();
    window.addEventListener(BASEMAPS_CHANGED_EVENT, sync);
    return () => window.removeEventListener(BASEMAPS_CHANGED_EVENT, sync);
  }, []);

  useEffect(() => {
    if (state.toolMode !== "draw") setDraftPoints([]);
  }, [state.toolMode, state.session.geometryType]);

  const activeBasemap = useMemo(
    () => basemaps.find((b) => b.id === activeBasemapId),
    [basemaps, activeBasemapId],
  );
  const crsKind = useMemo(
    () => detectMapCrsKind({ srid: state.srid, crsText: state.session.crs }),
    [state.srid, state.session.crs],
  );
  const isUnsupportedBasemapCrs = crsKind !== "4326" && crsKind !== "3857";
  const useMlBasemap = Boolean(!webglFailed && activeBasemap && !isUnsupportedBasemapCrs);

  // Sync MapLibre WebGL basemap underlay camera to the editor's ViewExtent (zero lag).
  useEffect(() => {
    const map = mlMapRef.current;
    if (!map || !mlReady || !useMlBasemap) return;
    const { minX, minY, maxX, maxY } = state.viewExtent;
    const sw = crsKind === "3857" ? mercatorToLonLat(minX, minY) : { lon: minX, lat: minY };
    const ne = crsKind === "3857" ? mercatorToLonLat(maxX, maxY) : { lon: maxX, lat: maxY };
    const minLon = Math.max(-180, Math.min(180, Math.min(sw.lon, ne.lon)));
    const maxLon = Math.max(-180, Math.min(180, Math.max(sw.lon, ne.lon)));
    const minLat = Math.max(-85, Math.min(85, Math.min(sw.lat, ne.lat)));
    const maxLat = Math.max(-85, Math.min(85, Math.max(sw.lat, ne.lat)));
    if (maxLon > minLon && maxLat > minLat) {
      map.fitBounds([[minLon, minLat], [maxLon, maxLat]], { padding: 0, duration: 0, animate: false });
    }
  }, [state.viewExtent, crsKind, mlReady, useMlBasemap]);
  const proj = useMemo(
    () => createProjection(state.viewExtent, size.width, size.height),
    [state.viewExtent, size.width, size.height],
  );

  // Basemap tiles
  const basemapTiles = useMemo(() => {
    if (!activeBasemap || isUnsupportedBasemapCrs) return [];
    const [minX, maxY] = proj.toWorld(0, 0);
    const [maxX, minY] = proj.toWorld(proj.width, proj.height);
    const mercExtent = crsKind === "4326"
      ? (() => {
        const sw = lonLatToMercator(Math.min(minX, maxX), Math.min(minY, maxY));
        const ne = lonLatToMercator(Math.max(minX, maxX), Math.max(minY, maxY));
        return { minX: sw.x, minY: sw.y, maxX: ne.x, maxY: ne.y };
      })()
      : { minX: Math.min(minX, maxX), minY: Math.min(minY, maxY), maxX: Math.max(minX, maxX), maxY: Math.max(minY, maxY) };
    const tiles = computeVisibleXyzTiles(activeBasemap, mercExtent, proj.width, proj.height, 64);
    return tiles.map((tile) => {
      const nw = crsKind === "4326"
        ? (() => { const ll = mercatorToLonLat(tile.minMx, tile.maxMy); return proj.toSvg(ll.lon, ll.lat); })()
        : proj.toSvg(tile.minMx, tile.maxMy);
      const se = crsKind === "4326"
        ? (() => { const ll = mercatorToLonLat(tile.maxMx, tile.minMy); return proj.toSvg(ll.lon, ll.lat); })()
        : proj.toSvg(tile.maxMx, tile.minMy);
      return {
        key: tile.key,
        url: tile.url,
        x: nw.x,
        y: nw.y,
        width: Math.max(0.5, se.x - nw.x + 0.5),
        height: Math.max(0.5, se.y - nw.y + 0.5),
      };
    });
  }, [activeBasemap, isUnsupportedBasemapCrs, crsKind, proj]);

  // Preload HTMLImageElement when referenceImage changes (needed for Polynomial2 warp)
  useEffect(() => {
    const dataUrl = state.georef.referenceImage?.dataUrl;
    if (!dataUrl) {
      loadedImageRef.current = null;
      setWarpedPoly2Url(null);
      return;
    }
    if (loadedImageRef.current?.dataUrl === dataUrl) return;
    const imgEl = new Image();
    imgEl.onload = () => {
      loadedImageRef.current = { dataUrl, img: imgEl };
      setImageReadySeq((s) => s + 1);
    };
    imgEl.src = dataUrl;
  }, [state.georef.referenceImage?.dataUrl]);

  // Affine SVG transform matrix for reference overlay
  const affineOverlayMatrix = useMemo(() => {
    const { overlayVisible, referenceImage, solution } = state.georef;
    if (!overlayVisible || !referenceImage || !solution || solution.mode !== "affine" || !solution.affine) {
      return null;
    }
    const { a, b } = solution.affine;
    const mA = a[1] * proj.scale;
    const mB = -b[1] * proj.scale;
    const mC = a[2] * proj.scale;
    const mD = -b[2] * proj.scale;
    const mE = proj.offsetX + (a[0] - proj.extent.minX) * proj.scale;
    const mF = proj.offsetY + (proj.extent.maxY - b[0]) * proj.scale;
    if (![mA, mB, mC, mD, mE, mF].every(Number.isFinite)) return null;
    return `matrix(${mA} ${mB} ${mC} ${mD} ${mE} ${mF})`;
  }, [state.georef, proj]);

  // Polynomial2 8x8 subdivided warped raster overlay
  useEffect(() => {
    const { overlayVisible, referenceImage, solution } = state.georef;
    if (!overlayVisible || !referenceImage || !solution || solution.mode !== "polynomial2" || !solution.poly2) {
      setWarpedPoly2Url(null);
      return;
    }
    const loaded = loadedImageRef.current;
    if (!loaded || loaded.dataUrl !== referenceImage.dataUrl) return;
    const url = renderPoly2WarpedDataUrl(loaded.img, referenceImage.width, referenceImage.height, solution, proj);
    setWarpedPoly2Url(url);
  }, [state.georef, proj, imageReadySeq]);

  function clientToSvg(clientX: number, clientY: number): ScreenPt | null {
    const svg = svgRef.current;
    if (!svg) return null;
    const rect = svg.getBoundingClientRect();
    if (rect.width <= 0 || rect.height <= 0) return null;
    return {
      x: ((clientX - rect.left) / rect.width) * proj.width,
      y: ((clientY - rect.top) / rect.height) * proj.height,
    };
  }

  function finishDraw(points: Array<[number, number]>) {
    const gtype = state.session.geometryType;
    if (gtype === "LineString" || gtype === "MultiLineString") {
      if (points.length < 2) {
        message.warning("线要素至少需要 2 个顶点");
        return;
      }
      const geom: GeoJsonGeometry = gtype === "MultiLineString"
        ? { type: "MultiLineString", coordinates: [points] }
        : { type: "LineString", coordinates: points };
      try {
        if (onAddFeature(geom) !== false) {
          setDraftPoints([]);
        }
      } catch (err) {
        message.error(err instanceof Error ? err.message : "创建线要素失败");
      }
      return;
    }
    if (gtype === "Polygon" || gtype === "MultiPolygon") {
      if (points.length < 3) {
        message.warning("多边形至少需要 3 个顶点");
        return;
      }
      const ring = [...points, points[0]!];
      const geom: GeoJsonGeometry = gtype === "MultiPolygon"
        ? { type: "MultiPolygon", coordinates: [[ring]] }
        : { type: "Polygon", coordinates: [ring] };
      try {
        if (onAddFeature(geom) !== false) {
          setDraftPoints([]);
        }
      } catch (err) {
        message.error(err instanceof Error ? err.message : "创建多边形失败");
      }
    }
  }

  // Native non-passive wheel zoom
  const wheelRef = useRef<(e: WheelEvent) => void>(() => undefined);
  wheelRef.current = (e) => {
    e.preventDefault();
    const sPt = clientToSvg(e.clientX, e.clientY);
    const anchor = sPt ? (() => { const [x, y] = proj.toWorld(sPt.x, sPt.y); return { x, y }; })() : undefined;
    onViewExtentChange(zoomEditorExtent(state.viewExtent, e.deltaY < 0 ? 0.65 : 1.54, anchor));
  };
  useEffect(() => {
    const svg = svgRef.current;
    if (!svg) return;
    const listener = (e: WheelEvent) => wheelRef.current(e);
    svg.addEventListener("wheel", listener, { passive: false });
    return () => svg.removeEventListener("wheel", listener);
  }, []);

  const selectedFeature = state.selectedFeatureIndex !== null
    ? state.session.features[state.selectedFeatureIndex]
    : undefined;
  const selectedParts = useMemo(
    () => (selectedFeature && selectedFeature.state !== "deleted" ? extractParts(selectedFeature.geometry) : []),
    [selectedFeature],
  );

  function computeSnappedWorld(
    rawWorld: [number, number],
    exclude?: { featureIndex: number; partIndex: number; vertexIndex: number } | null,
  ): { point: [number, number]; snap: SnapResult } {
    const snap = snapCursorInState(state, rawWorld, proj.scale, exclude);
    return {
      point: snap.snapped ? snap.point : rawWorld,
      snap,
    };
  }

  function handlePointerDown(e: React.PointerEvent<SVGSVGElement>) {
    const sPt = clientToSvg(e.clientX, e.clientY);
    if (!sPt) return;
    const rawWorld = proj.toWorld(sPt.x, sPt.y);

    // Middle click or Pan mode -> Pan
    if (e.button === 1 || (e.button === 0 && state.toolMode === "pan")) {
      e.preventDefault();
      e.currentTarget.setPointerCapture(e.pointerId);
      const op: DragOperation = {
        kind: "pan",
        pointerId: e.pointerId,
        startClient: sPt,
        startExtent: { ...state.viewExtent },
        moved: false,
      };
      dragRef.current = op;
      setDragPreview(op);
      return;
    }

    if (e.button !== 0) return;

    if (state.toolMode === "pick_gcp") {
      if (!state.georef.pickingGcpId) return;
      const { point } = computeSnappedWorld(rawWorld);
      onPickGcpPoint(point[0], point[1]);
      return;
    }

    if (state.toolMode === "draw") {
      const { point } = computeSnappedWorld(rawWorld);
      const gtype = state.session.geometryType;
      if (gtype === "Point" || gtype === "MultiPoint") {
        const geom: GeoJsonGeometry = gtype === "MultiPoint"
          ? { type: "MultiPoint", coordinates: [point] }
          : { type: "Point", coordinates: point };
        try {
          onAddFeature(geom);
        } catch (err) {
          message.error(err instanceof Error ? err.message : "添加点要素失败");
        }
        return;
      }
      setDraftPoints((prev) => {
        const last = prev[prev.length - 1];
        if (last && Math.hypot((last[0] - point[0]) * proj.scale, (last[1] - point[1]) * proj.scale) < 2) {
          return prev;
        }
        return [...prev, point];
      });
      return;
    }

    if (state.toolMode === "select") {
      const hitIdx = hitTestFeature(sPt, state.session.features, proj, 10);
      onSelectFeature(hitIdx);
      if (hitIdx !== null) {
        e.preventDefault();
        e.currentTarget.setPointerCapture(e.pointerId);
        const op: DragOperation = {
          kind: "moveFeature",
          pointerId: e.pointerId,
          featureIndex: hitIdx,
          startWorld: rawWorld,
          dx: 0,
          dy: 0,
          moved: false,
        };
        dragRef.current = op;
        setDragPreview(op);
      }
      return;
    }

    if (state.toolMode === "edit_vertices") {
      if (state.selectedFeatureIndex !== null && selectedFeature) {
        // 1. Check vertex handle hit
        for (const part of selectedParts) {
          const count = part.isClosed && part.coords.length >= 2 ? part.coords.length - 1 : part.coords.length;
          for (let vIdx = 0; vIdx < count; vIdx += 1) {
            const [wx, wy] = part.coords[vIdx]!;
            const sp = proj.toSvg(wx, wy);
            if (Math.hypot(sPt.x - sp.x, sPt.y - sp.y) <= 9) {
              e.preventDefault();
              e.currentTarget.setPointerCapture(e.pointerId);
              onSelectVertex({ partIndex: part.partIndex, vertexIndex: vIdx });
              const op: DragOperation = {
                kind: "moveVertex",
                pointerId: e.pointerId,
                featureIndex: state.selectedFeatureIndex,
                partIndex: part.partIndex,
                vertexIndex: vIdx,
                origXy: [wx, wy],
                targetXy: [wx, wy],
                moved: false,
              };
              dragRef.current = op;
              setDragPreview(op);
              return;
            }
          }
        }
        // 2. Check segment midpoint (+) hit
        for (const part of selectedParts) {
          if (part.isPoint || part.coords.length < 2) continue;
          for (let segIdx = 0; segIdx < part.coords.length - 1; segIdx += 1) {
            const a = part.coords[segIdx]!;
            const b = part.coords[segIdx + 1]!;
            const mx = (a[0] + b[0]) / 2;
            const my = (a[1] + b[1]) / 2;
            const sp = proj.toSvg(mx, my);
            if (Math.hypot(sPt.x - sp.x, sPt.y - sp.y) <= 8) {
              try {
                onInsertVertex(state.selectedFeatureIndex, part.partIndex, segIdx, [mx, my]);
              } catch (err) {
                message.error(err instanceof Error ? err.message : "插入节点失败");
              }
              return;
            }
          }
        }
      }
      // 3. Otherwise select feature
      const hitIdx = hitTestFeature(sPt, state.session.features, proj, 10);
      onSelectFeature(hitIdx);
      return;
    }

    if (state.toolMode === "adjust_edge") {
      let targetIdx = state.selectedFeatureIndex;
      if (targetIdx === null) {
        targetIdx = hitTestFeature(sPt, state.session.features, proj, 10);
        if (targetIdx !== null) onSelectFeature(targetIdx);
      }
      if (targetIdx === null) return;
      const feat = state.session.features[targetIdx];
      if (!feat || feat.state === "deleted" || !feat.geometry) return;
      const parts = extractParts(feat.geometry);
      let bestPart = -1;
      let bestSeg = -1;
      let bestDist = 11;
      for (const part of parts) {
        if (part.isPoint || part.coords.length < 2) continue;
        for (let segIdx = 0; segIdx < part.coords.length - 1; segIdx += 1) {
          const sa = proj.toSvg(part.coords[segIdx]![0], part.coords[segIdx]![1]);
          const sb = proj.toSvg(part.coords[segIdx + 1]![0], part.coords[segIdx + 1]![1]);
          const d = distToSegment(sPt, sa, sb);
          if (d < bestDist) {
            bestDist = d;
            bestPart = part.partIndex;
            bestSeg = segIdx;
          }
        }
      }
      if (bestPart >= 0 && bestSeg >= 0) {
        e.preventDefault();
        e.currentTarget.setPointerCapture(e.pointerId);
        const op: DragOperation = {
          kind: "adjustEdge",
          pointerId: e.pointerId,
          featureIndex: targetIdx,
          partIndex: bestPart,
          segmentIndex: bestSeg,
          startWorld: rawWorld,
          dx: 0,
          dy: 0,
          moved: false,
        };
        dragRef.current = op;
        setDragPreview(op);
      } else {
        const hitIdx = hitTestFeature(sPt, state.session.features, proj, 10);
        onSelectFeature(hitIdx);
      }
    }
  }

  function handlePointerMove(e: React.PointerEvent<SVGSVGElement>) {
    const sPt = clientToSvg(e.clientX, e.clientY);
    if (!sPt) return;
    const rawWorld = proj.toWorld(sPt.x, sPt.y);

    const active = dragRef.current;
    if (active && active.pointerId === e.pointerId) {
      if (active.kind === "pan") {
        const dx = sPt.x - active.startClient.x;
        const dy = sPt.y - active.startClient.y;
        if (Math.hypot(dx, dy) >= 2) active.moved = true;
        onViewExtentChange(panEditorExtent(active.startExtent, dx, dy, proj.scale));
        return;
      }
      if (active.kind === "moveFeature") {
        const { point, snap } = computeSnappedWorld(rawWorld);
        setSnapPreview(snap.snapped ? snap : null);
        const dx = point[0] - active.startWorld[0];
        const dy = point[1] - active.startWorld[1];
        const moved = active.moved || Math.hypot(dx * proj.scale, dy * proj.scale) >= 3;
        const next: DragOperation = { ...active, dx, dy, moved };
        dragRef.current = next;
        setDragPreview(next);
        setCursorWorld(point);
        return;
      }
      if (active.kind === "moveVertex") {
        const { point, snap } = computeSnappedWorld(rawWorld, {
          featureIndex: active.featureIndex,
          partIndex: active.partIndex,
          vertexIndex: active.vertexIndex,
        });
        setSnapPreview(snap.snapped ? snap : null);
        const moved = active.moved
          || Math.hypot((point[0] - active.origXy[0]) * proj.scale, (point[1] - active.origXy[1]) * proj.scale) >= 2;
        const next: DragOperation = { ...active, targetXy: point, moved };
        dragRef.current = next;
        setDragPreview(next);
        setCursorWorld(point);
        return;
      }
      if (active.kind === "adjustEdge") {
        const { point, snap } = computeSnappedWorld(rawWorld);
        setSnapPreview(snap.snapped ? snap : null);
        const dx = point[0] - active.startWorld[0];
        const dy = point[1] - active.startWorld[1];
        const moved = active.moved || Math.hypot(dx * proj.scale, dy * proj.scale) >= 2;
        const next: DragOperation = { ...active, dx, dy, moved };
        dragRef.current = next;
        setDragPreview(next);
        setCursorWorld(point);
        return;
      }
    }

    // Hover snap / edge highlight
    if (state.toolMode === "draw" || state.toolMode === "pick_gcp") {
      const { point, snap } = computeSnappedWorld(rawWorld);
      setSnapPreview(snap.snapped ? snap : null);
      setCursorWorld(point);
    } else {
      setSnapPreview(null);
      setCursorWorld(rawWorld);
    }

    if (state.toolMode === "adjust_edge" && state.selectedFeatureIndex !== null) {
      let best: { partIndex: number; segmentIndex: number } | null = null;
      let bestDist = 11;
      for (const part of selectedParts) {
        if (part.isPoint || part.coords.length < 2) continue;
        for (let segIdx = 0; segIdx < part.coords.length - 1; segIdx += 1) {
          const sa = proj.toSvg(part.coords[segIdx]![0], part.coords[segIdx]![1]);
          const sb = proj.toSvg(part.coords[segIdx + 1]![0], part.coords[segIdx + 1]![1]);
          const d = distToSegment(sPt, sa, sb);
          if (d < bestDist) {
            bestDist = d;
            best = { partIndex: part.partIndex, segmentIndex: segIdx };
          }
        }
      }
      setHoveredEdge(best);
    } else if (hoveredEdge) {
      setHoveredEdge(null);
    }
  }

  function handlePointerUp(e: React.PointerEvent<SVGSVGElement>) {
    const active = dragRef.current;
    dragRef.current = null;
    setDragPreview(null);
    if (!active || active.pointerId !== e.pointerId) return;
    if (!active.moved) return;

    try {
      if (active.kind === "moveFeature") {
        onMoveFeature(active.featureIndex, active.dx, active.dy);
      } else if (active.kind === "moveVertex") {
        onMoveVertex(active.featureIndex, active.partIndex, active.vertexIndex, active.targetXy);
      } else if (active.kind === "adjustEdge") {
        onAdjustEdge(active.featureIndex, active.partIndex, active.segmentIndex, active.dx, active.dy);
      }
    } catch (err) {
      message.error(err instanceof Error ? err.message : "几何更新失败");
    }
  }

  function handleDoubleClick(e: React.MouseEvent<SVGSVGElement>) {
    if (state.toolMode !== "draw") return;
    const gtype = state.session.geometryType;
    if (gtype === "Point" || gtype === "MultiPoint") return;
    e.preventDefault();
    finishDraw(draftPoints);
  }

  function handleKeyDown(e: React.KeyboardEvent<HTMLDivElement>) {
    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "z") {
      e.preventDefault();
      if (e.shiftKey) { if (canRedo) onRedo(); }
      else if (canUndo) onUndo();
      return;
    }
    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "y") {
      e.preventDefault();
      if (canRedo) onRedo();
      return;
    }
    if (state.toolMode === "draw") {
      if (e.key === "Enter" && draftPoints.length > 0) {
        e.preventDefault();
        finishDraw(draftPoints);
        return;
      }
      if (e.key === "Backspace" && draftPoints.length > 0) {
        e.preventDefault();
        setDraftPoints((prev) => prev.slice(0, -1));
        return;
      }
      if (e.key === "Escape") {
        e.preventDefault();
        setDraftPoints([]);
        return;
      }
    }
    if (e.key === "Delete") {
      if (state.toolMode === "edit_vertices" && state.selectedFeatureIndex !== null && state.selectedVertex) {
        e.preventDefault();
        try {
          onDeleteVertex(
            state.selectedFeatureIndex,
            state.selectedVertex.partIndex,
            state.selectedVertex.vertexIndex,
          );
        } catch (err) {
          message.error(err instanceof Error ? err.message : "无法删除节点");
        }
        return;
      }
      if (state.selectedFeatureIndex !== null) {
        e.preventDefault();
        try {
          onDeleteFeature(state.selectedFeatureIndex);
        } catch (err) {
          message.error(err instanceof Error ? err.message : "删除要素失败");
        }
      }
    }
  }

  const snapIndicatorScreen = snapPreview?.snapped ? proj.toSvg(snapPreview.point[0], snapPreview.point[1]) : null;
  const isLineOrPoly = state.session.geometryType !== "Point" && state.session.geometryType !== "MultiPoint";
  const minDrawPts = state.session.geometryType.includes("Polygon") ? 3 : 2;

  return (
    <div
      className="gxe-map-shell"
      tabIndex={0}
      onKeyDown={handleKeyDown}
      data-testid="gis-edit-map"
    >
      <div className="gxe-map-topbar">
        <div className="gxe-map-topbar-left">
          {toolbarLeft}
          {state.toolMode === "draw" && isLineOrPoly && draftPoints.length > 0 && (
            <Space size={4}>
              <Button
                size="small"
                type="primary"
                icon={<Check size={12} />}
                disabled={draftPoints.length < minDrawPts}
                onClick={() => finishDraw(draftPoints)}
              >
                完成 ({draftPoints.length})
              </Button>
              <Button size="small" icon={<X size={12} />} onClick={() => setDraftPoints([])}>
                取消
              </Button>
            </Space>
          )}
        </div>

        <div className="gxe-map-topbar-right">
          <Button
            size="small"
            icon={<Plus size={13} />}
            title="放大"
            onClick={() => onViewExtentChange(zoomEditorExtent(state.viewExtent, 0.65))}
          />
          <Button
            size="small"
            icon={<Minus size={13} />}
            title="缩小"
            onClick={() => onViewExtentChange(zoomEditorExtent(state.viewExtent, 1.54))}
          />
          <Button
            size="small"
            icon={<Scan size={13} />}
            title="缩放至全图"
            disabled={!hasActiveLayer}
            onClick={onFitLayer}
          />
          <span className="gxe-basemap-picker">
            <Layers size={13} />
            <b>底图</b>
            <Select
              size="small"
              aria-label="底图叠加"
              value={activeBasemap?.id ?? ""}
              onChange={(val: string) => {
                setActiveBasemapId(val);
                saveActiveBasemapId(val);
              }}
              style={{ width: 146 }}
              options={[
                { value: "", label: "无底图" },
                ...basemaps.map((b) => ({ value: b.id, label: b.name })),
              ]}
            />
          </span>
          <Tag color="blue" style={{ margin: 0 }}>
            {state.session.crs}
          </Tag>
        </div>
      </div>

      {isUnsupportedBasemapCrs && (
        <Alert
          type="warning"
          showIcon
          banner
          message="当前图层使用非 4326/3857 投影坐标系，已暂停在线 XYZ 底图叠加；仍可基于参考图与已有要素坐标进行配准与矢量化"
        />
      )}

      <div ref={containerRef} className="gxe-map-canvas-wrap" style={{ position: "relative" }}>
        {useMlBasemap && (
          <div style={{ position: "absolute", inset: 0, pointerEvents: "none", zIndex: 0 }}>
            <MapLibreCanvas
              basemap={activeBasemap}
              interactive={false}
              onMapReady={(m) => {
                mlMapRef.current = m;
                setMlReady(true);
              }}
              onUnsupported={() => setWebglFailed(true)}
              style={{ width: "100%", height: "100%" }}
            />
          </div>
        )}
        {!hasActiveLayer && emptyLayerOverlay && (
          <div className="gxe-empty-layer-overlay">{emptyLayerOverlay}</div>
        )}
        <svg
          ref={svgRef}
          className={`gxe-edit-svg tool-${state.toolMode}`}
          style={{ position: "relative", zIndex: 1 }}
          viewBox={`0 0 ${proj.width} ${proj.height}`}
          onPointerDown={handlePointerDown}
          onPointerMove={handlePointerMove}
          onPointerUp={handlePointerUp}
          onPointerCancel={() => { dragRef.current = null; setDragPreview(null); }}
          onPointerLeave={() => { setSnapPreview(null); setCursorWorld(null); }}
          onDoubleClick={handleDoubleClick}
        >
          <rect x={0} y={0} width={proj.width} height={proj.height} fill={useMlBasemap ? "transparent" : "var(--wb-bg-subtle, #f8fafc)"} />

          {/* 1. XYZ Basemap Tiles (fallback when WebGL underlay inactive) or Coordinate Grid */}
          {!useMlBasemap && (basemapTiles.length > 0 ? (
            <g opacity={activeBasemap?.opacity ?? 1} pointerEvents="none">
              {basemapTiles.map((tile) => (
                <image
                  key={tile.key}
                  href={tile.url}
                  x={tile.x}
                  y={tile.y}
                  width={tile.width}
                  height={tile.height}
                  preserveAspectRatio="none"
                />
              ))}
            </g>
          ) : (
            <path
              d={`M 0 ${proj.height * 0.25} H ${proj.width} M 0 ${proj.height * 0.5} H ${proj.width} M 0 ${proj.height * 0.75} H ${proj.width} M ${proj.width * 0.25} 0 V ${proj.height} M ${proj.width * 0.5} 0 V ${proj.height} M ${proj.width * 0.75} 0 V ${proj.height}`}
              stroke="var(--wb-border, #e2e8f0)"
              strokeWidth={1}
              pointerEvents="none"
            />
          ))}

          {/* 2. Georeferenced Reference Image Overlay */}
          {state.georef.overlayVisible && state.georef.referenceImage && state.georef.solution && (
            <g pointerEvents="none">
              {affineOverlayMatrix ? (
                <image
                  href={state.georef.referenceImage.dataUrl}
                  x={0}
                  y={0}
                  width={state.georef.referenceImage.width}
                  height={state.georef.referenceImage.height}
                  opacity={state.georef.overlayOpacity}
                  transform={affineOverlayMatrix}
                  preserveAspectRatio="none"
                />
              ) : warpedPoly2Url ? (
                <image
                  href={warpedPoly2Url}
                  x={0}
                  y={0}
                  width={proj.width}
                  height={proj.height}
                  opacity={state.georef.overlayOpacity}
                  preserveAspectRatio="none"
                />
              ) : null}
            </g>
          )}

          {/* 3. Vector Features */}
          <g>
            {state.session.features.map((feat, fIdx) => {
              if (feat.state === "deleted" || !feat.geometry) return null;
              const isSelected = fIdx === state.selectedFeatureIndex;
              const isMoveGhost = dragPreview?.kind === "moveFeature" && dragPreview.featureIndex === fIdx;
              const dx = isMoveGhost ? dragPreview.dx : 0;
              const dy = isMoveGhost ? dragPreview.dy : 0;
              const rendered = buildSvgPathForGeometry(feat.geometry, proj, dx, dy);
              return (
                <g key={feat.clientId} data-feature-index={fIdx}>
                  {rendered.pathD && (
                    <path
                      className={`gxe-feature ${rendered.kind}${isSelected ? " is-selected" : ""}`}
                      d={rendered.pathD}
                      fillRule="evenodd"
                    />
                  )}
                  {rendered.points.map((pt, pIdx) => (
                    <circle
                      key={pIdx}
                      className={`gxe-feature point${isSelected ? " is-selected" : ""}`}
                      cx={pt.x}
                      cy={pt.y}
                      r={isSelected ? 6 : 4.5}
                    />
                  ))}
                </g>
              );
            })}
          </g>

          {/* 4. Vertex & Midpoint Handles (edit_vertices mode) */}
          {state.toolMode === "edit_vertices" && state.selectedFeatureIndex !== null && selectedFeature && (
            <g>
              {selectedParts.map((part) => {
                const count = part.isClosed && part.coords.length >= 2 ? part.coords.length - 1 : part.coords.length;
                const vertices = [];
                for (let vIdx = 0; vIdx < count; vIdx += 1) {
                  const isDragged = dragPreview?.kind === "moveVertex"
                    && dragPreview.partIndex === part.partIndex
                    && dragPreview.vertexIndex === vIdx;
                  const [wx, wy] = isDragged ? dragPreview.targetXy : part.coords[vIdx]!;
                  const sp = proj.toSvg(wx, wy);
                  const isSelV = state.selectedVertex?.partIndex === part.partIndex
                    && state.selectedVertex?.vertexIndex === vIdx;
                  vertices.push(
                    <rect
                      key={`v-${part.partIndex}-${vIdx}`}
                      className={`gxe-vertex-handle${isSelV ? " is-selected" : ""}`}
                      x={sp.x - 4.5}
                      y={sp.y - 4.5}
                      width={9}
                      height={9}
                    />,
                  );
                }
                const midpoints = [];
                if (!part.isPoint && part.coords.length >= 2) {
                  for (let segIdx = 0; segIdx < part.coords.length - 1; segIdx += 1) {
                    const a = part.coords[segIdx]!;
                    const b = part.coords[segIdx + 1]!;
                    const sp = proj.toSvg((a[0] + b[0]) / 2, (a[1] + b[1]) / 2);
                    midpoints.push(
                      <g key={`m-${part.partIndex}-${segIdx}`} className="gxe-midpoint-handle">
                        <circle cx={sp.x} cy={sp.y} r={5.5} />
                        <line x1={sp.x - 3} y1={sp.y} x2={sp.x + 3} y2={sp.y} />
                        <line x1={sp.x} y1={sp.y - 3} x2={sp.x} y2={sp.y + 3} />
                      </g>,
                    );
                  }
                }
                return (
                  <g key={`handles-${part.partIndex}`}>
                    {midpoints}
                    {vertices}
                  </g>
                );
              })}
            </g>
          )}

          {/* 5. Edge Adjust Highlight & Ghost Segment */}
          {state.toolMode === "adjust_edge" && state.selectedFeatureIndex !== null && (
            <g pointerEvents="none">
              {(() => {
                const targetEdge = dragPreview?.kind === "adjustEdge"
                  ? { partIndex: dragPreview.partIndex, segmentIndex: dragPreview.segmentIndex }
                  : hoveredEdge;
                if (!targetEdge) return null;
                const part = selectedParts.find((p) => p.partIndex === targetEdge.partIndex);
                const a = part?.coords[targetEdge.segmentIndex];
                const b = part?.coords[targetEdge.segmentIndex + 1];
                if (!a || !b) return null;
                const dx = dragPreview?.kind === "adjustEdge" ? dragPreview.dx : 0;
                const dy = dragPreview?.kind === "adjustEdge" ? dragPreview.dy : 0;
                const sa = proj.toSvg(a[0] + dx, a[1] + dy);
                const sb = proj.toSvg(b[0] + dx, b[1] + dy);
                return (
                  <>
                    <line x1={sa.x} y1={sa.y} x2={sb.x} y2={sb.y} className="gxe-edge-highlight" />
                    <circle cx={sa.x} cy={sa.y} r={4} fill="#f59e0b" />
                    <circle cx={sb.x} cy={sb.y} r={4} fill="#f59e0b" />
                  </>
                );
              })()}
            </g>
          )}

          {/* 6. Live Draw Rubber-Band */}
          {state.toolMode === "draw" && draftPoints.length > 0 && (
            <g pointerEvents="none">
              {(() => {
                const previewPts = cursorWorld ? [...draftPoints, cursorWorld] : draftPoints;
                const d = previewPts
                  .map(([wx, wy], i) => {
                    const sp = proj.toSvg(wx, wy);
                    return `${i === 0 ? "M" : "L"} ${sp.x.toFixed(2)} ${sp.y.toFixed(2)}`;
                  })
                  .join(" ");
                const isPoly = state.session.geometryType.includes("Polygon");
                return (
                  <>
                    <path
                      d={isPoly && previewPts.length >= 3 ? `${d} Z` : d}
                      className="gxe-draw-rubberband"
                    />
                    {draftPoints.map(([wx, wy], i) => {
                      const sp = proj.toSvg(wx, wy);
                      return <circle key={i} cx={sp.x} cy={sp.y} r={4} fill="#1677ff" stroke="#fff" strokeWidth={1.5} />;
                    })}
                  </>
                );
              })()}
            </g>
          )}

          {/* 7. Georef Map GCP Markers */}
          {state.georef.gcps.length > 0 && (
            <g pointerEvents="none">
              {state.georef.gcps.map((gcp, idx) => {
                if (!Number.isFinite(gcp.mapX) || !Number.isFinite(gcp.mapY)) return null;
                if (gcp.mapX === 0 && gcp.mapY === 0 && crsKind === "4326") return null;
                const sp = proj.toSvg(gcp.mapX, gcp.mapY);
                if (sp.x < -40 || sp.x > proj.width + 40 || sp.y < -40 || sp.y > proj.height + 40) return null;
                const color = !gcp.enabled ? "#94a3b8" : state.georef.pickingGcpId === gcp.id ? "#f59e0b" : "#dc2626";
                return (
                  <g key={gcp.id}>
                    <circle cx={sp.x} cy={sp.y} r={5} fill="rgba(255,255,255,0.85)" stroke={color} strokeWidth={1.6} />
                    <line x1={sp.x - 8} y1={sp.y} x2={sp.x + 8} y2={sp.y} stroke={color} strokeWidth={1.4} />
                    <line x1={sp.x} y1={sp.y - 8} x2={sp.x} y2={sp.y + 8} stroke={color} strokeWidth={1.4} />
                    <text x={sp.x + 7} y={sp.y - 5} fill={color} fontSize={11} fontWeight={700}>#{idx + 1}</text>
                  </g>
                );
              })}
            </g>
          )}

          {/* 8. ArcMap-Style Snap Target Indicator */}
          {snapIndicatorScreen && snapPreview?.kind && (
            <g className={`gxe-snap-indicator snap-${snapPreview.kind}`} pointerEvents="none">
              {snapPreview.kind === "endpoint" && (
                <rect
                  x={snapIndicatorScreen.x - 5.5}
                  y={snapIndicatorScreen.y - 5.5}
                  width={11}
                  height={11}
                  fill="rgba(239, 68, 68, 0.2)"
                  stroke="#ef4444"
                  strokeWidth={2}
                />
              )}
              {snapPreview.kind === "vertex" && (
                <circle
                  cx={snapIndicatorScreen.x}
                  cy={snapIndicatorScreen.y}
                  r={6}
                  fill="rgba(34, 197, 94, 0.2)"
                  stroke="#16a34a"
                  strokeWidth={2}
                />
              )}
              {snapPreview.kind === "edge" && (
                <polygon
                  points={`${snapIndicatorScreen.x},${snapIndicatorScreen.y - 6.5} ${snapIndicatorScreen.x + 6.5},${snapIndicatorScreen.y} ${snapIndicatorScreen.x},${snapIndicatorScreen.y + 6.5} ${snapIndicatorScreen.x - 6.5},${snapIndicatorScreen.y}`}
                  fill="rgba(245, 158, 11, 0.22)"
                  stroke="#d97706"
                  strokeWidth={2}
                />
              )}
              <rect
                x={snapIndicatorScreen.x + 9}
                y={snapIndicatorScreen.y - 18}
                width={34}
                height={16}
                rx={3}
                fill="rgba(15, 23, 42, 0.84)"
              />
              <text
                x={snapIndicatorScreen.x + 26}
                y={snapIndicatorScreen.y - 6.5}
                textAnchor="middle"
                fill="#fff"
                fontSize={10}
                fontWeight={600}
              >
                {snapPreview.kind === "endpoint" ? "端点" : snapPreview.kind === "vertex" ? "顶点" : "边"}
              </text>
            </g>
          )}
        </svg>
      </div>

      <div className="gxe-map-footer">
        <div className="gxe-map-footer-left">
          {footerLeft ?? (
            <span>
              {state.toolMode === "draw"
                ? isLineOrPoly
                  ? "左键落点 · 双击 / Enter /「完成」结束绘制 · Backspace 退回 · Esc 取消"
                  : "左键点击地图落点新建要素"
                : state.toolMode === "select"
                  ? "点击选择要素 · 拖动平移要素 · Delete 删除要素"
                  : state.toolMode === "edit_vertices"
                    ? "拖动节点调整形状 · 点击线段「+」插入节点 · 选中节点按 Delete 删除"
                    : state.toolMode === "adjust_edge"
                      ? "悬停高亮边界线段 · 拖动平移边界"
                      : state.toolMode === "pick_gcp"
                        ? "点击地图拾取当前控制点的地理坐标（支持捕捉）"
                        : "左键拖动平移 · 滚轮缩放"}
            </span>
          )}
        </div>
        <span className="gxe-map-coords">
          {cursorWorld ? `X ${fmtCoord(cursorWorld[0])} · Y ${fmtCoord(cursorWorld[1])}` : state.session.crs}
        </span>
      </div>
    </div>
  );
}

export default memo(GisEditMap);
