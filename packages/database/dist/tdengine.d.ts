import type { ColumnInfo, QueryResult, QueryStreamOptions, TableInfo } from "@db-studio/shared";
import { type DatabaseAdapter, type QueryExecutionOptions } from "./adapter.js";
export interface TdengineConnectionConfig {
    host: string;
    port?: number;
    database?: string;
    user?: string;
    password?: string;
    ssl?: boolean;
}
export declare class TdengineAdapter implements DatabaseAdapter {
    private readonly url;
    private readonly database;
    private readonly auth;
    constructor(config: TdengineConnectionConfig);
    query(sql: string, parameters?: unknown[], options?: QueryExecutionOptions): Promise<QueryResult>;
    queryStream(sql: string, parameters?: unknown[], options?: QueryStreamOptions): AsyncGenerator<import("@db-studio/shared").QueryResultBatch, void, any>;
    testConnection(): Promise<{
        database: string;
        serverVersion: string;
    }>;
    listDatabases(): Promise<string[]>;
    listSchemas(): Promise<string[]>;
    private catalog;
    listTables(schema?: string, options?: {
        limit?: number;
    }): Promise<TableInfo[]>;
    findTable(table: string, schema?: string): Promise<TableInfo>;
    getTableColumns(table: string, schema?: string): Promise<ColumnInfo[]>;
    readTable(table: string, schema?: string): Promise<QueryResult>;
    listFunctions(): Promise<never[]>;
    listTablePartitions(): Promise<never[]>;
    getTableForeignKeys(): Promise<never[]>;
    getTableIndexes(): Promise<never[]>;
    updateRows(): Promise<never>;
    insertRows(): Promise<never>;
    createTable(): Promise<never>;
    readTablePage(): Promise<never>;
    close(): Promise<void>;
}
//# sourceMappingURL=tdengine.d.ts.map