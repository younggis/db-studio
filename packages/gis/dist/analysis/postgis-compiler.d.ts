import { type PostgisAnalysisOperation, type PostgisPushdownTableRef } from "./postgis-executor.js";
export interface CompiledPostgisColumn {
    name: string;
    geometry?: boolean;
}
export interface CompiledPostgisQuery {
    sql: string;
    columns: CompiledPostgisColumn[];
    geometryColumn: string | null;
}
/**
 * Compiles a spatial analysis operation into PostGIS-native SQL. All table and
 * field identifiers are validated/quoted; the caller executes the SQL through a
 * credential-bound PostgisQueryExecutor.
 */
export declare function compilePostgisOperation(operation: PostgisAnalysisOperation, inputs: PostgisPushdownTableRef[], args?: Record<string, unknown>): CompiledPostgisQuery;
//# sourceMappingURL=postgis-compiler.d.ts.map