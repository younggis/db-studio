//! Logical SQL dump / restore generator for backup & table transfer.

use std::io::Write;
use std::path::Path;

use serde_json::Value;
use storage_core::DatabaseEngine;

use crate::query_builder::quote_ident;
use crate::{QueryResult, Result};

fn sql_literal(val: &Value) -> String {
    match val {
        Value::Null => "NULL".into(),
        Value::Bool(b) => if *b { "TRUE".into() } else { "FALSE".into() },
        Value::Number(n) => n.to_string(),
        Value::String(s) => format!("'{}'", s.replace('\'', "''")),
        other => format!("'{}'", other.to_string().replace('\'', "''")),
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
    let cols = result
        .columns
        .iter()
        .map(|c| quote_ident(engine, c))
        .collect::<Vec<_>>()
        .join(", ");

    writeln!(writer, "-- DB Studio Next logical backup")?;
    writeln!(writer, "-- Table: {table}, Rows: {}", result.rows.len())?;
    writeln!(writer, "BEGIN;")?;
    for row in &result.rows {
        let vals = result
            .columns
            .iter()
            .map(|c| row.get(c).map(sql_literal).unwrap_or_else(|| "NULL".into()))
            .collect::<Vec<_>>()
            .join(", ");
        writeln!(writer, "INSERT INTO {qt} ({cols}) VALUES ({vals});")?;
    }
    writeln!(writer, "COMMIT;")?;
    writer.flush()?;
    Ok(result.rows.len())
}
