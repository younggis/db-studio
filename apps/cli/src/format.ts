import { queryResultToCsv, type QueryResult } from "@db-studio/shared";

export type OutputFormat = "table" | "json" | "csv" | "ndjson";

export function formatQueryResult(result: QueryResult, format: OutputFormat): string {
  if (format === "json") {
    return JSON.stringify({ columns: result.columns, rows: result.rows, rowCount: result.rowCount }, null, 2);
  }
  if (format === "ndjson") {
    return result.rows.map((row) => JSON.stringify(row)).join("\n");
  }
  if (format === "csv") {
    return queryResultToCsv(result);
  }

  const widths = result.columns.map((column) => Math.min(40, column.length));
  const rows = result.rows.map((row) =>
    result.columns.map((column, index) => {
      const value = displayCell(row[column]).replace(/\r?\n/g, "↵");
      widths[index] = Math.min(40, Math.max(widths[index] ?? 0, value.length));
      return value;
    }),
  );
  const renderRow = (cells: string[]) =>
    "| " + cells.map((cell, index) => padCell(cell, widths[index] ?? 0)).join(" | ") + " |";
  const separator = "| " + widths.map((width) => "-".repeat(width)).join(" | ") + " |";
  const output = [renderRow(result.columns), separator, ...rows.map(renderRow)];
  output.push("(" + String(result.rowCount) + " rows)");
  return output.join("\n");
}

export { writeQueryResultNdjsonStream } from "@db-studio/core";

function displayCell(value: unknown): string {
  if (value === null || value === undefined) return "NULL";
  if (typeof value === "string") return value;
  if (value instanceof Date) return value.toISOString();
  if (typeof value === "object") return JSON.stringify(value);
  return String(value);
}

function padCell(value: string, width: number): string {
  const shortened = value.length > width ? value.slice(0, Math.max(0, width - 1)) + "…" : value;
  return shortened.padEnd(width, " ");
}
