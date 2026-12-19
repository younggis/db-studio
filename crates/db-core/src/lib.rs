//! Unified database engine layer for DB Studio Next.
//!
//! Provides a single async interface over:
//! - SQLite / SpatiaLite (embedded `rusqlite`, bundled)
//! - PostgreSQL / PostGIS (`tokio-postgres`)
//! - MySQL / MariaDB (`mysql_async`, pure Rust TLS)
//! - SQL Server (`tiberius`, pure Rust TDS, zero ODBC)
//! - MongoDB (`mongodb`, official pure Rust async driver)
//! - Oracle (requires external ODPI-C / Instant Client DLL; optional feature)
//!
//! Plus pure Rust utilities for:
//! - Dialect-aware SQL Query Builder
//! - Schema Diff & DDL generation
//! - Logical SQL backup/restore helpers
//! - Table transfer & preview row limiting (1,000 rows / 16 MiB cap)

pub mod backup;
pub mod mongodb;
pub mod mysql;
pub mod postgres;
pub mod query_builder;
pub mod schema_diff;
pub mod sqlite;
pub mod sqlserver;

use std::time::Instant;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use storage_core::{ConnectionProfile, DatabaseEngine};

pub const PREVIEW_MAX_ROWS: usize = 1_000;
pub const PREVIEW_MAX_BYTES: usize = 16 * 1024 * 1024;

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

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueryResult {
    pub columns: Vec<String>,
    pub rows: Vec<Map<String, Value>>,
    pub row_count: usize,
    pub duration_ms: u64,
    #[serde(default)]
    pub command: String,
    #[serde(default)]
    pub preview: Option<QueryPreviewMeta>,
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
    let started = Instant::now();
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
        DatabaseEngine::Postgres => {
            let version = postgres::postgres_version(profile).await?;
            Ok(ConnectionTestResult {
                ok: true,
                engine: DatabaseEngine::Postgres,
                version,
                latency_ms: started.elapsed().as_millis() as u64,
                message: "PostgreSQL connection succeeded".into(),
            })
        }
        DatabaseEngine::Mysql | DatabaseEngine::Mariadb => {
            let version = mysql::mysql_version(profile).await?;
            Ok(ConnectionTestResult {
                ok: true,
                engine: profile.engine,
                version,
                latency_ms: started.elapsed().as_millis() as u64,
                message: format!("{} connection succeeded", profile.engine.display_name()),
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
        DatabaseEngine::Oracle => Err(DbError::Unsupported(
            "Oracle native Rust driver requires ODPI-C / Oracle Instant Client DLL (optional sidecar/feature)".into(),
        )),
    }
}

/// Lists schemas for a connection profile.
pub async fn list_schemas(profile: &ConnectionProfile) -> Result<Vec<String>> {
    match profile.engine {
        DatabaseEngine::Sqlite => Ok(vec!["main".into()]),
        DatabaseEngine::Postgres => postgres::list_schemas(profile).await,
        DatabaseEngine::Mysql | DatabaseEngine::Mariadb => mysql::list_schemas(profile).await,
        DatabaseEngine::Sqlserver => sqlserver::list_schemas(profile).await,
        DatabaseEngine::Mongodb => mongodb::list_databases(profile).await,
        DatabaseEngine::Oracle => Err(DbError::Unsupported(
            "Oracle schema listing requires ODPI-C / Oracle Instant Client DLL".into(),
        )),
    }
}

/// Lists tables/views in a schema (up to `limit`, default 10,000).
pub async fn list_tables(
    profile: &ConnectionProfile,
    schema: &str,
    limit: usize,
) -> Result<Vec<TableInfo>> {
    let schema = schema.to_string();
    match profile.engine {
        DatabaseEngine::Sqlite => {
            let path = profile.path.clone().unwrap_or_else(|| ":memory:".into());
            tokio::task::spawn_blocking(move || sqlite::list_tables(&path, &schema, limit))
                .await
                .map_err(|e| DbError::Query(e.to_string()))?
        }
        DatabaseEngine::Postgres => postgres::list_tables(profile, &schema, limit).await,
        DatabaseEngine::Mysql | DatabaseEngine::Mariadb => mysql::list_tables(profile, &schema, limit).await,
        DatabaseEngine::Sqlserver => sqlserver::list_tables(profile, &schema, limit).await,
        DatabaseEngine::Mongodb => mongodb::list_collections(profile, &schema, limit).await,
        DatabaseEngine::Oracle => Err(DbError::Unsupported(
            "Oracle table listing requires ODPI-C / Oracle Instant Client DLL".into(),
        )),
    }
}

/// Lists columns of a table.
pub async fn list_columns(
    profile: &ConnectionProfile,
    schema: &str,
    table: &str,
) -> Result<Vec<ColumnInfo>> {
    let schema = schema.to_string();
    let table = table.to_string();
    match profile.engine {
        DatabaseEngine::Sqlite => {
            let path = profile.path.clone().unwrap_or_else(|| ":memory:".into());
            tokio::task::spawn_blocking(move || sqlite::list_columns(&path, &table))
                .await
                .map_err(|e| DbError::Query(e.to_string()))?
        }
        DatabaseEngine::Postgres => postgres::list_columns(profile, &schema, &table).await,
        DatabaseEngine::Mysql | DatabaseEngine::Mariadb => mysql::list_columns(profile, &schema, &table).await,
        DatabaseEngine::Sqlserver => sqlserver::list_columns(profile, &schema, &table).await,
        DatabaseEngine::Mongodb => mongodb::list_sample_fields(profile, &schema, &table).await,
        DatabaseEngine::Oracle => Err(DbError::Unsupported(
            "Oracle column listing requires ODPI-C / Oracle Instant Client DLL".into(),
        )),
    }
}

/// Executes a SQL query with automatic preview row/byte bounds.
pub async fn execute_query(
    profile: &ConnectionProfile,
    sql: &str,
    max_rows: usize,
) -> Result<QueryResult> {
    let sql = sql.to_string();
    match profile.engine {
        DatabaseEngine::Sqlite => {
            let path = profile.path.clone().unwrap_or_else(|| ":memory:".into());
            tokio::task::spawn_blocking(move || sqlite::execute_query(&path, &sql, max_rows))
                .await
                .map_err(|e| DbError::Query(e.to_string()))?
        }
        DatabaseEngine::Postgres => postgres::execute_query(profile, &sql, max_rows).await,
        DatabaseEngine::Mysql | DatabaseEngine::Mariadb => mysql::execute_query(profile, &sql, max_rows).await,
        DatabaseEngine::Sqlserver => sqlserver::execute_query(profile, &sql, max_rows).await,
        DatabaseEngine::Mongodb => mongodb::run_command(profile, &sql, max_rows).await,
        DatabaseEngine::Oracle => Err(DbError::Unsupported(
            "Oracle query execution requires ODPI-C / Oracle Instant Client DLL".into(),
        )),
    }
}
