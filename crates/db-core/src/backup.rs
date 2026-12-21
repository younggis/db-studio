//! Logical SQL dump / restore and SQL script execution helpers.

use std::io::Write;
use std::path::Path;

use serde_json::{Map, Value};
use storage_core::{ConnectionProfile, DatabaseEngine};

use crate::query_builder::quote_ident;
use crate::{ColumnInfo, QueryResult, Result};

fn sql_literal(val: &Value) -> String {
    match val {
        Value::Null => "NULL".into(),
        Value::Bool(b) => if *b { "TRUE".into() } else { "FALSE".into() },
        Value::Number(n) => n.to_string(),
        Value::String(s) => format!("'{}'", s.replace('\'', "''")),
        other => format!("'{}'", other.to_string().replace('\'', "''")),
    }
}

fn sql_literal_typed(engine: DatabaseEngine, data_type: &str, val: &Value) -> String {
    let t = data_type.to_ascii_lowercase();
    match val {
        Value::Null => "NULL".into(),
        Value::String(s) if engine == DatabaseEngine::Postgres => {
            if t.contains("geometry") || t.contains("geography") {
                let hex = s.trim().trim_start_matches("\\x");
                if !hex.is_empty() && hex.len() % 2 == 0 && hex.chars().all(|c| c.is_ascii_hexdigit()) {
                    format!("ST_GeomFromEWKB(decode('{}', 'hex'))", hex)
                } else {
                    sql_literal(val)
                }
            } else if t.contains("int") || t == "numeric" || t.contains("decimal") || t.contains("real") || t.contains("double") {
                if s.trim().parse::<f64>().is_ok() { s.trim().to_string() } else { sql_literal(val) }
            } else if t == "boolean" || t == "bool" {
                if s.eq_ignore_ascii_case("true") || s == "t" { "TRUE".into() }
                else if s.eq_ignore_ascii_case("false") || s == "f" { "FALSE".into() }
                else { sql_literal(val) }
            } else {
                sql_literal(val)
            }
        }
        _ => sql_literal(val),
    }
}

fn quote_qual(engine: DatabaseEngine, schema: &str, table: &str) -> String {
    if schema.trim().is_empty() || engine == DatabaseEngine::Sqlite {
        quote_ident(engine, table)
    } else {
        format!("{}.{}", quote_ident(engine, schema), quote_ident(engine, table))
    }
}

pub fn write_sql_inserts(
    output_path: &Path,
    engine: DatabaseEngine,
    table: &str,
    result: &QueryResult,
) -> Result<usize> {
    if let Some(parent) = output_path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let mut writer = std::io::BufWriter::with_capacity(256 * 1024, std::fs::File::create(output_path)?);
    let qt = quote_ident(engine, table);
    let cols = result.columns.iter().map(|c| quote_ident(engine, c)).collect::<Vec<_>>().join(", ");
    writeln!(writer, "-- DB Studio Next logical backup")?;
    writeln!(writer, "-- Table: {table}, Rows: {}", result.rows.len())?;
    writeln!(writer, "BEGIN;")?;
    for row in &result.rows {
        let vals = result.columns.iter().map(|c| row.get(c).map(sql_literal).unwrap_or_else(|| "NULL".into())).collect::<Vec<_>>().join(", ");
        writeln!(writer, "INSERT INTO {qt} ({cols}) VALUES ({vals});")?;
    }
    writeln!(writer, "COMMIT;")?;
    writer.flush()?;
    Ok(result.rows.len())
}

fn has_executable_sql(stmt: &str) -> bool {
    let mut rest = stmt.trim_start();
    loop {
        if let Some(r) = rest.strip_prefix("--") {
            rest = r.split_once('\n').map(|(_, x)| x).unwrap_or("").trim_start();
        } else if rest.starts_with("/*") {
            rest = rest.find("*/").map(|i| &rest[i + 2..]).unwrap_or("").trim_start();
        } else {
            break;
        }
    }
    !rest.trim().is_empty()
}

