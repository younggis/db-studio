import { memo, useEffect, useMemo, useRef, useState } from "react";
import { Button, Select } from "antd";
import { Palette, Scan } from "lucide-react";
import {
  boundsOfPreviewShapes,
  buildPreviewShapes,
  createPreviewProjection,
  translatePreviewExtent,
  zoomPreviewExtent,
  type PreviewExtent,
  type PreviewMapFeature,
  type PreviewPoint,
} from "./gis-preview-geometry";

export interface GisAgentMapLayer {
  id: string;
  label: string;
  color: string;
  visible: boolean;
  kind: "vector" | "raster";
  status: "idle" | "loading" | "ready" | "error";
  features?: PreviewMapFeature[];
  rasterDataUrl?: string;
  bbox?: [number, number, number, number] | null;
  featureCount?: number | null;
}

const WIDTH = 640;
const HEIGHT = 320;
const CATEGORY_PALETTE = [
  "#2563eb", "#ea580c", "#16a34a", "#db2777",
  "#7c3aed", "#0891b2", "#ca8a04", "#dc2626",
];
const OTHER_CATEGORY_COLOR = "#94a3b8";

function extractFeatureProp(feature: PreviewMapFeature | undefined, field: string): unknown {
  if (!feature || typeof feature !== "object") return undefined;
  if (feature.properties && typeof feature.properties === "object" && field in feature.properties) {
    return feature.properties[field];
  }
  const raw = feature as Record<string, unknown>;
  if (field in raw && field !== "geometry" && field !== "properties") {
    return raw[field];
  }
  return undefined;
}

type RenderedLayer =
  | {
    key: string;
    kind: "raster";
    layer: GisAgentMapLayer;
    x: number;
    y: number;
    width: number;
    height: number;
  }
  | {
    key: string;
    kind: "vector";
    layer: GisAgentMapLayer;
    pointsByColor: Array<{ color: string; d: string }>;
    pathShapes: Array<{ key: string; d: string; kind: "line" | "polygon"; color: string }>;
  };

function unionExtent(extents: Array<PreviewExtent | undefined>): PreviewExtent | undefined {
  const valid = extents.filter((extent): extent is PreviewExtent => Boolean(extent));
  if (valid.length === 0) return undefined;
  let minX = Math.min(...valid.map((extent) => extent.minX));
  let minY = Math.min(...valid.map((extent) => extent.minY));
  let maxX = Math.max(...valid.map((extent) => extent.maxX));
  let maxY = Math.max(...valid.map((extent) => extent.maxY));
  const dx = maxX - minX;
  const dy = maxY - minY;
  const padX = dx === 0 ? Math.max(Math.abs(minX) * 0.01, 0.5) : dx * 0.06;
  const padY = dy === 0 ? Math.max(Math.abs(minY) * 0.01, 0.5) : dy * 0.06;
  minX -= padX; maxX += padX; minY -= padY; maxY += padY;
  return { minX, minY, maxX, maxY };
}

