//! Spatial layer loading, saving as new table, and transactional diff write-back
//! for the GIS Exchange Layer Editor (`[web+rust]` / `db-core`).
//!
//! Self-contained WKB <-> GeoJSON, GeoPackage, SpatiaLite, WKT, and dialect SQL
//! helpers live here so `db-core` requires no extra crate dependencies.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Number, Value};
use storage_core::{ConnectionProfile, DatabaseEngine};

use crate::{list_columns, ssh_tunnel, ColumnInfo, DbError, Result};

// ============================================================================
// Public DTOs & API Types
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SpatialFieldType {
    String,
    Integer,
    Integer64,
    Real,
    Boolean,
    Date,
    #[serde(alias = "datetime")]
    DateTime,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpatialEditFieldDef {
    pub name: String,
    pub data_type: SpatialFieldType,
    #[serde(default = "default_true")]
    pub nullable: bool,
    #[serde(default)]
    pub default_value: Option<Value>,
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub primary_key: bool,
    #[serde(default)]
    pub auto_generated: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpatialEditFeature {
    pub client_id: String,
    #[serde(default)]
    pub primary_key_values: Option<Map<String, Value>>,
    #[serde(default)]
    pub geometry: Option<Value>,
    #[serde(default)]
    pub properties: Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoadedSpatialLayer {
    pub source_kind: String, // "database_table" | "database_query"
    pub engine: DatabaseEngine,
    pub schema: String,
    pub table: Option<String>,
    pub sql: Option<String>,
    pub geometry_column: String,
    pub available_geometry_columns: Vec<String>,
    pub geometry_type: String,
    pub srid: i32,
    pub spatial_type: String, // "geometry" | "geography"
    pub primary_keys: Vec<String>,
    pub fields: Vec<SpatialEditFieldDef>,
    pub features: Vec<SpatialEditFeature>,
    pub truncated: bool,
    pub omitted_rows: usize,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveSpatialTableRequest {
    pub schema: String,
    pub table: String,
    #[serde(default = "default_geom_col")]
    pub geometry_column: String,
    #[serde(default = "default_geom_type")]
    pub geometry_type: String,
    #[serde(default = "default_srid")]
    pub srid: i32,
    #[serde(default)]
    pub spatial_type: Option<String>,
    #[serde(default)]
    pub create_spatial_index: bool,
    #[serde(default)]
    pub overwrite: bool,
    pub fields: Vec<SpatialEditFieldDef>,
    pub features: Vec<SpatialEditFeature>,
}

fn default_geom_col() -> String {
    "geom".to_string()
}
fn default_geom_type() -> String {
    "Geometry".to_string()
}
fn default_srid() -> i32 {
    4326
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveSpatialTableResult {
    pub schema: String,
    pub table: String,
    pub geometry_column: String,
    pub srid: i32,
    pub inserted_rows: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteFeatureKey {
    pub primary_key_values: Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RefreshedPrimaryKey {
    pub client_id: String,
    pub primary_key_values: Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WriteBackLayerDiffRequest {
    pub schema: String,
    pub table: String,
    pub geometry_column: String,
    #[serde(default = "default_srid")]
    pub srid: i32,
    #[serde(default)]
    pub spatial_type: Option<String>,
    pub primary_keys: Vec<String>,
    pub fields: Vec<SpatialEditFieldDef>,
    #[serde(default)]
    pub inserts: Vec<SpatialEditFeature>,
    #[serde(default)]
    pub updates: Vec<SpatialEditFeature>,
    #[serde(default)]
    pub deletes: Vec<DeleteFeatureKey>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WriteBackLayerDiffResult {
    pub inserted: usize,
    pub updated: usize,
    pub deleted: usize,
    pub refreshed_primary_keys: Vec<RefreshedPrimaryKey>,
}

// ============================================================================
// Public Entry Points
// ============================================================================

fn ensure_spatial_engine(engine: DatabaseEngine) -> Result<()> {
    match engine {
        DatabaseEngine::Sqlite
        | DatabaseEngine::Postgres
        | DatabaseEngine::Kingbase
        | DatabaseEngine::Opengauss
        | DatabaseEngine::Mysql
        | DatabaseEngine::Mariadb
        | DatabaseEngine::Sqlserver
        | DatabaseEngine::Oracle => Ok(()),
        other => Err(DbError::Unsupported(format!(
            "{} 不支持空间图层加载与编辑写回（仅支持 SQLite/SpatiaLite/GeoPackage、PostgreSQL/PostGIS/Kingbase/openGauss、MySQL/MariaDB、SQL Server、Oracle）。",
            other.display_name()
        ))),
    }
}

pub async fn load_spatial_table(
    profile: &ConnectionProfile,
    schema: &str,
    table: &str,
    geometry_column: Option<&str>,
    limit: usize,
) -> Result<LoadedSpatialLayer> {
    ensure_spatial_engine(profile.engine)?;
    if table.trim().is_empty() {
        return Err(DbError::Query("表名不能为空。".into()));
    }
    let effective_limit = limit.clamp(1, 500_000);
    let _tunnel = ssh_tunnel::open_if_configured(profile).await?;
    let p = &_tunnel.effective_profile;
    match p.engine {
        DatabaseEngine::Sqlite => {
            let path = p.path.clone().unwrap_or_else(|| ":memory:".into());
            let schema = if schema.trim().is_empty() {
                "main".to_string()
            } else {
                schema.to_string()
            };
            let table = table.to_string();
            let geom_col = geometry_column.map(str::to_string);
            tokio::task::spawn_blocking(move || {
                sqlite_load_spatial_table(&path, &schema, &table, geom_col.as_deref(), effective_limit)
            })
            .await
            .map_err(|e| DbError::Query(e.to_string()))?
        }
        DatabaseEngine::Postgres | DatabaseEngine::Kingbase | DatabaseEngine::Opengauss => {
            let sch = if schema.trim().is_empty() { "public" } else { schema };
            pg_load_spatial_table(p, sch, table, geometry_column, effective_limit).await
        }
        DatabaseEngine::Mysql | DatabaseEngine::Mariadb => {
            let sch = if schema.trim().is_empty() {
                p.database.as_deref().unwrap_or("")
            } else {
                schema
            };
            mysql_load_spatial_table(p, sch, table, geometry_column, effective_limit).await
        }
        DatabaseEngine::Sqlserver => {
            let sch = if schema.trim().is_empty() { "dbo" } else { schema };
            sqlserver_load_spatial_table(p, sch, table, geometry_column, effective_limit).await
        }
        DatabaseEngine::Oracle => {
            let sch = if schema.trim().is_empty() {
                p.user.as_deref().unwrap_or("SYSTEM")
            } else {
                schema
            };
            oracle_load_spatial_table(p, sch, table, geometry_column, effective_limit).await
        }
        _ => unreachable!(),
    }
}

pub async fn load_spatial_query(
    profile: &ConnectionProfile,
    sql: &str,
    geometry_column: Option<&str>,
    limit: usize,
) -> Result<LoadedSpatialLayer> {
    ensure_spatial_engine(profile.engine)?;
    let cleaned_sql = validate_readonly_spatial_query(sql)?;
    let effective_limit = limit.clamp(1, 500_000);
    let _tunnel = ssh_tunnel::open_if_configured(profile).await?;
    let p = &_tunnel.effective_profile;
    match p.engine {
        DatabaseEngine::Sqlite => {
            let path = p.path.clone().unwrap_or_else(|| ":memory:".into());
            let geom_col = geometry_column.map(str::to_string);
            tokio::task::spawn_blocking(move || {
                sqlite_load_spatial_query(&path, &cleaned_sql, geom_col.as_deref(), effective_limit)
            })
            .await
            .map_err(|e| DbError::Query(e.to_string()))?
        }
        DatabaseEngine::Postgres | DatabaseEngine::Kingbase | DatabaseEngine::Opengauss => {
            pg_load_spatial_query(p, &cleaned_sql, geometry_column, effective_limit).await
        }
        DatabaseEngine::Mysql | DatabaseEngine::Mariadb => {
            mysql_load_spatial_query(p, &cleaned_sql, geometry_column, effective_limit).await
        }
        DatabaseEngine::Sqlserver => {
            sqlserver_load_spatial_query(p, &cleaned_sql, geometry_column, effective_limit).await
        }
        DatabaseEngine::Oracle => {
            oracle_load_spatial_query(p, &cleaned_sql, geometry_column, effective_limit).await
        }
        _ => unreachable!(),
    }
}

pub async fn save_layer_as_new_table(
    profile: &ConnectionProfile,
    req: &SaveSpatialTableRequest,
) -> Result<SaveSpatialTableResult> {
    ensure_spatial_engine(profile.engine)?;
    validate_save_request(req)?;
    let _tunnel = ssh_tunnel::open_if_configured(profile).await?;
    let p = &_tunnel.effective_profile;
    match p.engine {
        DatabaseEngine::Sqlite => {
            let path = p.path.clone().unwrap_or_else(|| ":memory:".into());
            let req = req.clone();
            tokio::task::spawn_blocking(move || sqlite_save_new_table(&path, &req))
                .await
                .map_err(|e| DbError::Query(e.to_string()))?
        }
        DatabaseEngine::Postgres | DatabaseEngine::Kingbase | DatabaseEngine::Opengauss => {
            pg_save_new_table(p, req).await
        }
        DatabaseEngine::Mysql | DatabaseEngine::Mariadb => mysql_save_new_table(p, req).await,
        DatabaseEngine::Sqlserver => sqlserver_save_new_table(p, req).await,
        DatabaseEngine::Oracle => oracle_save_new_table(p, req).await,
        _ => unreachable!(),
    }
}

pub async fn write_back_layer_diff(
    profile: &ConnectionProfile,
    req: &WriteBackLayerDiffRequest,
) -> Result<WriteBackLayerDiffResult> {
    ensure_spatial_engine(profile.engine)?;
    validate_write_back_request(req)?;
    if req.inserts.is_empty() && req.updates.is_empty() && req.deletes.is_empty() {
        return Ok(WriteBackLayerDiffResult {
            inserted: 0,
            updated: 0,
            deleted: 0,
            refreshed_primary_keys: Vec::new(),
        });
    }
    let _tunnel = ssh_tunnel::open_if_configured(profile).await?;
    let p = &_tunnel.effective_profile;
    match p.engine {
        DatabaseEngine::Sqlite => {
            let path = p.path.clone().unwrap_or_else(|| ":memory:".into());
            let req = req.clone();
            tokio::task::spawn_blocking(move || sqlite_write_back(&path, &req))
                .await
                .map_err(|e| DbError::Query(e.to_string()))?
        }
        DatabaseEngine::Postgres | DatabaseEngine::Kingbase | DatabaseEngine::Opengauss => {
            pg_write_back(p, req).await
        }
        DatabaseEngine::Mysql | DatabaseEngine::Mariadb => mysql_write_back(p, req).await,
        DatabaseEngine::Sqlserver => sqlserver_write_back(p, req).await,
        DatabaseEngine::Oracle => oracle_write_back(p, req).await,
        _ => unreachable!(),
    }
}

// ============================================================================
// Validation & Query Normalization
// ============================================================================

fn validate_save_request(req: &SaveSpatialTableRequest) -> Result<()> {
    if req.table.trim().is_empty() {
        return Err(DbError::Query("目标表名不能为空。".into()));
    }
    if req.geometry_column.trim().is_empty() {
        return Err(DbError::Query("几何列名不能为空。".into()));
    }
    let mut seen = HashSet::new();
    let geom_lower = req.geometry_column.trim().to_ascii_lowercase();
    for field in &req.fields {
        let trimmed = field.name.trim();
        if trimmed.is_empty() {
            return Err(DbError::Query("属性字段名不能为空。".into()));
        }
        let lower = trimmed.to_ascii_lowercase();
        if lower == geom_lower {
            return Err(DbError::Query(format!(
                "属性字段名 '{}' 与几何列名 '{}' 冲突。",
                field.name, req.geometry_column
            )));
        }
        if !seen.insert(lower) {
            return Err(DbError::Query(format!("属性字段名 '{}' 重复。", field.name)));
        }
    }
    Ok(())
}

fn validate_write_back_request(req: &WriteBackLayerDiffRequest) -> Result<()> {
    if req.table.trim().is_empty() {
        return Err(DbError::Query("目标表名不能为空。".into()));
    }
    if req.geometry_column.trim().is_empty() {
        return Err(DbError::Query("几何列名不能为空。".into()));
    }
    if req.primary_keys.is_empty() {
        return Err(DbError::Query(
            "该表缺少主键，无法安全执行「写回原表」；请改用「另存为新表」或「导出矢量文件」。".into(),
        ));
    }
    let field_map: HashMap<String, &SpatialEditFieldDef> = req
        .fields
        .iter()
        .map(|f| (f.name.clone(), f))
        .collect();
    for pk in &req.primary_keys {
        if pk.trim().is_empty() {
            return Err(DbError::Query("主键列名不能为空。".into()));
        }
    }
    for del in &req.deletes {
        for pk in &req.primary_keys {
            match del.primary_key_values.get(pk) {
                None | Some(Value::Null) => {
                    return Err(DbError::Query(format!(
                        "删除要素缺少有效的主键值：{}",
                        pk
                    )));
                }
                _ => {}
            }
        }
    }
    for upd in &req.updates {
        for pk in &req.primary_keys {
            match upd.primary_key_values.as_ref().and_then(|m| m.get(pk)) {
                None | Some(Value::Null) => {
                    return Err(DbError::Query(format!(
                        "更新要素缺少有效的主键值：{}",
                        pk
                    )));
                }
                _ => {}
            }
        }
    }
    for ins in &req.inserts {
        for pk in &req.primary_keys {
            let is_auto = field_map.get(pk).is_some_and(|f| f.auto_generated);
            if !is_auto {
                let supplied = ins
                    .primary_key_values
                    .as_ref()
                    .and_then(|m| m.get(pk))
                    .or_else(|| ins.properties.get(pk));
                if matches!(supplied, None | Some(Value::Null)) {
                    return Err(DbError::Query(format!(
                        "主键列 {} 为必填项，请先填写主键值",
                        pk
                    )));
                }
            }
        }
    }
    Ok(())
}

pub fn validate_readonly_spatial_query(sql: &str) -> Result<String> {
    let mut semi_positions: Vec<(usize, usize)> = Vec::new();
    let mut forbidden_keyword: Option<String> = None;

    let last_code_end = scan_sql_tokens(sql, |tok, _depth, start, end| {
        if tok == ";" {
            semi_positions.push((start, end));
            return true;
        }
        let up = tok.to_ascii_uppercase();
        if is_forbidden_spatial_query_keyword(&up) {
            if up == "REPLACE" && next_non_space_char(sql, end) == Some('(') {
                return true;
            }
            forbidden_keyword = Some(up);
            return false;
        }
        true
    });

    if let Some(kw) = forbidden_keyword {
        return Err(DbError::Query(format!(
            "图层加载仅支持只读 SELECT / WITH 查询，禁止包含写操作或 DDL（{kw}）。"
        )));
    }
    if semi_positions.len() > 1 {
        return Err(DbError::Query(
            "图层加载仅支持单条 SELECT / WITH 只读查询，不允许包含多条语句。".into(),
        ));
    }

    let mut body_end = last_code_end;
    if semi_positions.len() == 1 {
        let (semi_start, semi_end) = semi_positions[0];
        if semi_end != last_code_end {
            return Err(DbError::Query(
                "图层加载仅支持单条 SELECT / WITH 只读查询，不允许包含多条语句。".into(),
            ));
        }
        body_end = scan_sql_tokens(&sql[..semi_start], |_, _, _, _| true);
    }

    let cleaned = strip_leading_sql_comments(&sql[..body_end]).trim();
    if cleaned.is_empty() {
        return Err(DbError::Query("SQL 查询不能为空。".into()));
    }
    let lead = strip_leading_sql_comments(cleaned).to_ascii_uppercase();
    if !(lead.starts_with("SELECT") || lead.starts_with("WITH") || lead.starts_with('(')) {
        return Err(DbError::Query(
            "图层加载仅支持 SELECT / WITH 只读查询。".into(),
        ));
    }
    Ok(cleaned.to_string())
}

fn is_forbidden_spatial_query_keyword(upper: &str) -> bool {
    matches!(
        upper,
        "INSERT"
            | "UPDATE"
            | "DELETE"
            | "DROP"
            | "ALTER"
            | "CREATE"
            | "TRUNCATE"
            | "REPLACE"
            | "MERGE"
            | "UPSERT"
            | "GRANT"
            | "REVOKE"
            | "EXEC"
            | "EXECUTE"
            | "CALL"
            | "PRAGMA"
            | "ATTACH"
            | "DETACH"
            | "VACUUM"
            | "COPY"
            | "INTO"
    )
}

fn next_non_space_char(sql: &str, mut i: usize) -> Option<char> {
    let bytes = sql.as_bytes();
    let len = bytes.len();
    while i < len {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if b == b'-' && i + 1 < len && bytes[i + 1] == b'-' {
            i += 2;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < len && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(len);
            continue;
        }
        return sql[i..].chars().next();
    }
    None
}

fn strip_leading_sql_comments(mut s: &str) -> &str {
    loop {
        s = s.trim_start();
        if let Some(rest) = s.strip_prefix("--") {
            s = rest.split_once('\n').map(|(_, after)| after).unwrap_or("");
        } else if let Some(rest) = s.strip_prefix("/*") {
            s = rest.split_once("*/").map(|(_, after)| after).unwrap_or("");
        } else {
            return s;
        }
    }
}

fn scan_sql_tokens(sql: &str, mut on_word: impl FnMut(&str, usize, usize, usize) -> bool) -> usize {
    let bytes = sql.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut depth = 0usize;
    let mut last_code_end = 0usize;
    while i < len {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        // Line comment
        if b == b'-' && i + 1 < len && bytes[i + 1] == b'-' {
            i += 2;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        // Block comment
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < len && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(len);
            continue;
        }
        // Single-quoted string
        if b == b'\'' {
            i += 1;
            while i < len {
                if bytes[i] == b'\'' {
                    if i + 1 < len && bytes[i + 1] == b'\'' {
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                i += 1;
            }
            last_code_end = i;
            continue;
        }
        // Double-quoted identifier
        if b == b'"' {
            i += 1;
            while i < len {
                if bytes[i] == b'"' {
                    if i + 1 < len && bytes[i + 1] == b'"' {
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                i += 1;
            }
            last_code_end = i;
            continue;
        }
        // Backtick identifier
        if b == b'`' {
            i += 1;
            while i < len {
                if bytes[i] == b'`' {
                    if i + 1 < len && bytes[i + 1] == b'`' {
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                i += 1;
            }
            last_code_end = i;
            continue;
        }
        // Bracket identifier
        if b == b'[' {
            i += 1;
            while i < len {
                if bytes[i] == b']' {
                    if i + 1 < len && bytes[i + 1] == b']' {
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                i += 1;
            }
            last_code_end = i;
            continue;
        }
        if b == b'(' {
            depth += 1;
            i += 1;
            last_code_end = i;
            continue;
        }
        if b == b')' {
            depth = depth.saturating_sub(1);
            i += 1;
            last_code_end = i;
            continue;
        }
        if b == b';' {
            last_code_end = i + 1;
            if !on_word(";", depth, i, i + 1) {
                return last_code_end;
            }
            i += 1;
            continue;
        }
        if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            i += 1;
            while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            last_code_end = i;
            if !on_word(&sql[start..i], depth, start, i) {
                return last_code_end;
            }
            continue;
        }
        i += sql[i..].chars().next().map_or(1, char::len_utf8);
        last_code_end = i;
    }
    last_code_end
}

/// For SQL Server subqueries: a derived table `(SELECT ...)` cannot contain an
/// `ORDER BY` unless `TOP`, `OFFSET`, or `FOR XML/JSON` is also present.
fn strip_sqlserver_top_level_order_by(sql: &str) -> String {
    let mut has_top_or_offset_or_for = false;
    let mut order_pos: Option<usize> = None;
    let mut prev_is_order = false;
    scan_sql_tokens(sql, |tok, depth, start, _end| {
        if depth == 0 {
            let up = tok.to_ascii_uppercase();
            if matches!(up.as_str(), "TOP" | "OFFSET" | "FOR") {
                has_top_or_offset_or_for = true;
            }
            if up == "ORDER" {
                prev_is_order = true;
                order_pos = Some(start);
                return true;
            }
            if prev_is_order && up == "BY" {
                // Keep order_pos pointing to ORDER
                prev_is_order = false;
                return true;
            }
            prev_is_order = false;
            // Reset if we moved past an ORDER without BY (unlikely)
        }
        true
    });
    if has_top_or_offset_or_for {
        return sql.to_string();
    }
    if let Some(pos) = order_pos {
        // Confirm the token after ORDER was actually BY
        let tail = sql[pos..].trim_start();
        if tail.len() >= 5 && tail[..5].eq_ignore_ascii_case("ORDER") {
            let after_order = strip_leading_sql_comments(&tail[5..]);
            if after_order.len() >= 2
                && after_order[..2].eq_ignore_ascii_case("BY")
                && after_order
                    .as_bytes()
                    .get(2)
                    .is_none_or(|b| !b.is_ascii_alphanumeric() && *b != b'_')
            {
                return sql[..pos].trim_end().to_string();
            }
        }
    }
    sql.to_string()
}

// ============================================================================
// Identifier & Type Helpers
// ============================================================================

fn quote_ident(engine: DatabaseEngine, name: &str) -> String {
    match engine {
        DatabaseEngine::Mysql | DatabaseEngine::Mariadb => {
            format!("`{}`", name.replace('`', "``"))
        }
        DatabaseEngine::Sqlserver => format!("[{}]", name.replace(']', "]]")),
        _ => format!("\"{}\"", name.replace('"', "\"\"")),
    }
}

fn quote_qualified(engine: DatabaseEngine, schema: &str, table: &str) -> String {
    if schema.trim().is_empty() || engine == DatabaseEngine::Sqlite {
        quote_ident(engine, table)
    } else {
        format!(
            "{}.{}",
            quote_ident(engine, schema),
            quote_ident(engine, table)
        )
    }
}

fn map_db_type_to_field_type(data_type: &str) -> SpatialFieldType {
    let t = data_type.trim().to_ascii_lowercase();
    if t.contains("bool") || t == "bit" {
        SpatialFieldType::Boolean
    } else if t.contains("bigint") || t == "int8" || t == "int64" {
        SpatialFieldType::Integer64
    } else if t.contains("int") || t.contains("serial") {
        SpatialFieldType::Integer
    } else if t.contains("real")
        || t.contains("double")
        || t.contains("float")
        || t.contains("numeric")
        || t.contains("decimal")
        || t.contains("number")
        || t.contains("money")
    {
        SpatialFieldType::Real
    } else if t == "date" {
        SpatialFieldType::Date
    } else if t.contains("timestamp") || t.contains("datetime") {
        SpatialFieldType::DateTime
    } else {
        SpatialFieldType::String
    }
}

fn field_type_sql(engine: DatabaseEngine, ft: SpatialFieldType, width: Option<u32>) -> String {
    match engine {
        DatabaseEngine::Sqlite => match ft {
            SpatialFieldType::Integer | SpatialFieldType::Integer64 | SpatialFieldType::Boolean => {
                "INTEGER".into()
            }
            SpatialFieldType::Real => "REAL".into(),
            _ => "TEXT".into(),
        },
        DatabaseEngine::Postgres | DatabaseEngine::Kingbase | DatabaseEngine::Opengauss => match ft {
            SpatialFieldType::Integer => "INTEGER".into(),
            SpatialFieldType::Integer64 => "BIGINT".into(),
            SpatialFieldType::Real => "DOUBLE PRECISION".into(),
            SpatialFieldType::Boolean => "BOOLEAN".into(),
            SpatialFieldType::Date => "DATE".into(),
            SpatialFieldType::DateTime => "TIMESTAMPTZ".into(),
            SpatialFieldType::String => match width {
                Some(w) if w > 0 => format!("VARCHAR({w})"),
                _ => "TEXT".into(),
            },
        },
        DatabaseEngine::Mysql | DatabaseEngine::Mariadb => match ft {
            SpatialFieldType::Integer => "INT".into(),
            SpatialFieldType::Integer64 => "BIGINT".into(),
            SpatialFieldType::Real => "DOUBLE".into(),
            SpatialFieldType::Boolean => "TINYINT(1)".into(),
            SpatialFieldType::Date => "DATE".into(),
            SpatialFieldType::DateTime => "DATETIME(3)".into(),
            SpatialFieldType::String => match width {
                Some(w) if w > 0 && w <= 16_383 => format!("VARCHAR({w})"),
                _ => "TEXT".into(),
            },
        },
        DatabaseEngine::Sqlserver => match ft {
            SpatialFieldType::Integer => "INT".into(),
            SpatialFieldType::Integer64 => "BIGINT".into(),
            SpatialFieldType::Real => "FLOAT".into(),
            SpatialFieldType::Boolean => "BIT".into(),
            SpatialFieldType::Date => "DATE".into(),
            SpatialFieldType::DateTime => "DATETIME2(3)".into(),
            SpatialFieldType::String => match width {
                Some(w) if w > 0 && w <= 4_000 => format!("NVARCHAR({w})"),
                _ => "NVARCHAR(MAX)".into(),
            },
        },
        DatabaseEngine::Oracle => match ft {
            SpatialFieldType::Integer => "NUMBER(10)".into(),
            SpatialFieldType::Integer64 => "NUMBER(19)".into(),
            SpatialFieldType::Real => "BINARY_DOUBLE".into(),
            SpatialFieldType::Boolean => "NUMBER(1)".into(),
            SpatialFieldType::Date => "DATE".into(),
            SpatialFieldType::DateTime => "TIMESTAMP(3)".into(),
            SpatialFieldType::String => match width {
                Some(w) if w > 0 && w <= 4_000 => format!("VARCHAR2({w})"),
                _ => "VARCHAR2(4000)".into(),
            },
        },
        _ => "TEXT".into(),
    }
}

fn save_field_type_sql(engine: DatabaseEngine, f: &SpatialEditFieldDef) -> String {
    let base = field_type_sql(engine, f.data_type, f.width);
    if f.primary_key && f.data_type == SpatialFieldType::String {
        match engine {
            DatabaseEngine::Mysql | DatabaseEngine::Mariadb if base == "TEXT" => {
                return "VARCHAR(255)".into();
            }
            DatabaseEngine::Sqlserver if base == "NVARCHAR(MAX)" => {
                return "NVARCHAR(255)".into();
            }
            _ => {}
        }
    }
    base
}

fn append_save_field_defs(
    engine: DatabaseEngine,
    fields: &[SpatialEditFieldDef],
    col_defs: &mut Vec<String>,
) -> Vec<String> {
    let pk_count = fields.iter().filter(|f| f.primary_key).count();
    let single_pk = pk_count == 1;
    let mut col_types = Vec::with_capacity(fields.len());
    for f in fields {
        let q = quote_ident(engine, &f.name);
        let ty = save_field_type_sql(engine, f);
        col_types.push(ty.clone());
        let pk_suffix = if f.primary_key && single_pk {
            " PRIMARY KEY"
        } else {
            ""
        };
        let null_suffix = if f.primary_key && !single_pk {
            " NOT NULL"
        } else if f.nullable || f.primary_key {
            ""
        } else {
            " NOT NULL"
        };
        col_defs.push(format!("{q} {ty}{pk_suffix}{null_suffix}"));
    }
    col_types
}

fn append_composite_pk_constraint(
    engine: DatabaseEngine,
    fields: &[SpatialEditFieldDef],
    col_defs: &mut Vec<String>,
) {
    let pk_cols: Vec<String> = fields
        .iter()
        .filter(|f| f.primary_key)
        .map(|f| quote_ident(engine, &f.name))
        .collect();
    if pk_cols.len() > 1 {
        col_defs.push(format!("PRIMARY KEY ({})", pk_cols.join(", ")));
    }
}

fn resolve_query_geometry_column(
    col_names: &[String],
    detected_geom_cols: Vec<String>,
    geom_col_opt: Option<&str>,
) -> Result<(String, Vec<String>)> {
    if let Some(req_col) = geom_col_opt {
        let resolved = col_names
            .iter()
            .find(|n| n.eq_ignore_ascii_case(req_col))
            .cloned()
            .ok_or_else(|| DbError::Query(format!("查询结果中不存在几何列 '{req_col}'。")))?;
        let mut available = detected_geom_cols;
        if !available.iter().any(|n| n.eq_ignore_ascii_case(&resolved)) {
            available.push(resolved.clone());
        }
        return Ok((resolved, available));
    }
    if detected_geom_cols.is_empty() {
        return Err(DbError::Query(
            "SQL 查询结果中未检测到有效的空间几何列。".into(),
        ));
    }
    let first = detected_geom_cols[0].clone();
    Ok((first, detected_geom_cols))
}

fn is_pg_spatial_type(data_type: &str) -> bool {
    let t = data_type.trim().to_ascii_lowercase();
    t == "geometry" || t == "geography" || t == "user-defined"
}

fn is_mysql_spatial_type(data_type: &str) -> bool {
    matches!(
        data_type.trim().to_ascii_lowercase().as_str(),
        "geometry"
            | "point"
            | "linestring"
            | "polygon"
            | "multipoint"
            | "multilinestring"
            | "multipolygon"
            | "geometrycollection"
            | "geomcollection"
    )
}

fn is_sqlserver_spatial_type(data_type: &str) -> bool {
    matches!(
        data_type.trim().to_ascii_lowercase().as_str(),
        "geometry" | "geography"
    )
}

fn is_oracle_spatial_type(data_type: &str) -> bool {
    let t = data_type.trim().to_ascii_uppercase();
    t == "SDO_GEOMETRY" || t == "MDSYS.SDO_GEOMETRY"
}

fn infer_geometry_type_from_features(features: &[SpatialEditFeature]) -> String {
    for f in features {
        if let Some(geom) = &f.geometry {
            if let Some(t) = geom.get("type").and_then(|v| v.as_str()) {
                return t.to_string();
            }
        }
    }
    "Geometry".to_string()
}

fn normalize_gpkg_geom_type(geom_type: &str) -> &'static str {
    match geom_type.trim().to_ascii_lowercase().as_str() {
        "point" => "POINT",
        "linestring" => "LINESTRING",
        "polygon" => "POLYGON",
        "multipoint" => "MULTIPOINT",
        "multilinestring" => "MULTILINESTRING",
        "multipolygon" => "MULTIPOLYGON",
        "geometrycollection" => "GEOMETRYCOLLECTION",
        _ => "GEOMETRY",
    }
}

fn spatialite_geom_type_code(geom_type: &str) -> i64 {
    match geom_type.trim().to_ascii_lowercase().as_str() {
        "point" => 1,
        "linestring" => 2,
        "polygon" => 3,
        "multipoint" => 4,
        "multilinestring" => 5,
        "multipolygon" => 6,
        "geometrycollection" => 7,
        _ => 0,
    }
}

fn make_client_id(idx: usize) -> String {
    format!("feat_{}", idx + 1)
}

fn extract_pk_map(
    pk_cols: &[String],
    props: &Map<String, Value>,
) -> Option<Map<String, Value>> {
    if pk_cols.is_empty() {
        return None;
    }
    let mut m = Map::new();
    for pk in pk_cols {
        if let Some(v) = props.get(pk) {
            m.insert(pk.clone(), v.clone());
        }
    }
    Some(m)
}

fn infer_fields_from_rows(
    col_names: &[String],
    geom_col: &str,
    rows: &[Map<String, Value>],
) -> Vec<SpatialEditFieldDef> {
    col_names
        .iter()
        .filter(|c| c.as_str() != geom_col)
        .map(|name| {
            let mut inferred = SpatialFieldType::String;
            for r in rows {
                match r.get(name) {
                    Some(Value::Bool(_)) => {
                        inferred = SpatialFieldType::Boolean;
                        break;
                    }
                    Some(Value::Number(n)) => {
                        if n.is_f64() && n.as_i64().is_none() {
                            inferred = SpatialFieldType::Real;
                            break;
                        } else {
                            inferred = SpatialFieldType::Integer64;
                        }
                    }
                    Some(Value::String(_)) => {
                        inferred = SpatialFieldType::String;
                        break;
                    }
                    _ => {}
                }
            }
            SpatialEditFieldDef {
                name: name.clone(),
                data_type: inferred,
                nullable: true,
                default_value: None,
                width: None,
                primary_key: false,
                auto_generated: false,
            }
        })
        .collect()
}

// ============================================================================
// Self-Contained WKB <-> GeoJSON, GeoPackage, SpatiaLite, WKT Codecs
// ============================================================================

struct WkbReader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> WkbReader<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }
    fn remaining(&self) -> usize {
        self.buf.len().saturating_sub(self.pos)
    }
    fn read_u8(&mut self) -> Result<u8> {
        if self.pos >= self.buf.len() {
            return Err(DbError::Query("WKB 数据截断".into()));
        }
        let b = self.buf[self.pos];
        self.pos += 1;
        Ok(b)
    }
    fn read_u32(&mut self, le: bool) -> Result<u32> {
        if self.pos + 4 > self.buf.len() {
            return Err(DbError::Query("WKB uint32 数据截断".into()));
        }
        let arr: [u8; 4] = self.buf[self.pos..self.pos + 4].try_into().unwrap();
        self.pos += 4;
        Ok(if le {
            u32::from_le_bytes(arr)
        } else {
            u32::from_be_bytes(arr)
        })
    }
    fn read_f64(&mut self, le: bool) -> Result<f64> {
        if self.pos + 8 > self.buf.len() {
            return Err(DbError::Query("WKB double 数据截断".into()));
        }
        let arr: [u8; 8] = self.buf[self.pos..self.pos + 8].try_into().unwrap();
        self.pos += 8;
        Ok(if le {
            f64::from_le_bytes(arr)
        } else {
            f64::from_be_bytes(arr)
        })
    }
    fn read_f32(&mut self, le: bool) -> Result<f32> {
        if self.pos + 4 > self.buf.len() {
            return Err(DbError::Query("SpatiaLite float32 数据截断".into()));
        }
        let arr: [u8; 4] = self.buf[self.pos..self.pos + 4].try_into().unwrap();
        self.pos += 4;
        Ok(if le {
            f32::from_le_bytes(arr)
        } else {
            f32::from_be_bytes(arr)
        })
    }
}

fn parse_wkb_type(raw_type: u32) -> Result<(u32, bool, bool, bool)> {
    let ewkb_z = (raw_type & 0x8000_0000) != 0;
    let ewkb_m = (raw_type & 0x4000_0000) != 0;
    let ewkb_srid = (raw_type & 0x2000_0000) != 0;
    let mut base = raw_type & 0x1fff_ffff;
    let mut has_z = ewkb_z;
    let mut has_m = ewkb_m;
    if !ewkb_z && !ewkb_m {
        if (3000..4000).contains(&base) {
            has_z = true;
            has_m = true;
            base -= 3000;
        } else if (2000..3000).contains(&base) {
            has_m = true;
            base -= 2000;
        } else if (1000..2000).contains(&base) {
            has_z = true;
            base -= 1000;
        }
    }
    if !(1..=7).contains(&base) {
        return Err(DbError::Query(format!("不支持的 WKB 几何类型代码：{base}")));
    }
    Ok((base, has_z, has_m, ewkb_srid))
}

fn read_wkb_coord(r: &mut WkbReader<'_>, le: bool, has_z: bool, has_m: bool) -> Result<Value> {
    let x = r.read_f64(le)?;
    let y = r.read_f64(le)?;
    let mut vec = Vec::with_capacity(if has_z { 3 } else { 2 });
    vec.push(
        Number::from_f64(x)
            .map(Value::Number)
            .ok_or_else(|| DbError::Query("WKB 坐标包含非有限数值".into()))?,
    );
    vec.push(
        Number::from_f64(y)
            .map(Value::Number)
            .ok_or_else(|| DbError::Query("WKB 坐标包含非有限数值".into()))?,
    );
    if has_z {
        let z = r.read_f64(le)?;
        if let Some(zn) = Number::from_f64(z) {
            vec.push(Value::Number(zn));
        }
    }
    if has_m {
        let _m = r.read_f64(le)?;
    }
    Ok(Value::Array(vec))
}

fn read_wkb_geom(
    r: &mut WkbReader<'_>,
    depth: usize,
    top_srid: &mut Option<i32>,
) -> Result<Value> {
    if depth > 32 {
        return Err(DbError::Query("WKB 嵌套层级过深".into()));
    }
    let byte_order = r.read_u8()?;
    let le = match byte_order {
        0 => false,
        1 => true,
        _ => return Err(DbError::Query(format!("无效的 WKB 字节序：{byte_order}"))),
    };
    let raw_type = r.read_u32(le)?;
    let (base, has_z, has_m, has_srid) = parse_wkb_type(raw_type)?;
    if has_srid {
        let srid = r.read_u32(le)? as i32;
        if top_srid.is_none() && srid > 0 {
            *top_srid = Some(srid);
        }
    }
    let ord_count = 2 + usize::from(has_z) + usize::from(has_m);
    let mut obj = Map::new();
    match base {
        1 => {
            obj.insert("type".into(), Value::String("Point".into()));
            obj.insert("coordinates".into(), read_wkb_coord(r, le, has_z, has_m)?);
        }
        2 => {
            let n = r.read_u32(le)? as usize;
            if n * ord_count * 8 > r.remaining() {
                return Err(DbError::Query("WKB LineString 坐标截断".into()));
            }
            let mut coords = Vec::with_capacity(n);
            for _ in 0..n {
                coords.push(read_wkb_coord(r, le, has_z, has_m)?);
            }
            obj.insert("type".into(), Value::String("LineString".into()));
            obj.insert("coordinates".into(), Value::Array(coords));
        }
        3 => {
            let ring_count = r.read_u32(le)? as usize;
            if ring_count * 4 > r.remaining() {
                return Err(DbError::Query("WKB Polygon 环截断".into()));
            }
            let mut rings = Vec::with_capacity(ring_count);
            for _ in 0..ring_count {
                let n = r.read_u32(le)? as usize;
                if n * ord_count * 8 > r.remaining() {
                    return Err(DbError::Query("WKB Polygon 环坐标截断".into()));
                }
                let mut pts = Vec::with_capacity(n);
                for _ in 0..n {
                    pts.push(read_wkb_coord(r, le, has_z, has_m)?);
                }
                rings.push(Value::Array(pts));
            }
            obj.insert("type".into(), Value::String("Polygon".into()));
            obj.insert("coordinates".into(), Value::Array(rings));
        }
        4 | 5 | 6 => {
            let count = r.read_u32(le)? as usize;
            if count * 5 > r.remaining() {
                return Err(DbError::Query("WKB Multi 几何截断".into()));
            }
            let mut parts = Vec::with_capacity(count);
            for _ in 0..count {
                let child = read_wkb_geom(r, depth + 1, top_srid)?;
                parts.push(
                    child
                        .get("coordinates")
                        .cloned()
                        .unwrap_or(Value::Array(Vec::new())),
                );
            }
            let tname = match base {
                4 => "MultiPoint",
                5 => "MultiLineString",
                _ => "MultiPolygon",
            };
            obj.insert("type".into(), Value::String(tname.into()));
            obj.insert("coordinates".into(), Value::Array(parts));
        }
        7 => {
            let count = r.read_u32(le)? as usize;
            if count * 5 > r.remaining() {
                return Err(DbError::Query("WKB GeometryCollection 截断".into()));
            }
            let mut geoms = Vec::with_capacity(count);
            for _ in 0..count {
                geoms.push(read_wkb_geom(r, depth + 1, top_srid)?);
            }
            obj.insert("type".into(), Value::String("GeometryCollection".into()));
            obj.insert("geometries".into(), Value::Array(geoms));
        }
        _ => unreachable!(),
    }
    Ok(Value::Object(obj))
}

pub fn wkb_to_geojson(wkb: &[u8]) -> Result<(Value, Option<i32>)> {
    if wkb.len() < 5 {
        return Err(DbError::Query("WKB 长度不足 5 字节".into()));
    }
    let mut reader = WkbReader::new(wkb);
    let mut srid = None;
    let geom = read_wkb_geom(&mut reader, 0, &mut srid)?;
    Ok((geom, srid))
}

fn coord_has_z(v: &Value) -> bool {
    v.as_array()
        .is_some_and(|a| a.len() >= 3 && a[2].as_f64().is_some_and(f64::is_finite))
}

fn geom_has_z(geom: &Value) -> bool {
    let gtype = geom.get("type").and_then(|v| v.as_str()).unwrap_or("");
    match gtype {
        "Point" => geom.get("coordinates").is_some_and(coord_has_z),
        "LineString" | "MultiPoint" => geom
            .get("coordinates")
            .and_then(|v| v.as_array())
            .and_then(|a| a.first())
            .is_some_and(coord_has_z),
        "Polygon" | "MultiLineString" => geom
            .get("coordinates")
            .and_then(|v| v.as_array())
            .and_then(|a| a.first())
            .and_then(|v| v.as_array())
            .and_then(|a| a.first())
            .is_some_and(coord_has_z),
        "MultiPolygon" => geom
            .get("coordinates")
            .and_then(|v| v.as_array())
            .and_then(|a| a.first())
            .and_then(|v| v.as_array())
            .and_then(|a| a.first())
            .and_then(|v| v.as_array())
            .and_then(|a| a.first())
            .is_some_and(coord_has_z),
        "GeometryCollection" => geom
            .get("geometries")
            .and_then(|v| v.as_array())
            .is_some_and(|arr| arr.iter().any(geom_has_z)),
        _ => false,
    }
}

fn write_coord_wkb(out: &mut Vec<u8>, coord: &Value, write_z: bool) -> Result<()> {
    let arr = coord
        .as_array()
        .ok_or_else(|| DbError::Query("GeoJSON 坐标必须为数组".into()))?;
    if arr.len() < 2 {
        return Err(DbError::Query("GeoJSON 坐标至少需要 X, Y 两个分量".into()));
    }
    let x = arr[0]
        .as_f64()
        .filter(|v| v.is_finite())
        .ok_or_else(|| DbError::Query("GeoJSON X 坐标无效".into()))?;
    let y = arr[1]
        .as_f64()
        .filter(|v| v.is_finite())
        .ok_or_else(|| DbError::Query("GeoJSON Y 坐标无效".into()))?;
    out.extend_from_slice(&x.to_le_bytes());
    out.extend_from_slice(&y.to_le_bytes());
    if write_z {
        let z = arr.get(2).and_then(|v| v.as_f64()).unwrap_or(0.0);
        out.extend_from_slice(&z.to_le_bytes());
    }
    Ok(())
}

fn write_geom_wkb(out: &mut Vec<u8>, geom: &Value) -> Result<()> {
    let gtype = geom
        .get("type")
        .and_then(|v| v.as_str())
        .ok_or_else(|| DbError::Query("GeoJSON 几何缺少 type 字段".into()))?;
    let has_z = geom_has_z(geom);
    let z_offset: u32 = if has_z { 1000 } else { 0 };
    out.push(1); // little-endian
    match gtype {
        "Point" => {
            out.extend_from_slice(&(1u32 + z_offset).to_le_bytes());
            let coords = geom
                .get("coordinates")
                .ok_or_else(|| DbError::Query("Point 缺少 coordinates".into()))?;
            write_coord_wkb(out, coords, has_z)?;
        }
        "LineString" => {
            out.extend_from_slice(&(2u32 + z_offset).to_le_bytes());
            let pts = geom
                .get("coordinates")
                .and_then(|v| v.as_array())
                .ok_or_else(|| DbError::Query("LineString 缺少 coordinates".into()))?;
            out.extend_from_slice(&(pts.len() as u32).to_le_bytes());
            for pt in pts {
                write_coord_wkb(out, pt, has_z)?;
            }
        }
        "Polygon" => {
            out.extend_from_slice(&(3u32 + z_offset).to_le_bytes());
            let rings = geom
                .get("coordinates")
                .and_then(|v| v.as_array())
                .ok_or_else(|| DbError::Query("Polygon 缺少 coordinates".into()))?;
            out.extend_from_slice(&(rings.len() as u32).to_le_bytes());
            for ring in rings {
                let pts = ring
                    .as_array()
                    .ok_or_else(|| DbError::Query("Polygon ring 必须为数组".into()))?;
                out.extend_from_slice(&(pts.len() as u32).to_le_bytes());
                for pt in pts {
                    write_coord_wkb(out, pt, has_z)?;
                }
            }
        }
        "MultiPoint" => {
            out.extend_from_slice(&(4u32 + z_offset).to_le_bytes());
            let pts = geom
                .get("coordinates")
                .and_then(|v| v.as_array())
                .ok_or_else(|| DbError::Query("MultiPoint 缺少 coordinates".into()))?;
            out.extend_from_slice(&(pts.len() as u32).to_le_bytes());
            for pt in pts {
                out.push(1);
                out.extend_from_slice(&(1u32 + z_offset).to_le_bytes());
                write_coord_wkb(out, pt, has_z)?;
            }
        }
        "MultiLineString" => {
            out.extend_from_slice(&(5u32 + z_offset).to_le_bytes());
            let lines = geom
                .get("coordinates")
                .and_then(|v| v.as_array())
                .ok_or_else(|| DbError::Query("MultiLineString 缺少 coordinates".into()))?;
            out.extend_from_slice(&(lines.len() as u32).to_le_bytes());
            for line in lines {
                let pts = line
                    .as_array()
                    .ok_or_else(|| DbError::Query("MultiLineString part 必须为数组".into()))?;
                out.push(1);
                out.extend_from_slice(&(2u32 + z_offset).to_le_bytes());
                out.extend_from_slice(&(pts.len() as u32).to_le_bytes());
                for pt in pts {
                    write_coord_wkb(out, pt, has_z)?;
                }
            }
        }
        "MultiPolygon" => {
            out.extend_from_slice(&(6u32 + z_offset).to_le_bytes());
            let polys = geom
                .get("coordinates")
                .and_then(|v| v.as_array())
                .ok_or_else(|| DbError::Query("MultiPolygon 缺少 coordinates".into()))?;
            out.extend_from_slice(&(polys.len() as u32).to_le_bytes());
            for poly in polys {
                let rings = poly
                    .as_array()
                    .ok_or_else(|| DbError::Query("MultiPolygon part 必须为数组".into()))?;
                out.push(1);
                out.extend_from_slice(&(3u32 + z_offset).to_le_bytes());
                out.extend_from_slice(&(rings.len() as u32).to_le_bytes());
                for ring in rings {
                    let pts = ring
                        .as_array()
                        .ok_or_else(|| DbError::Query("Polygon ring 必须为数组".into()))?;
                    out.extend_from_slice(&(pts.len() as u32).to_le_bytes());
                    for pt in pts {
                        write_coord_wkb(out, pt, has_z)?;
                    }
                }
            }
        }
        "GeometryCollection" => {
            out.extend_from_slice(&(7u32 + z_offset).to_le_bytes());
            let geoms = geom
                .get("geometries")
                .and_then(|v| v.as_array())
                .ok_or_else(|| DbError::Query("GeometryCollection 缺少 geometries".into()))?;
            out.extend_from_slice(&(geoms.len() as u32).to_le_bytes());
            for child in geoms {
                write_geom_wkb(out, child)?;
            }
        }
        other => {
            return Err(DbError::Query(format!("不支持的 GeoJSON 几何类型：{other}")));
        }
    }
    Ok(())
}

pub fn geojson_to_wkb(geom: &Value) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(64);
    write_geom_wkb(&mut out, geom)?;
    Ok(out)
}

/// Decodes a GeoPackage geometry BLOB (`GP...`) into standard WKB + SRS id.
pub fn decode_geopackage_geometry(blob: &[u8]) -> Result<(Vec<u8>, Option<i32>)> {
    if blob.len() < 13 || &blob[0..2] != b"GP" {
        return Err(DbError::Query("无效的 GeoPackage 几何头".into()));
    }
    if blob[2] != 0 {
        return Err(DbError::Query(format!(
            "不支持的 GeoPackage 几何版本：{}",
            blob[2]
        )));
    }
    let flags = blob[3];
    if (flags & 0xc0) != 0 || (flags & 0x20) != 0 {
        return Err(DbError::Query("不支持的 GeoPackage 扩展几何标志".into()));
    }
    let env_type = (flags >> 1) & 0x07;
    let env_bytes = match env_type {
        0 => 0usize,
        1 => 32,
        2 | 3 => 48,
        4 => 64,
        _ => return Err(DbError::Query(format!("无效的 GeoPackage 包络类型：{env_type}"))),
    };
    let wkb_offset = 8 + env_bytes;
    if blob.len() < wkb_offset + 5 {
        return Err(DbError::Query("GeoPackage 几何 WKB 数据不完整".into()));
    }
    let le = (flags & 0x01) != 0;
    let srs_arr: [u8; 4] = blob[4..8].try_into().unwrap();
    let srs_id = if le {
        i32::from_le_bytes(srs_arr)
    } else {
        i32::from_be_bytes(srs_arr)
    };
    let srid = if srs_id < 0 { None } else { Some(srs_id) };
    Ok((blob[wkb_offset..].to_vec(), srid))
}

/// Encodes standard WKB into a GeoPackage geometry BLOB with minimal header (`flags = 0x01`).
pub fn encode_geopackage_geometry(wkb: &[u8], srs_id: i32) -> Result<Vec<u8>> {
    if wkb.len() < 5 || (wkb[0] != 0 && wkb[0] != 1) {
        return Err(DbError::Query("GeoPackage 编码需要有效的 WKB 字节序头".into()));
    }
    let mut out = Vec::with_capacity(8 + wkb.len());
    out.extend_from_slice(b"GP");
    out.push(0);
    out.push(0x01); // little endian header, envelope=none
    out.extend_from_slice(&srs_id.to_le_bytes());
    out.extend_from_slice(wkb);
    Ok(out)
}

pub fn is_spatialite_blob(blob: &[u8]) -> bool {
    blob.len() >= 44
        && blob[0] == 0x00
        && (blob[1] == 0x00 || blob[1] == 0x01)
        && blob[38] == 0x7c
        && blob[blob.len() - 1] == 0xfe
}

fn spatialite_layout(code: u32) -> Result<(bool, u32, u32, usize)> {
    if code < 1 {
        return Err(DbError::Query(format!("无效的 SpatiaLite 几何类代码：{code}")));
    }
    let compressed = code >= 1_000_000;
    let c = if compressed { code - 1_000_000 } else { code };
    let dim = c / 1000;
    let base = c % 1000;
    if !(1..=7).contains(&base) || dim > 3 {
        return Err(DbError::Query(format!("不支持的 SpatiaLite 几何类：{code}")));
    }
    let has_z = dim == 1 || dim == 3;
    let has_m = dim == 2 || dim == 3;
    let ord_count = 2 + usize::from(has_z) + usize::from(has_m);
    Ok((compressed, dim, base, ord_count))
}

fn spatialite_read_coords(
    r: &mut WkbReader<'_>,
    le: bool,
    count: usize,
    compressed: bool,
    base: u32,
    ord_count: usize,
    out: &mut Vec<u8>,
) -> Result<()> {
    let use_delta = compressed && (base == 2 || base == 3);
    let mut prev = vec![0.0f64; ord_count];
    for idx in 0..count {
        let mut cur = Vec::with_capacity(ord_count);
        for axis in 0..ord_count {
            let v = if use_delta && idx > 0 && idx + 1 < count {
                prev[axis] + (r.read_f32(le)? as f64)
            } else {
                r.read_f64(le)?
            };
            out.extend_from_slice(&v.to_le_bytes());
            cur.push(v);
        }
        prev = cur;
    }
    Ok(())
}

fn spatialite_read_geom(
    r: &mut WkbReader<'_>,
    le: bool,
    code: u32,
    out: &mut Vec<u8>,
) -> Result<()> {
    let (compressed, _dim, base, ord_count) = spatialite_layout(code)?;
    match base {
        1 => spatialite_read_coords(r, le, 1, compressed, base, ord_count, out)?,
        2 => {
            let count = r.read_u32(le)? as usize;
            out.extend_from_slice(&(count as u32).to_le_bytes());
            spatialite_read_coords(r, le, count, compressed, base, ord_count, out)?;
        }
        3 => {
            let rings = r.read_u32(le)? as usize;
            out.extend_from_slice(&(rings as u32).to_le_bytes());
            for _ in 0..rings {
                let count = r.read_u32(le)? as usize;
                out.extend_from_slice(&(count as u32).to_le_bytes());
                spatialite_read_coords(r, le, count, compressed, base, ord_count, out)?;
            }
        }
        _ => {
            let count = r.read_u32(le)? as usize;
            out.extend_from_slice(&(count as u32).to_le_bytes());
            for _ in 0..count {
                let marker = r.read_u8()?;
                if marker != 0x69 {
                    return Err(DbError::Query("SpatiaLite 子几何标记无效".into()));
                }
                let child_code = r.read_u32(le)?;
                let (_, child_dim, child_base, _) = spatialite_layout(child_code)?;
                out.push(1);
                out.extend_from_slice(&(child_base + child_dim * 1000).to_le_bytes());
                spatialite_read_geom(r, le, child_code, out)?;
            }
        }
    }
    Ok(())
}

/// Decodes a SpatiaLite BLOB into standard OGC WKB + SRID.
pub fn decode_spatialite_geometry(blob: &[u8]) -> Result<(Vec<u8>, Option<i32>)> {
    if !is_spatialite_blob(blob) {
        return Err(DbError::Query("无效的 SpatiaLite 几何头".into()));
    }
    let le = blob[1] == 1;
    let srid_arr: [u8; 4] = blob[2..6].try_into().unwrap();
    let srid = if le {
        i32::from_le_bytes(srid_arr)
    } else {
        i32::from_be_bytes(srid_arr)
    };
    let root_arr: [u8; 4] = blob[39..43].try_into().unwrap();
    let root_code = if le {
        u32::from_le_bytes(root_arr)
    } else {
        u32::from_be_bytes(root_arr)
    };
    let (_, root_dim, root_base, _) = spatialite_layout(root_code)?;
    let mut out = Vec::with_capacity(blob.len());
    out.push(1);
    out.extend_from_slice(&(root_base + root_dim * 1000).to_le_bytes());
    let mut reader = WkbReader::new(&blob[..blob.len() - 1]);
    reader.pos = 43;
    spatialite_read_geom(&mut reader, le, root_code, &mut out)?;
    let srid_opt = if srid <= 0 { None } else { Some(srid) };
    Ok((out, srid_opt))
}

fn spatialite_walk_wkb(
    r: &mut WkbReader<'_>,
    is_root: bool,
    root_class: &mut u32,
    mbr: &mut [f64; 4],
    body: &mut Vec<u8>,
) -> Result<()> {
    let byte_order = r.read_u8()?;
    let le = match byte_order {
        0 => false,
        1 => true,
        _ => return Err(DbError::Query("WKB 字节序无效".into())),
    };
    let raw_type = r.read_u32(le)?;
    let (base, has_z, has_m, has_srid) = parse_wkb_type(raw_type)?;
    if has_srid {
        let _ = r.read_u32(le)?;
    }
    let dim: u32 = match (has_z, has_m) {
        (false, false) => 0,
        (true, false) => 1,
        (false, true) => 2,
        (true, true) => 3,
    };
    let ord_count = 2 + usize::from(has_z) + usize::from(has_m);
    let class_type = base + dim * 1000;
    if is_root {
        *root_class = class_type;
    } else {
        body.push(0x69);
        body.extend_from_slice(&class_type.to_le_bytes());
    }
    let copy_coords = |r: &mut WkbReader<'_>, count: usize, mbr: &mut [f64; 4], body: &mut Vec<u8>| -> Result<()> {
        for _ in 0..count {
            let mut ords = Vec::with_capacity(ord_count);
            for _ in 0..ord_count {
                let v = r.read_f64(le)?;
                body.extend_from_slice(&v.to_le_bytes());
                ords.push(v);
            }
            mbr[0] = mbr[0].min(ords[0]);
            mbr[1] = mbr[1].min(ords[1]);
            mbr[2] = mbr[2].max(ords[0]);
            mbr[3] = mbr[3].max(ords[1]);
        }
        Ok(())
    };
    match base {
        1 => copy_coords(r, 1, mbr, body)?,
        2 => {
            let count = r.read_u32(le)? as usize;
            body.extend_from_slice(&(count as u32).to_le_bytes());
            copy_coords(r, count, mbr, body)?;
        }
        3 => {
            let rings = r.read_u32(le)? as usize;
            body.extend_from_slice(&(rings as u32).to_le_bytes());
            for _ in 0..rings {
                let count = r.read_u32(le)? as usize;
                body.extend_from_slice(&(count as u32).to_le_bytes());
                copy_coords(r, count, mbr, body)?;
            }
        }
        _ => {
            let count = r.read_u32(le)? as usize;
            body.extend_from_slice(&(count as u32).to_le_bytes());
            for _ in 0..count {
                spatialite_walk_wkb(r, false, root_class, mbr, body)?;
            }
        }
    }
    Ok(())
}

/// Encodes standard WKB into an uncompressed SpatiaLite geometry BLOB.
pub fn encode_spatialite_geometry(wkb: &[u8], srid: i32) -> Result<Vec<u8>> {
    if wkb.len() < 5 {
        return Err(DbError::Query("SpatiaLite 编码需要有效的 WKB".into()));
    }
    let mut reader = WkbReader::new(wkb);
    let mut root_class = 0u32;
    let mut mbr = [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY];
    let mut body = Vec::with_capacity(wkb.len());
    spatialite_walk_wkb(&mut reader, true, &mut root_class, &mut mbr, &mut body)?;
    if !mbr[0].is_finite() {
        mbr = [0.0, 0.0, 0.0, 0.0];
    }
    let mut out = Vec::with_capacity(44 + body.len());
    out.push(0x00);
    out.push(0x01); // little endian
    out.extend_from_slice(&srid.to_le_bytes());
    out.extend_from_slice(&mbr[0].to_le_bytes());
    out.extend_from_slice(&mbr[1].to_le_bytes());
    out.extend_from_slice(&mbr[2].to_le_bytes());
    out.extend_from_slice(&mbr[3].to_le_bytes());
    out.push(0x7c);
    out.extend_from_slice(&root_class.to_le_bytes());
    out.extend_from_slice(&body);
    out.push(0xfe);
    Ok(out)
}

fn hex_to_bytes(hex: &str) -> Option<Vec<u8>> {
    let s = hex
        .trim()
        .strip_prefix("0x")
        .or_else(|| hex.trim().strip_prefix("0X"))
        .unwrap_or(hex.trim());
    if s.len() < 10 || s.len() % 2 != 0 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut out = Vec::with_capacity(s.len() / 2);
    for i in (0..s.len()).step_by(2) {
        let byte = u8::from_str_radix(&s[i..i + 2], 16).ok()?;
        out.push(byte);
    }
    Some(out)
}

fn bytes_to_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

pub fn decode_geometry_bytes(bytes: &[u8]) -> Option<(Value, Option<i32>)> {
    if bytes.len() >= 13 && &bytes[0..2] == b"GP" {
        if let Ok((wkb, srid)) = decode_geopackage_geometry(bytes) {
            if let Ok((geom, wkb_srid)) = wkb_to_geojson(&wkb) {
                return Some((geom, srid.or(wkb_srid)));
            }
        }
    }
    if is_spatialite_blob(bytes) {
        if let Ok((wkb, srid)) = decode_spatialite_geometry(bytes) {
            if let Ok((geom, wkb_srid)) = wkb_to_geojson(&wkb) {
                return Some((geom, srid.or(wkb_srid)));
            }
        }
    }
    if bytes.len() >= 5 && (bytes[0] == 0 || bytes[0] == 1) {
        if let Ok(res) = wkb_to_geojson(bytes) {
            return Some(res);
        }
    }
    // MySQL internal GEOMETRY format: 4-byte LE SRID + WKB
    if bytes.len() >= 9 && (bytes[4] == 0 || bytes[4] == 1) {
        let srid = i32::from_le_bytes(bytes[0..4].try_into().unwrap());
        if let Ok((geom, _)) = wkb_to_geojson(&bytes[4..]) {
            return Some((geom, if srid > 0 { Some(srid) } else { None }));
        }
    }
    None
}

fn parse_wkt_number_list(s: &str) -> Option<Vec<Value>> {
    let mut out = Vec::new();
    for pair in s.split(',') {
        let nums: Vec<f64> = pair
            .split_whitespace()
            .filter_map(|p| p.parse::<f64>().ok().filter(|v| v.is_finite()))
            .collect();
        if nums.len() < 2 {
            return None;
        }
        let mut pt = Vec::with_capacity(nums.len().min(3));
        pt.push(Value::Number(Number::from_f64(nums[0])?));
        pt.push(Value::Number(Number::from_f64(nums[1])?));
        if nums.len() >= 3 {
            pt.push(Value::Number(Number::from_f64(nums[2])?));
        }
        out.push(Value::Array(pt));
    }
    Some(out)
}

fn split_top_level_parens(s: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut depth = 0usize;
    let mut start: Option<usize> = None;
    for (i, ch) in s.char_indices() {
        match ch {
            '(' => {
                if depth == 0 {
                    start = Some(i + 1);
                }
                depth += 1;
            }
            ')' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    if let Some(st) = start.take() {
                        parts.push(&s[st..i]);
                    }
                }
            }
            _ => {}
        }
    }
    parts
}

pub fn parse_wkt_to_geojson(wkt: &str) -> Option<(Value, Option<i32>)> {
    let mut rest = wkt.trim();
    let mut srid: Option<i32> = None;
    if let Some(upper_prefix) = rest.get(..5) {
        if upper_prefix.eq_ignore_ascii_case("SRID=") {
            if let Some((hdr, tail)) = rest.split_once(';') {
                srid = hdr[5..].trim().parse::<i32>().ok().filter(|&v| v > 0);
                rest = tail.trim();
            }
        }
    }
    let open = rest.find('(')?;
    let close = rest.rfind(')')?;
    if close <= open {
        return None;
    }
    let header = rest[..open].trim().to_ascii_uppercase();
    let gtype_word = header.split_whitespace().next()?;
    let inner = rest[open + 1..close].trim();
    let mut obj = Map::new();
    match gtype_word {
        "POINT" => {
            let pts = parse_wkt_number_list(inner)?;
            let pt = pts.into_iter().next()?;
            obj.insert("type".into(), Value::String("Point".into()));
            obj.insert("coordinates".into(), pt);
        }
        "LINESTRING" => {
            let pts = parse_wkt_number_list(inner)?;
            obj.insert("type".into(), Value::String("LineString".into()));
            obj.insert("coordinates".into(), Value::Array(pts));
        }
        "POLYGON" => {
            let ring_strs = split_top_level_parens(inner);
            let mut rings = Vec::with_capacity(ring_strs.len());
            for rs in ring_strs {
                rings.push(Value::Array(parse_wkt_number_list(rs)?));
            }
            obj.insert("type".into(), Value::String("Polygon".into()));
            obj.insert("coordinates".into(), Value::Array(rings));
        }
        "MULTIPOINT" => {
            let inner_stripped = inner.replace(['(', ')'], "");
            let pts = parse_wkt_number_list(&inner_stripped)?;
            obj.insert("type".into(), Value::String("MultiPoint".into()));
            obj.insert("coordinates".into(), Value::Array(pts));
        }
        "MULTILINESTRING" => {
            let line_strs = split_top_level_parens(inner);
            let mut lines = Vec::with_capacity(line_strs.len());
            for ls in line_strs {
                lines.push(Value::Array(parse_wkt_number_list(ls)?));
            }
            obj.insert("type".into(), Value::String("MultiLineString".into()));
            obj.insert("coordinates".into(), Value::Array(lines));
        }
        "MULTIPOLYGON" => {
            let poly_strs = split_top_level_parens(inner);
            let mut polys = Vec::with_capacity(poly_strs.len());
            for ps in poly_strs {
                let ring_strs = split_top_level_parens(ps);
                let mut rings = Vec::with_capacity(ring_strs.len());
                for rs in ring_strs {
                    rings.push(Value::Array(parse_wkt_number_list(rs)?));
                }
                polys.push(Value::Array(rings));
            }
            obj.insert("type".into(), Value::String("MultiPolygon".into()));
            obj.insert("coordinates".into(), Value::Array(polys));
        }
        _ => return None,
    }
    Some((Value::Object(obj), srid))
}

fn normalize_geojson_geometry(v: &Value) -> Option<Value> {
    let obj = v.as_object()?;
    let t = obj.get("type")?.as_str()?;
    match t {
        "Point" | "LineString" | "Polygon" | "MultiPoint" | "MultiLineString" | "MultiPolygon" => {
            obj.get("coordinates")?.as_array()?;
            Some(v.clone())
        }
        "GeometryCollection" => {
            obj.get("geometries")?.as_array()?;
            Some(v.clone())
        }
        "Feature" => normalize_geojson_geometry(obj.get("geometry")?),
        _ => None,
    }
}

pub fn decode_geometry_text(text: &str) -> Option<(Value, Option<i32>)> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.starts_with('{') {
        if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
            if let Some(geom) = normalize_geojson_geometry(&v) {
                return Some((geom, None));
            }
        }
    }
    if let Some(bytes) = hex_to_bytes(trimmed) {
        if let Some(res) = decode_geometry_bytes(&bytes) {
            return Some(res);
        }
    }
    parse_wkt_to_geojson(trimmed)
}

fn decode_geometry_json_value(v: &Value) -> Option<(Value, Option<i32>)> {
    match v {
        Value::Null => None,
        Value::String(s) => decode_geometry_text(s),
        Value::Object(_) => normalize_geojson_geometry(v).map(|g| (g, None)),
        _ => None,
    }
}

fn collect_bbox_coords(v: &Value, bbox: &mut [f64; 4]) {
    if let Some(arr) = v.as_array() {
        if arr.len() >= 2 && arr[0].is_f64() && arr[1].is_f64() {
            let x = arr[0].as_f64().unwrap();
            let y = arr[1].as_f64().unwrap();
            if x.is_finite() && y.is_finite() {
                bbox[0] = bbox[0].min(x);
                bbox[1] = bbox[1].min(y);
                bbox[2] = bbox[2].max(x);
                bbox[3] = bbox[3].max(y);
            }
        } else {
            for item in arr {
                collect_bbox_coords(item, bbox);
            }
        }
    }
}

fn features_bbox(features: &[SpatialEditFeature]) -> Option<[f64; 4]> {
    let mut bbox = [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY];
    for f in features {
        if let Some(g) = &f.geometry {
            if let Some(c) = g.get("coordinates") {
                collect_bbox_coords(c, &mut bbox);
            } else if let Some(geoms) = g.get("geometries").and_then(|v| v.as_array()) {
                for child in geoms {
                    if let Some(c) = child.get("coordinates") {
                        collect_bbox_coords(c, &mut bbox);
                    }
                }
            }
        }
    }
    if bbox[0].is_finite() {
        Some(bbox)
    } else {
        None
    }
}

// ============================================================================
// SQLite / SpatiaLite / GeoPackage Implementation
// ============================================================================

fn open_sqlite_rw(path: &str, read_only: bool) -> Result<rusqlite::Connection> {
    if path == ":memory:" {
        return Ok(rusqlite::Connection::open_in_memory()?);
    }
    let flags = if read_only {
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_URI
    } else {
        rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE
            | rusqlite::OpenFlags::SQLITE_OPEN_CREATE
            | rusqlite::OpenFlags::SQLITE_OPEN_URI
    };
    Ok(rusqlite::Connection::open_with_flags(path, flags)?)
}

fn sqlite_value_ref_to_json(v: rusqlite::types::ValueRef<'_>) -> Value {
    match v {
        rusqlite::types::ValueRef::Null => Value::Null,
        rusqlite::types::ValueRef::Integer(i) => Value::from(i),
        rusqlite::types::ValueRef::Real(f) => {
            Number::from_f64(f).map(Value::Number).unwrap_or(Value::Null)
        }
        rusqlite::types::ValueRef::Text(b) => {
            Value::String(String::from_utf8_lossy(b).into_owned())
        }
        rusqlite::types::ValueRef::Blob(b) => Value::String(format!("0x{}", bytes_to_hex(b))),
    }
}

fn json_to_sqlite_val(v: &Value) -> rusqlite::types::Value {
    match v {
        Value::Null => rusqlite::types::Value::Null,
        Value::Bool(b) => rusqlite::types::Value::Integer(if *b { 1 } else { 0 }),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                rusqlite::types::Value::Integer(i)
            } else if let Some(f) = n.as_f64() {
                rusqlite::types::Value::Real(f)
            } else {
                rusqlite::types::Value::Text(n.to_string())
            }
        }
        Value::String(s) => rusqlite::types::Value::Text(s.clone()),
        Value::Array(_) | Value::Object(_) => rusqlite::types::Value::Text(v.to_string()),
    }
}

fn sqlite_table_exists(conn: &rusqlite::Connection, table: &str) -> Result<bool> {
    let exists: Option<i64> = conn
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type IN ('table','view') AND lower(name) = lower(?1) LIMIT 1",
            [table],
            |r| r.get(0),
        )
        .ok();
    Ok(exists.is_some())
}

fn sqlite_detect_storage(conn: &rusqlite::Connection, path: &str) -> (bool, bool) {
    let has_gpkg = conn
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type='table' AND name='gpkg_geometry_columns' LIMIT 1",
            [],
            |_| Ok(()),
        )
        .is_ok();
    let has_spatialite = conn
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type='table' AND name='geometry_columns' LIMIT 1",
            [],
            |_| Ok(()),
        )
        .is_ok();
    let is_gpkg_ext = path.to_ascii_lowercase().ends_with(".gpkg");
    (has_gpkg || (is_gpkg_ext && !has_spatialite), has_spatialite)
}

fn sqlite_load_spatial_table(
    path: &str,
    schema: &str,
    table: &str,
    geom_col_opt: Option<&str>,
    limit: usize,
) -> Result<LoadedSpatialLayer> {
    let conn = open_sqlite_rw(path, true)?;
    if !sqlite_table_exists(&conn, table)? {
        return Err(DbError::Query(format!("SQLite 表 '{table}' 不存在。")));
    }

    let escaped = table.replace('"', "\"\"");
    let mut pragma_stmt = conn.prepare(&format!("PRAGMA table_info(\"{escaped}\")"))?;
    let pragma_rows: Vec<(String, String, bool, bool, Option<String>)> = pragma_stmt
        .query_map([], |r| {
            let notnull: i64 = r.get(3)?;
            let pk: i64 = r.get(5)?;
            let dflt: Option<String> = r.get(4)?;
            Ok((
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?.unwrap_or_else(|| "TEXT".into()),
                notnull == 0 && pk == 0,
                pk > 0,
                dflt,
            ))
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;

    let pk_cols: Vec<String> = pragma_rows
        .iter()
        .filter(|r| r.3)
        .map(|r| r.0.clone())
        .collect();

    // Check spatial metadata tables
    let mut meta_geom_cols: Vec<(String, Option<i32>)> = Vec::new();
    if let Ok(mut stmt) = conn.prepare(
        "SELECT column_name, srs_id FROM gpkg_geometry_columns WHERE lower(table_name) = lower(?1)",
    ) {
        if let Ok(rows) = stmt.query_map([table], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, Option<i32>>(1)?))
        }) {
            for item in rows.flatten() {
                meta_geom_cols.push(item);
            }
        }
    }
    if meta_geom_cols.is_empty() {
        if let Ok(mut stmt) = conn.prepare(
            "SELECT f_geometry_column, srid FROM geometry_columns WHERE lower(f_table_name) = lower(?1)",
        ) {
            if let Ok(rows) = stmt.query_map([table], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, Option<i32>>(1)?))
            }) {
                for item in rows.flatten() {
                    meta_geom_cols.push(item);
                }
            }
        }
    }

    let mut available_geom_cols: Vec<String> = meta_geom_cols.iter().map(|(c, _)| c.clone()).collect();
    if available_geom_cols.is_empty() {
        for (name, dtype, _, _, _) in &pragma_rows {
            let up = dtype.to_ascii_uppercase();
            let lname = name.to_ascii_lowercase();
            if up.contains("GEOM")
                || up.contains("POINT")
                || up.contains("LINE")
                || up.contains("POLY")
                || up == "BLOB"
                || lname == "geom"
                || lname == "geometry"
                || lname == "wkb_geometry"
                || lname == "the_geom"
            {
                available_geom_cols.push(name.clone());
            }
        }
    }

    if available_geom_cols.is_empty() {
        return Err(DbError::Query(format!(
            "SQLite 表 '{table}' 未检测到空间几何列。"
        )));
    }

    let geom_col = match geom_col_opt {
        Some(req_col) if available_geom_cols.iter().any(|c| c.eq_ignore_ascii_case(req_col)) => {
            available_geom_cols
                .iter()
                .find(|c| c.eq_ignore_ascii_case(req_col))
                .cloned()
                .unwrap()
        }
        Some(req_col) if pragma_rows.iter().any(|r| r.0.eq_ignore_ascii_case(req_col)) => {
            req_col.to_string()
        }
        Some(req_col) => {
            return Err(DbError::Query(format!(
                "表 '{table}' 中不存在几何列 '{req_col}'。"
            )));
        }
        None => available_geom_cols[0].clone(),
    };

    let meta_srid = meta_geom_cols
        .iter()
        .find(|(c, _)| c.eq_ignore_ascii_case(&geom_col))
        .and_then(|(_, s)| *s)
        .filter(|&s| s > 0);

    let single_int_pk = pk_cols.len() == 1
        && pragma_rows
            .iter()
            .find(|r| r.0 == pk_cols[0])
            .is_some_and(|r| r.1.eq_ignore_ascii_case("INTEGER"));

    let fields: Vec<SpatialEditFieldDef> = pragma_rows
        .iter()
        .filter(|r| !r.0.eq_ignore_ascii_case(&geom_col))
        .map(|(name, dtype, nullable, is_pk, dflt)| SpatialEditFieldDef {
            name: name.clone(),
            data_type: map_db_type_to_field_type(dtype),
            nullable: *nullable,
            default_value: dflt.as_ref().map(|s| Value::String(s.clone())),
            width: None,
            primary_key: *is_pk,
            auto_generated: *is_pk && single_int_pk,
        })
        .collect();

    let query_cols: Vec<String> = pragma_rows.iter().map(|r| r.0.clone()).collect();
    let select_list = query_cols
        .iter()
        .map(|c| quote_ident(DatabaseEngine::Sqlite, c))
        .collect::<Vec<_>>()
        .join(", ");
    let q_table = quote_qualified(DatabaseEngine::Sqlite, schema, table);
    let sql = format!("SELECT {select_list} FROM {q_table}");
    let mut stmt = conn.prepare(&sql)?;
    let geom_idx = query_cols
        .iter()
        .position(|c| c.eq_ignore_ascii_case(&geom_col))
        .ok_or_else(|| DbError::Query("无法定位几何列索引".into()))?;

    let mut rows_iter = stmt.query([])?;
    let mut features = Vec::new();
    let mut omitted_rows = 0usize;
    let mut detected_srid = meta_srid;

    while let Some(row) = rows_iter.next()? {
        if features.len() >= limit {
            omitted_rows += 1;
            continue;
        }
        let geom_ref = row.get_ref(geom_idx)?;
        let decoded = match geom_ref {
            rusqlite::types::ValueRef::Null => None,
            rusqlite::types::ValueRef::Blob(b) => decode_geometry_bytes(b),
            rusqlite::types::ValueRef::Text(b) => {
                let s = String::from_utf8_lossy(b);
                decode_geometry_text(&s)
            }
            _ => None,
        };
        let (geom_val, row_srid) = match decoded {
            Some((g, s)) => (Some(g), s),
            None => (None, None),
        };
        if detected_srid.is_none() {
            detected_srid = row_srid;
        }
        let mut props = Map::new();
        for (i, col_name) in query_cols.iter().enumerate() {
            if i == geom_idx {
                continue;
            }
            props.insert(col_name.clone(), sqlite_value_ref_to_json(row.get_ref(i)?));
        }
        let pk_values = extract_pk_map(&pk_cols, &props);
        let client_id = make_client_id(features.len());
        features.push(SpatialEditFeature {
            client_id,
            primary_key_values: pk_values,
            geometry: geom_val,
            properties: props,
        });
    }

    let truncated = omitted_rows > 0;
    let mut warnings = Vec::new();
    if truncated {
        warnings.push(format!(
            "表 '{}' 记录数超过加载上限 {}，已截断省略 {} 行。",
            table, limit, omitted_rows
        ));
    }
    let geom_type = infer_geometry_type_from_features(&features);
    Ok(LoadedSpatialLayer {
        source_kind: "database_table".into(),
        engine: DatabaseEngine::Sqlite,
        schema: schema.to_string(),
        table: Some(table.to_string()),
        sql: None,
        geometry_column: geom_col,
        available_geometry_columns: available_geom_cols,
        geometry_type: geom_type,
        srid: detected_srid.unwrap_or(4326),
        spatial_type: "geometry".into(),
        primary_keys: pk_cols,
        fields,
        features,
        truncated,
        omitted_rows,
        warnings,
    })
}

