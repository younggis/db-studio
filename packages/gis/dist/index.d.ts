import { type EncodingDetectionResult, type EncodingIssue } from "./encoding.js";
import { type GdalSpatialCapabilities } from "./runtime.js";
import { type GdalStructuredLog } from "./logging.js";
export type { ChinaCrsKind, ChinaCustomCrsKind, ChinaCrsTransformPlan } from "./china-crs.js";
export { bd09ToGcj02, bd09ToWgs84, gcj02ToBd09, gcj02ToWgs84, parseChinaCustomCrs, planChinaCrsTransform, transformChinaCoordinate, transformGeoJsonFeature, transformGeoJsonGeometry, transformGeoJsonSeqFile, wgs84ToBd09, wgs84ToGcj02, } from "./china-crs.js";
export type { EncodingDetectionResult, EncodingIssue, EncodingRepairSummary, EncodingSource, MojibakeFinding, MojibakeRepairSample, MojibakeStatus, } from "./encoding.js";
export { detectGisEncoding, findInvalidDbfUtf8Field, GisEncodingBlockedError, type InvalidDbfUtf8Field, } from "./encoding.js";
export { gisPreviewFeatureLimit, gisPreviewSimplifyTolerance } from "./preview.js";
export { formatGdalCommand, sanitizeGdalArgs, sanitizeGdalLogText, type GdalLogLevel, type GdalStructuredLog, } from "./logging.js";
export { clearGdalCapabilityCache, probeGdalSpatialCapabilities, resolveGdalRuntimeEnvironment, type GdalSpatialCapabilities, } from "./runtime.js";
import { getGisNativeStatus, loadGisNativeAddon, resetGisNativeCache, resolveGisEngineMode, type GisEngineMode, type GisNativeAddon, type GisNativeEngineInfo, type GisNativeStatus } from "./native.js";
export { getGisNativeStatus, loadGisNativeAddon, resetGisNativeCache, resolveGisEngineMode, type GisEngineMode, type GisNativeAddon, type GisNativeEngineInfo, type GisNativeStatus, };
export * from "./analysis/index.js";
export * from "./edit-kernel.js";
export * from "./edit-kernel-native.js";
export interface GisFieldInfo {
    name: string;
    type: string;
    subType?: string;
    width?: number;
    precision?: number;
    nullable?: boolean;
}
export type GisFieldTargetType = "string" | "integer" | "integer64" | "real" | "date" | "time" | "datetime";
export interface GisFieldMapping {
    source: string;
    target: string;
    targetType?: GisFieldTargetType;
    /** Optional positive integer string length when mapping a string field. Omit for unconstrained VARCHAR/TEXT. */
    targetWidth?: number;
    /** When false, omit this attribute from the projected import/export output. Defaults to true. */
    include?: boolean;
}
export interface GisSpatialExtent {
    minX: number;
    minY: number;
    maxX: number;
    maxY: number;
}
export interface GisLayerInfo {
    name: string;
    fidColumnName?: string | null;
    geometryType: string | null;
    geometryFields?: Array<{
        name: string | null;
        type: string | null;
    }>;
    crs: string | null;
    featureCount: number | null;
    extent: {
        minX: number;
        minY: number;
        maxX: number;
        maxY: number;
    } | null;
    fields: GisFieldInfo[];
    /** True if any geometry in this layer contains Z (elevation) coordinates */
    hasZ?: boolean;
    /** True if any geometry in this layer contains M (measure) coordinates */
    hasM?: boolean;
    /** Coordinate dimension: 2=XY, 3=XYZ or XYM, 4=XYZM */
    coordinateDimension?: 2 | 3 | 4;
    /** Normalised base geometry type without dimension suffix (e.g. "Polygon" from "3D Polygon") */
    baseGeometryType?: string | null;
}
export interface GisDatasetInfo {
    path: string;
    format: string;
    driver: string;
    layers: GisLayerInfo[];
    encoding: EncodingDetectionResult;
    warnings?: string[];
    operationReport?: GisOperationReport;
}
export interface GisAttributePreview {
    layer: string;
    fields: GisFieldInfo[];
    rows: Array<Record<string, unknown>>;
    features: Array<{
        geometry: unknown;
    }>;
    featureCount: number | null;
    encoding: EncodingDetectionResult;
    requiresUserChoice: boolean;
    /** Structured garbled-text issue for the selected layer; set together with requiresUserChoice. */
    encodingIssue?: EncodingIssue;
    warnings: string[];
    /** True when line/polygon geometry was simplified for the preview map only. */
    geometrySimplified?: boolean;
}
export interface GisRasterBandInfo {
    band: number;
    type: string | null;
    colorInterpretation: string | null;
    noDataValue?: number | null;
}
export interface GisRasterInfo {
    path: string;
    driver: string;
    format: string;
    width: number;
    height: number;
    bandCount: number;
    bands: GisRasterBandInfo[];
    crs: string | null;
    extent: GisSpatialExtent | null;
    pixelSize: [number, number] | null;
    warnings?: string[];
}
export interface GisRasterPreviewResult {
    dataUrl: string;
    format: "png";
    source: GisRasterInfo;
}
export declare const GIS_RASTER_EXTENSIONS: readonly [".tif", ".tiff", ".img", ".dem", ".asc", ".vrt", ".bil", ".hgt", ".nc", ".jp2", ".png", ".jpg", ".jpeg"];
export declare function isRasterFilePath(filePath: string): boolean;
export interface GisGeometryIssue {
    reason: string;
    locations: Array<{
        x: number;
        y: number;
    }>;
}
export interface GisGeometryValidationReport {
    layer: string;
    featureCount: number | null;
    geometryCounts: Array<{
        field: string | null;
        featureCount: number;
        nullGeometryCount: number;
        emptyGeometryCount: number;
    }>;
    issueCount: number;
    issues: GisGeometryIssue[];
    issuesTruncated: boolean;
    warnings: string[];
}
export interface GisOperationReport {
    operation: "convert" | "import" | "export";
    status: "completed" | "failed" | "cancelled";
    input: string;
    output: string;
    featureCount: number | null;
    successfulFeatures: number | null;
    failedFeatures: number | null;
    failedSamples: string[];
    warnings?: string[];
}
export interface GisInputOptions {
    sourceEncoding?: string;
    /** Character encoding used by entry names stored inside a ZIP archive. */
    zipFilenameEncoding?: string;
    /** Continue with irrecoverable/uncertain garbled text after explicit confirmation; warnings are still reported. */
    acceptGarbledText?: boolean;
}
export interface GdalOperationOptions {
    signal?: AbortSignal;
    onProgress?: OgrProgress;
}
export interface GisCrsOptions {
    sourceCrs?: string;
    targetCrs?: string;
    /** Explicit PROJ coordinate-operation pipeline, corresponding to ogr2ogr -ct. */
    coordinateOperation?: string;
}
export interface GisDriverCreationOption {
    name: string;
    value: string;
}
export interface GisOutputFormatOptions {
    /** Repeatable GDAL NAME=VALUE dataset creation options. */
    datasetCreationOptions?: string[];
    /** Repeatable GDAL NAME=VALUE layer creation options. */
    layerCreationOptions?: string[];
}
export declare function parseGisDriverCreationOptions(entries: string[]): GisDriverCreationOption[];
export interface GisConversionOptions extends GisCrsOptions, GisOutputFormatOptions, GisInputOptions {
    targetEncoding?: string;
    sourceLayer?: string;
    targetLayerName?: string;
    fieldMappings?: GisFieldMapping[];
    spatialFilter?: GisSpatialExtent;
    makeValid?: boolean;
    replaceIncompleteUtf8Tails?: boolean;
    /** Optional OGR attribute filter (-where), e.g. "1=0" for schema-only empty export. */
    where?: string;
    /** Optional OGR target geometry type override (-nlt), e.g. "POINT" / "POLYGON". */
    geometryType?: string;
}
export interface GisExportOptions extends GisCrsOptions, GisOutputFormatOptions {
    targetEncoding?: string;
    targetLayerName?: string;
    fieldMappings?: GisFieldMapping[];
    /** Select source features intersecting this rectangle in the source CRS. */
    spatialFilter?: GisSpatialExtent;
}
export declare function parseGisSpatialExtent(value: string): GisSpatialExtent;
export declare class GisOperationError extends Error {
    readonly report: GisOperationReport;
    constructor(message: string, report: GisOperationReport);
}
export interface GdalRuntimeStatus {
    available: boolean;
    version: string | null;
    ogrinfo: string | null;
    ogr2ogr: string | null;
    gdalinfo: string | null;
    /** SQLite/SpatiaLite/GEOS capability probe results. */
    spatial?: GdalSpatialCapabilities;
    spatialAnalysisMode?: "full" | "limited";
}
export interface GdalServiceOptions {
    /** Receives sanitized structured logs (command args, stderr lines, completion). */
    onLog?: (entry: GdalStructuredLog) => void;
}
export interface GdalPostgresConnection {
    connectionString?: string;
    host?: string;
    port?: number;
    database?: string;
    user?: string;
    password?: string;
    ssl?: boolean | {
        rejectUnauthorized?: boolean;
    };
}
export type OgrProgress = (percent: number) => void;
export declare class GdalService {
    private readonly env;
    private readonly onLog?;
    private readonly opaqueEncodingSourcePaths;
    constructor(env?: NodeJS.ProcessEnv, options?: GdalServiceOptions);
    private isOpaqueEncodingSource;
    private prepareEncodingInput;
    runtimeStatus(): GdalRuntimeStatus;
    /** Returns the probed SQLite/SpatiaLite/GEOS capabilities for this runtime. */
    spatialCapabilities(): GdalSpatialCapabilities;
    private emitLog;
    getRuntimeEnv(): NodeJS.ProcessEnv;
    inspect(filePath: string, options?: GisInputOptions): Promise<GisDatasetInfo>;
    inspectRaster(filePath: string): Promise<GisRasterInfo>;
    renderRasterPreview(filePath: string, options?: {
        maxSize?: number;
        signal?: AbortSignal;
    }): Promise<GisRasterPreviewResult>;
    translateRaster(inputPath: string, outputPath: string, options?: {
        signal?: AbortSignal;
    }): Promise<GisRasterInfo>;
    clipRaster(inputPath: string, maskPath: string | undefined, outputPath: string, options?: {
        maskLayer?: string;
        extent?: GisSpatialExtent;
        targetCrs?: string;
        signal?: AbortSignal;
    }): Promise<GisRasterInfo>;
    private readAttributeSample;
    private analyzeContainerEncodingLayers;
    private applyNonRewritableContainerEncoding;
    previewAttributes(filePath: string, options?: GisInputOptions & {
        sourceLayer?: string;
        limit?: number;
    }): Promise<GisAttributePreview>;
    checkGeometry(filePath: string, options?: GisInputOptions & {
        sourceLayer?: string;
        sampleLimit?: number;
    }): Promise<GisGeometryValidationReport>;
    inspectPostgresTable(table: string, connection: GdalPostgresConnection): Promise<GisLayerInfo>;
    private assertPostgresTableAbsent;
    private stageChinaCrsSource;
    convert(input: string, output: string, options?: GisConversionOptions, operationOptions?: GdalOperationOptions): Promise<GisDatasetInfo>;
    importToPostgres(input: string, table: string, connection: GdalPostgresConnection, options?: {
        mode?: "create" | "append" | "overwrite";
        sourceLayer?: string;
        sourceCrs?: string;
        targetCrs?: string;
        coordinateOperation?: string;
        fieldMappings?: GisFieldMapping[];
        sourceEncoding?: string;
        zipFilenameEncoding?: string;
        acceptGarbledText?: boolean;
        replaceIncompleteUtf8Tails?: boolean;
        spatialFilter?: GisSpatialExtent;
        makeValid?: boolean;
        geometryColumn?: string;
        createSpatialIndex?: boolean;
    }, operationOptions?: GdalOperationOptions): Promise<GisOperationReport>;
    private scanFeatureDimensions;
    exportFromPostgres(table: string, output: string, connection: GdalPostgresConnection, options?: GisExportOptions, operationOptions?: GdalOperationOptions): Promise<GisDatasetInfo>;
    importToSqlite(input: string, databasePath: string, table: string, storage: "spatialite" | "geopackage", options?: {
        mode?: "create" | "append" | "overwrite";
        sourceLayer?: string;
        sourceCrs?: string;
        targetCrs?: string;
        coordinateOperation?: string;
        fieldMappings?: GisFieldMapping[];
        sourceEncoding?: string;
        zipFilenameEncoding?: string;
        acceptGarbledText?: boolean;
        replaceIncompleteUtf8Tails?: boolean;
        spatialFilter?: GisSpatialExtent;
        makeValid?: boolean;
        createSpatialIndex?: boolean;
        initializeSpatialite?: boolean;
    }, operationOptions?: GdalOperationOptions): Promise<GisOperationReport>;
    private initializeSpatialiteMetadata;
    exportFromSqlite(databasePath: string, table: string, output: string, options?: GisExportOptions, operationOptions?: GdalOperationOptions): Promise<GisDatasetInfo>;
    executeOgr2Ogr(args: string[], operationOptions?: GdalOperationOptions, onStdout?: (chunk: string) => void): Promise<void>;
    /** Environment resolved with bundled GDAL/PROJ data directories. */
    resolvedEnvironment(): NodeJS.ProcessEnv;
    /** Runs a whitelisted local GDAL utility (gdaldem, gdal_rasterize, ...). */
    runGdalUtility(name: string, args: string[], options?: GdalOperationOptions & {
        stdin?: string;
        maxBuffer?: number;
    }): Promise<string>;
    private runOgr2Ogr;
    private assertInputFile;
    private requireExecutable;
    private resolveExecutable;
    private resolveRasterExecutable;
    private readVersion;
}
export declare function companionFileWarnings(filePath: string, directoryEntries: readonly string[]): string[];
export declare function buildFieldProjectionSql(layer: GisLayerInfo, mappings?: GisFieldMapping[], options?: {
    stringWidth?: number;
    includeGeometry?: boolean;
}): string | undefined;
export declare function buildGeoJsonStringSubtypeSchemaOverride(layer: GisLayerInfo, mappings?: GisFieldMapping[]): string | undefined;
export declare function geoJsonJsonSubtypeImportWarning(layer: GisLayerInfo, mappings: GisFieldMapping[], errorText: string): string | undefined;
export declare function buildPostgresNumericColumnTypeOverrides(layer: GisLayerInfo, mappings?: GisFieldMapping[]): {
    option?: string;
    skippedFields: string[];
};
export declare function buildPostgresColumnTypeOverrides(layer: GisLayerInfo, mappings?: GisFieldMapping[]): {
    option?: string;
    skippedFields: string[];
    numericFields: string[];
    stringFields: string[];
};
export declare function appendCrsOptions(args: string[], source: GisDatasetInfo, options: GisCrsOptions): void;
export declare function appendGeometryValidityOptions(args: string[], makeValid?: boolean): void;
export declare function buildKmlIdAttributeMapping(layer: GisLayerInfo, fieldMappings?: GisFieldMapping[]): GisFieldMapping | undefined;
export declare function formatConversionWarnings(output: string, sourceLayers?: GisLayerInfo[], fieldMappings?: GisFieldMapping[]): string[];
/**
 * Strip dimension markers (Z, M, ZM, 3D, 25D, Measured) from an OGR geometry type string
 * and normalise spacing so callers get a consistent base type like "LineString".
 * Returns null for null/empty input.
 *
 * Examples:
 *   "3D Point"            → "Point"
 *   "Line String Z"       → "LineString"
 *   "Measured Polygon"    → "Polygon"
 *   "Polygon ZM"          → "Polygon"
 *   "Point 25D"           → "Point"
 *   "CircularString Z"    → "CircularString"
 *   "TIN"                 → "TIN"
 */
export declare function normalizeBaseGeometryType(geometryType: string | null): string | null;
export declare function resolvePostgisGeometryColumn(layer: GisLayerInfo, requested: string | undefined, fieldMappings?: GisFieldMapping[]): {
    geometryColumn: string;
    renamedFromDefault: boolean;
};
export declare function geoPackageGeometryColumnName(sourceLayers: GisLayerInfo[]): string | undefined;
export declare function geoPackageFidColumnName(sourceLayers: GisLayerInfo[]): string | undefined;
//# sourceMappingURL=index.d.ts.map