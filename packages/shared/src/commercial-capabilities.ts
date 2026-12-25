import type { DatabaseEngine } from "./index.js";

export type ExplainMode = "none" | "structured-tree" | "text-only" | "document-profile";
export type RbacSupportLevel = "none" | "full-sql-rbac" | "read-only-or-limited";
export type EnvironmentTag = "prod" | "staging" | "test" | "dev" | "local";

export interface SupportedObjectFlags {
  materializedViews: boolean;
  sequences: boolean;
  triggers: boolean;
  procedures: boolean;
  functions: boolean;
  packages: boolean;
}

export interface CommercialCapabilities {
  explainMode: ExplainMode;
  supportsManualTx: boolean;
  supportsSessionMonitor: boolean;
  supportsKillQuery: boolean;
  supportsSqlInsertExport: boolean;
  supportsForeignKeys: boolean;
  rbacLevel: RbacSupportLevel;
  supportedObjects: SupportedObjectFlags;
}

const NO_OBJECTS: SupportedObjectFlags = {
  materializedViews: false,
  sequences: false,
  triggers: false,
  procedures: false,
  functions: false,
  packages: false,
};

const PG_OBJECTS: SupportedObjectFlags = {
  materializedViews: true,
  sequences: true,
  triggers: true,
  procedures: true,
  functions: true,
  packages: false,
};