fn sqlite_load_spatial_query(
    path: &str,
    cleaned_sql: &str,
    geom_col_opt: Option<&str>,
    limit: usize,
) -> Result<LoadedSpatialLayer> {
    let conn = open_sqlite_rw(path, true)?;
    let wrapped = format!("SELECT * FROM ({cleaned_sql}) AS _dbstudio_src");
    let mut stmt = conn.prepare(&wrapped)?;
    let col_names: Vec<String> = crate::unique_columns(
        stmt.column_names().iter().map(|s| s.to_string()).collect(),
    );
    if col_names.is_empty() {
        return Err(DbError::Query("查询未返回任何列。".into()));
    }
    let mut rows_iter = stmt.query([])?;
    let mut raw_rows: Vec<Vec<(Option<(Value, Option<i32>)>, Value)>> = Vec::new();
    let mut omitted_rows = 0usize;
    let mut geom_hits = vec![0usize; col_names.len()];

    while let Some(row) = rows_iter.next()? {
        if raw_rows.len() >= limit {
            omitted_rows += 1;
            continue;
        }
        let mut row_cells = Vec::with_capacity(col_names.len());
        for i in 0..col_names.len() {
            let vref = row.get_ref(i)?;
            let decoded = match vref {
                rusqlite::types::ValueRef::Blob(b) => decode_geometry_bytes(b),
                rusqlite::types::ValueRef::Text(b) => {
                    decode_geometry_text(&String::from_utf8_lossy(b))
                }
                _ => None,
            };
            if decoded.is_some() {
                geom_hits[i] += 1;
            }
            row_cells.push((decoded, sqlite_value_ref_to_json(vref)));
        }
        raw_rows.push(row_cells);
    }

    let mut detected_geom_cols: Vec<String> = col_names
        .iter()
        .enumerate()
        .filter(|(i, _)| geom_hits[*i] > 0)
        .map(|(_, name)| name.clone())
        .collect();
    if detected_geom_cols.is_empty() && geom_col_opt.is_none() {
        for name in &col_names {
            let l = name.to_ascii_lowercase();
            if l == "geom" || l == "geometry" || l == "wkb_geometry" || l == "the_geom" || l == "shape" {
                detected_geom_cols.push(name.clone());
            }
        }
    }
    let (geom_col, available_geom_cols) =
        resolve_query_geometry_column(&col_names, detected_geom_cols, geom_col_opt)?;
    let geom_idx = col_names.iter().position(|n| n == &geom_col).unwrap();

    let mut detected_srid = None;
    let mut prop_rows = Vec::with_capacity(raw_rows.len());
    let mut features = Vec::with_capacity(raw_rows.len());
    for (idx, cells) in raw_rows.into_iter().enumerate() {
        let mut props = Map::new();
        let mut geom_val = None;
        for (i, (decoded, json_val)) in cells.into_iter().enumerate() {
            if i == geom_idx {
                if let Some((g, s)) = decoded {
                    if detected_srid.is_none() {
                        detected_srid = s;
                    }
                    geom_val = Some(g);
                }
            } else {
                props.insert(col_names[i].clone(), json_val);
            }
        }
        prop_rows.push(props.clone());
        features.push(SpatialEditFeature {
            client_id: make_client_id(idx),
            primary_key_values: None,
            geometry: geom_val,
            properties: props,
        });
    }

    let fields = infer_fields_from_rows(&col_names, &geom_col, &prop_rows);
    let truncated = omitted_rows > 0;
    let mut warnings = Vec::new();
    if truncated {
        warnings.push(format!(
            "查询结果超过加载上限 {}，已截断省略 {} 行。",
            limit, omitted_rows
        ));
    }
    let geom_type = infer_geometry_type_from_features(&features);
    Ok(LoadedSpatialLayer {
        source_kind: "database_query".into(),
        engine: DatabaseEngine::Sqlite,
        schema: "main".into(),
        table: None,
        sql: Some(cleaned_sql.to_string()),
        geometry_column: geom_col,
        available_geometry_columns: available_geom_cols,
        geometry_type: geom_type,
        srid: detected_srid.unwrap_or(4326),
        spatial_type: "geometry".into(),
        primary_keys: Vec::new(),
        fields,
        features,
        truncated,
        omitted_rows,
        warnings,
    })
}

