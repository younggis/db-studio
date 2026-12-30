import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { Map as MapLibreMap, MapMouseEvent } from "maplibre-gl";
import type { BasemapLayerConfig, MapCrsKind } from "../basemap-store";
import { MapLibreCanvas } from "./MapLibreCanvas";
import {
  buildGeoJsonFeatureCollection,
  computeGeoJsonBounds,
} from "./maplibre-helpers";

const SRC_ID = "__sr_src__";
const FILL_ID = "__sr_fill__";
const LINE_ID = "__sr_line__";
const PT_ID = "__sr_pt__";
const HEAT_ID = "__sr_heat__";
const SEL_SRC_ID = "__sr_sel_src__";
const SEL_FILL_ID = "__sr_sel_fill__";
const SEL_LINE_ID = "__sr_sel_line__";
const SEL_PT_ID = "__sr_sel_pt__";
const MEAS_SRC_ID = "__sr_meas_src__";
const MEAS_FILL_ID = "__sr_meas_fill__";
const MEAS_LINE_ID = "__sr_meas_line__";
const MEAS_PT_ID = "__sr_meas_pt__";

export interface SpatialResultFeatureInput {
  rowIndex: number;
  geometry: unknown;
  color: string;
  properties: Record<string, unknown>;
}

export interface MapLibreSpatialResultMapProps {
  features: SpatialResultFeatureInput[];
  crsKind: MapCrsKind;
  basemap?: BasemapLayerConfig | null;
  renderer: "single" | "categorized" | "graduated" | "heatmap";
  toolMode: "select" | "distance" | "area";
  selectedRowIndex?: number | null;
  measurePoints: Array<{ x: number; y: number }>;
  onSelectRow: (rowIndex: number | null) => void;
  onMeasureClick: (pt: { x: number; y: number }) => void;
  onUnsupported: () => void;
}