function GisAgentMapPreview({ layers }: { layers: GisAgentMapLayer[] }) {
  const svgRef = useRef<SVGSVGElement | null>(null);
  const gestureRef = useRef<{ pointerId: number; start: PreviewPoint; startExtent: PreviewExtent } | null>(null);
  const [viewExtent, setViewExtent] = useState<PreviewExtent | null>(null);
  const [styleField, setStyleField] = useState<string>("__layer__");

  const availableFields = useMemo(() => {
    const names = new Set<string>();
    for (const layer of layers) {
      if (!layer.visible || layer.kind !== "vector" || !layer.features?.length) continue;
      for (const feature of layer.features.slice(0, 40)) {
        const props = feature.properties && typeof feature.properties === "object"
          ? feature.properties
          : (feature as Record<string, unknown>);
        for (const [key, value] of Object.entries(props)) {
          if (key === "geometry" || key === "properties" || key.startsWith("__")) continue;
          if (value === null || value === undefined || typeof value === "object") continue;
          names.add(key);
        }
      }
    }
    return [...names].slice(0, 30);
  }, [layers]);

  useEffect(() => {
    if (styleField !== "__layer__" && !availableFields.includes(styleField)) {
      setStyleField("__layer__");
    }
  }, [availableFields, styleField]);

  const categoryLegend = useMemo(() => {
    if (styleField === "__layer__") return { map: new Map<string, string>(), items: [] as Array<{ label: string; color: string; count: number }> };
    const counts = new Map<string, number>();
    for (const layer of layers) {
      if (!layer.visible || layer.kind !== "vector" || !layer.features?.length) continue;
      for (const feature of layer.features) {
        const val = extractFeatureProp(feature, styleField);
        const label = val === null || val === undefined || val === "" ? "(空)" : String(val);
        counts.set(label, (counts.get(label) ?? 0) + 1);
      }
    }
    const sorted = [...counts.entries()].sort((a, b) => b[1] - a[1]);
    const map = new Map<string, string>();
    const items: Array<{ label: string; color: string; count: number }> = [];
    sorted.slice(0, CATEGORY_PALETTE.length).forEach(([label, count], idx) => {
      const color = CATEGORY_PALETTE[idx]!;
      map.set(label, color);
      items.push({ label, color, count });
    });
    if (sorted.length > CATEGORY_PALETTE.length) {
      const restCount = sorted.slice(CATEGORY_PALETTE.length).reduce((sum, [, count]) => sum + count, 0);
      items.push({ label: "其他", color: OTHER_CATEGORY_COLOR, count: restCount });
    }
    return { map, items };
  }, [layers, styleField]);

  const layerShapes = useMemo(() => layers.map((layer) => ({
    layer,
    shapes: layer.kind === "vector" && layer.features?.length ? buildPreviewShapes(layer.features).shapes : [],
  })), [layers]);

  const extent = useMemo(() => {
    const extents: Array<PreviewExtent | undefined> = [];
    for (const entry of layerShapes) {
      if (entry.shapes.length === 0) continue;
      const bounds = boundsOfPreviewShapes(entry.shapes);
      if (bounds) extents.push(bounds);
    }
    for (const layer of layers) {
      if (layer.kind !== "raster" || !layer.bbox) continue;
      const [minX, minY, maxX, maxY] = layer.bbox;
      if (![minX, minY, maxX, maxY].every(Number.isFinite) || minX === maxX || minY === maxY) continue;
      extents.push({ minX, minY, maxX, maxY });
    }
    return unionExtent(extents);
  }, [layerShapes, layers]);

  useEffect(() => {
    setViewExtent(extent ?? null);
  }, [extent?.minX, extent?.minY, extent?.maxX, extent?.maxY]);

  const view = useMemo(() => (extent ? createPreviewProjection(viewExtent ?? extent) : undefined), [extent, viewExtent]);

  const renderedLayers = useMemo<RenderedLayer[]>(() => {
    if (!view) return [];
    const rendered: RenderedLayer[] = [];
    for (const { layer, shapes } of layerShapes) {
      if (!layer.visible) continue;
      if (layer.kind === "raster") {
        if (!layer.rasterDataUrl || !layer.bbox) continue;
        const [minX, minY, maxX, maxY] = layer.bbox;
        if (![minX, minY, maxX, maxY].every(Number.isFinite)) continue;
        const nw = view.toSvg({ x: minX, y: maxY });
        const se = view.toSvg({ x: maxX, y: minY });
        rendered.push({
          key: layer.id,
          kind: "raster",
          layer,
          x: Math.min(nw.x, se.x),
          y: Math.min(nw.y, se.y),
          width: Math.abs(se.x - nw.x),
          height: Math.abs(se.y - nw.y),
        });
        continue;
      }
      const pointMap = new Map<string, string[]>();
      const pathShapes: Array<{ key: string; d: string; kind: "line" | "polygon"; color: string }> = [];
      shapes.forEach((shape, shapeIndex) => {
        let color = layer.color;
        if (styleField !== "__layer__" && layer.features) {
          const val = extractFeatureProp(layer.features[shape.featureIndex], styleField);
          const label = val === null || val === undefined || val === "" ? "(空)" : String(val);
          color = categoryLegend.map.get(label) ?? OTHER_CATEGORY_COLOR;
        }
        if (shape.kind === "point") {
          const bucket = pointMap.get(color) ?? [];
          for (const path of shape.paths) {
            const world = path[0];
            if (!world) continue;
            const screen = view.toSvg(world);
            const radius = 3.5;
            bucket.push(`M ${screen.x - radius} ${screen.y} a ${radius} ${radius} 0 1 0 ${radius * 2} 0 a ${radius} ${radius} 0 1 0 ${-radius * 2} 0`);
          }
          pointMap.set(color, bucket);
          return;
        }
        const d = shape.paths
          .map((path) => path.map((point, pointIndex) => {
            const screen = view.toSvg(point);
            return `${pointIndex === 0 ? "M" : "L"} ${screen.x} ${screen.y}`;
          }).join(" "))
          .join(" ");
        pathShapes.push({ key: `${layer.id}-${shapeIndex}`, d, kind: shape.kind, color });
      });
      rendered.push({
        key: layer.id,
        kind: "vector",
        layer,
        pointsByColor: [...pointMap.entries()].map(([color, segs]) => ({ color, d: segs.join(" ") })),
        pathShapes,
      });
    }
    return rendered;
  }, [layerShapes, view, styleField, categoryLegend]);

  function svgPoint(event: { clientX: number; clientY: number }): PreviewPoint | undefined {
    const svg = svgRef.current;
    const matrix = svg?.getScreenCTM();
    if (!svg || !matrix) return undefined;
    const point = svg.createSVGPoint();
    point.x = event.clientX;
    point.y = event.clientY;
    const local = point.matrixTransform(matrix.inverse());
    return { x: local.x, y: local.y };
  }

  function zoom(factor: number, anchor?: PreviewPoint) {
    if (!extent) return;
    const base = viewExtent ?? extent;
    const worldAnchor = anchor && view ? view.toWorld(anchor) : undefined;
    setViewExtent(zoomPreviewExtent(base, extent, factor, worldAnchor));
  }

  const wheelHandlerRef = useRef<(event: WheelEvent) => void>(() => undefined);
  wheelHandlerRef.current = (event) => {
    if (!view || !extent) return;
    event.preventDefault();
    zoom(event.deltaY < 0 ? 0.5 : 2, svgPoint(event));
  };
  useEffect(() => {
    const svg = svgRef.current;
    if (!svg) return;
    const listener = (event: WheelEvent) => wheelHandlerRef.current(event);
    svg.addEventListener("wheel", listener, { passive: false });
    return () => svg.removeEventListener("wheel", listener);
  }, [Boolean(view)]);

  const visibleLayerCount = layers.filter((layer) => layer.visible && layer.status === "ready").length;

  return (
    <div className="gis-agent-preview-map" data-testid="gis-agent-preview-map">
      <div className="gis-agent-preview-map-toolbar">
        <span>{visibleLayerCount > 0 ? `${visibleLayerCount} 个图层叠加预览` : "勾选图层以预览叠加"}</span>
        <div className="gis-agent-preview-map-controls">
          {availableFields.length > 0 ? (
            <Select
              size="small"
              value={styleField}
              onChange={setStyleField}
              style={{ width: 132 }}
              suffixIcon={<Palette size={11} />}
              options={[
                { value: "__layer__", label: "着色：按图层" },
                ...availableFields.map((field) => ({ value: field, label: `字段：${field}` })),
              ]}
            />
          ) : null}
          <Button
            size="small"
            type="text"
            icon={<Scan size={13} />}
            disabled={!extent}
            onClick={() => setViewExtent(extent ?? null)}
          >
            适应全部
          </Button>
        </div>
      </div>
      {view ? (
        <svg
          ref={svgRef}
          className="gis-agent-preview-map-svg"
          viewBox={`0 0 ${WIDTH} ${HEIGHT}`}
          role="img"
          aria-label="GIS 助手图层叠加预览；滚轮缩放、拖动平移"
          onPointerDown={(event) => {
            if (event.button !== 0 || !extent) return;
            const point = svgPoint(event);
            if (!point) return;
            event.preventDefault();
            event.currentTarget.setPointerCapture(event.pointerId);
            gestureRef.current = { pointerId: event.pointerId, start: point, startExtent: viewExtent ?? extent };
          }}
          onPointerMove={(event) => {
            const gesture = gestureRef.current;
            if (!gesture || gesture.pointerId !== event.pointerId || !view) return;
            const point = svgPoint(event);
            if (!point) return;
            setViewExtent(translatePreviewExtent(
              gesture.startExtent,
              point.x - gesture.start.x,
              point.y - gesture.start.y,
              view.scale,
            ));
          }}
          onPointerUp={(event) => {
            if (gestureRef.current?.pointerId === event.pointerId) gestureRef.current = null;
          }}
          onPointerCancel={() => { gestureRef.current = null; }}
        >
          <rect x="0" y="0" width={WIDTH} height={HEIGHT} rx="8" fill="var(--wb-bg-subtle, #fafafa)" />
          <path
            d={`M 0 ${HEIGHT / 4} H ${WIDTH} M 0 ${HEIGHT / 2} H ${WIDTH} M 0 ${HEIGHT * 3 / 4} H ${WIDTH} M ${WIDTH / 4} 0 V ${HEIGHT} M ${WIDTH / 2} 0 V ${HEIGHT} M ${WIDTH * 3 / 4} 0 V ${HEIGHT}`}
            stroke="var(--wb-border, #e5e7eb)"
            strokeWidth="1"
            pointerEvents="none"
          />
          {renderedLayers.map((entry) => {
            if (entry.kind === "raster") {
              return (
                <image
                  key={`raster-${entry.key}`}
                  href={entry.layer.rasterDataUrl}
                  x={entry.x}
                  y={entry.y}
                  width={entry.width}
                  height={entry.height}
                  preserveAspectRatio="none"
                  opacity={0.78}
                  pointerEvents="none"
                />
              );
            }
            return (
              <g key={`vector-${entry.key}`} pointerEvents="none">
                {entry.pathShapes.map((shape) => shape.kind === "line" ? (
                  <path
                    key={shape.key}
                    d={shape.d}
                    fill="none"
                    stroke={shape.color}
                    strokeWidth={2}
                    vectorEffect="non-scaling-stroke"
                  />
                ) : (
                  <path
                    key={shape.key}
                    d={shape.d}
                    fill={shape.color}
                    fillOpacity={0.22}
                    stroke={shape.color}
                    strokeWidth={1.8}
                    fillRule="evenodd"
                    vectorEffect="non-scaling-stroke"
                  />
                ))}
                {entry.pointsByColor.map((group) => (
                  <path
                    key={`${entry.key}-pts-${group.color}`}
                    d={group.d}
                    fill={group.color}
                    stroke="#fff"
                    strokeWidth={1.2}
                    vectorEffect="non-scaling-stroke"
                  />
                ))}
              </g>
            );
          })}
        </svg>
      ) : (
        <div className="gis-agent-preview-map-empty">暂无可预览的几何或栅格数据（等待图层加载或图层不含几何）。</div>
      )}
      {categoryLegend.items.length > 0 ? (
        <div className="gis-agent-preview-legend" aria-label="分类设色图例">
          {categoryLegend.items.map((item) => (
            <span key={item.label} className="gis-agent-preview-legend-item" title={`${item.label} (${item.count})`}>
              <i style={{ background: item.color }} />
              <span>{item.label}</span>
              <em>{item.count}</em>
            </span>
          ))}
        </div>
      ) : null}
      <div className="gis-agent-preview-map-note">滚轮缩放 · 拖动平移</div>
    </div>
  );
}

export default memo(GisAgentMapPreview);