fn sqlite_ensure_gpkg_metadata(conn: &rusqlite::Connection, srid: i32) -> Result<()> {
    conn.execute_batch(
        "PRAGMA application_id = 1196444487;
         PRAGMA user_version = 10300;
         CREATE TABLE IF NOT EXISTS gpkg_spatial_ref_sys (
             srs_name TEXT NOT NULL,
             srs_id INTEGER NOT NULL PRIMARY KEY,
             organization TEXT NOT NULL,
             organization_coordsys_id INTEGER NOT NULL,
             definition TEXT NOT NULL,
             description TEXT
         );
         CREATE TABLE IF NOT EXISTS gpkg_contents (
             table_name TEXT NOT NULL PRIMARY KEY,
             data_type TEXT NOT NULL,
             identifier TEXT UNIQUE,
             description TEXT DEFAULT '',
             last_change DATETIME NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
             min_x DOUBLE, min_y DOUBLE, max_x DOUBLE, max_y DOUBLE,
             srs_id INTEGER,
             FOREIGN KEY (srs_id) REFERENCES gpkg_spatial_ref_sys (srs_id)
         );
         CREATE TABLE IF NOT EXISTS gpkg_geometry_columns (
             table_name TEXT NOT NULL,
             column_name TEXT NOT NULL,
             geometry_type_name TEXT NOT NULL,
             srs_id INTEGER NOT NULL,
             z TINYINT NOT NULL,
             m TINYINT NOT NULL,
             PRIMARY KEY (table_name, column_name),
             FOREIGN KEY (table_name) REFERENCES gpkg_contents (table_name),
             FOREIGN KEY (srs_id) REFERENCES gpkg_spatial_ref_sys (srs_id)
         );",
    )?;
    for (name, id, org, org_id, def, desc) in [
        ("Undefined Cartesian SRS", -1, "NONE", -1, "undefined", "undefined"),
        ("Undefined geographic SRS", 0, "NONE", 0, "undefined", "undefined"),
        (
            "WGS 84 geodetic",
            4326,
            "EPSG",
            4326,
            "GEOGCS[\"WGS 84\",DATUM[\"WGS_1984\",SPHEROID[\"WGS 84\",6378137,298.257223563]],PRIMEM[\"Greenwich\",0],UNIT[\"degree\",0.0174532925199433]]",
            "WGS 84",
        ),
        (
            "WGS 84 / Pseudo-Mercator",
            3857,
            "EPSG",
            3857,
            "PROJCS[\"WGS 84 / Pseudo-Mercator\",GEOGCS[\"WGS 84\",DATUM[\"WGS_1984\",SPHEROID[\"WGS 84\",6378137,298.257223563]],PRIMEM[\"Greenwich\",0],UNIT[\"degree\",0.0174532925199433]],PROJECTION[\"Mercator_1SP\"],PARAMETER[\"central_meridian\",0],PARAMETER[\"scale_factor\",1],PARAMETER[\"false_easting\",0],PARAMETER[\"false_northing\",0],UNIT[\"metre\",1]]",
            "Web Mercator",
        ),
    ] {
        conn.execute(
            "INSERT OR IGNORE INTO gpkg_spatial_ref_sys (srs_name, srs_id, organization, organization_coordsys_id, definition, description) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            rusqlite::params![name, id, org, org_id, def, desc],
        )?;
    }
    if srid > 0 && srid != 4326 && srid != 3857 {
        conn.execute(
            "INSERT OR IGNORE INTO gpkg_spatial_ref_sys (srs_name, srs_id, organization, organization_coordsys_id, definition, description) VALUES (?1, ?2, 'EPSG', ?2, 'undefined', 'Custom SRS')",
            rusqlite::params![format!("EPSG:{srid}"), srid],
        )?;
    }
    Ok(())
}

fn sqlite_ensure_spatialite_metadata(conn: &rusqlite::Connection, srid: i32) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS spatial_ref_sys (
             srid INTEGER NOT NULL PRIMARY KEY,
             auth_name TEXT NOT NULL,
             auth_srid INTEGER NOT NULL,
             ref_sys_name TEXT NOT NULL DEFAULT 'Unknown',
             proj4text TEXT NOT NULL DEFAULT '',
             srtext TEXT NOT NULL DEFAULT 'Undefined'
         );
         CREATE TABLE IF NOT EXISTS geometry_columns (
             f_table_name TEXT NOT NULL,
             f_geometry_column TEXT NOT NULL,
             geometry_type INTEGER NOT NULL,
             coord_dimension INTEGER NOT NULL,
             srid INTEGER NOT NULL,
             spatial_index_enabled INTEGER NOT NULL DEFAULT 0,
             PRIMARY KEY (f_table_name, f_geometry_column)
         );",
    )?;
    if srid >= 0 {
        let name = if srid == 4326 {
            "WGS 84".to_string()
        } else if srid == 3857 {
            "WGS 84 / Pseudo-Mercator".to_string()
        } else {
            format!("EPSG:{srid}")
        };
        conn.execute(
            "INSERT OR IGNORE INTO spatial_ref_sys (srid, auth_name, auth_srid, ref_sys_name, proj4text, srtext) VALUES (?1, 'EPSG', ?1, ?2, '', 'Undefined')",
            rusqlite::params![srid, name],
        )?;
    }
    Ok(())
}

fn sqlite_save_new_table(path: &str, req: &SaveSpatialTableRequest) -> Result<SaveSpatialTableResult> {
    let mut conn = open_sqlite_rw(path, false)?;
    let exists = sqlite_table_exists(&conn, &req.table)?;
    if exists && !req.overwrite {
        return Err(DbError::Query(format!(
            "目标表 '{}' 已存在；若需覆盖请启用 overwrite 选项。",
            req.table
        )));
    }

    let (use_gpkg, _) = sqlite_detect_storage(&conn, path);
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;

    if exists && req.overwrite {
        let q_table = quote_ident(DatabaseEngine::Sqlite, &req.table);
        tx.execute(&format!("DROP TABLE IF EXISTS {q_table}"), [])?;
        if use_gpkg {
            let _ = tx.execute(
                "DELETE FROM gpkg_geometry_columns WHERE lower(table_name) = lower(?1)",
                [&req.table],
            );
            let _ = tx.execute(
                "DELETE FROM gpkg_contents WHERE lower(table_name) = lower(?1)",
                [&req.table],
            );
        } else {
            let _ = tx.execute(
                "DELETE FROM geometry_columns WHERE lower(f_table_name) = lower(?1)",
                [&req.table],
            );
        }
    }

    if use_gpkg {
        sqlite_ensure_gpkg_metadata(&tx, req.srid)?;
    } else {
        sqlite_ensure_spatialite_metadata(&tx, req.srid)?;
    }

    let has_pk_or_fid = req
        .fields
        .iter()
        .any(|f| f.primary_key || f.name.eq_ignore_ascii_case("fid"));
    let mut col_defs = Vec::new();
    if !has_pk_or_fid {
        col_defs.push("\"fid\" INTEGER PRIMARY KEY AUTOINCREMENT".to_string());
    }
    append_save_field_defs(DatabaseEngine::Sqlite, &req.fields, &mut col_defs);
    let q_geom = quote_ident(DatabaseEngine::Sqlite, &req.geometry_column);
    col_defs.push(format!("{q_geom} BLOB"));
    append_composite_pk_constraint(DatabaseEngine::Sqlite, &req.fields, &mut col_defs);

    let q_table = quote_ident(DatabaseEngine::Sqlite, &req.table);
    tx.execute(&format!("CREATE TABLE {q_table} ({})", col_defs.join(", ")), [])?;

    let insert_col_names: Vec<String> = req
        .fields
        .iter()
        .map(|f| f.name.clone())
        .chain(std::iter::once(req.geometry_column.clone()))
        .collect();
    let quoted_insert_cols: Vec<String> = insert_col_names
        .iter()
        .map(|c| quote_ident(DatabaseEngine::Sqlite, c))
        .collect();
    let placeholders: Vec<String> = (1..=insert_col_names.len()).map(|i| format!("?{i}")).collect();
    let insert_sql = format!(
        "INSERT INTO {q_table} ({}) VALUES ({})",
        quoted_insert_cols.join(", "),
        placeholders.join(", ")
    );

    let mut inserted_rows = 0usize;
    {
        let mut stmt = tx.prepare(&insert_sql)?;
        for feat in &req.features {
            let mut params: Vec<rusqlite::types::Value> = Vec::with_capacity(insert_col_names.len());
            for f in &req.fields {
                let val = feat.properties.get(&f.name).unwrap_or(&Value::Null);
                params.push(json_to_sqlite_val(val));
            }
            let geom_val = match &feat.geometry {
                Some(g) => {
                    let wkb = geojson_to_wkb(g)?;
                    let encoded = if use_gpkg {
                        encode_geopackage_geometry(&wkb, req.srid)?
                    } else {
                        encode_spatialite_geometry(&wkb, req.srid)?
                    };
                    rusqlite::types::Value::Blob(encoded)
                }
                None => rusqlite::types::Value::Null,
            };
            params.push(geom_val);
            stmt.execute(rusqlite::params_from_iter(params.iter()))?;
            inserted_rows += 1;
        }
    }

    if use_gpkg {
        let bbox = features_bbox(&req.features);
        let (min_x, min_y, max_x, max_y) = match bbox {
            Some(b) => (Some(b[0]), Some(b[1]), Some(b[2]), Some(b[3])),
            None => (None, None, None, None),
        };
        tx.execute(
            "INSERT INTO gpkg_contents (table_name, data_type, identifier, description, min_x, min_y, max_x, max_y, srs_id) VALUES (?1, 'features', ?1, '', ?2, ?3, ?4, ?5, ?6)",
            rusqlite::params![req.table, min_x, min_y, max_x, max_y, req.srid],
        )?;
        tx.execute(
            "INSERT INTO gpkg_geometry_columns (table_name, column_name, geometry_type_name, srs_id, z, m) VALUES (?1, ?2, ?3, ?4, 0, 0)",
            rusqlite::params![
                req.table,
                req.geometry_column,
                normalize_gpkg_geom_type(&req.geometry_type),
                req.srid
            ],
        )?;
    } else {
        tx.execute(
            "INSERT INTO geometry_columns (f_table_name, f_geometry_column, geometry_type, coord_dimension, srid, spatial_index_enabled) VALUES (?1, ?2, ?3, 2, ?4, 0)",
            rusqlite::params![
                req.table,
                req.geometry_column,
                spatialite_geom_type_code(&req.geometry_type),
                req.srid
            ],
        )?;
    }

    tx.commit()?;
    Ok(SaveSpatialTableResult {
        schema: if req.schema.trim().is_empty() {
            "main".into()
        } else {
            req.schema.clone()
        },
        table: req.table.clone(),
        geometry_column: req.geometry_column.clone(),
        srid: req.srid,
        inserted_rows,
    })
}

