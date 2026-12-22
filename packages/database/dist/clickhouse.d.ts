import type { ColumnInfo, DatabaseFunctionInfo, ParameterizedSqlStatement, QueryResult, QueryResultBatch, QueryStreamOptions, TableForeignKeyInfo, TableIndexInfo, TableInfo } from "@db-studio/shared";
import { type DatabaseAdapter, type ImportTableColumn, type QueryExecutionOptions } from "./adapter.js";
export interface ClickHouseConnectionConfig {
    host: string;
    port?: number;
    database?: string;
    user?: string;
    password?: string;
    ssl?: boolean;
}
export declare class ClickHouseAdapter implements DatabaseAdapter {
    private readonly config;
    private readonly baseUrl;
    private readonly authHeader;
    private readonly database;
    constructor(config: ClickHouseConnectionConfig);
    private postSql;
    testConnection(): Promise<{
        database: string;
        serverVersion: string;
    }>;
    query(sql: string, _parameters?: unknown[], options?: QueryExecutionOptions): Promise<QueryResult>;
    queryStream(sql: string, parameters?: unknown[], options?: QueryStreamOptions): AsyncIterable<QueryResultBatch>;
    cancelQuery(queryId: string): Promise<void>;
    bulkInsertJsonEachRow(schema: string, table: string, rows: Record<string, unknown>[]): Promise<number>;
    updateRows(_statements: ParameterizedSqlStatement[]): Promise<QueryResult[]>;
    listDatabases(): Promise<string[]>;
    listSchemas(): Promise<string[]>;
    listTables(schema?: string, options?: {
        limit?: number;
    }): Promise<TableInfo[]>;
    findTable(table: string, schema?: string): Promise<TableInfo | undefined>;
    listTablePartitions(): Promise<TableInfo[]>;
    listFunctions(): Promise<DatabaseFunctionInfo[]>;
    getTableColumns(table: string, schema?: string): Promise<ColumnInfo[]>;
    getTableForeignKeys(): Promise<TableForeignKeyInfo[]>;
    getTableIndexes(): Promise<TableIndexInfo[]>;
    readTable(table: string, schema?: string): Promise<QueryResult>;
    readTablePage(): Promise<QueryResult>;
    createTable(table: string, columns: ImportTableColumn[], schema?: string): Promise<void>;
    insertRows(table: string, columns: string[], rows: unknown[][], schema?: string): Promise<number>;
    close(): Promise<void>;
    importGeoJsonFeatures(schema: string, table: string, featureCollection: {
        features?: Array<{
            properties?: Record<string, unknown>;
            geometry?: {
                type: string;
                coordinates: unknown;
            };
        }>;
    }, mode?: "wkt" | "geojson" | "lon-lat", createTable?: boolean): Promise<number>;
}
//# sourceMappingURL=clickhouse.d.ts.map