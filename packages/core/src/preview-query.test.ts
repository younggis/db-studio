import { describe, expect, it } from "vitest";
import { boundedPreviewSql } from "./preview-query.js";
import { CoreService } from "./index.js";

describe("query preview boundaries", () => {
  it("limits a single read using the engine syntax", () => {
    expect(boundedPreviewSql("postgres", "SELECT * FROM t;")).toMatch(/LIMIT 1001$/);
    expect(boundedPreviewSql("sqlserver", "SELECT * FROM t")).toMatch(/^SELECT TOP \(1001\)/);
    expect(boundedPreviewSql("oracle", "SELECT * FROM t")).toMatch(/FETCH FIRST 1001 ROWS ONLY$/);
  });

  it("leaves writes, locking, calls, batches and explicit limits intact", () => {
    for (const sql of ["SELECT * INTO target FROM t", "SELECT * FROM t FOR UPDATE",
      "SELECT nextval('s')", "SELECT * FROM t; DROP TABLE t", "SELECT touch_row(id) FROM t",
      "SELECT * FROM t LIMIT 42", "SELECT * FROM t OFFSET 5", "WITH x AS (DELETE FROM t) SELECT 1",
      "UPDATE t SET n=0 RETURNING n", "SELECT * FROM t -- comment"]) {
      expect(boundedPreviewSql("postgres", sql)).toBeUndefined();
    }
  });

  it("keeps full query and collector counts independent of the grid probe", async () => {
    const db = CoreService.fromSqliteConfig({ path: ":memory:" });
    const sql = "SELECT value FROM json_each(?)";
    const params = [JSON.stringify(Array.from({ length: 2010 }, (_, i) => i))];
    const grid = await db.query(sql, params, {preview: true});
    expect(grid.preview?.hasMore).toBe(true);
    expect(grid.rowCount).toBe(1000);
    expect((await db.query(sql, params)).rows).toHaveLength(2010);
    let count = 0;
    await db.query(sql, params, {preview: true, rowCollector: { add() { count++; }, reset() { count = 0; } }});
    expect(count).toBe(2010);
  });
});
