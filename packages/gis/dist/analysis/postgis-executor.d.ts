import type { GdalPostgresConnection, GisFieldInfo } from "../index.js";
import type { OgrProgress } from "../index.js";
export interface PostgisQueryResult {
    columns: string[];
    rows: Array<Record<string, unknown>>;
    rowCount?: number;
}
/** Credential-bound executor provided by the host (Sidecar/MCP) for one authorized connection. */
export interface PostgisQueryExecutor {
    query(sql: string, options?: {
        signal?: AbortSignal;
    }): Promise<PostgisQueryResult>;
    close?(): Promise<void>;
}
export type PostgisExecutorFactory = (connection: GdalPostgresConnection) => Promise<PostgisQueryExecutor> | PostgisQueryExecutor;
export declare class PostgisPushdownError extends Error {
    readonly code: string;
    constructor(message: string, code: string);
}
export type PostgisAnalysisOperation = "clip" | "intersect" | "difference" | "union" | "dissolve" | "buffer" | "centroid" | "convex_hull" | "calc_geometry" | "attribute_filter" | "spatial_filter" | "spatial_join" | "nearest_neighbor" | "group_stats" | "merge_layers";
export interface PostgisPushdownTableRef {
    schema: string;
    table: string;
    geometryColumn: string;
    fields: string[];
}
export type PostgisOutputTarget = {
    kind: "local_file";
    outputPath: string;
    layerName?: string;
} | {
    kind: "temp_table";
    schema?: string;
    tableName?: string;
};
export interface PostgisPushdownRequest {
    operation: PostgisAnalysisOperation;
    /** Ordered inputs per operation: clip [input, mask], intersect/union [left, right], etc. */
    inputs: PostgisPushdownTableRef[];
    args: Record<string, unknown>;
    output: PostgisOutputTarget;
    executor: PostgisQueryExecutor;
    signal?: AbortSignal;
    onProgress?: OgrProgress;
    /** Optional source CRS used if PostGIS rows do not expose ST_SRID. */
    crsCode?: string | null;
}
export interface PostgisPushdownResult {
    pushdown: true;
    sql: string;
    operation: PostgisAnalysisOperation;
    outputPath?: string;
    layerName?: string;
    featureCount: number | null;
    geometryType: string | null;
    crs: string | null;
    fields: GisFieldInfo[];
    columns?: string[];
    rows?: Array<Record<string, unknown>>;
    tempTable?: {
        schema: string;
        table: string;
    };
    durationMs: number;
    warnings: string[];
}
//# sourceMappingURL=postgis-executor.d.ts.map