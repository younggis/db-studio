import { memo, useEffect, useMemo, useRef, useState } from "react";
import { Button } from "antd";
import { Scan } from "lucide-react";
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
    points: string;
    pathShapes: Array<{ key: string; d: string; kind: "line" | "polygon" }>;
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
      const pointSegments: string[] = [];
      const pathShapes: Array<{ key: string; d: string; kind: "line" | "polygon" }> = [];
      shapes.forEach((shape, shapeIndex) => {
        if (shape.kind === "point") {
          for (const path of shape.paths) {
            const world = path[0];
            if (!world) continue;
            const screen = view.toSvg(world);
            const radius = 3.5;
            pointSegments.push(`M ${screen.x - radius} ${screen.y} a ${radius} ${radius} 0 1 0 ${radius * 2} 0 a ${radius} ${radius} 0 1 0 ${-radius * 2} 0`);
          }
          return;
        }
        const d = shape.paths
          .map((path) => path.map((point, pointIndex) => {
            const screen = view.toSvg(point);
            return `${pointIndex === 0 ? "M" : "L"} ${screen.x} ${screen.y}`;
          }).join(" "))
          .join(" ");
        pathShapes.push({ key: `${layer.id}-${shapeIndex}`, d, kind: shape.kind });
      });
      rendered.push({
        key: layer.id,
        kind: "vector",
        layer,
        points: pointSegments.join(" "),
        pathShapes,
      });
    }
    return rendered;
  }, [layerShapes, view]);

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
                    stroke={entry.layer.color}
                    strokeWidth={2}
                    vectorEffect="non-scaling-stroke"
                  />
                ) : (
                  <path
                    key={shape.key}
                    d={shape.d}
                    fill={entry.layer.color}
                    fillOpacity={0.18}
                    stroke={entry.layer.color}
                    strokeWidth={1.8}
                    fillRule="evenodd"
                    vectorEffect="non-scaling-stroke"
                  />
                ))}
                {entry.points && (
                  <path d={entry.points} fill={entry.layer.color} stroke="#fff" strokeWidth={1.2} vectorEffect="non-scaling-stroke" />
                )}
              </g>
            );
          })}
        </svg>
      ) : (
        <div className="gis-agent-preview-map-empty">暂无可预览的几何或栅格数据（等待图层加载或图层不含几何）。</div>
      )}
      <div className="gis-agent-preview-map-note">滚轮缩放 · 拖动平移</div>
    </div>
  );
}

export default memo(GisAgentMapPreview);
