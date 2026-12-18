import { GdalService, type GdalOperationOptions, type GisDatasetInfo, type GisRasterInfo } from "../index.js";
export type RasterTerrainMode = "slope" | "aspect" | "hillshade" | "TRI" | "TPI" | "roughness";
export type RasterResampleMethod = "nearest" | "bilinear" | "cubic" | "cubicspline" | "lanczos" | "average" | "mode" | "max" | "min" | "med" | "q1" | "q3";
export type RasterInterpolationAlgorithm = "invdist" | "linear" | "nearest" | "average";
export type ZonalStatistic = "count" | "min" | "max" | "sum" | "mean" | "stddev";
export interface RasterTerrainOptions extends GdalOperationOptions {
    mode: RasterTerrainMode;
    band?: number;
    scale?: number;
    percent?: boolean;
    azimuth?: number;
    altitude?: number;
    verticalExaggeration?: number;
    combined?: boolean;
    multidirectional?: boolean;
    computeEdges?: boolean;
    zeroForFlat?: boolean;
    slopeAlgorithm?: "Horn" | "ZevenbergenThorne";
}
export interface RasterContourOptions extends GdalOperationOptions {
    interval?: number;
    base?: number;
    levels?: number[];
    band?: number;
    attributeName?: string;
    layerName?: string;
    threeD?: boolean;
    polygonize?: boolean;
}
export interface VectorToRasterOptions extends GdalOperationOptions {
    sourceLayer?: string;
    templateRasterPath?: string;
    cellSizeMeters?: number;
    valueField?: string;
    burnValue?: number;
    allTouched?: boolean;
    outputType?: "Byte" | "Int16" | "UInt16" | "Int32" | "UInt32" | "Float32" | "Float64";
    nodataValue?: number;
    targetCrs?: string;
}
export interface RasterResampleOptions extends GdalOperationOptions {
    width?: number;
    height?: number;
    xRes?: number;
    yRes?: number;
    resampling?: RasterResampleMethod;
}
export interface RasterMosaicOptions extends GdalOperationOptions {
    targetCrs?: string;
    resampling?: RasterResampleMethod;
}
export interface RasterReclassRule {
    value?: number;
    min?: number;
    max?: number;
    newValue: number;
}
export interface RasterReclassifyOptions extends GdalOperationOptions {
    band?: number;
    rules: RasterReclassRule[];
    nodataValue?: number;
    unmatchedValue?: number;
    outputType?: "Float32" | "Float64";
}
export interface RasterPolygonizeOptions extends GdalOperationOptions {
    band?: number;
    valueField?: string;
    layerName?: string;
    connectivity?: 4 | 8;
    minPixels?: number;
}
export interface RasterRasterizeResult {
    info: GisRasterInfo;
    warnings: string[];
}
export interface RasterExtractValuesOptions extends GdalOperationOptions {
    sourceLayer?: string;
    band?: number;
    fieldName?: string;
    layerName?: string;
}
export interface RasterExtractValuesResult {
    info: GisDatasetInfo;
    fieldName: string;
    totalFeatures: number;
    extractedFeatures: number;
    nodataFeatures: number;
    outsideFeatures: number;
    warnings: string[];
}
export interface RasterZonalStatisticsOptions extends GdalOperationOptions {
    zoneLayer?: string;
    zoneField: string;
    band?: number;
    stats?: ZonalStatistic[];
    allTouched?: boolean;
    maxRows?: number;
}
export interface RasterZonalStatisticsResult {
    zoneField: string;
    stats: ZonalStatistic[];
    rows: Array<Record<string, number>>;
    zoneCount: number;
    pixelCount: number;
    warnings: string[];
}
export interface RasterInterpolationOptions extends GdalOperationOptions {
    sourceLayer?: string;
    zField: string;
    algorithm: RasterInterpolationAlgorithm;
    templateRasterPath?: string;
    cellSizeMeters?: number;
    power?: number;
    smoothing?: number;
    radius?: number;
    minPoints?: number;
    maxPoints?: number;
}
export declare class RasterAnalysisService {
    private readonly gdal;
    constructor(gdal: GdalService);
    private readBandRaw;
    private writeBandRaw;
    private reprojectVectorForRaster;
    terrainDerivative(inputPath: string, outputPath: string, options: RasterTerrainOptions): Promise<GisRasterInfo>;
    contour(inputPath: string, outputPath: string, options?: RasterContourOptions): Promise<GisDatasetInfo>;
    vectorToRaster(vectorPath: string, outputPath: string, options?: VectorToRasterOptions): Promise<RasterRasterizeResult>;
    resample(inputPath: string, outputPath: string, options?: RasterResampleOptions): Promise<GisRasterInfo>;
    mosaic(inputPaths: string[], outputPath: string, options?: RasterMosaicOptions): Promise<GisRasterInfo>;
    reclassify(inputPath: string, outputPath: string, options: RasterReclassifyOptions): Promise<GisRasterInfo>;
    rasterToPolygon(inputPath: string, outputPath: string, options?: RasterPolygonizeOptions): Promise<GisDatasetInfo>;
    extractValues(rasterPath: string, pointPath: string, outputPath: string, options?: RasterExtractValuesOptions): Promise<RasterExtractValuesResult>;
    zonalStatistics(rasterPath: string, zonePath: string, options: RasterZonalStatisticsOptions): Promise<RasterZonalStatisticsResult>;
    interpolate(pointPath: string, outputPath: string, options: RasterInterpolationOptions): Promise<GisRasterInfo>;
}
//# sourceMappingURL=raster.d.ts.map