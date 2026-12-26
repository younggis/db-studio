// Lightweight GIS map canvas with navigation, identify, and import-range tools.
import { memo, useEffect, useMemo, useRef, useState } from "react";
import { Button, Select } from "antd";
import { Crosshair, Hand, Minus, Plus, Scan, SquareDashedMousePointer } from "lucide-react";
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
  boundsOfPreviewShapes,
  buildPreviewShapes,
  createPreviewProjection,
  identifyPreviewFeature,
  translatePreviewExtent,
  zoomPreviewExtent,
} from "./gis-preview-geometry";
import type { PreviewExtent, PreviewMapFeature, PreviewPoint } from "./gis-preview-geometry";
import { MapLibrePreviewMap } from "./map/MapLibrePreviewMap";

const WIDTH = 640;
const HEIGHT = 320;
const HIT_TOLERANCE = 11;
type MapTool = "filter" | "pan" | "identify";
interface Gesture { pointerId: number; start: PreviewPoint; current: PreviewPoint; tool: MapTool }

interface GisPreviewMapProps {
  features: PreviewMapFeature[];
  totalFeatureCount?: number | null;
  geometrySimplified?: boolean;
  selectedExtent?: PreviewExtent | null;
  coordinateReference?: string;
  selectedFeatureIndex?: number | null;
  visible?: boolean;
  disabled?: boolean;
  onExtentChange: (extent: PreviewExtent | null) => void;
  onFeatureSelect?: (index: number | null) => void;
}

function fmt(value: number): string {
  return Number(value.toPrecision(6)).toString();
}

