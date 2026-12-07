import { type QueryResult } from "@db-studio/shared";
export type OutputFormat = "table" | "json" | "csv" | "ndjson";
export declare function formatQueryResult(result: QueryResult, format: OutputFormat): string;
export { writeQueryResultNdjsonStream } from "@db-studio/core";
//# sourceMappingURL=format.d.ts.map