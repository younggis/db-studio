import { describe, expect, it } from "vitest";
import {
  DuckDbAdapter,
  duckdbConfigFromEnvironment,
  interpolateDuckDbParameters,
} from "./duckdb.js";

describe("duckdb in-process adapter (@duckdb/node-api)", () => {
  it("reads DuckDB config from environment", () => {
    expect(() => duckdbConfigFromEnvironment({})).toThrow("DBSTUDIO_DUCKDB_PATH");
    expect(
      duckdbConfigFromEnvironment({
        DBSTUDIO_DUCKDB_PATH: "  ./analytics.duckdb  ",
        DBSTUDIO_DUCKDB_READ_ONLY: "true",
      }),
    ).toEqual({
      path: "./analytics.duckdb",
      readOnly: true,
    });
  });

  it("interpolates positional parameters outside strings, identifiers, and comments", () => {
    const sql = `SELECT '?' AS lit, "col?" AS id -- ? comment\nFROM items WHERE name = ? AND active = ? AND score >= ?;`;
    expect(interpolateDuckDbParameters(sql, ["O'Brien", true, 42.5])).toBe(
      `SELECT '?' AS lit, "col?" AS id -- ? comment\nFROM items WHERE name = 'O''Brien' AND active = TRUE AND score >= 42.5;`,
    );
    expect(() => interpolateDuckDbParameters("SELECT ? , ?", [1])).toThrow("Missing DuckDB parameter");
    expect(() => interpolateDuckDbParameters("SELECT ?", [1, 2])).toThrow("Too many DuckDB parameters");
  });

  it("connects in-process and persists :memory: state across queries", async () => {
    const adapter = new DuckDbAdapter({ path: ":memory:" });
    try {
      const info = await adapter.testConnection();
      expect(info.database).toBe("memory");
      expect(info.serverVersion).toMatch(/^v\d+/);

      await adapter.query("CREATE TABLE metrics (id INTEGER, label VARCHAR, val DOUBLE);");
      await adapter.query("INSERT INTO metrics VALUES (?, ?, ?), (?, ?, ?);", [
        1, "alpha", 10.5,
        2, "beta", 20.25,
      ]);

      const tables = await adapter.listTables("main");
      expect(tables.some((t) => t.name === "metrics" && t.type === "table")).toBe(true);

      const cols = await adapter.getTableColumns("metrics", "main");
      expect(cols.map((c) => c.name)).toEqual(["id", "label", "val"]);

      const res = await adapter.query("SELECT id, label, val FROM metrics ORDER BY id;");
      expect(res.rowCount).toBe(2);
      expect(res.rows).toEqual([
        { id: 1, label: "alpha", val: 10.5 },
        { id: 2, label: "beta", val: 20.25 },
      ]);
    } finally {
      await adapter.close();
    }
  });

  it("rejects empty paths and unsupported row editing", async () => {
    expect(() => new DuckDbAdapter({ path: "   " })).toThrow("cannot be empty");
    const adapter = new DuckDbAdapter({ path: ":memory:" });
    await expect(adapter.updateRows([])).rejects.toThrow("does not support transactional row-level editing");
    await expect(adapter.createTable("t", [{ name: "id", type: "integer" }])).rejects.toThrow(
      "does not support the relational table importer",
    );
  });
});
