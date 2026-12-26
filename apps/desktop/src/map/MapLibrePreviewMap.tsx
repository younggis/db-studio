import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { Map as MapLibreMap, MapMouseEvent } from "maplibre-gl";
import type { BasemapLayerConfig, MapCrsKind } from "../basemap-store";
import type { PreviewExtent, PreviewMapFeature } from "../gis-preview-geometry";
import { MapLibreCanvas } from "./MapLibreCanvas";
import {
  buildGeoJsonFeatureCollection,
  computeGeoJsonBounds,
} from "./maplibre-helpers";

const SRC_ID = "__gx_prev_src__";
const FILL_ID = "__gx_prev_fill__";
const LINE_ID = "__gx_prev_line__";
const PT_ID = "__gx_prev_pt__";
const SEL_SRC_ID = "__gx_prev_sel_src__";
const SEL_FILL_ID = "__gx_prev_sel_fill__";
const SEL_LINE_ID = "__gx_prev_sel_line__";
const SEL_PT_ID = "__gx_prev_sel_pt__";
const EXTENT_SRC_ID = "__gx_prev_ext_src__";
const EXTENT_FILL_ID = "__gx_prev_ext_fill__";
const EXTENT_LINE_ID = "__gx_prev_ext_line__";

export interface MapLibrePreviewMapProps {
  features: PreviewMapFeature[];
  crsKind: MapCrsKind;
  basemap?: BasemapLayerConfig | null;
  tool: "filter" | "pan" | "identify";
  visible: boolean;
  disabled: boolean;
  selectedExtent?: PreviewExtent | null;
  selectedFeatureIndex?: number | null;
  onExtentChange: (extent: PreviewExtent | null) => void;
  onFeatureSelect?: (index: number | null) => void;
  onCursorText?: (text: string | null) => void;
  onZoomChange?: (zoom: number) => void;
  onUnsupported: () => void;
  fitNonce: number;
  zoomStepNonce: { delta: number; seq: number };
}

function fmt(v: number): string {
  return Number(v.toPrecision(6)).toString();
}

