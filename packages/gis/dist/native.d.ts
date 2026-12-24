export type GisEngineMode = "auto" | "rust" | "cli";
export interface GisNativeEngineInfo {
    name: string;
    version: string;
    rustEdition: string;
    rayonThreads: number;
    platform: string;
    arch: string;
}
export interface GisNativeAddon {
    engineInfoJson(): string;
    transformChinaCoordinateJson?(requestJson: string): string;
    transformGeoJsonSeqFileAsync?(requestJson: string): Promise<string>;
    findInvalidDbfUtf8Json?(requestJson: string): string;
    scanTextUtf8Json?(requestJson: string): string;
    gdalInspectAsync?(requestJson: string): Promise<string>;
    gdalScanDimensionsAsync?(requestJson: string): Promise<string>;
    gdalPreviewAttributesAsync?(requestJson: string): Promise<string>;
    gdalInspectRasterAsync?(requestJson: string): Promise<string>;
    gdalConvertVectorAsync?(requestJson: string): Promise<string>;
    gdalChinaCrsDirectShiftAsync?(requestJson: string): Promise<string>;
    gdalRasterReclassifyAsync?(requestJson: string): Promise<string>;
    gdalRasterExtractPointsAsync?(requestJson: string): Promise<string>;
    geosSingleLayerOpAsync?(requestJson: string): Promise<string>;
    geosSpatialFilterAsync?(requestJson: string): Promise<string>;
    batchWkbToGeoJsonAsync?(requestJson: string): Promise<string>;
    exportRowsToFileAsync?(requestJson: string): Promise<string>;
    snapPointJson?(requestJson: string): string;
    solveGeorefJson?(requestJson: string): string;
    applyGeorefPointJson?(requestJson: string): string;
    validateEditGeometryJson?(requestJson: string): string;
}
export interface GisNativeStatus {
    mode: GisEngineMode;
    loaded: boolean;
    addonPath: string | null;
    engineInfo: GisNativeEngineInfo | null;
    loadError: string | null;
}
export declare function resolveGisEngineMode(env?: NodeJS.ProcessEnv): GisEngineMode;
export declare function resetGisNativeCache(): void;
export declare function loadGisNativeAddon(env?: NodeJS.ProcessEnv): GisNativeAddon | null;
export declare function getGisNativeStatus(env?: NodeJS.ProcessEnv): GisNativeStatus;
/**
 * Resolves the GDAL bin directory containing `gdal312.dll` / `libgdal.so` for
 * the given process env. Returns `null` if the env points to a mock CLI stub
 * without a real shared library, allowing transparent CLI fallback in tests.
 */
export declare function resolveNativeGdalBin(env?: NodeJS.ProcessEnv): string | null;
export declare function pickGdalEnvMap(env: NodeJS.ProcessEnv): Record<string, string>;
//# sourceMappingURL=native.d.ts.map