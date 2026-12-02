import { describe, expect, it } from "vitest";
import { buildSelectQuery } from "./query-builder.js";

describe("buildSelectQuery", () => {
  it("quotes selected identifiers and emits filter, order, and limit as a draft", () => {
    expect(buildSelectQuery({
      engine: "postgres", schema: "odd schema", table: "odd\"table", columns: ["id", "display\"name"],
      where: "status = 'active'", orderBy: "display\"name", orderDirection: "DESC", limit: 50,
    })).toBe([
      'SELECT "id", "display""name"',
      'FROM "odd schema"."odd""table"',
      "WHERE status = 'active'",
      'ORDER BY "display""name" DESC',
      "LIMIT 50",
      ";",
    ].join("\n"));
  });

  it("uses dialect-specific row limits", () => {
    expect(buildSelectQuery({ engine: "sqlserver", schema: "dbo", table: "users", columns: ["id"], limit: 8 }))
      .toContain("SELECT TOP (8) [id]");
    expect(buildSelectQuery({ engine: "oracle", schema: "APP", table: "users", columns: ["id"], limit: 8 }))
      .toContain("FETCH FIRST 8 ROWS ONLY");
  });

  it("requires a table, at least one field, and a safe positive limit", () => {
    expect(() => buildSelectQuery({ engine: "postgres", schema: "public", table: "", columns: ["id"] })).toThrow("请选择一张表");
    expect(() => buildSelectQuery({ engine: "postgres", schema: "public", table: "users", columns: [] })).toThrow("至少选择一个字段");
    expect(() => buildSelectQuery({ engine: "postgres", schema: "public", table: "users", columns: ["id"], limit: 1.5 })).toThrow("大于 0 的整数");
  });
});