/// Splits a SQL script into individual executable statements, respecting quotes/comments.
pub fn split_sql_script(sql: &str) -> Vec<String> {
    let bytes = sql.as_bytes();
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut i = 0usize;
    let mut in_single = false;
    let mut in_double = false;
    let mut in_backtick = false;
    let mut dollar_tag: Option<Vec<u8>> = None;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(ref tag) = dollar_tag {
            if bytes[i..].starts_with(tag) {
                i += tag.len();
                dollar_tag = None;
                continue;
            }
            i += 1;
            continue;
        }
        if in_single {
            if b == b'\'' {
                if i + 1 < bytes.len() && bytes[i + 1] == b'\'' {
                    i += 2;
                    continue;
                }
                in_single = false;
            }
            i += 1;
            continue;
        }
        if in_double {
            if b == b'"' {
                if i + 1 < bytes.len() && bytes[i + 1] == b'"' {
                    i += 2;
                    continue;
                }
                in_double = false;
            }
            i += 1;
            continue;
        }
        if in_backtick {
            if b == b'`' {
                in_backtick = false;
            }
            i += 1;
            continue;
        }
        if b == b'-' && i + 1 < bytes.len() && bytes[i + 1] == b'-' {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            continue;
        }
        if b == b'$' {
            let mut j = i + 1;
            while j < bytes.len() && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_') {
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b'$' {
                dollar_tag = Some(bytes[i..=j].to_vec());
                i = j + 1;
                continue;
            }
        }
        match b {
            b'\'' => in_single = true,
            b'"' => in_double = true,
            b'`' => in_backtick = true,
            b';' => {
                let piece = sql[start..i].trim();
                if !piece.is_empty() && has_executable_sql(piece) {
                    out.push(piece.to_string());
                }
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    let tail = sql[start..].trim();
    if !tail.is_empty() && has_executable_sql(tail) {
        out.push(tail.to_string());
    }
    out
}

/// Executes every statement in a SQL script sequentially. Transaction wrapper statements
/// (BEGIN/COMMIT) are skipped because each statement uses its own bounded connection.
pub async fn execute_sql_script(profile: &ConnectionProfile, script: &str) -> Result<usize> {
    let stmts = split_sql_script(script);
    let mut executed = 0usize;
    for stmt in stmts {
        let upper = stmt.trim().trim_end_matches(';').trim().to_ascii_uppercase();
        if matches!(upper.as_str(), "BEGIN" | "BEGIN TRANSACTION" | "START TRANSACTION" | "COMMIT" | "END") {
            continue;
        }
        crate::execute_query(profile, &stmt, 1).await?;
        executed += 1;
    }
    Ok(executed)
}

async fn pg_table_ddl(profile: &ConnectionProfile, schema: &str, table: &str) -> Result<String> {
    let reg = format!(
        "{}.{}",
        quote_ident(DatabaseEngine::Postgres, schema),
        quote_ident(DatabaseEngine::Postgres, table)
    );
    let cols_sql = format!(
        "SELECT a.attname AS name, format_type(a.atttypid, a.atttypmod) AS typ, \
         CASE WHEN a.attnotnull THEN 'NO' ELSE 'YES' END AS nullable, \
         pg_get_expr(d.adbin, d.adrelid) AS def \
         FROM pg_attribute a LEFT JOIN pg_attrdef d ON d.adrelid=a.attrelid AND d.adnum=a.attnum \
         WHERE a.attrelid='{}'::regclass AND a.attnum>0 AND NOT a.attisdropped ORDER BY a.attnum",
        reg.replace('\'', "''")
    );
    let cols = crate::execute_query_full(profile, &cols_sql).await?;
    if cols.rows.is_empty() {
        return Err(crate::DbError::Query(format!("表 {schema}.{table} 不存在或无字段")));
    }
    let mut defs = Vec::new();
    let mut col_info = Vec::new();
    for row in &cols.rows {
        let name = row.get("name").and_then(|v| v.as_str()).unwrap_or("");
        let typ = row.get("typ").and_then(|v| v.as_str()).unwrap_or("text");
        let nullable = row.get("nullable").and_then(|v| v.as_str()).unwrap_or("YES") == "YES";
        let def = row.get("def").and_then(|v| v.as_str()).unwrap_or("");
        let is_serial = def.starts_with("nextval(");
        let mapped_typ = if is_serial && typ == "integer" {
            "SERIAL"
        } else if is_serial && typ == "bigint" {
            "BIGSERIAL"
        } else {
            typ
        };
        let mut line = format!("  {} {}", quote_ident(DatabaseEngine::Postgres, name), mapped_typ);
        if !def.is_empty() && !is_serial {
            line.push_str(&format!(" DEFAULT {def}"));
        }
        if !nullable {
            line.push_str(" NOT NULL");
        }
        defs.push(line);
        col_info.push(ColumnInfo { name: name.to_string(), data_type: mapped_typ.to_string(), nullable, primary_key: false, default_value: if def.is_empty() { None } else { Some(def.to_string()) } });
    }
    let pk_sql = format!(
        "SELECT a.attname AS name FROM pg_index i JOIN pg_attribute a ON a.attrelid=i.indrelid AND a.attnum=ANY(i.indkey) \
         WHERE i.indrelid='{}'::regclass AND i.indisprimary ORDER BY array_position(i.indkey, a.attnum)",
        reg.replace('\'', "''")
    );
    let pk_cols: Vec<String> = crate::execute_query_full(profile, &pk_sql)
        .await
        .map(|qr| qr.rows.iter().filter_map(|r| r.get("name").and_then(|v| v.as_str()).map(|s| quote_ident(DatabaseEngine::Postgres, s))).collect())
        .unwrap_or_default();
    if !pk_cols.is_empty() {
        defs.push(format!("  PRIMARY KEY ({})", pk_cols.join(", ")));
    }
    let ddl = format!("CREATE TABLE {} (\n{}\n);", quote_ident(DatabaseEngine::Postgres, table), defs.join(",\n"));
    let fk_sql = format!(
        "SELECT conname, pg_get_constraintdef(oid) AS def FROM pg_constraint \
         WHERE conrelid='{}'::regclass AND contype='f' ORDER BY conname",
        reg.replace('\'', "''")
    );
    let fks: Vec<String> = crate::execute_query_full(profile, &fk_sql)
        .await
        .map(|qr| qr.rows.iter().filter_map(|r| {
            let n = r.get("conname")?.as_str()?;
            let d = r.get("def")?.as_str()?;
            Some(format!("ALTER TABLE {} ADD CONSTRAINT {} {};", quote_ident(DatabaseEngine::Postgres, table), quote_ident(DatabaseEngine::Postgres, n), d))
        }).collect())
        .unwrap_or_default();
    Ok(format!("{}\n{}", ddl, fks.join("\n")))
}

/// Creates a logical SQL backup (schema DDL + optional INSERTs) for selected tables.
/// Returns `(table_count, row_count)`.
pub async fn backup_tables_to_file(
    profile: &ConnectionProfile,
    schema: &str,
    tables: &[String],
    include_data: bool,
    output_path: &Path,
) -> Result<(usize, usize)> {
    if tables.is_empty() {
        return Err(crate::DbError::Query("没有可备份的表".into()));
    }
    if let Some(parent) = output_path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let mut script = String::new();
    script.push_str("-- DB Studio Next logical schema/data backup\n");
    script.push_str(&format!("-- Engine: {:?}, Schema: {schema}\n\n", profile.engine));
    if profile.engine == DatabaseEngine::Postgres && !schema.trim().is_empty() {
        script.push_str(&format!("SET search_path TO {};\n\n", quote_ident(profile.engine, schema)));
    }
    let mut row_total = 0usize;
    for table in tables {
        let qt = quote_ident(profile.engine, table);
        let qsrc = quote_qual(profile.engine, schema, table);
        let (ddl, cols): (String, Vec<ColumnInfo>) = match profile.engine {
            DatabaseEngine::Postgres => {
                let ddl = pg_table_ddl(profile, schema, table).await?;
                let _cols = crate::list_columns(profile, schema, table).await?;
                // Re-query exact formatted types for typed literals.
                let meta_sql = format!(
                    "SELECT a.attname AS name, format_type(a.atttypid, a.atttypmod) AS typ, \
                     CASE WHEN a.attnotnull THEN 'NO' ELSE 'YES' END AS nullable \
                     FROM pg_attribute a WHERE a.attrelid='{}.{}'::regclass AND a.attnum>0 AND NOT a.attisdropped ORDER BY a.attnum",
                    quote_ident(profile.engine, schema), quote_ident(profile.engine, table)
                );
                let qr = crate::execute_query_full(profile, &meta_sql).await?;
                let cols = qr.rows.iter().filter_map(|r| Some(ColumnInfo {
                    name: r.get("name")?.as_str()?.to_string(),
                    data_type: r.get("typ")?.as_str()?.to_string(),
                    nullable: r.get("nullable")?.as_str()? == "YES",
                    primary_key: false,
                    default_value: None,
                })).collect();
                (ddl, cols)
            }
            DatabaseEngine::Mysql | DatabaseEngine::Mariadb => {
                let ddl_q = format!("SHOW CREATE TABLE {qsrc}");
                let qr = crate::execute_query_full(profile, &ddl_q).await?;
                let ddl = qr.rows.first().and_then(|r| r.values().nth(1)).and_then(|v| v.as_str()).map(|s| format!("{s};")).unwrap_or_default();
                let cols = crate::list_columns(profile, schema, table).await?;
                (ddl, cols)
            }
            DatabaseEngine::Sqlite => {
                let esc = table.replace('\'', "''");
                let qr = crate::execute_query_full(profile, &format!("SELECT sql FROM sqlite_master WHERE type='table' AND name='{esc}'")).await?;
                let ddl = qr.rows.first().and_then(|r| r.get("sql")).and_then(|v| v.as_str()).map(|s| format!("{s};")).unwrap_or_default();
                let cols = crate::list_columns(profile, schema, table).await?;
                (ddl, cols)
            }
            _ => {
                let cols = crate::list_columns(profile, schema, table).await?;
                let defs: Vec<String> = cols.iter().map(|c| {
                    format!("  {} {}{}", quote_ident(profile.engine, &c.name), c.data_type, if c.nullable { "" } else { " NOT NULL" })
                }).collect();
                (format!("CREATE TABLE {qt} (\n{}\n);", defs.join(",\n")), cols)
            }
        };
        if ddl.trim().is_empty() {
            return Err(crate::DbError::Query(format!("无法读取表 {table} 的建表语句")));
        }
        script.push_str(&format!("-- ----- Table: {table} -----\n{ddl}\n"));
        if include_data && !cols.is_empty() {
            let full = crate::execute_query_full(profile, &format!("SELECT * FROM {qsrc}")).await?;
            let col_list = cols.iter().map(|c| quote_ident(profile.engine, &c.name)).collect::<Vec<_>>().join(", ");
            for row in &full.rows {
                let vals = cols.iter().map(|c| {
                    row.get(&c.name).map(|v| sql_literal_typed(profile.engine, &c.data_type, v)).unwrap_or_else(|| "NULL".into())
                }).collect::<Vec<_>>().join(", ");
                script.push_str(&format!("INSERT INTO {qt} ({col_list}) VALUES ({vals});\n"));
                row_total += 1;
            }
            script.push('\n');
        }
    }
    std::fs::write(output_path, script)?;
    Ok((tables.len(), row_total))
}

pub async fn execute_sql_script_in_schema(
    profile: &ConnectionProfile,
    schema: &str,
    script: &str,
) -> Result<usize> {
    if profile.engine == DatabaseEngine::Postgres && !schema.trim().is_empty() {
        let stmts = split_sql_script(script);
        let mut executed = 0usize;
        let schema_ident = quote_ident(DatabaseEngine::Postgres, schema.trim());
        for stmt in stmts {
            let upper = stmt.trim().trim_end_matches(';').trim().to_ascii_uppercase();
            if matches!(upper.as_str(), "BEGIN" | "BEGIN TRANSACTION" | "START TRANSACTION" | "COMMIT" | "END") {
                continue;
            }
            let wrapped = format!("SET search_path TO {schema_ident}; {stmt}");
            crate::execute_query(profile, &wrapped, 1).await?;
            executed += 1;
        }
        return Ok(executed);
    }
    execute_sql_script(profile, script).await
}

/// Restores a backed-up SQL script into the given connection/schema.
pub async fn restore_backup_script(profile: &ConnectionProfile, schema: &str, script: &str) -> Result<usize> {
    execute_sql_script_in_schema(profile, schema, script).await
}

/// Helper used by backup row serializers when values came from a raw row map.
#[allow(dead_code)]
fn _row_debug(row: &Map<String, Value>) -> String {
    row.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(", ")
}
