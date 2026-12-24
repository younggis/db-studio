import { describe, expect, it, vi } from "vitest";
import { GreenplumAdapter, OceanBaseAdapter } from "./distributed.js";

const result = (...rows: Record<string, unknown>[]) => ({
  columns: Object.keys(rows[0] ?? {}), rows, rowCount: rows.length,
});

describe("OceanBase MySQL tenant", () => {
  it("keeps the full login identity and includes accessible tenant metadata", async () => {
    const user = "dev@tenant#cluster";
    const adapter = new OceanBaseAdapter({ host: "localhost", port: 2881, user });
    expect(adapter["connectionOptions"]().user).toBe(user);
    const query = vi.spyOn(adapter, "query")
      .mockResolvedValueOnce(result({ databaseName: "app", serverVersion: "4" }))
      .mockResolvedValueOnce(result({ id: 21, name: "tenant" }));
    expect((await adapter.testConnection()).serverVersion).toContain("tenant");
    expect(query.mock.calls[1][0]).toContain("DBA_OB_TENANTS");
  });

  it("does not require tenant catalog privileges", async () => {
    const adapter = new OceanBaseAdapter({ host: "localhost", port: 2881, user: "app" });
    vi.spyOn(adapter, "query").mockResolvedValueOnce(result({ databaseName: "app", serverVersion: "4" }))
      .mockRejectedValueOnce(new Error("access denied"));
    expect((await adapter.testConnection()).database).toBe("app");
  });
});

describe("Greenplum distribution", () => {
  const catalog = result({ table_name: "sales", table_type: "BASE TABLE" },
    { table_name: "log", table_type: "BASE TABLE" }, { table_name: "v", table_type: "VIEW" });

  it("reads native policies and leaves views alone", async () => {
    const adapter = new GreenplumAdapter({});
    const query = vi.spyOn(adapter, "query").mockResolvedValueOnce(catalog)
      .mockResolvedValueOnce(result({ relname: "sales", policy: "DISTRIBUTED BY (id)" },
        { relname: "log", policy: "DISTRIBUTED RANDOMLY" }));
    const tables = await adapter.listTables("s", { limit: 3 });
    expect(tables.map(t => t.distribution)).toEqual(["DISTRIBUTED BY (id)", "DISTRIBUTED RANDOMLY", undefined]);
    expect(query.mock.calls[0][0]).toContain("LIMIT 3");
    expect(query.mock.calls[1][1]).toEqual(["s", ["sales", "log"]]);
    await adapter.close();
  });

  it("keeps composite key order and escapes names on GP5", async () => {
    const adapter = new GreenplumAdapter({});
    vi.spyOn(adapter, "query").mockResolvedValueOnce(catalog).mockRejectedValueOnce(new Error("missing function"))
      .mockResolvedValueOnce(result(
        { relname: "sales", attrnums: [3, 1], attnum: 1, attname: 'a"b' },
        { relname: "sales", attrnums: [3, 1], attnum: 3, attname: "c" },
        { relname: "log", attrnums: null, attnum: null, attname: null },
      ));
    const tables = await adapter.listTables();
    expect(tables.map(t => t.distribution)).toEqual(['DISTRIBUTED BY ("c", "a""b")', "DISTRIBUTED RANDOMLY", undefined]);
    await adapter.close();
  });

  it("never infers random distribution from denied access", async () => {
    const adapter = new GreenplumAdapter({});
    vi.spyOn(adapter, "query").mockResolvedValueOnce(catalog).mockRejectedValue(new Error("no access"));
    expect((await adapter.listTables()).every(t => !t.distribution)).toBe(true);
    await adapter.close();
  });
});
