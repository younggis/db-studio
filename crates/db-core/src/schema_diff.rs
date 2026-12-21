//! Pure Rust schema diffing & DDL statement generator.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use storage_core::{ConnectionProfile, DatabaseEngine};

use crate::query_builder::quote_ident;
use crate::ColumnInfo;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SchemaTableSnapshot {
    pub schema: String,
    pub name: String,
    pub columns: Vec<ColumnInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SchemaDiffItem {
    pub kind: String, // "add_table" | "drop_table" | "add_column" | "alter_column" | "drop_column"
    pub target: String,
    pub detail: String,
    pub ddl: String,
}

pub async fn capture_schema_snapshot(
    profile: &ConnectionProfile,
    schema: &str,
) -> crate::Result<Vec<SchemaTableSnapshot>> {
    let tables = crate::list_tables(profile, schema, 1000).await?;
    let mut out = Vec::new();
    for t in tables {
        if t.table_type == "view" {
            continue;
        }
        let columns = crate::list_columns(profile, schema, &t.name).await?;
        out.push(SchemaTableSnapshot {
            schema: schema.to_string(),
            name: t.name,
            columns,
        });
    }
    Ok(out)
}

pub fn diff_tables(
    engine: DatabaseEngine,
    source: &[SchemaTableSnapshot],
    target: &[SchemaTableSnapshot],
) -> Vec<SchemaDiffItem> {
    diff_tables_with_drops(engine, source, target, false)
}

pub fn diff_tables_with_drops(
    engine: DatabaseEngine,
    source: &[SchemaTableSnapshot],
    target: &[SchemaTableSnapshot],
    include_drops: bool,
) -> Vec<SchemaDiffItem> {
    let mut items = Vec::new();
    let src_map: BTreeMap<&str, &SchemaTableSnapshot> =
        source.iter().map(|t| (t.name.as_str(), t)).collect();
    let tgt_map: BTreeMap<&str, &SchemaTableSnapshot> =
        target.iter().map(|t| (t.name.as_str(), t)).collect();

    for (name, src_tbl) in &src_map {
        let qt = quote_ident(engine, name);
        match tgt_map.get(name) {
            None => {
                let col_defs: Vec<String> = src_tbl
                    .columns
                    .iter()
                    .map(|c| {
                        let nn = if c.nullable { "" } else { " NOT NULL" };
                        let pk = if c.primary_key { " PRIMARY KEY" } else { "" };
                        format!("  {} {}{nn}{pk}", quote_ident(engine, &c.name), c.data_type)
                    })
                    .collect();
                items.push(SchemaDiffItem {
                    kind: "add_table".into(),
                    target: name.to_string(),
                    detail: format!("Missing table in target ({} columns)", src_tbl.columns.len()),
                    ddl: format!("CREATE TABLE {qt} (\n{}\n);", col_defs.join(",\n")),
                });
            }
            Some(tgt_tbl) => {
                let tgt_cols: BTreeMap<&str, &ColumnInfo> =
                    tgt_tbl.columns.iter().map(|c| (c.name.as_str(), c)).collect();
                for col in &src_tbl.columns {
                    let qc = quote_ident(engine, &col.name);
                    match tgt_cols.get(col.name.as_str()) {
                        None => {
                            let nn = if col.nullable { "" } else { " NOT NULL" };
                            items.push(SchemaDiffItem {
                                kind: "add_column".into(),
                                target: format!("{name}.{}", col.name),
                                detail: format!("Add column {} ({})", col.name, col.data_type),
                                ddl: format!("ALTER TABLE {qt} ADD COLUMN {qc} {}{nn};", col.data_type),
                            });
                        }
                        Some(tc) if tc.data_type.to_ascii_lowercase() != col.data_type.to_ascii_lowercase() => {
                            items.push(SchemaDiffItem {
                                kind: "alter_column".into(),
                                target: format!("{name}.{}", col.name),
                                detail: format!("Type mismatch: {} -> {}", tc.data_type, col.data_type),
                                ddl: format!("ALTER TABLE {qt} ALTER COLUMN {qc} TYPE {};", col.data_type),
                            });
                        }
                        _ => {}
                    }
                }
                if include_drops {
                    for tcol in &tgt_tbl.columns {
                        if !src_tbl.columns.iter().any(|sc| sc.name == tcol.name) {
                            let qc = quote_ident(engine, &tcol.name);
                            items.push(SchemaDiffItem {
                                kind: "drop_column".into(),
                                target: format!("{name}.{}", tcol.name),
                                detail: format!("Drop extra column {} in target", tcol.name),
                                ddl: format!("ALTER TABLE {qt} DROP COLUMN {qc};"),
                            });
                        }
                    }
                }
            }
        }
    }
    if include_drops {
        for (name, _tgt_tbl) in &tgt_map {
            if !src_map.contains_key(name) {
                let qt = quote_ident(engine, name);
                items.push(SchemaDiffItem {
                    kind: "drop_table".into(),
                    target: name.to_string(),
                    detail: format!("Extra table {} in target", name),
                    ddl: format!("DROP TABLE {qt};"),
                });
            }
        }
    }
    items
}
