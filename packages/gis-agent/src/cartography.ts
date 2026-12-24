/**
 * #6 Cartography & High-Res Map Export spec builder aligned with
 * `crates/map-export/src/spec.rs` (`PrintJobSpec`) and
 * `crates/gis-agent/src/cartography.rs`.
 */

import type { SpatialManifest } from "./harness.js";

export type ClassificationMethod = "single_symbol" | "quantile" | "equal_interval" | "unique_values";
export type BasemapPreset = "osm_light" | "carto_dark" | "satellite_hybrid" | "none";

export interface AutoStyleSpec {
  handleId: string;
  method: ClassificationMethod;
  fieldName?: string;
  palette: string[];
  fillOpacity: number;
  strokeColor: string;
  strokeWidth: number;
  legendTitle: string;
}

export interface PrintJobSpecPayload {
  version: 1;
  title: string;
  subtitle: string;
  extent: {
    mode: "bbox";
    crs: "EPSG:4326" | "EPSG:3857";
    bbox: [number, number, number, number];
  };
  page: {
    preset: "A4" | "A3";
    orientation: "landscape" | "portrait";
    dpi: number;
  };
  output: {
    format: "png" | "pdf" | "svg";
    path: string;
  };
  basemap: {
    enabled: boolean;
    urlTemplate?: string;
    opacity: number;
  };
  layers: Array<{
    id: string;
    name: string;
    visible: boolean;
    style: {
      method: ClassificationMethod;
      fieldName?: string;
      palette: string[];
      fillColor: string;
      fillOpacity: number;
      strokeColor: string;
      strokeWidth: number;
    };
  }>;
  layout: {
    showTitle: boolean;
    showLegend: boolean;
    showScaleBar: boolean;
    showNorthArrow: boolean;
  };
}

const BASEMAP_URLS: Record<BasemapPreset, string | undefined> = {
  osm_light: "https://tile.openstreetmap.org/{z}/{x}/{y}.png",
  carto_dark: "https://a.basemaps.cartocdn.com/dark_all/{z}/{x}/{y}.png",
  satellite_hybrid: "https://server.arcgisonline.com/ArcGIS/rest/services/World_Imagery/MapServer/tile/{z}/{y}/{x}",
  none: undefined,
};

export function paletteForRamp(ramp: string): string[] {
  switch (ramp.trim().toLowerCase()) {
    case "blues": return ["#eff3ff", "#bdd7e7", "#6baed6", "#3182bd", "#08519c"];
    case "ylorrd":
    case "heat": return ["#ffffb2", "#fecc5c", "#fd8d3c", "#f03b20", "#bd0026"];
    case "rdylgn":
    case "suitability": return ["#d7191c", "#fdae61", "#ffffbf", "#a6d96a", "#1a9641"];
    default: return ["#440154", "#3b528b", "#21918c", "#5ec962", "#fde725"];
  }
}

export function buildAutoStyle(
  manifest: SpatialManifest,
  fieldName?: string,
  ramp = "viridis",
): AutoStyleSpec {
  const chosenField =
    fieldName?.trim() ||
    manifest.fields.find((f) => /int|real|float|double|num/i.test(f.dataType))?.name;
  const method: ClassificationMethod = chosenField ? "quantile" : "single_symbol";
  const geomUpper = (manifest.geometryType ?? "POLYGON").toUpperCase();
  const fillOpacity = geomUpper.includes("LINE") ? 0 : geomUpper.includes("POINT") ? 0.85 : 0.62;
  const strokeWidth = geomUpper.includes("LINE") ? 2.2 : geomUpper.includes("POINT") ? 1.2 : 1.0;

  return {
    handleId: manifest.handleId,
    method,
    ...(chosenField ? { fieldName: chosenField } : {}),
    palette: paletteForRamp(ramp),
    fillOpacity,
    strokeColor: "#1f2937",
    strokeWidth,
    legendTitle: chosenField ?? manifest.displayName,
  };
}

export function buildPrintJobSpec(options: {
  title: string;
  subtitle?: string;
  bbox: [number, number, number, number];
  extentCrs?: string;
  styles: AutoStyleSpec[];
  dpi?: number;
  format?: "png" | "pdf" | "svg";
  basemap?: BasemapPreset;
  outputPath: string;
}): PrintJobSpecPayload {
  const dpi = Math.min(600, Math.max(72, Math.round(options.dpi ?? 300)));
  const basemap = options.basemap ?? "osm_light";
  return {
    version: 1,
    title: options.title,
    subtitle: options.subtitle ?? "",
    extent: {
      mode: "bbox",
      crs: options.extentCrs?.includes("3857") ? "EPSG:3857" : "EPSG:4326",
      bbox: options.bbox,
    },
    page: {
      preset: "A4",
      orientation: "landscape",
      dpi,
    },
    output: {
      format: options.format ?? "png",
      path: options.outputPath,
    },
    basemap: {
      enabled: basemap !== "none",
      ...(BASEMAP_URLS[basemap] ? { urlTemplate: BASEMAP_URLS[basemap] } : {}),
      opacity: 0.9,
    },
    layers: options.styles.map((s) => ({
      id: s.handleId,
      name: s.legendTitle,
      visible: true,
      style: {
        method: s.method,
        ...(s.fieldName ? { fieldName: s.fieldName } : {}),
        palette: s.palette,
        fillColor: s.palette[s.palette.length - 1] ?? "#2563eb",
        fillOpacity: s.fillOpacity,
        strokeColor: s.strokeColor,
        strokeWidth: s.strokeWidth,
      },
    })),
    layout: {
      showTitle: options.title.trim().length > 0,
      showLegend: true,
      showScaleBar: true,
      showNorthArrow: true,
    },
  };
}
