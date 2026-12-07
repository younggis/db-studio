import type { QueryResult } from "./index.js";

export interface CsvFormatOptions {
  spreadsheetSafe?: boolean;
  nullValue?: string;
  delimiter?: string;
  includeHeader?: boolean;
}

export function normalizeTextDelimiter(delimiter?: string): string {
  if (delimiter === undefined) return ",";
  const normalized = delimiter === "\\t" ? "\t" : delimiter;
  if (!normalized || /["\r\n]/.test(normalized)) {
    throw new Error("文本分隔符不能为空，且不能包含双引号或换行符。");
  }
  return normalized;
}

export function queryResultToCsv(
  result: QueryResult,
  options: CsvFormatOptions = {},
): string {
  const delimiter = normalizeTextDelimiter(options.delimiter);
  const lines: string[] = [];
  if (options.includeHeader !== false) {
    lines.push(result.columns.map((column) => csvCell(column, delimiter, options.spreadsheetSafe)).join(delimiter));
  }
  for (const row of result.rows) {
    lines.push(
      result.columns
        .map((column) => csvCell(row[column], delimiter, options.spreadsheetSafe, options.nullValue))
        .join(delimiter),
    );
  }
  return lines.join("\n");
}

function csvCell(value: unknown, delimiter: string, spreadsheetSafe = false, nullValue?: string): string {
  if (value === null || value === undefined) return nullValue ?? "";
  let text = displayCell(value);
  if (
    spreadsheetSafe &&
    typeof value === "string" &&
    /^[\t\r ]*[=+\-@]/.test(text)
  ) {
    text = `'${text}`;
  }
  const needsQuote =
    text.includes(delimiter)
    || /["\r\n]/.test(text)
    || (nullValue !== undefined && text === nullValue);
  return needsQuote
    ? `"${text.replaceAll('"', '""')}"`
    : text;
}

function displayCell(value: unknown): string {
  if (typeof value === "string") return value;
  if (value instanceof Date) return value.toISOString();
  if (typeof value === "object") return JSON.stringify(value);
  return String(value);
}

export interface TabularData {
  columns: string[];
  rows: Record<string, unknown>[];
}

export function parseTabularData(
  content: string,
  format: "csv" | "json",
  options: { nullValue?: string; delimiter?: string } = {},
): TabularData {
  if (format === "json") return parseJsonData(content);
  return parseCsvData(content, options.nullValue ?? "\\N", normalizeTextDelimiter(options.delimiter));
}

function parseJsonData(content: string): TabularData {
  let value: unknown;
  try {
    value = JSON.parse(content.replace(/^\uFEFF/, ""));
  } catch (error) {
    throw new Error(`Invalid JSON data: ${error instanceof Error ? error.message : "parse error"}`);
  }

  let columns: string[];
  let rowsValue: unknown;
  if (Array.isArray(value)) {
    rowsValue = value;
    const firstRow = value[0];
    if (isRecord(firstRow)) columns = Object.keys(firstRow);
    else if (value.length === 0) throw new Error("JSON array is empty and has no column names.");
    else throw new Error("JSON data must be an array of objects.");
  } else if (isRecord(value) && Array.isArray(value.columns) && Array.isArray(value.rows)) {
    columns = value.columns.map((column) => String(column));
    rowsValue = value.rows;
  } else {
    throw new Error("JSON data must be an array of objects or a query-result object with columns and rows.");
  }

  validateColumns(columns);
  const rawRows = rowsValue as unknown[];
  const rows = rawRows.map((row, index) => {
    if (!isRecord(row)) throw new Error(`JSON row ${index + 1} must be an object.`);
    const rowColumns = Object.keys(row);
    if (rowColumns.length !== columns.length || columns.some((column) => !Object.hasOwn(row, column))) {
      throw new Error(`JSON row ${index + 1} must contain exactly the columns: ${columns.join(", ")}.`);
    }
    return Object.fromEntries(columns.map((column) => [column, row[column]]));
  });
  return { columns, rows };
}

function parseCsvData(content: string, nullValue: string, delimiter: string): TabularData {
  if (!nullValue) throw new Error("CSV null marker must not be empty.");
  const input = content.replace(/^\uFEFF/, "");
  const records: Array<Array<{ value: string; quoted: boolean }>> = [];
  let record: Array<{ value: string; quoted: boolean }> = [];
  let field = "";
  let inQuotes = false;
  let wasQuoted = false;
  let endedAtRecordBoundary = false;

  const finishField = () => {
    record.push({ value: field, quoted: wasQuoted });
    field = "";
    wasQuoted = false;
  };
  const finishRecord = () => {
    finishField();
    records.push(record);
    record = [];
    endedAtRecordBoundary = true;
  };

  for (let index = 0; index < input.length;) {
    const character = input[index]!;
    if (inQuotes) {
      if (character === '"' && input[index + 1] === '"') {
        field += '"';
        index += 2;
      } else if (character === '"') {
        inQuotes = false;
        index += 1;
      } else {
        field += character;
        index += 1;
      }
      endedAtRecordBoundary = false;
      continue;
    }

    if (character === '"') {
      if (field.length > 0) throw new Error("CSV quotes may only begin at the start of a field.");
      inQuotes = true;
      wasQuoted = true;
      endedAtRecordBoundary = false;
      index += 1;
    } else if (input.startsWith(delimiter, index)) {
      finishField();
      endedAtRecordBoundary = false;
      index += delimiter.length;
    } else if (character === "\n" || character === "\r") {
      finishRecord();
      if (character === "\r" && input[index + 1] === "\n") index += 2;
      else index += 1;
    } else {
      field += character;
      endedAtRecordBoundary = false;
      index += 1;
    }
  }
  if (inQuotes) throw new Error("CSV contains an unterminated quoted field.");
  if (!endedAtRecordBoundary && (field.length > 0 || record.length > 0 || input.length > 0)) finishRecord();
  if (records.length === 0) throw new Error("CSV file is empty.");

  const columns = records[0]!.map((cell) => cell.value);
  validateColumns(columns);
  const rows = records.slice(1).map((cells, index) => {
    if (cells.length !== columns.length) {
      throw new Error(`CSV row ${index + 2} has ${cells.length} values; expected ${columns.length}.`);
    }
    return Object.fromEntries(columns.map((column, columnIndex) => {
      const cell = cells[columnIndex]!;
      return [column, !cell.quoted && cell.value === nullValue ? null : cell.value];
    }));
  });
  return { columns, rows };
}

function validateColumns(columns: string[]): void {
  if (columns.length === 0 || columns.some((column) => !column.trim())) {
    throw new Error("Data file must contain non-empty column names.");
  }
  if (new Set(columns).size !== columns.length) {
    throw new Error("Data file contains duplicate column names.");
  }
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}
