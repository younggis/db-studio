// B4: Local File Query & Multi-Source Join
// Supports local CSV/TSV/JSON/GeoJSON parsing with type inference, encoding/skip diagnostics,
// memory/row budget abort, and local hash-join with database query results without pre-creating tables.

export type InferredColumnType = "integer" | "number" | "boolean" | "date" | "string" | "null";

export interface LocalFileDataset {
  name: string;
  format: "csv" | "tsv" | "json" | "geojson";
  columns: string[];
  inferredTypes: Record<string, InferredColumnType>;
  rows: Record<string, unknown>[];
  skippedRows: number;
  encodingWarnings: string[];
  truncatedByBudget: boolean;
}

export interface LocalParseOptions {
  maxRows?: number;
  delimiter?: string;
  signal?: AbortSignal;
}

function inferValue(raw: string): { value: unknown; type: InferredColumnType } {
  const trimmed = raw.trim();
  if (trimmed === "" || trimmed.toLowerCase() === "null") {
    return { value: null, type: "null" };
  }
  if (trimmed === "true" || trimmed === "false") {
    return { value: trimmed === "true", type: "boolean" };
  }
  if (/^-?\d+$/.test(trimmed)) {
    const n = Number(trimmed);
    if (Number.isSafeInteger(n)) return { value: n, type: "integer" };
  }
  if (/^-?\d+\.\d+$/.test(trimmed)) {
    const n = Number(trimmed);
    if (Number.isFinite(n)) return { value: n, type: "number" };
  }
  if (/^\d{4}-\d{2}-\d{2}/.test(trimmed)) {
    return { value: trimmed, type: "date" };
  }
  return { value: raw, type: "string" };
}

function mergeTypes(a: InferredColumnType, b: InferredColumnType): InferredColumnType {
  if (a === "null") return b;
  if (b === "null") return a;
  if (a === b) return a;
  if ((a === "integer" && b === "number") || (a === "number" && b === "integer")) return "number";
  return "string";
}

function parseCsvLine(line: string, delimiter: string): string[] {
  const fields: string[] = [];
  let current = "";
  let inQuotes = false;
  for (let i = 0; i < line.length; i++) {
    const ch = line[i]!;
    if (inQuotes) {
      if (ch === '"' && line[i + 1] === '"') {
        current += '"';
        i += 1;
      } else if (ch === '"') {
        inQuotes = false;
      } else {
        current += ch;
      }
    } else if (ch === '"') {
      inQuotes = true;
    } else if (ch === delimiter) {
      fields.push(current);
      current = "";
    } else {
      current += ch;
    }
  }
  fields.push(current);
  return fields;
}

export function parseCsvToDataset(
  name: string,
  text: string,
  options?: LocalParseOptions,
): LocalFileDataset {
  const maxRows = options?.maxRows ?? 50_000;
  const delimiter = options?.delimiter ?? (name.toLowerCase().endsWith(".tsv") ? "\t" : ",");
  const encodingWarnings: string[] = [];

  if (text.includes("\uFFFD")) {
    encodingWarnings.push("检测到替换字符 (U+FFFD)，源文件可能不是 UTF-8 编码（建议检查 GBK/GB18030）");
  }

  const lines = text.replace(/^\uFEFF/, "").split(/\r?\n/).filter((l) => l.length > 0);
  if (lines.length === 0) {
    return {
      name,
      format: delimiter === "\t" ? "tsv" : "csv",
      columns: [],
      inferredTypes: {},
      rows: [],
      skippedRows: 0,
      encodingWarnings,
      truncatedByBudget: false,
    };
  }

  const columns = parseCsvLine(lines[0]!, delimiter).map((c, i) => c.trim() || `col_${i + 1}`);
  const inferredTypes: Record<string, InferredColumnType> = {};
  for (const col of columns) inferredTypes[col] = "null";

  const rows: Record<string, unknown>[] = [];
  let skippedRows = 0;
  let truncatedByBudget = false;

  for (let i = 1; i < lines.length; i++) {
    if (options?.signal?.aborted) {
      throw new Error("本地文件解析已中止");
    }
    if (rows.length >= maxRows) {
      truncatedByBudget = true;
      break;
    }
    const parts = parseCsvLine(lines[i]!, delimiter);
    if (parts.length !== columns.length) {
      skippedRows += 1;
      continue;
    }
    const row: Record<string, unknown> = {};
    for (let c = 0; c < columns.length; c++) {
      const col = columns[c]!;
      const inferred = inferValue(parts[c]!);
      row[col] = inferred.value;
      inferredTypes[col] = mergeTypes(inferredTypes[col]!, inferred.type);
    }
    rows.push(row);
  }

  return {
    name,
    format: delimiter === "\t" ? "tsv" : "csv",
    columns,
    inferredTypes,
    rows,
    skippedRows,
    encodingWarnings,
    truncatedByBudget,
  };
}

export interface MultiSourceJoinOptions {
  leftKey: string;
  rightKey: string;
  joinType: "inner" | "left";
  rightPrefix?: string;
}

/**
 * Joins a database query result (left) with a local file dataset (right) in memory.
 */
export function joinLocalWithQueryResult(
  leftRows: Record<string, unknown>[],
  leftColumns: string[],
  rightDataset: LocalFileDataset,
  options: MultiSourceJoinOptions,
): { columns: string[]; rows: Record<string, unknown>[] } {
  const prefix = options.rightPrefix ?? "file_";
  const rightIndex = new Map<string, Record<string, unknown>[]>();
  for (const r of rightDataset.rows) {
    const kv = r[options.rightKey];
    if (kv === null || kv === undefined) continue;
    const key = String(kv);
    const bucket = rightIndex.get(key) ?? [];
    bucket.push(r);
    rightIndex.set(key, bucket);
  }

  const leftColSet = new Set(leftColumns);
  const rightMappedCols = rightDataset.columns.map((c) => ({
    orig: c,
    out: leftColSet.has(c) ? `${prefix}${c}` : c,
  }));
  const columns = [...leftColumns, ...rightMappedCols.map((c) => c.out)];
  const rows: Record<string, unknown>[] = [];

  for (const l of leftRows) {
    const kv = l[options.leftKey];
    const matches = kv !== null && kv !== undefined ? rightIndex.get(String(kv)) : undefined;
    if (matches && matches.length > 0) {
      for (const r of matches) {
        const merged: Record<string, unknown> = { ...l };
        for (const col of rightMappedCols) {
          merged[col.out] = r[col.orig];
        }
        rows.push(merged);
      }
    } else if (options.joinType === "left") {
      const merged: Record<string, unknown> = { ...l };
      for (const col of rightMappedCols) {
        merged[col.out] = null;
      }
      rows.push(merged);
    }
  }

  return { columns, rows };
}
