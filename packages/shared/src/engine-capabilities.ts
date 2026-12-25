import type { DatabaseEngine } from "./index.js";

/**
 * Preview row-count strategy aligned with `crates/storage-core::RowCountMode`.
 * - `exact-drain`: safe to drain the stream for an exact total row count (small/medium OLTP tables).
 * - `has-more-only`: stop immediately at preview cap and report `hasMore = true` (large OLAP / lake / search engines).
 */
export type RowCountMode = "exact-drain" | "has-more-only";

/**
 * Unified engine capability matrix aligned with `crates/storage-core::EngineCapabilities`.
 * Single source of truth for UI gating across the Web workbench.
 */
export interface EngineCapabilities {
  supportsVectorSearch: boolean;
  supportsGraphView: boolean;
  supportsSql: boolean;
  supportsDsl: boolean;
  supportsRowEdit: boolean;
  supportsDdlDesigner: boolean;
  supportsGisImport: boolean;
  supportsGisExport: boolean;
  supportsSpatialIndex: boolean;
  supportsBackupSql: boolean;
  supportsSchemaSync: boolean;
  supportsDataSync: boolean;
  supportsServerCancel: boolean;
  rowCountMode: RowCountMode;
}

type BaseCapabilities = Omit<EngineCapabilities, "supportsVectorSearch" | "supportsGraphView">;

const PG_COMPAT_CAPS: BaseCapabilities = {
  supportsSql: true,
  supportsDsl: false,
  supportsRowEdit: true,
  supportsDdlDesigner: true,
  supportsGisImport: true,
  supportsGisExport: true,
  supportsSpatialIndex: true,
  supportsBackupSql: true,
  supportsSchemaSync: true,
  supportsDataSync: true,
  supportsServerCancel: false,
  rowCountMode: "exact-drain",
};

const MYSQL_COMPAT_CAPS: BaseCapabilities = {
  supportsSql: true,
  supportsDsl: false,
  supportsRowEdit: true,
  supportsDdlDesigner: true,
  supportsGisImport: true,
  supportsGisExport: true,
  supportsSpatialIndex: true,
  supportsBackupSql: true,
  supportsSchemaSync: true,
  supportsDataSync: true,
  supportsServerCancel: false,
  rowCountMode: "exact-drain",
};

const ENGINE_CAPABILITIES: Record<DatabaseEngine, BaseCapabilities> = {
  postgres: PG_COMPAT_CAPS,
  kingbase: PG_COMPAT_CAPS,
  opengauss: PG_COMPAT_CAPS,
  mysql: MYSQL_COMPAT_CAPS,
  mariadb: MYSQL_COMPAT_CAPS,
  tidb: { ...MYSQL_COMPAT_CAPS, rowCountMode: "has-more-only" },
  sqlite: {
    supportsSql: true,
    supportsDsl: false,
    supportsRowEdit: true,
    supportsDdlDesigner: true,
    supportsGisImport: true,
    supportsGisExport: true,
    supportsSpatialIndex: false,
    supportsBackupSql: true,
    supportsSchemaSync: true,
    supportsDataSync: true,
    supportsServerCancel: false,
    rowCountMode: "exact-drain",
  },
  sqlserver: {
    supportsSql: true,
    supportsDsl: false,
    supportsRowEdit: true,
    supportsDdlDesigner: true,
    supportsGisImport: true,
    supportsGisExport: true,
    supportsSpatialIndex: false,
    supportsBackupSql: false,
    supportsSchemaSync: true,
    supportsDataSync: true,
    supportsServerCancel: false,
    rowCountMode: "exact-drain",
  },
  oracle: {
    supportsSql: true,
    supportsDsl: false,
    supportsRowEdit: true,
    supportsDdlDesigner: true,
    supportsGisImport: true,
    supportsGisExport: true,
    supportsSpatialIndex: false,
    supportsBackupSql: false,
    supportsSchemaSync: true,
    supportsDataSync: true,
    supportsServerCancel: false,
    rowCountMode: "exact-drain",
  },
  dm8: {
    supportsSql: true,
    supportsDsl: false,
    supportsRowEdit: true,
    supportsDdlDesigner: true,
    supportsGisImport: false,
    supportsGisExport: true,
    supportsSpatialIndex: false,
    supportsBackupSql: false,
    supportsSchemaSync: false,
    supportsDataSync: false,
    supportsServerCancel: false,
    rowCountMode: "exact-drain",
  },
  doris: {
    supportsSql: true,
    supportsDsl: false,
    supportsRowEdit: false,
    supportsDdlDesigner: false,
    supportsGisImport: false,
    supportsGisExport: true,
    supportsSpatialIndex: false,
    supportsBackupSql: false,
    supportsSchemaSync: false,
    supportsDataSync: false,
    supportsServerCancel: false,
    rowCountMode: "has-more-only",
  },
  starrocks: {
    supportsSql: true,
    supportsDsl: false,
    supportsRowEdit: false,
    supportsDdlDesigner: false,
    supportsGisImport: false,
    supportsGisExport: true,
    supportsSpatialIndex: false,
    supportsBackupSql: false,
    supportsSchemaSync: false,
    supportsDataSync: false,
    supportsServerCancel: false,
    rowCountMode: "has-more-only",
  },
  oceanbase: MYSQL_COMPAT_CAPS,
  greenplum: PG_COMPAT_CAPS,
  tdengine: {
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
  },
  qdrant: {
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
  },
  milvus: {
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
  },
  neo4j: {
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
  },
  clickhouse: {
    supportsSql: true,
    supportsDsl: false,
    supportsRowEdit: false,
    supportsDdlDesigner: false,
    supportsGisImport: true,
    supportsGisExport: true,
    supportsSpatialIndex: false,
    supportsBackupSql: false,
    supportsSchemaSync: false,
    supportsDataSync: false,
    supportsServerCancel: true,
    rowCountMode: "has-more-only",
  },
  trino: {
    supportsSql: true,
    supportsDsl: false,
    supportsRowEdit: false,
    supportsDdlDesigner: false,
    supportsGisImport: false,
    supportsGisExport: true,
    supportsSpatialIndex: false,
    supportsBackupSql: false,
    supportsSchemaSync: false,
    supportsDataSync: false,
    supportsServerCancel: true,
    rowCountMode: "has-more-only",
  },
  hive: {
    supportsSql: true,
    supportsDsl: false,
    supportsRowEdit: false,
    supportsDdlDesigner: false,
    supportsGisImport: false,
    supportsGisExport: true,
    supportsSpatialIndex: false,
    supportsBackupSql: false,
    supportsSchemaSync: false,
    supportsDataSync: false,
    supportsServerCancel: true,
    rowCountMode: "has-more-only",
  },
  mongodb: {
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
  },
  elasticsearch: {
    supportsSql: false,
    supportsDsl: true,
    supportsRowEdit: false,
    supportsDdlDesigner: false,
    supportsGisImport: true,
    supportsGisExport: true,
    supportsSpatialIndex: false,
    supportsBackupSql: false,
    supportsSchemaSync: false,
    supportsDataSync: false,
    supportsServerCancel: false,
    rowCountMode: "has-more-only",
  },
  redis: {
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
  },
  duckdb: {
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
  },
};

