import { type ColumnInfo, type DatabaseFunctionInfo, type ParameterizedSqlStatement, type QueryResult, type QueryResultBatch, type QueryStreamOptions, type TableInfo, type TlsCaCertificate, type TlsMode } from "@db-studio/shared";
import { type DatabaseAdapter, type ImportTableColumn, type QueryExecutionOptions, type TableTransferReadOptions, type TransactionDmlStatement } from "./adapter.js";
export interface MySqlConnectionConfig {
    host: string;
    port: number;
    user: string;
    password?: string;
    database?: string;
    connectTimeout?: number;
    /** TLS mode; `require` tolerates a self-signed server certificate. */
    tlsMode?: TlsMode;
    /** PEM encoded certificate authorities for `verify-ca` / `verify-full`. */
    tlsCaCertificates?: TlsCaCertificate[];
}
export declare function mysqlConfigFromEnvironment(env?: NodeJS.ProcessEnv): MySqlConnectionConfig;
export declare function mariaDbConfigFromEnvironment(env?: NodeJS.ProcessEnv): MySqlConnectionConfig;
export declare class MySqlAdapter implements DatabaseAdapter {
    protected readonly config: MySqlConnectionConfig;
    private connectionPromise?;
    private rawConnection?;
    constructor(config: MySqlConnectionConfig);
    protected get tableTransferEngine(): "mysql" | "mariadb";
    testConnection(): Promise<{
        database: string;
        serverVersion: string;
    }>;
    query(sql: string, parameters?: unknown[], options?: QueryExecutionOptions): Promise<QueryResult>;
    private collectPreparedQuery;
    queryStream(sql: string, parameters?: unknown[], options?: QueryStreamOptions): AsyncGenerator<QueryResultBatch>;
    updateRows(statements: ParameterizedSqlStatement[]): Promise<QueryResult[]>;
    executeTransactionStatements(statements: TransactionDmlStatement[]): Promise<QueryResult[]>;
    listDatabases(): Promise<string[]>;
    listSchemas(): Promise<string[]>;
    listTables(schema?: string | undefined, options?: {
        limit?: number;
    }): Promise<TableInfo[]>;
    findTable(table: string, schema?: string | undefined): Promise<TableInfo | undefined>;
    listTablePartitions(table: string, schema?: string | undefined): Promise<TableInfo[]>;
    listFunctions(schema?: string | undefined): Promise<DatabaseFunctionInfo[]>;
    getTableColumns(table: string, schema?: string | undefined): Promise<ColumnInfo[]>;
    getTableForeignKeys(table: string, schema?: string | undefined): Promise<import("@db-studio/shared").TableForeignKeyInfo[]>;
    getTableIndexes(table: string, schema?: string | undefined): Promise<import("@db-studio/shared").TableIndexInfo[]>;
    readTable(table: string, schema?: string | undefined): Promise<QueryResult>;
    readTablePage(table: string, columns: string[], primaryKeys: string[], cursor: unknown[] | undefined, limit: number, schema?: string | undefined, options?: TableTransferReadOptions): Promise<QueryResult>;
    createTable(table: string, columns: ImportTableColumn[], schema?: string | undefined): Promise<void>;
    insertRows(table: string, columns: string[], rows: unknown[][], schema?: string | undefined): Promise<number>;
    insertRowWithStreamedLobs(table: string, columns: string[], row: unknown[], schema?: string | undefined): Promise<number>;
    close(): Promise<void>;
    private connectionOptions;
    private getConnection;
}
/**
 * Map a TLS mode onto the `ssl` option that `mysql2` understands.
 *
 * `mysql2` expects `{ rejectUnauthorized }` for certificate handling. The
 * `require` mode encrypts the connection without verifying the server
 * certificate, which is what a self-signed certificate needs.
 */
export declare function mysqlSslOption(config: MySqlConnectionConfig): {
    ssl?: Record<string, unknown>;
};
export declare class MariaDbAdapter extends MySqlAdapter {
    protected get tableTransferEngine(): "mysql" | "mariadb";
    getTableColumns(table: string, schema?: string | undefined): Promise<ColumnInfo[]>;
}
//# sourceMappingURL=mysql.d.ts.map