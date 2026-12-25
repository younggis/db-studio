import { afterEach, describe, expect, it, vi } from "vitest";
import { TdengineAdapter } from "./tdengine.js";

const data = (names: string[], rows: unknown[][]) => Response.json({
  code: 0, column_meta: names.map(name => [name, "VARCHAR", 10]), data: rows, rows: rows.length,
});

describe("TDengine REST", () => {
  const db = new TdengineAdapter({ host: "localhost", user: "user", password: "pw", database: "db", ssl: true });
  afterEach(() => { vi.unstubAllGlobals(); });

  it("sends raw SQL to the database endpoint with Basic authentication and blocks redirects", async () => {
    const post = vi.fn().mockResolvedValue(data(["ts", "ts"], [["t", 2]]));
    vi.stubGlobal("fetch", post);
    expect((await db.query("select * from meters")).rows).toEqual([{ ts: "t", ts_1: 2 }]);
    expect(post).toHaveBeenCalledWith("https://localhost:6041/rest/sql/db", expect.objectContaining({
      method: "POST", body: "select * from meters", redirect: "error",
      headers: expect.objectContaining({ Authorization: "Basic dXNlcjpwdw==" }),
    }));
  });

  it("maps stables, child and ordinary tables", async () => {
    vi.stubGlobal("fetch", vi.fn().mockResolvedValueOnce(data(["stable_name"], [["meters"]]))
      .mockResolvedValueOnce(data(["table_name", "stable_name"], [["meter1", "meters"], ["temp", null]])));
    expect(await db.listTables()).toMatchObject([
      { name: "meters", timeSeriesKind: "stable" },
      { name: "meter1", stableName: "meters", timeSeriesKind: "child" },
      { name: "temp", timeSeriesKind: "normal" },
    ]);
  });

  it("honors row and cell preview limits", async () => {
    vi.stubGlobal("fetch", vi.fn().mockResolvedValue(data(["a"], [["x".repeat(80000)], ...Array(1000).fill([2])])));
    const result = await db.query("select a from t", [], { preview: true });
    expect(result.rows).toHaveLength(1000);
    expect(result.preview).toMatchObject({ omittedRows: 1, omittedCells: 1 });
  });

  it("propagates HTTP, SQL and metadata errors", async () => {
    vi.stubGlobal("fetch", vi.fn()
      .mockResolvedValueOnce(new Response("", { status: 401 }))
      .mockResolvedValueOnce(Response.json({ code: 99, desc: "bad SQL" }))
      .mockResolvedValueOnce(Response.json({ code: 0, data: [] })));
    await expect(db.query("test")).rejects.toThrow("401");
    await expect(db.query("test")).rejects.toThrow("bad SQL");
    await expect(db.query("test")).rejects.toThrow("metadata");
  });
});
