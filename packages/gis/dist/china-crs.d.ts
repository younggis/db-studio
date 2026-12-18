export type ChinaCrsKind = "WGS84" | "GCJ02" | "BD09";
export type ChinaCustomCrsKind = "GCJ02" | "BD09";
export interface ChinaCrsTransformPlan {
    fromKind: ChinaCrsKind;
    toKind: ChinaCrsKind;
    /** True when the coordinate values themselves must be mathematically shifted (fromKind !== toKind). */
    needsCoordinateShift: boolean;
    /** True when the source dataset has a non-WGS84 projected/geographic CRS that GDAL should reproject to EPSG:4326 before shifting. */
    preReprojectToWgs84: boolean;
    /** Optional explicit non-China source CRS to pass to GDAL during pre-staging (e.g. EPSG:3857). */
    preStageSourceCrs?: string;
    /** Optional final target CRS for GDAL after shifting (e.g. EPSG:3857 or EPSG:4490); defaults to EPSG:4326. */
    postStageTargetCrs: string;
    /** Human-readable summary of the conversion. */
    summary: string;
}
export declare function parseChinaCustomCrs(crs?: string | null): ChinaCustomCrsKind | null;
export declare function isWgs84LikeCrs(crs?: string | null): boolean;
export declare function planChinaCrsTransform(sourceCrs?: string, targetCrs?: string, detectedSourceCrs?: string | null): ChinaCrsTransformPlan | null;
export declare function isOutOfChina(lng: number, lat: number): boolean;
export declare function wgs84ToGcj02(lng: number, lat: number): [number, number];
/** High-precision iterative inverse of GCJ-02 -> WGS-84 (sub-millimeter accuracy). */
export declare function gcj02ToWgs84(lng: number, lat: number): [number, number];
export declare function gcj02ToBd09(lng: number, lat: number): [number, number];
export declare function bd09ToGcj02(lng: number, lat: number): [number, number];
export declare function wgs84ToBd09(lng: number, lat: number): [number, number];
export declare function bd09ToWgs84(lng: number, lat: number): [number, number];
export declare function transformChinaCoordinate(lng: number, lat: number, from: ChinaCrsKind, to: ChinaCrsKind): [number, number];
/**
 * Recursively transforms any GeoJSON Geometry (Point, MultiPoint, LineString,
 * MultiLineString, Polygon with holes, MultiPolygon, GeometryCollection) while
 * preserving Z/M coordinates and leaving null/empty geometries untouched.
 */
export declare function transformGeoJsonGeometry(geometry: unknown, from: ChinaCrsKind, to: ChinaCrsKind): unknown;
export declare function transformGeoJsonFeature(feature: unknown, from: ChinaCrsKind, to: ChinaCrsKind): unknown;
/**
 * Stream-transforms a GeoJSONSeq (.geojsonl) file line-by-line with O(1) memory,
 * supporting arbitrarily large datasets and AbortSignal cancellation.
 */
export declare function transformGeoJsonSeqFile(inputPath: string, outputPath: string, from: ChinaCrsKind, to: ChinaCrsKind, signal?: AbortSignal): Promise<void>;
//# sourceMappingURL=china-crs.d.ts.map