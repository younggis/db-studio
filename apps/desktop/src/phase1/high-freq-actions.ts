// A4: High-Frequency Operations
// - Recent & favorite database objects
// - Copy selected values as SQL IN (...) clause (safe quoting, NULL & empty string semantics)
// - SQL error line/column extraction for editor jump
// - Sanitized error detail formatting for safe copy
// - Column filter scope description

import type { DatabaseEngine } from "@db-studio/shared";

export interface RecentObjectEntry {
  key: string; // `${connectionId}:${schema}:${name}:${objectType}`
  connectionId: string;
  connectionName?: string;
  schema: string;
  name: string;
  objectType: "table" | "view" | "function";
  lastVisitedAt: number;
  favorite?: boolean;
}

const RECENT_OBJECTS_KEY = "db-studio:recent-objects:v1";
const FAVORITE_OBJECTS_KEY = "db-studio:favorite-objects:v1";
const MAX_RECENT_OBJECTS = 40;

export function makeObjectKey(
  connectionId: string,
  schema: string,
  name: string,
  objectType: RecentObjectEntry["objectType"] = "table",
): string {
  return `${connectionId}:${schema}:${name}:${objectType}`;
}

export function loadRecentObjects(): RecentObjectEntry[] {
  try {
    const raw = localStorage.getItem(RECENT_OBJECTS_KEY);
    if (!raw) return [];
    const parsed = JSON.parse(raw);
    return Array.isArray(parsed) ? parsed : [];
  } catch {
    return [];
  }
}

export function recordRecentObject(
  entry: Omit<RecentObjectEntry, "key" | "lastVisitedAt">,
): RecentObjectEntry[] {
  const key = makeObjectKey(entry.connectionId, entry.schema, entry.name, entry.objectType);
  const favorites = new Set(loadFavoriteObjectKeys());
  const next: RecentObjectEntry[] = [
    { ...entry, key, lastVisitedAt: Date.now(), favorite: favorites.has(key) },
    ...loadRecentObjects().filter((item) => item.key !== key),
  ].slice(0, MAX_RECENT_OBJECTS);
  try {
    localStorage.setItem(RECENT_OBJECTS_KEY, JSON.stringify(next));
  } catch {
    // ignore
  }
  return next;
}

export function loadFavoriteObjectKeys(): string[] {
  try {
    const raw = localStorage.getItem(FAVORITE_OBJECTS_KEY);
    if (!raw) return [];
    const parsed = JSON.parse(raw);
    return Array.isArray(parsed) ? parsed.filter((x): x is string => typeof x === "string") : [];
  } catch {
    return [];
  }
}

export function toggleFavoriteObject(
  entry: Omit<RecentObjectEntry, "key" | "lastVisitedAt">,
): { favorited: boolean; keys: string[] } {
  const key = makeObjectKey(entry.connectionId, entry.schema, entry.name, entry.objectType);
  const current = loadFavoriteObjectKeys();
  const exists = current.includes(key);
  const next = exists ? current.filter((k) => k !== key) : [key, ...current];
  try {
    localStorage.setItem(FAVORITE_OBJECTS_KEY, JSON.stringify(next));
  } catch {
    // ignore
  }
  // Ensure it is also recorded in recent objects if favorited
  if (!exists) {
    recordRecentObject(entry);
  }
  return { favorited: !exists, keys: next };
}

export interface InClauseResult {
  sql: string;
  valueCount: number;
  hasNull: boolean;
  hasEmptyString: boolean;
  note?: string;
}

/**
 * Formats selected cell values into a SQL `IN (...)` predicate.
 * - Handles single quotes safely (`'` -> `''`)
 * - Distinguishes `NULL` from empty string `''`
 * - Deduplicates identical literals while preserving order
 * - If `columnName` is provided and `NULL` is present, emits `(col IN (...) OR col IS NULL)`
 *   because `col IN (NULL)` evaluates to UNKNOWN in SQL!
 */
export function formatValuesAsInClause(
  values: unknown[],
  options?: { columnName?: string; engine?: DatabaseEngine; deduplicate?: boolean },
): InClauseResult {
  const deduplicate = options?.deduplicate !== false;
  const seen = new Set<string>();
  const literals: string[] = [];
  let hasNull = false;
  let hasEmptyString = false;

  for (const val of values) {
    if (val === null || val === undefined) {
      hasNull = true;
      continue;
    }
    let literal: string;
    if (typeof val === "number" && Number.isFinite(val)) {
      literal = String(val);
    } else if (typeof val === "boolean") {
      literal = val ? "TRUE" : "FALSE";
    } else {
      const str = typeof val === "object" ? JSON.stringify(val) : String(val);
      if (str === "") hasEmptyString = true;
      literal = `'${str.replaceAll("'", "''")}'`;
    }
    if (deduplicate) {
      if (seen.has(literal)) continue;
      seen.add(literal);
    }
    literals.push(literal);
  }

  const col = options?.columnName ? quoteColumnForIn(options.columnName, options.engine) : undefined;

  if (literals.length === 0 && hasNull) {
    return {
      sql: col ? `${col} IS NULL` : "IS NULL",
      valueCount: 0,
      hasNull: true,
      hasEmptyString: false,
      note: "选区仅包含 NULL，已生成 IS NULL（SQL 中 IN (NULL) 不会匹配空值）",
    };
  }

  const inList = `IN (${literals.join(", ")})`;
  if (col && hasNull) {
    return {
      sql: `(${col} ${inList} OR ${col} IS NULL)`,
      valueCount: literals.length,
      hasNull: true,
      hasEmptyString,
      note: "选区包含 NULL，已自动补充 OR IS NULL 语义",
    };
  }
  if (col) {
    return {
      sql: `${col} ${inList}`,
      valueCount: literals.length,
      hasNull: false,
      hasEmptyString,
    };
  }
  return {
    sql: inList,
    valueCount: literals.length,
    hasNull,
    hasEmptyString,
    note: hasNull ? "选区包含 NULL（已从 IN 列表中省略，如需匹配空值请追加 OR <列> IS NULL）" : undefined,
  };
}

