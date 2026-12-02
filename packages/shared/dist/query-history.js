import { databaseEngines } from "./database-engines.js";
export const MAX_QUERY_HISTORY_ENTRIES = 80;
export const MAX_QUERY_FAVORITES = 20;
export const MAX_QUERY_SQL_LENGTH = 5_000;
export const MIN_QUERY_HISTORY_ENTRIES = 1;
export const MAX_QUERY_HISTORY_ENTRIES_LIMIT = 100_000;
export const MAX_QUERY_HISTORY_RETENTION_DAYS = 36_500;
export const DEFAULT_QUERY_HISTORY_RETENTION = {
    maxEntries: MAX_QUERY_HISTORY_ENTRIES,
    retentionDays: null,
};
function isRecord(value) {
    return Boolean(value && typeof value === "object" && !Array.isArray(value));
}
function boundedString(value, maxLength) {
    return typeof value === "string" && value.length <= maxLength ? value : undefined;
}
function validTimestamp(value) {
    return typeof value === "string" && value.length <= 40 && Number.isFinite(Date.parse(value));
}
function validEngine(value) {
    return typeof value === "string" && databaseEngines.includes(value);
}
export function parseQueryExecutionRecord(value) {
    if (!isRecord(value))
        throw new Error("查询历史记录格式无效。");
    const id = boundedString(value.id, 120);
    const connectionId = boundedString(value.connectionId, 200);
    const connectionName = boundedString(value.connectionName, 160);
    const sql = boundedString(value.sql, MAX_QUERY_SQL_LENGTH);
    if (!id?.trim() || !connectionId?.trim() || !connectionName?.trim() || !validEngine(value.engine) || !sql?.trim() || !validTimestamp(value.executedAt)) {
        throw new Error("查询历史记录缺少有效连接、SQL 或时间信息。");
    }
    if (value.outcome !== "success" && value.outcome !== "error")
        throw new Error("查询历史状态无效。");
    if (typeof value.durationMs !== "number" || !Number.isSafeInteger(value.durationMs) || value.durationMs < 0 || value.durationMs > 86_400_000) {
        throw new Error("查询耗时无效。");
    }
    const rowCount = value.rowCount;
    if (rowCount !== undefined && (typeof rowCount !== "number" || !Number.isSafeInteger(rowCount) || rowCount < 0)) {
        throw new Error("查询行数无效。");
    }
    const command = value.command === undefined ? undefined : boundedString(value.command, 64);
    if (value.command !== undefined && command === undefined)
        throw new Error("查询命令过长。");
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
export function parseQueryFavorite(value) {
    if (!isRecord(value))
        throw new Error("查询收藏格式无效。");
    const id = boundedString(value.id, 120);
    const title = boundedString(value.title, 160)?.trim();
    const connectionId = value.connectionId === undefined ? undefined : boundedString(value.connectionId, 200);
    const connectionName = boundedString(value.connectionName, 160);
    const sql = boundedString(value.sql, MAX_QUERY_SQL_LENGTH);
    if (!id?.trim() || !title || !connectionName?.trim() || !validEngine(value.engine) || !sql?.trim() || !validTimestamp(value.createdAt) || !validTimestamp(value.updatedAt)) {
        throw new Error("查询收藏缺少有效标题、SQL 或时间信息。");
    }
    if (value.connectionId !== undefined && !connectionId?.trim())
        throw new Error("查询收藏连接标识无效。");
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
export function createEmptyQueryHistorySnapshot() {
    return { version: 1, history: [], favorites: [], retention: { ...DEFAULT_QUERY_HISTORY_RETENTION } };
}
export function normalizeQueryHistoryRetention(value, fallback = DEFAULT_QUERY_HISTORY_RETENTION) {
    const base = fallback ?? DEFAULT_QUERY_HISTORY_RETENTION;
    if (!isRecord(value))
        return { maxEntries: base.maxEntries, retentionDays: base.retentionDays };
    const maxEntries = value.maxEntries;
    const retentionDays = value.retentionDays;
    const safeMaxEntries = typeof maxEntries === "number" && Number.isSafeInteger(maxEntries) && maxEntries >= MIN_QUERY_HISTORY_ENTRIES
        ? Math.min(maxEntries, MAX_QUERY_HISTORY_ENTRIES_LIMIT)
        : base.maxEntries;
    let safeRetentionDays;
    if (retentionDays === null)
        safeRetentionDays = null;
    else if (typeof retentionDays === "number" && Number.isSafeInteger(retentionDays) && retentionDays >= 1) {
        safeRetentionDays = Math.min(retentionDays, MAX_QUERY_HISTORY_RETENTION_DAYS);
    }
    else
        safeRetentionDays = base.retentionDays;
    return { maxEntries: safeMaxEntries, retentionDays: safeRetentionDays };
}
function pruneQueryHistory(history, retention, nowMs) {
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
export function normalizeQueryHistorySnapshot(value) {
    if (!isRecord(value) || value.version !== 1 || !Array.isArray(value.history) || !Array.isArray(value.favorites)) {
        throw new Error("本机查询历史文件格式无效。");
    }
    const retention = normalizeQueryHistoryRetention(value.retention);
    const history = [];
    for (const item of value.history) {
        try {
            history.push(parseQueryExecutionRecord(item));
        }
        catch { /* Ignore individual damaged entries. */ }
    }
    const favorites = [];
    for (const item of value.favorites.slice(0, MAX_QUERY_FAVORITES)) {
        try {
            favorites.push(parseQueryFavorite(item));
        }
        catch { /* Ignore individual damaged entries. */ }
    }
    return { version: 1, history: pruneQueryHistory(history, retention, Date.now()), favorites, retention };
}
export function appendQueryHistory(snapshot, input, retentionOverride, nowMs = Date.now()) {
    const entry = parseQueryExecutionRecord(input);
    const retention = normalizeQueryHistoryRetention(retentionOverride ?? snapshot.retention ?? DEFAULT_QUERY_HISTORY_RETENTION);
    const history = pruneQueryHistory([entry, ...snapshot.history.filter((item) => item.id !== entry.id)], retention, nowMs);
    return { version: 1, history, favorites: snapshot.favorites, retention };
}
export function setQueryHistoryRetention(snapshot, input, nowMs = Date.now()) {
    const retention = normalizeQueryHistoryRetention(input, snapshot.retention ?? DEFAULT_QUERY_HISTORY_RETENTION);
    return { version: 1, history: pruneQueryHistory(snapshot.history, retention, nowMs), favorites: snapshot.favorites, retention };
}
export function clearQueryHistory(snapshot, connectionId) {
    return {
        version: 1,
        history: connectionId ? snapshot.history.filter((item) => item.connectionId !== connectionId) : [],
        favorites: snapshot.favorites,
        retention: snapshot.retention ?? { ...DEFAULT_QUERY_HISTORY_RETENTION },
    };
}
export function upsertQueryFavorite(snapshot, input) {
    const favorite = parseQueryFavorite(input);
    return {
        version: 1,
        history: snapshot.history,
        favorites: [favorite, ...snapshot.favorites.filter((item) => item.id !== favorite.id)].slice(0, MAX_QUERY_FAVORITES),
        retention: snapshot.retention ?? { ...DEFAULT_QUERY_HISTORY_RETENTION },
    };
}
export function removeQueryFavorite(snapshot, id) {
    return { version: 1, history: snapshot.history, favorites: snapshot.favorites.filter((item) => item.id !== id), retention: snapshot.retention ?? { ...DEFAULT_QUERY_HISTORY_RETENTION } };
}
//# sourceMappingURL=query-history.js.map