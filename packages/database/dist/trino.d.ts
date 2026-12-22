import type { ColumnInfo, DatabaseFunctionInfo, QueryResult, QueryResultBatch, QueryStreamOptions, TableForeignKeyInfo, TableIndexInfo, TableInfo } from "@db-studio/shared";
import { type DatabaseAdapter, type ImportTableColumn, type QueryExecutionOptions } from "./adapter.js";
export interface TrinoConnectionConfig {
    host: string;
    port?: number;
    catalog?: string;
    schema?: string;
    user?: string;
    password?: string;
    ssl?: boolean;
}
export declare class TrinoAdapter implements DatabaseAdapter {
    private readonly config;
    private readonly baseUrl;
    private readonly user;
    constructor(config: TrinoConnectionConfig);
    private headers;
    testConnection(): Promise<{
        database: string;
        serverVersion: string;
    }>;
    query(sql: string, _parameters?: unknown[], options?: QueryExecutionOptions): Promise<QueryResult>;
    queryStream(sql: string, parameters?: unknown[], options?: QueryStreamOptions): AsyncIterable<QueryResultBatch>;
    cancelQuery(queryId: string): Promise<void>;
    updateRows(): Promise<QueryResult[]>;
    listDatabases(): Promise<string[]>;
    listSchemas(): Promise<string[]>;
    listTables(schema?: string): Promise<TableInfo[]>;
    findTable(table: string, schema?: string): Promise<TableInfo | undefined>;
    listTablePartitions(): Promise<TableInfo[]>;
    listFunctions(): Promise<DatabaseFunctionInfo[]>;
    getTableColumns(table: string, schema?: string): Promise<ColumnInfo[]>;
    getTableForeignKeys(): Promise<TableForeignKeyInfo[]>;
    getTableIndexes(): Promise<TableIndexInfo[]>;
    readTable(table: string, schema?: string): Promise<QueryResult>;
    readTablePage(): Promise<QueryResult>;
    createTable(_table: string, _columns: ImportTableColumn[]): Promise<void>;
    insertRows(): Promise<number>;
    close(): Promise<void>;
}
//# sourceMappingURL=trino.d.ts.map