import { type ColumnInfo, type DatabaseFunctionInfo, type ParameterizedSqlStatement, type QueryResult, type QueryResultBatch, type QueryStreamOptions, type TableForeignKeyInfo, type TableIndexInfo, type TableInfo } from "@db-studio/shared";
import { type DatabaseAdapter, type ImportTableColumn, type QueryExecutionOptions, type TableTransferReadOptions } from "./adapter.js";
export interface DuckDbConnectionConfig {
    /** Database file path or ":memory:". */
    path: string;
    /** Open the database file in read-only mode (ignored for ":memory:"). */
    readOnly?: boolean;
}
export declare function duckdbConfigFromEnvironment(env?: NodeJS.ProcessEnv): DuckDbConnectionConfig;
/**
 * Safely interpolates positional `?` placeholders outside SQL string literals,
 * quoted identifiers, and comments.
 */
export declare function interpolateDuckDbParameters(sql: string, parameters?: unknown[]): string;
/**
 * In-process embedded DuckDB adapter backed by `@duckdb/node-api`.
 * Zero external CLI required; `:memory:` sessions persist across queries on the
 * same adapter instance.
 */
export declare class DuckDbAdapter implements DatabaseAdapter {
    private readonly config;
    private instancePromise?;
    private connectionPromise?;
    constructor(config: DuckDbConnectionConfig);
    private getConnection;
    private runRows;
    testConnection(): Promise<{
        database: string;
        serverVersion: string;
    }>;
    query(sql: string, parameters?: unknown[], options?: QueryExecutionOptions): Promise<QueryResult>;
    queryStream(sql: string, parameters?: unknown[], options?: QueryStreamOptions): AsyncIterable<QueryResultBatch>;
    updateRows(_statements: ParameterizedSqlStatement[]): Promise<QueryResult[]>;
    listDatabases(): Promise<string[]>;
    listSchemas(): Promise<string[]>;
    listTables(schema?: string, options?: {
        limit?: number;
    }): Promise<TableInfo[]>;
    findTable(table: string, schema?: string): Promise<TableInfo | undefined>;
    listTablePartitions(_table: string, _schema?: string): Promise<TableInfo[]>;
    listFunctions(_schema?: string): Promise<DatabaseFunctionInfo[]>;
    getTableColumns(table: string, schema?: string): Promise<ColumnInfo[]>;
    getTableForeignKeys(_table: string, _schema?: string): Promise<TableForeignKeyInfo[]>;
    getTableIndexes(_table: string, _schema?: string): Promise<TableIndexInfo[]>;
    readTable(table: string, schema?: string): Promise<QueryResult>;
    readTablePage(table: string, columns: string[], _primaryKeys: string[], _cursor: unknown[] | undefined, limit: number, schema?: string, _options?: TableTransferReadOptions): Promise<QueryResult>;
    createTable(_table: string, _columns: ImportTableColumn[], _schema?: string): Promise<void>;
    insertRows(_table: string, _columns: string[], _rows: unknown[][], _schema?: string): Promise<number>;
    close(): Promise<void>;
}
//# sourceMappingURL=duckdb.d.ts.map