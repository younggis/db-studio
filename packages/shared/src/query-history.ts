import { databaseEngines } from "./database-engines.js";
import type { DatabaseEngine } from "./index.js";

export const MAX_QUERY_HISTORY_ENTRIES = 80;
export const MAX_QUERY_FAVORITES = 20;
export const MAX_QUERY_SQL_LENGTH = 5_000;
export const MIN_QUERY_HISTORY_ENTRIES = 1;
export const MAX_QUERY_HISTORY_ENTRIES_LIMIT = 100_000;
export const MAX_QUERY_HISTORY_RETENTION_DAYS = 36_500;

/** Retention policy for saved query history. `retentionDays: null` means no time limit. */
export interface QueryHistoryRetention {
  /** Maximum number of most-recent history entries kept. */
  maxEntries: number;
  /** Drop history entries older than this many days; null disables time pruning. */
  retentionDays: number | null;
}

export const DEFAULT_QUERY_HISTORY_RETENTION: QueryHistoryRetention = {
  maxEntries: MAX_QUERY_HISTORY_ENTRIES,
  retentionDays: null,
};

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

type UnknownRecord = Record<string, unknown>;

function isRecord(value: unknown): value is UnknownRecord {
  return Boolean(value && typeof value === "object" && !Array.isArray(value));
}

function boundedString(value: unknown, maxLength: number): string | undefined {
  return typeof value === "string" && value.length <= maxLength ? value : undefined;
}

function validTimestamp(value: unknown): value is string {
  return typeof value === "string" && value.length <= 40 && Number.isFinite(Date.parse(value));
}

function validEngine(value: unknown): value is DatabaseEngine {
  return typeof value === "string" && (databaseEngines as readonly string[]).includes(value);
}

export function parseQueryExecutionRecord(value: unknown): QueryExecutionRecord {
  if (!isRecord(value)) throw new Error("查询历史记录格式无效。");
  const id = boundedString(value.id, 120);
  const connectionId = boundedString(value.connectionId, 200);
  const connectionName = boundedString(value.connectionName, 160);
  const sql = boundedString(value.sql, MAX_QUERY_SQL_LENGTH);
  if (!id?.trim() || !connectionId?.trim() || !connectionName?.trim() || !validEngine(value.engine) || !sql?.trim() || !validTimestamp(value.executedAt)) {
    throw new Error("查询历史记录缺少有效连接、SQL 或时间信息。");
  }
  if (value.outcome !== "success" && value.outcome !== "error") throw new Error("查询历史状态无效。");
  if (typeof value.durationMs !== "number" || !Number.isSafeInteger(value.durationMs) || value.durationMs < 0 || value.durationMs > 86_400_000) {
    throw new Error("查询耗时无效。");
  }
  const rowCount = value.rowCount;
  if (rowCount !== undefined && (typeof rowCount !== "number" || !Number.isSafeInteger(rowCount) || rowCount < 0)) {
    throw new Error("查询行数无效。");
  }
  const command = value.command === undefined ? undefined : boundedString(value.command, 64);
  if (value.command !== undefined && command === undefined) throw new Error("查询命令过长。");
  return {
    id,
    connectionId,
    connectionName,
    engine: value.engine,
    sql,
    executedAt: new Date(value.executedAt).toISOString(),
    durationMs: value.durationMs,
    outcome: value.outcome,
    ...(rowCount === undefined ? {} : { rowCount }),
    ...(command === undefined ? {} : { command }),
  };
}

export function parseQueryFavorite(value: unknown): QueryFavorite {
  if (!isRecord(value)) throw new Error("查询收藏格式无效。");
  const id = boundedString(value.id, 120);
  const title = boundedString(value.title, 160)?.trim();
  const connectionId = value.connectionId === undefined ? undefined : boundedString(value.connectionId, 200);
  const connectionName = boundedString(value.connectionName, 160);
  const sql = boundedString(value.sql, MAX_QUERY_SQL_LENGTH);
  if (!id?.trim() || !title || !connectionName?.trim() || !validEngine(value.engine) || !sql?.trim() || !validTimestamp(value.createdAt) || !validTimestamp(value.updatedAt)) {
    throw new Error("查询收藏缺少有效标题、SQL 或时间信息。");
  }
  if (value.connectionId !== undefined && !connectionId?.trim()) throw new Error("查询收藏连接标识无效。");
  return {
    id,
    title: title.slice(0, 120),
    ...(connectionId ? { connectionId } : {}),
    connectionName,
    engine: value.engine,
    sql,
    createdAt: new Date(value.createdAt).toISOString(),
    updatedAt: new Date(value.updatedAt).toISOString(),
  };
}

export function createEmptyQueryHistorySnapshot(): QueryHistorySnapshot {
  return { version: 1, history: [], favorites: [], retention: { ...DEFAULT_QUERY_HISTORY_RETENTION } };
}

