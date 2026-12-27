//! Persistent local storage for DB Studio Next:
//! - Connection profiles (with OS-safe credential protection & JSON backup/restore)
//! - Query history, favorites, and retention policy
//! - BI chart definitions
//! - Automation tasks
//! - Security / operation audit log
//! - AI model settings & basemap preferences

pub mod analytics;
pub mod ops_intel;
pub mod remote;
pub mod snippets;
pub mod spatial_governance;
pub mod workbench;

use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, thiserror::Error)]
pub enum StorageError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("Item not found: {0}")]
    NotFound(String),
    #[error("Invalid input: {0}")]
    Invalid(String),
}

pub type Result<T> = std::result::Result<T, StorageError>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RowCountMode {
    /// 可继续遍历统计精确总数（仅适用于中小型 OLTP 预览）
    ExactDrain,
    /// 大表禁止扫完结果流，超过预览上限时仅标记 has_more = true
    HasMoreOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct EngineCapabilities {
    #[serde(default)]
    pub supports_vector_search: bool,
    #[serde(default)]
    pub supports_graph_view: bool,
    /// 是否以 SQL 编辑器作为主入口
    pub supports_sql: bool,
    /// 是否使用 JSON / Query DSL 工作台（如 MongoDB、Elasticsearch）
    pub supports_dsl: bool,
    /// 是否支持表数据行级增删改（TableDataEditor）
    pub supports_row_edit: bool,
    /// 是否支持可视化建表/改表设计器（含完整约束/外键等）
    pub supports_ddl_designer: bool,
    /// 是否支持在 GIS 交换页作为「矢量导入目标库」
    pub supports_gis_import: bool,
    /// 是否支持在 GIS 交换页作为「空间导出源库」
    pub supports_gis_export: bool,
    /// 是否支持传统空间索引诊断（如 GiST / R-Tree）
    pub supports_spatial_index: bool,
    /// 是否支持逻辑 SQL 备份与恢复
    pub supports_backup_sql: bool,
    /// 是否支持结构同步（SchemaDiff）
    pub supports_schema_sync: bool,
    /// 是否支持跨库数据同步（DataSync）
    pub supports_data_sync: bool,
    /// 是否支持服务端真实取消查询（CancelOperation / KILL QUERY）
    pub supports_server_cancel: bool,
    /// 预览行数统计策略
    pub row_count_mode: RowCountMode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ExplainMode {
    None,
    /// 结构化 JSON/XML 树，支持节点耗时/扫描行可视化卡片
    StructuredTree,
    /// 仅支持文本执行计划（格式化高亮展示）
    TextOnly,
    /// 非 SQL 引擎性能剖析（MongoDB executionStats / ES profile）
    DocumentProfile,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RbacSupportLevel {
    None,
    /// 支持完整用户/角色与库表级 GRANT/REVOKE 矩阵
    FullSqlRbac,
    /// 仅只读查看或受限角色查看
    ReadOnlyOrLimited,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct SupportedObjectFlags {
    pub materialized_views: bool,
    pub sequences: bool,
    pub triggers: bool,
    pub procedures: bool,
    pub functions: bool,
    pub packages: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommercialCapabilities {
    pub explain_mode: ExplainMode,
    pub supports_manual_tx: bool,
    pub supports_session_monitor: bool,
    pub supports_kill_query: bool,
    pub supports_sql_insert_export: bool,
    pub supports_foreign_keys: bool,
    pub rbac_level: RbacSupportLevel,
    pub supported_objects: SupportedObjectFlags,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EnvironmentTag {
    Prod,
    Staging,
    Test,
    Dev,
    Local,
}

impl EnvironmentTag {
    pub fn default_color_hex(self) -> &'static str {
        match self {
            Self::Prod => "#DC2626",
            Self::Staging => "#EA580C",
            Self::Test => "#2563EB",
            Self::Dev => "#16A34A",
            Self::Local => "#64748B",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Prod => "生产",
            Self::Staging => "预发",
            Self::Test => "测试",
            Self::Dev => "开发",
            Self::Local => "本地",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DatabaseEngine {
    Postgres,
    Mysql,
    Mariadb,
    Sqlserver,
    Oracle,
    Sqlite,
    Mongodb,
    Doris,
    Starrocks,
    Tidb,
    Clickhouse,
    Trino,
    Hive,
    Elasticsearch,
    Kingbase,
    Opengauss,
    Dm8,
    Redis,
    Oceanbase,
    Greenplum,
    Tdengine,
    Qdrant,
    Milvus,
    Neo4j,
    Duckdb,
}

impl DatabaseEngine {
    pub const ALL: &'static [Self] = &[
        Self::Postgres,
        Self::Mysql,
        Self::Mariadb,
        Self::Sqlserver,
        Self::Oracle,
        Self::Sqlite,
        Self::Mongodb,
        Self::Clickhouse,
        Self::Doris,
        Self::Starrocks,
        Self::Tidb,
        Self::Trino,
        Self::Hive,
        Self::Elasticsearch,
        Self::Kingbase,
        Self::Opengauss,
        Self::Dm8,
        Self::Redis,
        Self::Oceanbase,
        Self::Greenplum,
        Self::Tdengine,
        Self::Qdrant,
        Self::Milvus,
        Self::Neo4j,
        Self::Duckdb,
    ];

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Postgres => "PostgreSQL / PostGIS",
            Self::Mysql => "MySQL",
            Self::Mariadb => "MariaDB",
            Self::Sqlserver => "SQL Server",
            Self::Oracle => "Oracle",
            Self::Sqlite => "SQLite / SpatiaLite",
            Self::Mongodb => "MongoDB",
            Self::Doris => "Apache Doris",
            Self::Starrocks => "StarRocks",
            Self::Oceanbase => "OceanBase",
            Self::Greenplum => "Greenplum",
            Self::Tdengine => "TDengine",
            Self::Qdrant => "Qdrant",
            Self::Milvus => "Milvus",
            Self::Neo4j => "Neo4j",
            Self::Tidb => "TiDB",
            Self::Clickhouse => "ClickHouse",
            Self::Trino => "Trino / Presto",
            Self::Hive => "Hive / Spark SQL",
            Self::Elasticsearch => "Elasticsearch",
            Self::Kingbase => "人大金仓 (KingbaseES)",
            Self::Opengauss => "GaussDB / openGauss",
            Self::Dm8 => "达梦 (DM8)",
            Self::Redis => "Redis",
            Self::Duckdb => "DuckDB",
        }
    }

    pub fn default_port(self) -> Option<u16> {
        match self {
            Self::Postgres => Some(5432),
            Self::Mysql | Self::Mariadb => Some(3306),
            Self::Sqlserver => Some(1433),
            Self::Oracle => Some(1521),
            Self::Mongodb => Some(27017),
            Self::Sqlite => None,
            Self::Doris | Self::Starrocks => Some(9030),
            Self::Oceanbase => Some(2881),
            Self::Greenplum => Some(5432),
            Self::Tdengine => Some(6041),
            Self::Qdrant => Some(6333),
            Self::Milvus => Some(19530),
            Self::Neo4j => Some(7474),
            Self::Tidb => Some(4000),
            Self::Clickhouse => Some(8123),
            Self::Trino => Some(8080),
            Self::Hive => Some(10000),
            Self::Elasticsearch => Some(9200),
            Self::Kingbase => Some(54321),
            Self::Opengauss => Some(5432),
            Self::Dm8 => Some(5236),
            Self::Redis => Some(6379),
            Self::Duckdb => None,
        }
    }

    pub fn capabilities(self) -> EngineCapabilities {
        match self {
            Self::Postgres | Self::Kingbase | Self::Opengauss | Self::Greenplum => EngineCapabilities {
                supports_vector_search: self == Self::Postgres,
                supports_graph_view: false,
                supports_sql: true,
                supports_dsl: false,
                supports_row_edit: true,
                supports_ddl_designer: true,
                supports_gis_import: true,
                supports_gis_export: true,
                supports_spatial_index: true,
                supports_backup_sql: true,
                supports_schema_sync: true,
                supports_data_sync: true,
                supports_server_cancel: false,
                row_count_mode: RowCountMode::ExactDrain,
            },
            Self::Mysql | Self::Mariadb | Self::Tidb | Self::Oceanbase => EngineCapabilities {
                supports_vector_search: false,
                supports_graph_view: false,
                supports_sql: true,
                supports_dsl: false,
                supports_row_edit: true,
                supports_ddl_designer: true,
                supports_gis_import: true,
                supports_gis_export: true,
                supports_spatial_index: true,
                supports_backup_sql: true,
                supports_schema_sync: true,
                supports_data_sync: true,
                supports_server_cancel: false,
                row_count_mode: if matches!(self, Self::Tidb) {
                    RowCountMode::HasMoreOnly
                } else {
                    RowCountMode::ExactDrain
                },
            },
            Self::Sqlite => EngineCapabilities {
                supports_vector_search: false,
                supports_graph_view: false,
                supports_sql: true,
                supports_dsl: false,
                supports_row_edit: true,
                supports_ddl_designer: true,
                supports_gis_import: true,
                supports_gis_export: true,
                supports_spatial_index: false,
                supports_backup_sql: true,
                supports_schema_sync: true,
                supports_data_sync: true,
                supports_server_cancel: false,
                row_count_mode: RowCountMode::ExactDrain,
            },
            Self::Sqlserver | Self::Oracle => EngineCapabilities {
                supports_vector_search: false,
                supports_graph_view: false,
                supports_sql: true,
                supports_dsl: false,
                supports_row_edit: true,
                supports_ddl_designer: true,
                supports_gis_import: true,
                supports_gis_export: true,
                supports_spatial_index: false,
                supports_backup_sql: false,
                supports_schema_sync: true,
                supports_data_sync: true,
                supports_server_cancel: false,
                row_count_mode: RowCountMode::ExactDrain,
            },
            Self::Dm8 => EngineCapabilities {
                supports_vector_search: false,
                supports_graph_view: false,
                supports_sql: true,
                supports_dsl: false,
                supports_row_edit: true,
                supports_ddl_designer: true,
                supports_gis_import: false,
                supports_gis_export: true,
                supports_spatial_index: false,
                supports_backup_sql: false,
                supports_schema_sync: false,
                supports_data_sync: false,
                supports_server_cancel: false,
                row_count_mode: RowCountMode::ExactDrain,
            },
            Self::Doris | Self::Starrocks => EngineCapabilities {
                supports_vector_search: false,
                supports_graph_view: false,
                supports_sql: true,
                supports_dsl: false,
                supports_row_edit: false,
                supports_ddl_designer: false,
                supports_gis_import: false,
                supports_gis_export: true,
                supports_spatial_index: false,
                supports_backup_sql: false,
                supports_schema_sync: false,
                supports_data_sync: false,
                supports_server_cancel: false,
                row_count_mode: RowCountMode::HasMoreOnly,
            },
            Self::Clickhouse => EngineCapabilities {
                supports_vector_search: false,
                supports_graph_view: false,
                supports_sql: true,
                supports_dsl: false,
                supports_row_edit: false,
                supports_ddl_designer: false,
                supports_gis_import: true,
                supports_gis_export: true,
                supports_spatial_index: false,
                supports_backup_sql: false,
                supports_schema_sync: false,
                supports_data_sync: false,
                supports_server_cancel: true,
                row_count_mode: RowCountMode::HasMoreOnly,
            },
            Self::Trino => EngineCapabilities {
                supports_vector_search: false,
                supports_graph_view: false,
                supports_sql: true,
                supports_dsl: false,
                supports_row_edit: false,
                supports_ddl_designer: false,
                supports_gis_import: false,
                supports_gis_export: true,
                supports_spatial_index: false,
                supports_backup_sql: false,
                supports_schema_sync: false,
                supports_data_sync: false,
                supports_server_cancel: true,
                row_count_mode: RowCountMode::HasMoreOnly,
            },
            Self::Hive => EngineCapabilities {
                supports_vector_search: false,
                supports_graph_view: false,
                supports_sql: true,
                supports_dsl: false,
                supports_row_edit: false,
                supports_ddl_designer: false,
                supports_gis_import: false,
                supports_gis_export: true,
                supports_spatial_index: false,
                supports_backup_sql: false,
                supports_schema_sync: false,
                supports_data_sync: false,
                supports_server_cancel: true,
                row_count_mode: RowCountMode::HasMoreOnly,
            },
            Self::Tdengine => EngineCapabilities {
                supports_vector_search: false,
                supports_graph_view: false,
                supports_sql: true,
                supports_dsl: false,
                supports_row_edit: false,
                supports_ddl_designer: false,
                supports_gis_import: false,
                supports_gis_export: false,
                supports_spatial_index: false,
                supports_backup_sql: false,
                supports_schema_sync: false,
                supports_data_sync: false,
                supports_server_cancel: false,
                row_count_mode: RowCountMode::HasMoreOnly,
            },
            Self::Mongodb => EngineCapabilities {
                supports_vector_search: false,
                supports_graph_view: false,
                supports_sql: false,
                supports_dsl: true,
                supports_row_edit: false,
                supports_ddl_designer: false,
                supports_gis_import: false,
                supports_gis_export: false,
                supports_spatial_index: false,
                supports_backup_sql: false,
                supports_schema_sync: false,
                supports_data_sync: false,
                supports_server_cancel: false,
                row_count_mode: RowCountMode::HasMoreOnly,
            },
            Self::Elasticsearch => EngineCapabilities {
                supports_vector_search: false,
                supports_graph_view: false,
                supports_sql: false,
                supports_dsl: true,
                supports_row_edit: false,
                supports_ddl_designer: false,
                supports_gis_import: true,
                supports_gis_export: true,
                supports_spatial_index: false,
                supports_backup_sql: false,
                supports_schema_sync: false,
                supports_data_sync: false,
                supports_server_cancel: false,
                row_count_mode: RowCountMode::HasMoreOnly,
            },
            Self::Qdrant | Self::Milvus => EngineCapabilities {
                supports_vector_search: true,
                supports_graph_view: false,
                supports_sql: false,
                supports_dsl: true,
                supports_row_edit: false,
                supports_ddl_designer: false,
                supports_gis_import: false,
                supports_gis_export: false,
                supports_spatial_index: false,
                supports_backup_sql: false,
                supports_schema_sync: false,
                supports_data_sync: false,
                supports_server_cancel: false,
                row_count_mode: RowCountMode::HasMoreOnly,
            },
            Self::Neo4j => EngineCapabilities {
                supports_vector_search: false,
                supports_graph_view: true,
                supports_sql: true,
                supports_dsl: false,
                supports_row_edit: false,
                supports_ddl_designer: false,
                supports_gis_import: false,
                supports_gis_export: false,
                supports_spatial_index: false,
                supports_backup_sql: false,
                supports_schema_sync: false,
                supports_data_sync: false,
                supports_server_cancel: false,
                row_count_mode: RowCountMode::HasMoreOnly,
            },
            Self::Redis => EngineCapabilities {
                supports_vector_search: false,
                supports_graph_view: false,
                supports_sql: false,
                supports_dsl: true,
                supports_row_edit: false,
                supports_ddl_designer: false,
                supports_gis_import: false,
                supports_gis_export: false,
                supports_spatial_index: false,
                supports_backup_sql: false,
                supports_schema_sync: false,
                supports_data_sync: false,
                supports_server_cancel: false,
                row_count_mode: RowCountMode::HasMoreOnly,
            },
            Self::Duckdb => EngineCapabilities {
                supports_vector_search: false,
                supports_graph_view: false,
                supports_sql: true,
                supports_dsl: false,
                supports_row_edit: false,
                supports_ddl_designer: false,
                supports_gis_import: false,
                supports_gis_export: false,
                supports_spatial_index: false,
                supports_backup_sql: false,
                supports_schema_sync: false,
                supports_data_sync: false,
                supports_server_cancel: false,
                row_count_mode: RowCountMode::HasMoreOnly,
            },
        }
    }

    pub fn is_sql(self) -> bool {
        self.capabilities().supports_sql
    }

    pub fn commercial_capabilities(self) -> CommercialCapabilities {
        match self {
            Self::Postgres | Self::Kingbase | Self::Opengauss | Self::Greenplum => CommercialCapabilities {
                explain_mode: ExplainMode::StructuredTree,
                supports_manual_tx: true,
                supports_session_monitor: true,
                supports_kill_query: true,
                supports_sql_insert_export: true,
                supports_foreign_keys: true,
                rbac_level: RbacSupportLevel::FullSqlRbac,
                supported_objects: SupportedObjectFlags {
                    materialized_views: true,
                    sequences: true,
                    triggers: true,
                    procedures: true,
                    functions: true,
                    packages: matches!(self, Self::Kingbase),
                },
            },
            Self::Mysql | Self::Mariadb | Self::Tidb | Self::Oceanbase => CommercialCapabilities {
                explain_mode: ExplainMode::StructuredTree,
                supports_manual_tx: true,
                supports_session_monitor: true,
                supports_kill_query: true,
                supports_sql_insert_export: true,
                supports_foreign_keys: true,
                rbac_level: RbacSupportLevel::FullSqlRbac,
                supported_objects: SupportedObjectFlags {
                    materialized_views: false,
                    sequences: matches!(self, Self::Mariadb),
                    triggers: true,
                    procedures: true,
                    functions: true,
                    packages: false,
                },
            },
            Self::Sqlserver => CommercialCapabilities {
                explain_mode: ExplainMode::StructuredTree,
                supports_manual_tx: true,
                supports_session_monitor: true,
                supports_kill_query: true,
                supports_sql_insert_export: true,
                supports_foreign_keys: true,
                rbac_level: RbacSupportLevel::FullSqlRbac,
                supported_objects: SupportedObjectFlags {
                    materialized_views: false,
                    sequences: true,
                    triggers: true,
                    procedures: true,
                    functions: true,
                    packages: false,
                },
            },
            Self::Oracle | Self::Dm8 => CommercialCapabilities {
                explain_mode: ExplainMode::StructuredTree,
                supports_manual_tx: true,
                supports_session_monitor: true,
                supports_kill_query: true,
                supports_sql_insert_export: true,
                supports_foreign_keys: true,
                rbac_level: RbacSupportLevel::FullSqlRbac,
                supported_objects: SupportedObjectFlags {
                    materialized_views: true,
                    sequences: true,
                    triggers: true,
                    procedures: true,
                    functions: true,
                    packages: true,
                },
            },
            Self::Sqlite => CommercialCapabilities {
                explain_mode: ExplainMode::TextOnly,
                supports_manual_tx: true,
                supports_session_monitor: false,
                supports_kill_query: false,
                supports_sql_insert_export: true,
                supports_foreign_keys: true,
                rbac_level: RbacSupportLevel::None,
                supported_objects: SupportedObjectFlags {
                    triggers: true,
                    ..SupportedObjectFlags::default()
                },
            },
            Self::Clickhouse => CommercialCapabilities {
                explain_mode: ExplainMode::TextOnly,
                supports_manual_tx: false,
                supports_session_monitor: true,
                supports_kill_query: true,
                supports_sql_insert_export: true,
                supports_foreign_keys: false,
                rbac_level: RbacSupportLevel::ReadOnlyOrLimited,
                supported_objects: SupportedObjectFlags {
                    materialized_views: true,
                    functions: true,
                    ..SupportedObjectFlags::default()
                },
            },
            Self::Doris | Self::Starrocks => CommercialCapabilities {
                explain_mode: ExplainMode::TextOnly,
                supports_manual_tx: false,
                supports_session_monitor: true,
                supports_kill_query: true,
                supports_sql_insert_export: true,
                supports_foreign_keys: false,
                rbac_level: RbacSupportLevel::ReadOnlyOrLimited,
                supported_objects: SupportedObjectFlags {
                    materialized_views: true,
                    ..SupportedObjectFlags::default()
                },
            },
            Self::Trino => CommercialCapabilities {
                explain_mode: ExplainMode::StructuredTree,
                supports_manual_tx: false,
                supports_session_monitor: true,
                supports_kill_query: true,
                supports_sql_insert_export: true,
                supports_foreign_keys: false,
                rbac_level: RbacSupportLevel::None,
                supported_objects: SupportedObjectFlags::default(),
            },
            Self::Hive => CommercialCapabilities {
                explain_mode: ExplainMode::TextOnly,
                supports_manual_tx: false,
                supports_session_monitor: false,
                supports_kill_query: true,
                supports_sql_insert_export: true,
                supports_foreign_keys: false,
                rbac_level: RbacSupportLevel::None,
                supported_objects: SupportedObjectFlags::default(),
            },
            Self::Tdengine => CommercialCapabilities {
                explain_mode: ExplainMode::TextOnly,
                supports_manual_tx: false,
                supports_session_monitor: false,
                supports_kill_query: false,
                supports_sql_insert_export: false,
                supports_foreign_keys: false,
                rbac_level: RbacSupportLevel::ReadOnlyOrLimited,
                supported_objects: SupportedObjectFlags::default(),
            },
            Self::Mongodb => CommercialCapabilities {
                explain_mode: ExplainMode::DocumentProfile,
                supports_manual_tx: false,
                supports_session_monitor: true,
                supports_kill_query: true,
                supports_sql_insert_export: false,
                supports_foreign_keys: false,
                rbac_level: RbacSupportLevel::ReadOnlyOrLimited,
                supported_objects: SupportedObjectFlags::default(),
            },
            Self::Elasticsearch => CommercialCapabilities {
                explain_mode: ExplainMode::DocumentProfile,
                supports_manual_tx: false,
                supports_session_monitor: true,
                supports_kill_query: true,
                supports_sql_insert_export: false,
                supports_foreign_keys: false,
                rbac_level: RbacSupportLevel::ReadOnlyOrLimited,
                supported_objects: SupportedObjectFlags::default(),
            },
            Self::Qdrant | Self::Milvus | Self::Neo4j => CommercialCapabilities {
                explain_mode: ExplainMode::None,
                supports_manual_tx: false,
                supports_session_monitor: false,
                supports_kill_query: false,
                supports_sql_insert_export: false,
                supports_foreign_keys: false,
                rbac_level: RbacSupportLevel::ReadOnlyOrLimited,
                supported_objects: SupportedObjectFlags::default(),
            },
            Self::Redis => CommercialCapabilities {
                explain_mode: ExplainMode::None,
                supports_manual_tx: false,
                supports_session_monitor: true,
                supports_kill_query: true,
                supports_sql_insert_export: false,
                supports_foreign_keys: false,
                rbac_level: RbacSupportLevel::ReadOnlyOrLimited,
                supported_objects: SupportedObjectFlags::default(),
            },
            Self::Duckdb => CommercialCapabilities {
                explain_mode: ExplainMode::TextOnly,
                supports_manual_tx: false,
                supports_session_monitor: false,
                supports_kill_query: false,
                supports_sql_insert_export: true,
                supports_foreign_keys: false,
                rbac_level: RbacSupportLevel::None,
                supported_objects: SupportedObjectFlags::default(),
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum TlsMode {
    #[default]
    Disable,
    Require,
    VerifyCa,
    VerifyFull,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SshTunnelConfig {
    pub enabled: bool,
    pub host: String,
    #[serde(default = "default_ssh_port")]
    pub port: u16,
    pub username: String,
    #[serde(default)]
    pub password: Option<String>,
    #[serde(default)]
    pub private_key_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub private_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_fingerprint: Option<String>,
    #[serde(default)]
    pub passphrase: Option<String>,
}

fn default_ssh_port() -> u16 {
    22
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionProfile {
    pub id: String,
    pub name: String,
    pub engine: DatabaseEngine,
    #[serde(default)]
    pub host: Option<String>,
    #[serde(default)]
    pub port: Option<u16>,
    #[serde(default)]
    pub database: Option<String>,
    #[serde(default)]
    pub user: Option<String>,
    #[serde(default)]
    pub password: Option<String>,
    #[serde(default)]
    pub path: Option<String>,
    /// MongoDB full connection URI (may embed credentials). Kept only in the local encrypted store.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uri: Option<String>,
    /// SQL Server: force an encrypted TDS connection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encrypt: Option<bool>,
    /// SQL Server: trust the server certificate without CA validation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trust_server_certificate: Option<bool>,
    #[serde(default)]
    pub ssl: bool,
    #[serde(default)]
    pub tls_mode: TlsMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tls_ca_pem: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tls_client_cert_pem: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tls_client_key_pem: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tls_client_key_passphrase: Option<String>,
    #[serde(default)]
    pub read_only: bool,
    #[serde(default)]
    pub ssh: Option<SshTunnelConfig>,
    #[serde(default)]
    pub service_name: Option<String>,
    #[serde(default)]
    pub created_at: DateTime<Utc>,
    #[serde(default)]
    pub updated_at: DateTime<Utc>,
}

impl ConnectionProfile {
    pub fn new_sqlite(name: impl Into<String>, path: impl Into<String>) -> Self {
        let now = Utc::now();
        Self {
            id: Uuid::new_v4().to_string(),
            name: name.into(),
            engine: DatabaseEngine::Sqlite,
            host: None,
            port: None,
            database: None,
            user: None,
            password: None,
            path: Some(path.into()),
            uri: None,
            encrypt: None,
            trust_server_certificate: None,
            ssl: false,
            tls_mode: TlsMode::Disable,
            tls_ca_pem: None,
            tls_client_cert_pem: None,
            tls_client_key_pem: None,
            tls_client_key_passphrase: None,
            read_only: false,
            ssh: None,
            service_name: None,
            created_at: now,
            updated_at: now,
        }
    }

    pub fn new_duckdb(name: impl Into<String>, path: impl Into<String>) -> Self {
        let mut p = Self::new_sqlite(name, path);
        p.engine = DatabaseEngine::Duckdb;
        p
    }

    pub fn endpoint_label(&self) -> String {
        match self.engine {
            DatabaseEngine::Sqlite | DatabaseEngine::Duckdb => {
                self.path.clone().unwrap_or_else(|| ":memory:".into())
            }
            _ => {
                let host = self.host.as_deref().unwrap_or("localhost");
                let port = self.port.or_else(|| self.engine.default_port()).unwrap_or(0);
                let db = self.database.as_deref().unwrap_or("");
                if db.is_empty() {
                    format!("{host}:{port}")
                } else {
                    format!("{host}:{port}/{db}")
                }
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueryHistoryEntry {
    pub id: String,
    pub connection_id: String,
    pub connection_name: String,
    pub sql: String,
    pub executed_at: DateTime<Utc>,
    pub duration_ms: u64,
    pub row_count: Option<usize>,
    pub status: String,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueryFavorite {
    pub id: String,
    pub name: String,
    pub sql: String,
    #[serde(default)]
    pub connection_id: Option<String>,
    #[serde(default)]
    pub connection_name: String,
    #[serde(default)]
    pub engine: String,
    #[serde(default)]
    pub tags: Vec<String>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueryHistoryStore {
    pub entries: Vec<QueryHistoryEntry>,
    pub favorites: Vec<QueryFavorite>,
    #[serde(default = "default_retention")]
    pub retention_limit: usize,
    #[serde(default)]
    pub retention_days: Option<u32>,
}

fn default_retention() -> usize {
    80
}

impl Default for QueryHistoryStore {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            favorites: Vec::new(),
            retention_limit: default_retention(),
            retention_days: None,
        }
    }
}

/// Apply retention policy (days then max entries) in place. Oldest entries are dropped first.
pub fn trim_history(store: &mut QueryHistoryStore) {
    if store.retention_limit == 0 {
        store.retention_limit = 1;
    }
    if let Some(days) = store.retention_days {
        if days >= 1 {
            let cutoff = Utc::now() - chrono::Duration::days(days as i64);
            store.entries.retain(|entry| entry.executed_at >= cutoff);
        }
    }
    if store.entries.len() > store.retention_limit {
        let excess = store.entries.len() - store.retention_limit;
        store.entries.drain(0..excess);
    }
    store.favorites.truncate(20);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChartKind {
    Bar,
    Line,
    Area,
    Scatter,
    Pie,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BiChartConfig {
    pub id: String,
    pub name: String,
    pub connection_id: String,
    pub sql: String,
    pub chart_kind: ChartKind,
    pub x_column: String,
    pub y_column: String,
    #[serde(default)]
    pub aggregation: Option<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutomationTask {
    pub id: String,
    pub name: String,
    pub task_kind: String, // "sql" | "export" | "gis_convert"
    pub schedule_cron: String,
    pub payload_json: String,
    pub enabled: bool,
    #[serde(default)]
    pub last_run_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub last_status: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuditLogEntry {
    pub id: String,
    pub timestamp: DateTime<Utc>,
    pub category: String,
    pub action: String,
    pub detail: String,
    pub outcome: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatModelConfig {
    pub id: String,
    pub name: String,
    pub base_url: String,
    pub model: String,
    #[serde(default)]
    pub api_key: String,
    #[serde(default = "default_temp")]
    pub temperature: f32,
    #[serde(default = "default_max_tokens")]
    pub max_output_tokens: u32,
    #[serde(default = "default_timeout_ms")]
    pub timeout_ms: u64,
    #[serde(default = "default_true")]
    pub streaming: bool,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiModelSettings {
    pub base_url: String,
    pub model: String,
    #[serde(default)]
    pub api_key: String,
    #[serde(default = "default_temp")]
    pub temperature: f32,
    #[serde(default = "default_max_tokens")]
    pub max_output_tokens: u32,
    #[serde(default = "default_timeout_ms")]
    pub timeout_ms: u64,
    #[serde(default)]
    pub chat_models: Vec<ChatModelConfig>,
    #[serde(default)]
    pub default_chat_id: Option<String>,
    #[serde(default)]
    pub emb_enabled: bool,
    #[serde(default = "default_emb_provider")]
    pub emb_provider: String,
    #[serde(default = "default_emb_model")]
    pub emb_model: String,
    #[serde(default = "default_base_url")]
    pub emb_base_url: String,
    #[serde(default)]
    pub emb_api_key: String,
    #[serde(default = "default_emb_dimensions")]
    pub emb_dimensions: u32,
    #[serde(default = "default_emb_batch_size")]
    pub emb_batch_size: u32,
    #[serde(default = "default_timeout_ms")]
    pub emb_timeout_ms: u64,
    #[serde(default)]
    pub rerank_enabled: bool,
    #[serde(default = "default_rerank_provider")]
    pub rerank_provider: String,
    #[serde(default = "default_rerank_model")]
    pub rerank_model: String,
    #[serde(default = "default_base_url")]
    pub rerank_base_url: String,
    #[serde(default)]
    pub rerank_api_key: String,
    #[serde(default = "default_timeout_ms")]
    pub rerank_timeout_ms: u64,
}

fn default_temp() -> f32 {
    0.2
}
fn default_max_tokens() -> u32 {
    2048
}
fn default_timeout_ms() -> u64 {
    60_000
}
fn default_true() -> bool {
    true
}
fn default_base_url() -> String {
    "https://dashscope.aliyuncs.com/compatible-mode/v1".into()
}
fn default_emb_provider() -> String {
    "openai-compatible".into()
}
fn default_emb_model() -> String {
    "text-embedding-v4".into()
}
fn default_emb_dimensions() -> u32 {
    1024
}
fn default_emb_batch_size() -> u32 {
    10
}
fn default_rerank_provider() -> String {
    "dashscope".into()
}
fn default_rerank_model() -> String {
    "gte-rerank-v2".into()
}

impl Default for AiModelSettings {
    fn default() -> Self {
        Self {
            base_url: default_base_url(),
            model: "qwen3.6-flash".into(),
            api_key: String::new(),
            temperature: default_temp(),
            max_output_tokens: default_max_tokens(),
            timeout_ms: default_timeout_ms(),
            chat_models: Vec::new(),
            default_chat_id: None,
            emb_enabled: false,
            emb_provider: default_emb_provider(),
            emb_model: default_emb_model(),
            emb_base_url: default_base_url(),
            emb_api_key: String::new(),
            emb_dimensions: default_emb_dimensions(),
            emb_batch_size: default_emb_batch_size(),
            emb_timeout_ms: default_timeout_ms(),
            rerank_enabled: false,
            rerank_provider: default_rerank_provider(),
            rerank_model: default_rerank_model(),
            rerank_base_url: default_base_url(),
            rerank_api_key: String::new(),
            rerank_timeout_ms: default_timeout_ms(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BasemapConfig {
    pub id: String,
    pub name: String,
    pub url_template: String,
    pub crs: String, // "EPSG:3857" | "GCJ02" | "BD09"
    #[serde(default = "default_min_zoom")]
    pub min_zoom: u8,
    pub max_zoom: u8,
    #[serde(default = "default_opacity")]
    pub opacity: f32,
    #[serde(default)]
    pub subdomains: String,
    pub enabled: bool,
}

fn default_min_zoom() -> u8 {
    0
}
fn default_opacity() -> f32 {
    1.0
}

impl BasemapConfig {
    pub fn defaults() -> Vec<Self> {
        vec![
            Self {
                id: "osm".into(),
                name: "OpenStreetMap".into(),
                url_template: "https://tile.openstreetmap.org/{z}/{x}/{y}.png".into(),
                crs: "EPSG:3857".into(),
                min_zoom: 0,
                max_zoom: 19,
                opacity: 1.0,
                subdomains: String::new(),
                enabled: true,
            },
            Self {
                id: "carto-light".into(),
                name: "CartoDB Positron (浅色)".into(),
                url_template: "https://basemaps.cartocdn.com/light_all/{z}/{x}/{y}.png".into(),
                crs: "EPSG:3857".into(),
                min_zoom: 0,
                max_zoom: 20,
                opacity: 1.0,
                subdomains: String::new(),
                enabled: true,
            },
            Self {
                id: "amap-vec".into(),
                name: "高德矢量 (GCJ-02)".into(),
                url_template: "https://webrd01.is.autonavi.com/appmaptile?lang=zh_cn&size=1&scale=1&style=8&x={x}&y={y}&z={z}".into(),
                crs: "GCJ02".into(),
                min_zoom: 0,
                max_zoom: 18,
                opacity: 1.0,
                subdomains: String::new(),
                enabled: true,
            },
        ]
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiLayoutState {
    #[serde(default = "default_sidebar_width")]
    pub sidebar_width: f32,
    #[serde(default = "default_sidebar_conn_height")]
    pub sidebar_conn_height: f32,
}

fn default_sidebar_width() -> f32 {
    300.0
}
fn default_sidebar_conn_height() -> f32 {
    384.0
}

impl Default for UiLayoutState {
    fn default() -> Self {
        Self {
            sidebar_width: default_sidebar_width(),
            sidebar_conn_height: default_sidebar_conn_height(),
        }
    }
}

/// Manages JSON-backed persistent state in the user's app config directory.
#[derive(Debug, Clone)]
pub struct LocalStore {
    root: PathBuf,
}

impl LocalStore {
    pub fn default_dir() -> PathBuf {
        dirs::config_dir()
            .unwrap_or_else(std::env::temp_dir)
            .join("db-studio-next")
    }

    pub fn open(root: impl Into<PathBuf>) -> Result<Self> {
        let root = root.into();
        std::fs::create_dir_all(&root)?;
        Ok(Self { root })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn read_json<T: for<'de> Deserialize<'de> + Default>(&self, name: &str) -> Result<T> {
        let path = self.root.join(name);
        if !path.is_file() {
            return Ok(T::default());
        }
        let text = std::fs::read_to_string(path)?;
        Ok(serde_json::from_str(&text)?)
    }

    fn write_json<T: Serialize>(&self, name: &str, value: &T) -> Result<()> {
        let path = self.root.join(name);
        let tmp = self.root.join(format!("{name}.tmp"));
        let json = serde_json::to_string_pretty(value)?;
        std::fs::write(&tmp, json)?;
        std::fs::rename(tmp, path)?;
        Ok(())
    }

    pub fn load_connections(&self) -> Result<Vec<ConnectionProfile>> {
        self.read_json("connections.json")
    }

    pub fn save_connections(&self, items: &[ConnectionProfile]) -> Result<()> {
        self.write_json("connections.json", &items)
    }

    pub fn load_history(&self) -> Result<QueryHistoryStore> {
        self.read_json("query-history.json")
    }

    pub fn save_history(&self, store: &QueryHistoryStore) -> Result<()> {
        let mut trimmed = store.clone();
        trim_history(&mut trimmed);
        self.write_json("query-history.json", &trimmed)
    }

    pub fn load_bi_charts(&self) -> Result<Vec<BiChartConfig>> {
        self.read_json("bi-charts.json")
    }

    pub fn save_bi_charts(&self, charts: &[BiChartConfig]) -> Result<()> {
        self.write_json("bi-charts.json", &charts)
    }

    pub fn load_automations(&self) -> Result<Vec<AutomationTask>> {
        self.read_json("automations.json")
    }

    pub fn save_automations(&self, tasks: &[AutomationTask]) -> Result<()> {
        self.write_json("automations.json", &tasks)
    }

    pub fn load_ai_settings(&self) -> Result<AiModelSettings> {
        let path = self.root.join("ai-settings.json");
        if !path.is_file() {
            return Ok(AiModelSettings::default());
        }
        let text = std::fs::read_to_string(path)?;
        Ok(serde_json::from_str(&text)?)
    }

    pub fn save_ai_settings(&self, settings: &AiModelSettings) -> Result<()> {
        self.write_json("ai-settings.json", settings)
    }

    pub fn load_basemaps(&self) -> Result<Vec<BasemapConfig>> {
        let items: Vec<BasemapConfig> = self.read_json("basemaps.json")?;
        if items.is_empty() {
            Ok(BasemapConfig::defaults())
        } else {
            Ok(items)
        }
    }

    pub fn save_basemaps(&self, basemaps: &[BasemapConfig]) -> Result<()> {
        self.write_json("basemaps.json", &basemaps)
    }

    pub fn load_ui_layout(&self) -> Result<UiLayoutState> {
        let state: UiLayoutState = self.read_json("ui-layout.json")?;
        Ok(UiLayoutState {
            sidebar_width: state.sidebar_width.clamp(220.0, 480.0),
            sidebar_conn_height: state.sidebar_conn_height.clamp(110.0, 1200.0),
        })
    }

    pub fn save_ui_layout(&self, layout: &UiLayoutState) -> Result<()> {
        let clamped = UiLayoutState {
            sidebar_width: layout.sidebar_width.clamp(220.0, 480.0),
            sidebar_conn_height: layout.sidebar_conn_height.clamp(110.0, 1200.0),
        };
        self.write_json("ui-layout.json", &clamped)
    }

    pub fn append_audit(&self, category: &str, action: &str, detail: &str, outcome: &str) -> Result<()> {
        let mut entries: Vec<AuditLogEntry> = self.read_json("audit-log.json")?;
        entries.push(AuditLogEntry {
            id: Uuid::new_v4().to_string(),
            timestamp: Utc::now(),
            category: category.into(),
            action: action.into(),
            detail: detail.into(),
            outcome: outcome.into(),
        });
        if entries.len() > 500 {
            let excess = entries.len() - 500;
            entries.drain(0..excess);
        }
        self.write_json("audit-log.json", &entries)
    }

    pub fn load_audit_log(&self) -> Result<Vec<AuditLogEntry>> {
        self.read_json("audit-log.json")
    }

    pub fn clear_audit_log(&self) -> Result<()> {
        self.write_json("audit-log.json", &Vec::<AuditLogEntry>::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrips_connections_and_history() {
        let dir = std::env::temp_dir().join(format!("dbstudio-storage-test-{}", Uuid::new_v4()));
        let store = LocalStore::open(&dir).unwrap();
        let profile = ConnectionProfile::new_sqlite("Local Test", "demo.sqlite");
        store.save_connections(&[profile.clone()]).unwrap();
        let loaded = store.load_connections().unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].name, "Local Test");
        assert_eq!(loaded[0].engine, DatabaseEngine::Sqlite);

        let mut hist = QueryHistoryStore {
            retention_limit: 2,
            ..Default::default()
        };
        for i in 0..5 {
            hist.entries.push(QueryHistoryEntry {
                id: format!("h{i}"),
                connection_id: profile.id.clone(),
                connection_name: profile.name.clone(),
                sql: format!("SELECT {i}"),
                executed_at: Utc::now(),
                duration_ms: i as u64,
                row_count: Some(1),
                status: "success".into(),
                error: None,
            });
        }
        store.save_history(&hist).unwrap();
        let loaded_hist = store.load_history().unwrap();
        assert_eq!(loaded_hist.entries.len(), 2);
        assert_eq!(loaded_hist.entries[0].id, "h3");
        let _ = std::fs::remove_dir_all(&dir);
    }


    #[test]
    fn history_retention_days_and_favorite_metadata_roundtrip() {
        let dir = std::env::temp_dir().join(format!("dbstudio-storage-hist-test-{}", Uuid::new_v4()));
        let store = LocalStore::open(&dir).unwrap();
        let now = Utc::now();
        let mut hist = QueryHistoryStore {
            retention_limit: 10,
            retention_days: Some(5),
            ..Default::default()
        };
        hist.entries.push(QueryHistoryEntry {
            id: "old".into(),
            connection_id: "c1".into(),
            connection_name: "PG".into(),
            sql: "SELECT 1".into(),
            executed_at: now - chrono::Duration::days(10),
            duration_ms: 1,
            row_count: Some(1),
            status: "success".into(),
            error: None,
        });
        hist.entries.push(QueryHistoryEntry {
            id: "new".into(),
            connection_id: "c1".into(),
            connection_name: "PG".into(),
            sql: "SELECT 2".into(),
            executed_at: now - chrono::Duration::days(1),
            duration_ms: 2,
            row_count: Some(1),
            status: "success".into(),
            error: None,
        });
        hist.favorites.push(QueryFavorite {
            id: "f1".into(),
            name: "demo".into(),
            sql: "SELECT 2".into(),
            connection_id: Some("c1".into()),
            connection_name: "PG".into(),
            engine: "postgres".into(),
            tags: Vec::new(),
            updated_at: now,
        });
        store.save_history(&hist).unwrap();
        let loaded = store.load_history().unwrap();
        assert_eq!(loaded.entries.len(), 1);
        assert_eq!(loaded.entries[0].id, "new");
        assert_eq!(loaded.retention_limit, 10);
        assert_eq!(loaded.retention_days, Some(5));
        assert_eq!(loaded.favorites.len(), 1);
        assert_eq!(loaded.favorites[0].connection_name, "PG");
        assert_eq!(loaded.favorites[0].engine, "postgres");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_ai_basemap_json_and_audit_clear_roundtrip() {
        let dir = std::env::temp_dir().join(format!("dbstudio-storage-i-test-{}", Uuid::new_v4()));
        let store = LocalStore::open(&dir).unwrap();

        // Legacy files saved before chat/emb/rerank grouping and basemap detail fields.
        let legacy_ai = r#"{"baseUrl":"https://dashscope.aliyuncs.com/compatible-mode/v1","model":"qwen3.8-flash","apiKey":"k","temperature":0.2,"maxOutputTokens":2048,"timeoutMs":60000}"#;
        let ai: AiModelSettings = serde_json::from_str(legacy_ai).unwrap();
        assert_eq!(ai.model, "qwen3.8-flash");
        assert!(ai.chat_models.is_empty());
        assert_eq!(ai.emb_provider, "openai-compatible");
        assert_eq!(ai.emb_model, "text-embedding-v4");
        assert_eq!(ai.emb_dimensions, 1024);
        assert_eq!(ai.emb_timeout_ms, 60_000);
        assert_eq!(ai.rerank_provider, "dashscope");
        assert_eq!(ai.rerank_model, "gte-rerank-v2");
        assert_eq!(ai.rerank_timeout_ms, 60_000);

        let legacy_basemap = r#"{"id":"osm","name":"OpenStreetMap","urlTemplate":"https://tile.openstreetmap.org/{z}/{x}/{y}.png","crs":"EPSG:3857","maxZoom":19,"enabled":true}"#;
        let bm: BasemapConfig = serde_json::from_str(legacy_basemap).unwrap();
        assert_eq!(bm.min_zoom, 0);
        assert!((bm.opacity - 1.0).abs() < 1e-6);
        assert!(bm.subdomains.is_empty());

        let saved = vec![
            BasemapConfig {
                id: "custom".into(),
                name: "Custom".into(),
                url_template: "https://{s}.example.com/{z}/{x}/{y}.png".into(),
                crs: "EPSG:3857".into(),
                min_zoom: 2,
                max_zoom: 18,
                opacity: 0.55,
                subdomains: "a,b,c".into(),
                enabled: true,
            }
        ];
        store.save_basemaps(&saved).unwrap();
        let loaded = store.load_basemaps().unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].subdomains, "a,b,c");
        assert!((loaded[0].opacity - 0.55).abs() < 1e-6);

        store.append_audit("query", "执行 SQL", "SELECT 1", "success").unwrap();
        store.append_audit("ddl", "执行 DDL", "CREATE TABLE t(id int)", "success").unwrap();
        let logs = store.load_audit_log().unwrap();
        assert_eq!(logs.len(), 2);
        store.clear_audit_log().unwrap();
        assert!(store.load_audit_log().unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ui_layout_state_defaults_clamps_and_persists() {
        let dir = std::env::temp_dir().join(format!("dbstudio-storage-ui-test-{}", Uuid::new_v4()));
        let store = LocalStore::open(&dir).unwrap();
        let defaults = store.load_ui_layout().unwrap_or_default();
        assert_eq!(defaults.sidebar_width, 300.0);
        assert_eq!(defaults.sidebar_conn_height, 384.0);

        store
            .save_ui_layout(&UiLayoutState {
                sidebar_width: 420.0,
                sidebar_conn_height: 510.0,
            })
            .unwrap();
        let loaded = store.load_ui_layout().unwrap();
        assert_eq!(loaded.sidebar_width, 420.0);
        assert_eq!(loaded.sidebar_conn_height, 510.0);

        // Out-of-range values are clamped consistently on save and load.
        store
            .save_ui_layout(&UiLayoutState {
                sidebar_width: 9999.0,
                sidebar_conn_height: 5.0,
            })
            .unwrap();
        let clamped = store.load_ui_layout().unwrap();
        assert_eq!(clamped.sidebar_width, 480.0);
        assert_eq!(clamped.sidebar_conn_height, 110.0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn engine_capabilities_and_ports_are_consistent() {
        assert_eq!(DatabaseEngine::ALL.len(), 25);
        assert_eq!(DatabaseEngine::Doris.default_port(), Some(9030));
        assert_eq!(DatabaseEngine::Starrocks.default_port(), Some(9030));
        assert_eq!(DatabaseEngine::Oceanbase.default_port(), Some(2881));
        assert_eq!(DatabaseEngine::Greenplum.default_port(), Some(5432));
        assert_eq!(DatabaseEngine::Tdengine.default_port(), Some(6041));
        assert_eq!(DatabaseEngine::Qdrant.default_port(), Some(6333));
        assert_eq!(DatabaseEngine::Milvus.default_port(), Some(19530));
        assert_eq!(DatabaseEngine::Neo4j.default_port(), Some(7474));
        assert!(DatabaseEngine::Qdrant.capabilities().supports_vector_search);
        assert!(DatabaseEngine::Milvus.capabilities().supports_vector_search);
        assert!(DatabaseEngine::Neo4j.capabilities().supports_graph_view);
        assert_eq!(DatabaseEngine::Tidb.default_port(), Some(4000));
        assert_eq!(DatabaseEngine::Clickhouse.default_port(), Some(8123));
        assert_eq!(DatabaseEngine::Trino.default_port(), Some(8080));
        assert_eq!(DatabaseEngine::Elasticsearch.default_port(), Some(9200));
        assert_eq!(DatabaseEngine::Kingbase.default_port(), Some(54321));
        assert_eq!(DatabaseEngine::Opengauss.default_port(), Some(5432));
        assert_eq!(DatabaseEngine::Dm8.default_port(), Some(5236));
        assert_eq!(DatabaseEngine::Redis.default_port(), Some(6379));
        assert_eq!(DatabaseEngine::Redis.display_name(), "Redis");
        assert_eq!(DatabaseEngine::Duckdb.default_port(), None);
        assert_eq!(DatabaseEngine::Duckdb.display_name(), "DuckDB");

        for eng in [
            DatabaseEngine::Doris,
            DatabaseEngine::Starrocks,
            DatabaseEngine::Clickhouse,
            DatabaseEngine::Trino,
            DatabaseEngine::Hive,
        ] {
            let caps = eng.capabilities();
            assert!(caps.supports_sql);
            assert!(!caps.supports_row_edit);
            assert_eq!(caps.row_count_mode, RowCountMode::HasMoreOnly);
        }

        let es_caps = DatabaseEngine::Elasticsearch.capabilities();
        assert!(!es_caps.supports_sql);
        assert!(es_caps.supports_dsl);
        assert!(es_caps.supports_gis_import);
        assert!(es_caps.supports_gis_export);
        assert_eq!(es_caps.row_count_mode, RowCountMode::HasMoreOnly);

        let redis_caps = DatabaseEngine::Redis.capabilities();
        assert!(!redis_caps.supports_sql);
        assert!(redis_caps.supports_dsl);
        assert!(!redis_caps.supports_row_edit);
        assert!(!redis_caps.supports_ddl_designer);
        assert!(!redis_caps.supports_gis_import);
        assert!(!redis_caps.supports_gis_export);
        assert!(!redis_caps.supports_spatial_index);
        assert!(!redis_caps.supports_backup_sql);
        assert!(!redis_caps.supports_schema_sync);
        assert!(!redis_caps.supports_data_sync);
        assert!(!redis_caps.supports_server_cancel);
        assert_eq!(redis_caps.row_count_mode, RowCountMode::HasMoreOnly);

        let redis_comm = DatabaseEngine::Redis.commercial_capabilities();
        assert_eq!(redis_comm.explain_mode, ExplainMode::None);
        assert!(!redis_comm.supports_manual_tx);
        assert!(redis_comm.supports_session_monitor);
        assert!(redis_comm.supports_kill_query);
        assert!(!redis_comm.supports_sql_insert_export);
        assert!(!redis_comm.supports_foreign_keys);
        assert_eq!(redis_comm.rbac_level, RbacSupportLevel::ReadOnlyOrLimited);
        assert_eq!(redis_comm.supported_objects, SupportedObjectFlags::default());

        let mut redis_profile = ConnectionProfile::new_sqlite("Redis Test", "");
        redis_profile.engine = DatabaseEngine::Redis;
        redis_profile.path = None;
        redis_profile.host = Some("127.0.0.1".into());
        assert_eq!(redis_profile.endpoint_label(), "127.0.0.1:6379");
        redis_profile.database = Some("0".into());
        assert_eq!(redis_profile.endpoint_label(), "127.0.0.1:6379/0");

        let duckdb_caps = DatabaseEngine::Duckdb.capabilities();
        assert!(duckdb_caps.supports_sql);
        assert!(!duckdb_caps.supports_dsl);
        assert!(!duckdb_caps.supports_row_edit);
        assert_eq!(duckdb_caps.row_count_mode, RowCountMode::HasMoreOnly);
        let duckdb_comm = DatabaseEngine::Duckdb.commercial_capabilities();
        assert_eq!(duckdb_comm.explain_mode, ExplainMode::TextOnly);
        assert!(duckdb_comm.supports_sql_insert_export);
        assert!(!duckdb_comm.supports_session_monitor);
        assert_eq!(duckdb_comm.rbac_level, RbacSupportLevel::None);
        let duckdb_profile = ConnectionProfile::new_duckdb("DuckDB Test", "analytics.duckdb");
        assert_eq!(duckdb_profile.engine, DatabaseEngine::Duckdb);
        assert_eq!(duckdb_profile.endpoint_label(), "analytics.duckdb");

        assert!(DatabaseEngine::Clickhouse.capabilities().supports_server_cancel);
        assert!(DatabaseEngine::Trino.capabilities().supports_server_cancel);
        assert!(DatabaseEngine::Hive.capabilities().supports_server_cancel);
    }
}
