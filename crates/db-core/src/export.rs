//! Result set multi-format exporters (P0-4):
//! - Dialect-aware `SQL INSERT` script (batch or single-row for Oracle/DM8)
//! - `NDJSON` (JSON Lines, ideal for MongoDB / Elasticsearch / streaming)
//! - `Markdown` table (for docs/PRs)
//! - Pretty `JSON` array

use serde_json::Value;
use storage_core::DatabaseEngine;

use crate::query_builder::quote_ident;
use crate::{DbError, QueryResult, Result};

fn sql_literal(engine: DatabaseEngine, val: &Value) -> String {
    match val {
        Value::Null => "NULL".into(),
        Value::Bool(b) => {
            if matches!(engine, DatabaseEngine::Sqlite | DatabaseEngine::Oracle | DatabaseEngine::Dm8) {
                if *b { "1".into() } else { "0".into() }
            } else if *b {
                "TRUE".into()
            } else {
                "FALSE".into()
            }
        }
        Value::Number(n) => n.to_string(),
        Value::String(s) => format!("'{}'", s.replace('\'', "''")),
        other => format!("'{}'", other.to_string().replace('\'', "''")),
    }
}

/// Generates dialect-aware `INSERT INTO` SQL statements from a `QueryResult`.
/// Automatically uses single-row statements for Oracle/DM8 and rejects NoSQL engines.
pub fn export_sql_inserts(
    engine: DatabaseEngine,
    schema: &str,
    table: &str,
    result: &QueryResult,
    batch_size: usize,
) -> Result<String> {
    if !engine.commercial_capabilities().supports_sql_insert_export {
        return Err(DbError::Unsupported(format!(
            "{} 不支持导出为 SQL INSERT 脚本，请改用 NDJSON / JSON",
            engine.display_name()
        )));
    }
    if result.columns.is_empty() || result.rows.is_empty() {
        return Ok(String::new());
    }
    let target = if schema.trim().is_empty() || engine == DatabaseEngine::Sqlite {
        quote_ident(engine, table)
    } else {
        format!("{}.{}", quote_ident(engine, schema), quote_ident(engine, table))
    };
    let cols = result
        .columns
        .iter()
        .map(|c| quote_ident(engine, c))
        .collect::<Vec<_>>()
        .join(", ");

    let single_row_only = matches!(engine, DatabaseEngine::Oracle | DatabaseEngine::Dm8);
    let effective_batch = if single_row_only { 1 } else { batch_size.clamp(1, 500) };

    let mut out = String::new();
    for chunk in result.rows.chunks(effective_batch) {
        if single_row_only {
            for row in chunk {
                let vals = result
                    .columns
                    .iter()
                    .map(|c| sql_literal(engine, row.get(c).unwrap_or(&Value::Null)))
                    .collect::<Vec<_>>()
                    .join(", ");
                out.push_str(&format!("INSERT INTO {target} ({cols}) VALUES ({vals});\n"));
            }
        } else {
            let tuples: Vec<String> = chunk
                .iter()
                .map(|row| {
                    let vals = result
                        .columns
                        .iter()
                        .map(|c| sql_literal(engine, row.get(c).unwrap_or(&Value::Null)))
                        .collect::<Vec<_>>()
                        .join(", ");
                    format!("({vals})")
                })
                .collect();
            out.push_str(&format!(
                "INSERT INTO {target} ({cols}) VALUES\n  {};\n",
                tuples.join(",\n  ")
            ));
        }
    }
    Ok(out)
}

/// Exports a `QueryResult` as newline-delimited JSON (`NDJSON`).
pub fn export_ndjson(result: &QueryResult) -> Result<String> {
    let mut out = String::new();
    for row in &result.rows {
        let line = serde_json::to_string(row)
            .map_err(|e| DbError::Query(format!("序列化 NDJSON 失败：{e}")))?;
        out.push_str(&line);
        out.push('\n');
    }
    Ok(out)
}

/// Exports a `QueryResult` as a GitHub-flavored Markdown table.
pub fn export_markdown(result: &QueryResult) -> String {
    if result.columns.is_empty() {
        return String::new();
    }
    let esc = |s: &str| s.replace('|', "\\|").replace('\n', " ");
    let mut out = String::new();
    out.push_str("| ");
    out.push_str(&result.columns.iter().map(|c| esc(c)).collect::<Vec<_>>().join(" | "));
    out.push_str(" |\n| ");
    out.push_str(&result.columns.iter().map(|_| "---").collect::<Vec<_>>().join(" | "));
    out.push_str(" |\n");
    for row in &result.rows {
        let cells: Vec<String> = result
            .columns
            .iter()
            .map(|c| match row.get(c).unwrap_or(&Value::Null) {
                Value::Null => "NULL".into(),
                Value::String(s) => esc(s),
                other => esc(&other.to_string()),
            })
            .collect();
        out.push_str("| ");
        out.push_str(&cells.join(" | "));
        out.push_str(" |\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Map;

    fn sample() -> QueryResult {
        let mut r1 = Map::new();
        r1.insert("id".into(), Value::from(1));
        r1.insert("name".into(), Value::String("O'Brien".into()));
        r1.insert("active".into(), Value::Bool(true));
        let mut r2 = Map::new();
        r2.insert("id".into(), Value::from(2));
        r2.insert("name".into(), Value::Null);
        r2.insert("active".into(), Value::Bool(false));
        QueryResult {
            vector_columns: Vec::new(),
            columns: vec!["id".into(), "name".into(), "active".into()],
            rows: vec![r1, r2],
            row_count: 2,
            duration_ms: 1,
            command: "SELECT 2".into(),
            preview: None,
            graph: None,
        }
    }

    #[test]
    fn generates_dialect_sql_inserts_ndjson_and_markdown() {
        let qr = sample();
        let pg = export_sql_inserts(DatabaseEngine::Postgres, "public", "users", &qr, 10).unwrap();
        assert!(pg.contains("INSERT INTO \"public\".\"users\""));
        assert!(pg.contains("'O''Brien'"));
        assert!(pg.contains("TRUE"));

        let my = export_sql_inserts(DatabaseEngine::Mysql, "app", "users", &qr, 10).unwrap();
        assert!(my.contains("`app`.`users`"));

        let ora = export_sql_inserts(DatabaseEngine::Oracle, "HR", "USERS", &qr, 10).unwrap();
        assert_eq!(ora.lines().count(), 2);

        assert!(export_sql_inserts(DatabaseEngine::Mongodb, "", "c", &qr, 10).is_err());
        assert!(export_sql_inserts(DatabaseEngine::Elasticsearch, "", "i", &qr, 10).is_err());
        assert!(matches!(
            export_sql_inserts(DatabaseEngine::Redis, "db0", "k", &qr, 10),
            Err(DbError::Unsupported(_))
        ));

        let nd = export_ndjson(&qr).unwrap();
        assert_eq!(nd.lines().count(), 2);

        let md = export_markdown(&qr);
        assert!(md.contains("| id | name | active |"));
        assert!(md.contains("| 2 | NULL | false |"));
    }
}
