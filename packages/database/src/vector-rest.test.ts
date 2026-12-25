import { afterEach, expect, it, vi } from "vitest";
import { VectorRestAdapter } from "./vector-rest.js";

const q = new VectorRestAdapter({ engine: "qdrant", host: "localhost", password: "secret" });
const m = new VectorRestAdapter({ engine: "milvus", host: "localhost", user: "db", password: "pw", database: "vectors" });
const ok = (result: unknown) => Response.json({ status: "ok", result });
const success = (data: unknown) => Response.json({ code: 0, data });
afterEach(() => vi.unstubAllGlobals());

it("lists Qdrant collections, named fields, sampled payload and indexes", async () => {
  const info = {
    config: { params: { vectors: { title: { size: 2, distance: "Cosine" } } } },
    payload_schema: { rating: { data_type: "integer" } },
  };
  const points = { points: [{ payload: { city: "Chengdu" } }] };
  const request = vi.fn().mockResolvedValueOnce(ok({ collections: [{ name: "places" }] }))
    .mockResolvedValueOnce(ok(info)).mockResolvedValueOnce(ok(points))
    .mockResolvedValueOnce(ok(info)).mockResolvedValueOnce(ok(points));
  vi.stubGlobal("fetch", request);
  expect(await q.listTables()).toEqual([{ name: "places", schema: "Collections", type: "table" }]);
  expect(await q.getTableColumns("places")).toMatchObject([
    { name: "title", dataType: "vector(2)", comment: "Cosine" },
    { name: "rating", dataType: "integer" }, { name: "city", dataType: "string" },
  ]);
  expect(await q.getTableIndexes("places")).toMatchObject([{ name: "rating" }]);
});

it("passes Qdrant filters and preserves payload, score and vector dimensions", async () => {
  const request = vi.fn().mockResolvedValue(ok({ points: [
    { id: 42, score: 0.9, payload: { location: { lat: 30, lon: 104 } }, vector: [1, 2] },
  ] }));
  vi.stubGlobal("fetch", request);
  const result = await q.query(JSON.stringify({ collection: "places", query: [1, 2], filter: { must: [] } }));
  const [url, init] = request.mock.calls[0];
  expect(url).toBe("http://localhost:6333/collections/places/points/query");
  expect(init.headers["api-key"]).toBe("secret");
  expect(JSON.parse(init.body)).toMatchObject({ query: [1, 2], filter: { must: [] }, with_payload: true });
  expect(result.rows[0]).toMatchObject({ id: 42, score: 0.9, geometry: "POINT(104 30)" });
  expect(result.columnMetadata).toContainEqual({ name: "vector", dataType: "vector(2)" });
});

it("reads Milvus v2 field definitions and distance metrics", async () => {
  vi.stubGlobal("fetch", vi.fn().mockResolvedValueOnce(success(["places"])).mockResolvedValueOnce(success({
    fields: [{ name: "embedding", type: "FloatVector(128)" }],
    indexes: [{ fieldName: "embedding", indexName: "idx", metricType: "L2" }],
  })));
  expect(await m.listTables()).toMatchObject([{ name: "places" }]);
  expect(await m.getTableColumns("places")).toMatchObject([{ name: "embedding", dataType: "vector(128)", comment: "L2" }]);
});

it("scopes Milvus search and filter requests to the configured database", async () => {
  const request = vi.fn().mockResolvedValueOnce(success([{ distance: 0.2, wkt: "POINT(10 20)" }]))
    .mockResolvedValueOnce(success([]));
  vi.stubGlobal("fetch", request);
  const result = await m.query(JSON.stringify({ collection: "docs", data: [[1, 2]], dbName: "other" }));
  expect(result.rows[0]).toMatchObject({ score: 0.2, geometry: "POINT(10 20)" });
  const [url, init] = request.mock.calls[0];
  expect(url).toBe("http://localhost:19530/v2/vectordb/entities/search");
  expect(init.headers.Authorization).toBe("Bearer db:pw");
  expect(JSON.parse(init.body)).toMatchObject({ dbName: "vectors", collectionName: "docs" });
  await m.query('{"collection":"docs","filter":"id > 1"}');
  expect(request.mock.calls[1][0]).toContain("/entities/query");
});

it("rejects malformed endpoints and application errors", async () => {
  const request = vi.fn().mockResolvedValueOnce(Response.json({ code: 1, message: "unknown field" }))
    .mockResolvedValueOnce(Response.json({ status: { error: "bad filter" } }));
  vi.stubGlobal("fetch", request);
  await expect(q.query('{"collection":".."}')).rejects.toThrow("collection");
  await expect(m.readTable("docs")).rejects.toThrow("unknown field");
  await expect(q.readTable("docs")).rejects.toThrow("bad filter");
  expect(request).toHaveBeenCalledTimes(2);
});
