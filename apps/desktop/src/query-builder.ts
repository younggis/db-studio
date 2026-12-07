import type { DatabaseEngine } from "@db-studio/shared";
import { quoteIdentifier, quoteQualifiedTable } from "./table-data-edit.js";

export interface SelectQueryBuilderInput {
  engine: DatabaseEngine;
  schema: string;
  table: string;
  columns: string[];
  where?: string;
  orderBy?: string;
  orderDirection?: "ASC" | "DESC";
  limit?: number;
}

/** Builds a reviewable SELECT draft; callers must never execute this automatically. */
export function buildSelectQuery(input: SelectQueryBuilderInput): string {
  const columns = input.columns.filter(Boolean);
  if (!input.table.trim()) throw new Error("请选择一张表。");
  if (!columns.length) throw new Error("至少选择一个字段。");

  const limit = input.limit;
  if (limit !== undefined && (!Number.isSafeInteger(limit) || limit < 1)) {
    throw new Error("行数上限必须是大于 0 的整数。");
  }

  const top = input.engine === "sqlserver" && limit !== undefined ? ` TOP (${limit})` : "";
  const lines = [
    `SELECT${top} ${columns.map((column) => quoteIdentifier(input.engine, column)).join(", ")}`,
    `FROM ${quoteQualifiedTable(input.engine, input.schema, input.table)}`,
  ];
  const where = input.where?.trim();
  if (where) lines.push(`WHERE ${where}`);
  const orderBy = input.orderBy?.trim();
  if (orderBy) lines.push(`ORDER BY ${quoteIdentifier(input.engine, orderBy)} ${input.orderDirection === "DESC" ? "DESC" : "ASC"}`);
  if (limit !== undefined && input.engine !== "sqlserver") {
    if (input.engine === "oracle") {
      return `SELECT *\nFROM (\n  ${lines.join("\n  ")}\n)\nWHERE ROWNUM <= ${limit}\n;`;
    }
    lines.push(`LIMIT ${limit}`);
  }
  return `${lines.join("\n")}\n;`;
}
