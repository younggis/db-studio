import type { GeoJSONGeometry } from "./index.js";
export interface MvtDecodedFeature {
    id?: number | string;
    layer: string;
    extent: number;
    geometry: GeoJSONGeometry;
    properties: Record<string, string | number | boolean>;
}
export interface MvtDecodedLayer {
    name: string;
    version: number;
    extent: number;
    features: MvtDecodedFeature[];
}
export interface MvtDecodedTile {
    layers: MvtDecodedLayer[];
    featureCount: number;
}
export interface MvtPreviewValue {
    __dbStudioMvtPreview: true;
    base64: string;
    byteLength: number;
    layerCount: number;
    featureCount: number;
    layers: string[];
    summary: string;
}
export declare function isMvtPreviewValue(value: unknown): value is MvtPreviewValue;
export declare function extractMvtBytes(value: unknown): Uint8Array | undefined;
export declare function bytesToBase64(bytes: Uint8Array): string;
export declare function base64ToBytes(base64: string): Uint8Array | undefined;
/**
 * Decode an uncompressed Mapbox Vector Tile (MVT v2.1) from Uint8Array,
 * serialized Node Buffer, hex string, or MvtPreviewValue.
 * Returns undefined if the payload is not a valid MVT tile.
 */
export declare function parseMvtTile(value: unknown): MvtDecodedTile | undefined;
export declare function createMvtPreviewValue(bytes: Uint8Array): MvtPreviewValue | undefined;
/**
 * Project a tile-local MVT coordinate (0..extent, Y-down) into Web Mercator
 * (EPSG:3857) meters given Google XYZ tile coordinates (z, tileX, tileY).
 */
export declare function mvtCoordToMercator(x: number, y: number, extent: number, z: number, tileX: number, tileY: number): [number, number];
/**
 * Transform an MVT feature geometry either into Web Mercator EPSG:3857 (when z/x/y
 * or an explicit EPSG:3857 envelope is provided) or into Y-up tile-local coordinates
 * (0..extent) for standalone preview.
 */
export declare function projectMvtGeometry(geometry: GeoJSONGeometry, extent: number, zxy?: {
    z: number;
    x: number;
    y: number;
}, envelope3857?: [number, number, number, number]): GeoJSONGeometry;
/**
 * Extract an EPSG:3857 bounding box from `ST_MakeEnvelope(xmin, ymin, xmax, ymax, srid)`
 * in SQL text. Prefers explicit 3857/900913/3785 envelopes (common in `ST_AsMVTGeom`
 * `bounds` CTEs) and falls back to 4326/4490 envelopes converted to Web Mercator.
 */
export declare function extractMercatorEnvelopeFromSql(sql?: string): [number, number, number, number] | undefined;
/** Infer standard Google XYZ tile `(z, x, y)` from a Web Mercator EPSG:3857 envelope when aligned. */
export declare function mercatorEnvelopeToZxy(envelope: [number, number, number, number]): {
    z: number;
    x: number;
    y: number;
} | undefined;
/** Extract constant ST_TileEnvelope(z, x, y) or aligned ST_MakeEnvelope(..., 3857/4326) tile coordinates from SQL text. */
export declare function extractTileZxyFromSql(sql?: string): {
    z: number;
    x: number;
    y: number;
} | undefined;
//# sourceMappingURL=mvt.d.ts.map