fn sqlite_write_back(path: &str, req: &WriteBackLayerDiffRequest) -> Result<WriteBackLayerDiffResult> {
    let mut conn = open_sqlite_rw(path, false)?;
    let (use_gpkg, has_spatialite) = sqlite_detect_storage(&conn, path);
    let table_is_gpkg = use_gpkg
        && conn
            .query_row(
                "SELECT 1 FROM gpkg_geometry_columns WHERE lower(table_name) = lower(?1) LIMIT 1",
                [&req.table],
                |_| Ok(()),
            )
            .is_ok();
    let table_is_spatialite = has_spatialite
        && conn
            .query_row(
                "SELECT 1 FROM geometry_columns WHERE lower(f_table_name) = lower(?1) LIMIT 1",
                [&req.table],
                |_| Ok(()),
            )
            .is_ok();

    let encode_geom = |geom: &Option<Value>| -> Result<rusqlite::types::Value> {
        match geom {
            None => Ok(rusqlite::types::Value::Null),
            Some(g) => {
                let wkb = geojson_to_wkb(g)?;
                if table_is_gpkg {
                    Ok(rusqlite::types::Value::Blob(encode_geopackage_geometry(&wkb, req.srid)?))
                } else if table_is_spatialite {
                    Ok(rusqlite::types::Value::Blob(encode_spatialite_geometry(&wkb, req.srid)?))
                } else {
                    Ok(rusqlite::types::Value::Text(g.to_string()))
                }
            }
        }
    };

    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let q_table = quote_ident(DatabaseEngine::Sqlite, &req.table);
    let pk_set: HashSet<&str> = req.primary_keys.iter().map(String::as_str).collect();
    let field_map: HashMap<&str, &SpatialEditFieldDef> =
        req.fields.iter().map(|f| (f.name.as_str(), f)).collect();

    // 1. Deletes
    let where_clause = req
        .primary_keys
        .iter()
        .enumerate()
        .map(|(i, pk)| format!("{} = ?{}", quote_ident(DatabaseEngine::Sqlite, pk), i + 1))
        .collect::<Vec<_>>()
        .join(" AND ");
    let delete_sql = format!("DELETE FROM {q_table} WHERE {where_clause}");
    let mut deleted = 0usize;
    for del in &req.deletes {
        let params: Vec<rusqlite::types::Value> = req
            .primary_keys
            .iter()
            .map(|pk| json_to_sqlite_val(del.primary_key_values.get(pk).unwrap_or(&Value::Null)))
            .collect();
        let affected = tx.execute(&delete_sql, rusqlite::params_from_iter(params.iter()))?;
        if affected != 1 {
            return Err(DbError::Query(format!(
                "SQLite DELETE 预期影响 1 行，实际影响 {affected} 行，已回滚事务。"
            )));
        }
        deleted += 1;
    }

    // 2. Updates
    let non_pk_fields: Vec<&SpatialEditFieldDef> = req
        .fields
        .iter()
        .filter(|f| !pk_set.contains(f.name.as_str()))
        .collect();
    let mut set_parts: Vec<String> = non_pk_fields
        .iter()
        .enumerate()
        .map(|(i, f)| format!("{} = ?{}", quote_ident(DatabaseEngine::Sqlite, &f.name), i + 1))
        .collect();
    let geom_param_idx = non_pk_fields.len() + 1;
    set_parts.push(format!(
        "{} = ?{geom_param_idx}",
        quote_ident(DatabaseEngine::Sqlite, &req.geometry_column)
    ));
    let upd_where = req
        .primary_keys
        .iter()
        .enumerate()
        .map(|(i, pk)| {
            format!(
                "{} = ?{}",
                quote_ident(DatabaseEngine::Sqlite, pk),
                geom_param_idx + 1 + i
            )
        })
        .collect::<Vec<_>>()
        .join(" AND ");
    let update_sql = format!(
        "UPDATE {q_table} SET {} WHERE {upd_where}",
        set_parts.join(", ")
    );
    let mut updated = 0usize;
    for upd in &req.updates {
        let mut params: Vec<rusqlite::types::Value> = Vec::new();
        for f in &non_pk_fields {
            let val = upd.properties.get(&f.name).unwrap_or(&Value::Null);
            params.push(json_to_sqlite_val(val));
        }
        params.push(encode_geom(&upd.geometry)?);
        let pk_map = upd.primary_key_values.as_ref().unwrap();
        for pk in &req.primary_keys {
            params.push(json_to_sqlite_val(pk_map.get(pk).unwrap_or(&Value::Null)));
        }
        let affected = tx.execute(&update_sql, rusqlite::params_from_iter(params.iter()))?;
        if affected != 1 {
            return Err(DbError::Query(format!(
                "SQLite UPDATE 预期影响 1 行，实际影响 {affected} 行，已回滚事务。"
            )));
        }
        updated += 1;
    }

    // 3. Inserts
    let mut inserted = 0usize;
    let mut refreshed_primary_keys = Vec::new();
    for ins in &req.inserts {
        let mut cols: Vec<String> = Vec::new();
        let mut params: Vec<rusqlite::types::Value> = Vec::new();
        let mut omitted_auto_pk: Option<String> = None;

        for pk in &req.primary_keys {
            let supplied = ins
                .primary_key_values
                .as_ref()
                .and_then(|m| m.get(pk))
                .or_else(|| ins.properties.get(pk));
            let is_auto = field_map.get(pk.as_str()).is_some_and(|f| f.auto_generated);
            if is_auto && matches!(supplied, None | Some(Value::Null)) {
                omitted_auto_pk = Some(pk.clone());
            } else if let Some(val) = supplied {
                if !req.fields.iter().any(|f| &f.name == pk) {
                    cols.push(pk.clone());
                    params.push(json_to_sqlite_val(val));
                }
            }
        }

        for f in &req.fields {
            if pk_set.contains(f.name.as_str()) {
                let supplied = ins
                    .primary_key_values
                    .as_ref()
                    .and_then(|m| m.get(&f.name))
                    .or_else(|| ins.properties.get(&f.name));
                if f.auto_generated && matches!(supplied, None | Some(Value::Null)) {
                    omitted_auto_pk = Some(f.name.clone());
                    continue;
                }
                cols.push(f.name.clone());
                params.push(json_to_sqlite_val(supplied.unwrap_or(&Value::Null)));
            } else {
                cols.push(f.name.clone());
                params.push(json_to_sqlite_val(
                    ins.properties.get(&f.name).unwrap_or(&Value::Null),
                ));
            }
        }
        cols.push(req.geometry_column.clone());
        params.push(encode_geom(&ins.geometry)?);

        let q_cols = cols
            .iter()
            .map(|c| quote_ident(DatabaseEngine::Sqlite, c))
            .collect::<Vec<_>>()
            .join(", ");
        let phs = (1..=cols.len())
            .map(|i| format!("?{i}"))
            .collect::<Vec<_>>()
            .join(", ");
        let sql = format!("INSERT INTO {q_table} ({q_cols}) VALUES ({phs})");
        let affected = tx.execute(&sql, rusqlite::params_from_iter(params.iter()))?;
        if affected != 1 {
            return Err(DbError::Query(format!(
                "SQLite INSERT 预期影响 1 行，实际影响 {affected} 行，已回滚事务。"
            )));
        }
        inserted += 1;

        let mut new_pk = Map::new();
        for pk in &req.primary_keys {
            if omitted_auto_pk.as_deref() == Some(pk.as_str()) {
                new_pk.insert(pk.clone(), Value::from(tx.last_insert_rowid()));
            } else if let Some(val) = ins
                .primary_key_values
                .as_ref()
                .and_then(|m| m.get(pk))
                .or_else(|| ins.properties.get(pk))
            {
                new_pk.insert(pk.clone(), val.clone());
            }
        }
        refreshed_primary_keys.push(RefreshedPrimaryKey {
            client_id: ins.client_id.clone(),
            primary_key_values: new_pk,
        });
    }

    tx.commit()?;
    Ok(WriteBackLayerDiffResult {
        inserted,
        updated,
        deleted,
        refreshed_primary_keys,
    })
}

// ============================================================================
// PostgreSQL / PostGIS Implementation
// ============================================================================

async fn pg_load_spatial_table(
    profile: &ConnectionProfile,
    schema: &str,
    table: &str,
    geom_col_opt: Option<&str>,
    limit: usize,
) -> Result<LoadedSpatialLayer> {
    let client = crate::postgres::connect_pg(profile).await?;
    let cols = list_columns(profile, schema, table).await?;
    if cols.is_empty() {
        return Err(DbError::Query(format!(
            "PostgreSQL 表 '{schema}.{table}' 不存在或未读取到字段。"
        )));
    }

    // Detect auto-generated columns (IDENTITY or nextval default)
    let auto_rows = client
        .query(
            "SELECT a.attname, \
                    (a.attidentity IN ('a', 'd') OR COALESCE(pg_get_expr(d.adbin, d.adrelid), '') ILIKE 'nextval(%') AS is_auto, \
                    pg_catalog.format_type(a.atttypid, a.atttypmod) AS fmt_type \
             FROM pg_attribute a \
             JOIN pg_class c ON c.oid = a.attrelid \
             JOIN pg_namespace n ON n.oid = c.relnamespace \
             LEFT JOIN pg_attrdef d ON d.adrelid = a.attrelid AND d.adnum = a.attnum \
             WHERE n.nspname = $1 AND c.relname = $2 AND a.attnum > 0 AND NOT a.attisdropped",
            &[&schema, &table],
        )
        .await?;
    let mut auto_map: HashMap<String, bool> = HashMap::new();
    let mut fmt_map: HashMap<String, String> = HashMap::new();
    for r in auto_rows {
        let name: String = r.get(0);
        let is_auto: bool = r.get(1);
        let fmt: String = r.get(2);
        auto_map.insert(name.clone(), is_auto);
        fmt_map.insert(name, fmt);
    }

    let available_geom_cols: Vec<String> = cols
        .iter()
        .filter(|c| {
            let fmt = fmt_map.get(&c.name).map(String::as_str).unwrap_or(&c.data_type);
            let low = fmt.to_ascii_lowercase();
            low.starts_with("geometry") || low.starts_with("geography") || is_pg_spatial_type(&c.data_type)
        })
        .map(|c| c.name.clone())
        .collect();

    if available_geom_cols.is_empty() {
        return Err(DbError::Query(format!(
            "PostgreSQL 表 '{schema}.{table}' 未检测到 geometry / geography 列。"
        )));
    }

    let geom_col = match geom_col_opt {
        Some(c) if available_geom_cols.iter().any(|x| x == c) => c.to_string(),
        Some(c) if cols.iter().any(|x| x.name == c) => c.to_string(),
        Some(c) => {
            return Err(DbError::Query(format!(
                "表 '{schema}.{table}' 中不存在几何列 '{c}'。"
            )));
        }
        None => available_geom_cols[0].clone(),
    };

    let geom_fmt = fmt_map
        .get(&geom_col)
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    let spatial_type = if geom_fmt.starts_with("geography") {
        "geography".to_string()
    } else {
        "geometry".to_string()
    };

    let pk_cols: Vec<String> = cols
        .iter()
        .filter(|c| c.primary_key)
        .map(|c| c.name.clone())
        .collect();

    let fields: Vec<SpatialEditFieldDef> = cols
        .iter()
        .filter(|c| c.name != geom_col)
        .map(|c| SpatialEditFieldDef {
            name: c.name.clone(),
            data_type: map_db_type_to_field_type(&c.data_type),
            nullable: c.nullable,
            default_value: c.default_value.as_ref().map(|s| Value::String(s.clone())),
            width: None,
            primary_key: c.primary_key,
            auto_generated: auto_map.get(&c.name).copied().unwrap_or(false),
        })
        .collect();

    let mut select_exprs: Vec<String> = Vec::new();
    let attr_cols: Vec<&ColumnInfo> = cols.iter().filter(|c| c.name != geom_col).collect();
    for c in &attr_cols {
        select_exprs.push(quote_ident(profile.engine, &c.name));
    }
    let q_geom = quote_ident(profile.engine, &geom_col);
    let geom_cast = if spatial_type == "geography" {
        format!("{q_geom}::geometry")
    } else {
        q_geom.clone()
    };
    select_exprs.push(format!("encode(ST_AsBinary({geom_cast}), 'hex') AS \"__dbstudio_geom_hex\""));
    select_exprs.push(format!("ST_SRID({geom_cast})::int AS \"__dbstudio_geom_srid\""));

    let q_table = quote_qualified(profile.engine, schema, table);
    let sql = format!(
        "SELECT {} FROM {q_table} LIMIT {}",
        select_exprs.join(", "),
        limit + 1
    );
    let messages = client.simple_query(&sql).await?;
    let mut raw_rows = Vec::new();
    let mut col_names = Vec::new();
    for msg in messages {
        if let tokio_postgres::SimpleQueryMessage::Row(row) = msg {
            if col_names.is_empty() {
                col_names = row.columns().iter().map(|c| c.name().to_string()).collect();
            }
            raw_rows.push(row);
        }
    }

    let truncated = raw_rows.len() > limit;
    let omitted_rows = if truncated {
        let count_sql = format!("SELECT COUNT(*)::bigint FROM {q_table}");
        let cnt_row = client.query_one(&count_sql, &[]).await?;
        let total: i64 = cnt_row.get(0);
        (total as usize).saturating_sub(limit)
    } else {
        0
    };

    let mut detected_srid = None;
    let mut features = Vec::with_capacity(raw_rows.len().min(limit));
    for (idx, row) in raw_rows.into_iter().take(limit).enumerate() {
        let mut props = Map::new();
        let mut geom_hex: Option<&str> = None;
        let mut row_srid: Option<i32> = None;
        for (i, cname) in col_names.iter().enumerate() {
            if cname == "__dbstudio_geom_hex" {
                geom_hex = row.get(i);
            } else if cname == "__dbstudio_geom_srid" {
                row_srid = row.get(i).and_then(|s| s.parse::<i32>().ok()).filter(|&v| v > 0);
            } else if let Some(fdef) = fields.iter().find(|f| &f.name == cname) {
                let val = match row.get(i) {
                    None => Value::Null,
                    Some(text) => parse_text_by_field_type(text, fdef.data_type),
                };
                props.insert(cname.clone(), val);
            }
        }
        if detected_srid.is_none() {
            detected_srid = row_srid;
        }
        let geom_val = geom_hex
            .and_then(hex_to_bytes)
            .and_then(|b| wkb_to_geojson(&b).ok())
            .map(|(g, _)| g);
        let pk_values = extract_pk_map(&pk_cols, &props);
        features.push(SpatialEditFeature {
            client_id: make_client_id(idx),
            primary_key_values: pk_values,
            geometry: geom_val,
            properties: props,
        });
    }

    let mut warnings = Vec::new();
    if truncated {
        warnings.push(format!(
            "表 '{schema}.{table}' 超过加载上限 {}，已截断省略 {} 行。",
            limit, omitted_rows
        ));
    }
    let geom_type = infer_geometry_type_from_features(&features);
    Ok(LoadedSpatialLayer {
        source_kind: "database_table".into(),
        engine: profile.engine,
        schema: schema.to_string(),
        table: Some(table.to_string()),
        sql: None,
        geometry_column: geom_col,
        available_geometry_columns: available_geom_cols,
        geometry_type: geom_type,
        srid: detected_srid.unwrap_or(4326),
        spatial_type,
        primary_keys: pk_cols,
        fields,
        features,
        truncated,
        omitted_rows,
        warnings,
    })
}

fn map_pg_type_to_field_type(ty: &tokio_postgres::types::Type) -> SpatialFieldType {
    use tokio_postgres::types::Type;
    if *ty == Type::INT2 || *ty == Type::INT4 {
        SpatialFieldType::Integer
    } else if *ty == Type::INT8 {
        SpatialFieldType::Integer64
    } else if *ty == Type::FLOAT4 || *ty == Type::FLOAT8 || *ty == Type::NUMERIC {
        SpatialFieldType::Real
    } else if *ty == Type::BOOL {
        SpatialFieldType::Boolean
    } else if *ty == Type::DATE {
        SpatialFieldType::Date
    } else if *ty == Type::TIMESTAMP || *ty == Type::TIMESTAMPTZ {
        SpatialFieldType::DateTime
    } else {
        match ty.name().to_ascii_lowercase().as_str() {
            "int2" | "int4" => SpatialFieldType::Integer,
            "int8" => SpatialFieldType::Integer64,
            "float4" | "float8" | "numeric" => SpatialFieldType::Real,
            "bool" => SpatialFieldType::Boolean,
            "date" => SpatialFieldType::Date,
            "timestamp" | "timestamptz" => SpatialFieldType::DateTime,
            _ => SpatialFieldType::String,
        }
    }
}

async fn pg_load_spatial_query(
    profile: &ConnectionProfile,
    cleaned_sql: &str,
    geom_col_opt: Option<&str>,
    limit: usize,
) -> Result<LoadedSpatialLayer> {
    let client = crate::postgres::connect_pg(profile).await?;
    let probe_sql = format!("SELECT * FROM ({cleaned_sql}) AS _dbstudio_src LIMIT 0");
    let stmt = client.prepare(&probe_sql).await?;
    let stmt_cols = stmt.columns();
    if stmt_cols.is_empty() {
        return Err(DbError::Query("查询未返回任何列。".into()));
    }
    let col_names: Vec<String> = crate::unique_columns(
        stmt_cols.iter().map(|c| c.name().to_string()).collect(),
    );
    let col_types: Vec<SpatialFieldType> = stmt_cols
        .iter()
        .map(|c| map_pg_type_to_field_type(c.type_()))
        .collect();

    let typed_geom_cols: Vec<(String, String)> = stmt_cols
        .iter()
        .enumerate()
        .filter_map(|(i, c)| {
            let tname = c.type_().name().to_ascii_lowercase();
            if tname == "geometry" || tname == "geography" {
                Some((col_names[i].clone(), tname))
            } else {
                None
            }
        })
        .collect();

    if let Some(c) = geom_col_opt {
        if !col_names.iter().any(|n| n.eq_ignore_ascii_case(c)) {
            return Err(DbError::Query(format!("查询结果中不存在几何列 '{c}'。")));
        }
    }

    let available_geom_cols: Vec<String> =
        typed_geom_cols.iter().map(|(n, _)| n.clone()).collect();

    if !available_geom_cols.is_empty()
        && geom_col_opt.is_none_or(|c| {
            available_geom_cols
                .iter()
                .any(|n| n.eq_ignore_ascii_case(c))
        })
    {
        let (geom_col, available_geom_cols) =
            resolve_query_geometry_column(&col_names, available_geom_cols, geom_col_opt)?;
        let spatial_type = typed_geom_cols
            .iter()
            .find(|(n, _)| n == &geom_col)
            .map(|(_, t)| t.clone())
            .unwrap_or_else(|| "geometry".into());

        let fields: Vec<SpatialEditFieldDef> = col_names
            .iter()
            .enumerate()
            .filter(|(_, c)| *c != &geom_col)
            .map(|(i, c)| SpatialEditFieldDef {
                name: c.clone(),
                data_type: col_types[i],
                nullable: true,
                default_value: None,
                width: None,
                primary_key: false,
                auto_generated: false,
            })
            .collect();
        let field_type_map: HashMap<&str, SpatialFieldType> = fields
            .iter()
            .map(|f| (f.name.as_str(), f.data_type))
            .collect();

        let mut select_exprs = Vec::new();
        for c in &col_names {
            if c != &geom_col {
                select_exprs.push(format!("_dbstudio_src.{}", quote_ident(profile.engine, c)));
            }
        }
        let q_g = quote_ident(profile.engine, &geom_col);
        let cast_expr = if spatial_type == "geography" {
            format!("_dbstudio_src.{q_g}::geometry")
        } else {
            format!("_dbstudio_src.{q_g}")
        };
        select_exprs.push(format!("encode(ST_AsBinary({cast_expr}), 'hex') AS \"__dbstudio_geom_hex\""));
        select_exprs.push(format!("ST_SRID({cast_expr})::int AS \"__dbstudio_geom_srid\""));

        let outer_sql = format!(
            "SELECT {} FROM ({cleaned_sql}) AS _dbstudio_src LIMIT {}",
            select_exprs.join(", "),
            limit + 1
        );
        let messages = client.simple_query(&outer_sql).await?;
        let mut raw_rows = Vec::new();
        let mut out_cols = Vec::new();
        for msg in messages {
            if let tokio_postgres::SimpleQueryMessage::Row(row) = msg {
                if out_cols.is_empty() {
                    out_cols = row.columns().iter().map(|c| c.name().to_string()).collect();
                }
                raw_rows.push(row);
            }
        }
        let truncated = raw_rows.len() > limit;
        let omitted_rows = if truncated {
            let cnt_row = client
                .query_one(
                    &format!("SELECT COUNT(*)::bigint FROM ({cleaned_sql}) AS _dbstudio_src"),
                    &[],
                )
                .await?;
            let total: i64 = cnt_row.get(0);
            (total as usize).saturating_sub(limit)
        } else {
            0
        };

        let mut detected_srid = None;
        let mut features = Vec::with_capacity(raw_rows.len().min(limit));
        for (idx, row) in raw_rows.into_iter().take(limit).enumerate() {
            let mut props = Map::new();
            let mut geom_hex: Option<&str> = None;
            let mut row_srid: Option<i32> = None;
            for (i, cname) in out_cols.iter().enumerate() {
                if cname == "__dbstudio_geom_hex" {
                    geom_hex = row.get(i);
                } else if cname == "__dbstudio_geom_srid" {
                    row_srid = row.get(i).and_then(|s| s.parse::<i32>().ok()).filter(|&v| v > 0);
                } else {
                    let ft = field_type_map
                        .get(cname.as_str())
                        .copied()
                        .unwrap_or(SpatialFieldType::String);
                    let val = match row.get(i) {
                        None => Value::Null,
                        Some(text) => parse_text_by_field_type(text, ft),
                    };
                    props.insert(cname.clone(), val);
                }
            }
            if detected_srid.is_none() {
                detected_srid = row_srid;
            }
            let geom_val = geom_hex
                .and_then(hex_to_bytes)
                .and_then(|b| wkb_to_geojson(&b).ok())
                .map(|(g, _)| g);
            features.push(SpatialEditFeature {
                client_id: make_client_id(idx),
                primary_key_values: None,
                geometry: geom_val,
                properties: props,
            });
        }
        let mut warnings = Vec::new();
        if truncated {
            warnings.push(format!(
                "查询结果超过加载上限 {}，已截断省略 {} 行。",
                limit, omitted_rows
            ));
        }
        let geom_type = infer_geometry_type_from_features(&features);
        return Ok(LoadedSpatialLayer {
            source_kind: "database_query".into(),
            engine: profile.engine,
            schema: "public".into(),
            table: None,
            sql: Some(cleaned_sql.to_string()),
            geometry_column: geom_col,
            available_geometry_columns: available_geom_cols,
            geometry_type: geom_type,
            srid: detected_srid.unwrap_or(4326),
            spatial_type,
            primary_keys: Vec::new(),
            fields,
            features,
            truncated,
            omitted_rows,
            warnings,
        });
    }

    // Fallback when query produces WKT/GeoJSON/hex WKB text columns
    let outer_sql = format!(
        "SELECT * FROM ({cleaned_sql}) AS _dbstudio_src LIMIT {}",
        limit + 1
    );
    let messages = client.simple_query(&outer_sql).await?;
    let mut raw_rows = Vec::new();
    for msg in messages {
        if let tokio_postgres::SimpleQueryMessage::Row(row) = msg {
            raw_rows.push(row);
        }
    }
    let truncated = raw_rows.len() > limit;
    let omitted_rows = if truncated {
        let cnt_row = client
            .query_one(
                &format!("SELECT COUNT(*)::bigint FROM ({cleaned_sql}) AS _dbstudio_src"),
                &[],
            )
            .await?;
        (cnt_row.get::<_, i64>(0) as usize).saturating_sub(limit)
    } else {
        0
    };

    let mut geom_hits = vec![0usize; col_names.len()];
    let mut decoded_rows = Vec::new();
    for row in raw_rows.into_iter().take(limit) {
        let mut cells = Vec::with_capacity(col_names.len());
        for i in 0..col_names.len() {
            let txt = row.get(i);
            let dec = txt.and_then(decode_geometry_text);
            if dec.is_some() {
                geom_hits[i] += 1;
            }
            let parsed_val = match txt {
                None => Value::Null,
                Some(s) => parse_text_by_field_type(s, col_types[i]),
            };
            cells.push((dec, parsed_val));
        }
        decoded_rows.push(cells);
    }

    let detected_geom_cols: Vec<String> = col_names
        .iter()
        .enumerate()
        .filter(|(i, _)| geom_hits[*i] > 0)
        .map(|(_, c)| c.clone())
        .collect();
    let (geom_col, available_geom_cols) =
        resolve_query_geometry_column(&col_names, detected_geom_cols, geom_col_opt)?;
    let geom_idx = col_names.iter().position(|n| n == &geom_col).unwrap();
    let fields: Vec<SpatialEditFieldDef> = col_names
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != geom_idx)
        .map(|(i, name)| SpatialEditFieldDef {
            name: name.clone(),
            data_type: col_types[i],
            nullable: true,
            default_value: None,
            width: None,
            primary_key: false,
            auto_generated: false,
        })
        .collect();
    let mut detected_srid = None;
    let mut features = Vec::with_capacity(decoded_rows.len());
    for (idx, cells) in decoded_rows.into_iter().enumerate() {
        let mut props = Map::new();
        let mut geom_val = None;
        for (i, (dec, jv)) in cells.into_iter().enumerate() {
            if i == geom_idx {
                if let Some((g, s)) = dec {
                    if detected_srid.is_none() {
                        detected_srid = s;
                    }
                    geom_val = Some(g);
                }
            } else {
                props.insert(col_names[i].clone(), jv);
            }
        }
        features.push(SpatialEditFeature {
            client_id: make_client_id(idx),
            primary_key_values: None,
            geometry: geom_val,
            properties: props,
        });
    }
    let mut warnings = Vec::new();
    if truncated {
        warnings.push(format!(
            "查询结果超过加载上限 {}，已截断省略 {} 行。",
            limit, omitted_rows
        ));
    }
    let geom_type = infer_geometry_type_from_features(&features);
    Ok(LoadedSpatialLayer {
        source_kind: "database_query".into(),
        engine: profile.engine,
        schema: "public".into(),
        table: None,
        sql: Some(cleaned_sql.to_string()),
        geometry_column: geom_col,
        available_geometry_columns: available_geom_cols,
        geometry_type: geom_type,
        srid: detected_srid.unwrap_or(4326),
        spatial_type: "geometry".into(),
        primary_keys: Vec::new(),
        fields,
        features,
        truncated,
        omitted_rows,
        warnings,
    })
}

fn parse_text_by_field_type(text: &str, ft: SpatialFieldType) -> Value {
    match ft {
        SpatialFieldType::Boolean => match text.to_ascii_lowercase().as_str() {
            "t" | "true" | "1" | "yes" => Value::Bool(true),
            "f" | "false" | "0" | "no" => Value::Bool(false),
            _ => Value::String(text.to_string()),
        },
        SpatialFieldType::Integer | SpatialFieldType::Integer64 => text
            .parse::<i64>()
            .map(Value::from)
            .unwrap_or_else(|_| Value::String(text.to_string())),
        SpatialFieldType::Real => text
            .parse::<f64>()
            .ok()
            .and_then(Number::from_f64)
            .map(Value::Number)
            .unwrap_or_else(|| Value::String(text.to_string())),
        _ => Value::String(text.to_string()),
    }
}

