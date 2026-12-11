import type { DatabaseEngine, TableInfo } from "@db-studio/shared";

export interface SqlCompletionContext {
  engine?: DatabaseEngine;
  schema?: string;
  tables: TableInfo[];
}

export interface SqlCompletionState {
  kind?: "table" | "column" | "other";
  prefix: string;
  schemaPrefix?: string;
  qualified?: boolean;
  cteNames?: string[];
  columns?: string[];
  table?: string;
}

export function quoteSqlIdentifier(engine: DatabaseEngine | undefined, name: string): string {
  if (engine === "mysql" || engine === "mariadb") return "`" + name.replaceAll("`", "``") + "`";
  if (engine === "sqlserver") return "[" + name.replaceAll("]", "]]") + "]";
  return '"' + name.replaceAll('"', '""') + '"';
}

export function sameSqlCompletionScope(a?: SqlCompletionContext, b?: SqlCompletionContext): boolean {
  if (!a || !b) return false;
  return a.engine === b.engine && a.schema === b.schema && a.tables === b.tables;
}

export interface SqlCompletionSuggestion {
  label: string;
  kind: "table" | "column" | "function" | "keyword";
  detail?: string;
}

export interface IndexedCompletionItem extends SqlCompletionSuggestion {
  lower: string;
}

export interface SqlCompletionIndex {
  all: IndexedCompletionItem[];
  byFirstChar: Map<string, IndexedCompletionItem[]>;
}

const CITUS_SHARD_TABLE_RE = /_\d{6,}$/;
const LARGE_CATALOG_THRESHOLD = 2000;
const MAX_CONTAINS_SCAN = 2500;

/** Heuristic for Citus distributed shard tables (e.g. `events_102008`). */
export function isCitusShardTableName(name: string): boolean {
  return CITUS_SHARD_TABLE_RE.test(name);
}

/**
 * Pre-indexes completion candidates once when schema metadata changes:
 * - Precomputes lowercase labels so keystroke matching avoids per-item allocations
 * - Partitions by first character for O(1) prefix bucket lookup
 * - Filters out Citus shard tables when a schema has >2,000 catalog items
 */
export function buildCompletionIndex(
  items: readonly SqlCompletionSuggestion[],
  extraItems: readonly SqlCompletionSuggestion[] = [],
): SqlCompletionIndex {
  const skipShards = items.length > LARGE_CATALOG_THRESHOLD;
  const seen = new Set<string>();
  const all: IndexedCompletionItem[] = [];
  const byFirstChar = new Map<string, IndexedCompletionItem[]>();

  const push = (item: SqlCompletionSuggestion, filterShard: boolean) => {
    if (!item.label) return;
    if (filterShard && item.kind === "table" && isCitusShardTableName(item.label)) return;
    const lower = item.label.toLowerCase();
    const key = `${item.kind}:${lower}`;
    if (seen.has(key)) return;
    seen.add(key);
    const indexed: IndexedCompletionItem = { ...item, lower };
    all.push(indexed);
    const first = lower[0] ?? "";
    let bucket = byFirstChar.get(first);
    if (!bucket) {
      bucket = [];
      byFirstChar.set(first, bucket);
    }
    bucket.push(indexed);
  };

  for (const item of items) push(item, skipShards);
  for (const item of extraItems) push(item, false);

  return { all, byFirstChar };
}

/** Fast prefix + bounded substring lookup against a pre-built completion index. */
export function queryCompletionIndex(
  index: SqlCompletionIndex,
  prefix: string,
  limit = 8,
): SqlCompletionSuggestion[] {
  const q = prefix.toLowerCase();
  if (!q) {
    const out: SqlCompletionSuggestion[] = [];
    for (const item of index.all) {
      if (item.kind === "table" || item.kind === "column") {
        out.push(item);
        if (out.length >= limit) break;
      }
    }
    return out;
  }

  const starts: SqlCompletionSuggestion[] = [];
  const bucket = index.byFirstChar.get(q[0]!) ?? [];
  for (const item of bucket) {
    if (item.lower.startsWith(q) && item.lower !== q) {
      starts.push(item);
      if (starts.length >= limit) return starts;
    }
  }

  const remaining = limit - starts.length;
  const contains: SqlCompletionSuggestion[] = [];
  const scanLimit = Math.min(index.all.length, MAX_CONTAINS_SCAN);
  for (let i = 0; i < scanLimit; i += 1) {
    const item = index.all[i]!;
    if (!item.lower.startsWith(q) && item.lower !== q && item.lower.includes(q)) {
      contains.push(item);
      if (contains.length >= remaining) break;
    }
  }
  return starts.length === 0 ? contains : [...starts, ...contains];
}

/** Detect the completion target from SQL text left of the cursor. */
export function getSqlCompletionContext(
  beforeCursor: string,
  _tables: TableInfo[],
  _schema?: string,
  _afterCursor?: string,
): SqlCompletionState | undefined {
  const match = beforeCursor.match(/([A-Za-z_][\w]*)\.([A-Za-z_][\w]*)$/);
  if (match) return { kind: "column", prefix: match[2]!, table: match[1]! };
  const word = beforeCursor.match(/([A-Za-z_][\w]*)$/);
  return word ? { kind: "table", prefix: word[1]! } : undefined;
}
