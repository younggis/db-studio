import type { ColumnInfo, QueryResult, QueryStreamOptions, TableIndexInfo, TableInfo } from "@db-studio/shared";
import { type DatabaseAdapter, type QueryExecutionOptions } from "./adapter.js";
export interface VectorConfig {
    engine: "qdrant" | "milvus";
    host: string;
    port?: number;
    user?: string;
    password?: string;
    database?: string;
    ssl?: boolean;
}
export declare class VectorRestAdapter implements DatabaseAdapter {
    private config;
    private readonly base;
    private readonly headers;
    private readonly qdrant;
    constructor(config: VectorConfig);
    private request;
    listTables(schema?: string, options?: {
        limit?: number;
    }): Promise<TableInfo[]>;
    findTable(name: string, schema?: string): Promise<TableInfo | undefined>;
    testConnection(): Promise<{
        database: string;
        serverVersion: string;
    }>;
    private describe;
    getTableColumns(table: string): Promise<ColumnInfo[]>;
    getTableIndexes(table: string): Promise<TableIndexInfo[]>;
    listSchemas(): Promise<string[]>;
    listDatabases(): Promise<string[]>;
    query(text: string, parameters?: unknown[], options?: QueryExecutionOptions): Promise<QueryResult>;
    readTable(collection: string): Promise<QueryResult>;
    queryStream(text: string, parameters?: unknown[], options?: QueryStreamOptions): AsyncGenerator<import("@db-studio/shared").QueryResultBatch, void, any>;
    listFunctions(): Promise<never[]>;
    listTablePartitions(): Promise<never[]>;
    getTableForeignKeys(): Promise<never[]>;
    updateRows(): Promise<never>;
    insertRows(): Promise<never>;
    createTable(): Promise<never>;
    readTablePage(): Promise<never>;
    close(): Promise<void>;
}
//# sourceMappingURL=vector-rest.d.ts.map