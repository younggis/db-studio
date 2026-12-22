import type { ColumnInfo, DatabaseFunctionInfo, QueryResult, QueryResultBatch, QueryStreamOptions, TableForeignKeyInfo, TableIndexInfo, TableInfo } from "@db-studio/shared";
import { type DatabaseAdapter, type QueryExecutionOptions } from "./adapter.js";
export interface ElasticsearchConnectionConfig {
    host: string;
    port?: number;
    defaultIndex?: string;
    user?: string;
    password?: string;
    apiKey?: string;
    ssl?: boolean;
}
export declare class ElasticsearchAdapter implements DatabaseAdapter {
    private readonly config;
    private readonly baseUrl;
    constructor(config: ElasticsearchConnectionConfig);
    private headers;
    testConnection(): Promise<{
        database: string;
        serverVersion: string;
    }>;
    query(input: string, _parameters?: unknown[], options?: QueryExecutionOptions): Promise<QueryResult>;
    private executeDsl;
    private executeSql;
    bulkIndex(index: string, docs: Record<string, unknown>[], refresh?: boolean): Promise<number>;
    queryStream(sql: string, parameters?: unknown[], options?: QueryStreamOptions): AsyncIterable<QueryResultBatch>;
    updateRows(): Promise<QueryResult[]>;
    listDatabases(): Promise<string[]>;
    listSchemas(): Promise<string[]>;
    listTables(): Promise<TableInfo[]>;
    findTable(index: string): Promise<TableInfo | undefined>;
    listTablePartitions(): Promise<TableInfo[]>;
    listFunctions(): Promise<DatabaseFunctionInfo[]>;
    getTableColumns(index: string): Promise<ColumnInfo[]>;
    getTableForeignKeys(): Promise<TableForeignKeyInfo[]>;
    getTableIndexes(): Promise<TableIndexInfo[]>;
    readTable(index: string): Promise<QueryResult>;
    readTablePage(): Promise<QueryResult>;
    createTable(): Promise<void>;
    insertRows(index: string, columns: string[], rows: unknown[][]): Promise<number>;
    close(): Promise<void>;
    importGeoJsonFeatures(index: string, featureCollection: {
        features?: Array<{
            id?: string | number;
            properties?: Record<string, unknown>;
            geometry?: {
                type: string;
                coordinates: unknown;
            };
        }>;
    }, geoField?: string, geoType?: "geo_point" | "geo_shape", createMapping?: boolean, refresh?: boolean): Promise<number>;
}
//# sourceMappingURL=elasticsearch.d.ts.map