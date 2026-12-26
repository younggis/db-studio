import { useEffect, useRef, useState } from "react";
import maplibregl, { type Map as MapLibreMap } from "maplibre-gl";
import "maplibre-gl/dist/maplibre-gl.css";
import type { BasemapLayerConfig } from "../basemap-store";
import { basemapToTileUrls, buildEmptyMapStyle } from "./maplibre-helpers";

const BASEMAP_SOURCE_ID = "__wb_basemap_src__";
const BASEMAP_LAYER_ID = "__wb_basemap_layer__";

export interface MapLibreCanvasProps {
  basemap?: BasemapLayerConfig | null;
  className?: string;
  style?: React.CSSProperties;
  initialCenter?: [number, number];
  initialZoom?: number;
  interactive?: boolean;
  onMapReady?: (map: MapLibreMap) => void;
  onUnsupported?: () => void;
  children?: React.ReactNode;
}

/**
 * Shared WebGL-accelerated MapLibre GL canvas used across all Web edition
 * map views (vector preview, import preview, spatial result, AI preview,
 * MongoDB map, and hybrid editor underlay).
 */
export function MapLibreCanvas({
  basemap,
  className,
  style,
  initialCenter = [116.4, 39.9],
  initialZoom = 4,
  interactive = true,
  onMapReady,
  onUnsupported,
  children,
}: MapLibreCanvasProps) {
  const containerRef = useRef<HTMLDivElement | null>(null);
  const mapRef = useRef<MapLibreMap | null>(null);
  const readyRef = useRef(false);
  const [webglError, setWebglError] = useState<string | null>(null);

  useEffect(() => {
    const el = containerRef.current;
    if (!el) return;

    let map: MapLibreMap;
    try {
      map = new maplibregl.Map({
        container: el,
        style: buildEmptyMapStyle(),
        center: initialCenter,
        zoom: initialZoom,
        interactive,
        attributionControl: false,
        dragRotate: false,
        pitchWithRotate: false,
        preserveDrawingBuffer: false,
      });
    } catch (err) {
      const msg = err instanceof Error ? err.message : "WebGL 不可用";
      setWebglError(msg);
      onUnsupported?.();
      return;
    }

    mapRef.current = map;

    const handleLoad = () => {
      readyRef.current = true;
      onMapReady?.(map);
    };

    map.once("load", handleLoad);

    const resizeObserver = typeof ResizeObserver !== "undefined"
      ? new ResizeObserver(() => {
          map.resize();
        })
      : null;
    resizeObserver?.observe(el);

    // Prevent wheel events inside the WebGL map from scrolling parent page containers.
    const onWheel = (e: WheelEvent) => {
      if (interactive) {
        e.stopPropagation();
      }
    };
    el.addEventListener("wheel", onWheel, { passive: false });

    return () => {
      el.removeEventListener("wheel", onWheel);
      resizeObserver?.disconnect();
      readyRef.current = false;
      mapRef.current = null;
      map.remove();
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // Dynamically sync XYZ basemap without destroying user layers or view state.
  useEffect(() => {
    const map = mapRef.current;
    if (!map) return;

    const applyBasemap = () => {
      if (map.getLayer(BASEMAP_LAYER_ID)) {
        map.removeLayer(BASEMAP_LAYER_ID);
      }
      if (map.getSource(BASEMAP_SOURCE_ID)) {
        map.removeSource(BASEMAP_SOURCE_ID);
      }
      if (!basemap || !basemap.urlTemplate.trim()) return;
      const tiles = basemapToTileUrls(basemap);
      if (tiles.length === 0) return;

      map.addSource(BASEMAP_SOURCE_ID, {
        type: "raster",
        tiles,
        tileSize: 256,
        minzoom: basemap.minZoom ?? 0,
        maxzoom: basemap.maxZoom ?? 19,
      });

      const layers = map.getStyle()?.layers ?? [];
      const firstNonBgLayer = layers.find((l) => l.id !== "__wb_bg__")?.id;
      map.addLayer(
        {
          id: BASEMAP_LAYER_ID,
          type: "raster",
          source: BASEMAP_SOURCE_ID,
          paint: {
            "raster-opacity": basemap.opacity ?? 1,
          },
        },
        firstNonBgLayer,
      );
    };

    if (readyRef.current && map.isStyleLoaded()) {
      applyBasemap();
    } else {
      map.once("load", applyBasemap);
    }
  }, [basemap?.id, basemap?.urlTemplate, basemap?.subdomains, basemap?.minZoom, basemap?.maxZoom, basemap?.opacity]);

  if (webglError) {
    return (
      <div
        className={className}
        style={{
          ...style,
          display: "grid",
          placeItems: "center",
          fontSize: 12,
          color: "#64748b",
          background: "#f1f5f9",
        }}
      >
        WebGL 地图初始化失败：{webglError}
      </div>
    );
  }

  return (
    <div
      className={className}
      style={{ position: "relative", width: "100%", height: "100%", ...style }}
    >
      <div ref={containerRef} style={{ position: "absolute", inset: 0 }} />
      {children}
    </div>
  );
}