export function MapLibreSpatialResultMap({
  features,
  crsKind,
  basemap,
  renderer,
  toolMode,
  selectedRowIndex,
  measurePoints,
  onSelectRow,
  onMeasureClick,
  onUnsupported,
}: MapLibreSpatialResultMapProps) {
  const mapRef = useRef<MapLibreMap | null>(null);
  const [mapReady, setMapReady] = useState(false);
  const toolModeRef = useRef(toolMode);
  const onSelectRowRef = useRef(onSelectRow);
  const onMeasureClickRef = useRef(onMeasureClick);

  useEffect(() => {
    toolModeRef.current = toolMode;
  }, [toolMode]);
  useEffect(() => {
    onSelectRowRef.current = onSelectRow;
  }, [onSelectRow]);
  useEffect(() => {
    onMeasureClickRef.current = onMeasureClick;
  }, [onMeasureClick]);

  const geojson = useMemo(
    () =>
      buildGeoJsonFeatureCollection(
        features.map((f) => ({
          id: f.rowIndex,
          geometry: f.geometry,
          properties: {
            ...f.properties,
            __wb_color: f.color,
            __wb_row: f.rowIndex,
          },
        })),
        crsKind,
      ),
    [features, crsKind],
  );

  const bounds = useMemo(() => computeGeoJsonBounds(geojson.features), [geojson]);

  const handleMapReady = useCallback((map: MapLibreMap) => {
    mapRef.current = map;

    map.addSource(SRC_ID, { type: "geojson", data: { type: "FeatureCollection", features: [] } });
    map.addLayer({
      id: HEAT_ID,
      type: "heatmap",
      source: SRC_ID,
      layout: { visibility: "none" },
      paint: {
        "heatmap-weight": 1,
        "heatmap-intensity": 1.2,
        "heatmap-radius": 24,
        "heatmap-opacity": 0.8,
      },
    });
    map.addLayer({
      id: FILL_ID,
      type: "fill",
      source: SRC_ID,
      filter: ["match", ["geometry-type"], ["Polygon", "MultiPolygon"], true, false],
      paint: {
        "fill-color": ["coalesce", ["get", "__wb_color"], "#2563eb"],
        "fill-opacity": 0.35,
      },
    });
    map.addLayer({
      id: LINE_ID,
      type: "line",
      source: SRC_ID,
      paint: {
        "line-color": ["coalesce", ["get", "__wb_color"], "#2563eb"],
        "line-width": 1.8,
      },
    });
    map.addLayer({
      id: PT_ID,
      type: "circle",
      source: SRC_ID,
      filter: ["match", ["geometry-type"], ["Point", "MultiPoint"], true, false],
      paint: {
        "circle-radius": 4.5,
        "circle-color": ["coalesce", ["get", "__wb_color"], "#2563eb"],
        "circle-stroke-color": "#ffffff",
        "circle-stroke-width": 1,
      },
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
      paint: { "line-color": "#f59e0b", "line-width": 3.2 },
    });
    map.addLayer({
      id: SEL_PT_ID,
      type: "circle",
      source: SEL_SRC_ID,
      filter: ["match", ["geometry-type"], ["Point", "MultiPoint"], true, false],
      paint: {
        "circle-radius": 6.5,
        "circle-color": "#fbbf24",
        "circle-stroke-color": "#78350f",
        "circle-stroke-width": 2,
      },
    });

    map.addSource(MEAS_SRC_ID, { type: "geojson", data: { type: "FeatureCollection", features: [] } });
    map.addLayer({
      id: MEAS_FILL_ID,
      type: "fill",
      source: MEAS_SRC_ID,
      filter: ["match", ["geometry-type"], ["Polygon"], true, false],
      paint: { "fill-color": "#ef4444", "fill-opacity": 0.18 },
    });
    map.addLayer({
      id: MEAS_LINE_ID,
      type: "line",
      source: MEAS_SRC_ID,
      filter: ["match", ["geometry-type"], ["LineString", "Polygon"], true, false],
      paint: { "line-color": "#ef4444", "line-width": 2.2, "line-dasharray": [3, 2] },
    });
    map.addLayer({
      id: MEAS_PT_ID,
      type: "circle",
      source: MEAS_SRC_ID,
      filter: ["match", ["geometry-type"], ["Point"], true, false],
      paint: {
        "circle-radius": 4,
        "circle-color": "#ffffff",
        "circle-stroke-color": "#ef4444",
        "circle-stroke-width": 2,
      },
    });

    map.on("click", (e: MapMouseEvent) => {
      if (toolModeRef.current !== "select") {
        onMeasureClickRef.current({ x: e.lngLat.lng, y: e.lngLat.lat });
        return;
      }
      const hits = map.queryRenderedFeatures(
        [
          [e.point.x - 6, e.point.y - 6],
          [e.point.x + 6, e.point.y + 6],
        ],
        { layers: [PT_ID, LINE_ID, FILL_ID] },
      );
      const row = hits[0]?.properties?.__wb_row;
      onSelectRowRef.current(typeof row === "number" ? row : null);
    });

    setMapReady(true);
  }, []);

  const pendingBoundsRef = useRef<typeof bounds>(null);

  const safeFitBounds = useCallback((map: MapLibreMap, b: NonNullable<typeof bounds>) => {
    map.resize();
    const container = map.getContainer();
    const w = container.clientWidth;
    const h = container.clientHeight;
    if (w < 60 || h < 60) {
      pendingBoundsRef.current = b;
      return;
    }
    pendingBoundsRef.current = null;
    const pad = Math.min(40, Math.floor(Math.min(w, h) / 6));
    try {
      map.fitBounds(b, { padding: pad, duration: 0, maxZoom: 16 });
    } catch {
      const cx = (b[0][0] + b[1][0]) / 2;
      const cy = (b[0][1] + b[1][1]) / 2;
      if (Number.isFinite(cx) && Number.isFinite(cy)) {
        map.jumpTo({ center: [cx, cy], zoom: 10 });
      }
    }
  }, []);

  useEffect(() => {
    const map = mapRef.current;
    if (!map || !mapReady) return;
    const onResize = () => {
      if (pendingBoundsRef.current) {
        safeFitBounds(map, pendingBoundsRef.current);
      }
    };
    map.on("resize", onResize);
    return () => {
      map.off("resize", onResize);
    };
  }, [mapReady, safeFitBounds]);

  useEffect(() => {
    const map = mapRef.current;
    if (!map || !mapReady) return;
    const src = map.getSource(SRC_ID) as maplibregl.GeoJSONSource | undefined;
    if (!src) return;
    src.setData(geojson);
    if (bounds) {
      safeFitBounds(map, bounds);
    }
  }, [geojson, bounds, mapReady, safeFitBounds]);

  useEffect(() => {
    const map = mapRef.current;
    if (!map || !mapReady) return;
    const isHeat = renderer === "heatmap";
    map.setLayoutProperty(HEAT_ID, "visibility", isHeat ? "visible" : "none");
    map.setLayoutProperty(FILL_ID, "visibility", isHeat ? "none" : "visible");
    map.setLayoutProperty(LINE_ID, "visibility", isHeat ? "none" : "visible");
    map.setLayoutProperty(PT_ID, "visibility", isHeat ? "none" : "visible");
  }, [renderer, mapReady]);

  useEffect(() => {
    const map = mapRef.current;
    if (!map || !mapReady) return;
    const src = map.getSource(SEL_SRC_ID) as maplibregl.GeoJSONSource | undefined;
    if (!src) return;
    if (selectedRowIndex === null || selectedRowIndex === undefined) {
      src.setData({ type: "FeatureCollection", features: [] });
      return;
    }
    const feat = geojson.features.find((f) => f.properties?.__wb_row === selectedRowIndex);
    src.setData({ type: "FeatureCollection", features: feat ? [feat] : [] });
  }, [selectedRowIndex, geojson, mapReady]);

  useEffect(() => {
    const map = mapRef.current;
    if (!map || !mapReady) return;
    const src = map.getSource(MEAS_SRC_ID) as maplibregl.GeoJSONSource | undefined;
    if (!src) return;
    const feats: GeoJSON.Feature[] = [];
    for (const p of measurePoints) {
      feats.push({ type: "Feature", properties: {}, geometry: { type: "Point", coordinates: [p.x, p.y] } });
    }
    if (toolMode === "area" && measurePoints.length >= 3) {
      const ring = measurePoints.map((p) => [p.x, p.y]);
      ring.push([measurePoints[0]!.x, measurePoints[0]!.y]);
      feats.push({ type: "Feature", properties: {}, geometry: { type: "Polygon", coordinates: [ring] } });
    } else if (measurePoints.length >= 2) {
      feats.push({
        type: "Feature",
        properties: {},
        geometry: { type: "LineString", coordinates: measurePoints.map((p) => [p.x, p.y]) },
      });
    }
    src.setData({ type: "FeatureCollection", features: feats });
  }, [measurePoints, toolMode, mapReady]);

  return (
    <MapLibreCanvas
      basemap={basemap}
      onMapReady={handleMapReady}
      onUnsupported={onUnsupported}
      style={{ width: "100%", height: "100%", position: "absolute", inset: 0 }}
    />
  );
}
