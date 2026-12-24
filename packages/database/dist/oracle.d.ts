import oracledb from "oracledb";
import type { ExecuteOptions } from "oracledb";
import { type ColumnInfo, type DatabaseFunctionInfo, type ParameterizedSqlStatement, type QueryResult, type QueryResultBatch, type QueryStreamOptions, type TableInfo, type TlsCaCertificate, type TlsMode } from "@db-studio/shared";
import { type DatabaseAdapter, type ImportTableColumn, type QueryExecutionOptions, type TableTransferReadOptions, type TransactionDmlStatement } from "./adapter.js";
export interface OracleConnectionConfig {
    user: string;
    password: string;
    connectString: string;
    /** Oracle Net connection timeout, in seconds. */
    connectTimeout?: number;
    /** Maximum duration for each database round trip, in milliseconds. */
    callTimeout?: number;
    /** TLS mode; `require` tolerates a self-signed server certificate. */
    tlsMode?: TlsMode;
    /** PEM encoded certificate authorities for `verify-ca` / `verify-full`. */
    tlsCaCertificates?: TlsCaCertificate[];
}
export interface OracleQueryStreamOptions extends QueryStreamOptions {
    fetchTypeHandler?: ExecuteOptions["fetchTypeHandler"];
}
/**
 * Build the Oracle connect string for the requested TLS mode.
 *
 * The thin driver selects TLS through the `tcps` protocol and matches the
 * server certificate through `SSL_SERVER_DN_MATCH`. Switching the protocol
 * in an existing connect string has to replace the `tcp` scheme rather than
 * append a second one, otherwise the driver sees a malformed descriptor.
 *
 * Limitation: the thin driver validates the certificate chain only against
 * an Oracle wallet (`walletLocation`). Without a wallet it cannot verify the
 * chain at all, so `verify-ca` cannot be honoured here and behaves like
 * `require`. `verify-full` still enforces the host name check, which is the
 * part the thin driver can do on its own.
 */
export declare function oracleConnectStringWithTls(config: OracleConnectionConfig): string;
export declare function oracleConfigFromEnvironment(env?: NodeJS.ProcessEnv): OracleConnectionConfig;
export interface OracleSdoWkbValue {
    wkb: Buffer;
    srid: number | null;
    dimensions: 2 | 3 | 4;
}
/** Normalize OGC/ISO WKB dimensional type codes to the EWKB variant accepted by Oracle SDO_UTIL. */
export declare function normalizeWkbForOracleSdo(wkb: Uint8Array, expectedSrid: number | null): OracleSdoWkbValue;
export declare class OracleAdapter implements DatabaseAdapter {
    private readonly config;
    private connection?;
    constructor(config: OracleConnectionConfig);
    testConnection(): Promise<{
        database: string;
        serverVersion: string;
    }>;
    query(sql: string, parameters?: unknown[], options?: Pick<ExecuteOptions, "fetchTypeHandler"> & QueryExecutionOptions): Promise<QueryResult>;
    queryStream(sql: string, parameters?: unknown[], options?: OracleQueryStreamOptions): AsyncGenerator<QueryResultBatch>;
    updateRows(statements: ParameterizedSqlStatement[]): Promise<QueryResult[]>;
    executeTransactionStatements(statements: TransactionDmlStatement[]): Promise<QueryResult[]>;
    listDatabases(): Promise<string[]>;
    listSchemas(): Promise<string[]>;
    listTables(schema?: string, options?: {
        limit?: number;
    }): Promise<TableInfo[]>;
    findTable(table: string, schema?: string): Promise<TableInfo | undefined>;
    listTablePartitions(table: string, schema?: string): Promise<TableInfo[]>;
    listFunctions(schema?: string): Promise<DatabaseFunctionInfo[]>;
    getTableColumns(table: string, schema?: string): Promise<ColumnInfo[]>;
    getTableForeignKeys(table: string, schema?: string): Promise<import("@db-studio/shared").TableForeignKeyInfo[]>;
    getTableIndexes(table: string, schema?: string): Promise<import("@db-studio/shared").TableIndexInfo[]>;
    readTable(table: string, schema?: string): Promise<QueryResult>;
    readTablePage(table: string, columns: string[], primaryKeys: string[], cursor: unknown[] | undefined, limit: number, schema?: string, options?: TableTransferReadOptions): Promise<QueryResult>;
    createTable(table: string, columns: ImportTableColumn[], schema?: string): Promise<void>;
    insertRows(table: string, columns: string[], rows: unknown[][], schema?: string): Promise<number>;
    insertRowWithStreamedLobs(table: string, columns: string[], row: unknown[], schema?: string): Promise<number>;
    close(): Promise<void>;
    private connect;
    private defaultSchema;
}
export declare function oracleTransferFetchTypeHandler(metadata: Parameters<NonNullable<ExecuteOptions["fetchTypeHandler"]>>[0]): {
    type: oracledb.DbType & {
        num: 2001;
        name: "DB_TYPE_VARCHAR";
        columnTypeName: "VARCHAR2";
        oraTypeNum: 1;
        bufferSizeFactor: 4;
        csfrm: oracledb.CSFRM_IMPLICIT;
    };
} | {
    type: oracledb.DbType & {
        num: 2006;
        name: "DB_TYPE_RAW";
        columnTypeName: "RAW";
        oraTypeNum: 23;
        bufferSizeFactor: 1;
    };
} | undefined;
//# sourceMappingURL=oracle.d.ts.map