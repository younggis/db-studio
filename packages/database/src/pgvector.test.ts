import { expect, it, vi } from "vitest";
import { PostgresAdapter } from "./postgres.js";

it("discovers vector OIDs per database and preserves duplicate aliases and raw values", async () => {
  const adapter = new PostgresAdapter({});
  const client = {
    release: vi.fn(),
    query: vi.fn()
      .mockResolvedValueOnce({ rows: [{ pid: 7 }] })
      .mockResolvedValueOnce({
        fields: [
          { name: "v", dataTypeID: 17123, dataTypeModifier: 2 },
          { name: "v", dataTypeID: 25, dataTypeModifier: -1 },
          { name: "z", dataTypeID: 17123, dataTypeModifier: -1 },
        ],
        rows: [["[1,2]", "[1,2]", null]], rowCount: 1,
      })
      .mockResolvedValueOnce({ rows: [{ oid: 17123 }] }),
  };
  vi.spyOn(adapter["pool"], "connect").mockResolvedValue(client as never);
  const result = await adapter.query("select v, v::text, z from t");
  expect(client.query.mock.calls[2][1]).toEqual([[17123]]);
  expect(result.columnMetadata).toEqual([
    { name: "v", dataType: "vector(2)" }, { name: "v_1" }, { name: "z", dataType: "vector" },
  ]);
  expect(result.rows[0].v).toBe("[1,2]");
  expect(client.release).toHaveBeenCalled();
  await adapter.close();
});
