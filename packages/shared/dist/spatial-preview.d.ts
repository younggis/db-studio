import type { GeoJSONGeometry } from "./index.js";
export interface SpatialPreviewValue {
    readonly __dbStudioSpatialPreview: true;
    geometryType: string;
    geometry: GeoJSONGeometry;
    srid?: number | null;
    sourceFormat: "wkb" | "wkt" | "geojson";
    wktExcerpt: string;
    originalLength: number;
    truncated: boolean;
}
export interface ParsedSpatialGeometry {
    geometry: GeoJSONGeometry;
    srid?: number | null;
    truncated: boolean;
    sourceFormat: "wkb" | "wkt" | "geojson";
}
export declare function isSpatialPreviewValue(value: unknown): value is SpatialPreviewValue;
export declare function looksLikeWkt(value: unknown): value is string;
/** Browser- and Node-safe OGC WKB / PostGIS EWKB parser with hard vertex budget. */
export declare function parseWkbDataView(value: unknown, options?: {
    maxVertices?: number;
}): ParsedSpatialGeometry | undefined;
/** Linear-time OGC WKT / PostGIS EWKT parser with optional vertex downsampling. */
export declare function parseWktGeometry(value: unknown, options?: {
    maxVertices?: number;
}): ParsedSpatialGeometry | undefined;
export declare function createSpatialPreviewValue(value: unknown, maxVertices?: number): SpatialPreviewValue | undefined;
//# sourceMappingURL=spatial-preview.d.ts.map