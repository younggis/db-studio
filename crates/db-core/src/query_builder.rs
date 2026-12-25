//! Dialect-aware SQL query builder (matches `query-builder.ts`).

use storage_core::DatabaseEngine;

pub fn quote_ident(engine: DatabaseEngine, name: &str) -> String {
    match engine {
        DatabaseEngine::Mysql
        | DatabaseEngine::Mariadb
        | DatabaseEngine::Doris
        | DatabaseEngine::Starrocks
        | DatabaseEngine::Tidb | DatabaseEngine::Oceanbase
        | DatabaseEngine::Tdengine
        | DatabaseEngine::Clickhouse => {
            format!("`{}`", name.replace('`', "``"))
        }
        DatabaseEngine::Sqlserver => format!("[{}]", name.replace(']', "]]")),
        _ => format!("\"{}\"", name.replace('"', "\"\"")),
    }
}

#[derive(Debug, Clone)]
pub struct SelectBuilderInput {
    pub engine: DatabaseEngine,
    pub schema: Option<String>,
    pub table: String,
    pub columns: Vec<String>,
    pub where_clause: Option<String>,
    pub order_by: Option<String>,
    pub order_desc: bool,
    pub limit: Option<usize>,
}

pub fn build_select_sql(input: &SelectBuilderInput) -> String {
    let e = input.engine;
    let cols = if input.columns.is_empty() {
        "*".to_string()
    } else {
        input
            .columns
            .iter()
            .map(|c| quote_ident(e, c))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let table_ref = match input.schema.as_deref().filter(|s| !s.trim().is_empty()) {
        Some(s) => format!("{}.{}", quote_ident(e, s), quote_ident(e, &input.table)),
        None => quote_ident(e, &input.table),
    };

    let top = if e == DatabaseEngine::Sqlserver {
        input.limit.map(|l| format!("TOP {l} ")).unwrap_or_default()
    } else {
        String::new()
    };

    let mut sql = format!("SELECT {top}{cols}\nFROM {table_ref}");
    if let Some(ref w) = input.where_clause {
        if !w.trim().is_empty() {
            sql.push_str(&format!("\nWHERE {}", w.trim()));
        }
    }
    if let Some(ref ob) = input.order_by {
        if !ob.trim().is_empty() {
            let dir = if input.order_desc { "DESC" } else { "ASC" };
            sql.push_str(&format!("\nORDER BY {} {dir}", quote_ident(e, ob.trim())));
        }
    }
    if let Some(limit) = input.limit {
        match e {
            DatabaseEngine::Sqlserver => {}
            DatabaseEngine::Oracle => {
                sql = format!("SELECT *\nFROM (\n  {}\n)\nWHERE ROWNUM <= {limit}", sql.replace('\n', "\n  "));
            }
            _ => sql.push_str(&format!("\nLIMIT {limit}")),
        }
    }
    sql.push(';');
    sql
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_dialect_limits() {
        let base = SelectBuilderInput {
            engine: DatabaseEngine::Postgres,
            schema: Some("public".into()),
            table: "roads".into(),
            columns: vec!["id".into(), "name".into()],
            where_clause: Some("id > 10".into()),
            order_by: Some("id".into()),
            order_desc: true,
            limit: Some(100),
        };
        assert!(build_select_sql(&base).contains("LIMIT 100;"));
        let mut mssql = base.clone();
        mssql.engine = DatabaseEngine::Sqlserver;
        assert!(build_select_sql(&mssql).starts_with("SELECT TOP 100 [id], [name]"));
        let mut ora = base;
        ora.engine = DatabaseEngine::Oracle;
        assert!(build_select_sql(&ora).contains("WHERE ROWNUM <= 100;"));
    }
}