function GisPreviewMap({
  features,
  totalFeatureCount,
  geometrySimplified = false,
  selectedExtent,
  coordinateReference,
  selectedFeatureIndex = null,
  visible = true,
  disabled = false,
  onExtentChange,
  onFeatureSelect,
}: GisPreviewMapProps) {
  const svgRef = useRef<SVGSVGElement | null>(null);
  const cursorLabelRef = useRef<HTMLSpanElement | null>(null);
  const gestureRef = useRef<Gesture | null>(null);
  const pointerRafRef = useRef<number>(0);
  const pendingCursorRef = useRef<PreviewPoint | null>(null);
  const pendingGestureRef = useRef<Gesture | null>(null);
  const [gesture, setGesture] = useState<Gesture | null>(null);
  const [tool, setTool] = useState<MapTool>("filter");
  const [viewExtent, setViewExtent] = useState<PreviewExtent | null>(null);
  const [basemaps, setBasemaps] = useState<BasemapLayerConfig[]>(() => loadBasemaps().filter((b) => b.enabled));
  const [activeBasemapId, setActiveBasemapId] = useState<string>(() => loadActiveBasemapId());
  const [webglFailed, setWebglFailed] = useState(false);
  const [fitNonce, setFitNonce] = useState(0);
  const [zoomStepNonce, setZoomStepNonce] = useState({ delta: 0, seq: 0 });
  const [mlZoom, setMlZoom] = useState(10);

  const defaultCursorText = coordinateReference || "";
  const writeCursorText = (world: PreviewPoint | null) => {
    const node = cursorLabelRef.current;
    if (!node) return;
    const next = world ? `X ${fmt(world.x)} · Y ${fmt(world.y)}` : defaultCursorText;
    if (node.textContent !== next) node.textContent = next;
  };
  useEffect(() => {
    if (cursorLabelRef.current && !pendingCursorRef.current) {
      cursorLabelRef.current.textContent = defaultCursorText;
    }
  }, [defaultCursorText]);
  useEffect(() => () => {
    if (pointerRafRef.current) window.cancelAnimationFrame(pointerRafRef.current);
  }, []);

  useEffect(() => {
    const sync = () => setBasemaps(loadBasemaps().filter((b) => b.enabled));
    sync();
    window.addEventListener(BASEMAPS_CHANGED_EVENT, sync);
    return () => window.removeEventListener(BASEMAPS_CHANGED_EVENT, sync);
  }, []);

  const activeBasemap = useMemo(
    () => basemaps.find((b) => b.id === activeBasemapId),
    [basemaps, activeBasemapId],
  );
  const { shapes, truncated } = useMemo(() => buildPreviewShapes(features), [features]);
  const extent = useMemo(() => boundsOfPreviewShapes(shapes), [shapes]);
  const crsKind = useMemo(() => detectMapCrsKind({ crsText: coordinateReference, bounds: extent }), [coordinateReference, extent]);
  const useMapLibre = !webglFailed && (crsKind === "4326" || crsKind === "3857") && features.length > 0;
  const view = useMemo(() => extent ? createPreviewProjection(viewExtent ?? extent) : undefined, [extent, viewExtent]);

  const basemapTiles = useMemo(() => {
    if (!activeBasemap || !view || (crsKind !== "4326" && crsKind !== "3857")) return [];
    const nwWorld = view.toWorld({ x: 0, y: 0 });
    const seWorld = view.toWorld({ x: WIDTH, y: HEIGHT });
    const minX = Math.min(nwWorld.x, seWorld.x);
    const maxX = Math.max(nwWorld.x, seWorld.x);
    const minY = Math.min(nwWorld.y, seWorld.y);
    const maxY = Math.max(nwWorld.y, seWorld.y);
    const mercExtent = crsKind === "4326"
      ? (() => {
        const sw = lonLatToMercator(minX, minY);
        const ne = lonLatToMercator(maxX, maxY);
        return { minX: sw.x, minY: sw.y, maxX: ne.x, maxY: ne.y };
      })()
      : { minX, minY, maxX, maxY };
    const tiles = computeVisibleXyzTiles(activeBasemap, mercExtent, WIDTH, HEIGHT, 48);
    return tiles.map((tile) => {
      const nw = crsKind === "4326"
        ? (() => { const ll = mercatorToLonLat(tile.minMx, tile.maxMy); return view.toSvg({ x: ll.lon, y: ll.lat }); })()
        : view.toSvg({ x: tile.minMx, y: tile.maxMy });
      const se = crsKind === "4326"
        ? (() => { const ll = mercatorToLonLat(tile.maxMx, tile.minMy); return view.toSvg({ x: ll.lon, y: ll.lat }); })()
        : view.toSvg({ x: tile.maxMx, y: tile.minMy });
      return {
        key: tile.key,
        url: tile.url,
        x: nw.x,
        y: nw.y,
        width: Math.max(0.5, se.x - nw.x + 0.5),
        height: Math.max(0.5, se.y - nw.y + 0.5),
      };
    });
  }, [activeBasemap, view, crsKind]);
  const pathShapes = useMemo(() => shapes.filter((shape) => shape.kind !== "point"), [shapes]);
  // Pre-project and serialize SVG path `d` strings only when geometry or view changes,
  // never on hover/pointermove or feature selection changes.
  const renderedPathShapes = useMemo(() => {
    if (!view) return [];
    return pathShapes.map((shape, shapeIndex) => {
      const d = shape.paths
        .map((path) => path.map((point, pointIndex) => {
          const svg = view.toSvg(point);
          return `${pointIndex === 0 ? "M" : "L"} ${svg.x} ${svg.y}`;
        }).join(" "))
        .join(" ");
      return { shapeIndex, featureIndex: shape.featureIndex, kind: shape.kind, d };
    });
  }, [pathShapes, view]);
  const pointPaths = useMemo(() => {
    if (!view) return { regular: "", selected: "" };
    const paths: Record<"regular" | "selected", string[]> = { regular: [], selected: [] };
    for (const shape of shapes) {
      if (shape.kind !== "point") continue;
      const isSelected = shape.featureIndex === selectedFeatureIndex;
      const target = isSelected ? "selected" : "regular";
      const radius = isSelected ? 5.5 : 4;
      for (const path of shape.paths) {
        const point = path[0];
        if (!point) continue;
        const screen = view.toSvg(point);
        paths[target].push(`M ${screen.x - radius} ${screen.y} a ${radius} ${radius} 0 1 0 ${radius * 2} 0 a ${radius} ${radius} 0 1 0 ${-radius * 2} 0`);
      }
    }
    return { regular: paths.regular.join(" "), selected: paths.selected.join(" ") };
  }, [shapes, view, selectedFeatureIndex]);

  // Memoize vector <path> elements so dragging a filter rectangle does not
  // reconcile thousands of SVG path nodes every frame.
  const vectorLayerElements = useMemo(() => {
    if (!visible) return null;
    return (
      <>
        {pointPaths.regular && <path className="gx-map-feature point" d={pointPaths.regular} />}
        {pointPaths.selected && <path className="gx-map-feature selected point" d={pointPaths.selected} />}
        {renderedPathShapes.map((item) => {
          const selected = item.featureIndex === selectedFeatureIndex;
          return (
            <path
              key={item.shapeIndex}
              className={`gx-map-feature ${item.kind}${selected ? " selected" : ""}`}
              data-feature-index={item.featureIndex}
              d={item.d}
              fillRule="evenodd"
            />
          );
        })}
      </>
    );
  }, [visible, pointPaths, renderedPathShapes, selectedFeatureIndex]);

  useEffect(() => { setViewExtent(extent ?? null); }, [extent?.minX, extent?.minY, extent?.maxX, extent?.maxY]);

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

  function handleDown(event: React.PointerEvent<SVGSVGElement>) {
    if (disabled || !visible || event.button !== 0 || !viewExtent) return;
    const point = svgPoint(event);
    if (!point) return;
    event.preventDefault();
    event.currentTarget.setPointerCapture(event.pointerId);
    const next = { pointerId: event.pointerId, start: point, current: point, tool };
    gestureRef.current = next;
    setGesture(next);
  }

  function handleMove(event: React.PointerEvent<SVGSVGElement>) {
    const active = gestureRef.current;
    const point = svgPoint(event);
    if (!point) return;
    if (view) pendingCursorRef.current = view.toWorld(point);
    if (active && active.pointerId === event.pointerId) {
      const next = { ...active, current: point };
      gestureRef.current = next;
      // Only the "filter" tool renders a live drag rectangle; pan/identify
      // only consume gestureRef on pointerup, so avoid useless React re-renders.
      if (active.tool === "filter") pendingGestureRef.current = next;
    }
    if (!pointerRafRef.current) {
      pointerRafRef.current = window.requestAnimationFrame(() => {
        pointerRafRef.current = 0;
        writeCursorText(pendingCursorRef.current);
        if (pendingGestureRef.current) {
          const nextGesture = pendingGestureRef.current;
          pendingGestureRef.current = null;
          setGesture(nextGesture);
        }
      });
    }
  }

  function handleUp(event: React.PointerEvent<SVGSVGElement>) {
    const active = gestureRef.current;
    gestureRef.current = null;
    pendingGestureRef.current = null;
    setGesture(null);
    const point = svgPoint(event) ?? active?.current;
    if (!active || active.pointerId !== event.pointerId || !view || !extent || !point) return;
    const movedX = point.x - active.start.x, movedY = point.y - active.start.y;
    const moved = Math.hypot(movedX, movedY) >= 3;
    if (active.tool === "filter") {
      if (!moved) return;
      const first = view.toWorld(active.start), second = view.toWorld(point);
      const next = {
        minX: Math.min(first.x, second.x), minY: Math.min(first.y, second.y),
        maxX: Math.max(first.x, second.x), maxY: Math.max(first.y, second.y),
      };
      if (next.minX < next.maxX && next.minY < next.maxY) onExtentChange(next);
    } else if (active.tool === "pan") {
      if (!moved) return;
      setViewExtent(translatePreviewExtent(viewExtent ?? extent, movedX, movedY, view.scale));
    } else if (active.tool === "identify" && !moved && visible) {
      onFeatureSelect?.(identifyPreviewFeature(point, shapes, view, HIT_TOLERANCE));
    }
  }

  // React registers wheel handlers as passive, so preventDefault() there cannot
  // stop the page from scrolling. Attach a native non-passive listener instead.
  const wheelHandlerRef = useRef<(event: WheelEvent) => void>(() => undefined);
  wheelHandlerRef.current = (event) => {
    if (disabled || !visible || !view || !extent) return;
    event.preventDefault();
    // Standard web-map zoom step: 1 level (2x) per wheel notch anchored at cursor.
    zoom(event.deltaY < 0 ? 0.5 : 2, svgPoint(event));
  };
  useEffect(() => {
    const svg = svgRef.current;
    if (!svg) return;
    const listener = (event: WheelEvent) => wheelHandlerRef.current(event);
    svg.addEventListener("wheel", listener, { passive: false });
    return () => svg.removeEventListener("wheel", listener);
  }, [Boolean(view)]);

  const selectedTopLeft = selectedExtent && view ? view.toSvg({ x: selectedExtent.minX, y: selectedExtent.maxY }) : undefined;
  const selectedBottomRight = selectedExtent && view ? view.toSvg({ x: selectedExtent.maxX, y: selectedExtent.minY }) : undefined;
  const gestureRect = gesture?.tool === "filter" ? gesture : null;
  const help = tool === "filter"
    ? "拖动框选导入范围 · 仅对导入操作生效"
    : tool === "pan" ? "拖动平移 · 滚轮缩放" : "点击要素识别属性 · 仅检查预览样本";

  const currentZoomLevel = useMemo(() => {
    const active = viewExtent ?? extent;
    if (!active || !extent) return 10;
    const isGeographic = extent.minX >= -185 && extent.maxX <= 185 && extent.minY >= -95 && extent.maxY <= 95;
    const fullSpan = Math.max(extent.maxX - extent.minX, extent.maxY - extent.minY, 1e-6);
    const activeSpan = Math.max(active.maxX - active.minX, active.maxY - active.minY, 1e-9);
    const baseLevel = isGeographic ? Math.max(2, Math.min(18, Math.round(Math.log2(360 / fullSpan)))) : 10;
    return Math.max(2, Math.min(20, Math.round(baseLevel + Math.log2(fullSpan / activeSpan))));
  }, [viewExtent, extent]);

  return (
    <div className="gis-map-preview" data-testid="gis-map-preview">
      <div className="gis-map-preview-heading">
        <div><b>地图预览</b><span>{`样本 ${features.length} / ${totalFeatureCount ?? "未知"} 个要素 · ${coordinateReference || "CRS 未设置"}`}</span></div>
        {selectedExtent && <Button type="link" size="small" disabled={disabled} onClick={() => onExtentChange(null)}>清除范围</Button>}
      </div>
      <div className="gis-map-preview-toolbar" role="toolbar" aria-label="地图工具">
        <Button size="small" type="text" className={tool === "filter" ? "gx-map-tool active" : "gx-map-tool"} aria-label="框选导入范围" aria-pressed={tool === "filter"} title="框选导入范围" disabled={disabled || !extent || !visible} onClick={() => setTool("filter")} icon={<SquareDashedMousePointer size={14} />} />
        <Button size="small" type="text" className={tool === "pan" ? "gx-map-tool active" : "gx-map-tool"} aria-label="平移地图" aria-pressed={tool === "pan"} title="平移地图" disabled={disabled || !extent || !visible} onClick={() => setTool("pan")} icon={<Hand size={14} />} />
        <Button size="small" type="text" className={tool === "identify" ? "gx-map-tool active" : "gx-map-tool"} aria-label="识别要素" aria-pressed={tool === "identify"} title="识别要素" disabled={disabled || !extent || !visible} onClick={() => setTool("identify")} icon={<Crosshair size={14} />} />
        <span className="gx-map-toolbar-divider" />
        <Button size="small" type="text" className="gx-map-tool" aria-label="放大地图" title="放大一级（以地图中心缩放）" disabled={disabled || !extent} onClick={() => useMapLibre ? setZoomStepNonce((s) => ({ delta: 1, seq: s.seq + 1 })) : zoom(0.5)} icon={<Plus size={14} />} />
        <Button size="small" type="text" className="gx-map-tool" aria-label="缩小地图" title="缩小一级（以地图中心缩放）" disabled={disabled || !extent} onClick={() => useMapLibre ? setZoomStepNonce((s) => ({ delta: -1, seq: s.seq + 1 })) : zoom(2)} icon={<Minus size={14} />} />
        <Button size="small" type="text" className="gx-map-tool" aria-label="缩放至图层" title="缩放至图层" disabled={disabled || !extent} onClick={() => useMapLibre ? setFitNonce((n) => n + 1) : setViewExtent(extent ?? null)} icon={<Scan size={14} />} />
        {extent && <span style={{ fontSize: 11, color: "var(--wb-text-muted)", padding: "0 4px" }} title="当前缩放级别（Z2–Z20，每级 2 倍）">Z{useMapLibre ? mlZoom : currentZoomLevel}</span>}
        <span className="gx-map-toolbar-spacer" />
        {basemaps.length > 0 && (
          <Select
            size="small"
            aria-label="底图叠加"
            value={activeBasemap?.id ?? ""}
            onChange={(value: string) => {
              setActiveBasemapId(value);
              saveActiveBasemapId(value);
            }}
            style={{ width: 132 }}
            options={[
              { value: "", label: "无底图" },
              ...basemaps.map((b) => ({ value: b.id, label: b.name })),
            ]}
          />
        )}
        {selectedExtent && <span className="gx-map-filter-badge">空间范围已启用</span>}
      </div>
      {useMapLibre ? (
        <MapLibrePreviewMap
          features={features}
          crsKind={crsKind}
          basemap={activeBasemap}
          tool={tool}
          visible={visible}
          disabled={disabled}
          selectedExtent={selectedExtent}
          selectedFeatureIndex={selectedFeatureIndex}
          onExtentChange={onExtentChange}
          onFeatureSelect={onFeatureSelect}
          onCursorText={(text) => {
            if (cursorLabelRef.current) cursorLabelRef.current.textContent = text ?? defaultCursorText;
          }}
          onZoomChange={setMlZoom}
          onUnsupported={() => setWebglFailed(true)}
          fitNonce={fitNonce}
          zoomStepNonce={zoomStepNonce}
        />
      ) : view
      ? <svg
            ref={svgRef}
            className={`gis-map-preview-svg${disabled ? " is-disabled" : ""}${tool === "pan" ? " is-pan" : tool === "identify" ? " is-identify" : " is-filter"}`}
            viewBox={`0 0 ${WIDTH} ${HEIGHT}`}
            role="img"
            aria-label="GIS 几何地图预览；可缩放、平移、识别要素或框选导入范围"
            onPointerDown={handleDown}
            onPointerMove={handleMove}
            onPointerUp={handleUp}
            onPointerCancel={() => { gestureRef.current = null; pendingGestureRef.current = null; setGesture(null); }}
            onPointerLeave={() => { pendingCursorRef.current = null; writeCursorText(null); }}
          >
            <rect x="0" y="0" width={WIDTH} height={HEIGHT} rx="8" fill="var(--wb-bg-subtle)" />
            {basemapTiles.length > 0 ? (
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
                d={`M 0 ${HEIGHT / 4} H ${WIDTH} M 0 ${HEIGHT / 2} H ${WIDTH} M 0 ${HEIGHT * 3 / 4} H ${WIDTH} M ${WIDTH / 4} 0 V ${HEIGHT} M ${WIDTH / 2} 0 V ${HEIGHT} M ${WIDTH * 3 / 4} 0 V ${HEIGHT}`}
                stroke="var(--wb-border)"
                strokeWidth="1"
              />
            )}
            {vectorLayerElements}
            {selectedTopLeft && selectedBottomRight && (
              <rect
                className="gis-map-selected-extent"
                x={selectedTopLeft.x}
                y={selectedTopLeft.y}
                width={selectedBottomRight.x - selectedTopLeft.x}
                height={selectedBottomRight.y - selectedTopLeft.y}
              />
            )}
            {gestureRect && (
              <rect
                className="gis-map-drag-extent"
                x={Math.min(gestureRect.start.x, gestureRect.current.x)}
                y={Math.min(gestureRect.start.y, gestureRect.current.y)}
                width={Math.abs(gestureRect.current.x - gestureRect.start.x)}
                height={Math.abs(gestureRect.current.y - gestureRect.start.y)}
              />
            )}
            {!visible && <text x={WIDTH / 2} y={HEIGHT / 2} textAnchor="middle" className="gx-map-hidden-label">图层已隐藏</text>}
          </svg>
        : <div className="gis-map-preview-empty">预览样本中没有可绘制的二维几何。</div>}
      <div className="gis-map-preview-note">
        <span>{help}{geometrySimplified && " · 复杂线面按预览精度简化"}{truncated && " · 几何顶点预算已用完，后续几何未绘制"}</span>
        <span ref={cursorLabelRef}>{defaultCursorText}</span>
      </div>
    </div>
  );
}

export default memo(GisPreviewMap);
