//! Unified database engine layer for DB Studio Next.
//!
//! Provides a single async interface over:
//! - SQLite / SpatiaLite (embedded `rusqlite`, bundled)
//! - PostgreSQL / PostGIS (`tokio-postgres`)
//! - MySQL / MariaDB (`mysql_async`, pure Rust TLS)
//! - SQL Server (`tiberius`, pure Rust TDS, zero ODBC)
//! - MongoDB (`mongodb`, official pure Rust async driver)
//! - Oracle (`oracle-rs`, pure Rust TNS/TTC Thin Mode — zero Instant Client / ODPI-C)
//!
//! Plus pure Rust utilities for:
//! - Dialect-aware SQL Query Builder
//! - Schema Diff & DDL generation
//! - Logical SQL backup/restore helpers
//! - Table transfer & preview row limiting (1,000 rows / 16 MiB cap)

pub mod backup;
pub mod clickhouse;
pub mod diagnostics;
pub mod dm8;
#[cfg(feature = "duckdb-bundled")]
pub mod duckdb;
pub mod elasticsearch;
pub mod er_model;
pub mod explain;
pub mod export;
pub mod graph;
pub mod mongodb;
pub mod monitor;
pub mod neo4j;
pub mod mysql;
pub mod objects;
pub mod opengauss_auth;
pub mod oracle;
pub mod postgres;
pub mod vector;
pub mod collections;
pub(crate) mod rest;
pub mod query_builder;
pub mod rbac;
pub mod redis;
pub mod schema_diff;
pub mod session;
pub mod spatial_edit;
pub mod sqlite;
pub mod sqlserver;
pub mod ssh_tunnel;
pub mod trino;
pub mod tdengine;

use std::time::Instant;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use storage_core::{ConnectionProfile, DatabaseEngine};

