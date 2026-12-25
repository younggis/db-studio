import { type ColumnInfo, type QueryResult, type QueryResultGraph, type QueryStreamOptions, type TableIndexInfo, type TableInfo } from "@db-studio/shared";
import { type DatabaseAdapter, type QueryExecutionOptions } from "./adapter.js";
export interface Neo4jConfig {
    host: string;
    port?: number;
    /** Database name for `/db/{database}/tx/commit`; defaults to "neo4j". */
    database?: string;
    user?: string;
    password?: string;
    ssl?: boolean;
}
export declare const NEO4J_CATALOG_GROUPS: readonly ["Labels", "Relationship Types", "Property Keys", "Indexes", "Constraints"];
export type Neo4jCatalogGroup = typeof NEO4J_CATALOG_GROUPS[number];
export interface Neo4jIndexInfo extends TableIndexInfo {
    labelsOrTypes?: string[];
}
type Json = Record<string, unknown>;
/** Backtick-escaped Cypher identifier; safe for labels, relationship types and keys. */
export declare function escapeCypherIdentifier(name: string): string;
export declare function isCypherDestructive(statement: string): boolean;
/** Extracts nodes and directed relationships from a Cypher `row` result when no `graph` segment exists. */
export declare function graphFromCypherRows(columns: string[], rows: Json[]): QueryResultGraph | undefined;
export declare class Neo4jAdapter implements DatabaseAdapter {
    private readonly config;
    private readonly base;
    private readonly database;
    private readonly auth;
    constructor(config: Neo4jConfig);
    private request;
    query(cypher: string, parameters?: unknown[], options?: QueryExecutionOptions): Promise<QueryResult>;
    queryStream(cypher: string, parameters?: unknown[], options?: QueryStreamOptions): AsyncGenerator<import("@db-studio/shared").QueryResultBatch, void, any>;
    private rows;
    private static columnValue;
    testConnection(): Promise<{
        database: string;
        serverVersion: string;
    }>;
    listDatabases(): Promise<string[]>;
    listSchemas(): Promise<string[]>;
    listLabels(): Promise<string[]>;
    listRelationshipTypes(): Promise<string[]>;
    listPropertyKeys(): Promise<string[]>;
    private showIndexes;
    private showConstraints;
    listIndexes(): Promise<Neo4jIndexInfo[]>;
    listConstraints(): Promise<TableInfo[]>;
    listTables(schema?: string, options?: {
        limit?: number;
    }): Promise<TableInfo[]>;
    findTable(name: string, schema?: string): Promise<TableInfo | undefined>;
    getTableColumns(table: string, schema?: string): Promise<ColumnInfo[]>;
    getTableIndexes(table: string, schema?: string): Promise<TableIndexInfo[]>;
    readTable(table: string, schema?: string): Promise<QueryResult>;
    listFunctions(): Promise<never[]>;
    listTablePartitions(): Promise<never[]>;
    getTableForeignKeys(): Promise<never[]>;
    updateRows(): Promise<never>;
    insertRows(): Promise<never>;
    createTable(): Promise<never>;
    readTablePage(): Promise<never>;
    close(): Promise<void>;
}
export {};
//# sourceMappingURL=neo4j.d.ts.map