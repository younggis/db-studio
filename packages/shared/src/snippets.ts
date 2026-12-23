import type { DatabaseEngine } from "./index.js";

export interface SqlSnippet {
  id: string;
  title: string;
  trigger: string;
  engineTags: string[];
  body: string;
  builtin?: boolean;
}

export const BUILTIN_SNIPPETS: readonly SqlSnippet[] = [
  {
    id: "builtin-pg-table-size",
    title: "PostgreSQL 表大小排行",
    trigger: "pgsize",
    engineTags: ["postgres", "kingbase", "opengauss"],
    body: "SELECT schemaname, tablename, pg_size_pretty(pg_total_relation_size(format('%I.%I', schemaname, tablename))) AS total_size\nFROM pg_tables\nWHERE schemaname NOT IN ('pg_catalog', 'information_schema')\nORDER BY pg_total_relation_size(format('%I.%I', schemaname, tablename)) DESC\nLIMIT 20;",
    builtin: true,
  },
  {
    id: "builtin-postgis-buffer",
    title: "PostGIS 空间缓冲区查询",
    trigger: "pgbuf",
    engineTags: ["postgres", "kingbase", "opengauss"],
    body: "SELECT id, ST_AsGeoJSON(ST_Buffer(geom::geography, 500)::geometry) AS buf_geojson\nFROM public.table_name\nLIMIT 100;",
    builtin: true,
  },
  {
    id: "builtin-ch-parts",
    title: "ClickHouse 分区体积统计",
    trigger: "chparts",
    engineTags: ["clickhouse"],
    body: "SELECT database, table, partition, sum(rows) AS rows, formatReadableSize(sum(bytes_on_disk)) AS disk_size\nFROM system.parts\nWHERE active = 1\nGROUP BY database, table, partition\nORDER BY sum(bytes_on_disk) DESC\nLIMIT 30;",
    builtin: true,
  },
  {
    id: "builtin-es-geo-bbox",
    title: "Elasticsearch geo_bounding_box 检索",
    trigger: "esbbox",
    engineTags: ["elasticsearch"],
    body: '{\n  "index": "your_index",\n  "size": 100,\n  "query": {\n    "geo_bounding_box": {\n      "location": {\n        "top_left": { "lat": 40.2, "lon": 116.0 },\n        "bottom_right": { "lat": 39.7, "lon": 116.8 }\n      }\n    }\n  }\n}',
    builtin: true,
  },
  {
    id: "builtin-mysql-process",
    title: "MySQL 活跃慢查询列表",
    trigger: "myproc",
    engineTags: ["mysql", "mariadb", "doris", "starrocks", "tidb"],
    body: "SELECT ID, USER, HOST, DB, COMMAND, TIME, STATE, INFO\nFROM information_schema.PROCESSLIST\nWHERE COMMAND <> 'Sleep'\nORDER BY TIME DESC\nLIMIT 50;",
    builtin: true,
  },
  {
    id: "builtin-redis-info",
    title: "Redis 键空间与内存概览",
    trigger: "rdinfo",
    engineTags: ["redis"],
    body: "INFO keyspace",
    builtin: true,
  },
  {
    id: "builtin-redis-scan",
    title: "Redis 非阻塞键扫描",
    trigger: "rdscan",
    engineTags: ["redis"],
    body: "SCAN 0 MATCH * COUNT 50",
    builtin: true,
  },
  {
    id: "builtin-redis-clients",
    title: "Redis 活跃客户端列表",
    trigger: "rdclients",
    engineTags: ["redis"],
    body: "CLIENT LIST",
    builtin: true,
  },
  {
    id: "builtin-redis-dbsize",
    title: "Redis 当前库键数量",
    trigger: "rdbsize",
    engineTags: ["redis"],
    body: "DBSIZE",
    builtin: true,
  },
  {
    id: "builtin-duckdb-tables",
    title: "DuckDB 表与列概览",
    trigger: "ddtables",
    engineTags: ["duckdb"],
    body: "SHOW ALL TABLES;",
    builtin: true,
  },
  {
    id: "builtin-duckdb-summarize",
    title: "DuckDB 表统计摘要",
    trigger: "ddsum",
    engineTags: ["duckdb"],
    body: "SUMMARIZE SELECT * FROM table_name LIMIT 10000;",
    builtin: true,
  },
  {
    id: "builtin-duckdb-parquet",
    title: "DuckDB 查询 Parquet 文件",
    trigger: "ddpq",
    engineTags: ["duckdb"],
    body: "SELECT * FROM read_parquet('path/to/file.parquet') LIMIT 100;",
    builtin: true,
  },
];

export function getSnippetsForEngine(engine: DatabaseEngine): SqlSnippet[] {
  return BUILTIN_SNIPPETS.filter(
    (s) => s.engineTags.length === 0 || s.engineTags.includes("all") || s.engineTags.includes(engine),
  );
}
