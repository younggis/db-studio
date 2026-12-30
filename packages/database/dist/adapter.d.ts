import type { ColumnInfo, DatabaseEngine, DatabaseFunctionInfo, ParameterizedSqlStatement, QueryResult, QueryResultBatch, QueryStreamOptions, TableForeignKeyInfo, TableIndexInfo, TableInfo, TableRowChange } from "@db-studio/shared";
export declare function queryStreamBatchSize(options?: QueryStreamOptions): number;
export declare function throwIfQueryStreamAborted(signal?: AbortSignal): void;
export declare function batchBufferedQueryResult(result: QueryResult, options?: QueryStreamOptions): AsyncGenerator<QueryResultBatch>;
export interface ForeignKeyMetadataRow {
    name: unknown;
    column_name: unknown;
    referenced_schema?: unknown;
    referenced_table: unknown;
    referenced_column: unknown;
}
export interface TableIndexMetadataRow {
    name: unknown;
    column_name?: unknown;
    is_unique?: unknown;
    is_primary_key?: unknown;
    method?: unknown;
}
export declare function groupTableIndexRows(rows: TableIndexMetadataRow[]): TableIndexInfo[];
export type ImportColumnType = "text" | "integer" | "real" | "boolean" | "date" | "time" | "datetime" | "json" | "binary";
export interface ImportTableColumn {
    name: string;
    type: ImportColumnType;
}
export interface TableTransferReadOptions {
    streamLobs?: boolean;
    streamLobColumns?: Record<string, "utf8" | "buffer">;
    exactNumericColumns?: string[];
    jsonTextColumns?: string[];
    spatialWkbColumns?: string[];
}
export declare function groupForeignKeyRows(rows: ForeignKeyMetadataRow[]): TableForeignKeyInfo[];
/**
 * Ceiling for catalog listings. Schemas with heavily partitioned tables (Citus
 * creates one child row per shard) or simply very many tables can expose tens of
 * thousands of catalog rows; returning all of them stalls the object browser and
 * the IPC boundary.
 */
export declare const MAX_TABLE_LIST_LIMIT = 10000;
/**
 * Normalize a requested listing limit.
 *
 * `undefined` means "the caller did not ask for a bound" and resolves to the
 * default ceiling. `0` is kept as an explicit "no limit" escape hatch for
 * callers that genuinely need the complete list (for example existence
 * checks). Any other value is clamped into `1..MAX_TABLE_LIST_LIMIT`.
 */
export declare function normalizeTableListLimit(limit?: number): number;
/**
 * True when the adapter applied the listing limit and therefore may have
 * omitted rows.
 */
export declare function isTableListTruncated(returned: number, limit: number): boolean;
export interface TransactionDmlStatement {
    sql: string;
    parameters: unknown[];
    expectedRowCount?: number;
    returning?: boolean;
}
export interface DatabaseAdapter {
    testConnection(): Promise<{
        database: string;
        serverVersion: string;
    }>;
    query(sql: string, parameters?: unknown[], options?: QueryExecutionOptions): Promise<QueryResult>;
    queryStream(sql: string, parameters?: unknown[], options?: QueryStreamOptions): AsyncIterable<QueryResultBatch>;
    updateRows(statements: ParameterizedSqlStatement[]): Promise<QueryResult[]>;
    executeTransactionStatements?(statements: TransactionDmlStatement[]): Promise<QueryResult[]>;
    listDatabases(): Promise<string[]>;
    listSchemas(): Promise<string[]>;
    listTables(schema?: string, options?: {
        limit?: number;
        search?: string;
    }): Promise<TableInfo[]>;
    /**
     * Exact single-object lookup, unaffected by the `listTables` ceiling.
     *
     * Existence checks must not be derived from a possibly truncated
     * `listTables` result: on a schema with more tables than the listing limit,
     * a truncated list would silently drop the table being checked and the
     * caller would wrongly report it as missing.
     */
    findTable(table: string, schema?: string): Promise<TableInfo | undefined>;
    /**
     * Child partitions of a partitioned table.
     *
     * Partition children are excluded from `listTables` so a Citus cluster (one
     * child row per shard) or a heavily partitioned schema cannot flood the
     * object browser. They are fetched on demand through this method.
     */
    listTablePartitions(table: string, schema?: string): Promise<TableInfo[]>;
    listFunctions(schema?: string): Promise<DatabaseFunctionInfo[]>;
    getTableColumns(table: string, schema?: string): Promise<ColumnInfo[]>;
    getTableForeignKeys(table: string, schema?: string): Promise<TableForeignKeyInfo[]>;
    getTableIndexes(table: string, schema?: string): Promise<TableIndexInfo[]>;
    readTable(table: string, schema?: string): Promise<QueryResult>;
    readTablePage(table: string, columns: string[], primaryKeys: string[], cursor: unknown[] | undefined, limit: number, schema?: string, options?: TableTransferReadOptions): Promise<QueryResult>;
    createTable(table: string, columns: ImportTableColumn[], schema?: string): Promise<void>;
    insertRows(table: string, columns: string[], rows: unknown[][], schema?: string): Promise<number>;
    insertRowWithStreamedLobs?(table: string, columns: string[], row: unknown[], schema?: string): Promise<number>;
    close(): Promise<void>;
}
export interface QueryExecutionOptions {
    signal?: AbortSignal;
    preview?: boolean;
    deferLargeCells?: boolean;
    materializeLobs?: boolean;
    rowCollector?: {
        add(row: Record<string, unknown>): void;
        reset(): void;
        fields?: readonly string[];
    };
}
export declare function throwIfQueryAborted(signal?: AbortSignal): void;
export declare function buildCreateTableStatement(engine: DatabaseEngine, table: string, columns: ImportTableColumn[], schema: string): string;
export declare function validateUpdateStatements(input: ParameterizedSqlStatement[]): ParameterizedSqlStatement[];
export declare function assertSingleRowAffected(rowCount: number): void;
export declare function quoteIdentifier(engine: DatabaseEngine, identifier: string): string;
export declare function buildTableTransferPageQuery(engine: DatabaseEngine, schema: string, table: string, columns: string[], primaryKeys: string[], cursor: unknown[] | undefined, limit: number, options?: TableTransferReadOptions): {
    sql: string;
    parameters: unknown[];
    spatialSridAliases?: Record<string, string>;
    spatialGtypeAliases?: Record<string, string>;
    spatialVerticesAliases?: Record<string, string>;
};
export declare function buildTableUpdateStatements(engine: DatabaseEngine, schema: string, table: string, columns: ColumnInfo[], changes: TableRowChange[]): ParameterizedSqlStatement[];
//# sourceMappingURL=adapter.d.ts.map