import { type EditGeometryType, type GeoJsonGeometry, type GeorefSolution, type GeorefTransformMode, type GeometryValidationResult, type GroundControlPoint, type SnapConfig, type SnapExcludeVertex, type SnapResult } from "./edit-kernel.js";
export declare function snapPointWithNativeFallback(input: {
    cursor: [number, number];
    scale?: number;
    config?: SnapConfig;
    geometries: ReadonlyArray<GeoJsonGeometry | Record<string, unknown> | null | undefined>;
    excludeVertex?: SnapExcludeVertex | null;
}, env?: NodeJS.ProcessEnv): SnapResult;
export declare function solveGeorefWithNativeFallback(gcps: ReadonlyArray<GroundControlPoint>, mode?: GeorefTransformMode, imageWidth?: number, imageHeight?: number, env?: NodeJS.ProcessEnv): GeorefSolution;
export declare function applyGeorefPointWithNativeFallback(solution: GeorefSolution, direction: "pixelToMap" | "mapToPixel", x: number, y: number, env?: NodeJS.ProcessEnv): [number, number];
export declare function validateEditGeometryWithNativeFallback(input: {
    geometry: GeoJsonGeometry | Record<string, unknown>;
    expectedType?: EditGeometryType;
    useGeos?: boolean;
    makeValid?: boolean;
    gdalBin?: string;
}, env?: NodeJS.ProcessEnv): GeometryValidationResult;
//# sourceMappingURL=edit-kernel-native.d.ts.map