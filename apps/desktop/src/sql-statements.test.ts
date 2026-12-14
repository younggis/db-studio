import { describe, expect, it } from "vitest";
import { splitSqlStatements, summarizeSqlStatement } from "./sql-statements";

describe("splitSqlStatements", () => {
  it("splits multiple simple statements separated by semicolons", () => {
    const input = `
      SELECT * FROM users LIMIT 10;
      SELECT count(*) FROM orders;
      SELECT 1
    `;
    expect(splitSqlStatements(input)).toEqual([
      "SELECT * FROM users LIMIT 10",
      "SELECT count(*) FROM orders",
      "SELECT 1",
    ]);
  });

  it("ignores semicolons inside single-quoted, double-quoted, and backtick literals", () => {
    const input = `
      SELECT 'a;b''c;d' AS s, "col;name" FROM \`tbl;1\`;
      SELECT 'tail;value'
    `;
    expect(splitSqlStatements(input)).toEqual([
      `SELECT 'a;b''c;d' AS s, "col;name" FROM \`tbl;1\``,
      `SELECT 'tail;value'`,
    ]);
  });

  it("ignores semicolons inside line and nested block comments and skips comment-only trailing blocks", () => {
    const input = `
      -- comment; with; semicolons
      SELECT 1; /* block ; /* nested ; */ comment */
      SELECT 2;
      -- trailing comment only
    `;
    expect(splitSqlStatements(input)).toEqual([
      "-- comment; with; semicolons\n      SELECT 1",
      "/* block ; /* nested ; */ comment */\n      SELECT 2",
    ]);
  });

  it("preserves PostgreSQL dollar-quoted function bodies intact", () => {
    const input = `
      CREATE FUNCTION demo() RETURNS int AS $$
      BEGIN
        RETURN 1;
      END;
      $$ LANGUAGE plpgsql;
      SELECT demo();
    `;
    const parts = splitSqlStatements(input);
    expect(parts).toHaveLength(2);
    expect(parts[0]).toContain("RETURN 1;");
    expect(parts[1]).toBe("SELECT demo()");
  });

  it("summarizes SQL into a single line tooltip", () => {
    expect(summarizeSqlStatement("  SELECT *\n  FROM   public.s217  ", 24)).toBe("SELECT * FROM public.s2…");
  });
});
