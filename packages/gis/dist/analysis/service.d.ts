import { GdalService, type GdalOperationOptions, type GdalStructuredLog, type GisFieldInfo, type GisLayerInfo } from "../index.js";
import { crsCodesEqual, crsUnitOf, normalizeCrsCode } from "./crs.js";
import { spatialPredicateSql, type DissolveAggregation, type SpatialPredicateName } from "./sql.js";
import { type PostgisPushdownRequest, type PostgisPushdownResult } from "./postgis-executor.js";
import type { GdalLogLevel } from "../logging.js";
export interface AnalysisLogEntry {
    timestamp: string;
    level: GdalLogLevel;
    source: "sql" | "analysis";
    event: string;
    text: string;
    sql?: string;
}
export type SpatialAnalysisLogEntry = GdalStructuredLog | AnalysisLogEntry;
export declare class AnalysisError extends Error {
    readonly code: string;
    constructor(message: string, code: string);
}
export declare class AnalysisUnsupportedError extends AnalysisError {
    constructor(message: string);
}
export interface SpatialAnalysisServiceOptions {
    env?: NodeJS.ProcessEnv;
    gdal?: GdalService;
    onLog?: (entry: SpatialAnalysisLogEntry) => void;
    /** Optional directory under which temporary workspaces are created. */
    tempRoot?: string;
}
export interface AnalysisOperationOptions extends GdalOperationOptions {
    sourceLayer?: string;
    outputLayerName?: string;
}
export interface AnalysisResult {
    outputPath: string;
    layerName: string;
    featureCount: number | null;
    geometryType: string | null;
    crs: string | null;
    extent: GisLayerInfo["extent"];
    fields: GisFieldInfo[];
    warnings: string[];
    durationMs: number;
}
export interface GroupStatsResult {
    columns: string[];
    rows: Array<Record<string, unknown>>;
    rowCount: number;
    durationMs: number;
}
export type TopologyRuleName = "duplicate_geometry" | "duplicate_attributes" | "overlap" | "dangling";
export interface TopologyCheckResult {
    layer: string;
    featureCount: number;
    invalidGeometryIssues: number;
    duplicateGeometryGroups: number;
    duplicateGeometryExtra: number;
    duplicateAttributeGroups: number;
    duplicateAttributeExtra: number;
    overlappingPairs: number;
    danglingEndpoints: number;
    rulesChecked: TopologyRuleName[];
    warnings: string[];
}
type LayerRef = string | {
    path: string;
    sourceLayer?: string;
};
declare const SUPPORTED_BUFFER_METRICS: readonly ["area_m2", "area_km2", "length_m", "perimeter_m"];
type GeometryMetric = (typeof SUPPORTED_BUFFER_METRICS)[number];
export declare class SpatialAnalysisService {
    readonly gdal: GdalService;
    private readonly tempRoot?;
    private readonly externalLog?;
    private readonly inspectCache;
    constructor(options?: SpatialAnalysisServiceOptions);
    capabilities(): import("../runtime.js").GdalSpatialCapabilities;
    private emit;
    private emitSql;
    private inspectCached;
    private selectLayer;
    private withWorkspace;
    private prepareOutput;
    private runOgrDirect;
    private inspectOutput;
    private runSqlToOutput;
    private queryRows;
    reproject(sourcePath: string, outputPath: string, options: AnalysisOperationOptions & {
        targetCrs: string;
        sourceCrs?: string;
    }): Promise<AnalysisResult>;
    fixGeometry(sourcePath: string, outputPath: string, options?: AnalysisOperationOptions & {
        dropEmpty?: boolean;
    }): Promise<AnalysisResult>;
    simplify(sourcePath: string, outputPath: string, options: AnalysisOperationOptions & {
        tolerance: number;
        preserveTopology?: boolean;
    }): Promise<AnalysisResult>;
    multipartToSinglepart(sourcePath: string, outputPath: string, options?: AnalysisOperationOptions): Promise<AnalysisResult>;
    mergeLayers(sources: LayerRef[], outputPath: string, options?: AnalysisOperationOptions & {
        fieldUnionMode?: "union" | "intersection" | "first";
        targetCrs?: string;
    }): Promise<AnalysisResult>;
    clip(inputPath: string, maskPath: string, outputPath: string, options?: AnalysisOperationOptions & {
        maskLayer?: string;
    }): Promise<AnalysisResult>;
    intersect(leftPath: string, rightPath: string, outputPath: string, options?: AnalysisOperationOptions & {
        rightLayer?: string;
        leftFields?: string[];
        rightFields?: string[];
        keepFields?: string[];
        joinFieldPrefix?: string;
    }): Promise<AnalysisResult>;
    difference(inputPath: string, erasePath: string, outputPath: string, options?: AnalysisOperationOptions & {
        eraseLayer?: string;
    }): Promise<AnalysisResult>;
    union(leftPath: string, rightPath: string, outputPath: string, options?: AnalysisOperationOptions & {
        rightLayer?: string;
    }): Promise<AnalysisResult>;
    dissolve(sourcePath: string, outputPath: string, options?: AnalysisOperationOptions & {
        groupByFields: string[];
        aggregations?: DissolveAggregation[];
    }): Promise<AnalysisResult>;
    buffer(sourcePath: string, outputPath: string, options?: AnalysisOperationOptions & {
        distanceMeters?: number;
        distanceField?: string;
        dissolve?: boolean;
        quadSegs?: number;
        groupByFields?: string[];
        capStyle?: "round" | "flat" | "square";
    }): Promise<AnalysisResult>;
    splitLinesByLength(sourcePath: string, outputPath: string, options: AnalysisOperationOptions & {
        segmentLengthMeters: number;
    }): Promise<AnalysisResult>;
    defineProjection(sourcePath: string, outputPath: string, options: AnalysisOperationOptions & {
        crs: string;
    }): Promise<AnalysisResult>;
    attributeJoin(targetPath: string, joinPath: string, outputPath: string, options: AnalysisOperationOptions & {
        joinLayer?: string;
        targetField: string;
        joinField: string;
        joinFields?: string[];
        joinFieldPrefix?: string;
        joinType?: "left" | "inner";
    }): Promise<AnalysisResult>;
    calculateField(sourcePath: string, outputPath: string, options: AnalysisOperationOptions & {
        fieldName: string;
        expression: string;
    }): Promise<AnalysisResult>;
    xyToPoints(sourcePath: string, outputPath: string, options: AnalysisOperationOptions & {
        xField: string;
        yField: string;
        targetCrs?: string;
    }): Promise<AnalysisResult>;
    pointsAlongLines(sourcePath: string, outputPath: string, options: AnalysisOperationOptions & {
        intervalMeters: number;
        includeEndpoints?: boolean;
        distanceFieldName?: string;
        indexFieldName?: string;
    }): Promise<AnalysisResult>;
    createGrid(sourcePath: string, outputPath: string, options: AnalysisOperationOptions & {
        cellSizeMeters?: number;
        cellWidthMeters?: number;
        cellHeightMeters?: number;
    }): Promise<AnalysisResult>;
    findDuplicates(sourcePath: string, outputPath: string, options: AnalysisOperationOptions & {
        fields: string[];
    }): Promise<AnalysisResult>;
    deleteDuplicates(sourcePath: string, outputPath: string, options: AnalysisOperationOptions & {
        fields: string[];
        keep?: "first" | "last";
    }): Promise<AnalysisResult>;
    splitLineAtPoint(linePath: string, pointPath: string, outputPath: string, options?: AnalysisOperationOptions & {
        pointLayer?: string;
    }): Promise<AnalysisResult>;
    splitPolygonByLine(polygonPath: string, linePath: string, outputPath: string, options?: AnalysisOperationOptions & {
        lineLayer?: string;
    }): Promise<AnalysisResult>;
    topologyCheck(sourcePath: string, options?: AnalysisOperationOptions & {
        rules?: TopologyRuleName[];
        fields?: string[];
    }): Promise<TopologyCheckResult>;
    identity(inputPath: string, identityPath: string, outputPath: string, options?: AnalysisOperationOptions & {
        identityLayer?: string;
        identityFields?: string[];
        joinFieldPrefix?: string;
    }): Promise<AnalysisResult>;
    symDifference(leftPath: string, rightPath: string, outputPath: string, options?: AnalysisOperationOptions & {
        rightLayer?: string;
        joinFieldPrefix?: string;
    }): Promise<AnalysisResult>;
    centroid(sourcePath: string, outputPath: string, options?: AnalysisOperationOptions & {
        pointOnSurface?: boolean;
    }): Promise<AnalysisResult>;
    convexHull(sourcePath: string, outputPath: string, options?: AnalysisOperationOptions & {
        groupByField?: string;
    }): Promise<AnalysisResult>;
    delaunayTriangulation(sourcePath: string, outputPath: string, options?: AnalysisOperationOptions): Promise<AnalysisResult>;
    polygonsToLines(sourcePath: string, outputPath: string, options?: AnalysisOperationOptions): Promise<AnalysisResult>;
    linesToPolygons(sourcePath: string, outputPath: string, options?: AnalysisOperationOptions): Promise<AnalysisResult>;
    minimumBoundingBox(sourcePath: string, outputPath: string, options?: AnalysisOperationOptions): Promise<AnalysisResult>;
    voronoi(sourcePath: string, outputPath: string, options?: AnalysisOperationOptions & {
        clipExtentPath?: string;
        clipExtentLayer?: string;
    }): Promise<AnalysisResult>;
    spatialFilter(targetPath: string, predicatePath: string, outputPath: string, options: AnalysisOperationOptions & {
        predicate: SpatialPredicateName;
        predicateLayer?: string;
        distanceMeters?: number;
    }): Promise<AnalysisResult>;
    spatialJoin(targetPath: string, joinPath: string, outputPath: string, options: AnalysisOperationOptions & {
        joinLayer?: string;
        predicate: SpatialPredicateName;
        distanceMeters?: number;
        joinType?: "one_to_one" | "one_to_many";
        joinFields?: string[];
        joinFieldPrefix?: string;
    }): Promise<AnalysisResult>;
    nearestNeighbor(targetPath: string, nearPath: string, outputPath: string, options?: AnalysisOperationOptions & {
        nearLayer?: string;
        maxDistanceMeters?: number;
        k?: number;
        nearFields?: string[];
    }): Promise<AnalysisResult>;
    calcGeometry(sourcePath: string, outputPath: string, options: AnalysisOperationOptions & {
        metrics: GeometryMetric[];
        outputFields?: Record<string, string>;
    }): Promise<AnalysisResult>;
    attributeFilter(sourcePath: string, outputPath: string, options?: AnalysisOperationOptions & {
        whereClause: string;
    }): Promise<AnalysisResult>;
    /**
     * Executes a spatial analysis operation natively in PostGIS through a
     * credential-bound executor. The compiled SQL is posted to the SQL log; the
     * result is materialized as a new temporary database table or exported to a
     * local GeoPackage/GeoJSON file.
     */
    executePostgisPushdown(request: PostgisPushdownRequest): Promise<PostgisPushdownResult>;
    groupStats(sourcePath: string, options?: Omit<AnalysisOperationOptions, "outputLayerName"> & {
        groupByFields: string[];
        metrics: Array<{
            op: "count" | "sum" | "avg" | "min" | "max";
            field?: string;
            alias?: string;
        }>;
    }): Promise<GroupStatsResult>;
}
export { SUPPORTED_BUFFER_METRICS, type GeometryMetric };
export { crsCodesEqual, crsUnitOf, normalizeCrsCode, spatialPredicateSql };
//# sourceMappingURL=service.d.ts.map