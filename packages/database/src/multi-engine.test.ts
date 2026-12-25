import { describe, expect, it } from "vitest";
import { ClickHouseAdapter } from "./clickhouse.js";
import { ElasticsearchAdapter } from "./elasticsearch.js";
import { TrinoAdapter } from "./trino.js";
import { quoteIdentifier } from "./adapter.js";

describe("web multi-engine adapters", () => {
  it("quotes identifiers according to engine dialect", () => {
    expect(quoteIdentifier("doris", "tbl")).toBe("`tbl`");
    expect(quoteIdentifier("starrocks", "tbl")).toBe("`tbl`");
    expect(quoteIdentifier("tidb", "tbl")).toBe("`tbl`");
    expect(quoteIdentifier("clickhouse", "tbl")).toBe("`tbl`");
    expect(quoteIdentifier("kingbase", "tbl")).toBe('"tbl"');
    expect(quoteIdentifier("opengauss", "tbl")).toBe('"tbl"');
    expect(quoteIdentifier("trino", "tbl")).toBe('"tbl"');
    expect(quoteIdentifier("dm8", "tbl")).toBe('"tbl"');
  });

  it("rejects row-level UPDATEs on OLAP/search adapters", async () => {
    const ch = new ClickHouseAdapter({ host: "127.0.0.1" });
    const tr = new TrinoAdapter({ host: "127.0.0.1" });
    const es = new ElasticsearchAdapter({ host: "127.0.0.1" });
    await expect(ch.updateRows([])).rejects.toThrow();
    await expect(tr.updateRows()).rejects.toThrow();
    await expect(es.updateRows()).rejects.toThrow();
  });

  it("runs ClickHouse live round-trip against local Docker container", async () => {
    const ch = new ClickHouseAdapter({
      host: "127.0.0.1",
      port: Number(process.env.CLICKHOUSE_PORT ?? 28123),
      database: "default",
      user: "default",
      password: process.env.CLICKHOUSE_PASSWORD ?? "clickhouse",
    });
    const info = await ch.testConnection();
    expect(info.serverVersion).toContain("ClickHouse");

    const tbl = `dbstudio_web_it_${Date.now()}`;
    await ch.query(`CREATE TABLE default.${tbl} (id UInt64, name String) ENGINE = MergeTree() ORDER BY id`);
    try {
      const inserted = await ch.bulkInsertJsonEachRow("default", tbl, [
        { id: 1, name: "alpha" },
        { id: 2, name: "beta" },
        { id: 3, name: "gamma" },
      ]);
      expect(inserted).toBe(3);

      const tables = await ch.listTables("default");
      expect(tables.some((t) => t.name === tbl)).toBe(true);

      const cols = await ch.getTableColumns(tbl, "default");
      expect(cols.some((c) => c.name === "id" && c.primaryKey)).toBe(true);

      const res = await ch.query(`SELECT id, name FROM default.${tbl} ORDER BY id`, [], { preview: true });
      expect(res.rows).toHaveLength(3);
      expect(res.rows[0]?.name).toBe("alpha");

      const geoTbl = `${tbl}_geo`;
      try {
        const fc = {
          type: "FeatureCollection",
          features: [
            { properties: { name: "Beijing" }, geometry: { type: "Point", coordinates: [116.4, 39.9] } },
            { properties: { name: "Line1" }, geometry: { type: "LineString", coordinates: [[116.3, 39.9], [116.5, 40.0]] } },
          ],
        };
        const geoCount = await ch.importGeoJsonFeatures("default", geoTbl, fc, "wkt", true);
        expect(geoCount).toBe(2);
        const geoRes = await ch.query(`SELECT name, geom_wkt FROM default.${geoTbl} ORDER BY id`);
        expect(geoRes.rows[0]?.geom_wkt).toBe("POINT(116.4 39.9)");
      } finally {
        await ch.query(`DROP TABLE IF EXISTS default.${geoTbl}`);
      }
    } finally {
      await ch.query(`DROP TABLE IF EXISTS default.${tbl}`);
    }
  }, 30000);

  it("runs Elasticsearch live round-trip against local Docker container", async () => {
    const es = new ElasticsearchAdapter({
      host: "127.0.0.1",
      port: Number(process.env.ELASTICSEARCH_PORT ?? 29200),
    });
    const info = await es.testConnection();
    expect(info.serverVersion).toContain("Elasticsearch");

    const idx = `dbstudio_web_it_${Date.now()}`;
    try {
      const indexed = await es.bulkIndex(
        idx,
        [
          { _id: "1", title: "Point A", score: 10, location: { lat: 39.9, lon: 116.4 } },
          { _id: "2", title: "Point B", score: 20, location: { lat: 39.91, lon: 116.41 } },
        ],
        true,
      );
      expect(indexed).toBe(2);

      const list = await es.listTables();
      expect(list.some((t) => t.name === idx)).toBe(true);

      const cols = await es.getTableColumns(idx);
      expect(cols.some((c) => c.name === "title")).toBe(true);

      const dsl = await es.query(JSON.stringify({ index: idx, query: { match_all: {} }, size: 1 }), [], { preview: true });
      expect(dsl.rows).toHaveLength(1);
      expect(dsl.preview?.hasMore).toBe(true);

      const sql = await es.query(`SELECT title, score FROM "${idx}" ORDER BY score DESC`, [], { preview: true });
      expect(sql.rows).toHaveLength(2);

      const geoIdx = `${idx}_shape`;
      try {
        const fc = {
          type: "FeatureCollection",
          features: [
            {
              id: "poly-1",
              properties: { name: "Zone A" },
              geometry: {
                type: "Polygon",
                coordinates: [[[116.3, 39.9], [116.4, 39.9], [116.4, 40.0], [116.3, 40.0], [116.3, 39.9]]],
              },
            },
          ],
        };
        const n = await es.importGeoJsonFeatures(geoIdx, fc, "geom", "geo_shape", true, true);
        expect(n).toBe(1);
        const cols = await es.getTableColumns(geoIdx);
        expect(cols.some((c) => c.name === "geom" && c.dataType === "geo_shape")).toBe(true);
        // Unclosed ring must be rejected.
        await expect(
          es.importGeoJsonFeatures(geoIdx, {
            features: [{
              geometry: { type: "Polygon", coordinates: [[[0, 0], [1, 0], [1, 1], [0, 1]]] },
            }],
          }, "geom", "geo_shape", false, false),
        ).rejects.toThrow();
      } finally {
        await fetch(`http://127.0.0.1:${process.env.ELASTICSEARCH_PORT ?? 29200}/${geoIdx}`, { method: "DELETE" }).catch(() => {});
      }
    } finally {
      await fetch(`http://127.0.0.1:${process.env.ELASTICSEARCH_PORT ?? 29200}/${idx}`, { method: "DELETE" }).catch(() => {});
    }
  }, 30000);

  it("runs Trino live round-trip and HasMoreOnly early cancel against local Docker container", async () => {
    const tr = new TrinoAdapter({
      host: "127.0.0.1",
      port: Number(process.env.TRINO_PORT ?? 28080),
      catalog: "tpch",
      schema: "tiny",
      user: "db-studio",
    });
    const info = await tr.testConnection();
    expect(info.serverVersion).toContain("Trino");

    const schemas = await tr.listSchemas();
    expect(schemas).toContain("tiny");

    const tables = await tr.listTables("tiny");
    expect(tables.some((t) => t.name === "region")).toBe(true);

    const cols = await tr.getTableColumns("region", "tiny");
    expect(cols.some((c) => c.name === "regionkey")).toBe(true);

    const region = await tr.query("SELECT regionkey, name FROM tpch.tiny.region ORDER BY regionkey", [], { preview: true });
    expect(region.rows).toHaveLength(5);

    const orders = await tr.query("SELECT orderkey, totalprice FROM tpch.tiny.orders", [], { preview: true });
    expect(orders.rows).toHaveLength(1000);
    expect(orders.preview?.hasMore).toBe(true);
  }, 30000);
});