fn value_to_pg_text_param(v: &Value) -> Option<String> {
    match v {
        Value::Null => None,
        Value::Bool(b) => Some(if *b { "true" } else { "false" }.to_string()),
        Value::Number(n) => Some(n.to_string()),
        Value::String(s) => Some(s.clone()),
        Value::Array(_) | Value::Object(_) => Some(v.to_string()),
    }
}

async fn pg_save_new_table(
    profile: &ConnectionProfile,
    req: &SaveSpatialTableRequest,
) -> Result<SaveSpatialTableResult> {
    let schema = if req.schema.trim().is_empty() {
        "public"
    } else {
        req.schema.as_str()
    };
    let mut client = crate::postgres::connect_pg(profile).await?;
    let existing = client
        .query_opt(
            "SELECT 1 FROM information_schema.tables WHERE table_schema = $1 AND table_name = $2 LIMIT 1",
            &[&schema, &req.table],
        )
        .await?;
    if existing.is_some() && !req.overwrite {
        return Err(DbError::Query(format!(
            "目标表 '{schema}.{}' 已存在；若需覆盖请启用 overwrite 选项。",
            req.table
        )));
    }

    let tx = client.transaction().await?;
    let q_table = quote_qualified(profile.engine, schema, &req.table);
    if existing.is_some() && req.overwrite {
        tx.batch_execute(&format!("DROP TABLE IF EXISTS {q_table}"))
            .await?;
    }

    let has_pk_or_fid = req
        .fields
        .iter()
        .any(|f| f.primary_key || f.name.eq_ignore_ascii_case("fid"));
    let mut col_defs = Vec::new();
    if !has_pk_or_fid {
        col_defs.push("\"fid\" BIGSERIAL PRIMARY KEY".to_string());
    }
    let col_pg_types = append_save_field_defs(profile.engine, &req.fields, &mut col_defs);
    let spatial_type = req.spatial_type.as_deref().unwrap_or("geometry");
    let q_geom = quote_ident(profile.engine, &req.geometry_column);
    let geom_col_def = if spatial_type == "geography" {
        format!("{q_geom} geography(Geometry, {})", req.srid)
    } else {
        format!("{q_geom} geometry(Geometry, {})", req.srid)
    };
    col_defs.push(geom_col_def);
    append_composite_pk_constraint(profile.engine, &req.fields, &mut col_defs);

    tx.batch_execute(&format!("CREATE TABLE {q_table} ({})", col_defs.join(", ")))
        .await?;

    let insert_col_names: Vec<String> = req
        .fields
        .iter()
        .map(|f| quote_ident(profile.engine, &f.name))
        .chain(std::iter::once(q_geom.clone()))
        .collect();

    let mut inserted_rows = 0usize;
    for feat in &req.features {
        let mut owned_texts: Vec<Option<String>> = Vec::with_capacity(req.fields.len());
        let mut value_exprs: Vec<String> = Vec::with_capacity(req.fields.len() + 1);
        for (idx, f) in req.fields.iter().enumerate() {
            let v = feat.properties.get(&f.name).unwrap_or(&Value::Null);
            owned_texts.push(value_to_pg_text_param(v));
            let p_idx = idx + 1;
            value_exprs.push(format!("CAST(${p_idx} AS {})", col_pg_types[idx]));
        }
        let wkb_opt: Option<Vec<u8>> = match &feat.geometry {
            Some(g) => Some(geojson_to_wkb(g)?),
            None => None,
        };
        let wkb_idx = owned_texts.len() + 1;
        let srid_idx = owned_texts.len() + 2;
        if wkb_opt.is_some() {
            if spatial_type == "geography" {
                value_exprs.push(format!(
                    "ST_SetSRID(ST_GeomFromWKB(${wkb_idx}, ${srid_idx}), ${srid_idx})::geography"
                ));
            } else {
                value_exprs.push(format!("ST_GeomFromWKB(${wkb_idx}, ${srid_idx})"));
            }
        } else {
            value_exprs.push("NULL".to_string());
        }

        let sql = format!(
            "INSERT INTO {q_table} ({}) VALUES ({})",
            insert_col_names.join(", "),
            value_exprs.join(", ")
        );
        let srid_i32 = req.srid;
        let mut params: Vec<&(dyn tokio_postgres::types::ToSql + Sync)> =
            Vec::with_capacity(owned_texts.len() + 2);
        for t in &owned_texts {
            params.push(t);
        }
        if let Some(ref wkb) = wkb_opt {
            params.push(wkb);
            params.push(&srid_i32);
        }
        tx.execute(&sql, &params).await?;
        inserted_rows += 1;
    }

    if req.create_spatial_index {
        let idx_name = format!("idx_{}_{}", req.table, req.geometry_column);
        tx.batch_execute(&format!(
            "CREATE INDEX IF NOT EXISTS {} ON {q_table} USING GIST ({q_geom})",
            quote_ident(profile.engine, &idx_name)
        ))
        .await?;
    }

    tx.commit().await?;
    Ok(SaveSpatialTableResult {
        schema: schema.to_string(),
        table: req.table.clone(),
        geometry_column: req.geometry_column.clone(),
        srid: req.srid,
        inserted_rows,
    })
}

async fn pg_write_back(
    profile: &ConnectionProfile,
    req: &WriteBackLayerDiffRequest,
) -> Result<WriteBackLayerDiffResult> {
    let schema = if req.schema.trim().is_empty() {
        "public"
    } else {
        req.schema.as_str()
    };
    let mut client = crate::postgres::connect_pg(profile).await?;
    let col_rows = client
        .query(
            "SELECT a.attname, pg_catalog.format_type(a.atttypid, a.atttypmod) \
             FROM pg_attribute a \
             JOIN pg_class c ON c.oid = a.attrelid \
             JOIN pg_namespace n ON n.oid = c.relnamespace \
             WHERE n.nspname = $1 AND c.relname = $2 AND a.attnum > 0 AND NOT a.attisdropped",
            &[&schema, &req.table],
        )
        .await?;
    let mut col_types: HashMap<String, String> = HashMap::new();
    for r in col_rows {
        col_types.insert(r.get::<_, String>(0), r.get::<_, String>(1));
    }

    let tx = client.transaction().await?;
    let q_table = quote_qualified(profile.engine, schema, &req.table);
    let pk_set: HashSet<&str> = req.primary_keys.iter().map(String::as_str).collect();
    let field_map: HashMap<&str, &SpatialEditFieldDef> =
        req.fields.iter().map(|f| (f.name.as_str(), f)).collect();
    let spatial_type = req.spatial_type.as_deref().unwrap_or("geometry");

    // 1. Deletes
    let mut deleted = 0usize;
    for del in &req.deletes {
        let mut owned_texts = Vec::with_capacity(req.primary_keys.len());
        let mut preds = Vec::with_capacity(req.primary_keys.len());
        for (i, pk) in req.primary_keys.iter().enumerate() {
            let v = del.primary_key_values.get(pk).unwrap_or(&Value::Null);
            owned_texts.push(value_to_pg_text_param(v));
            let cast_ty = col_types.get(pk).map(String::as_str).unwrap_or("text");
            preds.push(format!(
                "{} = CAST(${} AS {cast_ty})",
                quote_ident(profile.engine, pk),
                i + 1
            ));
        }
        let sql = format!("DELETE FROM {q_table} WHERE {}", preds.join(" AND "));
        let params: Vec<&(dyn tokio_postgres::types::ToSql + Sync)> =
            owned_texts.iter().map(|t| t as _).collect();
        let affected = tx.execute(&sql, &params).await?;
        if affected != 1 {
            return Err(DbError::Query(format!(
                "PostgreSQL DELETE 预期影响 1 行，实际影响 {affected} 行，已回滚事务。"
            )));
        }
        deleted += 1;
    }

    // 2. Updates
    let non_pk_fields: Vec<&SpatialEditFieldDef> = req
        .fields
        .iter()
        .filter(|f| !pk_set.contains(f.name.as_str()))
        .collect();
    let mut updated = 0usize;
    for upd in &req.updates {
        let mut owned_texts: Vec<Option<String>> = Vec::new();
        let mut sets: Vec<String> = Vec::new();
        for f in &non_pk_fields {
            let v = upd.properties.get(&f.name).unwrap_or(&Value::Null);
            owned_texts.push(value_to_pg_text_param(v));
            let p_idx = owned_texts.len();
            let cast_ty = col_types
                .get(&f.name)
                .map(String::as_str)
                .unwrap_or("text");
            sets.push(format!(
                "{} = CAST(${p_idx} AS {cast_ty})",
                quote_ident(profile.engine, &f.name)
            ));
        }
        let wkb_opt: Option<Vec<u8>> = match &upd.geometry {
            Some(g) => Some(geojson_to_wkb(g)?),
            None => None,
        };
        let q_geom = quote_ident(profile.engine, &req.geometry_column);
        let mut param_cursor = owned_texts.len();
        if wkb_opt.is_some() {
            let wkb_idx = param_cursor + 1;
            let srid_idx = param_cursor + 2;
            param_cursor += 2;
            if spatial_type == "geography" {
                sets.push(format!(
                    "{q_geom} = ST_SetSRID(ST_GeomFromWKB(${wkb_idx}, ${srid_idx}), ${srid_idx})::geography"
                ));
            } else {
                sets.push(format!("{q_geom} = ST_GeomFromWKB(${wkb_idx}, ${srid_idx})"));
            }
        } else {
            sets.push(format!("{q_geom} = NULL"));
        }

        let mut pk_texts: Vec<Option<String>> = Vec::with_capacity(req.primary_keys.len());
        let mut preds = Vec::with_capacity(req.primary_keys.len());
        let pk_map = upd.primary_key_values.as_ref().unwrap();
        for pk in &req.primary_keys {
            pk_texts.push(value_to_pg_text_param(pk_map.get(pk).unwrap_or(&Value::Null)));
            param_cursor += 1;
            let cast_ty = col_types.get(pk).map(String::as_str).unwrap_or("text");
            preds.push(format!(
                "{} = CAST(${param_cursor} AS {cast_ty})",
                quote_ident(profile.engine, pk)
            ));
        }

        let sql = format!(
            "UPDATE {q_table} SET {} WHERE {}",
            sets.join(", "),
            preds.join(" AND ")
        );
        let srid_i32 = req.srid;
        let mut params: Vec<&(dyn tokio_postgres::types::ToSql + Sync)> = Vec::new();
        for t in &owned_texts {
            params.push(t);
        }
        if let Some(ref wkb) = wkb_opt {
            params.push(wkb);
            params.push(&srid_i32);
        }
        for t in &pk_texts {
            params.push(t);
        }
        let affected = tx.execute(&sql, &params).await?;
        if affected != 1 {
            return Err(DbError::Query(format!(
                "PostgreSQL UPDATE 预期影响 1 行，实际影响 {affected} 行，已回滚事务。"
            )));
        }
        updated += 1;
    }

    // 3. Inserts
    let mut inserted = 0usize;
    let mut refreshed_primary_keys = Vec::new();
    let returning_list = req
        .primary_keys
        .iter()
        .map(|pk| format!("{}::text", quote_ident(profile.engine, pk)))
        .collect::<Vec<_>>()
        .join(", ");

    for ins in &req.inserts {
        let mut cols: Vec<String> = Vec::new();
        let mut owned_texts: Vec<Option<String>> = Vec::new();
        let mut exprs: Vec<String> = Vec::new();

        for pk in &req.primary_keys {
            if !req.fields.iter().any(|f| &f.name == pk) {
                let supplied = ins
                    .primary_key_values
                    .as_ref()
                    .and_then(|m| m.get(pk))
                    .or_else(|| ins.properties.get(pk));
                let is_auto = field_map.get(pk.as_str()).is_some_and(|f| f.auto_generated);
                if !(is_auto && matches!(supplied, None | Some(Value::Null))) {
                    cols.push(quote_ident(profile.engine, pk));
                    owned_texts.push(value_to_pg_text_param(supplied.unwrap_or(&Value::Null)));
                    let cast_ty = col_types.get(pk).map(String::as_str).unwrap_or("text");
                    exprs.push(format!("CAST(${} AS {cast_ty})", owned_texts.len()));
                }
            }
        }
        for f in &req.fields {
            if pk_set.contains(f.name.as_str()) {
                let supplied = ins
                    .primary_key_values
                    .as_ref()
                    .and_then(|m| m.get(&f.name))
                    .or_else(|| ins.properties.get(&f.name));
                if f.auto_generated && matches!(supplied, None | Some(Value::Null)) {
                    continue;
                }
                cols.push(quote_ident(profile.engine, &f.name));
                owned_texts.push(value_to_pg_text_param(supplied.unwrap_or(&Value::Null)));
                let cast_ty = col_types.get(&f.name).map(String::as_str).unwrap_or("text");
                exprs.push(format!("CAST(${} AS {cast_ty})", owned_texts.len()));
            } else {
                cols.push(quote_ident(profile.engine, &f.name));
                owned_texts.push(value_to_pg_text_param(
                    ins.properties.get(&f.name).unwrap_or(&Value::Null),
                ));
                let cast_ty = col_types.get(&f.name).map(String::as_str).unwrap_or("text");
                exprs.push(format!("CAST(${} AS {cast_ty})", owned_texts.len()));
            }
        }

        let wkb_opt: Option<Vec<u8>> = match &ins.geometry {
            Some(g) => Some(geojson_to_wkb(g)?),
            None => None,
        };
        cols.push(quote_ident(profile.engine, &req.geometry_column));
        if wkb_opt.is_some() {
            let wkb_idx = owned_texts.len() + 1;
            let srid_idx = owned_texts.len() + 2;
            if spatial_type == "geography" {
                exprs.push(format!(
                    "ST_SetSRID(ST_GeomFromWKB(${wkb_idx}, ${srid_idx}), ${srid_idx})::geography"
                ));
            } else {
                exprs.push(format!("ST_GeomFromWKB(${wkb_idx}, ${srid_idx})"));
            }
        } else {
            exprs.push("NULL".to_string());
        }

        let sql = format!(
            "INSERT INTO {q_table} ({}) VALUES ({}) RETURNING {returning_list}",
            cols.join(", "),
            exprs.join(", ")
        );
        let srid_i32 = req.srid;
        let mut params: Vec<&(dyn tokio_postgres::types::ToSql + Sync)> = Vec::new();
        for t in &owned_texts {
            params.push(t);
        }
        if let Some(ref wkb) = wkb_opt {
            params.push(wkb);
            params.push(&srid_i32);
        }
        let ret_row = tx.query_one(&sql, &params).await?;
        let mut new_pk = Map::new();
        for (i, pk) in req.primary_keys.iter().enumerate() {
            let txt: Option<String> = ret_row.get(i);
            let ft = field_map
                .get(pk.as_str())
                .map(|f| f.data_type)
                .unwrap_or(SpatialFieldType::Integer64);
            let val = txt
                .map(|s| parse_text_by_field_type(&s, ft))
                .unwrap_or(Value::Null);
            new_pk.insert(pk.clone(), val);
        }
        refreshed_primary_keys.push(RefreshedPrimaryKey {
            client_id: ins.client_id.clone(),
            primary_key_values: new_pk,
        });
        inserted += 1;
    }

    tx.commit().await?;
    Ok(WriteBackLayerDiffResult {
        inserted,
        updated,
        deleted,
        refreshed_primary_keys,
    })
}

// ============================================================================
// MySQL / MariaDB Implementation
// ============================================================================

async fn mysql_supports_axis_order(conn: &mut mysql_async::Conn, engine: DatabaseEngine) -> bool {
    use mysql_async::prelude::*;
    if engine == DatabaseEngine::Mariadb {
        return false;
    }
    let ver: Option<String> = conn.query_first("SELECT VERSION()").await.ok().flatten();
    if let Some(v) = ver {
        let low = v.to_ascii_lowercase();
        if low.contains("mariadb") {
            return false;
        }
        let major = v
            .split('.')
            .next()
            .and_then(|s| s.parse::<u32>().ok())
            .unwrap_or(0);
        return major >= 8;
    }
    false
}

fn myval_to_json(v: mysql_async::Value) -> Value {
    match v {
        mysql_async::Value::NULL => Value::Null,
        mysql_async::Value::Bytes(b) => match String::from_utf8(b) {
            Ok(s) => Value::String(s),
            Err(e) => Value::String(format!("0x{}", bytes_to_hex(e.as_bytes()))),
        },
        mysql_async::Value::Int(i) => Value::from(i),
        mysql_async::Value::UInt(u) => Value::from(u),
        mysql_async::Value::Float(f) => Number::from_f64(f as f64).map(Value::Number).unwrap_or(Value::Null),
        mysql_async::Value::Double(d) => Number::from_f64(d).map(Value::Number).unwrap_or(Value::Null),
        mysql_async::Value::Date(y, m, d, h, min, s, us) => {
            if h == 0 && min == 0 && s == 0 && us == 0 {
                Value::String(format!("{y:04}-{m:02}-{d:02}"))
            } else {
                Value::String(format!("{y:04}-{m:02}-{d:02} {h:02}:{min:02}:{s:02}"))
            }
        }
        mysql_async::Value::Time(neg, days, h, min, s, _us) => {
            let sign = if neg { "-" } else { "" };
            Value::String(format!("{sign}{}:{min:02}:{s:02}", days * 24 + h as u32))
        }
    }
}

fn json_to_myval(v: &Value) -> mysql_async::Value {
    match v {
        Value::Null => mysql_async::Value::NULL,
        Value::Bool(b) => mysql_async::Value::Int(if *b { 1 } else { 0 }),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                mysql_async::Value::Int(i)
            } else if let Some(u) = n.as_u64() {
                mysql_async::Value::UInt(u)
            } else if let Some(f) = n.as_f64() {
                mysql_async::Value::Double(f)
            } else {
                mysql_async::Value::Bytes(n.to_string().into_bytes())
            }
        }
        Value::String(s) => mysql_async::Value::Bytes(s.as_bytes().to_vec()),
        Value::Array(_) | Value::Object(_) => mysql_async::Value::Bytes(v.to_string().into_bytes()),
    }
}

async fn mysql_load_spatial_table(
    profile: &ConnectionProfile,
    schema: &str,
    table: &str,
    geom_col_opt: Option<&str>,
    limit: usize,
) -> Result<LoadedSpatialLayer> {
    use mysql_async::prelude::*;
    if schema.trim().is_empty() {
        return Err(DbError::Query("MySQL/MariaDB 需要指定数据库（schema）名。".into()));
    }
    let (pool, mut conn) = crate::mysql::connect_mysql(profile).await?;
    let axis_order = mysql_supports_axis_order(&mut conn, profile.engine).await;

    let col_meta: Vec<(String, String, String, String, Option<String>, String)> = conn
        .exec(
            "SELECT COLUMN_NAME, DATA_TYPE, IS_NULLABLE, COLUMN_KEY, COLUMN_DEFAULT, EXTRA \
             FROM information_schema.COLUMNS \
             WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ? ORDER BY ORDINAL_POSITION",
            (schema, table),
        )
        .await
        .map_err(|e| DbError::Query(e.to_string()))?;

    if col_meta.is_empty() {
        drop(conn);
        let _ = pool.disconnect().await;
        return Err(DbError::Query(format!(
            "MySQL/MariaDB 表 '{schema}.{table}' 不存在或无字段。"
        )));
    }

    let available_geom_cols: Vec<String> = col_meta
        .iter()
        .filter(|(_, dt, _, _, _, _)| is_mysql_spatial_type(dt))
        .map(|(name, _, _, _, _, _)| name.clone())
        .collect();
    if available_geom_cols.is_empty() {
        drop(conn);
        let _ = pool.disconnect().await;
        return Err(DbError::Query(format!(
            "MySQL/MariaDB 表 '{schema}.{table}' 未检测到空间列。"
        )));
    }

    let geom_col = match geom_col_opt {
        Some(c) if available_geom_cols.iter().any(|x| x.eq_ignore_ascii_case(c)) => {
            available_geom_cols
                .iter()
                .find(|x| x.eq_ignore_ascii_case(c))
                .cloned()
                .unwrap()
        }
        Some(c) if col_meta.iter().any(|(n, _, _, _, _, _)| n.eq_ignore_ascii_case(c)) => {
            c.to_string()
        }
        Some(c) => {
            drop(conn);
            let _ = pool.disconnect().await;
            return Err(DbError::Query(format!(
                "表 '{schema}.{table}' 中不存在几何列 '{c}'。"
            )));
        }
        None => available_geom_cols[0].clone(),
    };

    let pk_cols: Vec<String> = col_meta
        .iter()
        .filter(|(_, _, _, key, _, _)| key == "PRI")
        .map(|(name, _, _, _, _, _)| name.clone())
        .collect();

    let fields: Vec<SpatialEditFieldDef> = col_meta
        .iter()
        .filter(|(name, _, _, _, _, _)| !name.eq_ignore_ascii_case(&geom_col))
        .map(|(name, dt, nullable, key, dflt, extra)| SpatialEditFieldDef {
            name: name.clone(),
            data_type: map_db_type_to_field_type(dt),
            nullable: nullable == "YES",
            default_value: dflt.as_ref().map(|s| Value::String(s.clone())),
            width: None,
            primary_key: key == "PRI",
            auto_generated: extra.to_ascii_lowercase().contains("auto_increment"),
        })
        .collect();

    let attr_names: Vec<String> = col_meta
        .iter()
        .filter(|(name, _, _, _, _, _)| !name.eq_ignore_ascii_case(&geom_col))
        .map(|(name, _, _, _, _, _)| name.clone())
        .collect();
    let mut select_exprs: Vec<String> = attr_names
        .iter()
        .map(|c| quote_ident(profile.engine, c))
        .collect();
    let q_geom = quote_ident(profile.engine, &geom_col);
    let wkb_expr = if axis_order {
        format!("HEX(ST_AsWKB({q_geom}, 'axis-order=long-lat'))")
    } else {
        format!("HEX(ST_AsWKB({q_geom}))")
    };
    select_exprs.push(format!("{wkb_expr} AS `__dbstudio_geom_hex`"));
    select_exprs.push(format!("ST_SRID({q_geom}) AS `__dbstudio_geom_srid`"));

    let q_table = quote_qualified(profile.engine, schema, table);
    let sql = format!(
        "SELECT {} FROM {q_table} LIMIT {}",
        select_exprs.join(", "),
        limit + 1
    );
    let rows: Vec<mysql_async::Row> = conn
        .query(&sql)
        .await
        .map_err(|e| DbError::Query(e.to_string()))?;

    let truncated = rows.len() > limit;
    let omitted_rows = if truncated {
        let total: Option<u64> = conn
            .query_first(&format!("SELECT COUNT(*) FROM {q_table}"))
            .await
            .map_err(|e| DbError::Query(e.to_string()))?;
        (total.unwrap_or(0) as usize).saturating_sub(limit)
    } else {
        0
    };

    drop(conn);
    let _ = pool.disconnect().await;

    let mut detected_srid = None;
    let mut features = Vec::with_capacity(rows.len().min(limit));
    for (idx, mut row) in rows.into_iter().take(limit).enumerate() {
        let mut props = Map::new();
        for (i, attr) in attr_names.iter().enumerate() {
            let v = row.take(i).unwrap_or(mysql_async::Value::NULL);
            props.insert(attr.clone(), myval_to_json(v));
        }
        let hex_val = row.take(attr_names.len()).unwrap_or(mysql_async::Value::NULL);
        let srid_val = row
            .take(attr_names.len() + 1)
            .unwrap_or(mysql_async::Value::NULL);
        let row_srid = match srid_val {
            mysql_async::Value::Int(i) if i > 0 => Some(i as i32),
            mysql_async::Value::UInt(u) if u > 0 => Some(u as i32),
            _ => None,
        };
        if detected_srid.is_none() {
            detected_srid = row_srid;
        }
        let geom_val = match myval_to_json(hex_val) {
            Value::String(hex) => hex_to_bytes(&hex)
                .and_then(|b| wkb_to_geojson(&b).ok())
                .map(|(g, _)| g),
            _ => None,
        };
        let pk_values = extract_pk_map(&pk_cols, &props);
        features.push(SpatialEditFeature {
            client_id: make_client_id(idx),
            primary_key_values: pk_values,
            geometry: geom_val,
            properties: props,
        });
    }

    let mut warnings = Vec::new();
    if truncated {
        warnings.push(format!(
            "表 '{schema}.{table}' 超过加载上限 {}，已截断省略 {} 行。",
            limit, omitted_rows
        ));
    }
    let geom_type = infer_geometry_type_from_features(&features);
    Ok(LoadedSpatialLayer {
        source_kind: "database_table".into(),
        engine: profile.engine,
        schema: schema.to_string(),
        table: Some(table.to_string()),
        sql: None,
        geometry_column: geom_col,
        available_geometry_columns: available_geom_cols,
        geometry_type: geom_type,
        srid: detected_srid.unwrap_or(4326),
        spatial_type: "geometry".into(),
        primary_keys: pk_cols,
        fields,
        features,
        truncated,
        omitted_rows,
        warnings,
    })
}

async fn mysql_load_spatial_query(
    profile: &ConnectionProfile,
    cleaned_sql: &str,
    geom_col_opt: Option<&str>,
    limit: usize,
) -> Result<LoadedSpatialLayer> {
    use mysql_async::prelude::*;
    let (pool, mut conn) = crate::mysql::connect_mysql(profile).await?;
    let wrapped = format!(
        "SELECT * FROM ({cleaned_sql}) AS _dbstudio_src LIMIT {}",
        limit + 1
    );
    let mut result = conn
        .query_iter(&wrapped)
        .await
        .map_err(|e| DbError::Query(e.to_string()))?;
    let col_names: Vec<String> = crate::unique_columns(
        result
            .columns()
            .as_ref()
            .map(|cols| cols.iter().map(|c| c.name_str().to_string()).collect())
            .unwrap_or_default(),
    );
    let is_geom_col_type: Vec<bool> = result
        .columns()
        .as_ref()
        .map(|cols| {
            cols.iter()
                .map(|c| c.column_type() == mysql_async::consts::ColumnType::MYSQL_TYPE_GEOMETRY)
                .collect()
        })
        .unwrap_or_default();
    let rows: Vec<mysql_async::Row> = result
        .collect()
        .await
        .map_err(|e| DbError::Query(e.to_string()))?;
    drop(result);

    if col_names.is_empty() {
        drop(conn);
        let _ = pool.disconnect().await;
        return Err(DbError::Query("查询未返回任何列。".into()));
    }

    let truncated = rows.len() > limit;
    let omitted_rows = if truncated {
        let total: Option<u64> = conn
            .query_first(&format!(
                "SELECT COUNT(*) FROM ({cleaned_sql}) AS _dbstudio_src"
            ))
            .await
            .map_err(|e| DbError::Query(e.to_string()))?;
        (total.unwrap_or(0) as usize).saturating_sub(limit)
    } else {
        0
    };

    drop(conn);
    let _ = pool.disconnect().await;

    let mut geom_hits = vec![0usize; col_names.len()];
    let mut decoded_rows: Vec<Vec<(Option<(Value, Option<i32>)>, Value)>> = Vec::new();
    for mut row in rows.into_iter().take(limit) {
        let mut cells = Vec::with_capacity(col_names.len());
        for i in 0..col_names.len() {
            let v = row.take(i).unwrap_or(mysql_async::Value::NULL);
            let dec = match &v {
                mysql_async::Value::Bytes(b) => {
                    if is_geom_col_type[i] {
                        decode_geometry_bytes(b)
                    } else {
                        decode_geometry_bytes(b)
                            .or_else(|| std::str::from_utf8(b).ok().and_then(decode_geometry_text))
                    }
                }
                _ => None,
            };
            if dec.is_some() {
                geom_hits[i] += 1;
            }
            cells.push((dec, myval_to_json(v)));
        }
        decoded_rows.push(cells);
    }

    let detected_geom_cols: Vec<String> = col_names
        .iter()
        .enumerate()
        .filter(|(i, _)| is_geom_col_type[*i] || geom_hits[*i] > 0)
        .map(|(_, n)| n.clone())
        .collect();
    let (geom_col, available_geom_cols) =
        resolve_query_geometry_column(&col_names, detected_geom_cols, geom_col_opt)?;
    let geom_idx = col_names.iter().position(|n| n == &geom_col).unwrap();

    let mut detected_srid = None;
    let mut prop_rows = Vec::with_capacity(decoded_rows.len());
    let mut features = Vec::with_capacity(decoded_rows.len());
    for (idx, cells) in decoded_rows.into_iter().enumerate() {
        let mut props = Map::new();
        let mut geom_val = None;
        for (i, (dec, jv)) in cells.into_iter().enumerate() {
            if i == geom_idx {
                if let Some((g, s)) = dec {
                    if detected_srid.is_none() {
                        detected_srid = s;
                    }
                    geom_val = Some(g);
                }
            } else {
                props.insert(col_names[i].clone(), jv);
            }
        }
        prop_rows.push(props.clone());
        features.push(SpatialEditFeature {
            client_id: make_client_id(idx),
            primary_key_values: None,
            geometry: geom_val,
            properties: props,
        });
    }

    let fields = infer_fields_from_rows(&col_names, &geom_col, &prop_rows);
    let mut warnings = Vec::new();
    if truncated {
        warnings.push(format!(
            "查询结果超过加载上限 {}，已截断省略 {} 行。",
            limit, omitted_rows
        ));
    }
    let geom_type = infer_geometry_type_from_features(&features);
    Ok(LoadedSpatialLayer {
        source_kind: "database_query".into(),
        engine: profile.engine,
        schema: profile.database.clone().unwrap_or_default(),
        table: None,
        sql: Some(cleaned_sql.to_string()),
        geometry_column: geom_col,
        available_geometry_columns: available_geom_cols,
        geometry_type: geom_type,
        srid: detected_srid.unwrap_or(4326),
        spatial_type: "geometry".into(),
        primary_keys: Vec::new(),
        fields,
        features,
        truncated,
        omitted_rows,
        warnings,
    })
}