const COMMERCIAL_CAPABILITIES: Record<DatabaseEngine, CommercialCapabilities> = {
  postgres: {
    explainMode: "structured-tree",
    supportsManualTx: true,
    supportsSessionMonitor: true,
    supportsKillQuery: true,
    supportsSqlInsertExport: true,
    supportsForeignKeys: true,
    rbacLevel: "full-sql-rbac",
    supportedObjects: PG_OBJECTS,
  },
  greenplum: {
    explainMode: "structured-tree",
    supportsManualTx: true,
    supportsSessionMonitor: true,
    supportsKillQuery: true,
    supportsSqlInsertExport: true,
    supportsForeignKeys: true,
    rbacLevel: "full-sql-rbac",
    supportedObjects: PG_OBJECTS,
  },
  kingbase: {
    explainMode: "structured-tree",
    supportsManualTx: true,
    supportsSessionMonitor: true,
    supportsKillQuery: true,
    supportsSqlInsertExport: true,
    supportsForeignKeys: true,
    rbacLevel: "full-sql-rbac",
    supportedObjects: { ...PG_OBJECTS, packages: true },
  },
  opengauss: {
    explainMode: "structured-tree",
    supportsManualTx: true,
    supportsSessionMonitor: true,
    supportsKillQuery: true,
    supportsSqlInsertExport: true,
    supportsForeignKeys: true,
    rbacLevel: "full-sql-rbac",
    supportedObjects: PG_OBJECTS,
  },
  mysql: {
    explainMode: "structured-tree",
    supportsManualTx: true,
    supportsSessionMonitor: true,
    supportsKillQuery: true,
    supportsSqlInsertExport: true,
    supportsForeignKeys: true,
    rbacLevel: "full-sql-rbac",
    supportedObjects: { ...NO_OBJECTS, triggers: true, procedures: true, functions: true },
  },
  oceanbase: {
    explainMode: "structured-tree",
    supportsManualTx: true,
    supportsSessionMonitor: true,
    supportsKillQuery: true,
    supportsSqlInsertExport: true,
    supportsForeignKeys: true,
    rbacLevel: "full-sql-rbac",
    supportedObjects: { ...NO_OBJECTS, triggers: true, procedures: true, functions: true },
  },
  mariadb: {
    explainMode: "structured-tree",
    supportsManualTx: true,
    supportsSessionMonitor: true,
    supportsKillQuery: true,
    supportsSqlInsertExport: true,
    supportsForeignKeys: true,
    rbacLevel: "full-sql-rbac",
    supportedObjects: { ...NO_OBJECTS, sequences: true, triggers: true, procedures: true, functions: true },
  },
  tidb: {
    explainMode: "structured-tree",
    supportsManualTx: true,
    supportsSessionMonitor: true,
    supportsKillQuery: true,
    supportsSqlInsertExport: true,
    supportsForeignKeys: true,
    rbacLevel: "full-sql-rbac",
    supportedObjects: { ...NO_OBJECTS, triggers: true, procedures: true, functions: true },
  },
  sqlserver: {
    explainMode: "structured-tree",
    supportsManualTx: true,
    supportsSessionMonitor: true,
    supportsKillQuery: true,
    supportsSqlInsertExport: true,
    supportsForeignKeys: true,
    rbacLevel: "full-sql-rbac",
    supportedObjects: { ...NO_OBJECTS, sequences: true, triggers: true, procedures: true, functions: true },
  },
  oracle: {
    explainMode: "structured-tree",
    supportsManualTx: true,
    supportsSessionMonitor: true,
    supportsKillQuery: true,
    supportsSqlInsertExport: true,
    supportsForeignKeys: true,
    rbacLevel: "full-sql-rbac",
    supportedObjects: { materializedViews: true, sequences: true, triggers: true, procedures: true, functions: true, packages: true },
  },
  dm8: {
    explainMode: "structured-tree",
    supportsManualTx: true,
    supportsSessionMonitor: true,
    supportsKillQuery: true,
    supportsSqlInsertExport: true,
    supportsForeignKeys: true,
    rbacLevel: "full-sql-rbac",
    supportedObjects: { materializedViews: true, sequences: true, triggers: true, procedures: true, functions: true, packages: true },
  },
  sqlite: {
    explainMode: "text-only",
    supportsManualTx: true,
    supportsSessionMonitor: false,
    supportsKillQuery: false,
    supportsSqlInsertExport: true,
    supportsForeignKeys: true,
    rbacLevel: "none",
    supportedObjects: { ...NO_OBJECTS, triggers: true },
  },
  clickhouse: {
    explainMode: "text-only",
    supportsManualTx: false,
    supportsSessionMonitor: true,
    supportsKillQuery: true,
    supportsSqlInsertExport: true,
    supportsForeignKeys: false,
    rbacLevel: "read-only-or-limited",
    supportedObjects: { ...NO_OBJECTS, materializedViews: true, functions: true },
  },
  tdengine: {
    explainMode: "text-only",
    supportsManualTx: false,
    supportsSessionMonitor: false,
    supportsKillQuery: false,
    supportsSqlInsertExport: false,
    supportsForeignKeys: false,
    rbacLevel: "read-only-or-limited",
    supportedObjects: NO_OBJECTS,
  },
  qdrant: {
    explainMode: "none",
    supportsManualTx: false,
    supportsSessionMonitor: false,
    supportsKillQuery: false,
    supportsSqlInsertExport: false,
    supportsForeignKeys: false,
    rbacLevel: "read-only-or-limited",
    supportedObjects: NO_OBJECTS,
  },
  milvus: {
    explainMode: "none",
    supportsManualTx: false,
    supportsSessionMonitor: false,
    supportsKillQuery: false,
    supportsSqlInsertExport: false,
    supportsForeignKeys: false,
    rbacLevel: "read-only-or-limited",
    supportedObjects: NO_OBJECTS,
  },
  neo4j: {
    explainMode: "none",
    supportsManualTx: false,
    supportsSessionMonitor: false,
    supportsKillQuery: false,
    supportsSqlInsertExport: false,
    supportsForeignKeys: false,
    rbacLevel: "read-only-or-limited",
    supportedObjects: NO_OBJECTS,
  },
  doris: {
    explainMode: "text-only",
    supportsManualTx: false,
    supportsSessionMonitor: true,
    supportsKillQuery: true,
    supportsSqlInsertExport: true,
    supportsForeignKeys: false,
    rbacLevel: "read-only-or-limited",
    supportedObjects: { ...NO_OBJECTS, materializedViews: true },
  },
  starrocks: {
    explainMode: "text-only",
    supportsManualTx: false,
    supportsSessionMonitor: true,
    supportsKillQuery: true,
    supportsSqlInsertExport: true,
    supportsForeignKeys: false,
    rbacLevel: "read-only-or-limited",
    supportedObjects: { ...NO_OBJECTS, materializedViews: true },
  },
  trino: {
    explainMode: "structured-tree",
    supportsManualTx: false,
    supportsSessionMonitor: true,
    supportsKillQuery: true,
    supportsSqlInsertExport: true,
    supportsForeignKeys: false,
    rbacLevel: "none",
    supportedObjects: NO_OBJECTS,
  },
  hive: {
    explainMode: "text-only",
    supportsManualTx: false,
    supportsSessionMonitor: false,
    supportsKillQuery: true,
    supportsSqlInsertExport: true,
    supportsForeignKeys: false,
    rbacLevel: "none",
    supportedObjects: NO_OBJECTS,
  },
  mongodb: {
    explainMode: "document-profile",
    supportsManualTx: false,
    supportsSessionMonitor: true,
    supportsKillQuery: true,
    supportsSqlInsertExport: false,
    supportsForeignKeys: false,
    rbacLevel: "read-only-or-limited",
    supportedObjects: NO_OBJECTS,
  },
  elasticsearch: {
    explainMode: "document-profile",
    supportsManualTx: false,
    supportsSessionMonitor: true,
    supportsKillQuery: true,
    supportsSqlInsertExport: false,
    supportsForeignKeys: false,
    rbacLevel: "read-only-or-limited",
    supportedObjects: NO_OBJECTS,
  },
  redis: {
    explainMode: "none",
    supportsManualTx: false,
    supportsSessionMonitor: true,
    supportsKillQuery: true,
    supportsSqlInsertExport: false,
    supportsForeignKeys: false,
    rbacLevel: "read-only-or-limited",
    supportedObjects: NO_OBJECTS,
  },
  duckdb: {
    explainMode: "text-only",
    supportsManualTx: false,
    supportsSessionMonitor: false,
    supportsKillQuery: false,
    supportsSqlInsertExport: true,
    supportsForeignKeys: false,
    rbacLevel: "none",
    supportedObjects: NO_OBJECTS,
  },
};

export function getCommercialCapabilities(engine: DatabaseEngine): CommercialCapabilities {
  return COMMERCIAL_CAPABILITIES[engine];
}
