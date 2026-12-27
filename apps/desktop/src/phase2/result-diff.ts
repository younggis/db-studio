// B1: Result Pinning & Snapshot Diff
// - Order-independent primary / composite key diff
// - Duplicate key & NULL key anomaly reporting
// - Strict NULL vs empty-string distinction
// - Truncation guard: never declares missing rows as deleted when preview is truncated

export interface PinnedResultSnapshot {
  resultId: string;
  label: string;
  connectionId?: string;
  sourceSql?: string;
  capturedAt: number;
  columns: string[];
  rows: Record<string, unknown>[];
  truncated: boolean;
  totalRowCount?: number;
}

export interface SnapshotDiffOptions {
  keyColumns: string[];
  ignoredColumns?: string[];
  floatTolerance?: number;
}

export interface CellChange {
  column: string;
  before: unknown;
  after: unknown;
}

export interface RowDiffModified {
  key: string;
  beforeRowIndex: number;
  afterRowIndex: number;
  changes: CellChange[];
}

export interface KeyAnomaly {
  side: "before" | "after";
  rowIndex: number;
  reason: "null-key" | "duplicate-key";
  key?: string;
}

export interface SnapshotDiffReport {
  beforeId: string;
  afterId: string;
  keyColumns: string[];
  comparedColumns: string[];
  added: Array<{ key: string; afterRowIndex: number; row: Record<string, unknown> }>;
  removed: Array<{ key: string; beforeRowIndex: number; row: Record<string, unknown> }>;
  modified: RowDiffModified[];
  unchangedCount: number;
  anomalies: KeyAnomaly[];
  /** When true, `removed` / `added` may be incomplete due to truncated previews and must NOT be treated as full-table deletion. */
  indeterminateDueToTruncation: boolean;
  truncationWarning?: string;
}

function valuesEqual(a: unknown, b: unknown, floatTolerance: number): boolean {
  // Strict NULL / undefined vs empty string distinction
  const aNull = a === null || a === undefined;
  const bNull = b === null || b === undefined;
  if (aNull || bNull) return aNull && bNull;

  if (typeof a === "number" && typeof b === "number") {
    if (Number.isNaN(a) && Number.isNaN(b)) return true;
    return Math.abs(a - b) <= floatTolerance;
  }

  // Numeric string comparison only when tolerance > 0 and both are strictly numeric strings
  if (floatTolerance > 0) {
    const na = typeof a === "number" ? a : (typeof a === "string" && a.trim() !== "" ? Number(a) : Number.NaN);
    const nb = typeof b === "number" ? b : (typeof b === "string" && b.trim() !== "" ? Number(b) : Number.NaN);
    if (Number.isFinite(na) && Number.isFinite(nb)) {
      return Math.abs(na - nb) <= floatTolerance;
    }
  }

  if (typeof a === "object" || typeof b === "object") {
    return JSON.stringify(a) === JSON.stringify(b);
  }

  return a === b;
}

function buildCompositeKey(
  row: Record<string, unknown>,
  keyColumns: string[],
): { ok: true; key: string } | { ok: false } {
  const parts: string[] = [];
  for (const col of keyColumns) {
    const val = row[col];
    if (val === null || val === undefined) {
      return { ok: false };
    }
    // Tag type so string "" and number 0 never collide
    parts.push(`${typeof val}:${typeof val === "object" ? JSON.stringify(val) : String(val)}`);
  }
  return { ok: true, key: parts.join("\u001f") };
}