async fn mysql_save_new_table(
    profile: &ConnectionProfile,
    req: &SaveSpatialTableRequest,
) -> Result<SaveSpatialTableResult> {
    use mysql_async::prelude::*;
    let schema = if req.schema.trim().is_empty() {
        profile.database.as_deref().unwrap_or("")
    } else {
        req.schema.as_str()
    };
    if schema.trim().is_empty() {
        return Err(DbError::Query("MySQL/MariaDB 需要指定数据库（schema）名。".into()));
    }
    let (pool, mut conn) = crate::mysql::connect_mysql(profile).await?;
    let axis_order = mysql_supports_axis_order(&mut conn, profile.engine).await;

    let exists: Option<String> = conn
        .exec_first(
            "SELECT TABLE_NAME FROM information_schema.TABLES WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ?",
            (schema, &req.table),
        )
        .await
        .map_err(|e| DbError::Query(e.to_string()))?;
    if exists.is_some() && !req.overwrite {
        drop(conn);
        let _ = pool.disconnect().await;
        return Err(DbError::Query(format!(
            "目标表 '{schema}.{}' 已存在；若需覆盖请启用 overwrite 选项。",
            req.table
        )));
    }

    let q_table = quote_qualified(profile.engine, schema, &req.table);
    if exists.is_some() && req.overwrite {
        conn.query_drop(&format!("DROP TABLE IF EXISTS {q_table}"))
            .await
            .map_err(|e| DbError::Query(e.to_string()))?;
    }

    let has_pk_or_fid = req
        .fields
        .iter()
        .any(|f| f.primary_key || f.name.eq_ignore_ascii_case("fid"));
    let mut col_defs = Vec::new();
    if !has_pk_or_fid {
        col_defs.push("`fid` BIGINT AUTO_INCREMENT PRIMARY KEY".to_string());
    }
    append_save_field_defs(profile.engine, &req.fields, &mut col_defs);
    let q_geom = quote_ident(profile.engine, &req.geometry_column);
    let geom_def = if req.create_spatial_index {
        if profile.engine == DatabaseEngine::Mariadb {
            format!("{q_geom} GEOMETRY REF_SYSTEM_ID={} NOT NULL", req.srid)
        } else if axis_order && req.srid > 0 {
            format!("{q_geom} GEOMETRY NOT NULL SRID {}", req.srid)
        } else {
            format!("{q_geom} GEOMETRY NOT NULL")
        }
    } else {
        format!("{q_geom} GEOMETRY NULL")
    };
    col_defs.push(geom_def);
    append_composite_pk_constraint(profile.engine, &req.fields, &mut col_defs);

    conn.query_drop(&format!("CREATE TABLE {q_table} ({})", col_defs.join(", ")))
        .await
        .map_err(|e| DbError::Query(e.to_string()))?;

    let insert_res: Result<usize> = async {
        let mut tx = conn
            .start_transaction(mysql_async::TxOpts::default())
            .await
            .map_err(|e| DbError::Query(e.to_string()))?;
        let col_list = req
            .fields
            .iter()
            .map(|f| quote_ident(profile.engine, &f.name))
            .chain(std::iter::once(q_geom.clone()))
            .collect::<Vec<_>>()
            .join(", ");
        let geom_fn = if axis_order && req.srid > 0 {
            "ST_GeomFromWKB(?, ?, 'axis-order=long-lat')"
        } else {
            "ST_GeomFromWKB(?, ?)"
        };

        let mut count = 0usize;
        for feat in &req.features {
            let mut params: Vec<mysql_async::Value> = req
                .fields
                .iter()
                .map(|f| json_to_myval(feat.properties.get(&f.name).unwrap_or(&Value::Null)))
                .collect();
            let mut phs: Vec<&str> = vec!["?"; req.fields.len()];
            if let Some(ref g) = feat.geometry {
                let wkb = geojson_to_wkb(g)?;
                params.push(mysql_async::Value::Bytes(wkb));
                params.push(mysql_async::Value::Int(req.srid as i64));
                phs.push(geom_fn);
            } else {
                phs.push("NULL");
            }
            let sql = format!(
                "INSERT INTO {q_table} ({col_list}) VALUES ({})",
                phs.join(", ")
            );
            tx.exec_drop(&sql, mysql_async::Params::Positional(params))
                .await
                .map_err(|e| DbError::Query(e.to_string()))?;
            count += 1;
        }
        tx.commit().await.map_err(|e| DbError::Query(e.to_string()))?;
        Ok(count)
    }
    .await;

    let inserted_rows = match insert_res {
        Ok(c) => c,
        Err(e) => {
            let _ = conn.query_drop(&format!("DROP TABLE IF EXISTS {q_table}")).await;
            drop(conn);
            let _ = pool.disconnect().await;
            return Err(e);
        }
    };

    if req.create_spatial_index {
        let idx_name = format!("idx_{}_{}", req.table, req.geometry_column);
        let _ = conn
            .query_drop(&format!(
                "CREATE SPATIAL INDEX {} ON {q_table} ({q_geom})",
                quote_ident(profile.engine, &idx_name)
            ))
            .await;
    }

    drop(conn);
    let _ = pool.disconnect().await;
    Ok(SaveSpatialTableResult {
        schema: schema.to_string(),
        table: req.table.clone(),
        geometry_column: req.geometry_column.clone(),
        srid: req.srid,
        inserted_rows,
    })
}

async fn mysql_write_back(
    profile: &ConnectionProfile,
    req: &WriteBackLayerDiffRequest,
) -> Result<WriteBackLayerDiffResult> {
    use mysql_async::prelude::*;
    let schema = if req.schema.trim().is_empty() {
        profile.database.as_deref().unwrap_or("")
    } else {
        req.schema.as_str()
    };
    if schema.trim().is_empty() {
        return Err(DbError::Query("MySQL/MariaDB 需要指定数据库（schema）名。".into()));
    }
    let (pool, mut conn) = crate::mysql::connect_mysql(profile).await?;
    let axis_order = mysql_supports_axis_order(&mut conn, profile.engine).await;
    let q_table = quote_qualified(profile.engine, schema, &req.table);
    let pk_set: HashSet<&str> = req.primary_keys.iter().map(String::as_str).collect();
    let field_map: HashMap<&str, &SpatialEditFieldDef> =
        req.fields.iter().map(|f| (f.name.as_str(), f)).collect();
    let geom_fn = if axis_order && req.srid > 0 {
        "ST_GeomFromWKB(?, ?, 'axis-order=long-lat')"
    } else {
        "ST_GeomFromWKB(?, ?)"
    };

    let mut tx = conn
        .start_transaction(mysql_async::TxOpts::default())
        .await
        .map_err(|e| DbError::Query(e.to_string()))?;

    let mut deleted = 0usize;
    let where_clause = req
        .primary_keys
        .iter()
        .map(|pk| format!("{} = ?", quote_ident(profile.engine, pk)))
        .collect::<Vec<_>>()
        .join(" AND ");
    let delete_sql = format!("DELETE FROM {q_table} WHERE {where_clause}");
    for del in &req.deletes {
        let params: Vec<mysql_async::Value> = req
            .primary_keys
            .iter()
            .map(|pk| json_to_myval(del.primary_key_values.get(pk).unwrap_or(&Value::Null)))
            .collect();
        tx.exec_drop(&delete_sql, mysql_async::Params::Positional(params))
            .await
            .map_err(|e| DbError::Query(e.to_string()))?;
        if tx.affected_rows() != 1 {
            return Err(DbError::Query(format!(
                "MySQL DELETE 预期影响 1 行，实际影响 {} 行，已回滚事务。",
                tx.affected_rows()
            )));
        }
        deleted += 1;
    }

    let non_pk_fields: Vec<&SpatialEditFieldDef> = req
        .fields
        .iter()
        .filter(|f| !pk_set.contains(f.name.as_str()))
        .collect();
    let mut updated = 0usize;
    let q_geom = quote_ident(profile.engine, &req.geometry_column);
    for upd in &req.updates {
        let mut params: Vec<mysql_async::Value> = non_pk_fields
            .iter()
            .map(|f| json_to_myval(upd.properties.get(&f.name).unwrap_or(&Value::Null)))
            .collect();
        let mut sets: Vec<String> = non_pk_fields
            .iter()
            .map(|f| format!("{} = ?", quote_ident(profile.engine, &f.name)))
            .collect();
        if let Some(ref g) = upd.geometry {
            params.push(mysql_async::Value::Bytes(geojson_to_wkb(g)?));
            params.push(mysql_async::Value::Int(req.srid as i64));
            sets.push(format!("{q_geom} = {geom_fn}"));
        } else {
            sets.push(format!("{q_geom} = NULL"));
        }
        let pk_map = upd.primary_key_values.as_ref().unwrap();
        for pk in &req.primary_keys {
            params.push(json_to_myval(pk_map.get(pk).unwrap_or(&Value::Null)));
        }
        let sql = format!("UPDATE {q_table} SET {} WHERE {where_clause}", sets.join(", "));
        tx.exec_drop(&sql, mysql_async::Params::Positional(params))
            .await
            .map_err(|e| DbError::Query(e.to_string()))?;
        if tx.affected_rows() != 1 {
            return Err(DbError::Query(format!(
                "MySQL UPDATE 预期影响 1 行，实际影响 {} 行，已回滚事务。",
                tx.affected_rows()
            )));
        }
        updated += 1;
    }

    let mut inserted = 0usize;
    let mut refreshed_primary_keys = Vec::new();
    for ins in &req.inserts {
        let mut cols = Vec::new();
        let mut params = Vec::new();
        let mut phs = Vec::new();
        let mut omitted_auto_pk: Option<String> = None;

        for pk in &req.primary_keys {
            if !req.fields.iter().any(|f| &f.name == pk) {
                let supplied = ins
                    .primary_key_values
                    .as_ref()
                    .and_then(|m| m.get(pk))
                    .or_else(|| ins.properties.get(pk));
                let is_auto = field_map.get(pk.as_str()).is_some_and(|f| f.auto_generated);
                if is_auto && matches!(supplied, None | Some(Value::Null)) {
                    omitted_auto_pk = Some(pk.clone());
                } else if let Some(v) = supplied {
                    cols.push(quote_ident(profile.engine, pk));
                    params.push(json_to_myval(v));
                    phs.push("?");
                }
            }
        }
        for f in &req.fields {
            if pk_set.contains(f.name.as_str()) {
                let supplied = ins
                    .primary_key_values
                    .as_ref()
                    .and_then(|m| m.get(&f.name))
                    .or_else(|| ins.properties.get(&f.name));
                if f.auto_generated && matches!(supplied, None | Some(Value::Null)) {
                    omitted_auto_pk = Some(f.name.clone());
                    continue;
                }
                cols.push(quote_ident(profile.engine, &f.name));
                params.push(json_to_myval(supplied.unwrap_or(&Value::Null)));
                phs.push("?");
            } else {
                cols.push(quote_ident(profile.engine, &f.name));
                params.push(json_to_myval(
                    ins.properties.get(&f.name).unwrap_or(&Value::Null),
                ));
                phs.push("?");
            }
        }
        cols.push(q_geom.clone());
        if let Some(ref g) = ins.geometry {
            params.push(mysql_async::Value::Bytes(geojson_to_wkb(g)?));
            params.push(mysql_async::Value::Int(req.srid as i64));
            phs.push(geom_fn);
        } else {
            phs.push("NULL");
        }
        let sql = format!(
            "INSERT INTO {q_table} ({}) VALUES ({})",
            cols.join(", "),
            phs.join(", ")
        );
        tx.exec_drop(&sql, mysql_async::Params::Positional(params))
            .await
            .map_err(|e| DbError::Query(e.to_string()))?;
        if tx.affected_rows() != 1 {
            return Err(DbError::Query(format!(
                "MySQL INSERT 预期影响 1 行，实际影响 {} 行，已回滚事务。",
                tx.affected_rows()
            )));
        }
        let last_id = tx.last_insert_id();
        inserted += 1;

        let mut new_pk = Map::new();
        for pk in &req.primary_keys {
            if omitted_auto_pk.as_deref() == Some(pk.as_str()) {
                if let Some(id) = last_id {
                    new_pk.insert(pk.clone(), Value::from(id));
                }
            } else if let Some(v) = ins
                .primary_key_values
                .as_ref()
                .and_then(|m| m.get(pk))
                .or_else(|| ins.properties.get(pk))
            {
                new_pk.insert(pk.clone(), v.clone());
            }
        }
        refreshed_primary_keys.push(RefreshedPrimaryKey {
            client_id: ins.client_id.clone(),
            primary_key_values: new_pk,
        });
    }

    tx.commit().await.map_err(|e| DbError::Query(e.to_string()))?;
    drop(conn);
    let _ = pool.disconnect().await;
    Ok(WriteBackLayerDiffResult {
        inserted,
        updated,
        deleted,
        refreshed_primary_keys,
    })
}

// ============================================================================
// SQL Server Implementation
// ============================================================================

fn mssql_row_cell_json(row: &tiberius::Row, idx: usize) -> Value {
    if let Ok(Some(v)) = row.try_get::<&str, _>(idx) {
        return Value::String(v.to_string());
    }
    if let Ok(Some(v)) = row.try_get::<i64, _>(idx) {
        return Value::from(v);
    }
    if let Ok(Some(v)) = row.try_get::<i32, _>(idx) {
        return Value::from(v);
    }
    if let Ok(Some(v)) = row.try_get::<i16, _>(idx) {
        return Value::from(v);
    }
    if let Ok(Some(v)) = row.try_get::<u8, _>(idx) {
        return Value::from(v);
    }
    if let Ok(Some(v)) = row.try_get::<f64, _>(idx) {
        return Number::from_f64(v).map(Value::Number).unwrap_or(Value::Null);
    }
    if let Ok(Some(v)) = row.try_get::<f32, _>(idx) {
        return Number::from_f64(v as f64).map(Value::Number).unwrap_or(Value::Null);
    }
    if let Ok(Some(v)) = row.try_get::<bool, _>(idx) {
        return Value::Bool(v);
    }
    if let Ok(Some(v)) = row.try_get::<tiberius::numeric::Numeric, _>(idx) {
        return Value::String(v.to_string());
    }
    if let Ok(Some(v)) = row.try_get::<tiberius::Uuid, _>(idx) {
        return Value::String(v.to_string());
    }
    if let Ok(Some(bytes)) = row.try_get::<&[u8], _>(idx) {
        return Value::String(format!("0x{}", bytes_to_hex(bytes)));
    }
    Value::Null
}

enum MssqlOwnedParam {
    NullStr(Option<String>),
    Bool(bool),
    I64(i64),
    F64(f64),
    Str(String),
    Bytes(Vec<u8>),
}

impl MssqlOwnedParam {
    fn from_json(v: &Value, ft: Option<SpatialFieldType>) -> Self {
        match v {
            Value::Null => Self::NullStr(None),
            Value::Bool(b) => Self::Bool(*b),
            Value::Number(n) => {
                if matches!(ft, Some(SpatialFieldType::Real)) {
                    if let Some(f) = n.as_f64() {
                        return Self::F64(f);
                    }
                }
                if let Some(i) = n.as_i64() {
                    Self::I64(i)
                } else if let Some(f) = n.as_f64() {
                    Self::F64(f)
                } else {
                    Self::Str(n.to_string())
                }
            }
            Value::String(s) => Self::Str(s.clone()),
            Value::Array(_) | Value::Object(_) => Self::Str(v.to_string()),
        }
    }

    fn as_tosql(&self) -> &dyn tiberius::ToSql {
        match self {
            Self::NullStr(opt) => opt,
            Self::Bool(b) => b,
            Self::I64(i) => i,
            Self::F64(f) => f,
            Self::Str(s) => s,
            Self::Bytes(b) => b,
        }
    }
}

async fn sqlserver_load_spatial_table(
    profile: &ConnectionProfile,
    schema: &str,
    table: &str,
    geom_col_opt: Option<&str>,
    limit: usize,
) -> Result<LoadedSpatialLayer> {
    let cols = list_columns(profile, schema, table).await?;
    if cols.is_empty() {
        return Err(DbError::Query(format!(
            "SQL Server 表 '{schema}.{table}' 不存在或未读取到字段。"
        )));
    }
    let mut client = crate::sqlserver::connect_sqlserver(profile).await?;
    let id_stream = client
        .query(
            "SELECT c.name, c.is_identity \
             FROM sys.columns c \
             JOIN sys.tables t ON c.object_id = t.object_id \
             JOIN sys.schemas s ON t.schema_id = s.schema_id \
             WHERE s.name = @P1 AND t.name = @P2",
            &[&schema, &table],
        )
        .await
        .map_err(|e| DbError::Query(e.to_string()))?;
    let id_rows = id_stream
        .into_first_result()
        .await
        .map_err(|e| DbError::Query(e.to_string()))?;
    let mut identity_map: HashMap<String, bool> = HashMap::new();
    for r in id_rows {
        if let Some(name) = r.try_get::<&str, _>(0).ok().flatten() {
            let is_id = r.try_get::<bool, _>(1).ok().flatten().unwrap_or(false);
            identity_map.insert(name.to_string(), is_id);
        }
    }

    let available_geom_cols: Vec<String> = cols
        .iter()
        .filter(|c| is_sqlserver_spatial_type(&c.data_type))
        .map(|c| c.name.clone())
        .collect();
    if available_geom_cols.is_empty() {
        return Err(DbError::Query(format!(
            "SQL Server 表 '{schema}.{table}' 未检测到 geometry / geography 列。"
        )));
    }

    let geom_col = match geom_col_opt {
        Some(c) if available_geom_cols.iter().any(|x| x.eq_ignore_ascii_case(c)) => {
            available_geom_cols
                .iter()
                .find(|x| x.eq_ignore_ascii_case(c))
                .cloned()
                .unwrap()
        }
        Some(c) if cols.iter().any(|x| x.name.eq_ignore_ascii_case(c)) => c.to_string(),
        Some(c) => {
            return Err(DbError::Query(format!(
                "表 '{schema}.{table}' 中不存在几何列 '{c}'。"
            )));
        }
        None => available_geom_cols[0].clone(),
    };
    let spatial_type = cols
        .iter()
        .find(|c| c.name == geom_col)
        .map(|c| c.data_type.to_ascii_lowercase())
        .unwrap_or_else(|| "geometry".into());

    let pk_cols: Vec<String> = cols
        .iter()
        .filter(|c| c.primary_key)
        .map(|c| c.name.clone())
        .collect();
    let fields: Vec<SpatialEditFieldDef> = cols
        .iter()
        .filter(|c| c.name != geom_col)
        .map(|c| SpatialEditFieldDef {
            name: c.name.clone(),
            data_type: map_db_type_to_field_type(&c.data_type),
            nullable: c.nullable,
            default_value: c.default_value.as_ref().map(|s| Value::String(s.clone())),
            width: None,
            primary_key: c.primary_key,
            auto_generated: identity_map.get(&c.name).copied().unwrap_or(false),
        })
        .collect();

    let attr_names: Vec<String> = fields.iter().map(|f| f.name.clone()).collect();
    let mut select_exprs: Vec<String> = attr_names
        .iter()
        .map(|c| quote_ident(profile.engine, c))
        .collect();
    let q_geom = quote_ident(profile.engine, &geom_col);
    select_exprs.push(format!(
        "CONVERT(varchar(max), {q_geom}.STAsBinary(), 2) AS [__dbstudio_geom_hex]"
    ));
    select_exprs.push(format!("{q_geom}.STSrid AS [__dbstudio_geom_srid]"));

    let q_table = quote_qualified(profile.engine, schema, table);
    let sql = format!(
        "SELECT TOP ({}) {} FROM {q_table}",
        limit + 1,
        select_exprs.join(", ")
    );
    let stream = client
        .simple_query(&sql)
        .await
        .map_err(|e| DbError::Query(e.to_string()))?;
    let rows = stream
        .into_first_result()
        .await
        .map_err(|e| DbError::Query(e.to_string()))?;

    let truncated = rows.len() > limit;
    let omitted_rows = if truncated {
        let cnt_stream = client
            .simple_query(&format!("SELECT COUNT_BIG(*) FROM {q_table}"))
            .await
            .map_err(|e| DbError::Query(e.to_string()))?;
        let cnt_row = cnt_stream
            .into_row()
            .await
            .map_err(|e| DbError::Query(e.to_string()))?;
        let total = cnt_row
            .and_then(|r| r.try_get::<i64, _>(0).ok().flatten())
            .unwrap_or(0);
        (total as usize).saturating_sub(limit)
    } else {
        0
    };

    let mut detected_srid = None;
    let mut features = Vec::with_capacity(rows.len().min(limit));
    for (idx, row) in rows.into_iter().take(limit).enumerate() {
        let mut props = Map::new();
        for (i, attr) in attr_names.iter().enumerate() {
            props.insert(attr.clone(), mssql_row_cell_json(&row, i));
        }
        let geom_hex = row.try_get::<&str, _>(attr_names.len()).ok().flatten();
        let row_srid = row
            .try_get::<i32, _>(attr_names.len() + 1)
            .ok()
            .flatten()
            .filter(|&v| v > 0);
        if detected_srid.is_none() {
            detected_srid = row_srid;
        }
        let geom_val = geom_hex
            .and_then(hex_to_bytes)
            .and_then(|b| wkb_to_geojson(&b).ok())
            .map(|(g, _)| g);
        let pk_values = extract_pk_map(&pk_cols, &props);
        features.push(SpatialEditFeature {
            client_id: make_client_id(idx),
            primary_key_values: pk_values,
            geometry: geom_val,
            properties: props,
        });
    }

    let mut warnings = Vec::new();
    if truncated {
        warnings.push(format!(
            "表 '{schema}.{table}' 超过加载上限 {}，已截断省略 {} 行。",
            limit, omitted_rows
        ));
    }
    let geom_type = infer_geometry_type_from_features(&features);
    Ok(LoadedSpatialLayer {
        source_kind: "database_table".into(),
        engine: profile.engine,
        schema: schema.to_string(),
        table: Some(table.to_string()),
        sql: None,
        geometry_column: geom_col,
        available_geometry_columns: available_geom_cols,
        geometry_type: geom_type,
        srid: detected_srid.unwrap_or(4326),
        spatial_type,
        primary_keys: pk_cols,
        fields,
        features,
        truncated,
        omitted_rows,
        warnings,
    })
}

async fn sqlserver_load_spatial_query(
    profile: &ConnectionProfile,
    cleaned_sql: &str,
    geom_col_opt: Option<&str>,
    limit: usize,
) -> Result<LoadedSpatialLayer> {
    let mut client = crate::sqlserver::connect_sqlserver(profile).await?;
    let subquery_sql = strip_sqlserver_top_level_order_by(cleaned_sql);

    // Try describing result columns to discover geometry/geography CLR columns
    let mut described: Vec<(String, String)> = Vec::new();
    if let Ok(desc_stream) = client
        .query(
            "SELECT name, system_type_name FROM sys.dm_exec_describe_first_result_set(@P1, NULL, 0) ORDER BY column_ordinal",
            &[&subquery_sql.as_str()],
        )
        .await
    {
        if let Ok(desc_rows) = desc_stream.into_first_result().await {
            for r in desc_rows {
                if let Some(name) = r.try_get::<&str, _>(0).ok().flatten() {
                    let st = r
                        .try_get::<&str, _>(1)
                        .ok()
                        .flatten()
                        .unwrap_or("")
                        .to_string();
                    described.push((name.to_string(), st));
                }
            }
        }
    }

    let described_col_names: Vec<String> =
        crate::unique_columns(described.iter().map(|(n, _)| n.clone()).collect());
    if let Some(c) = geom_col_opt {
        if !described_col_names.is_empty()
            && !described_col_names.iter().any(|n| n.eq_ignore_ascii_case(c))
        {
            return Err(DbError::Query(format!("查询结果中不存在几何列 '{c}'。")));
        }
    }

    let typed_geom_cols: Vec<(String, String)> = described
        .iter()
        .filter(|(_, st)| {
            let low = st.to_ascii_lowercase();
            low.contains("geometry") || low.contains("geography")
        })
        .cloned()
        .collect();

    if !typed_geom_cols.is_empty()
        && geom_col_opt.is_none_or(|c| {
            typed_geom_cols
                .iter()
                .any(|(n, _)| n.eq_ignore_ascii_case(c))
        })
    {
        let col_names = described_col_names.clone();
        let available_geom_cols: Vec<String> =
            typed_geom_cols.iter().map(|(n, _)| n.clone()).collect();
        let (geom_col, available_geom_cols) =
            resolve_query_geometry_column(&col_names, available_geom_cols, geom_col_opt)?;
        let spatial_type = if typed_geom_cols
            .iter()
            .find(|(n, _)| n == &geom_col)
            .is_some_and(|(_, st)| st.to_ascii_lowercase().contains("geography"))
        {
            "geography".to_string()
        } else {
            "geometry".to_string()
        };

        let attr_names: Vec<String> = col_names
            .iter()
            .filter(|n| n.as_str() != geom_col)
            .cloned()
            .collect();
        let mut select_exprs: Vec<String> = attr_names
            .iter()
            .map(|c| format!("_dbstudio_src.{}", quote_ident(profile.engine, c)))
            .collect();
        let q_g = quote_ident(profile.engine, &geom_col);
        select_exprs.push(format!(
            "CONVERT(varchar(max), _dbstudio_src.{q_g}.STAsBinary(), 2) AS [__dbstudio_geom_hex]"
        ));
        select_exprs.push(format!("_dbstudio_src.{q_g}.STSrid AS [__dbstudio_geom_srid]"));

        let outer_sql = format!(
            "SELECT TOP ({}) {} FROM ({subquery_sql}) AS _dbstudio_src",
            limit + 1,
            select_exprs.join(", ")
        );
        let stream = client
            .simple_query(&outer_sql)
            .await
            .map_err(|e| DbError::Query(e.to_string()))?;
        let rows = stream
            .into_first_result()
            .await
            .map_err(|e| DbError::Query(e.to_string()))?;

        let truncated = rows.len() > limit;
        let omitted_rows = if truncated {
            let cnt_stream = client
                .simple_query(&format!(
                    "SELECT COUNT_BIG(*) FROM ({subquery_sql}) AS _dbstudio_src"
                ))
                .await
                .map_err(|e| DbError::Query(e.to_string()))?;
            let total = cnt_stream
                .into_row()
                .await
                .map_err(|e| DbError::Query(e.to_string()))?
                .and_then(|r| r.try_get::<i64, _>(0).ok().flatten())
                .unwrap_or(0);
            (total as usize).saturating_sub(limit)
        } else {
            0
        };

        let mut detected_srid = None;
        let mut prop_rows = Vec::with_capacity(rows.len().min(limit));
        let mut features = Vec::with_capacity(rows.len().min(limit));
        for (idx, row) in rows.into_iter().take(limit).enumerate() {
            let mut props = Map::new();
            for (i, attr) in attr_names.iter().enumerate() {
                props.insert(attr.clone(), mssql_row_cell_json(&row, i));
            }
            let geom_hex = row.try_get::<&str, _>(attr_names.len()).ok().flatten();
            let row_srid = row
                .try_get::<i32, _>(attr_names.len() + 1)
                .ok()
                .flatten()
                .filter(|&v| v > 0);
            if detected_srid.is_none() {
                detected_srid = row_srid;
            }
            let geom_val = geom_hex
                .and_then(hex_to_bytes)
                .and_then(|b| wkb_to_geojson(&b).ok())
                .map(|(g, _)| g);
            prop_rows.push(props.clone());
            features.push(SpatialEditFeature {
                client_id: make_client_id(idx),
                primary_key_values: None,
                geometry: geom_val,
                properties: props,
            });
        }
        let fields = infer_fields_from_rows(&col_names, &geom_col, &prop_rows);
        let mut warnings = Vec::new();
        if truncated {
            warnings.push(format!(
                "查询结果超过加载上限 {}，已截断省略 {} 行。",
                limit, omitted_rows
            ));
        }
        let geom_type = infer_geometry_type_from_features(&features);
        return Ok(LoadedSpatialLayer {
            source_kind: "database_query".into(),
            engine: profile.engine,
            schema: "dbo".into(),
            table: None,
            sql: Some(cleaned_sql.to_string()),
            geometry_column: geom_col,
            available_geometry_columns: available_geom_cols,
            geometry_type: geom_type,
            srid: detected_srid.unwrap_or(4326),
            spatial_type,
            primary_keys: Vec::new(),
            fields,
            features,
            truncated,
            omitted_rows,
            warnings,
        });
    }

    // Fallback: run wrapped query directly for WKT / GeoJSON / hex WKB
    let outer_sql = format!(
        "SELECT TOP ({}) * FROM ({subquery_sql}) AS _dbstudio_src",
        limit + 1
    );
    let stream = client
        .simple_query(&outer_sql)
        .await
        .map_err(|e| DbError::Query(e.to_string()))?;
    let rows = stream
        .into_first_result()
        .await
        .map_err(|e| DbError::Query(e.to_string()))?;
    let col_names: Vec<String> = crate::unique_columns(
        if let Some(first_row) = rows.first() {
            first_row.columns().iter().map(|c| c.name().to_string()).collect()
        } else {
            described_col_names
        },
    );
    if col_names.is_empty() {
        return Err(DbError::Query("查询未返回任何列。".into()));
    }
    let truncated = rows.len() > limit;
    let omitted_rows = if truncated {
        let cnt_stream = client
            .simple_query(&format!(
                "SELECT COUNT_BIG(*) FROM ({subquery_sql}) AS _dbstudio_src"
            ))
            .await
            .map_err(|e| DbError::Query(e.to_string()))?;
        let total = cnt_stream
            .into_row()
            .await
            .map_err(|e| DbError::Query(e.to_string()))?
            .and_then(|r| r.try_get::<i64, _>(0).ok().flatten())
            .unwrap_or(0);
        (total as usize).saturating_sub(limit)
    } else {
        0
    };

    let mut geom_hits = vec![0usize; col_names.len()];
    let mut decoded_rows = Vec::new();
    for row in rows.into_iter().take(limit) {
        let mut cells = Vec::with_capacity(col_names.len());
        for i in 0..col_names.len() {
            let jv = mssql_row_cell_json(&row, i);
            let dec = decode_geometry_json_value(&jv);
            if dec.is_some() {
                geom_hits[i] += 1;
            }
            cells.push((dec, jv));
        }
        decoded_rows.push(cells);
    }
    let detected_geom_cols: Vec<String> = col_names
        .iter()
        .enumerate()
        .filter(|(i, _)| geom_hits[*i] > 0)
        .map(|(_, n)| n.clone())
        .collect();
    let (geom_col, available_geom_cols) =
        resolve_query_geometry_column(&col_names, detected_geom_cols, geom_col_opt)?;
    let geom_idx = col_names.iter().position(|n| n == &geom_col).unwrap();

    let mut detected_srid = None;
    let mut prop_rows = Vec::with_capacity(decoded_rows.len());
    let mut features = Vec::with_capacity(decoded_rows.len());
    for (idx, cells) in decoded_rows.into_iter().enumerate() {
        let mut props = Map::new();
        let mut geom_val = None;
        for (i, (dec, jv)) in cells.into_iter().enumerate() {
            if i == geom_idx {
                if let Some((g, s)) = dec {
                    if detected_srid.is_none() {
                        detected_srid = s;
                    }
                    geom_val = Some(g);
                }
            } else {
                props.insert(col_names[i].clone(), jv);
            }
        }
        prop_rows.push(props.clone());
        features.push(SpatialEditFeature {
            client_id: make_client_id(idx),
            primary_key_values: None,
            geometry: geom_val,
            properties: props,
        });
    }
    let fields = infer_fields_from_rows(&col_names, &geom_col, &prop_rows);
    let mut warnings = Vec::new();
    if truncated {
        warnings.push(format!(
            "查询结果超过加载上限 {}，已截断省略 {} 行。",
            limit, omitted_rows
        ));
    }
    let geom_type = infer_geometry_type_from_features(&features);
    Ok(LoadedSpatialLayer {
        source_kind: "database_query".into(),
        engine: profile.engine,
        schema: "dbo".into(),
        table: None,
        sql: Some(cleaned_sql.to_string()),
        geometry_column: geom_col,
        available_geometry_columns: available_geom_cols,
        geometry_type: geom_type,
        srid: detected_srid.unwrap_or(4326),
        spatial_type: "geometry".into(),
        primary_keys: Vec::new(),
        fields,
        features,
        truncated,
        omitted_rows,
        warnings,
    })
}

