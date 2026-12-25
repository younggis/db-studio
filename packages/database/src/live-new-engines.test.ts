import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { buildPgvectorQuery, buildTimeRangeSql, graphSpatialEdges, normalizeGraphResult } from "@db-studio/shared";
import { Neo4jAdapter } from "./neo4j.js";
import { VectorRestAdapter } from "./vector-rest.js";
import { TdengineAdapter } from "./tdengine.js";
import { PostgresAdapter } from "./postgres.js";
import { OceanBaseAdapter } from "./distributed.js";

function dockerEnv(): Record<string, string> {
  const map: Record<string, string> = {};
  try {
    for (const line of readFileSync(new URL("../../../docker/.env", import.meta.url), "utf8").split(/\r?\n/)) {
      const trimmed = line.trim();
      if (!trimmed || trimmed.startsWith("#")) continue;
      const at = trimmed.indexOf("=");
      if (at > 0) map[trimmed.slice(0, at).trim()] = trimmed.slice(at + 1).trim();
    }
  } catch { /* fall back to process.env */ }
  return { ...map, ...Object.fromEntries(Object.entries(process.env).filter(([, v]) => v !== undefined) as [string, string][]) };
}

const env = dockerEnv();
const runLive = process.env.DBSTUDIO_LIVE_TESTS === "1";

