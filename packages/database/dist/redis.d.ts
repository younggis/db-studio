import type { ColumnInfo, DatabaseFunctionInfo, QueryResult, QueryResultBatch, QueryStreamOptions, TableForeignKeyInfo, TableIndexInfo, TableInfo, TlsCaCertificate, TlsMode } from "@db-studio/shared";
import { type DatabaseAdapter, type QueryExecutionOptions } from "./adapter.js";
import { type SshTunnelConfig } from "./ssh-tunnel.js";
export type RedisCommandRisk = "read-only" | "write" | "destructive";
export type RespValue = {
    type: "simple";
    value: string;
} | {
    type: "error";
    message: string;
} | {
    type: "integer";
    value: number;
} | {
    type: "bulk";
    value: Buffer | null;
} | {
    type: "array";
    value: RespValue[] | null;
};
export interface RedisClientCertificate {
    cert: string;
    key: string;
    passphrase?: string;
}
export interface RedisConnectionConfig {
    host?: string;
    port?: number;
    user?: string;
    password?: string;
    database?: string | number;
    uri?: string;
    ssl?: boolean;
    tlsMode?: TlsMode;
    tlsCaCertificates?: TlsCaCertificate[];
    tlsClientCertificate?: RedisClientCertificate;
    connectTimeoutMs?: number;
    commandTimeoutMs?: number;
    ssh?: SshTunnelConfig & {
        enabled?: boolean;
    };
}
interface ResolvedRedisConfig {
    host: string;
    port: number;
    user?: string;
    password?: string;
    databaseIndex: number;
    tlsMode: TlsMode;
    tlsCaCertificates?: TlsCaCertificate[];
    tlsClientCertificate?: RedisClientCertificate;
    connectTimeoutMs: number;
    commandTimeoutMs: number;
    ssh?: SshTunnelConfig;
}
export declare function parseRedisDatabaseIndex(raw: string | number | undefined): number;
export declare function resolveRedisConfig(config: RedisConnectionConfig): ResolvedRedisConfig;
export declare function redisConfigFromEnvironment(env?: NodeJS.ProcessEnv): RedisConnectionConfig;
export declare function encodeRespCommand(args: ReadonlyArray<string | Buffer>): Buffer;
export declare class RespIncrementalDecoder {
    private buffer;
    push(chunk: Buffer): RespValue[];
    hasPendingBytes(): boolean;
    private parseFrame;
}
export declare function splitRedisCommands(input: string): string[][];
export declare function classifyRedisCommandRisk(commandLineOrScript: string): RedisCommandRisk;
export declare function buildRedisPreviewCommand(key: string, keyType: string, limit?: number): string;
export declare function normalizeRedisReply(args: ReadonlyArray<string>, reply: RespValue, maxRows: number, startedMs: number): QueryResult;
export declare class RedisAdapter implements DatabaseAdapter {
    private readonly rawConfig;
    private readonly resolved;
    private readonly sshManager;
    private session?;
    private mutex;
    private closed;
    constructor(rawConfig: RedisConnectionConfig);
    private withLock;
    private ensureSession;
    private selectDb;
    testConnection(): Promise<{
        database: string;
        serverVersion: string;
        latencyMs: number;
    }>;
    query(sql: string, _parameters?: unknown[], options?: QueryExecutionOptions): Promise<QueryResult>;
    queryStream(sql: string, parameters?: unknown[], options?: QueryStreamOptions): AsyncIterable<QueryResultBatch>;
    updateRows(): Promise<QueryResult[]>;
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
    readTable(table: string, schema?: string, limit?: number): Promise<QueryResult>;
    readTablePage(): Promise<QueryResult>;
    createTable(): Promise<void>;
    insertRows(): Promise<number>;
    close(): Promise<void>;
}
export {};
//# sourceMappingURL=redis.d.ts.map