async fn sqlserver_save_new_table(
    profile: &ConnectionProfile,
    req: &SaveSpatialTableRequest,
) -> Result<SaveSpatialTableResult> {
    let schema = if req.schema.trim().is_empty() {
        "dbo"
    } else {
        req.schema.as_str()
    };
    let mut client = crate::sqlserver::connect_sqlserver(profile).await?;
    let chk_stream = client
        .query(
            "SELECT 1 FROM INFORMATION_SCHEMA.TABLES WHERE TABLE_SCHEMA = @P1 AND TABLE_NAME = @P2",
            &[&schema, &req.table],
        )
        .await
        .map_err(|e| DbError::Query(e.to_string()))?;
    let exists = chk_stream
        .into_row()
        .await
        .map_err(|e| DbError::Query(e.to_string()))?
        .is_some();
    if exists && !req.overwrite {
        return Err(DbError::Query(format!(
            "目标表 '{schema}.{}' 已存在；若需覆盖请启用 overwrite 选项。",
            req.table
        )));
    }

    client
        .simple_query("BEGIN TRANSACTION")
        .await
        .map_err(|e| DbError::Query(e.to_string()))?;

    let tx_res: Result<usize> = async {
        let q_table = quote_qualified(profile.engine, schema, &req.table);
        if exists && req.overwrite {
            client
                .simple_query(&format!("DROP TABLE IF EXISTS {q_table}"))
                .await
                .map_err(|e| DbError::Query(e.to_string()))?;
        }
        let has_pk_or_fid = req
            .fields
            .iter()
            .any(|f| f.primary_key || f.name.eq_ignore_ascii_case("fid"));
        let mut col_defs = Vec::new();
        if !has_pk_or_fid {
            col_defs.push("[fid] BIGINT IDENTITY(1,1) PRIMARY KEY".to_string());
        }
        append_save_field_defs(profile.engine, &req.fields, &mut col_defs);
        let spatial_type = req.spatial_type.as_deref().unwrap_or("geometry");
        let q_geom = quote_ident(profile.engine, &req.geometry_column);
        col_defs.push(format!("{q_geom} {spatial_type} NULL"));
        append_composite_pk_constraint(profile.engine, &req.fields, &mut col_defs);
        client
            .simple_query(&format!("CREATE TABLE {q_table} ({})", col_defs.join(", ")))
            .await
            .map_err(|e| DbError::Query(e.to_string()))?;

        let col_list = req
            .fields
            .iter()
            .map(|f| quote_ident(profile.engine, &f.name))
            .chain(std::iter::once(q_geom.clone()))
            .collect::<Vec<_>>()
            .join(", ");

        let mut count = 0usize;
        for feat in &req.features {
            let mut owned: Vec<MssqlOwnedParam> = Vec::with_capacity(req.fields.len() + 2);
            let mut val_exprs: Vec<String> = Vec::with_capacity(req.fields.len() + 1);
            for f in &req.fields {
                let v = feat.properties.get(&f.name).unwrap_or(&Value::Null);
                owned.push(MssqlOwnedParam::from_json(v, Some(f.data_type)));
                val_exprs.push(format!("@P{}", owned.len()));
            }
            if let Some(ref g) = feat.geometry {
                let wkb = geojson_to_wkb(g)?;
                owned.push(MssqlOwnedParam::Bytes(wkb));
                let wkb_p = owned.len();
                owned.push(MssqlOwnedParam::I64(req.srid as i64));
                let srid_p = owned.len();
                val_exprs.push(format!("{spatial_type}::STGeomFromWKB(@P{wkb_p}, @P{srid_p})"));
            } else {
                val_exprs.push("NULL".to_string());
            }
            let sql = format!(
                "INSERT INTO {q_table} ({col_list}) VALUES ({})",
                val_exprs.join(", ")
            );
            let refs: Vec<&dyn tiberius::ToSql> = owned.iter().map(|p| p.as_tosql()).collect();
            client
                .execute(&sql, &refs)
                .await
                .map_err(|e| DbError::Query(e.to_string()))?;
            count += 1;
        }
        Ok(count)
    }
    .await;

    match tx_res {
        Ok(inserted_rows) => {
            client
                .simple_query("COMMIT TRANSACTION")
                .await
                .map_err(|e| DbError::Query(e.to_string()))?;
            Ok(SaveSpatialTableResult {
                schema: schema.to_string(),
                table: req.table.clone(),
                geometry_column: req.geometry_column.clone(),
                srid: req.srid,
                inserted_rows,
            })
        }
        Err(e) => {
            let _ = client.simple_query("ROLLBACK TRANSACTION").await;
            Err(e)
        }
    }
}

async fn sqlserver_write_back(
    profile: &ConnectionProfile,
    req: &WriteBackLayerDiffRequest,
) -> Result<WriteBackLayerDiffResult> {
    let schema = if req.schema.trim().is_empty() {
        "dbo"
    } else {
        req.schema.as_str()
    };
    let mut client = crate::sqlserver::connect_sqlserver(profile).await?;
    client
        .simple_query("BEGIN TRANSACTION")
        .await
        .map_err(|e| DbError::Query(e.to_string()))?;

    let q_table = quote_qualified(profile.engine, schema, &req.table);
    let pk_set: HashSet<&str> = req.primary_keys.iter().map(String::as_str).collect();
    let field_map: HashMap<&str, &SpatialEditFieldDef> =
        req.fields.iter().map(|f| (f.name.as_str(), f)).collect();
    let spatial_type = req.spatial_type.as_deref().unwrap_or("geometry");

    let tx_res: Result<WriteBackLayerDiffResult> = async {
        // 1. Deletes
        let mut deleted = 0usize;
        let del_where = req
            .primary_keys
            .iter()
            .enumerate()
            .map(|(i, pk)| format!("{} = @P{}", quote_ident(profile.engine, pk), i + 1))
            .collect::<Vec<_>>()
            .join(" AND ");
        let del_sql = format!("DELETE FROM {q_table} WHERE {del_where}");
        for del in &req.deletes {
            let owned: Vec<MssqlOwnedParam> = req
                .primary_keys
                .iter()
                .map(|pk| {
                    let ft = field_map.get(pk.as_str()).map(|f| f.data_type);
                    MssqlOwnedParam::from_json(
                        del.primary_key_values.get(pk).unwrap_or(&Value::Null),
                        ft,
                    )
                })
                .collect();
            let refs: Vec<&dyn tiberius::ToSql> = owned.iter().map(|p| p.as_tosql()).collect();
            let total = client
                .execute(&del_sql, &refs)
                .await
                .map_err(|e| DbError::Query(e.to_string()))?
                .total();
            if total != 1 {
                return Err(DbError::Query(format!(
                    "SQL Server DELETE 预期影响 1 行，实际影响 {} 行，已回滚事务。",
                    total
                )));
            }
            deleted += 1;
        }

        // 2. Updates
        let non_pk_fields: Vec<&SpatialEditFieldDef> = req
            .fields
            .iter()
            .filter(|f| !pk_set.contains(f.name.as_str()))
            .collect();
        let mut updated = 0usize;
        let q_geom = quote_ident(profile.engine, &req.geometry_column);
        for upd in &req.updates {
            let mut owned: Vec<MssqlOwnedParam> = Vec::new();
            let mut sets: Vec<String> = Vec::new();
            for f in &non_pk_fields {
                owned.push(MssqlOwnedParam::from_json(
                    upd.properties.get(&f.name).unwrap_or(&Value::Null),
                    Some(f.data_type),
                ));
                sets.push(format!(
                    "{} = @P{}",
                    quote_ident(profile.engine, &f.name),
                    owned.len()
                ));
            }
            if let Some(ref g) = upd.geometry {
                owned.push(MssqlOwnedParam::Bytes(geojson_to_wkb(g)?));
                let wkb_p = owned.len();
                owned.push(MssqlOwnedParam::I64(req.srid as i64));
                let srid_p = owned.len();
                sets.push(format!(
                    "{q_geom} = {spatial_type}::STGeomFromWKB(@P{wkb_p}, @P{srid_p})"
                ));
            } else {
                sets.push(format!("{q_geom} = NULL"));
            }
            let pk_map = upd.primary_key_values.as_ref().unwrap();
            let mut preds = Vec::with_capacity(req.primary_keys.len());
            for pk in &req.primary_keys {
                let ft = field_map.get(pk.as_str()).map(|f| f.data_type);
                owned.push(MssqlOwnedParam::from_json(
                    pk_map.get(pk).unwrap_or(&Value::Null),
                    ft,
                ));
                preds.push(format!(
                    "{} = @P{}",
                    quote_ident(profile.engine, pk),
                    owned.len()
                ));
            }
            let sql = format!(
                "UPDATE {q_table} SET {} WHERE {}",
                sets.join(", "),
                preds.join(" AND ")
            );
            let refs: Vec<&dyn tiberius::ToSql> = owned.iter().map(|p| p.as_tosql()).collect();
            let total = client
                .execute(&sql, &refs)
                .await
                .map_err(|e| DbError::Query(e.to_string()))?
                .total();
            if total != 1 {
                return Err(DbError::Query(format!(
                    "SQL Server UPDATE 预期影响 1 行，实际影响 {} 行，已回滚事务。",
                    total
                )));
            }
            updated += 1;
        }

        // 3. Inserts with OUTPUT INSERTED
        let mut inserted = 0usize;
        let mut refreshed_primary_keys = Vec::new();
        let output_cols = req
            .primary_keys
            .iter()
            .map(|pk| format!("INSERTED.{}", quote_ident(profile.engine, pk)))
            .collect::<Vec<_>>()
            .join(", ");

        for ins in &req.inserts {
            let mut cols: Vec<String> = Vec::new();
            let mut owned: Vec<MssqlOwnedParam> = Vec::new();
            let mut exprs: Vec<String> = Vec::new();

            for pk in &req.primary_keys {
                if !req.fields.iter().any(|f| &f.name == pk) {
                    let supplied = ins
                        .primary_key_values
                        .as_ref()
                        .and_then(|m| m.get(pk))
                        .or_else(|| ins.properties.get(pk));
                    let is_auto = field_map.get(pk.as_str()).is_some_and(|f| f.auto_generated);
                    if !(is_auto && matches!(supplied, None | Some(Value::Null))) {
                        cols.push(quote_ident(profile.engine, pk));
                        let ft = field_map.get(pk.as_str()).map(|f| f.data_type);
                        owned.push(MssqlOwnedParam::from_json(
                            supplied.unwrap_or(&Value::Null),
                            ft,
                        ));
                        exprs.push(format!("@P{}", owned.len()));
                    }
                }
            }
            for f in &req.fields {
                if pk_set.contains(f.name.as_str()) {
                    let supplied = ins
                        .primary_key_values
                        .as_ref()
                        .and_then(|m| m.get(&f.name))
                        .or_else(|| ins.properties.get(&f.name));
                    if f.auto_generated && matches!(supplied, None | Some(Value::Null)) {
                        continue;
                    }
                    cols.push(quote_ident(profile.engine, &f.name));
                    owned.push(MssqlOwnedParam::from_json(
                        supplied.unwrap_or(&Value::Null),
                        Some(f.data_type),
                    ));
                    exprs.push(format!("@P{}", owned.len()));
                } else {
                    cols.push(quote_ident(profile.engine, &f.name));
                    owned.push(MssqlOwnedParam::from_json(
                        ins.properties.get(&f.name).unwrap_or(&Value::Null),
                        Some(f.data_type),
                    ));
                    exprs.push(format!("@P{}", owned.len()));
                }
            }
            cols.push(q_geom.clone());
            if let Some(ref g) = ins.geometry {
                owned.push(MssqlOwnedParam::Bytes(geojson_to_wkb(g)?));
                let wkb_p = owned.len();
                owned.push(MssqlOwnedParam::I64(req.srid as i64));
                let srid_p = owned.len();
                exprs.push(format!("{spatial_type}::STGeomFromWKB(@P{wkb_p}, @P{srid_p})"));
            } else {
                exprs.push("NULL".to_string());
            }

            let sql = format!(
                "INSERT INTO {q_table} ({}) OUTPUT {output_cols} VALUES ({})",
                cols.join(", "),
                exprs.join(", ")
            );
            let refs: Vec<&dyn tiberius::ToSql> = owned.iter().map(|p| p.as_tosql()).collect();
            let stream = client
                .query(&sql, &refs)
                .await
                .map_err(|e| DbError::Query(e.to_string()))?;
            let ret_row = stream
                .into_row()
                .await
                .map_err(|e| DbError::Query(e.to_string()))?
                .ok_or_else(|| DbError::Query("SQL Server INSERT 未返回主键值".into()))?;
            let mut new_pk = Map::new();
            for (i, pk) in req.primary_keys.iter().enumerate() {
                new_pk.insert(pk.clone(), mssql_row_cell_json(&ret_row, i));
            }
            refreshed_primary_keys.push(RefreshedPrimaryKey {
                client_id: ins.client_id.clone(),
                primary_key_values: new_pk,
            });
            inserted += 1;
        }

        Ok(WriteBackLayerDiffResult {
            inserted,
            updated,
            deleted,
            refreshed_primary_keys,
        })
    }
    .await;

    match tx_res {
        Ok(res) => {
            client
                .simple_query("COMMIT TRANSACTION")
                .await
                .map_err(|e| DbError::Query(e.to_string()))?;
            Ok(res)
        }
        Err(e) => {
            let _ = client.simple_query("ROLLBACK TRANSACTION").await;
            Err(e)
        }
    }
}

// ============================================================================
// Oracle Implementation
// ============================================================================

fn ora_val_to_json(v: &oracle_rs::Value) -> Value {
    if v.is_null() {
        return Value::Null;
    }
    if let Some(i) = v.as_i64() {
        return Value::from(i);
    }
    if let Some(f) = v.as_f64() {
        return Number::from_f64(f).map(Value::Number).unwrap_or(Value::Null);
    }
    if let Some(s) = v.as_str() {
        return Value::String(s.to_string());
    }
    if let Some(b) = v.as_bytes() {
        return Value::String(format!("0x{}", bytes_to_hex(b)));
    }
    Value::String(format!("{v:?}"))
}

fn json_to_ora_val(v: &Value) -> oracle_rs::Value {
    match v {
        Value::Null => oracle_rs::Value::Null,
        Value::Bool(b) => oracle_rs::Value::Integer(if *b { 1 } else { 0 }),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                oracle_rs::Value::Integer(i)
            } else if let Some(f) = n.as_f64() {
                oracle_rs::Value::Float(f)
            } else {
                oracle_rs::Value::String(n.to_string())
            }
        }
        Value::String(s) => oracle_rs::Value::String(s.clone()),
        Value::Array(_) | Value::Object(_) => oracle_rs::Value::String(v.to_string()),
    }
}

async fn oracle_load_spatial_table(
    profile: &ConnectionProfile,
    schema: &str,
    table: &str,
    geom_col_opt: Option<&str>,
    limit: usize,
) -> Result<LoadedSpatialLayer> {
    let owner = schema.trim().to_ascii_uppercase();
    let tbl = table.trim().to_ascii_uppercase();
    let cols = list_columns(profile, &owner, &tbl).await?;
    if cols.is_empty() {
        return Err(DbError::Query(format!(
            "Oracle 表 '{owner}.{tbl}' 不存在或未读取到字段。"
        )));
    }
    let conn = crate::oracle::connect_oracle(profile).await?;
    let owner_esc = owner.replace('\'', "''");
    let tbl_esc = tbl.replace('\'', "''");
    let mut auto_cols: HashSet<String> = HashSet::new();
    if let Ok(id_res) = conn
        .query(
            &format!(
                "SELECT column_name FROM all_tab_identity_cols WHERE owner = '{owner_esc}' AND table_name = '{tbl_esc}'"
            ),
            &[],
        )
        .await
    {
        for r in &id_res.rows {
            if let Some(name) = r.get_string(0) {
                auto_cols.insert(name.to_string());
            }
        }
    }
    for c in &cols {
        if c.default_value
            .as_deref()
            .is_some_and(|d| d.to_ascii_uppercase().contains(".NEXTVAL"))
        {
            auto_cols.insert(c.name.clone());
        }
    }

    let available_geom_cols: Vec<String> = cols
        .iter()
        .filter(|c| is_oracle_spatial_type(&c.data_type))
        .map(|c| c.name.clone())
        .collect();
    if available_geom_cols.is_empty() {
        return Err(DbError::Query(format!(
            "Oracle 表 '{owner}.{tbl}' 未检测到 SDO_GEOMETRY 列。"
        )));
    }
    let geom_col = match geom_col_opt {
        Some(c) if available_geom_cols.iter().any(|x| x.eq_ignore_ascii_case(c)) => {
            available_geom_cols
                .iter()
                .find(|x| x.eq_ignore_ascii_case(c))
                .cloned()
                .unwrap()
        }
        Some(c) if cols.iter().any(|x| x.name.eq_ignore_ascii_case(c)) => c.to_string(),
        Some(c) => {
            return Err(DbError::Query(format!(
                "表 '{owner}.{tbl}' 中不存在几何列 '{c}'。"
            )));
        }
        None => available_geom_cols[0].clone(),
    };

    let pk_cols: Vec<String> = cols
        .iter()
        .filter(|c| c.primary_key)
        .map(|c| c.name.clone())
        .collect();
    let fields: Vec<SpatialEditFieldDef> = cols
        .iter()
        .filter(|c| c.name != geom_col)
        .map(|c| SpatialEditFieldDef {
            name: c.name.clone(),
            data_type: map_db_type_to_field_type(&c.data_type),
            nullable: c.nullable,
            default_value: c.default_value.as_ref().map(|s| Value::String(s.clone())),
            width: None,
            primary_key: c.primary_key,
            auto_generated: auto_cols.contains(&c.name),
        })
        .collect();

    let attr_names: Vec<String> = fields.iter().map(|f| f.name.clone()).collect();
    let mut select_exprs: Vec<String> = attr_names
        .iter()
        .map(|c| format!("dbstudio_src.{}", quote_ident(profile.engine, c)))
        .collect();
    let q_geom = quote_ident(profile.engine, &geom_col);
    let src_geom = format!("dbstudio_src.{q_geom}");
    select_exprs.push(format!(
        "CASE WHEN {src_geom} IS NULL THEN NULL \
         WHEN TRUNC({src_geom}.SDO_GTYPE / 1000) = 2 THEN MDSYS.SDO_UTIL.TO_WKBGEOMETRY({src_geom}) \
         ELSE MDSYS.SDO_UTIL.TO_WKBGEOMETRY(MDSYS.SDO_CS.MAKE_2D({src_geom})) END AS \"__dbstudio_geom_wkb\""
    ));
    select_exprs.push(format!(
        "CASE WHEN {src_geom} IS NULL THEN NULL ELSE {src_geom}.SDO_SRID END AS \"__dbstudio_geom_srid\""
    ));

    let q_table = quote_qualified(profile.engine, &owner, &tbl);
    let sql = format!(
        "SELECT {} FROM {q_table} dbstudio_src WHERE ROWNUM <= {}",
        select_exprs.join(", "),
        limit + 1
    );
    let res = conn
        .query(&sql, &[])
        .await
        .map_err(|e| DbError::Query(e.to_string()))?;

    let truncated = res.rows.len() > limit;
    let omitted_rows = if truncated {
        let cnt_res = conn
            .query(&format!("SELECT COUNT(*) FROM {q_table}"), &[])
            .await
            .map_err(|e| DbError::Query(e.to_string()))?;
        let total = cnt_res.rows.first().and_then(|r| r.get_i64(0)).unwrap_or(0);
        (total as usize).saturating_sub(limit)
    } else {
        0
    };

    let mut detected_srid = None;
    let mut features = Vec::with_capacity(res.rows.len().min(limit));
    for (idx, row) in res.rows.iter().take(limit).enumerate() {
        let mut props = Map::new();
        for (i, attr) in attr_names.iter().enumerate() {
            let v = row.get(i).map(ora_val_to_json).unwrap_or(Value::Null);
            props.insert(attr.clone(), v);
        }
        let wkb_val = row.get(attr_names.len());
        let row_srid = row
            .get_i64(attr_names.len() + 1)
            .filter(|&v| v > 0)
            .map(|v| v as i32);
        if detected_srid.is_none() {
            detected_srid = row_srid;
        }
        let geom_val = wkb_val.and_then(|v| {
            if v.is_null() {
                None
            } else if let Some(b) = v.as_bytes() {
                wkb_to_geojson(b).ok().map(|(g, _)| g)
            } else if let Some(s) = v.as_str() {
                decode_geometry_text(s).map(|(g, _)| g)
            } else {
                None
            }
        });
        let pk_values = extract_pk_map(&pk_cols, &props);
        features.push(SpatialEditFeature {
            client_id: make_client_id(idx),
            primary_key_values: pk_values,
            geometry: geom_val,
            properties: props,
        });
    }

    let mut warnings = Vec::new();
    if truncated {
        warnings.push(format!(
            "表 '{owner}.{tbl}' 超过加载上限 {}，已截断省略 {} 行。",
            limit, omitted_rows
        ));
    }
    let geom_type = infer_geometry_type_from_features(&features);
    Ok(LoadedSpatialLayer {
        source_kind: "database_table".into(),
        engine: profile.engine,
        schema: owner,
        table: Some(tbl),
        sql: None,
        geometry_column: geom_col,
        available_geometry_columns: available_geom_cols,
        geometry_type: geom_type,
        srid: detected_srid.unwrap_or(4326),
        spatial_type: "geometry".into(),
        primary_keys: pk_cols,
        fields,
        features,
        truncated,
        omitted_rows,
        warnings,
    })
}

async fn oracle_load_spatial_query(
    profile: &ConnectionProfile,
    cleaned_sql: &str,
    geom_col_opt: Option<&str>,
    limit: usize,
) -> Result<LoadedSpatialLayer> {
    let conn = crate::oracle::connect_oracle(profile).await?;
    let probe_sql = format!("SELECT * FROM ({cleaned_sql}) WHERE ROWNUM <= 0");
    let probe = conn
        .query(&probe_sql, &[])
        .await
        .map_err(|e| DbError::Query(e.to_string()))?;
    let col_names: Vec<String> = crate::unique_columns(
        probe.columns.iter().map(|c| c.name.clone()).collect(),
    );
    if col_names.is_empty() {
        return Err(DbError::Query("查询未返回任何列。".into()));
    }

    let sdo_cols: Vec<String> = probe
        .columns
        .iter()
        .enumerate()
        .filter(|(_, c)| c.oracle_type == oracle_rs::OracleType::Object)
        .map(|(i, _)| col_names[i].clone())
        .collect();

    if let Some(req_col) = geom_col_opt {
        if !col_names.iter().any(|n| n.eq_ignore_ascii_case(req_col)) {
            return Err(DbError::Query(format!("查询结果中不存在几何列 '{req_col}'。")));
        }
    }

    if !sdo_cols.is_empty()
        && geom_col_opt.is_none_or(|c| sdo_cols.iter().any(|n| n.eq_ignore_ascii_case(c)))
    {
        let (geom_col, sdo_cols) =
            resolve_query_geometry_column(&col_names, sdo_cols, geom_col_opt)?;
        let attr_names: Vec<String> = col_names
            .iter()
            .filter(|n| n.as_str() != geom_col)
            .cloned()
            .collect();
        let mut select_exprs: Vec<String> = attr_names
            .iter()
            .map(|c| format!("dbstudio_src.{}", quote_ident(profile.engine, c)))
            .collect();
        let src_g = format!("dbstudio_src.{}", quote_ident(profile.engine, &geom_col));
        select_exprs.push(format!(
            "CASE WHEN {src_g} IS NULL THEN NULL \
             WHEN TRUNC({src_g}.SDO_GTYPE / 1000) = 2 THEN MDSYS.SDO_UTIL.TO_WKBGEOMETRY({src_g}) \
             ELSE MDSYS.SDO_UTIL.TO_WKBGEOMETRY(MDSYS.SDO_CS.MAKE_2D({src_g})) END AS \"__dbstudio_geom_wkb\""
        ));
        select_exprs.push(format!(
            "CASE WHEN {src_g} IS NULL THEN NULL ELSE {src_g}.SDO_SRID END AS \"__dbstudio_geom_srid\""
        ));

        let outer_sql = format!(
            "SELECT {} FROM ({cleaned_sql}) dbstudio_src WHERE ROWNUM <= {}",
            select_exprs.join(", "),
            limit + 1
        );
        let res = conn
            .query(&outer_sql, &[])
            .await
            .map_err(|e| DbError::Query(e.to_string()))?;

        let truncated = res.rows.len() > limit;
        let omitted_rows = if truncated {
            let cnt_res = conn
                .query(&format!("SELECT COUNT(*) FROM ({cleaned_sql})"), &[])
                .await
                .map_err(|e| DbError::Query(e.to_string()))?;
            let total = cnt_res.rows.first().and_then(|r| r.get_i64(0)).unwrap_or(0);
            (total as usize).saturating_sub(limit)
        } else {
            0
        };

        let mut detected_srid = None;
        let mut prop_rows = Vec::with_capacity(res.rows.len().min(limit));
        let mut features = Vec::with_capacity(res.rows.len().min(limit));
        for (idx, row) in res.rows.iter().take(limit).enumerate() {
            let mut props = Map::new();
            for (i, attr) in attr_names.iter().enumerate() {
                props.insert(attr.clone(), row.get(i).map(ora_val_to_json).unwrap_or(Value::Null));
            }
            let wkb_val = row.get(attr_names.len());
            let row_srid = row
                .get_i64(attr_names.len() + 1)
                .filter(|&v| v > 0)
                .map(|v| v as i32);
            if detected_srid.is_none() {
                detected_srid = row_srid;
            }
            let geom_val = wkb_val.and_then(|v| {
                if v.is_null() {
                    None
                } else if let Some(b) = v.as_bytes() {
                    wkb_to_geojson(b).ok().map(|(g, _)| g)
                } else {
                    None
                }
            });
            prop_rows.push(props.clone());
            features.push(SpatialEditFeature {
                client_id: make_client_id(idx),
                primary_key_values: None,
                geometry: geom_val,
                properties: props,
            });
        }
        let fields = infer_fields_from_rows(&col_names, &geom_col, &prop_rows);
        let mut warnings = Vec::new();
        if truncated {
            warnings.push(format!(
                "查询结果超过加载上限 {}，已截断省略 {} 行。",
                limit, omitted_rows
            ));
        }
        let geom_type = infer_geometry_type_from_features(&features);
        return Ok(LoadedSpatialLayer {
            source_kind: "database_query".into(),
            engine: profile.engine,
            schema: profile.user.clone().unwrap_or_else(|| "SYSTEM".into()).to_ascii_uppercase(),
            table: None,
            sql: Some(cleaned_sql.to_string()),
            geometry_column: geom_col,
            available_geometry_columns: sdo_cols,
            geometry_type: geom_type,
            srid: detected_srid.unwrap_or(4326),
            spatial_type: "geometry".into(),
            primary_keys: Vec::new(),
            fields,
            features,
            truncated,
            omitted_rows,
            warnings,
        });
    }

    // Fallback for WKT/GeoJSON/hex WKB queries
    let outer_sql = format!(
        "SELECT * FROM ({cleaned_sql}) WHERE ROWNUM <= {}",
        limit + 1
    );
    let res = conn
        .query(&outer_sql, &[])
        .await
        .map_err(|e| DbError::Query(e.to_string()))?;
    let truncated = res.rows.len() > limit;
    let omitted_rows = if truncated {
        let cnt_res = conn
            .query(&format!("SELECT COUNT(*) FROM ({cleaned_sql})"), &[])
            .await
            .map_err(|e| DbError::Query(e.to_string()))?;
        let total = cnt_res.rows.first().and_then(|r| r.get_i64(0)).unwrap_or(0);
        (total as usize).saturating_sub(limit)
    } else {
        0
    };

    let mut geom_hits = vec![0usize; col_names.len()];
    let mut decoded_rows = Vec::new();
    for row in res.rows.iter().take(limit) {
        let mut cells = Vec::with_capacity(col_names.len());
        for i in 0..col_names.len() {
            let v = row.get(i);
            let dec = v.and_then(|val| {
                if val.is_null() {
                    None
                } else if let Some(b) = val.as_bytes() {
                    decode_geometry_bytes(b)
                } else if let Some(s) = val.as_str() {
                    decode_geometry_text(s)
                } else {
                    None
                }
            });
            if dec.is_some() {
                geom_hits[i] += 1;
            }
            cells.push((dec, v.map(ora_val_to_json).unwrap_or(Value::Null)));
        }
        decoded_rows.push(cells);
    }

    let detected_geom_cols: Vec<String> = col_names
        .iter()
        .enumerate()
        .filter(|(i, _)| geom_hits[*i] > 0)
        .map(|(_, n)| n.clone())
        .collect();
    let (geom_col, sdo_cols) =
        resolve_query_geometry_column(&col_names, detected_geom_cols, geom_col_opt)?;
    let geom_idx = col_names.iter().position(|n| n == &geom_col).unwrap();

    let mut detected_srid = None;
    let mut prop_rows = Vec::with_capacity(decoded_rows.len());
    let mut features = Vec::with_capacity(decoded_rows.len());
    for (idx, cells) in decoded_rows.into_iter().enumerate() {
        let mut props = Map::new();
        let mut geom_val = None;
        for (i, (dec, jv)) in cells.into_iter().enumerate() {
            if i == geom_idx {
                if let Some((g, s)) = dec {
                    if detected_srid.is_none() {
                        detected_srid = s;
                    }
                    geom_val = Some(g);
                }
            } else {
                props.insert(col_names[i].clone(), jv);
            }
        }
        prop_rows.push(props.clone());
        features.push(SpatialEditFeature {
            client_id: make_client_id(idx),
            primary_key_values: None,
            geometry: geom_val,
            properties: props,
        });
    }
    let fields = infer_fields_from_rows(&col_names, &geom_col, &prop_rows);
    let mut warnings = Vec::new();
    if truncated {
        warnings.push(format!(
            "查询结果超过加载上限 {}，已截断省略 {} 行。",
            limit, omitted_rows
        ));
    }
    let geom_type = infer_geometry_type_from_features(&features);
    Ok(LoadedSpatialLayer {
        source_kind: "database_query".into(),
        engine: profile.engine,
        schema: profile.user.clone().unwrap_or_else(|| "SYSTEM".into()).to_ascii_uppercase(),
        table: None,
        sql: Some(cleaned_sql.to_string()),
        geometry_column: geom_col,
        available_geometry_columns: sdo_cols,
        geometry_type: geom_type,
        srid: detected_srid.unwrap_or(4326),
        spatial_type: "geometry".into(),
        primary_keys: Vec::new(),
        fields,
        features,
        truncated,
        omitted_rows,
        warnings,
    })
}