pub const PREVIEW_MAX_ROWS: usize = 100_000;
pub const PREVIEW_MAX_BYTES: usize = 512 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum DbError {
    #[error("SQLite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("PostgreSQL error: {0}")]
    Postgres(#[from] tokio_postgres::Error),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("Connection error: {0}")]
    Connection(String),
    #[error("Unsupported engine or operation: {0}")]
    Unsupported(String),
    #[error("Query error: {0}")]
    Query(String),
}

pub type Result<T> = std::result::Result<T, DbError>;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ColumnInfo {
    pub name: String,
    pub data_type: String,
    pub nullable: bool,
    pub primary_key: bool,
    #[serde(default)]
    pub default_value: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableInfo {
    pub schema: String,
    pub name: String,
    pub table_type: String, // "table" | "view" | "collection"
    #[serde(default)]
    pub estimated_rows: Option<i64>,
    #[serde(default)]
    pub geometry_columns: Vec<String>,
    /// Greenplum distribution clause, omitted if the catalog cannot be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub distribution: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_series_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stable_name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IndexInfo {
    pub name: String,
    pub columns: Vec<String>,
    pub unique: bool,
    #[serde(default)]
    pub method: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueryPreviewMeta {
    pub has_more: bool,
    pub omitted_rows: usize,
    pub total_bytes: usize,
}

/// Deduplicate result column names by reserving explicit names before assigning
/// `_1`, `_2`, ... suffixes to duplicates. Matches `packages/database/src/result-columns.ts`.
pub fn unique_columns(names: Vec<String>) -> Vec<String> {
    let mut used: std::collections::HashSet<String> = names.iter().cloned().collect();
    let mut next: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    names
        .into_iter()
        .map(|name| {
            let Some(mut suffix) = next.get(&name).copied() else {
                next.insert(name.clone(), 1);
                return name;
            };
            loop {
                let candidate = format!("{name}_{suffix}");
                if !used.contains(&candidate) {
                    used.insert(candidate.clone());
                    next.insert(name, suffix + 1);
                    return candidate;
                }
                suffix += 1;
            }
        })
        .collect()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueryResult {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub vector_columns: Vec<String>,
    pub columns: Vec<String>,
    pub rows: Vec<Map<String, Value>>,
    pub row_count: usize,
    pub duration_ms: u64,
    #[serde(default)]
    pub command: String,
    #[serde(default)]
    pub preview: Option<QueryPreviewMeta>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub graph: Option<graph::QueryResultGraph>,
}

/// Memory-compact flat row-major table storage (`values[row * cols + col]`).
/// Eliminates per-row `Map<String, Value>` allocations and duplicate column-name
/// strings when holding 10k–100k+ query rows in memory.
#[derive(Debug, Clone)]
pub struct CompactTable {
    pub columns: Vec<String>,
    pub values: Vec<Value>,
    pub row_count: usize,
}

impl CompactTable {
    pub fn from_query_result(qr: &QueryResult) -> Self {
        let cols = qr.columns.len();
        let row_count = qr.rows.len();
        let mut values = Vec::with_capacity(row_count.saturating_mul(cols));
        for row in &qr.rows {
            for col in &qr.columns {
                values.push(row.get(col).cloned().unwrap_or(Value::Null));
            }
        }
        Self {
            columns: qr.columns.clone(),
            values,
            row_count,
        }
    }

    /// Consumes a `QueryResult` without cloning values, dropping every per-row
    /// `Map<String, Value>` allocation immediately.
    pub fn from_query_result_owned(qr: QueryResult) -> Self {
        let cols = qr.columns.len();
        let row_count = qr.rows.len();
        let mut values = Vec::with_capacity(row_count.saturating_mul(cols));
        for mut row in qr.rows {
            for col in &qr.columns {
                values.push(row.remove(col).unwrap_or(Value::Null));
            }
        }
        Self {
            columns: qr.columns,
            values,
            row_count,
        }
    }

    /// Converts all rows back into `Vec<Map<String, Value>>` when interfacing
    /// with legacy JSON/export APIs.
    pub fn into_row_maps(self) -> (Vec<String>, Vec<Map<String, Value>>) {
        let cols = self.columns.len();
        let mut rows = Vec::with_capacity(self.row_count);
        let mut iter = self.values.into_iter();
        for _ in 0..self.row_count {
            let mut map = Map::with_capacity(cols);
            for col in &self.columns {
                if let Some(v) = iter.next() {
                    map.insert(col.clone(), v);
                }
            }
            rows.push(map);
        }
        (self.columns, rows)
    }

    #[inline]
    pub fn col_count(&self) -> usize {
        self.columns.len()
    }

    #[inline]
    pub fn get(&self, row: usize, col: usize) -> Option<&Value> {
        let cols = self.columns.len();
        if row >= self.row_count || col >= cols {
            return None;
        }
        self.values.get(row * cols + col)
    }

    pub fn get_by_name(&self, row: usize, name: &str) -> Option<&Value> {
        let col = self.columns.iter().position(|c| c == name)?;
        self.get(row, col)
    }

    pub fn to_row_map(&self, row: usize) -> Option<Map<String, Value>> {
        let cols = self.columns.len();
        if row >= self.row_count {
            return None;
        }
        let start = row * cols;
        let mut map = Map::with_capacity(cols);
        for (i, col) in self.columns.iter().enumerate() {
            map.insert(col.clone(), self.values[start + i].clone());
        }
        Some(map)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionTestResult {
    pub ok: bool,
    pub engine: DatabaseEngine,
    pub version: String,
    pub latency_ms: u64,
    pub message: String,
}

/// Tests connectivity for any supported database profile.
pub async fn test_connection(profile: &ConnectionProfile) -> Result<ConnectionTestResult> {
    match test_connection_inner(profile).await {
        Ok(res) => Ok(res),
        Err(DbError::Unsupported(msg)) => Err(DbError::Unsupported(msg)),
        Err(err) => {
            let diagnosed = diagnostics::diagnose_connection_error(profile, &err.to_string()).await;
            Err(DbError::Connection(diagnosed))
        }
    }
}

async fn test_connection_inner(profile: &ConnectionProfile) -> Result<ConnectionTestResult> {
    let started = Instant::now();
    let original_host = profile.host.clone();
    let tunneled = profile.ssh.as_ref().is_some_and(|s| s.enabled);
    let _tunnel = ssh_tunnel::open_if_configured(profile).await?;
    let profile = &_tunnel.effective_profile;
    match profile.engine {
        DatabaseEngine::Sqlite => {
            let path = profile.path.clone().unwrap_or_else(|| ":memory:".into());
            let version = tokio::task::spawn_blocking(move || sqlite::sqlite_version(&path))
                .await
                .map_err(|e| DbError::Connection(e.to_string()))??;
            Ok(ConnectionTestResult {
                ok: true,
                engine: DatabaseEngine::Sqlite,
                version,
                latency_ms: started.elapsed().as_millis() as u64,
                message: "SQLite connection succeeded".into(),
            })
        }
        DatabaseEngine::Duckdb => {
            #[cfg(feature = "duckdb-bundled")]
            {
                let path = profile.path.clone().unwrap_or_else(|| ":memory:".into());
                let version = tokio::task::spawn_blocking(move || duckdb::duckdb_version(&path))
                    .await
                    .map_err(|e| DbError::Connection(e.to_string()))??;
                Ok(ConnectionTestResult {
                    ok: true,
                    engine: DatabaseEngine::Duckdb,
                    version,
                    latency_ms: started.elapsed().as_millis() as u64,
                    message: "DuckDB connection succeeded (embedded)".into(),
                })
            }
            #[cfg(not(feature = "duckdb-bundled"))]
            {
                let _ = started;
                Err(DbError::Unsupported(
                    "Embedded DuckDB driver is disabled in this build (duckdb-bundled feature off).".into(),
                ))
            }
        }
        DatabaseEngine::Postgres | DatabaseEngine::Kingbase | DatabaseEngine::Opengauss | DatabaseEngine::Greenplum => {
            let version = postgres::postgres_version(profile).await?;
            Ok(ConnectionTestResult {
                ok: true,
                engine: profile.engine,
                version,
                latency_ms: started.elapsed().as_millis() as u64,
                message: format!("{} connection succeeded", profile.engine.display_name()),
            })
        }
        DatabaseEngine::Mysql
        | DatabaseEngine::Mariadb
        | DatabaseEngine::Doris
        | DatabaseEngine::Starrocks
        | DatabaseEngine::Tidb | DatabaseEngine::Oceanbase => {
            let version = mysql::mysql_version(profile).await?;
            Ok(ConnectionTestResult {
                ok: true,
                engine: profile.engine,
                version,
                latency_ms: started.elapsed().as_millis() as u64,
                message: format!("{} connection succeeded", profile.engine.display_name()),
            })
        }
        DatabaseEngine::Tdengine => {
            let version = tdengine::version(profile).await?;
            Ok(ConnectionTestResult {
                ok: true,
                engine: DatabaseEngine::Tdengine,
                version,
                latency_ms: started.elapsed().as_millis() as u64,
                message: "TDengine HTTP connection succeeded".into(),
            })
        }
        DatabaseEngine::Clickhouse => {
            let version = clickhouse::clickhouse_version(profile).await?;
            Ok(ConnectionTestResult {
                ok: true,
                engine: DatabaseEngine::Clickhouse,
                version,
                latency_ms: started.elapsed().as_millis() as u64,
                message: "ClickHouse HTTP connection succeeded".into(),
            })
        }
        DatabaseEngine::Trino => {
            let version = trino::trino_version(profile).await?;
            Ok(ConnectionTestResult {
                ok: true,
                engine: DatabaseEngine::Trino,
                version,
                latency_ms: started.elapsed().as_millis() as u64,
                message: "Trino REST API connection succeeded".into(),
            })
        }
        DatabaseEngine::Qdrant | DatabaseEngine::Milvus => {
            collections::list_tables(profile, 1).await?;
            Ok(ConnectionTestResult {
                ok: true,
                engine: profile.engine,
                version: if profile.engine == DatabaseEngine::Milvus {
                    "Milvus REST v2".into()
                } else {
                    "Qdrant REST".into()
                },
                latency_ms: started.elapsed().as_millis() as u64,
                message: "Collections API connected".into(),
            })
        }
        DatabaseEngine::Elasticsearch => {
            let version = elasticsearch::es_version(profile).await?;
            Ok(ConnectionTestResult {
                ok: true,
                engine: DatabaseEngine::Elasticsearch,
                version,
                latency_ms: started.elapsed().as_millis() as u64,
                message: "Elasticsearch HTTP REST connection succeeded".into(),
            })
        }
        DatabaseEngine::Hive => Err(DbError::Unsupported(
            "HiveServer2 / Spark Connect 直连尚未启用；推荐先通过 Trino / Presto 联邦查询访问 Hive / Iceberg / Spark 表。".into(),
        )),
        DatabaseEngine::Dm8 => {
            let version = dm8::dm8_version(profile).await?;
            Ok(ConnectionTestResult {
                ok: true,
                engine: DatabaseEngine::Dm8,
                version,
                latency_ms: started.elapsed().as_millis() as u64,
                message: "达梦 DM8 connection succeeded (dynamic DPI)".into(),
            })
        }
        DatabaseEngine::Sqlserver => {
            let version = sqlserver::sqlserver_version(profile).await?;
            Ok(ConnectionTestResult {
                ok: true,
                engine: DatabaseEngine::Sqlserver,
                version,
                latency_ms: started.elapsed().as_millis() as u64,
                message: "SQL Server connection succeeded".into(),
            })
        }
        DatabaseEngine::Mongodb => {
            let version = mongodb::mongo_version(profile).await?;
            Ok(ConnectionTestResult {
                ok: true,
                engine: DatabaseEngine::Mongodb,
                version,
                latency_ms: started.elapsed().as_millis() as u64,
                message: "MongoDB connection succeeded".into(),
            })
        }
        DatabaseEngine::Oracle => {
            let version = oracle::oracle_version(profile).await?;
            Ok(ConnectionTestResult {
                ok: true,
                engine: DatabaseEngine::Oracle,
                version,
                latency_ms: started.elapsed().as_millis() as u64,
                message: "Oracle connection succeeded (pure Rust thin mode)".into(),
            })
        }
        DatabaseEngine::Redis => {
            let version = redis::redis_version_with_sni(profile, original_host.as_deref(), tunneled).await?;
            Ok(ConnectionTestResult {
                ok: true,
                engine: DatabaseEngine::Redis,
                version,
                latency_ms: started.elapsed().as_millis() as u64,
                message: "Redis connection succeeded".into(),
            })
        }
        DatabaseEngine::Neo4j => neo4j::test_connection(profile).await,
    }
}

/// Lists schemas for a connection profile.
pub async fn list_schemas(profile: &ConnectionProfile) -> Result<Vec<String>> {
    let original_host = profile.host.clone();
    let tunneled = profile.ssh.as_ref().is_some_and(|s| s.enabled);
    let _tunnel = ssh_tunnel::open_if_configured(profile).await?;
    let profile = &_tunnel.effective_profile;
    match profile.engine {
        DatabaseEngine::Sqlite => Ok(vec!["main".into()]),
        DatabaseEngine::Duckdb => {
            #[cfg(feature = "duckdb-bundled")]
            {
                let path = profile.path.clone().unwrap_or_else(|| ":memory:".into());
                tokio::task::spawn_blocking(move || duckdb::list_schemas(&path))
                    .await
                    .map_err(|e| DbError::Query(e.to_string()))?
            }
            #[cfg(not(feature = "duckdb-bundled"))]
            {
                Err(DbError::Unsupported(
                    "Embedded DuckDB driver is disabled in this build (duckdb-bundled feature off).".into(),
                ))
            }
        }
        DatabaseEngine::Postgres | DatabaseEngine::Kingbase | DatabaseEngine::Opengauss | DatabaseEngine::Greenplum => {
            postgres::list_schemas(profile).await
        }
        DatabaseEngine::Mysql
        | DatabaseEngine::Mariadb
        | DatabaseEngine::Doris
        | DatabaseEngine::Starrocks
        | DatabaseEngine::Tidb | DatabaseEngine::Oceanbase => mysql::list_schemas(profile).await,
        DatabaseEngine::Tdengine => tdengine::list_schemas(profile).await,
        DatabaseEngine::Clickhouse => clickhouse::list_schemas(profile).await,
        DatabaseEngine::Trino => trino::list_schemas(profile).await,
        DatabaseEngine::Qdrant | DatabaseEngine::Milvus => Ok(vec!["Collections".into()]),
        DatabaseEngine::Elasticsearch => elasticsearch::list_schemas(profile).await,
        DatabaseEngine::Hive => Err(DbError::Unsupported("HiveServer2 直连暂未启用，请使用 Trino 连接".into())),
        DatabaseEngine::Dm8 => dm8::list_schemas(profile).await,
        DatabaseEngine::Sqlserver => sqlserver::list_schemas(profile).await,
        DatabaseEngine::Mongodb => mongodb::list_databases(profile).await,
        DatabaseEngine::Oracle => oracle::list_schemas(profile).await,
        DatabaseEngine::Redis => redis::list_schemas_with_sni(profile, original_host.as_deref(), tunneled).await,
        DatabaseEngine::Neo4j => neo4j::list_schemas(profile).await,
    }
}

/// Lists tables/views in a schema (up to `limit`, default 10,000).
pub async fn list_tables(
    profile: &ConnectionProfile,
    schema: &str,
    limit: usize,
) -> Result<Vec<TableInfo>> {
    let original_host = profile.host.clone();
    let tunneled = profile.ssh.as_ref().is_some_and(|s| s.enabled);
    let _tunnel = ssh_tunnel::open_if_configured(profile).await?;
    let profile = &_tunnel.effective_profile;
    let schema = schema.to_string();
    match profile.engine {
        DatabaseEngine::Sqlite => {
            let path = profile.path.clone().unwrap_or_else(|| ":memory:".into());
            tokio::task::spawn_blocking(move || sqlite::list_tables(&path, &schema, limit))
                .await
                .map_err(|e| DbError::Query(e.to_string()))?
        }
        DatabaseEngine::Duckdb => {
            #[cfg(feature = "duckdb-bundled")]
            {
                let path = profile.path.clone().unwrap_or_else(|| ":memory:".into());
                tokio::task::spawn_blocking(move || duckdb::list_tables(&path, &schema, limit))
                    .await
                    .map_err(|e| DbError::Query(e.to_string()))?
            }
            #[cfg(not(feature = "duckdb-bundled"))]
            {
                Err(DbError::Unsupported(
                    "Embedded DuckDB driver is disabled in this build (duckdb-bundled feature off).".into(),
                ))
            }
        }
        DatabaseEngine::Postgres | DatabaseEngine::Kingbase | DatabaseEngine::Opengauss | DatabaseEngine::Greenplum => {
            postgres::list_tables(profile, &schema, limit).await
        }
        DatabaseEngine::Mysql
        | DatabaseEngine::Mariadb
        | DatabaseEngine::Doris
        | DatabaseEngine::Starrocks
        | DatabaseEngine::Tidb | DatabaseEngine::Oceanbase => mysql::list_tables(profile, &schema, limit).await,
        DatabaseEngine::Tdengine => tdengine::list_tables(profile, &schema, limit).await,
        DatabaseEngine::Clickhouse => clickhouse::list_tables(profile, &schema, limit).await,
        DatabaseEngine::Trino => trino::list_tables(profile, &schema, limit).await,
        DatabaseEngine::Qdrant | DatabaseEngine::Milvus => collections::list_tables(profile, limit).await,
        DatabaseEngine::Elasticsearch => elasticsearch::list_tables(profile, limit).await,
        DatabaseEngine::Hive => Err(DbError::Unsupported("HiveServer2 直连暂未启用，请使用 Trino 连接".into())),
        DatabaseEngine::Dm8 => dm8::list_tables(profile, &schema, limit).await,
        DatabaseEngine::Sqlserver => sqlserver::list_tables(profile, &schema, limit).await,
        DatabaseEngine::Mongodb => mongodb::list_collections(profile, &schema, limit).await,
        DatabaseEngine::Oracle => oracle::list_tables(profile, &schema, limit).await,
        DatabaseEngine::Redis => {
            redis::list_tables_with_sni(profile, original_host.as_deref(), tunneled, &schema, limit).await
        }
        DatabaseEngine::Neo4j => neo4j::list_tables(profile, &schema, limit).await,
    }
}

/// Lists columns of a table.
pub async fn list_columns(
    profile: &ConnectionProfile,
    schema: &str,
    table: &str,
) -> Result<Vec<ColumnInfo>> {
    let original_host = profile.host.clone();
    let tunneled = profile.ssh.as_ref().is_some_and(|s| s.enabled);
    let _tunnel = ssh_tunnel::open_if_configured(profile).await?;
    let profile = &_tunnel.effective_profile;
    let schema = schema.to_string();
    let table = table.to_string();
    match profile.engine {
        DatabaseEngine::Sqlite => {
            let path = profile.path.clone().unwrap_or_else(|| ":memory:".into());
            tokio::task::spawn_blocking(move || sqlite::list_columns(&path, &table))
                .await
                .map_err(|e| DbError::Query(e.to_string()))?
        }
        DatabaseEngine::Duckdb => {
            #[cfg(feature = "duckdb-bundled")]
            {
                let path = profile.path.clone().unwrap_or_else(|| ":memory:".into());
                tokio::task::spawn_blocking(move || duckdb::list_columns(&path, &schema, &table))
                    .await
                    .map_err(|e| DbError::Query(e.to_string()))?
            }
            #[cfg(not(feature = "duckdb-bundled"))]
            {
                Err(DbError::Unsupported(
                    "Embedded DuckDB driver is disabled in this build (duckdb-bundled feature off).".into(),
                ))
            }
        }
        DatabaseEngine::Postgres | DatabaseEngine::Kingbase | DatabaseEngine::Opengauss | DatabaseEngine::Greenplum => {
            postgres::list_columns(profile, &schema, &table).await
        }
        DatabaseEngine::Mysql
        | DatabaseEngine::Mariadb
        | DatabaseEngine::Doris
        | DatabaseEngine::Starrocks
        | DatabaseEngine::Tidb | DatabaseEngine::Oceanbase => mysql::list_columns(profile, &schema, &table).await,
        DatabaseEngine::Tdengine => tdengine::list_columns(profile, &schema, &table).await,
        DatabaseEngine::Clickhouse => clickhouse::list_columns(profile, &schema, &table).await,
        DatabaseEngine::Trino => trino::list_columns(profile, &schema, &table).await,
        DatabaseEngine::Qdrant | DatabaseEngine::Milvus => collections::list_columns(profile, &table).await,
        DatabaseEngine::Elasticsearch => elasticsearch::list_columns(profile, &table).await,
        DatabaseEngine::Hive => Err(DbError::Unsupported("HiveServer2 直连暂未启用，请使用 Trino 连接".into())),
        DatabaseEngine::Dm8 => dm8::list_columns(profile, &schema, &table).await,
        DatabaseEngine::Sqlserver => sqlserver::list_columns(profile, &schema, &table).await,
        DatabaseEngine::Mongodb => mongodb::list_sample_fields(profile, &schema, &table).await,
        DatabaseEngine::Oracle => oracle::list_columns(profile, &schema, &table).await,
        DatabaseEngine::Redis => {
            redis::list_columns_with_sni(profile, original_host.as_deref(), tunneled, &schema, &table).await
        }
        DatabaseEngine::Neo4j => neo4j::list_columns(profile, &table).await,
    }
}

/// Cross-database table migration used by the GIS Exchange "???????" mode.
/// Reads the source table in pages and writes batches into a newly created target table.
pub async fn migrate_table(
    source: &ConnectionProfile,
    source_schema: &str,
    source_table: &str,
    target: &ConnectionProfile,
    target_schema: &str,
    target_table: &str,
    batch_size: usize,
) -> Result<usize> {
    if source.engine == DatabaseEngine::Mongodb || target.engine == DatabaseEngine::Mongodb {
        return Err(DbError::Unsupported("MongoDB 表迁移请使用 Mongo 文档工作台的导入/导出功能".into()));
    }
    if source.engine == DatabaseEngine::Redis || target.engine == DatabaseEngine::Redis {
        return Err(DbError::Unsupported("Redis 为键值数据库，不支持关系型跨库表迁移".into()));
    }
    let batch_size = batch_size.clamp(1, 5000);
    let columns = list_columns(source, source_schema, source_table).await?;
    if columns.is_empty() {
        return Err(DbError::Query(format!("源表 {source_table} 未读取到字段定义")));
    }
    let target_qualified = qualified_ident(target.engine, target_schema, target_table);
    let col_defs: Vec<String> = columns
        .iter()
        .map(|c| format!("{} {}", ident(target.engine, &c.name), map_migration_type(target.engine, &c.data_type)))
        .collect();
    let create_sql = format!("CREATE TABLE {target_qualified} ({});", col_defs.join(", "));
    execute_query(target, &create_sql, 1).await.map_err(|e| {
        DbError::Query(format!("创建目标表 {} 失败：{e}", target_qualified))
    })?;

    let mut offset = 0usize;
    let mut total = 0usize;
    loop {
        let page_sql = migration_select_sql(source.engine, source_schema, source_table, batch_size, offset);
        let page = execute_query(source, &page_sql, batch_size).await?;
        if page.rows.is_empty() {
            break;
        }
        let got = page.rows.len();
        let col_names: Vec<String> = columns.iter().map(|c| ident(target.engine, &c.name)).collect();
        let header = format!("INSERT INTO {target_qualified} ({}) VALUES ", col_names.join(", "));
        let mut values_sql: Vec<String> = Vec::with_capacity(got);
        for row in &page.rows {
            let vals: Vec<String> = columns
                .iter()
                .map(|c| sql_literal(target.engine, row.get(&c.name).unwrap_or(&Value::Null)))
                .collect();
            values_sql.push(format!("({})", vals.join(", ")));
        }
        let insert_sql = format!("{header}{};", values_sql.join(", "));
        execute_query(target, &insert_sql, 1).await.map_err(|e| {
            DbError::Query(format!("写入目标表 {} 第 {} 行起批次失败：{e}", target_qualified, offset + 1))
        })?;
        total += got;
        offset += got;
        if got < batch_size {
            break;
        }
    }
    Ok(total)
}

fn ident(engine: DatabaseEngine, name: &str) -> String {
    match engine {
        DatabaseEngine::Mysql
        | DatabaseEngine::Mariadb
        | DatabaseEngine::Doris
        | DatabaseEngine::Starrocks
        | DatabaseEngine::Tidb | DatabaseEngine::Oceanbase
        | DatabaseEngine::Tdengine
        | DatabaseEngine::Clickhouse => format!("`{}`", name.replace('`', "``")),
        DatabaseEngine::Sqlserver => format!("[{}]", name.replace(']', "]]")),
        _ => format!("\"{}\"", name.replace('"', "\"\"")),
    }
}

fn qualified_ident(engine: DatabaseEngine, schema: &str, table: &str) -> String {
    if schema.trim().is_empty() || engine == DatabaseEngine::Sqlite {
        ident(engine, table)
    } else {
        format!("{}.{}", ident(engine, schema), ident(engine, table))
    }
}

fn migration_select_sql(engine: DatabaseEngine, schema: &str, table: &str, limit: usize, offset: usize) -> String {
    let q = qualified_ident(engine, schema, table);
    match engine {
        DatabaseEngine::Sqlserver => format!(
            "SELECT * FROM {q} ORDER BY (SELECT NULL) OFFSET {offset} ROWS FETCH NEXT {limit} ROWS ONLY"
        ),
        DatabaseEngine::Oracle => format!(
            "SELECT * FROM {q} OFFSET {offset} ROWS FETCH NEXT {limit} ROWS ONLY"
        ),
        _ => format!("SELECT * FROM {q} LIMIT {limit} OFFSET {offset}"),
    }
}

/// Cross-database table data sync into an existing or new target table.
/// `replace=true` clears the target table first; `false` appends rows.
pub async fn sync_table(
    source: &ConnectionProfile,
    source_schema: &str,
    source_table: &str,
    target: &ConnectionProfile,
    target_schema: &str,
    target_table: &str,
    replace: bool,
    batch_size: usize,
) -> Result<usize> {
    sync_table_with(
        source,
        source_schema,
        source_table,
        target,
        target_schema,
        target_table,
        replace,
        batch_size,
        None,
        |_| {},
    )
    .await
}

/// Cross-database table sync with optional column mappings and batch progress callback.
///
/// `mappings` is a list of `(source_column, target_column)` pairs. When `None`,
/// every source column is copied to a target column with the same name.
/// The target table is created automatically when it does not exist.
#[allow(clippy::too_many_arguments)]
pub async fn sync_table_with(
    source: &ConnectionProfile,
    source_schema: &str,
    source_table: &str,
    target: &ConnectionProfile,
    target_schema: &str,
    target_table: &str,
    replace: bool,
    batch_size: usize,
    mappings: Option<&[(String, String)]>,
    mut on_progress: impl FnMut(usize) + Send,
) -> Result<usize> {
    if source.engine == DatabaseEngine::Mongodb || target.engine == DatabaseEngine::Mongodb {
        return Err(DbError::Unsupported("MongoDB 数据同步请使用 Mongo 文档工作台导入导出".into()));
    }
    if source.engine == DatabaseEngine::Redis || target.engine == DatabaseEngine::Redis {
        return Err(DbError::Unsupported("Redis 为键值数据库，不支持关系型跨库数据同步".into()));
    }
    let batch_size = batch_size.clamp(1, 5000);
    let columns = list_columns(source, source_schema, source_table).await?;
    if columns.is_empty() {
        return Err(DbError::Query(format!("源表 {source_table} 未读取到字段定义")));
    }
    let pairs: Vec<(String, String)> = match mappings {
        Some(list) => {
            let mut out: Vec<(String, String)> = Vec::new();
            for (src_col, dst_col) in list {
                if dst_col.trim().is_empty() {
                    continue;
                }
                if !columns.iter().any(|c| &c.name == src_col) {
                    return Err(DbError::Query(format!("源表不存在映射字段：{src_col}")));
                }
                if out.iter().any(|(_, existing)| existing == dst_col.trim()) {
                    return Err(DbError::Query(format!("目标字段映射重复：{dst_col}")));
                }
                out.push((src_col.clone(), dst_col.trim().to_string()));
            }
            if out.is_empty() {
                return Err(DbError::Query("字段映射为空，无法同步".into()));
            }
            out
        }
        None => columns.iter().map(|c| (c.name.clone(), c.name.clone())).collect(),
    };
    let target_qualified = qualified_ident(target.engine, target_schema, target_table);
    let existing_cols = list_columns(target, target_schema, target_table).await.unwrap_or_default();
    if existing_cols.is_empty() {
        let col_defs: Vec<String> = pairs
            .iter()
            .map(|(src_col, dst_col)| {
                let src_type = columns
                    .iter()
                    .find(|c| &c.name == src_col)
                    .map(|c| c.data_type.as_str())
                    .unwrap_or("text");
                format!("{} {}", ident(target.engine, dst_col), map_migration_type(target.engine, src_type))
            })
            .collect();
        let create_sql = format!("CREATE TABLE {target_qualified} ({});", col_defs.join(", "));
        execute_query(target, &create_sql, 1).await.map_err(|e| {
            DbError::Query(format!("创建目标表 {} 失败：{e}", target_qualified))
        })?;
    } else {
        for (_, dst_col) in &pairs {
            if !existing_cols.iter().any(|c| &c.name == dst_col) {
                return Err(DbError::Query(format!(
                    "目标表 {} 不存在映射字段：{dst_col}",
                    target_qualified
                )));
            }
        }
        if replace {
            execute_query(target, &format!("DELETE FROM {target_qualified}"), 1).await.map_err(|e| {
                DbError::Query(format!("清空目标表 {} 失败：{e}", target_qualified))
            })?;
        }
    }

    let mut offset = 0usize;
    let mut total = 0usize;
    loop {
        let page_sql = migration_select_sql(source.engine, source_schema, source_table, batch_size, offset);
        let page = execute_query(source, &page_sql, batch_size).await?;
        if page.rows.is_empty() {
            break;
        }
        let got = page.rows.len();
        let col_names: Vec<String> = pairs.iter().map(|(_, dst)| ident(target.engine, dst)).collect();
        let header = format!("INSERT INTO {target_qualified} ({}) VALUES ", col_names.join(", "));
        let mut values_sql: Vec<String> = Vec::with_capacity(got);
        for row in &page.rows {
            let vals: Vec<String> = pairs
                .iter()
                .map(|(src_col, _)| sql_literal(target.engine, row.get(src_col).unwrap_or(&Value::Null)))
                .collect();
            values_sql.push(format!("({})", vals.join(", ")));
        }
        let insert_sql = format!("{header}{};", values_sql.join(", "));
        execute_query(target, &insert_sql, 1).await.map_err(|e| {
            DbError::Query(format!("写入目标表 {} 从 {} 行起批次失败：{e}", target_qualified, offset + 1))
        })?;
        total += got;
        offset += got;
        on_progress(total);
        if got < batch_size {
            break;
        }
    }
    Ok(total)
}

fn map_migration_type(engine: DatabaseEngine, source_type: &str) -> String {
    let t = source_type.to_ascii_lowercase();
    let kind = if t.contains("int") {
        0
    } else if t.contains("bool") || t == "bit" {
        1
    } else if t.contains("real") || t.contains("double") || t.contains("float") || t.contains("numeric") || t.contains("decimal") || t.contains("number") {
        2
    } else if t.contains("bytea") || t.contains("blob") || t.contains("binary") || t.contains("image") {
        3
    } else {
        4
    };
    match engine {
        DatabaseEngine::Sqlite => ["INTEGER", "INTEGER", "REAL", "BLOB", "TEXT"][kind].into(),
        DatabaseEngine::Duckdb => ["BIGINT", "BOOLEAN", "DOUBLE", "BLOB", "VARCHAR"][kind].into(),
        DatabaseEngine::Postgres | DatabaseEngine::Kingbase | DatabaseEngine::Opengauss | DatabaseEngine::Greenplum => ["BIGINT", "BOOLEAN", "DOUBLE PRECISION", "BYTEA", "TEXT"][kind].into(),
        DatabaseEngine::Mysql | DatabaseEngine::Mariadb | DatabaseEngine::Tidb | DatabaseEngine::Oceanbase => ["BIGINT", "TINYINT(1)", "DOUBLE", "LONGBLOB", "LONGTEXT"][kind].into(),
        DatabaseEngine::Doris | DatabaseEngine::Starrocks => ["BIGINT", "BOOLEAN", "DOUBLE", "STRING", "STRING"][kind].into(),
        DatabaseEngine::Clickhouse => ["Int64", "Bool", "Float64", "String", "String"][kind].into(),
        DatabaseEngine::Sqlserver => ["BIGINT", "BIT", "FLOAT", "VARBINARY(MAX)", "NVARCHAR(MAX)"][kind].into(),
        DatabaseEngine::Oracle | DatabaseEngine::Dm8 => ["NUMBER", "NUMBER(1)", "BINARY_DOUBLE", "BLOB", "CLOB"][kind].into(),
        DatabaseEngine::Mongodb | DatabaseEngine::Qdrant | DatabaseEngine::Milvus | DatabaseEngine::Neo4j | DatabaseEngine::Elasticsearch | DatabaseEngine::Trino | DatabaseEngine::Hive | DatabaseEngine::Redis => "TEXT".into(),
        DatabaseEngine::Tdengine => "VARCHAR(4096)".into(),
    }
}

fn sql_literal(engine: DatabaseEngine, value: &Value) -> String {
    match value {
        Value::Null => "NULL".into(),
        Value::Bool(b) => {
            if engine == DatabaseEngine::Sqlite {
                if *b { "1".into() } else { "0".into() }
            } else if *b { "TRUE".into() } else { "FALSE".into() }
        }
        Value::Number(n) => n.to_string(),
        Value::String(s) => format!("'{}'", s.replace('\'', "''")),
        other => format!("'{}'", other.to_string().replace('\'', "''")),
    }
}

/// Executes a read query without the interactive preview row/byte limits.
/// Used by "执行并导出" to stream the complete result set to disk.
pub async fn execute_query_full(profile: &ConnectionProfile, sql: &str) -> Result<QueryResult> {
    let original_host = profile.host.clone();
    let tunneled = profile.ssh.as_ref().is_some_and(|s| s.enabled);
    let _tunnel = ssh_tunnel::open_if_configured(profile).await?;
    let profile = &_tunnel.effective_profile;
    let sql = sql.to_string();
    match profile.engine {
        DatabaseEngine::Sqlite => {
            let path = profile.path.clone().unwrap_or_else(|| ":memory:".into());
            tokio::task::spawn_blocking(move || sqlite::execute_query_full(&path, &sql))
                .await
                .map_err(|e| DbError::Query(e.to_string()))?
        }
        DatabaseEngine::Duckdb => {
            #[cfg(feature = "duckdb-bundled")]
            {
                let path = profile.path.clone().unwrap_or_else(|| ":memory:".into());
                tokio::task::spawn_blocking(move || duckdb::execute_query_full(&path, &sql))
                    .await
                    .map_err(|e| DbError::Query(e.to_string()))?
            }
            #[cfg(not(feature = "duckdb-bundled"))]
            {
                Err(DbError::Unsupported(
                    "Embedded DuckDB driver is disabled in this build (duckdb-bundled feature off).".into(),
                ))
            }
        }
        DatabaseEngine::Postgres | DatabaseEngine::Kingbase | DatabaseEngine::Opengauss | DatabaseEngine::Greenplum => {
            postgres::execute_query_full(profile, &sql).await
        }
        DatabaseEngine::Mysql
        | DatabaseEngine::Mariadb
        | DatabaseEngine::Doris
        | DatabaseEngine::Starrocks
        | DatabaseEngine::Tidb | DatabaseEngine::Oceanbase => mysql::execute_query_full(profile, &sql).await,
        DatabaseEngine::Tdengine => tdengine::execute_query_full(profile, &sql).await,
        DatabaseEngine::Clickhouse => clickhouse::execute_query_full(profile, &sql).await,
        DatabaseEngine::Trino => trino::execute_query_full(profile, &sql).await,
        DatabaseEngine::Qdrant | DatabaseEngine::Milvus => collections::execute(profile, &sql, usize::MAX).await,
        DatabaseEngine::Elasticsearch => elasticsearch::execute_query(profile, &sql, usize::MAX / 4).await,
        DatabaseEngine::Hive => Err(DbError::Unsupported("HiveServer2 直连暂未启用，请使用 Trino 连接".into())),
        DatabaseEngine::Dm8 => dm8::execute_query_full(profile, &sql).await,
        DatabaseEngine::Sqlserver => sqlserver::execute_query_full(profile, &sql).await,
        DatabaseEngine::Mongodb => mongodb::run_command(profile, &sql, usize::MAX / 4).await,
        DatabaseEngine::Oracle => oracle::execute_query_full(profile, &sql).await,
        DatabaseEngine::Redis => {
            redis::execute_query_full_with_sni(profile, original_host.as_deref(), tunneled, &sql).await
        }
        DatabaseEngine::Neo4j => neo4j::execute_query_full(profile, &sql).await,
    }
}

/// Executes a SQL query with automatic preview row/byte bounds.
pub async fn execute_query(
    profile: &ConnectionProfile,
    sql: &str,
    max_rows: usize,
) -> Result<QueryResult> {
    let original_host = profile.host.clone();
    let tunneled = profile.ssh.as_ref().is_some_and(|s| s.enabled);
    let _tunnel = ssh_tunnel::open_if_configured(profile).await?;
    let profile = &_tunnel.effective_profile;
    let sql = sql.to_string();
    match profile.engine {
        DatabaseEngine::Sqlite => {
            let path = profile.path.clone().unwrap_or_else(|| ":memory:".into());
            tokio::task::spawn_blocking(move || sqlite::execute_query(&path, &sql, max_rows))
                .await
                .map_err(|e| DbError::Query(e.to_string()))?
        }
        DatabaseEngine::Duckdb => {
            #[cfg(feature = "duckdb-bundled")]
            {
                let path = profile.path.clone().unwrap_or_else(|| ":memory:".into());
                tokio::task::spawn_blocking(move || duckdb::execute_query(&path, &sql, max_rows))
                    .await
                    .map_err(|e| DbError::Query(e.to_string()))?
            }
            #[cfg(not(feature = "duckdb-bundled"))]
            {
                Err(DbError::Unsupported(
                    "Embedded DuckDB driver is disabled in this build (duckdb-bundled feature off).".into(),
                ))
            }
        }
        DatabaseEngine::Postgres | DatabaseEngine::Kingbase | DatabaseEngine::Opengauss | DatabaseEngine::Greenplum => {
            postgres::execute_query(profile, &sql, max_rows).await
        }
        DatabaseEngine::Mysql
        | DatabaseEngine::Mariadb
        | DatabaseEngine::Doris
        | DatabaseEngine::Starrocks
        | DatabaseEngine::Tidb | DatabaseEngine::Oceanbase => mysql::execute_query(profile, &sql, max_rows).await,
        DatabaseEngine::Tdengine => tdengine::execute_query(profile, &sql, max_rows).await,
        DatabaseEngine::Clickhouse => clickhouse::execute_query(profile, &sql, max_rows).await,
        DatabaseEngine::Trino => trino::execute_query(profile, &sql, max_rows).await,
        DatabaseEngine::Qdrant | DatabaseEngine::Milvus => collections::execute(profile, &sql, max_rows).await,
        DatabaseEngine::Elasticsearch => elasticsearch::execute_query(profile, &sql, max_rows).await,
        DatabaseEngine::Hive => Err(DbError::Unsupported("HiveServer2 直连暂未启用，请使用 Trino 连接".into())),
        DatabaseEngine::Dm8 => dm8::execute_query(profile, &sql, max_rows).await,
        DatabaseEngine::Sqlserver => sqlserver::execute_query(profile, &sql, max_rows).await,
        DatabaseEngine::Mongodb => mongodb::run_command(profile, &sql, max_rows).await,
        DatabaseEngine::Oracle => oracle::execute_query(profile, &sql, max_rows).await,
        DatabaseEngine::Redis => {
            redis::execute_query_with_sni(profile, original_host.as_deref(), tunneled, &sql, max_rows).await
        }
        DatabaseEngine::Neo4j => neo4j::execute_query_full(profile, &sql).await,
    }
}

/// Attempts true server-side query cancellation for engines that support it.
pub async fn cancel_query(profile: &ConnectionProfile, query_id: &str) -> Result<()> {
    let _tunnel = ssh_tunnel::open_if_configured(profile).await?;
    let profile = &_tunnel.effective_profile;
    match profile.engine {
        DatabaseEngine::Clickhouse => clickhouse::cancel_query(profile, query_id).await,
        DatabaseEngine::Trino => trino::cancel_query(profile, query_id).await,
        other => Err(DbError::Unsupported(format!(
            "{} 暂不支持服务端 query_id 取消",
            other.display_name()
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[tokio::test]
    async fn export_full_returns_rows_beyond_preview_limit() {
        let dir = std::env::temp_dir().join(format!("dbstudio-export-full-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("full.sqlite");
        let profile = ConnectionProfile::new_sqlite("full", file.display().to_string());
        execute_query(&profile, "CREATE TABLE t (id INTEGER, v TEXT)", 1).await.unwrap();
        let mut values = String::new();
        for i in 1..=1500 {
            if i > 1 { values.push(','); }
            values.push_str(&format!("({i}, 'row-{i}')"));
        }
        execute_query(&profile, &format!("INSERT INTO t VALUES {values}"), 1).await.unwrap();
        let preview = execute_query(&profile, "SELECT * FROM t ORDER BY id", 1000).await.unwrap();
        assert_eq!(preview.rows.len(), 1000);
        let omitted = preview.preview.as_ref().map(|p| p.omitted_rows).unwrap_or(0);
        assert_eq!(omitted, 500);
        let full = execute_query_full(&profile, "SELECT * FROM t ORDER BY id").await.unwrap();
        assert_eq!(full.rows.len(), 1500);
        assert!(full.preview.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn migrates_sqlite_table_in_batches() {
        let dir = std::env::temp_dir().join(format!("dbstudio-migrate-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("src.sqlite");
        let dst = dir.join("dst.sqlite");
        let src_profile = ConnectionProfile::new_sqlite("src", src.display().to_string());
        let dst_profile = ConnectionProfile::new_sqlite("dst", dst.display().to_string());
        execute_query(&src_profile, "CREATE TABLE t (id INTEGER, name TEXT, score REAL)", 1).await.unwrap();
        execute_query(&src_profile, "INSERT INTO t VALUES (1, 'alpha', 1.5), (2, 'beta', 2.5), (3, 'gamma', 3.5)", 1).await.unwrap();
        let n = migrate_table(&src_profile, "", "t", &dst_profile, "", "t_copy", 2).await.unwrap();
        assert_eq!(n, 3);
        let res = execute_query(&dst_profile, "SELECT * FROM t_copy ORDER BY id", 10).await.unwrap();
        assert_eq!(res.rows.len(), 3);
        assert_eq!(res.rows[0].get("name").and_then(|v| v.as_str()), Some("alpha"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unique_columns_deduplicates_and_reserves_explicit_names() {
        assert_eq!(
            unique_columns(vec!["time", "sum", "sum", "sum"].into_iter().map(String::from).collect()),
            vec!["time", "sum", "sum_1", "sum_2"]
        );
        assert_eq!(
            unique_columns(vec!["sum", "sum", "sum_1"].into_iter().map(String::from).collect()),
            vec!["sum", "sum_2", "sum_1"]
        );
        assert_eq!(
            unique_columns(vec!["a", "b", "c"].into_iter().map(String::from).collect()),
            vec!["a", "b", "c"]
        );
    }

    #[tokio::test]
    async fn sqlite_preserves_duplicate_column_values_and_compact_table() {
        let dir = std::env::temp_dir().join(format!("dbstudio-dup-cols-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("dup.sqlite");
        let profile = ConnectionProfile::new_sqlite("dup", file.display().to_string());

        let res = execute_query(&profile, "SELECT 366457 AS sum, 360254 AS sum, 364932 AS sum", 10).await.unwrap();
        assert_eq!(res.columns, vec!["sum", "sum_1", "sum_2"]);
        assert_eq!(res.rows.len(), 1);
        assert_eq!(res.rows[0].get("sum").and_then(|v| v.as_i64()), Some(366457));
        assert_eq!(res.rows[0].get("sum_1").and_then(|v| v.as_i64()), Some(360254));
        assert_eq!(res.rows[0].get("sum_2").and_then(|v| v.as_i64()), Some(364932));

        let compact = CompactTable::from_query_result_owned(res);
        assert_eq!(compact.get(0, 0).and_then(|v| v.as_i64()), Some(366457));
        assert_eq!(compact.get(0, 1).and_then(|v| v.as_i64()), Some(360254));
        assert_eq!(compact.get(0, 2).and_then(|v| v.as_i64()), Some(364932));

        let res2 = execute_query(&profile, "SELECT 1 AS sum, 2 AS sum, 3 AS sum_1", 10).await.unwrap();
        assert_eq!(res2.columns, vec!["sum", "sum_2", "sum_1"]);
        assert_eq!(res2.rows[0].get("sum").and_then(|v| v.as_i64()), Some(1));
        assert_eq!(res2.rows[0].get("sum_2").and_then(|v| v.as_i64()), Some(2));
        assert_eq!(res2.rows[0].get("sum_1").and_then(|v| v.as_i64()), Some(3));

        let _ = std::fs::remove_dir_all(&dir);
    }

}
