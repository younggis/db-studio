/**
 * #6 Cartography & High-Res Map Export spec builder aligned with
 * `crates/map-export/src/spec.rs` (`PrintJobSpec`) and
 * `crates/gis-agent/src/cartography.rs`.
 */
import type { SpatialManifest } from "./harness.js";
export interface RenderableGeoJsonLayer {
    handleId: string;
    features: Array<{
        properties?: Record<string, unknown> | null;
        geometry?: {
            type?: string;
            coordinates?: unknown;
            geometries?: unknown[];
        } | null;
    }>;
}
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
export declare function paletteForRamp(ramp: string): string[];
export declare function buildAutoStyle(manifest: SpatialManifest, fieldName?: string, ramp?: string): AutoStyleSpec;
export declare function buildPrintJobSpec(options: {
    title: string;
    subtitle?: string;
    bbox: [number, number, number, number];
    extentCrs?: string;
    styles: AutoStyleSpec[];
    dpi?: number;
    format?: "png" | "pdf" | "svg";
    basemap?: BasemapPreset;
    outputPath: string;
}): PrintJobSpecPayload;
/**
 * Pure-Node RGBA PNG rasterizer for Web/Standalone thematic map preview & export.
 * Zero external native dependencies (uses Node built-in `zlib`).
 */
export declare function renderThematicMapPng(spec: PrintJobSpecPayload, layers: RenderableGeoJsonLayer[]): Buffer;
export declare function renderThematicMapSvg(spec: PrintJobSpecPayload, layers: RenderableGeoJsonLayer[]): string;
//# sourceMappingURL=cartography.d.ts.map