export function MapLibrePreviewMap({
  features,
  crsKind,
  basemap,
  tool,
  visible,
  disabled,
  selectedExtent,
  selectedFeatureIndex,
  onExtentChange,
  onFeatureSelect,
  onCursorText,
  onZoomChange,
  onUnsupported,
  fitNonce,
  zoomStepNonce,
}: MapLibrePreviewMapProps) {
  const mapRef = useRef<MapLibreMap | null>(null);
  const [mapReady, setMapReady] = useState(false);
  const toolRef = useRef(tool);
  const disabledRef = useRef(disabled);
  const onFeatureSelectRef = useRef(onFeatureSelect);
  const onExtentChangeRef = useRef(onExtentChange);
  const onCursorTextRef = useRef(onCursorText);
  const dragStartRef = useRef<{ x: number; y: number } | null>(null);
  const filterOverlayRef = useRef<HTMLDivElement | null>(null);
  const [dragBox, setDragBox] = useState<{ x0: number; y0: number; x1: number; y1: number } | null>(null);

  // Even while box-select filter overlay is active, wheel scrolls MUST zoom the map
  // and NEVER scroll the parent page.
  useEffect(() => {
    const el = filterOverlayRef.current;
    if (!el) return;
    const onWheel = (e: WheelEvent) => {
      if (disabledRef.current) return;
      e.preventDefault();
      e.stopPropagation();
      const map = mapRef.current;
      if (!map) return;
      const rect = el.getBoundingClientRect();
      const around = map.unproject([e.clientX - rect.left, e.clientY - rect.top]);
      const delta = e.deltaY < 0 ? 0.6 : -0.6;
      const nextZoom = Math.max(0, Math.min(22, map.getZoom() + delta));
      map.easeTo({ zoom: nextZoom, around, duration: 80 });
    };
    el.addEventListener("wheel", onWheel, { passive: false });
    return () => el.removeEventListener("wheel", onWheel);
  }, [tool, disabled, visible]);

  useEffect(() => {
    toolRef.current = tool;
  }, [tool]);
  useEffect(() => {
    disabledRef.current = disabled;
  }, [disabled]);
  useEffect(() => {
    onFeatureSelectRef.current = onFeatureSelect;
  }, [onFeatureSelect]);
  useEffect(() => {
    onExtentChangeRef.current = onExtentChange;
  }, [onExtentChange]);
  useEffect(() => {
    onCursorTextRef.current = onCursorText;
  }, [onCursorText]);

  const geojson = useMemo(
    () =>
      buildGeoJsonFeatureCollection(
        features.map((f, idx) => ({ id: idx, geometry: f.geometry })),
        crsKind,
      ),
    [features, crsKind],
  );

  const bounds = useMemo(() => computeGeoJsonBounds(geojson.features), [geojson]);

  const handleMapReady = useCallback((map: MapLibreMap) => {
    mapRef.current = map;

    map.addSource(SRC_ID, { type: "geojson", data: { type: "FeatureCollection", features: [] } });
    map.addLayer({
      id: FILL_ID,
      type: "fill",
      source: SRC_ID,
      filter: ["match", ["geometry-type"], ["Polygon", "MultiPolygon"], true, false],
      paint: { "fill-color": "#2563eb", "fill-opacity": 0.22 },
    });
    map.addLayer({
      id: LINE_ID,
      type: "line",
      source: SRC_ID,
      paint: { "line-color": "#2563eb", "line-width": 1.6 },
    });
    map.addLayer({
      id: PT_ID,
      type: "circle",
      source: SRC_ID,
      filter: ["match", ["geometry-type"], ["Point", "MultiPoint"], true, false],
      paint: {
        "circle-radius": 4,
        "circle-color": "#2563eb",
        "circle-stroke-color": "#ffffff",
        "circle-stroke-width": 0.9,
      },
    });

    map.addSource(EXTENT_SRC_ID, { type: "geojson", data: { type: "FeatureCollection", features: [] } });
    map.addLayer({
      id: EXTENT_FILL_ID,
      type: "fill",
      source: EXTENT_SRC_ID,
      paint: { "fill-color": "#0ea5e9", "fill-opacity": 0.14 },
    });
    map.addLayer({
      id: EXTENT_LINE_ID,
      type: "line",
      source: EXTENT_SRC_ID,
      paint: { "line-color": "#0284c7", "line-width": 2, "line-dasharray": [4, 2] },
    });

    map.addSource(SEL_SRC_ID, { type: "geojson", data: { type: "FeatureCollection", features: [] } });
    map.addLayer({
      id: SEL_FILL_ID,
      type: "fill",
      source: SEL_SRC_ID,
      filter: ["match", ["geometry-type"], ["Polygon", "MultiPolygon"], true, false],
      paint: { "fill-color": "#fbbf24", "fill-opacity": 0.45 },
    });
    map.addLayer({
      id: SEL_LINE_ID,
      type: "line",
      source: SEL_SRC_ID,
      paint: { "line-color": "#f59e0b", "line-width": 3 },
    });
    map.addLayer({
      id: SEL_PT_ID,
      type: "circle",
      source: SEL_SRC_ID,
      filter: ["match", ["geometry-type"], ["Point", "MultiPoint"], true, false],
      paint: {
        "circle-radius": 6,
        "circle-color": "#fbbf24",
        "circle-stroke-color": "#78350f",
        "circle-stroke-width": 2,
      },
    });

    map.on("mousemove", (e: MapMouseEvent) => {
      onCursorTextRef.current?.(`X ${fmt(e.lngLat.lng)} · Y ${fmt(e.lngLat.lat)}`);
    });
    map.on("mouseout", () => onCursorTextRef.current?.(null));
    map.on("zoom", () => onZoomChange?.(Math.round(map.getZoom())));
    map.on("click", (e: MapMouseEvent) => {
      if (disabledRef.current || toolRef.current !== "identify") return;
      const hit = map.queryRenderedFeatures(
        [
          [e.point.x - 6, e.point.y - 6],
          [e.point.x + 6, e.point.y + 6],
        ],
        { layers: [PT_ID, LINE_ID, FILL_ID] },
      );
      const first = hit[0];
      const idx = first?.properties && typeof first.properties.__wb_idx === "number"
        ? first.properties.__wb_idx
        : null;
      onFeatureSelectRef.current?.(idx);
    });

    setMapReady(true);
  }, [onZoomChange]);

  // Update main dataset
  useEffect(() => {
    const map = mapRef.current;
    if (!map || !mapReady) return;
    const src = map.getSource(SRC_ID) as maplibregl.GeoJSONSource | undefined;
    if (!src) return;
    src.setData(geojson);
    if (bounds) {
      map.fitBounds(bounds, { padding: 36, duration: 0 });
      onZoomChange?.(Math.round(map.getZoom()));
    }
  }, [geojson, bounds, mapReady, onZoomChange]);

  // Toggle visibility
  useEffect(() => {
    const map = mapRef.current;
    if (!map || !mapReady) return;
    const vis = visible ? "visible" : "none";
    for (const lid of [FILL_ID, LINE_ID, PT_ID]) {
      if (map.getLayer(lid)) map.setLayoutProperty(lid, "visibility", vis);
    }
  }, [visible, mapReady]);

  // Update selected feature highlight
  useEffect(() => {
    const map = mapRef.current;
    if (!map || !mapReady) return;
    const src = map.getSource(SEL_SRC_ID) as maplibregl.GeoJSONSource | undefined;
    if (!src) return;
    if (selectedFeatureIndex === null || selectedFeatureIndex === undefined) {
      src.setData({ type: "FeatureCollection", features: [] });
      return;
    }
    const feat = geojson.features.find((f) => f.properties?.__wb_idx === selectedFeatureIndex);
    src.setData({ type: "FeatureCollection", features: feat ? [feat] : [] });
  }, [selectedFeatureIndex, geojson, mapReady]);

  // Update filter extent rectangle
  useEffect(() => {
    const map = mapRef.current;
    if (!map || !mapReady) return;
    const src = map.getSource(EXTENT_SRC_ID) as maplibregl.GeoJSONSource | undefined;
    if (!src) return;
    if (!selectedExtent) {
      src.setData({ type: "FeatureCollection", features: [] });
      return;
    }
    const { minX, minY, maxX, maxY } = selectedExtent;
    src.setData({
      type: "FeatureCollection",
      features: [
        {
          type: "Feature",
          properties: {},
          geometry: {
            type: "Polygon",
            coordinates: [[[minX, minY], [maxX, minY], [maxX, maxY], [minX, maxY], [minX, minY]]],
          },
        },
      ],
    });
  }, [selectedExtent, mapReady]);

  // External fit-to-extent & zoom buttons
  useEffect(() => {
    const map = mapRef.current;
    if (!map || !mapReady || fitNonce === 0 || !bounds) return;
    map.fitBounds(bounds, { padding: 36, duration: 200 });
  }, [fitNonce, bounds, mapReady]);

  useEffect(() => {
    const map = mapRef.current;
    if (!map || !mapReady || zoomStepNonce.seq === 0) return;
    if (zoomStepNonce.delta > 0) map.zoomIn({ duration: 150 });
    else map.zoomOut({ duration: 150 });
  }, [zoomStepNonce, mapReady]);

  return (
    <div style={{ position: "relative", width: "100%", height: 320, borderRadius: 8, overflow: "hidden" }}>
      <MapLibreCanvas
        basemap={basemap}
        interactive={!disabled && tool !== "filter"}
        onMapReady={handleMapReady}
        onUnsupported={onUnsupported}
        style={{ width: "100%", height: "100%" }}
      >
        {/* Lightweight transparent overlay only during filter box-select mode */}
        {tool === "filter" && !disabled && visible && (
          <div
            ref={filterOverlayRef}
            style={{ position: "absolute", inset: 0, cursor: "crosshair", zIndex: 5 }}
            onPointerDown={(e) => {
              const rect = e.currentTarget.getBoundingClientRect();
              const x = e.clientX - rect.left;
              const y = e.clientY - rect.top;
              e.currentTarget.setPointerCapture(e.pointerId);
              dragStartRef.current = { x, y };
              setDragBox({ x0: x, y0: y, x1: x, y1: y });
            }}
            onPointerMove={(e) => {
              const start = dragStartRef.current;
              if (!start) return;
              const rect = e.currentTarget.getBoundingClientRect();
              setDragBox({
                x0: start.x,
                y0: start.y,
                x1: e.clientX - rect.left,
                y1: e.clientY - rect.top,
              });
            }}
            onPointerUp={(e) => {
              const start = dragStartRef.current;
              dragStartRef.current = null;
              setDragBox(null);
              const map = mapRef.current;
              if (!start || !map) return;
              const rect = e.currentTarget.getBoundingClientRect();
              const x1 = e.clientX - rect.left;
              const y1 = e.clientY - rect.top;
              if (Math.hypot(x1 - start.x, y1 - start.y) < 4) return;
              const p0 = map.unproject([Math.min(start.x, x1), Math.min(start.y, y1)]);
              const p1 = map.unproject([Math.max(start.x, x1), Math.max(start.y, y1)]);
              onExtentChangeRef.current({
                minX: Math.min(p0.lng, p1.lng),
                maxX: Math.max(p0.lng, p1.lng),
                minY: Math.min(p0.lat, p1.lat),
                maxY: Math.max(p0.lat, p1.lat),
              });
            }}
          >
            {dragBox && (
              <div
                style={{
                  position: "absolute",
                  left: Math.min(dragBox.x0, dragBox.x1),
                  top: Math.min(dragBox.y0, dragBox.y1),
                  width: Math.abs(dragBox.x1 - dragBox.x0),
                  height: Math.abs(dragBox.y1 - dragBox.y0),
                  border: "2px dashed #0284c7",
                  background: "rgba(14, 165, 233, 0.16)",
                  pointerEvents: "none",
                }}
              />
            )}
          </div>
        )}
        {!visible && (
          <div
            style={{
              position: "absolute",
              inset: 0,
              display: "grid",
              placeItems: "center",
              pointerEvents: "none",
              color: "#64748b",
              fontSize: 13,
              background: "rgba(248, 250, 252, 0.5)",
            }}
          >
            图层已隐藏
          </div>
        )}
      </MapLibreCanvas>
    </div>
  );
}
