/**
 * Tier 2 Declarative Spatial SQL validator & routing layer.
 * Aligned 1-to-1 with `crates/gis-agent/src/spatial_sql.rs`.
 */
export type SpatialSqlEngine = "local_ogr_sqlite" | "postgis_pushdown";
export interface SpatialSqlPlan {
    normalizedSql: string;
    engine: SpatialSqlEngine;
    usesCte: boolean;
    referencedHandles: string[];
}
/**
 * Quotes a SQL / OGR SQLite-dialect identifier, escaping embedded double quotes.
 */
export declare function quoteSqlIdentifier(name: string): string;
/**
 * Rewrites logical handle ids (e.g. `L1`, `T1`) used as table references in a
 * Spatial SQL statement into the real layer names inside the source dataset.
 *
 * `ogr2ogr -dialect SQLite -sql` exposes layers only by their **layer name**
 * (`parcels`), never by the agent's logical handle id (`L1`). Without this
 * mapping an LLM-authored `SELECT ... FROM L1` fails with `no such table: L1`.
 *
 * Only bare identifiers (and `"quoted"` / `[bracketed]` / `` `backticked` ``
 * identifiers) are replaced; single-quoted string literals are copied verbatim
 * so data values such as 'L1' are never touched.
 */
export declare function rewriteSpatialSqlHandleReferences(sql: string, handleToLayerName: Record<string, string>, options?: {
    quoteReplacement?: boolean;
}): string;
export declare function validateSafeSpatialSql(rawSql: string, hasPostgisSource: boolean, referencedHandles: string[]): SpatialSqlPlan;
//# sourceMappingURL=spatial-sql.d.ts.map