export function diffResultSnapshots(
  before: PinnedResultSnapshot,
  after: PinnedResultSnapshot,
  options: SnapshotDiffOptions,
): SnapshotDiffReport {
  if (!options.keyColumns.length) {
    throw new Error("请至少指定一个主键或联合键列用于结果对比");
  }
  const floatTolerance = Math.max(0, options.floatTolerance ?? 0);
  const ignored = new Set(options.ignoredColumns ?? []);
  const keySet = new Set(options.keyColumns);

  const allCols = Array.from(new Set([...before.columns, ...after.columns]));
  const comparedColumns = allCols.filter((c) => !ignored.has(c) && !keySet.has(c));

  const anomalies: KeyAnomaly[] = [];
  const beforeMap = new Map<string, { rowIndex: number; row: Record<string, unknown> }>();
  const afterMap = new Map<string, { rowIndex: number; row: Record<string, unknown> }>();

  before.rows.forEach((row, rowIndex) => {
    const k = buildCompositeKey(row, options.keyColumns);
    if (!k.ok) {
      anomalies.push({ side: "before", rowIndex, reason: "null-key" });
      return;
    }
    if (beforeMap.has(k.key)) {
      anomalies.push({ side: "before", rowIndex, reason: "duplicate-key", key: k.key });
      return;
    }
    beforeMap.set(k.key, { rowIndex, row });
  });

  after.rows.forEach((row, rowIndex) => {
    const k = buildCompositeKey(row, options.keyColumns);
    if (!k.ok) {
      anomalies.push({ side: "after", rowIndex, reason: "null-key" });
      return;
    }
    if (afterMap.has(k.key)) {
      anomalies.push({ side: "after", rowIndex, reason: "duplicate-key", key: k.key });
      return;
    }
    afterMap.set(k.key, { rowIndex, row });
  });

  const added: SnapshotDiffReport["added"] = [];
  const removed: SnapshotDiffReport["removed"] = [];
  const modified: RowDiffModified[] = [];
  let unchangedCount = 0;

  const indeterminateDueToTruncation = Boolean(before.truncated || after.truncated);

  for (const [key, bEntry] of beforeMap.entries()) {
    const aEntry = afterMap.get(key);
    if (!aEntry) {
      // If preview is truncated, still list in removed only when NOT truncated;
      // otherwise keep removed empty or flagged so we NEVER misreport full-table deletion.
      if (!indeterminateDueToTruncation) {
        removed.push({ key, beforeRowIndex: bEntry.rowIndex, row: bEntry.row });
      }
      continue;
    }
    const changes: CellChange[] = [];
    for (const col of comparedColumns) {
      const bv = bEntry.row[col];
      const av = aEntry.row[col];
      if (!valuesEqual(bv, av, floatTolerance)) {
        changes.push({ column: col, before: bv, after: av });
      }
    }
    if (changes.length > 0) {
      modified.push({
        key,
        beforeRowIndex: bEntry.rowIndex,
        afterRowIndex: aEntry.rowIndex,
        changes,
      });
    } else {
      unchangedCount += 1;
    }
  }

  for (const [key, aEntry] of afterMap.entries()) {
    if (!beforeMap.has(key) && !indeterminateDueToTruncation) {
      added.push({ key, afterRowIndex: aEntry.rowIndex, row: aEntry.row });
    }
  }

  const truncationWarning = indeterminateDueToTruncation
    ? "至少一侧快照为截断预览结果，已禁止将未出现记录判定为全表删除/新增，仅对比双侧共同命中的主键记录。"
    : undefined;

  return {
    beforeId: before.resultId,
    afterId: after.resultId,
    keyColumns: [...options.keyColumns],
    comparedColumns,
    added,
    removed,
    modified,
    unchangedCount,
    anomalies,
    indeterminateDueToTruncation,
    truncationWarning,
  };
}

export function diffReportToMarkdown(report: SnapshotDiffReport): string {
  const lines: string[] = [
    `# 查询结果差异报告`,
    ``,
    `- 主键列：\`${report.keyColumns.join(", ")}\``,
    `- 新增：${report.added.length} · 删除：${report.removed.length} · 修改：${report.modified.length} · 未变化：${report.unchangedCount}`,
    `- 异常键记录（空键/重复键）：${report.anomalies.length}`,
  ];
  if (report.truncationWarning) {
    lines.push(``, `> **注意**：${report.truncationWarning}`);
  }
  if (report.modified.length > 0) {
    lines.push(``, `## 修改明细（前 50 条）`, ``, `| 主键 | 字段 | 修复前 | 修复后 |`, `| --- | --- | --- | --- |`);
    for (const m of report.modified.slice(0, 50)) {
      for (const ch of m.changes) {
        lines.push(`| ${m.key} | ${ch.column} | ${String(ch.before ?? "NULL")} | ${String(ch.after ?? "NULL")} |`);
      }
    }
  }
  return lines.join("\n");
}