function quoteColumnForIn(col: string, engine?: DatabaseEngine): string {
  if (engine === "mysql" || engine === "mariadb" || engine === "doris" || engine === "starrocks" || engine === "tidb") {
    return `\`${col.replaceAll("`", "``")}\``;
  }
  if (engine === "sqlserver") {
    return `[${col.replaceAll("]", "]]")}]`;
  }
  return `"${col.replaceAll('"', '""')}"`;
}

export interface SqlErrorLocation {
  line: number; // 1-based
  column: number; // 1-based
  snippet?: string;
}

/**
 * Extracts 1-based line and column from database error messages (Postgres, MySQL, Oracle, SQLServer, SQLite).
 */
export function parseSqlErrorLocation(errorMessage: string, sql: string, charPosition?: number): SqlErrorLocation | null {
  if (!errorMessage && !charPosition) return null;

  // 1. Explicit character position (PostgreSQL error.position is 1-based)
  const posFromMsg = /\b(?:position|at character|char)\s*[:=]?\s*(\d+)/i.exec(errorMessage);
  const pos = charPosition ?? (posFromMsg ? Number(posFromMsg[1]) : undefined);
  if (pos && Number.isFinite(pos) && pos >= 1) {
    return offsetToLineCol(sql, pos - 1);
  }

  // 2. Explicit "LINE N:" / "at line N" / "Line N, Column M"
  const lineColMatch = /\bline\s+(\d+)\s*[,:]\s*(?:col(?:umn)?\s*)?(\d+)/i.exec(errorMessage);
  if (lineColMatch) {
    return {
      line: Math.max(1, Number(lineColMatch[1])),
      column: Math.max(1, Number(lineColMatch[2])),
    };
  }

  const lineOnlyMatch = /\b(?:at\s+)?line\s+(\d+)\b/i.exec(errorMessage);
  if (lineOnlyMatch) {
    return {
      line: Math.max(1, Number(lineOnlyMatch[1])),
      column: 1,
    };
  }

  // 3. SQLite `near "token": syntax error`
  const nearMatch = /near\s+"([^"]+)"/i.exec(errorMessage);
  if (nearMatch && nearMatch[1]) {
    const idx = sql.toLowerCase().indexOf(nearMatch[1].toLowerCase());
    if (idx >= 0) {
      return offsetToLineCol(sql, idx);
    }
  }

  return null;
}

function offsetToLineCol(text: string, zeroBasedOffset: number): SqlErrorLocation {
  const clamped = Math.max(0, Math.min(text.length, zeroBasedOffset));
  let line = 1;
  let col = 1;
  for (let i = 0; i < clamped; i++) {
    if (text[i] === "\n") {
      line += 1;
      col = 1;
    } else {
      col += 1;
    }
  }
  const lines = text.split("\n");
  return {
    line,
    column: col,
    snippet: lines[line - 1]?.trim(),
  };
}

/**
 * Sanitizes error details / task logs for safe copying and sharing.
 * Strips passwords, tokens, API keys, and credentials embedded in connection URIs.
 */
export function sanitizeErrorForCopy(raw: string): string {
  if (!raw) return "";
  return raw
    // Connection URI credentials: scheme://user:pass@host -> scheme://user:***@host
    .replace(/([a-zA-Z][a-zA-Z0-9+.-]*:\/\/[^:\s/@]+:)([^@\s/]+)(@)/g, "$1***$3")
    // Key-value secrets: password=..., pwd=..., api_key=..., token=..., secret=...
    .replace(/\b(password|passwd|pwd|secret|api[_-]?key|access[_-]?token|bearer|authorization)\s*([=:]\s*)(?:"[^"]*"|'[^']*'|[^\s;,]+)/gi, "$1$2***")
    // Bearer tokens in headers
    .replace(/\b(Bearer\s+)[A-Za-z0-9._~+/=-]{8,}/g, "$1***")
    // OpenAI / Anthropic / common sk- keys
    .replace(/\bsk-[A-Za-z0-9_-]{12,}\b/g, "sk-***");
}

export function formatFilterScopeBadge(opts: {
  matchedRows: number;
  loadedRows: number;
  totalRows?: number;
  truncated?: boolean;
}): string {
  if (opts.truncated) {
    const totalLabel = opts.totalRows !== undefined ? ` / 共 ${opts.totalRows} 行` : "";
    return `仅筛选当前预览 ${opts.matchedRows} / ${opts.loadedRows} 行（已截断${totalLabel}）`;
  }
  return `筛选当前结果 ${opts.matchedRows} / ${opts.loadedRows} 行`;
}
