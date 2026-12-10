import type { QueryResult } from "./index.js";
export interface CsvFormatOptions {
    spreadsheetSafe?: boolean;
    nullValue?: string;
    delimiter?: string;
    includeHeader?: boolean;
}
export declare function normalizeTextDelimiter(delimiter?: string): string;
export declare function queryResultToCsv(result: QueryResult, options?: CsvFormatOptions): string;
export interface TabularData {
    columns: string[];
    rows: Record<string, unknown>[];
}
export declare function parseTabularData(content: string, format: "csv" | "json", options?: {
    nullValue?: string;
    delimiter?: string;
}): TabularData;
//# sourceMappingURL=format.d.ts.map