//! Reverse-engineered ER diagram model & foreign-key extractor (P1-1).

use serde::{Deserialize, Serialize};
use serde_json::Value;
use storage_core::{ConnectionProfile, DatabaseEngine};

use crate::{execute_query, list_columns, list_tables, ColumnInfo, DbError, Result};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ErTableNode {
    pub schema: String,
    pub name: String,
    pub columns: Vec<ColumnInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ErForeignKeyEdge {
    pub constraint_name: String,
    pub from_table: String,
    pub from_column: String,
    pub to_table: String,
    pub to_column: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ErGraph {
    pub schema: String,
    pub tables: Vec<ErTableNode>,
    pub relations: Vec<ErForeignKeyEdge>,
}

fn s(row: &serde_json::Map<String, Value>, k: &str) -> String {
    row.get(k)
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

/// Extracts tables, columns, and foreign-key edges for a schema.
pub async fn extract_er_graph(profile: &ConnectionProfile, schema: &str) -> Result<ErGraph> {
    if !profile.engine.commercial_capabilities().supports_foreign_keys {
        return Err(DbError::Unsupported(format!(
            "{} 不支持外键约束，无法逆向生成 ER 关系图",
            profile.engine.display_name()
        )));
    }

    let tables_meta = list_tables(profile, schema, 200).await?;
    let mut tables = Vec::new();
    for t in tables_meta.into_iter().filter(|t| t.table_type == "table") {
        let cols = list_columns(profile, schema, &t.name).await.unwrap_or_default();
        tables.push(ErTableNode {
            schema: schema.to_string(),
            name: t.name,
            columns: cols,
        });
    }

    let mut relations = Vec::new();
    match profile.engine {
        DatabaseEngine::Postgres | DatabaseEngine::Kingbase | DatabaseEngine::Opengauss | DatabaseEngine::Greenplum => {
            let esc = schema.replace('\'', "''");
            let sql = format!(
                "SELECT c.conname AS constraint_name, \
                        src.relname AS from_table, sa.attname AS from_column, \
                        dst.relname AS to_table, da.attname AS to_column \
                 FROM pg_constraint c \
                 JOIN pg_class src ON src.oid = c.conrelid \
                 JOIN pg_namespace ns ON ns.oid = src.relnamespace \
                 JOIN pg_class dst ON dst.oid = c.confrelid \
                 JOIN unnest(c.conkey, c.confkey) AS cols(src_attnum, dst_attnum) ON true \
                 JOIN pg_attribute sa ON sa.attrelid = src.oid AND sa.attnum = cols.src_attnum \
                 JOIN pg_attribute da ON da.attrelid = dst.oid AND da.attnum = cols.dst_attnum \
                 WHERE c.contype = 'f' AND ns.nspname = '{esc}' \
                 ORDER BY src.relname, c.conname"
            );
            let res = execute_query(profile, &sql, 2000).await?;
            for r in &res.rows {
                relations.push(ErForeignKeyEdge {
                    constraint_name: s(r, "constraint_name"),
                    from_table: s(r, "from_table"),
                    from_column: s(r, "from_column"),
                    to_table: s(r, "to_table"),
                    to_column: s(r, "to_column"),
                });
            }
        }
        DatabaseEngine::Mysql | DatabaseEngine::Mariadb | DatabaseEngine::Tidb | DatabaseEngine::Oceanbase => {
            let esc = schema.replace('\'', "''");
            let sql = format!(
                "SELECT CONSTRAINT_NAME AS constraint_name, \
                        TABLE_NAME AS from_table, COLUMN_NAME AS from_column, \
                        REFERENCED_TABLE_NAME AS to_table, REFERENCED_COLUMN_NAME AS to_column \
                 FROM information_schema.KEY_COLUMN_USAGE \
                 WHERE TABLE_SCHEMA = '{esc}' AND REFERENCED_TABLE_NAME IS NOT NULL \
                 ORDER BY TABLE_NAME, CONSTRAINT_NAME"
            );
            let res = execute_query(profile, &sql, 2000).await?;
            for r in &res.rows {
                relations.push(ErForeignKeyEdge {
                    constraint_name: s(r, "constraint_name"),
                    from_table: s(r, "from_table"),
                    from_column: s(r, "from_column"),
                    to_table: s(r, "to_table"),
                    to_column: s(r, "to_column"),
                });
            }
        }
        DatabaseEngine::Sqlite => {
            for t in &tables {
                let q = t.name.replace('"', "\"\"");
                let res = execute_query(profile, &format!("PRAGMA foreign_key_list(\"{q}\")"), 200).await?;
                for r in &res.rows {
                    relations.push(ErForeignKeyEdge {
                        constraint_name: format!("fk_{}_{}", t.name, s(r, "from")),
                        from_table: t.name.clone(),
                        from_column: s(r, "from"),
                        to_table: s(r, "table"),
                        to_column: s(r, "to"),
                    });
                }
            }
        }
        _ => {}
    }

    Ok(ErGraph {
        schema: schema.to_string(),
        tables,
        relations,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[tokio::test]
    async fn extracts_sqlite_er_foreign_keys() {
        let dir = std::env::temp_dir().join(format!("dbstudio-er-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let profile = ConnectionProfile::new_sqlite("er", dir.join("er.sqlite").display().to_string());
        execute_query(&profile, "CREATE TABLE dept (id INTEGER PRIMARY KEY, name TEXT)", 1)
            .await
            .unwrap();
        execute_query(
            &profile,
            "CREATE TABLE emp (id INTEGER PRIMARY KEY, dept_id INTEGER REFERENCES dept(id))",
            1,
        )
        .await
        .unwrap();

        let graph = extract_er_graph(&profile, "main").await.unwrap();
        assert_eq!(graph.tables.len(), 2);
        assert_eq!(graph.relations.len(), 1);
        assert_eq!(graph.relations[0].from_table, "emp");
        assert_eq!(graph.relations[0].to_table, "dept");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
