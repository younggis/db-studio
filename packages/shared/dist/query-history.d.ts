import type { DatabaseEngine } from "./index.js";
export declare const MAX_QUERY_HISTORY_ENTRIES = 80;
export declare const MAX_QUERY_FAVORITES = 20;
export declare const MAX_QUERY_SQL_LENGTH = 5000;
export declare const MIN_QUERY_HISTORY_ENTRIES = 1;
export declare const MAX_QUERY_HISTORY_ENTRIES_LIMIT = 100000;
export declare const MAX_QUERY_HISTORY_RETENTION_DAYS = 36500;
/** Retention policy for saved query history. `retentionDays: null` means no time limit. */
export interface QueryHistoryRetention {
    /** Maximum number of most-recent history entries kept. */
    maxEntries: number;
    /** Drop history entries older than this many days; null disables time pruning. */
    retentionDays: number | null;
}
export declare const DEFAULT_QUERY_HISTORY_RETENTION: QueryHistoryRetention;
export interface QueryExecutionRecord {
    id: string;
    connectionId: string;
    connectionName: string;
    engine: DatabaseEngine;
    sql: string;
    executedAt: string;
    durationMs: number;
    outcome: "success" | "error";
    rowCount?: number;
    command?: string;
}
export interface QueryFavorite {
    id: string;
    title: string;
    connectionId?: string;
    connectionName: string;
    engine: DatabaseEngine;
    sql: string;
    createdAt: string;
    updatedAt: string;
}
export interface QueryHistorySnapshot {
    version: 1;
    history: QueryExecutionRecord[];
    favorites: QueryFavorite[];
    retention: QueryHistoryRetention;
}
export declare function parseQueryExecutionRecord(value: unknown): QueryExecutionRecord;
export declare function parseQueryFavorite(value: unknown): QueryFavorite;
export declare function createEmptyQueryHistorySnapshot(): QueryHistorySnapshot;
export declare function normalizeQueryHistoryRetention(value: unknown, fallback?: QueryHistoryRetention): QueryHistoryRetention;
export declare function normalizeQueryHistorySnapshot(value: unknown): QueryHistorySnapshot;
export declare function appendQueryHistory(snapshot: QueryHistorySnapshot, input: unknown, retentionOverride?: unknown, nowMs?: number): QueryHistorySnapshot;
export declare function setQueryHistoryRetention(snapshot: QueryHistorySnapshot, input: unknown, nowMs?: number): QueryHistorySnapshot;
export declare function clearQueryHistory(snapshot: QueryHistorySnapshot, connectionId?: string): QueryHistorySnapshot;
export declare function upsertQueryFavorite(snapshot: QueryHistorySnapshot, input: unknown): QueryHistorySnapshot;
export declare function removeQueryFavorite(snapshot: QueryHistorySnapshot, id: string): QueryHistorySnapshot;
//# sourceMappingURL=query-history.d.ts.map