export function normalizeQueryHistoryRetention(value: unknown, fallback: QueryHistoryRetention = DEFAULT_QUERY_HISTORY_RETENTION): QueryHistoryRetention {
  const base = fallback ?? DEFAULT_QUERY_HISTORY_RETENTION;
  if (!isRecord(value)) return { maxEntries: base.maxEntries, retentionDays: base.retentionDays };
  const maxEntries = value.maxEntries;
  const retentionDays = value.retentionDays;
  const safeMaxEntries = typeof maxEntries === "number" && Number.isSafeInteger(maxEntries) && maxEntries >= MIN_QUERY_HISTORY_ENTRIES
    ? Math.min(maxEntries, MAX_QUERY_HISTORY_ENTRIES_LIMIT)
    : base.maxEntries;
  let safeRetentionDays: number | null;
  if (retentionDays === null) safeRetentionDays = null;
  else if (typeof retentionDays === "number" && Number.isSafeInteger(retentionDays) && retentionDays >= 1) {
    safeRetentionDays = Math.min(retentionDays, MAX_QUERY_HISTORY_RETENTION_DAYS);
  } else safeRetentionDays = base.retentionDays;
  return { maxEntries: safeMaxEntries, retentionDays: safeRetentionDays };
}

function pruneQueryHistory(history: QueryExecutionRecord[], retention: QueryHistoryRetention, nowMs: number): QueryExecutionRecord[] {
  let result = history;
  if (retention.retentionDays !== null) {
    const cutoffMs = nowMs - retention.retentionDays * 86_400_000;
    result = result.filter((item) => {
      const time = Date.parse(item.executedAt);
      return Number.isFinite(time) && time >= cutoffMs;
    });
  }
  return result.slice(0, retention.maxEntries);
}

export function normalizeQueryHistorySnapshot(value: unknown): QueryHistorySnapshot {
  if (!isRecord(value) || value.version !== 1 || !Array.isArray(value.history) || !Array.isArray(value.favorites)) {
    throw new Error("本机查询历史文件格式无效。");
  }
  const retention = normalizeQueryHistoryRetention(value.retention);
  const history: QueryExecutionRecord[] = [];
  for (const item of value.history) {
    try { history.push(parseQueryExecutionRecord(item)); } catch { /* Ignore individual damaged entries. */ }
  }
  const favorites: QueryFavorite[] = [];
  for (const item of value.favorites.slice(0, MAX_QUERY_FAVORITES)) {
    try { favorites.push(parseQueryFavorite(item)); } catch { /* Ignore individual damaged entries. */ }
  }
  return { version: 1, history: pruneQueryHistory(history, retention, Date.now()), favorites, retention };
}

export function appendQueryHistory(snapshot: QueryHistorySnapshot, input: unknown, retentionOverride?: unknown, nowMs: number = Date.now()): QueryHistorySnapshot {
  const entry = parseQueryExecutionRecord(input);
  const retention = normalizeQueryHistoryRetention(retentionOverride ?? snapshot.retention ?? DEFAULT_QUERY_HISTORY_RETENTION);
  const history = pruneQueryHistory([entry, ...snapshot.history.filter((item) => item.id !== entry.id)], retention, nowMs);
  return { version: 1, history, favorites: snapshot.favorites, retention };
}

export function setQueryHistoryRetention(snapshot: QueryHistorySnapshot, input: unknown, nowMs: number = Date.now()): QueryHistorySnapshot {
  const retention = normalizeQueryHistoryRetention(input, snapshot.retention ?? DEFAULT_QUERY_HISTORY_RETENTION);
  return { version: 1, history: pruneQueryHistory(snapshot.history, retention, nowMs), favorites: snapshot.favorites, retention };
}

export function clearQueryHistory(snapshot: QueryHistorySnapshot, connectionId?: string): QueryHistorySnapshot {
  return {
    version: 1,
    history: connectionId ? snapshot.history.filter((item) => item.connectionId !== connectionId) : [],
    favorites: snapshot.favorites,
    retention: snapshot.retention ?? { ...DEFAULT_QUERY_HISTORY_RETENTION },
  };
}

export function upsertQueryFavorite(snapshot: QueryHistorySnapshot, input: unknown): QueryHistorySnapshot {
  const favorite = parseQueryFavorite(input);
  return {
    version: 1,
    history: snapshot.history,
    favorites: [favorite, ...snapshot.favorites.filter((item) => item.id !== favorite.id)].slice(0, MAX_QUERY_FAVORITES),
    retention: snapshot.retention ?? { ...DEFAULT_QUERY_HISTORY_RETENTION },
  };
}

export function removeQueryFavorite(snapshot: QueryHistorySnapshot, id: string): QueryHistorySnapshot {
  return { version: 1, history: snapshot.history, favorites: snapshot.favorites.filter((item) => item.id !== id), retention: snapshot.retention ?? { ...DEFAULT_QUERY_HISTORY_RETENTION } };
}