describe.runIf(runLive)("live Docker acceptance for new engines", () => {
  it("Neo4j: catalog, graph payload, spatial nodes and directed edges", async () => {
    const neo4j = new Neo4jAdapter({
      host: "127.0.0.1",
      port: Number(env.NEO4J_PORT ?? 27687),
      user: "neo4j",
      password: env.DBSTUDIO_NEO4J_PASSWORD ?? "",
      database: "neo4j",
    });
    const info = await neo4j.testConnection();
    expect(info.serverVersion).toContain("Neo4j");

    try {
      await neo4j.query(
        "CREATE (a:StudioLiveCity {name: 'Shanghai', lat: 31.2, lon: 121.5})-[:STUDIO_LIVE_ROUTE]->(b:StudioLiveCity {name: 'Beijing', lat: 39.9, lon: 116.4})",
      );
      const tables = await neo4j.listTables();
      expect(tables.map(t => t.name)).toContain("StudioLiveCity");
      expect((await neo4j.listTables("Relationship Types")).map(t => t.name)).toContain("STUDIO_LIVE_ROUTE");
      expect((await neo4j.getTableColumns("StudioLiveCity")).map(c => c.name)).toContain("lat");

      const res = await neo4j.query("MATCH (a:StudioLiveCity)-[r:STUDIO_LIVE_ROUTE]->(b:StudioLiveCity) RETURN a, r, b");
      expect(res.rowCount).toBe(1);
      expect(res.graph).toBeDefined();
      expect(res.graph!.nodes.length).toBe(2);
      expect(res.graph!.edges.length).toBe(1);
      expect(res.graph!.edges[0].type).toBe("STUDIO_LIVE_ROUTE");
      const spatial = graphSpatialEdges(normalizeGraphResult(res.graph, 200));
      expect(spatial.points).toHaveLength(2);
      expect(spatial.lines).toHaveLength(1);
      expect(spatial.lines[0].from).toEqual([121.5, 31.2]);
      expect(spatial.lines[0].to).toEqual([116.4, 39.9]);
    } finally {
      await neo4j.query("MATCH (n:StudioLiveCity) WHERE n.name IN ['Shanghai', 'Beijing'] DETACH DELETE n");
    }
  }, 30000);

  it("Qdrant: collection catalog, vector fields and geo payload projection", async () => {
    const base = `http://127.0.0.1:${env.QDRANT_PORT ?? 26333}`;
    const name = "dbstudio_live_geo";
    const headers = { "Content-Type": "application/json" };
    await fetch(`${base}/collections/${name}`, { method: "DELETE" });
    const created = await fetch(`${base}/collections/${name}`, {
      method: "PUT", headers,
      body: JSON.stringify({ vectors: { size: 3, distance: "Cosine" } }),
    });
    expect(created.ok).toBe(true);
    try {
      const upsert = await fetch(`${base}/collections/${name}/points?wait=true`, {
        method: "PUT", headers,
        body: JSON.stringify({ points: [
          { id: 1, vector: [0.1, 0.2, 0.3], payload: { name: "Shanghai", lat: 31.2, lon: 121.5 } },
          { id: 2, vector: [0.9, 0.1, 0.1], payload: { name: "Beijing", lat: 39.9, lon: 116.4 } },
        ] }),
      });
      expect(upsert.ok).toBe(true);

      const qdrant = new VectorRestAdapter({ engine: "qdrant", host: "127.0.0.1", port: Number(env.QDRANT_PORT ?? 26333) });
      expect((await qdrant.testConnection()).serverVersion).toContain("Qdrant");
      expect((await qdrant.listTables()).some(t => t.name === name)).toBe(true);
      const cols = await qdrant.getTableColumns(name);
      expect(cols.some(c => c.dataType === "vector(3)")).toBe(true);
      expect(cols.some(c => c.name === "lat")).toBe(true);

      const res = await qdrant.query(JSON.stringify({ collection: name, query: [0.1, 0.2, 0.3], limit: 2 }));
      expect(res.rows.length).toBe(2);
      expect(res.rows.some(row => row.geometry === "POINT(121.5 31.2)")).toBe(true);
    } finally {
      await fetch(`${base}/collections/${name}`, { method: "DELETE" });
    }
  }, 30000);

  it("Milvus: collection catalog, vector search and geo payload", async () => {
    const base = `http://127.0.0.1:${env.MILVUS_PORT ?? 19530}/v2/vectordb`;
    const name = "dbstudio_live_geo";
    const headers = { "Content-Type": "application/json" };
    await fetch(`${base}/collections/drop`, { method: "POST", headers, body: JSON.stringify({ collectionName: name }) });
    const created = await fetch(`${base}/collections/create`, {
      method: "POST", headers,
      body: JSON.stringify({
        collectionName: name,
        dimension: 3,
        metricType: "COSINE",
        primaryFieldName: "id",
        vectorFieldName: "embedding",
        autoID: false,
      }),
    });
    expect(await created.json()).toMatchObject({ code: 0 });
    try {
      const inserted = await fetch(`${base}/entities/insert`, {
        method: "POST", headers,
        body: JSON.stringify({ collectionName: name, data: [
          { id: 1, embedding: [0.1, 0.2, 0.3], name: "Shanghai", lat: 31.2, lon: 121.5 },
          { id: 2, embedding: [0.9, 0.1, 0.1], name: "Beijing", lat: 39.9, lon: 116.4 },
        ] }),
      });
      expect(await inserted.json()).toMatchObject({ code: 0 });
      // Wait for the collection to finish loading after container startup.
      for (let i = 0; i < 30; i++) {
        const state = await (await fetch(`${base}/collections/get_load_state`, {
          method: "POST", headers,
          body: JSON.stringify({ collectionName: name }),
        })).json();
        if (state.data?.loadState === "LoadStateLoaded" || state.data?.state === "LoadStateLoaded") break;
        await fetch(`${base}/collections/load`, { method: "POST", headers, body: JSON.stringify({ collectionName: name }) });
        await new Promise((r) => setTimeout(r, 500));
      }

      const milvus = new VectorRestAdapter({ engine: "milvus", host: "127.0.0.1", port: Number(env.MILVUS_PORT ?? 19530) });
      expect((await milvus.testConnection()).serverVersion).toContain("Milvus");
      expect((await milvus.listTables()).some(t => t.name === name)).toBe(true);
      const cols = await milvus.getTableColumns(name);
      expect(cols.some(c => c.dataType === "vector(3)")).toBe(true);
      const res = await milvus.query(JSON.stringify({ collection: name, data: [[0.1, 0.2, 0.3]], annsField: "embedding", limit: 2 }));
      expect(res.rows.length).toBe(2);
      expect(res.rows.some(row => row.geometry === "POINT(121.5 31.2)")).toBe(true);
    } finally {
      await fetch(`${base}/collections/drop`, { method: "POST", headers, body: JSON.stringify({ collectionName: name }) });
    }
  }, 30000);

  it("TDengine: stable/child catalog and half-open time-range query", async () => {
    const port = Number(env.TDENGINE_PORT ?? 26041);
    const adminRaw = new TdengineAdapter({ host: "127.0.0.1", port, user: "root", password: "taosdata" });
    await adminRaw.query("CREATE DATABASE IF NOT EXISTS dbstudio_live");
    const admin = new TdengineAdapter({ host: "127.0.0.1", port, database: "dbstudio_live", user: "root", password: "taosdata" });
    expect((await admin.testConnection()).serverVersion).toContain("TDengine");
    try {
      await admin.query("USE dbstudio_live");
      await admin.query("CREATE STABLE IF NOT EXISTS meters (ts TIMESTAMP, current FLOAT, voltage INT) TAGS (location BINARY(64))");
      await admin.query("CREATE TABLE IF NOT EXISTS d1 USING meters TAGS ('Shanghai')");
      await admin.query("INSERT INTO dbstudio_live.d1 VALUES ('2026-01-01 00:00:00.000', 10.2, 220) ('2026-01-01 00:01:00.000', 11.4, 221)");

      const td = new TdengineAdapter({ host: "127.0.0.1", port, database: "dbstudio_live", user: "root", password: "taosdata" });
      expect((await td.listDatabases())).toContain("dbstudio_live");
      const tables = await td.listTables("dbstudio_live");
      expect(tables.some(t => t.name === "meters" && t.timeSeriesKind === "stable")).toBe(true);
      expect(tables.some(t => t.name === "d1" && t.timeSeriesKind === "child")).toBe(true);
      expect((await td.getTableColumns("d1", "dbstudio_live")).length).toBeGreaterThanOrEqual(3);
      const range = buildTimeRangeSql(
        "tdengine", "dbstudio_live", "d1", "ts",
        new Date("2026-01-01T00:00:00.000Z"), new Date("2026-01-01T00:02:00.000Z"), 25,
      );
      const res = await td.query(range);
      expect(res.rows.length).toBe(2);
    } finally {
      await adminRaw.query("DROP DATABASE IF EXISTS dbstudio_live");
    }
  }, 30000);

  it.runIf(process.env.DBSTUDIO_OB_LIVE_TESTS === "1")("OceanBase: MySQL tenant login, tenant catalog and bounded SQL", async () => {
    const tenant = env.DBSTUDIO_OB_TENANT ?? "dbstudio";
    const ob = new OceanBaseAdapter({
      host: "127.0.0.1",
      port: Number(env.OCEANBASE_PORT ?? 2881),
      // Single-node OceanBase CE accepts user@tenant; user@tenant#cluster is also supported by the adapter.
      user: `root@${tenant}`,
      password: env.DBSTUDIO_OB_PASSWORD ?? "",
      database: env.DBSTUDIO_OB_DATABASE ?? "dbstudio_test",
    });
    const info = await ob.testConnection();
    expect(info.serverVersion).toContain("OceanBase");
    const tenants = await ob.listTenants();
    expect(tenants.some((t) => t.name === tenant)).toBe(true);

    await ob.query("CREATE TABLE IF NOT EXISTS dbstudio_live_ob (id INT PRIMARY KEY, name VARCHAR(64))");
    try {
      await ob.query("INSERT INTO dbstudio_live_ob VALUES (1, 'alpha'), (2, 'beta')");
      expect((await ob.listTables("dbstudio_test")).some((t) => t.name === "dbstudio_live_ob")).toBe(true);
      expect((await ob.getTableColumns("dbstudio_live_ob", "dbstudio_test")).some((c) => c.name === "name")).toBe(true);
      const res = await ob.query("SELECT id, name FROM dbstudio_live_ob ORDER BY id", [], { preview: true });
      expect(res.rows).toHaveLength(2);
      expect(res.rows[0]?.name).toBe("alpha");
    } finally {
      await ob.query("DROP TABLE IF EXISTS dbstudio_live_ob");
    }
  }, 30000);

  it("pgvector: vector column metadata and bound semantic ranking SQL", async () => {
    const pg = new PostgresAdapter({
      host: "127.0.0.1", port: Number(env.DBSTUDIO_PGVECTOR_PORT ?? 25434),
      database: env.DBSTUDIO_PG_DATABASE ?? "dbstudio_test",
      user: env.DBSTUDIO_PG_USER ?? "dbstudio",
      password: env.DBSTUDIO_PG_PASSWORD ?? "",
    });
    await pg.query("CREATE EXTENSION IF NOT EXISTS vector");
    await pg.query("CREATE TABLE IF NOT EXISTS dbstudio_live_vec (id int primary key, name text, embedding vector(3))");
    await pg.query("TRUNCATE dbstudio_live_vec");
    await pg.query("INSERT INTO dbstudio_live_vec VALUES (1, 'near', '[0.1,0.2,0.3]'), (2, 'far', '[0.9,0.9,0.9]')");
    try {
      const cols = await pg.getTableColumns("dbstudio_live_vec", "public");
      expect(cols.some(c => c.name === "embedding" && c.dataType === "vector(3)")).toBe(true);
      const built = buildPgvectorQuery({
        schema: "public", table: "dbstudio_live_vec", column: "embedding",
        metric: "cosine", topK: 2, dimensions: 3, vector: [0.1, 0.2, 0.3],
      });
      const res = await pg.query(built.sql, built.parameters);
      expect(res.rows.length).toBe(2);
      expect(res.rows[0].name).toBe("near");
      expect(Number(res.rows[0].__vector_distance)).toBeLessThan(Number(res.rows[1].__vector_distance));
    } finally {
      await pg.query("DROP TABLE IF EXISTS dbstudio_live_vec");
    }
  }, 30000);
});
