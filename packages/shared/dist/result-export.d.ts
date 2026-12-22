import type { DatabaseEngine, QueryResult } from "./index.js";
export declare function exportSqlInserts(engine: DatabaseEngine, schema: string, table: string, result: QueryResult, batchSize?: number): string;
export declare function exportNdjson(result: QueryResult): string;
export declare function exportMarkdown(result: QueryResult): string;
//# sourceMappingURL=result-export.d.ts.map