const ENGINE_DISPLAY_NAMES: Record<DatabaseEngine, string> = {
  postgres: "PostgreSQL / PostGIS",
  mysql: "MySQL",
  mariadb: "MariaDB",
  sqlserver: "SQL Server",
  oracle: "Oracle",
  sqlite: "SQLite / SpatiaLite",
  mongodb: "MongoDB",
  doris: "Apache Doris",
  starrocks: "StarRocks",
  oceanbase: "OceanBase",
  greenplum: "Greenplum",
  tdengine: "TDengine",
  qdrant: "Qdrant",
  milvus: "Milvus",
  neo4j: "Neo4j",
  tidb: "TiDB",
  clickhouse: "ClickHouse",
  trino: "Trino / Presto",
  hive: "Hive / Spark SQL",
  elasticsearch: "Elasticsearch",
  kingbase: "人大金仓 (KingbaseES)",
  opengauss: "GaussDB / openGauss",
  dm8: "达梦 (DM8)",
  redis: "Redis",
  duckdb: "DuckDB",
};

const ENGINE_DEFAULT_PORTS: Record<DatabaseEngine, number | null> = {
  postgres: 5432,
  mysql: 3306,
  mariadb: 3306,
  sqlserver: 1433,
  oracle: 1521,
  sqlite: null,
  mongodb: 27017,
  doris: 9030,
  starrocks: 9030,
  oceanbase: 2881,
  greenplum: 5432,
  tdengine: 6041,
  qdrant: 6333,
  milvus: 19530,
  neo4j: 7474,
  tidb: 4000,
  clickhouse: 8123,
  trino: 8080,
  hive: 10000,
  elasticsearch: 9200,
  kingbase: 54321,
  opengauss: 5432,
  dm8: 5236,
  redis: 6379,
  duckdb: null,
};

export function getEngineCapabilities(engine: DatabaseEngine): EngineCapabilities {
  return {
    ...ENGINE_CAPABILITIES[engine],
    supportsVectorSearch: engine === "postgres" || engine === "qdrant" || engine === "milvus",
    supportsGraphView: engine === "neo4j",
  };
}

export function getEngineDisplayName(engine: DatabaseEngine): string {
  return ENGINE_DISPLAY_NAMES[engine];
}

export function getEngineDefaultPort(engine: DatabaseEngine): number | null {
  return ENGINE_DEFAULT_PORTS[engine];
}
