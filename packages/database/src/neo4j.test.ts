import { afterEach, describe, expect, it, vi } from "vitest";
import { GRAPH_WEB_NODE_LIMIT } from "@db-studio/shared";
import { Neo4jAdapter, escapeCypherIdentifier, graphFromCypherRows, isCypherDestructive } from "./neo4j.js";

const neo4j = () => new Neo4jAdapter({ host: "127.0.0.1", port: 7474, user: "neo4j", password: "s3cr3t", database: "movies" });
const response = (results: unknown[] = [], errors: unknown[] = []) => Response.json({ results, errors });
const statementResult = (columns: string[], data: unknown[]) => ({ columns, data });

afterEach(() => vi.unstubAllGlobals());

describe("Neo4jAdapter", () => {
  it("uses Basic auth and the configured database on the transactional Cypher endpoint", async () => {
    const fetchMock = vi.fn()
      .mockResolvedValueOnce(response([statementResult(["ok"], [{ row: [1] }])]))
      .mockResolvedValueOnce(response([statementResult(["version"], [{ row: ["5.26.0"] }])]))
      .mockResolvedValueOnce(response([statementResult(["n"], [{ row: [{ id: "4:x:1", labels: ["A"], properties: {} }] }])]));
    vi.stubGlobal("fetch", fetchMock);
    const adapter = neo4j();
    const info = await adapter.testConnection();
    expect(info).toEqual({ database: "movies", serverVersion: "Neo4j 5.26.0" });
    const [url, init] = fetchMock.mock.calls[0] as [string, RequestInit];
    expect(url).toBe("http://127.0.0.1:7474/db/movies/tx/commit");
    expect(init.method).toBe("POST");
    expect(init.headers?.Authorization).toBe("Basic " + Buffer.from("neo4j:s3cr3t").toString("base64"));
    expect(JSON.parse(String(init.body))).toMatchObject({
      statements: [{ statement: "RETURN 1 AS ok", parameters: {}, resultDataContents: ["row"] }],
    });
    expect(String(init.body)).not.toContain("s3cr3t");
    await adapter.query("MATCH (n) RETURN n");
    expect(JSON.parse(String((fetchMock.mock.calls[2] as [string, RequestInit])[1].body))).toMatchObject({
      statements: [{ statement: "MATCH (n) RETURN n", parameters: {}, resultDataContents: ["row", "graph"] }],
    });
  });

  it("browses Labels, Relationship Types, Property Keys, Indexes and Constraints", async () => {
    const fetchMock = vi.fn(async (_url: string, init: RequestInit) => {
      const { statement } = JSON.parse(String(init.body)).statements[0] as { statement: string };
      if (statement.includes("db.labels()")) return response([statementResult(["label"], [{ row: ["Person"] }, { row: ["Place"] }])]);
      if (statement.includes("db.relationshipTypes()")) return response([statementResult(["relationshipType"], [{ row: ["KNOWS"] }])]);
      if (statement.includes("db.propertyKeys()")) return response([statementResult(["propertyKey"], [{ row: ["name"] }, { row: ["lat"] }])]);
      if (statement.includes("SHOW INDEXES")) return response([statementResult(["name", "labelsOrTypes", "properties", "type", "uniqueness"], [
        { row: ["person_name", ["Person"], ["name"], "RANGE", "UNIQUE"] },
      ])]);
      if (statement.includes("SHOW CONSTRAINTS")) return response([statementResult(["name", "type", "labelsOrTypes", "properties"], [
        { row: ["person_id", "UNIQUENESS", ["Person"], ["id"]] },
      ])]);
      if (statement.includes("keys(n)")) return response([statementResult(["name"], [{ row: ["name"] }, { row: ["lon"] }])]);
      if (statement.includes("keys(r)")) return response([statementResult(["name"], [{ row: ["since"] }])]);
      return response();
    });
    vi.stubGlobal("fetch", fetchMock);
    const adapter = neo4j();
    expect(await adapter.listSchemas()).toEqual(["Labels", "Relationship Types", "Property Keys", "Indexes", "Constraints"]);
    expect(await adapter.listTables("Labels")).toMatchObject([{ name: "Person" }, { name: "Place" }]);
    expect(await adapter.listTables("Relationship Types")).toMatchObject([{ name: "KNOWS" }]);
    expect(await adapter.listTables("Property Keys")).toMatchObject([{ name: "name" }, { name: "lat" }]);
    expect(await adapter.listTables("Indexes")).toMatchObject([{ name: "person_name", comment: expect.stringContaining("UNIQUE") }]);
    expect(await adapter.listTables("Constraints")).toMatchObject([{ name: "person_id", comment: expect.stringContaining("Person(id)") }]);
    expect(await adapter.getTableColumns("Person", "Labels")).toMatchObject([{ name: "name" }, { name: "lon" }]);
    expect(await adapter.getTableColumns("KNOWS", "Relationship Types")).toMatchObject([{ name: "since" }]);
    expect(await adapter.getTableIndexes("Person", "Labels")).toMatchObject([{ name: "person_name", unique: true, columns: ["name"] }]);
    expect(await adapter.getTableIndexes("Place", "Labels")).toEqual([]);
  });

  it("falls back to db.indexes() and db.constraints() on older servers", async () => {
    const fetchMock = vi.fn(async (_url: string, init: RequestInit) => {
      const { statement } = JSON.parse(String(init.body)).statements[0] as { statement: string };
      if (statement.includes("SHOW INDEXES") || statement.includes("SHOW CONSTRAINTS")) {
        return response([], [{ code: "Neo.ClientError.Statement.SyntaxError", message: "Unsupported" }]);
      }
      if (statement.includes("db.indexes()")) return response([statementResult(["name", "labelsOrTypes", "properties", "type", "uniqueness"], [
        { row: ["legacy_idx", ["Person"], ["name"], "BTREE", false] },
      ])]);
      if (statement.includes("db.constraints()")) return response([statementResult(["name", "description"], [
        { row: ["legacy_constraint", "CONSTRAINT ON (p:Person) ASSERT p.id IS UNIQUE"] },
      ])]);
      return response();
    });
    vi.stubGlobal("fetch", fetchMock);
    const adapter = neo4j();
    expect(await adapter.listIndexes()).toMatchObject([{ name: "legacy_idx", columns: ["name"] }]);
    expect(await adapter.listTables("Constraints")).toMatchObject([{ name: "legacy_constraint" }]);
  });

  it("normalizes graph segment integer IDs and drops dangling edges while preserving table rows", async () => {
    const fetchMock = vi.fn().mockResolvedValue(response([statementResult(["n", "r", "m"], [
      {
        row: [{ id: 1 }, { id: 10, type: "KNOWS", start: 1, end: 2 }, { id: 2 }],
        graph: {
          nodes: [
            { id: 1, elementId: "4:abc:1", labels: ["Person"], properties: { name: "Ada", lon: 104.06, lat: 30.67 } },
            { id: 2, elementId: "4:abc:2", labels: ["Place"], properties: { name: "Chengdu", coordinates: "POINT(104.06 30.67)" } },
            { id: 1, elementId: "4:abc:1", labels: ["Person"], properties: { name: "Ada" } },
          ],
          relationships: [
            { id: 10, elementId: "5:abc:10", type: "LIVES_IN", startNode: 1, endNode: 2, properties: { since: 2020 } },
            { id: 11, type: "MISSING", startNode: 1, endNode: 999, properties: {} },
          ],
        },
      },
    ])]));
    vi.stubGlobal("fetch", fetchMock);
    const result = await neo4j().query("MATCH (n)-[r]->(m) RETURN n, r, m");
    expect(result.columns).toEqual(["n", "r", "m"]);
    expect(result.rows).toHaveLength(1);
    expect(result.graph?.nodes.map((node) => node.id)).toEqual(["4:abc:1", "4:abc:2"]);
    expect(result.graph?.edges).toMatchObject([{
      id: "5:abc:10", type: "LIVES_IN", source: "4:abc:1", target: "4:abc:2", properties: { since: 2020 },
    }]);
  });

  it("extracts graph from row fallback when the graph segment is absent", async () => {
    const fetchMock = vi.fn().mockResolvedValue(response([statementResult(["n", "r", "m"], [
      {
        row: [
          { elementId: "4:x:1", id: 1, labels: ["Person"], properties: { name: "A" } },
          { elementId: "5:x:9", type: "KNOWS", start: 1, end: "4:x:2", properties: { weight: 3 } },
          { elementId: "4:x:2", labels: ["Person"], properties: { name: "B" } },
        ],
      },
    ])]));
    vi.stubGlobal("fetch", fetchMock);
    const result = await neo4j().query("MATCH (n)-[r]->(m) RETURN n, r, m");
    expect(result.graph?.nodes.map((node) => node.id)).toEqual(["4:x:1", "4:x:2"]);
    expect(result.graph?.edges).toMatchObject([{ source: "4:x:1", target: "4:x:2", type: "KNOWS", properties: { weight: 3 } }]);
    expect(graphFromCypherRows(["n"], [{ n: { id: "4:only:1", labels: ["Solo"], properties: {} } }])?.nodes)
      .toMatchObject([{ id: "4:only:1", labels: ["Solo"] }]);
  });

  it("caps oversized graphs and flags truncation", async () => {
    const nodes = Array.from({ length: GRAPH_WEB_NODE_LIMIT + 25 }, (_, index) => ({
      id: `4:x:${index}`, labels: ["Item"], properties: { index },
    }));
    const fetchMock = vi.fn().mockResolvedValue(response([statementResult(["n"], nodes.map((node) => ({ row: [node] })))]));
    vi.stubGlobal("fetch", fetchMock);
    const result = await neo4j().query("MATCH (n:Item) RETURN n");
    expect(result.graph?.nodes).toHaveLength(GRAPH_WEB_NODE_LIMIT);
    expect(result.graph?.truncated).toBe(true);
    expect(result.rowCount).toBe(GRAPH_WEB_NODE_LIMIT + 25);
  });

  it("reports HTTP auth failures and Neo4j business errors without leaking credentials", async () => {
    vi.stubGlobal("fetch", vi.fn().mockResolvedValueOnce(new Response("Unauthorized", { status: 401 })));
    await expect(neo4j().query("RETURN 1")).rejects.toThrow("Neo4j HTTP 401");
    vi.stubGlobal("fetch", vi.fn().mockResolvedValueOnce(response([], [
      { code: "Neo.ClientError.Statement.SyntaxError", message: "Invalid syntax near 'MATC'" },
    ])));
    await expect(neo4j().query("MATC (n) RETURN n")).rejects.toThrow("Neo.ClientError.Statement.SyntaxError: Invalid syntax");
  });

  it("gates destructive statements and refuses SQL-style row mutations", async () => {
    const fetchMock = vi.fn().mockResolvedValue(response([statementResult(["ok"], [{ row: [1] }])]));
    vi.stubGlobal("fetch", fetchMock);
    const adapter = neo4j();
    await expect(adapter.query("MATCH (n) DETACH DELETE n")).rejects.toThrow("无条件删除");
    await expect(adapter.query("DROP INDEX person_name")).rejects.toThrow("无条件删除");
    await expect(adapter.updateRows([])).rejects.toThrow("Cypher");
    await expect(adapter.insertRows("Person", ["name"], [["A"]])).rejects.toThrow("Cypher");
    expect(isCypherDestructive("MATCH (n:Person {id: 1}) DELETE n")).toBe(false);
    expect(isCypherDestructive("MATCH (n) WHERE n.expired = true DELETE n")).toBe(false);
    expect(escapeCypherIdentifier("my`label")).toBe("`my``label`");
    expect(fetchMock).not.toHaveBeenCalled();
  });

  it("rejects oversized response bodies", async () => {
    const stream = new ReadableStream({
      start(controller) {
        controller.enqueue(new Uint8Array(32 * 1024 * 1024 + 1));
        controller.close();
      },
    });
    vi.stubGlobal("fetch", vi.fn().mockResolvedValue(new Response(stream, { status: 200 })));
    await expect(neo4j().query("RETURN 1")).rejects.toThrow("32 MiB");
  });
});
