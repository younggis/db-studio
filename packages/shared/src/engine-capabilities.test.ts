import { describe, expect, it } from "vitest";
import {
  databaseEngines,
  getEngineCapabilities,
  getEngineDefaultPort,
  getEngineDisplayName,
} from "./index.js";

describe("engine-capabilities (dual-edition parity with storage-core)", () => {
  it("enables vector search for PostgreSQL and dedicated vector engines", () => {
    expect(databaseEngines.filter(engine => getEngineCapabilities(engine).supportsVectorSearch)).toEqual(["postgres", "qdrant", "milvus"]);
    expect(databaseEngines.filter(engine => getEngineCapabilities(engine).supportsGraphView)).toEqual(["neo4j"]);
    expect(getEngineDefaultPort("neo4j")).toBe(7474);
  });
  it("lists all 25 engines with display names and expected default ports", () => {
    expect(databaseEngines).toHaveLength(25);
    expect(getEngineDefaultPort("oceanbase")).toBe(2881);
    expect(getEngineDefaultPort("greenplum")).toBe(5432);
    expect(getEngineDefaultPort("tdengine")).toBe(6041);
    expect(getEngineCapabilities("tdengine").rowCountMode).toBe("has-more-only");
    expect(getEngineDefaultPort("doris")).toBe(9030);
    expect(getEngineDefaultPort("starrocks")).toBe(9030);
    expect(getEngineDefaultPort("tidb")).toBe(4000);
    expect(getEngineDefaultPort("clickhouse")).toBe(8123);
    expect(getEngineDefaultPort("trino")).toBe(8080);
    expect(getEngineDefaultPort("elasticsearch")).toBe(9200);
    expect(getEngineDefaultPort("kingbase")).toBe(54321);
    expect(getEngineDefaultPort("opengauss")).toBe(5432);
    expect(getEngineDefaultPort("dm8")).toBe(5236);
    expect(getEngineDefaultPort("redis")).toBe(6379);
    expect(getEngineDisplayName("redis")).toBe("Redis");
    expect(getEngineDefaultPort("duckdb")).toBeNull();
    expect(getEngineDisplayName("duckdb")).toBe("DuckDB");
    expect(getEngineDefaultPort("sqlite")).toBeNull();
    for (const engine of databaseEngines) {
      expect(getEngineDisplayName(engine).length).toBeGreaterThan(0);
    }
  });

  it("enforces has-more-only and read-only rows for analytical engines", () => {
    for (const engine of ["doris", "starrocks", "clickhouse", "trino", "hive"] as const) {
      const caps = getEngineCapabilities(engine);
      expect(caps.supportsSql).toBe(true);
      expect(caps.supportsRowEdit).toBe(false);
      expect(caps.rowCountMode).toBe("has-more-only");
    }
  });

  it("configures Elasticsearch as DSL-first with Bulk API GIS import/export", () => {
    const caps = getEngineCapabilities("elasticsearch");
    expect(caps.supportsSql).toBe(false);
    expect(caps.supportsDsl).toBe(true);
    expect(caps.supportsGisImport).toBe(true);
    expect(caps.supportsGisExport).toBe(true);
    expect(caps.rowCountMode).toBe("has-more-only");
  });

  it("configures Redis as non-SQL DSL command console with has-more-only", () => {
    const caps = getEngineCapabilities("redis");
    expect(caps).toEqual({
      supportsVectorSearch: false,
      supportsGraphView: false,
      supportsSql: false,
      supportsDsl: true,
      supportsRowEdit: false,
      supportsDdlDesigner: false,
      supportsGisImport: false,
      supportsGisExport: false,
      supportsSpatialIndex: false,
      supportsBackupSql: false,
      supportsSchemaSync: false,
      supportsDataSync: false,
      supportsServerCancel: false,
      rowCountMode: "has-more-only",
    });
  });

  it("configures DuckDB as embedded SQL OLAP with has-more-only", () => {
    const caps = getEngineCapabilities("duckdb");
    expect(caps).toEqual({
      supportsVectorSearch: false,
      supportsGraphView: false,
      supportsSql: true,
      supportsDsl: false,
      supportsRowEdit: false,
      supportsDdlDesigner: false,
      supportsGisImport: false,
      supportsGisExport: false,
      supportsSpatialIndex: false,
      supportsBackupSql: false,
      supportsSchemaSync: false,
      supportsDataSync: false,
      supportsServerCancel: false,
      rowCountMode: "has-more-only",
    });
  });

  it("enables server-side cancel on ClickHouse, Trino, and Hive", () => {
    expect(getEngineCapabilities("clickhouse").supportsServerCancel).toBe(true);
    expect(getEngineCapabilities("trino").supportsServerCancel).toBe(true);
    expect(getEngineCapabilities("hive").supportsServerCancel).toBe(true);
  });
});