async fn oracle_save_new_table(
    profile: &ConnectionProfile,
    req: &SaveSpatialTableRequest,
) -> Result<SaveSpatialTableResult> {
    let owner = if req.schema.trim().is_empty() {
        profile.user.as_deref().unwrap_or("SYSTEM").to_ascii_uppercase()
    } else {
        req.schema.trim().to_ascii_uppercase()
    };
    let tbl = req.table.trim().to_ascii_uppercase();
    let conn = crate::oracle::connect_oracle(profile).await?;
    let chk = conn
        .query(
            "SELECT 1 FROM all_tables WHERE owner = :1 AND table_name = :2",
            &[
                oracle_rs::Value::String(owner.clone()),
                oracle_rs::Value::String(tbl.clone()),
            ],
        )
        .await
        .map_err(|e| DbError::Query(e.to_string()))?;
    let exists = !chk.rows.is_empty();
    if exists && !req.overwrite {
        return Err(DbError::Query(format!(
            "目标表 '{owner}.{tbl}' 已存在；若需覆盖请启用 overwrite 选项。"
        )));
    }
    let q_table = quote_qualified(profile.engine, &owner, &tbl);
    if exists && req.overwrite {
        conn.execute(&format!("DROP TABLE {q_table} PURGE"), &[])
            .await
            .map_err(|e| DbError::Query(e.to_string()))?;
    }

    let has_pk_or_fid = req
        .fields
        .iter()
        .any(|f| f.primary_key || f.name.eq_ignore_ascii_case("fid"));
    let mut col_defs = Vec::new();
    if !has_pk_or_fid {
        col_defs.push("\"FID\" NUMBER(19) GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY".to_string());
    }
    append_save_field_defs(profile.engine, &req.fields, &mut col_defs);
    let q_geom = quote_ident(profile.engine, &req.geometry_column);
    col_defs.push(format!("{q_geom} MDSYS.SDO_GEOMETRY"));
    append_composite_pk_constraint(profile.engine, &req.fields, &mut col_defs);

    conn.execute(&format!("CREATE TABLE {q_table} ({})", col_defs.join(", ")), &[])
        .await
        .map_err(|e| DbError::Query(e.to_string()))?;

    let col_list = req
        .fields
        .iter()
        .map(|f| quote_ident(profile.engine, &f.name))
        .chain(std::iter::once(q_geom.clone()))
        .collect::<Vec<_>>()
        .join(", ");

    let insert_res: Result<usize> = async {
        let mut count = 0usize;
        for feat in &req.features {
            let mut params: Vec<oracle_rs::Value> = Vec::with_capacity(req.fields.len() + 2);
            let mut exprs: Vec<String> = Vec::with_capacity(req.fields.len() + 1);
            for f in &req.fields {
                params.push(json_to_ora_val(
                    feat.properties.get(&f.name).unwrap_or(&Value::Null),
                ));
                exprs.push(format!(":{}", params.len()));
            }
            if let Some(ref g) = feat.geometry {
                let wkb = geojson_to_wkb(g)?;
                params.push(oracle_rs::Value::Bytes(wkb));
                let wkb_p = params.len();
                if req.srid > 0 {
                    params.push(oracle_rs::Value::Integer(req.srid as i64));
                    let srid_p = params.len();
                    exprs.push(format!("MDSYS.SDO_UTIL.FROM_WKBGEOMETRY(:{wkb_p}, :{srid_p})"));
                } else {
                    exprs.push(format!("MDSYS.SDO_UTIL.FROM_WKBGEOMETRY(:{wkb_p})"));
                }
            } else {
                exprs.push("CAST(NULL AS MDSYS.SDO_GEOMETRY)".to_string());
            }
            let sql = format!(
                "INSERT INTO {q_table} ({col_list}) VALUES ({})",
                exprs.join(", ")
            );
            conn.execute_dml_sql(&sql, &params)
                .await
                .map_err(|e| DbError::Query(e.to_string()))?;
            count += 1;
        }
        conn.commit()
            .await
            .map_err(|e| DbError::Query(e.to_string()))?;
        Ok(count)
    }
    .await;

    match insert_res {
        Ok(inserted_rows) => Ok(SaveSpatialTableResult {
            schema: owner,
            table: tbl,
            geometry_column: req.geometry_column.clone(),
            srid: req.srid,
            inserted_rows,
        }),
        Err(e) => {
            let _ = conn.rollback().await;
            let _ = conn.execute(&format!("DROP TABLE {q_table} PURGE"), &[]).await;
            Err(e)
        }
    }
}

async fn oracle_write_back(
    profile: &ConnectionProfile,
    req: &WriteBackLayerDiffRequest,
) -> Result<WriteBackLayerDiffResult> {
    let owner = if req.schema.trim().is_empty() {
        profile.user.as_deref().unwrap_or("SYSTEM").to_ascii_uppercase()
    } else {
        req.schema.trim().to_ascii_uppercase()
    };
    let conn = crate::oracle::connect_oracle(profile).await?;
    let q_table = quote_qualified(profile.engine, &owner, &req.table);
    let pk_set: HashSet<&str> = req.primary_keys.iter().map(String::as_str).collect();
    let field_map: HashMap<&str, &SpatialEditFieldDef> =
        req.fields.iter().map(|f| (f.name.as_str(), f)).collect();

    let tx_res: Result<WriteBackLayerDiffResult> = async {
        // 1. Deletes
        let mut deleted = 0usize;
        let del_where = req
            .primary_keys
            .iter()
            .enumerate()
            .map(|(i, pk)| format!("{} = :{}", quote_ident(profile.engine, pk), i + 1))
            .collect::<Vec<_>>()
            .join(" AND ");
        let del_sql = format!("DELETE FROM {q_table} WHERE {del_where}");
        for del in &req.deletes {
            let params: Vec<oracle_rs::Value> = req
                .primary_keys
                .iter()
                .map(|pk| json_to_ora_val(del.primary_key_values.get(pk).unwrap_or(&Value::Null)))
                .collect();
            let affected = conn
                .execute_dml_sql(&del_sql, &params)
                .await
                .map_err(|e| DbError::Query(e.to_string()))?;
            if affected != 1 {
                return Err(DbError::Query(format!(
                    "Oracle DELETE 预期影响 1 行，实际影响 {affected} 行，已回滚事务。"
                )));
            }
            deleted += 1;
        }

        // 2. Updates
        let non_pk_fields: Vec<&SpatialEditFieldDef> = req
            .fields
            .iter()
            .filter(|f| !pk_set.contains(f.name.as_str()))
            .collect();
        let mut updated = 0usize;
        let q_geom = quote_ident(profile.engine, &req.geometry_column);
        for upd in &req.updates {
            let mut params: Vec<oracle_rs::Value> = Vec::new();
            let mut sets: Vec<String> = Vec::new();
            for f in &non_pk_fields {
                params.push(json_to_ora_val(
                    upd.properties.get(&f.name).unwrap_or(&Value::Null),
                ));
                sets.push(format!(
                    "{} = :{}",
                    quote_ident(profile.engine, &f.name),
                    params.len()
                ));
            }
            if let Some(ref g) = upd.geometry {
                params.push(oracle_rs::Value::Bytes(geojson_to_wkb(g)?));
                let wkb_p = params.len();
                if req.srid > 0 {
                    params.push(oracle_rs::Value::Integer(req.srid as i64));
                    let srid_p = params.len();
                    sets.push(format!(
                        "{q_geom} = MDSYS.SDO_UTIL.FROM_WKBGEOMETRY(:{wkb_p}, :{srid_p})"
                    ));
                } else {
                    sets.push(format!("{q_geom} = MDSYS.SDO_UTIL.FROM_WKBGEOMETRY(:{wkb_p})"));
                }
            } else {
                sets.push(format!("{q_geom} = CAST(NULL AS MDSYS.SDO_GEOMETRY)"));
            }
            let pk_map = upd.primary_key_values.as_ref().unwrap();
            let mut preds = Vec::with_capacity(req.primary_keys.len());
            for pk in &req.primary_keys {
                params.push(json_to_ora_val(pk_map.get(pk).unwrap_or(&Value::Null)));
                preds.push(format!(
                    "{} = :{}",
                    quote_ident(profile.engine, pk),
                    params.len()
                ));
            }
            let sql = format!(
                "UPDATE {q_table} SET {} WHERE {}",
                sets.join(", "),
                preds.join(" AND ")
            );
            let affected = conn
                .execute_dml_sql(&sql, &params)
                .await
                .map_err(|e| DbError::Query(e.to_string()))?;
            if affected != 1 {
                return Err(DbError::Query(format!(
                    "Oracle UPDATE 预期影响 1 行，实际影响 {affected} 行，已回滚事务。"
                )));
            }
            updated += 1;
        }

        // 3. Inserts
        let mut inserted = 0usize;
        let mut refreshed_primary_keys = Vec::new();
        for ins in &req.inserts {
            let mut cols: Vec<String> = Vec::new();
            let mut in_params: Vec<oracle_rs::Value> = Vec::new();
            let mut exprs: Vec<String> = Vec::new();
            let mut omitted_pks: Vec<String> = Vec::new();

            for pk in &req.primary_keys {
                if !req.fields.iter().any(|f| &f.name == pk) {
                    let supplied = ins
                        .primary_key_values
                        .as_ref()
                        .and_then(|m| m.get(pk))
                        .or_else(|| ins.properties.get(pk));
                    let is_auto = field_map.get(pk.as_str()).is_some_and(|f| f.auto_generated);
                    if is_auto && matches!(supplied, None | Some(Value::Null)) {
                        omitted_pks.push(pk.clone());
                    } else if let Some(v) = supplied {
                        cols.push(quote_ident(profile.engine, pk));
                        in_params.push(json_to_ora_val(v));
                        exprs.push(format!(":{}", in_params.len()));
                    }
                }
            }
            for f in &req.fields {
                if pk_set.contains(f.name.as_str()) {
                    let supplied = ins
                        .primary_key_values
                        .as_ref()
                        .and_then(|m| m.get(&f.name))
                        .or_else(|| ins.properties.get(&f.name));
                    if f.auto_generated && matches!(supplied, None | Some(Value::Null)) {
                        omitted_pks.push(f.name.clone());
                        continue;
                    }
                    cols.push(quote_ident(profile.engine, &f.name));
                    in_params.push(json_to_ora_val(supplied.unwrap_or(&Value::Null)));
                    exprs.push(format!(":{}", in_params.len()));
                } else {
                    cols.push(quote_ident(profile.engine, &f.name));
                    in_params.push(json_to_ora_val(
                        ins.properties.get(&f.name).unwrap_or(&Value::Null),
                    ));
                    exprs.push(format!(":{}", in_params.len()));
                }
            }
            cols.push(q_geom.clone());
            if let Some(ref g) = ins.geometry {
                in_params.push(oracle_rs::Value::Bytes(geojson_to_wkb(g)?));
                let wkb_p = in_params.len();
                if req.srid > 0 {
                    in_params.push(oracle_rs::Value::Integer(req.srid as i64));
                    let srid_p = in_params.len();
                    exprs.push(format!("MDSYS.SDO_UTIL.FROM_WKBGEOMETRY(:{wkb_p}, :{srid_p})"));
                } else {
                    exprs.push(format!("MDSYS.SDO_UTIL.FROM_WKBGEOMETRY(:{wkb_p})"));
                }
            } else {
                exprs.push("CAST(NULL AS MDSYS.SDO_GEOMETRY)".to_string());
            }

            let mut new_pk = Map::new();
            for pk in &req.primary_keys {
                if !omitted_pks.contains(pk) {
                    if let Some(v) = ins
                        .primary_key_values
                        .as_ref()
                        .and_then(|m| m.get(pk))
                        .or_else(|| ins.properties.get(pk))
                    {
                        new_pk.insert(pk.clone(), v.clone());
                    }
                }
            }

            if omitted_pks.is_empty() {
                let sql = format!(
                    "INSERT INTO {q_table} ({}) VALUES ({})",
                    cols.join(", "),
                    exprs.join(", ")
                );
                conn.execute_dml_sql(&sql, &in_params)
                    .await
                    .map_err(|e| DbError::Query(e.to_string()))?;
            } else {
                let mut bind_params: Vec<oracle_rs::BindParam> = in_params
                    .into_iter()
                    .map(oracle_rs::BindParam::input)
                    .collect();
                let ret_cols = omitted_pks
                    .iter()
                    .map(|pk| quote_ident(profile.engine, pk))
                    .collect::<Vec<_>>()
                    .join(", ");
                let mut into_phs = Vec::with_capacity(omitted_pks.len());
                let out_start = bind_params.len();
                for pk in &omitted_pks {
                    let ft = field_map.get(pk.as_str()).map(|f| f.data_type);
                    let ora_ty = match ft {
                        Some(SpatialFieldType::String) => oracle_rs::OracleType::Varchar,
                        _ => oracle_rs::OracleType::Number,
                    };
                    bind_params.push(oracle_rs::BindParam::output(ora_ty, 128));
                    into_phs.push(format!(":{}", bind_params.len()));
                }
                let sql = format!(
                    "INSERT INTO {q_table} ({}) VALUES ({}) RETURNING {ret_cols} INTO {}",
                    cols.join(", "),
                    exprs.join(", "),
                    into_phs.join(", ")
                );
                let plsql_res = conn
                    .execute_plsql(&sql, &bind_params)
                    .await
                    .map_err(|e| DbError::Query(e.to_string()))?;
                for (offset, pk) in omitted_pks.iter().enumerate() {
                    let val = plsql_res
                        .get(offset)
                        .or_else(|| plsql_res.get(out_start + offset))
                        .map(ora_val_to_json)
                        .unwrap_or(Value::Null);
                    new_pk.insert(pk.clone(), val);
                }
            }

            refreshed_primary_keys.push(RefreshedPrimaryKey {
                client_id: ins.client_id.clone(),
                primary_key_values: new_pk,
            });
            inserted += 1;
        }

        conn.commit()
            .await
            .map_err(|e| DbError::Query(e.to_string()))?;
        Ok(WriteBackLayerDiffResult {
            inserted,
            updated,
            deleted,
            refreshed_primary_keys,
        })
    }
    .await;

    if tx_res.is_err() {
        let _ = conn.rollback().await;
    }
    tx_res
}

// ============================================================================
// Unit Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sqlite_profile(path: &std::path::Path) -> ConnectionProfile {
        ConnectionProfile::new_sqlite("test-sqlite", path.display().to_string())
    }

    #[test]
    fn wkb_geojson_and_gpkg_spatialite_roundtrip() {
        let pt = json!({ "type": "Point", "coordinates": [116.4, 39.9] });
        let wkb = geojson_to_wkb(&pt).unwrap();
        let (back, _) = wkb_to_geojson(&wkb).unwrap();
        assert_eq!(back, pt);

        let gpkg = encode_geopackage_geometry(&wkb, 4326).unwrap();
        let (gpkg_wkb, srid) = decode_geopackage_geometry(&gpkg).unwrap();
        assert_eq!(srid, Some(4326));
        assert_eq!(gpkg_wkb, wkb);

        let spl = encode_spatialite_geometry(&wkb, 4326).unwrap();
        assert!(is_spatialite_blob(&spl));
        let (spl_wkb, spl_srid) = decode_spatialite_geometry(&spl).unwrap();
        assert_eq!(spl_srid, Some(4326));
        let (spl_back, _) = wkb_to_geojson(&spl_wkb).unwrap();
        assert_eq!(spl_back, pt);
    }

    #[test]
    fn readonly_query_validation_and_sqlserver_orderby_stripping() {
        assert!(validate_readonly_spatial_query("SELECT * FROM parks; ").is_ok());
        assert!(validate_readonly_spatial_query("-- c\nWITH cte AS (SELECT 1) SELECT * FROM cte").is_ok());
        assert!(validate_readonly_spatial_query("SELECT REPLACE(name, 'a', 'b'), geom FROM parks; -- c").is_ok());
        assert!(validate_readonly_spatial_query("DELETE FROM parks").is_err());
        assert!(validate_readonly_spatial_query("SELECT 1; DROP TABLE parks").is_err());
        assert!(validate_readonly_spatial_query("REPLACE INTO parks VALUES (1)").is_err());
        assert!(validate_readonly_spatial_query("SELECT * FROM parks INTO new_parks").is_err());
        assert!(validate_readonly_spatial_query("PRAGMA table_info(parks)").is_err());

        let stripped = strip_sqlserver_top_level_order_by("SELECT id, geom FROM dbo.parks ORDER BY id DESC");
        assert_eq!(stripped, "SELECT id, geom FROM dbo.parks");
        let kept = strip_sqlserver_top_level_order_by("SELECT TOP 10 id, geom FROM dbo.parks ORDER BY id DESC");
        assert!(kept.contains("ORDER BY"));
    }

    #[test]
    fn pg_type_mapping_covers_numeric_bool_and_temporal_types() {
        use tokio_postgres::types::Type;
        assert_eq!(map_pg_type_to_field_type(&Type::INT2), SpatialFieldType::Integer);
        assert_eq!(map_pg_type_to_field_type(&Type::INT4), SpatialFieldType::Integer);
        assert_eq!(map_pg_type_to_field_type(&Type::INT8), SpatialFieldType::Integer64);
        assert_eq!(map_pg_type_to_field_type(&Type::FLOAT4), SpatialFieldType::Real);
        assert_eq!(map_pg_type_to_field_type(&Type::FLOAT8), SpatialFieldType::Real);
        assert_eq!(map_pg_type_to_field_type(&Type::NUMERIC), SpatialFieldType::Real);
        assert_eq!(map_pg_type_to_field_type(&Type::BOOL), SpatialFieldType::Boolean);
        assert_eq!(map_pg_type_to_field_type(&Type::DATE), SpatialFieldType::Date);
        assert_eq!(map_pg_type_to_field_type(&Type::TIMESTAMP), SpatialFieldType::DateTime);
        assert_eq!(map_pg_type_to_field_type(&Type::TIMESTAMPTZ), SpatialFieldType::DateTime);
        assert_eq!(map_pg_type_to_field_type(&Type::TEXT), SpatialFieldType::String);
    }

    #[tokio::test]
    async fn sqlite_save_new_load_and_write_back_roundtrip() {
        let dir = std::env::temp_dir().join(format!("dbstudio-spatial-edit-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("test_edit.gpkg");
        let profile = sqlite_profile(&db_path);

        let save_req = SaveSpatialTableRequest {
            schema: "main".into(),
            table: "parks".into(),
            geometry_column: "geom".into(),
            geometry_type: "Polygon".into(),
            srid: 4326,
            spatial_type: None,
            create_spatial_index: false,
            overwrite: false,
            fields: vec![
                SpatialEditFieldDef {
                    name: "name".into(),
                    data_type: SpatialFieldType::String,
                    nullable: false,
                    default_value: None,
                    width: None,
                    primary_key: false,
                    auto_generated: false,
                },
                SpatialEditFieldDef {
                    name: "area_ha".into(),
                    data_type: SpatialFieldType::Real,
                    nullable: true,
                    default_value: None,
                    width: None,
                    primary_key: false,
                    auto_generated: false,
                },
            ],
            features: vec![
                SpatialEditFeature {
                    client_id: "c1".into(),
                    primary_key_values: None,
                    geometry: Some(json!({
                        "type": "Polygon",
                        "coordinates": [[[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0], [0.0, 0.0]]]
                    })),
                    properties: serde_json::from_value(json!({"name": "Alpha", "area_ha": 12.5})).unwrap(),
                },
                SpatialEditFeature {
                    client_id: "c2".into(),
                    primary_key_values: None,
                    geometry: Some(json!({
                        "type": "Polygon",
                        "coordinates": [[[2.0, 2.0], [3.0, 2.0], [3.0, 3.0], [2.0, 3.0], [2.0, 2.0]]]
                    })),
                    properties: serde_json::from_value(json!({"name": "Beta", "area_ha": 4.0})).unwrap(),
                },
            ],
        };
        let saved = save_layer_as_new_table(&profile, &save_req).await.unwrap();
        assert_eq!(saved.inserted_rows, 2);

        // Save without overwrite must fail
        assert!(save_layer_as_new_table(&profile, &save_req).await.is_err());

        // Load table
        let loaded = load_spatial_table(&profile, "main", "parks", None, 1000).await.unwrap();
        assert_eq!(loaded.primary_keys, vec!["fid"]);
        assert_eq!(loaded.features.len(), 2);
        assert_eq!(loaded.srid, 4326);

        // Write back: delete feature 2, update feature 1, insert feature 3 (auto PK)
        let f1_pk = loaded.features[0].primary_key_values.clone().unwrap();
        let f2_pk = loaded.features[1].primary_key_values.clone().unwrap();
        let wb_res = write_back_layer_diff(
            &profile,
            &WriteBackLayerDiffRequest {
                schema: "main".into(),
                table: "parks".into(),
                geometry_column: "geom".into(),
                srid: 4326,
                spatial_type: None,
                primary_keys: loaded.primary_keys.clone(),
                fields: loaded.fields.clone(),
                inserts: vec![SpatialEditFeature {
                    client_id: "new_1".into(),
                    primary_key_values: None,
                    geometry: Some(json!({
                        "type": "Polygon",
                        "coordinates": [[[5.0, 5.0], [6.0, 5.0], [6.0, 6.0], [5.0, 6.0], [5.0, 5.0]]]
                    })),
                    properties: serde_json::from_value(json!({"name": "Gamma", "area_ha": 9.0})).unwrap(),
                }],
                updates: vec![SpatialEditFeature {
                    client_id: loaded.features[0].client_id.clone(),
                    primary_key_values: Some(f1_pk),
                    geometry: loaded.features[0].geometry.clone(),
                    properties: serde_json::from_value(json!({"name": "AlphaUpdated", "area_ha": 15.0})).unwrap(),
                }],
                deletes: vec![DeleteFeatureKey {
                    primary_key_values: f2_pk,
                }],
            },
        )
        .await
        .unwrap();

        assert_eq!(wb_res.inserted, 1);
        assert_eq!(wb_res.updated, 1);
        assert_eq!(wb_res.deleted, 1);
        assert_eq!(wb_res.refreshed_primary_keys.len(), 1);
        assert_eq!(
            wb_res.refreshed_primary_keys[0].primary_key_values.get("fid"),
            Some(&json!(3))
        );

        let reloaded = load_spatial_query(
            &profile,
            "SELECT fid, name, area_ha, geom FROM parks ORDER BY fid;",
            None,
            1,
        )
        .await
        .unwrap();
        assert!(reloaded.truncated);
        assert_eq!(reloaded.omitted_rows, 1);
        assert_eq!(reloaded.features[0].properties.get("name"), Some(&json!("AlphaUpdated")));

        // All-NULL geometry rows with explicit geometry_column should still succeed
        let all_null_q = load_spatial_query(
            &profile,
            "SELECT fid, name, NULL AS custom_geom FROM parks",
            Some("CUSTOM_GEOM"),
            100,
        )
        .await
        .unwrap();
        assert_eq!(all_null_q.geometry_column, "custom_geom");
        assert_eq!(all_null_q.features.len(), 2);
        assert!(all_null_q.features.iter().all(|f| f.geometry.is_none()));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn composite_pk_ddl_helpers_cover_all_five_dialects() {
        let fields = vec![
            SpatialEditFieldDef {
                name: "region_code".into(),
                data_type: SpatialFieldType::String,
                nullable: true, // PK must still emit NOT NULL
                default_value: None,
                width: None, // unconstrained string PK
                primary_key: true,
                auto_generated: false,
            },
            SpatialEditFieldDef {
                name: "item_id".into(),
                data_type: SpatialFieldType::Integer,
                nullable: false,
                default_value: None,
                width: None,
                primary_key: true,
                auto_generated: false,
            },
            SpatialEditFieldDef {
                name: "label".into(),
                data_type: SpatialFieldType::String,
                nullable: true,
                default_value: None,
                width: None,
                primary_key: false,
                auto_generated: false,
            },
        ];

        for (engine, expected_cols, expected_pk) in [
            (
                DatabaseEngine::Sqlite,
                vec![
                    "\"region_code\" TEXT NOT NULL",
                    "\"item_id\" INTEGER NOT NULL",
                    "\"label\" TEXT",
                ],
                "PRIMARY KEY (\"region_code\", \"item_id\")",
            ),
            (
                DatabaseEngine::Postgres,
                vec![
                    "\"region_code\" TEXT NOT NULL",
                    "\"item_id\" INTEGER NOT NULL",
                    "\"label\" TEXT",
                ],
                "PRIMARY KEY (\"region_code\", \"item_id\")",
            ),
            (
                DatabaseEngine::Mysql,
                vec![
                    "`region_code` VARCHAR(255) NOT NULL",
                    "`item_id` INT NOT NULL",
                    "`label` TEXT",
                ],
                "PRIMARY KEY (`region_code`, `item_id`)",
            ),
            (
                DatabaseEngine::Mariadb,
                vec![
                    "`region_code` VARCHAR(255) NOT NULL",
                    "`item_id` INT NOT NULL",
                    "`label` TEXT",
                ],
                "PRIMARY KEY (`region_code`, `item_id`)",
            ),
            (
                DatabaseEngine::Sqlserver,
                vec![
                    "[region_code] NVARCHAR(255) NOT NULL",
                    "[item_id] INT NOT NULL",
                    "[label] NVARCHAR(MAX)",
                ],
                "PRIMARY KEY ([region_code], [item_id])",
            ),
            (
                DatabaseEngine::Oracle,
                vec![
                    "\"region_code\" VARCHAR2(4000) NOT NULL",
                    "\"item_id\" NUMBER(10) NOT NULL",
                    "\"label\" VARCHAR2(4000)",
                ],
                "PRIMARY KEY (\"region_code\", \"item_id\")",
            ),
        ] {
            let mut col_defs = Vec::new();
            append_save_field_defs(engine, &fields, &mut col_defs);
            assert_eq!(col_defs, expected_cols, "engine={engine:?}");
            append_composite_pk_constraint(engine, &fields, &mut col_defs);
            assert_eq!(col_defs.last().unwrap(), expected_pk, "engine={engine:?}");
        }
    }

    #[test]
    fn resolve_query_geometry_column_handles_explicit_zero_hit_and_errors() {
        let cols = vec!["id".into(), "name".into(), "my_shape".into()];
        let (geom_col, available) =
            resolve_query_geometry_column(&cols, vec![], Some("MY_SHAPE")).unwrap();
        assert_eq!(geom_col, "my_shape");
        assert_eq!(available, vec!["my_shape"]);

        assert!(resolve_query_geometry_column(&cols, vec![], Some("missing")).is_err());
        assert!(resolve_query_geometry_column(&cols, vec![], None).is_err());
    }
}
