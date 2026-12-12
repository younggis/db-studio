import { type QueryResult } from "@db-studio/shared";
export declare const OMIT_QUERY_VALUE: unique symbol;
/** Keeps the desktop IPC response small without changing the SQL or its execution semantics. */
export declare class QueryPreview {
    private readonly deferLargeCells;
    constructor(deferLargeCells?: boolean);
    readonly rows: QueryResult["rows"];
    private omittedCells;
    private readonly omittedFields;
    private omittedRows;
    private totalBytes;
    get acceptingRows(): boolean;
    add(row: Record<string, unknown>): void;
    get omissions(): QueryResult["preview"];
}
//# sourceMappingURL=query-preview.d.ts.map