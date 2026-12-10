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
 * is provided) or into Y-up tile-local coordinates (0..extent) for standalone preview.
 */
export declare function projectMvtGeometry(geometry: GeoJSONGeometry, extent: number, zxy?: {
    z: number;
    x: number;
    y: number;
}): GeoJSONGeometry;
/** Extract constant ST_TileEnvelope(z, x, y) coordinates from SQL text if present. */
export declare function extractTileZxyFromSql(sql?: string): {
    z: number;
    x: number;
    y: number;
} | undefined;
//# sourceMappingURL=mvt.d.ts.map