import { type PoolConfig } from "pg";
import { type DatabaseFunctionInfo, type ParameterizedSqlStatement, type QueryResult, type QueryResultBatch, type QueryStreamOptions, type TableInfo, type TlsCaCertificate, type TlsMode } from "@db-studio/shared";
import { type DatabaseAdapter, type ImportTableColumn, type QueryExecutionOptions, type TableTransferReadOptions, type TransactionDmlStatement } from "./adapter.js";
export interface PostgresConnectionConfig extends Omit<PoolConfig, "password"> {
    password?: string;
    /** TLS mode; `require` tolerates a self-signed server certificate. */
    tlsMode?: TlsMode;
    /** PEM encoded certificate authorities for `verify-ca` / `verify-full`. */
    tlsCaCertificates?: TlsCaCertificate[];
}
/**
 * Map a TLS mode onto the `ssl` option that `pg` understands.
 *
 * `pg` maps `ssl: true` onto `rejectUnauthorized: true`, which rejects a
 * self-signed server certificate. That is exactly the case a managed Citus
 * deployment presents, so `require` has to spell out
 * `rejectUnauthorized: false` instead.
 */
export declare function postgresSslOption(tlsMode: TlsMode | undefined, caCertificates: TlsCaCertificate[] | undefined): PoolConfig["ssl"];
export declare function postgresConfigFromEnvironment(env?: NodeJS.ProcessEnv): PostgresConnectionConfig;
export declare class PostgresAdapter implements DatabaseAdapter {
    protected get legacyCatalog(): boolean;
    private readonly pool;
    private streamCursorSequence;
    constructor(config: PostgresConnectionConfig);
    testConnection(): Promise<{
        database: string;
        serverVersion: string;
    }>;
    query(sql: string, parameters?: unknown[], options?: QueryExecutionOptions): Promise<QueryResult>;
    private collectQueryRows;
    queryStream(sql: string, parameters?: unknown[], options?: QueryStreamOptions): AsyncGenerator<QueryResultBatch>;
    updateRows(statements: ParameterizedSqlStatement[]): Promise<QueryResult[]>;
    executeTransactionStatements(statements: TransactionDmlStatement[]): Promise<QueryResult[]>;
    listDatabases(): Promise<string[]>;
    listSchemas(): Promise<string[]>;
    listTables(schema?: string, options?: {
        limit?: number;
        search?: string;
    }): Promise<TableInfo[]>;
    listTablePartitions(table: string, schema?: string): Promise<TableInfo[]>;
    findTable(table: string, schema?: string): Promise<TableInfo | undefined>;
    listFunctions(schema?: string): Promise<DatabaseFunctionInfo[]>;
    getTableColumns(table: string, schema?: string): Promise<{
        name: string;
        dataType: string;
        nullable: boolean;
        defaultValue: string | null;
        primaryKey: boolean;
        ordinalPosition: number;
        comment: string | null;
    }[]>;
    private batchColumns;
    getTableForeignKeys(table: string, schema?: string): Promise<import("@db-studio/shared").TableForeignKeyInfo[]>;
    private batchForeignKeys;
    getTableIndexes(table: string, schema?: string): Promise<import("@db-studio/shared").TableIndexInfo[]>;
    private batchIndexes;
    schemaMetadata(schema: string, tables: string[]): Promise<{
        columns: Map<string, {
            name: string;
            dataType: string;
            nullable: boolean;
            defaultValue: string | null;
            primaryKey: boolean;
            ordinalPosition: number;
            comment: string | null;
        }[]>;
        foreignKeys: Map<string, import("@db-studio/shared").TableForeignKeyInfo[]>;
        indexes: Map<string, import("@db-studio/shared").TableIndexInfo[]>;
    }>;
    readTable(table: string, schema?: string): Promise<QueryResult>;
    readTablePage(table: string, columns: string[], primaryKeys: string[], cursor: unknown[] | undefined, limit: number, schema?: string, options?: TableTransferReadOptions): Promise<QueryResult>;
    private readTablePageWithStreamedLobs;
    private createPostgresLobCell;
    createTable(table: string, columns: ImportTableColumn[], schema?: string): Promise<void>;
    insertRows(table: string, columns: string[], rows: unknown[][], schema?: string): Promise<number>;
    insertRowWithStreamedLobs(table: string, columns: string[], row: unknown[], schema?: string): Promise<number>;
    close(): Promise<void>;
}
//# sourceMappingURL=postgres.d.ts.map