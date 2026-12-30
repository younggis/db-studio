//! Dialect-aware SQL draft builders & result copy formatters aligned with the desktop Web workbench.

use db_core::{ColumnInfo, QueryResult};
use serde_json::{Map, Value};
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
        DatabaseEngine::Sqlserver => {
            format!("[{}]", name.replace(']', "]]"))
        }
        _ => format!("\"{}\"", name.replace('"', "\"\"")),
    }
}

pub fn quote_qualified(engine: DatabaseEngine, schema: &str, name: &str) -> String {
    if schema.trim().is_empty()
        || engine == DatabaseEngine::Sqlite
        || engine == DatabaseEngine::Elasticsearch
    {
        quote_ident(engine, name)
    } else {
        format!("{}.{}", quote_ident(engine, schema), quote_ident(engine, name))
    }
}

pub fn build_preview_sql(engine: DatabaseEngine, schema: &str, table: &str, limit: usize) -> String {
    if db_core::collections::supports(engine) {
        return db_core::collections::preview(engine, table);
    }
    if engine == DatabaseEngine::Neo4j {
        return db_core::neo4j::label_draft(table);
    }
    let q = quote_qualified(engine, schema, table);
    match engine {
        DatabaseEngine::Sqlserver => format!("SELECT TOP {limit} * FROM {q};"),
        DatabaseEngine::Oracle => format!("SELECT * FROM {q} FETCH FIRST {limit} ROWS ONLY;"),
        _ => format!("SELECT * FROM {q} LIMIT {limit};"),
    }
}

pub fn quote_redis_key(key: &str) -> String {
    let needs_quotes = key.is_empty()
        || key.chars().any(|c| {
            c.is_whitespace() || c == '"' || c == '\'' || c == '\\' || c.is_control()
        });
    if !needs_quotes {
        return key.to_string();
    }
    let mut out = String::with_capacity(key.len() + 2);
    out.push('"');
    for ch in key.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => {
                for b in c.to_string().as_bytes() {
                    out.push_str(&format!("\\x{:02x}", b));
                }
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

pub fn build_redis_preview_command(key: &str, key_type: &str, limit: usize) -> String {
    let qk = quote_redis_key(key);
    let cap = limit.max(1);
    match key_type.trim().to_ascii_lowercase().as_str() {
        "string" => format!("GET {qk}"),
        "hash" => format!("HSCAN {qk} 0 COUNT {cap}"),
        "list" => format!("LRANGE {qk} 0 {}", cap.saturating_sub(1)),
        "set" => format!("SSCAN {qk} 0 COUNT {cap}"),
        "zset" => format!("ZRANGE {qk} 0 {} WITHSCORES", cap.saturating_sub(1)),
        "stream" => format!("XRANGE {qk} - + COUNT {cap}"),
        _ => format!("TYPE {qk}"),
    }
}

pub fn build_rename_table_sql(
    engine: DatabaseEngine,
    schema: &str,
    table: &str,
    new_name: &str,
) -> String {
    let q = quote_qualified(engine, schema, table);
    let new_ident = quote_ident(engine, new_name);
    match engine {
        DatabaseEngine::Mysql | DatabaseEngine::Mariadb | DatabaseEngine::Oceanbase => {
            let new_q = quote_qualified(engine, schema, new_name);
            format!("RENAME TABLE {q} TO {new_q};")
        }
        DatabaseEngine::Sqlserver => {
            format!("EXEC sp_rename N'{schema}.{table}', N'{new_name}';")
        }
        _ => format!("ALTER TABLE {q} RENAME TO {new_ident};"),
    }
}

pub fn build_rename_column_sql(
    engine: DatabaseEngine,
    schema: &str,
    table: &str,
    old_col: &str,
    new_col: &str,
) -> String {
    let q = quote_qualified(engine, schema, table);
    let old_i = quote_ident(engine, old_col);
    let new_i = quote_ident(engine, new_col);
    match engine {
        DatabaseEngine::Sqlserver => {
            format!("EXEC sp_rename N'{schema}.{table}.{old_col}', N'{new_col}', 'COLUMN';")
        }
        _ => format!("ALTER TABLE {q} RENAME COLUMN {old_i} TO {new_i};"),
    }
}

pub fn build_duplicate_table_sql(
    engine: DatabaseEngine,
    schema: &str,
    table: &str,
    new_name: &str,
    with_data: bool,
) -> String {
    let src = quote_qualified(engine, schema, table);
    let dst = quote_qualified(engine, schema, new_name);
    if with_data {
        match engine {
            DatabaseEngine::Sqlserver => format!("SELECT * INTO {dst} FROM {src};"),
            _ => format!("CREATE TABLE {dst} AS SELECT * FROM {src};"),
        }
    } else {
        match engine {
            DatabaseEngine::Postgres => format!("CREATE TABLE {dst} (LIKE {src} INCLUDING ALL);"),
            DatabaseEngine::Mysql | DatabaseEngine::Mariadb | DatabaseEngine::Oceanbase => {
                format!("CREATE TABLE {dst} LIKE {src};")
            }
            DatabaseEngine::Sqlserver => format!("SELECT * INTO {dst} FROM {src} WHERE 1 = 0;"),
            _ => format!("CREATE TABLE {dst} AS SELECT * FROM {src} WHERE 1 = 0;"),
        }
    }
}

pub fn build_maintenance_drafts(
    engine: DatabaseEngine,
    schema: &str,
    table: &str,
) -> Vec<(&'static str, String)> {
    let q = quote_qualified(engine, schema, table);
    match engine {
        DatabaseEngine::Postgres | DatabaseEngine::Kingbase | DatabaseEngine::Opengauss | DatabaseEngine::Greenplum => vec![
            ("ANALYZE", format!("ANALYZE {q};")),
            ("VACUUM", format!("VACUUM {q};")),
            ("VACUUM ANALYZE", format!("VACUUM ANALYZE {q};")),
            ("REINDEX TABLE", format!("REINDEX TABLE {q};")),
        ],
        DatabaseEngine::Mysql
        | DatabaseEngine::Mariadb
        | DatabaseEngine::Doris
        | DatabaseEngine::Starrocks
        | DatabaseEngine::Tidb | DatabaseEngine::Oceanbase => vec![
            ("ANALYZE TABLE", format!("ANALYZE TABLE {q};")),
            ("OPTIMIZE TABLE", format!("OPTIMIZE TABLE {q};")),
            ("CHECK TABLE", format!("CHECK TABLE {q};")),
        ],
        DatabaseEngine::Clickhouse => vec![
            ("OPTIMIZE TABLE", format!("OPTIMIZE TABLE {q};")),
            ("SHOW PARTITIONS", format!("SELECT partition, rows, bytes_on_disk FROM system.parts WHERE table = '{table}' AND active = 1;")),
        ],
        DatabaseEngine::Sqlserver => vec![
            ("UPDATE STATISTICS", format!("UPDATE STATISTICS {q};")),
            ("REBUILD INDEX", format!("ALTER INDEX ALL ON {q} REBUILD;")),
        ],
        DatabaseEngine::Sqlite => vec![
            ("ANALYZE", format!("ANALYZE {q};")),
            ("VACUUM", "VACUUM;".into()),
        ],
        DatabaseEngine::Oracle | DatabaseEngine::Dm8 => vec![
            ("GATHER STATS", format!("EXEC DBMS_STATS.GATHER_TABLE_STATS('{schema}', '{table}');")),
        ],
        DatabaseEngine::Mongodb
        | DatabaseEngine::Qdrant
        | DatabaseEngine::Elasticsearch
        | DatabaseEngine::Trino
        | DatabaseEngine::Hive
        | DatabaseEngine::Redis
        | DatabaseEngine::Tdengine
        | DatabaseEngine::Duckdb
        | DatabaseEngine::Milvus
        | DatabaseEngine::Neo4j => Vec::new(),
    }
}

pub fn build_grant_sql(engine: DatabaseEngine, schema: &str, table: &str, role: &str) -> String {
    let q = quote_qualified(engine, schema, table);
    let r = quote_ident(engine, role);
    match engine {
        DatabaseEngine::Mysql | DatabaseEngine::Mariadb | DatabaseEngine::Oceanbase => {
            format!("GRANT SELECT, INSERT, UPDATE, DELETE ON {q} TO '{role}'@'%';")
        }
        _ => format!("GRANT SELECT, INSERT, UPDATE, DELETE ON {q} TO {r};"),
    }
}

pub fn build_postgis_spatial_table_sql(
    schema: &str,
    table: &str,
    geom_col: &str,
    geom_type: &str,
    srid: u32,
) -> String {
    let q = quote_qualified(DatabaseEngine::Postgres, schema, table);
    let gc = quote_ident(DatabaseEngine::Postgres, geom_col);
    let idx = quote_ident(DatabaseEngine::Postgres, &format!("idx_{table}_{geom_col}_gist"));
    format!(
        "CREATE TABLE {q} (\n  id BIGSERIAL PRIMARY KEY,\n  name TEXT,\n  {gc} geometry({geom_type}, {srid})\n);\n\nCREATE INDEX {idx} ON {q} USING GIST ({gc});"
    )
}

pub fn build_postgis_add_geom_sql(
    schema: &str,
    table: &str,
    geom_col: &str,
    geom_type: &str,
    srid: u32,
) -> String {
    let q = quote_qualified(DatabaseEngine::Postgres, schema, table);
    let gc = quote_ident(DatabaseEngine::Postgres, geom_col);
    let idx = quote_ident(DatabaseEngine::Postgres, &format!("idx_{table}_{geom_col}_gist"));
    format!(
        "ALTER TABLE {q} ADD COLUMN {gc} geometry({geom_type}, {srid});\n\nCREATE INDEX {idx} ON {q} USING GIST ({gc});"
    )
}

pub fn build_postgis_spatial_index_sql(schema: &str, table: &str, geom_col: &str) -> String {
    let q = quote_qualified(DatabaseEngine::Postgres, schema, table);
    let gc = quote_ident(DatabaseEngine::Postgres, geom_col);
    let idx = quote_ident(DatabaseEngine::Postgres, &format!("idx_{table}_{geom_col}_gist"));
    format!("CREATE INDEX IF NOT EXISTS {idx} ON {q} USING GIST ({gc});")
}

pub fn build_postgis_constraint_sql(
    schema: &str,
    table: &str,
    column: &str,
    kind: &str,
) -> String {
    let q = quote_qualified(DatabaseEngine::Postgres, schema, table);
    let col = quote_ident(DatabaseEngine::Postgres, column);
    if kind == "primary-key" {
        let cname = quote_ident(DatabaseEngine::Postgres, &format!("pk_{table}_{column}"));
        format!("ALTER TABLE {q} ADD CONSTRAINT {cname} PRIMARY KEY ({col});")
    } else {
        let cname = quote_ident(DatabaseEngine::Postgres, &format!("uq_{table}_{column}"));
        format!("ALTER TABLE {q} ADD CONSTRAINT {cname} UNIQUE ({col});")
    }
}

pub fn build_view_definition_sql(engine: DatabaseEngine, schema: &str, view: &str) -> String {
    match engine {
        DatabaseEngine::Postgres | DatabaseEngine::Kingbase | DatabaseEngine::Opengauss | DatabaseEngine::Greenplum => format!(
            "SELECT pg_get_viewdef('{}.{}'::regclass, true) AS definition;",
            schema.replace('\'', "''"),
            view.replace('\'', "''")
        ),
        DatabaseEngine::Mysql
        | DatabaseEngine::Mariadb
        | DatabaseEngine::Doris
        | DatabaseEngine::Starrocks
        | DatabaseEngine::Tidb | DatabaseEngine::Oceanbase
        | DatabaseEngine::Tdengine
        | DatabaseEngine::Clickhouse => {
            format!("SHOW CREATE VIEW {};", quote_qualified(engine, schema, view))
        }
        DatabaseEngine::Sqlite => format!(
            "SELECT sql AS definition FROM sqlite_master WHERE type = 'view' AND name = '{}';",
            view.replace('\'', "''")
        ),
        DatabaseEngine::Sqlserver => format!(
            "SELECT OBJECT_DEFINITION(OBJECT_ID(N'{}.{}')) AS definition;",
            schema.replace('\'', "''"),
            view.replace('\'', "''")
        ),
        DatabaseEngine::Oracle | DatabaseEngine::Dm8 => format!(
            "SELECT TEXT AS definition FROM ALL_VIEWS WHERE OWNER = UPPER('{}') AND VIEW_NAME = UPPER('{}');",
            schema.replace('\'', "''"),
            view.replace('\'', "''")
        ),
        DatabaseEngine::Trino | DatabaseEngine::Hive => {
            format!("SHOW CREATE VIEW {};", quote_qualified(engine, schema, view))
        }
        DatabaseEngine::Mongodb
        | DatabaseEngine::Qdrant
        | DatabaseEngine::Elasticsearch
        | DatabaseEngine::Redis
        | DatabaseEngine::Duckdb
        | DatabaseEngine::Milvus
        | DatabaseEngine::Neo4j => String::new(),
    }
}

pub fn build_spatial_index_diagnostic_sql(
    engine: DatabaseEngine,
    schema: &str,
    table: &str,
) -> String {
    let s = schema.replace('\'', "''");
    let t = table.replace('\'', "''");
    match engine {
        DatabaseEngine::Postgres | DatabaseEngine::Kingbase | DatabaseEngine::Opengauss | DatabaseEngine::Greenplum => format!(
            "SELECT indexname, indexdef FROM pg_indexes WHERE schemaname = '{s}' AND tablename = '{t}' ORDER BY indexname;"
        ),
        DatabaseEngine::Mysql
        | DatabaseEngine::Mariadb
        | DatabaseEngine::Tidb | DatabaseEngine::Oceanbase => {
            format!("SHOW INDEX FROM {};", quote_qualified(engine, schema, table))
        }
        DatabaseEngine::Sqlite => format!(
            "SELECT name AS indexname, sql AS indexdef FROM sqlite_master WHERE type = 'index' AND tbl_name = '{t}';"
        ),
        DatabaseEngine::Sqlserver => format!(
            "SELECT i.name AS indexname, i.type_desc AS indexdef FROM sys.indexes i JOIN sys.tables t ON i.object_id = t.object_id JOIN sys.schemas s ON t.schema_id = s.schema_id WHERE s.name = '{s}' AND t.name = '{t}';"
        ),
        DatabaseEngine::Oracle | DatabaseEngine::Dm8 => format!(
            "SELECT INDEX_NAME AS indexname, INDEX_TYPE AS indexdef FROM ALL_INDEXES WHERE OWNER = UPPER('{s}') AND TABLE_NAME = UPPER('{t}');"
        ),
        DatabaseEngine::Doris
        | DatabaseEngine::Starrocks
        | DatabaseEngine::Tdengine
        | DatabaseEngine::Clickhouse
        | DatabaseEngine::Trino
        | DatabaseEngine::Hive
        | DatabaseEngine::Mongodb
        | DatabaseEngine::Qdrant
        | DatabaseEngine::Elasticsearch
        | DatabaseEngine::Redis
        | DatabaseEngine::Duckdb
        | DatabaseEngine::Milvus
        | DatabaseEngine::Neo4j => String::new(),
    }
}

pub fn build_table_structure_ddl(
    engine: DatabaseEngine,
    schema: &str,
    table: &str,
    cols: &[ColumnInfo],
    distribution: Option<&str>,
) -> String {
    let q = quote_qualified(engine, schema, table);
    let defs: Vec<String> = cols
        .iter()
        .map(|c| {
            let pk = if c.primary_key { " PRIMARY KEY" } else { "" };
            let nn = if !c.nullable && !c.primary_key { " NOT NULL" } else { "" };
            let df = c
                .default_value
                .as_deref()
                .filter(|d| !d.trim().is_empty())
                .map(|d| format!(" DEFAULT {}", d.trim()))
                .unwrap_or_default();
            format!("  {} {}{}{}{}", quote_ident(engine, &c.name), c.data_type, nn, pk, df)
        })
        .collect();
    let suffix = if engine == DatabaseEngine::Greenplum {
        distribution.map(|d| format!("\n{d}")).unwrap_or_else(|| "\n/* 未读到分布策略，请核对后再执行 */".into())
    } else {
        String::new()
    };
    format!("CREATE TABLE {q} (\n{}\n){suffix};", defs.join(",\n"))
}

// ---- Query Result Copy Formatters (matching desktop CopyContextMenu.tsx) ----

pub fn format_cell_text(val: Option<&Value>) -> String {
    match val {
        None | Some(Value::Null) => "NULL".into(),
        Some(Value::String(s)) => s.clone(),
        Some(v) => v.to_string(),
    }
}

fn csv_escape(s: &str) -> String {
    if s.contains(',') || s.contains('"') || s.contains('\n') || s.contains('\r') {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

pub fn format_row_tsv(qr: &QueryResult, row_idx: usize) -> String {
    let Some(row) = qr.rows.get(row_idx) else {
        return String::new();
    };
    qr.columns
        .iter()
        .map(|c| format_cell_text(row.get(c)))
        .collect::<Vec<_>>()
        .join("\t")
}

pub fn format_column_text(qr: &QueryResult, col_idx: usize, with_header: bool) -> String {
    let Some(col) = qr.columns.get(col_idx) else {
        return String::new();
    };
    let mut lines = Vec::with_capacity(qr.rows.len() + 1);
    if with_header {
        lines.push(col.clone());
    }
    for row in &qr.rows {
        lines.push(format_cell_text(row.get(col)));
    }
    lines.join("\n")
}

pub fn format_result_tsv(qr: &QueryResult, with_headers: bool) -> String {
    let mut lines = Vec::with_capacity(qr.rows.len() + 1);
    if with_headers {
        lines.push(qr.columns.join("\t"));
    }
    for row in &qr.rows {
        let line = qr
            .columns
            .iter()
            .map(|c| format_cell_text(row.get(c)))
            .collect::<Vec<_>>()
            .join("\t");
        lines.push(line);
    }
    lines.join("\n")
}

#[allow(dead_code)]
pub fn format_result_csv(qr: &QueryResult, with_headers: bool) -> String {
    let mut lines = Vec::with_capacity(qr.rows.len() + 1);
    if with_headers {
        lines.push(qr.columns.iter().map(|c| csv_escape(c)).collect::<Vec<_>>().join(","));
    }
    for row in &qr.rows {
        let line = qr
            .columns
            .iter()
            .map(|c| csv_escape(&format_cell_text(row.get(c))))
            .collect::<Vec<_>>()
            .join(",");
        lines.push(line);
    }
    lines.join("\n")
}

#[allow(dead_code)]
pub fn format_result_json(qr: &QueryResult) -> String {
    serde_json::to_string_pretty(&qr.rows).unwrap_or_else(|_| "[]".into())
}

pub fn format_selection_headers(qr: &QueryResult, c0: usize, c1: usize) -> String {
    let end = c1.min(qr.columns.len().saturating_sub(1));
    if c0 > end {
        return String::new();
    }
    qr.columns[c0..=end].join("\t")
}

pub fn format_selection_tsv(
    qr: &QueryResult,
    filtered_indices: &[usize],
    r0: usize,
    r1: usize,
    c0: usize,
    c1: usize,
    with_headers: bool,
) -> String {
    let col_end = c1.min(qr.columns.len().saturating_sub(1));
    let row_end = r1.min(filtered_indices.len().saturating_sub(1));
    if c0 > col_end || r0 > row_end {
        return String::new();
    }
    let mut lines = Vec::with_capacity(row_end - r0 + 2);
    if with_headers {
        lines.push(qr.columns[c0..=col_end].join("\t"));
    }
    for &raw_r in &filtered_indices[r0..=row_end] {
        if let Some(row) = qr.rows.get(raw_r) {
            let line = qr.columns[c0..=col_end]
                .iter()
                .map(|c| format_cell_text(row.get(c)))
                .collect::<Vec<_>>()
                .join("\t");
            lines.push(line);
        }
    }
    lines.join("\n")
}

fn normalize_selection_ranges(
    qr: &QueryResult,
    filtered_indices: &[usize],
    ranges: &[(usize, usize, usize, usize)],
) -> (Vec<(usize, usize, usize, usize)>, Vec<usize>, Vec<usize>) {
    if ranges.is_empty() || filtered_indices.is_empty() || qr.columns.is_empty() {
        return (Vec::new(), Vec::new(), Vec::new());
    }
    let row_limit = filtered_indices.len() - 1;
    let col_limit = qr.columns.len() - 1;
    let normalized: Vec<(usize, usize, usize, usize)> = ranges
        .iter()
        .filter_map(|&(ar, br, ac, bc)| {
            let (r0, r1) = if ar <= br { (ar, br) } else { (br, ar) };
            let (c0, c1) = if ac <= bc { (ac, bc) } else { (bc, ac) };
            if r0 > row_limit || c0 > col_limit {
                return None;
            }
            Some((r0.min(row_limit), r1.min(row_limit), c0.min(col_limit), c1.min(col_limit)))
        })
        .collect();
    if normalized.is_empty() {
        return (Vec::new(), Vec::new(), Vec::new());
    }
    let mut row_set = std::collections::BTreeSet::new();
    let mut col_set = std::collections::BTreeSet::new();
    for &(r0, r1, c0, c1) in &normalized {
        for r in r0..=r1 {
            row_set.insert(r);
        }
        for c in c0..=c1 {
            col_set.insert(c);
        }
    }
    (normalized, row_set.into_iter().collect(), col_set.into_iter().collect())
}

pub fn format_selection_headers_multi(
    qr: &QueryResult,
    filtered_indices: &[usize],
    ranges: &[(usize, usize, usize, usize)],
) -> String {
    let (_, _, cols) = normalize_selection_ranges(qr, filtered_indices, ranges);
    cols.iter()
        .map(|&c| qr.columns[c].as_str())
        .collect::<Vec<_>>()
        .join("\t")
}

pub fn format_selection_tsv_multi(
    qr: &QueryResult,
    filtered_indices: &[usize],
    ranges: &[(usize, usize, usize, usize)],
    with_headers: bool,
) -> String {
    let (normalized, rows, cols) = normalize_selection_ranges(qr, filtered_indices, ranges);
    if normalized.is_empty() || rows.is_empty() || cols.is_empty() {
        return String::new();
    }
    let selected = |r: usize, c: usize| {
        normalized
            .iter()
            .any(|&(r0, r1, c0, c1)| r >= r0 && r <= r1 && c >= c0 && c <= c1)
    };
    let mut lines = Vec::with_capacity(rows.len() + 1);
    if with_headers {
        lines.push(
            cols.iter()
                .map(|&c| qr.columns[c].as_str())
                .collect::<Vec<_>>()
                .join("\t"),
        );
    }
    for vis in rows {
        let Some(&raw) = filtered_indices.get(vis) else { continue };
        let Some(row) = qr.rows.get(raw) else { continue };
        lines.push(
            cols.iter()
                .map(|&c| {
                    if selected(vis, c) {
                        format_cell_text(row.get(&qr.columns[c]))
                    } else {
                        String::new()
                    }
                })
                .collect::<Vec<_>>()
                .join("\t"),
        );
    }
    lines.join("\n")
}

pub fn format_selection_csv_multi(
    qr: &QueryResult,
    filtered_indices: &[usize],
    ranges: &[(usize, usize, usize, usize)],
    with_headers: bool,
) -> String {
    let (normalized, rows, cols) = normalize_selection_ranges(qr, filtered_indices, ranges);
    if normalized.is_empty() || rows.is_empty() || cols.is_empty() {
        return String::new();
    }
    let selected = |r: usize, c: usize| {
        normalized
            .iter()
            .any(|&(r0, r1, c0, c1)| r >= r0 && r <= r1 && c >= c0 && c <= c1)
    };
    let mut lines = Vec::with_capacity(rows.len() + 1);
    if with_headers {
        lines.push(
            cols.iter()
                .map(|&c| csv_escape(&qr.columns[c]))
                .collect::<Vec<_>>()
                .join(","),
        );
    }
    for vis in rows {
        let Some(&raw) = filtered_indices.get(vis) else { continue };
        let Some(row) = qr.rows.get(raw) else { continue };
        lines.push(
            cols.iter()
                .map(|&c| {
                    if selected(vis, c) {
                        csv_escape(&format_cell_text(row.get(&qr.columns[c])))
                    } else {
                        String::new()
                    }
                })
                .collect::<Vec<_>>()
                .join(","),
        );
    }
    lines.join("\n")
}

pub fn format_selection_json_multi(
    qr: &QueryResult,
    filtered_indices: &[usize],
    ranges: &[(usize, usize, usize, usize)],
) -> String {
    let (normalized, rows, cols) = normalize_selection_ranges(qr, filtered_indices, ranges);
    if normalized.is_empty() || rows.is_empty() || cols.is_empty() {
        return "[]".into();
    }
    let selected = |r: usize, c: usize| {
        normalized
            .iter()
            .any(|&(r0, r1, c0, c1)| r >= r0 && r <= r1 && c >= c0 && c <= c1)
    };
    let mut items = Vec::with_capacity(rows.len());
    for vis in rows {
        let Some(&raw) = filtered_indices.get(vis) else { continue };
        let Some(row) = qr.rows.get(raw) else { continue };
        let mut obj = Map::new();
        for &c in &cols {
            let col_name = &qr.columns[c];
            let val = if selected(vis, c) {
                row.get(col_name).cloned().unwrap_or(Value::Null)
            } else {
                Value::Null
            };
            obj.insert(col_name.clone(), val);
        }
        items.push(Value::Object(obj));
    }
    serde_json::to_string_pretty(&items).unwrap_or_else(|_| "[]".into())
}

pub fn format_selection_insert_multi(
    qr: &QueryResult,
    engine: DatabaseEngine,
    schema: &str,
    table: &str,
    filtered_indices: &[usize],
    ranges: &[(usize, usize, usize, usize)],
) -> String {
    let (normalized, rows, cols) = normalize_selection_ranges(qr, filtered_indices, ranges);
    if normalized.is_empty() || rows.is_empty() || cols.is_empty() {
        return String::new();
    }
    let selected = |r: usize, c: usize| {
        normalized
            .iter()
            .any(|&(r0, r1, c0, c1)| r >= r0 && r <= r1 && c >= c0 && c <= c1)
    };
    let q_tbl = quote_qualified(engine, schema, if table.is_empty() { "target_table" } else { table });
    let cols_sql = cols
        .iter()
        .map(|&c| quote_ident(engine, &qr.columns[c]))
        .collect::<Vec<_>>()
        .join(", ");
    let mut stmts = Vec::with_capacity(rows.len());
    for vis in rows {
        let Some(&raw) = filtered_indices.get(vis) else { continue };
        let Some(row) = qr.rows.get(raw) else { continue };
        let vals = cols
            .iter()
            .map(|&c| {
                if selected(vis, c) {
                    sql_literal(row.get(&qr.columns[c]))
                } else {
                    "NULL".into()
                }
            })
            .collect::<Vec<_>>()
            .join(", ");
        stmts.push(format!("INSERT INTO {q_tbl} ({cols_sql}) VALUES ({vals});"));
    }
    stmts.join("\n")
}

pub fn selection_dimensions(
    qr: &QueryResult,
    filtered_indices: &[usize],
    ranges: &[(usize, usize, usize, usize)],
) -> (usize, usize) {
    let (_, rows, cols) = normalize_selection_ranges(qr, filtered_indices, ranges);
    (rows.len(), cols.len())
}

pub fn format_selection_csv(
    qr: &QueryResult,
    filtered_indices: &[usize],
    r0: usize,
    r1: usize,
    c0: usize,
    c1: usize,
    with_headers: bool,
) -> String {
    let col_end = c1.min(qr.columns.len().saturating_sub(1));
    let row_end = r1.min(filtered_indices.len().saturating_sub(1));
    if c0 > col_end || r0 > row_end {
        return String::new();
    }
    let mut lines = Vec::with_capacity(row_end - r0 + 2);
    if with_headers {
        lines.push(
            qr.columns[c0..=col_end]
                .iter()
                .map(|c| csv_escape(c))
                .collect::<Vec<_>>()
                .join(","),
        );
    }
    for &raw_r in &filtered_indices[r0..=row_end] {
        if let Some(row) = qr.rows.get(raw_r) {
            let line = qr.columns[c0..=col_end]
                .iter()
                .map(|c| csv_escape(&format_cell_text(row.get(c))))
                .collect::<Vec<_>>()
                .join(",");
            lines.push(line);
        }
    }
    lines.join("\n")
}

pub fn format_selection_json(
    qr: &QueryResult,
    filtered_indices: &[usize],
    r0: usize,
    r1: usize,
    c0: usize,
    c1: usize,
) -> String {
    let col_end = c1.min(qr.columns.len().saturating_sub(1));
    let row_end = r1.min(filtered_indices.len().saturating_sub(1));
    if c0 > col_end || r0 > row_end {
        return "[]".into();
    }
    let cols = &qr.columns[c0..=col_end];
    let mut items = Vec::with_capacity(row_end - r0 + 1);
    for &raw_r in &filtered_indices[r0..=row_end] {
        if let Some(row) = qr.rows.get(raw_r) {
            let mut obj = Map::new();
            for c in cols {
                obj.insert(c.clone(), row.get(c).cloned().unwrap_or(Value::Null));
            }
            items.push(Value::Object(obj));
        }
    }
    serde_json::to_string_pretty(&items).unwrap_or_else(|_| "[]".into())
}

fn escape_delimited_cell(text: &str, delimiter: &str) -> String {
    let needs_quote = text.contains(delimiter)
        || text.contains('"')
        || text.contains('\n')
        || text.contains('\r');
    if !needs_quote {
        return text.to_string();
    }
    format!("\"{}\"", text.replace('"', "\"\""))
}

pub fn write_delimited_rows_to_file(
    output_path: &str,
    columns: &[String],
    rows: &[serde_json::Map<String, Value>],
    delimiter: &str,
    include_header: bool,
    include_bom: bool,
) -> std::result::Result<(usize, u64), String> {
    use std::io::{BufWriter, Write};
    let delim = if delimiter.is_empty() { "," } else { delimiter };
    let file = std::fs::File::create(output_path).map_err(|e| format!("创建文件失败：{e}"))?;
    let mut w = BufWriter::with_capacity(256 * 1024, file);
    let mut bytes: u64 = 0;
    if include_bom {
        w.write_all(&[0xEF, 0xBB, 0xBF]).map_err(|e| e.to_string())?;
        bytes += 3;
    }
    if include_header && !columns.is_empty() {
        let line = columns
            .iter()
            .map(|c| escape_delimited_cell(c, delim))
            .collect::<Vec<_>>()
            .join(delim);
        w.write_all(line.as_bytes()).map_err(|e| e.to_string())?;
        w.write_all(b"\n").map_err(|e| e.to_string())?;
        bytes += line.len() as u64 + 1;
    }
    for row in rows {
        let line = columns
            .iter()
            .map(|c| escape_delimited_cell(&format_cell_text(row.get(c)), delim))
            .collect::<Vec<_>>()
            .join(delim);
        w.write_all(line.as_bytes()).map_err(|e| e.to_string())?;
        w.write_all(b"\n").map_err(|e| e.to_string())?;
        bytes += line.len() as u64 + 1;
    }
    w.flush().map_err(|e| e.to_string())?;
    Ok((rows.len(), bytes))
}

pub fn write_json_rows_to_file(
    output_path: &str,
    columns: &[String],
    rows: &[serde_json::Map<String, Value>],
) -> std::result::Result<(usize, u64), String> {
    use std::io::{BufWriter, Write};
    let file = std::fs::File::create(output_path).map_err(|e| format!("创建文件失败：{e}"))?;
    let mut w = BufWriter::with_capacity(256 * 1024, file);
    let mut items = Vec::with_capacity(rows.len());
    for row in rows {
        let mut obj = Map::new();
        for c in columns {
            obj.insert(c.clone(), row.get(c).cloned().unwrap_or(Value::Null));
        }
        items.push(Value::Object(obj));
    }
    let body = serde_json::to_string_pretty(&items).map_err(|e| e.to_string())?;
    w.write_all(body.as_bytes()).map_err(|e| e.to_string())?;
    w.flush().map_err(|e| e.to_string())?;
    Ok((rows.len(), body.len() as u64))
}

#[allow(dead_code)]
pub fn format_selection_insert(
    qr: &QueryResult,
    engine: DatabaseEngine,
    schema: &str,
    table: &str,
    filtered_indices: &[usize],
    r0: usize,
    r1: usize,
    c0: usize,
    c1: usize,
) -> String {
    let col_end = c1.min(qr.columns.len().saturating_sub(1));
    let row_end = r1.min(filtered_indices.len().saturating_sub(1));
    if c0 > col_end || r0 > row_end {
        return String::new();
    }
    let q_tbl = quote_qualified(engine, schema, if table.is_empty() { "target_table" } else { table });
    let sel_cols = &qr.columns[c0..=col_end];
    let cols_sql = sel_cols
        .iter()
        .map(|c| quote_ident(engine, c))
        .collect::<Vec<_>>()
        .join(", ");
    let mut stmts = Vec::with_capacity(row_end - r0 + 1);
    for &raw_r in &filtered_indices[r0..=row_end] {
        if let Some(row) = qr.rows.get(raw_r) {
            let vals = sel_cols
                .iter()
                .map(|c| sql_literal(row.get(c)))
                .collect::<Vec<_>>()
                .join(", ");
            stmts.push(format!("INSERT INTO {q_tbl} ({cols_sql}) VALUES ({vals});"));
        }
    }
    stmts.join("\n")
}

fn sql_literal(val: Option<&Value>) -> String {
    match val {
        None | Some(Value::Null) => "NULL".into(),
        Some(Value::Bool(b)) => if *b { "TRUE" } else { "FALSE" }.into(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::String(s)) => format!("'{}'", s.replace('\'', "''")),
        Some(v) => format!("'{}'", v.to_string().replace('\'', "''")),
    }
}

pub fn format_result_insert(
    qr: &QueryResult,
    engine: DatabaseEngine,
    schema: &str,
    table: &str,
    row_filter: Option<usize>,
) -> String {
    let q_tbl = quote_qualified(engine, schema, if table.is_empty() { "target_table" } else { table });
    let cols = qr
        .columns
        .iter()
        .map(|c| quote_ident(engine, c))
        .collect::<Vec<_>>()
        .join(", ");
    let rows_iter: Vec<&Map<String, Value>> = match row_filter {
        Some(idx) => qr.rows.get(idx).into_iter().collect(),
        None => qr.rows.iter().collect(),
    };
    rows_iter
        .into_iter()
        .map(|row| {
            let vals = qr
                .columns
                .iter()
                .map(|c| sql_literal(row.get(c)))
                .collect::<Vec<_>>()
                .join(", ");
            format!("INSERT INTO {q_tbl} ({cols}) VALUES ({vals});")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn gdal_driver_for_ext(ext: &str) -> &'static str {
    match ext {
        ".gpkg" => "GPKG",
        ".geojson" => "GeoJSON",
        ".shp" => "ESRI Shapefile",
        ".kml" => "KML",
        ".tab" => "MapInfo File",
        ".mif" => "MapInfo File",
        ".sqlite" => "SQLite",
        ".gml" => "GML",
        ".gpx" => "GPX",
        ".fgb" => "FlatGeobuf",
        ".parquet" => "Parquet",
        ".arrow" => "Arrow",
        ".geojsonl" => "GeoJSONSeq",
        ".jsonfg" => "JSONFG",
        ".gdb" => "OpenFileGDB",
        _ => "GPKG",
    }
}

// ---- Spatial Result Detection & Lightweight WKT/GeoJSON Parser ----

pub fn geometry_badge_label(val: Option<&Value>) -> Option<String> {
    let Some(v) = val else { return None };
    if let Some(obj) = v.as_object() {
        if let Some(t) = obj.get("type").and_then(|x| x.as_str()) {
            if matches!(
                t,
                "Point"
                    | "LineString"
                    | "Polygon"
                    | "MultiPoint"
                    | "MultiLineString"
                    | "MultiPolygon"
                    | "GeometryCollection"
            ) {
                return Some(t.to_string());
            }
        }
        return None;
    }
    let s = v.as_str()?.trim();
    if s.starts_with('{') && s.len() < 512_000 {
        if let Ok(parsed) = serde_json::from_str::<Value>(s) {
            return geometry_badge_label(Some(&parsed));
        }
    }
    let body = strip_ewkt_srid(s).trim_start();
    let upper = body.to_ascii_uppercase();
    for (prefix, label) in [
        ("MULTIPOLYGON", "MultiPolygon"),
        ("MULTILINESTRING", "MultiLineString"),
        ("MULTIPOINT", "MultiPoint"),
        ("GEOMETRYCOLLECTION", "GeometryCollection"),
        ("POLYGON", "Polygon"),
        ("LINESTRING", "LineString"),
        ("POINT", "Point"),
    ] {
        if upper.starts_with(prefix)
            && body
                .get(prefix.len()..)
                .is_some_and(|rest| rest.trim_start().starts_with(['(', 'Z', 'M', 'E', 'z', 'm', 'e']))
        {
            return Some(label.to_string());
        }
    }
    if let Some(label) = detect_wkb_hex_type(s) {
        return Some(label.to_string());
    }
    if crate::mvt::is_mvt_value(v) {
        return Some("MVT".to_string());
    }
    None
}

// ---- Pure-Rust WKB / PostGIS EWKB / GeoPackage / SpatiaLite Hex Decoder ----

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn decode_hex_bytes(s: &str) -> Option<Vec<u8>> {
    let raw = s
        .strip_prefix("0x")
        .or_else(|| s.strip_prefix("0X"))
        .or_else(|| s.strip_prefix("\\x"))
        .unwrap_or(s);
    if raw.len() < 18 || raw.len() % 2 != 0 || raw.len() > 4 * 1024 * 1024 {
        return None;
    }
    let bytes = raw.as_bytes();
    if !bytes.iter().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.chunks_exact(2) {
        let hi = hex_val(pair[0])?;
        let lo = hex_val(pair[1])?;
        out.push((hi << 4) | lo);
    }
    Some(out)
}

/// Strips GeoPackage (`GP`), SpatiaLite (`0x00 .. 0x7C`), or MySQL 4-byte SRID headers
/// and returns the slice starting at standard WKB / PostGIS EWKB `[endian, type, ...]`.
fn unwrap_wkb_slice(bytes: &[u8]) -> Option<&[u8]> {
    if bytes.len() < 9 {
        return None;
    }
    // GeoPackage Geometry Binary: magic "GP" (0x47, 0x50)
    if bytes[0] == 0x47 && bytes[1] == 0x50 && bytes.len() >= 17 {
        let flags = bytes[3];
        let env_code = (flags >> 1) & 0x07;
        let env_len = match env_code {
            0 => 0usize,
            1 => 32,
            2 | 3 => 48,
            4 => 64,
            _ => return None,
        };
        let off = 8 + env_len;
        if off + 9 <= bytes.len() && (bytes[off] == 0 || bytes[off] == 1) {
            return Some(&bytes[off..]);
        }
    }
    // SpatiaLite Geometry Binary: 0x00, endian, 4-byte srid, 32-byte MBR, 0x7C, ...
    if bytes.len() > 44 && bytes[0] == 0x00 && (bytes[1] == 0 || bytes[1] == 1) && bytes[38] == 0x7C {
        // SpatiaLite encodes type directly after 0x7C using the endianness from byte 1;
        // we handle standard WKB/EWKB below, so skip if not standard.
    }
    // Standard WKB / PostGIS EWKB
    if bytes[0] == 0 || bytes[0] == 1 {
        if parse_wkb_header_type(bytes).is_some() {
            return Some(bytes);
        }
    }
    // MySQL internal geometry: 4-byte little-endian SRID + WKB
    if bytes.len() >= 13 && (bytes[4] == 0 || bytes[4] == 1) {
        if parse_wkb_header_type(&bytes[4..]).is_some() {
            return Some(&bytes[4..]);
        }
    }
    None
}

fn read_u32_endian(bytes: &[u8], off: &mut usize, le: bool) -> Option<u32> {
    let chunk: [u8; 4] = bytes.get(*off..*off + 4)?.try_into().ok()?;
    *off += 4;
    Some(if le { u32::from_le_bytes(chunk) } else { u32::from_be_bytes(chunk) })
}

fn read_f64_endian(bytes: &[u8], off: &mut usize, le: bool) -> Option<f64> {
    let chunk: [u8; 8] = bytes.get(*off..*off + 8)?.try_into().ok()?;
    *off += 8;
    let v = if le { f64::from_le_bytes(chunk) } else { f64::from_be_bytes(chunk) };
    v.is_finite().then_some(v)
}

fn decode_wkb_type_flags(raw_type: u32) -> Option<(u32, bool, bool, bool)> {
    let mut has_z = (raw_type & 0x8000_0000) != 0;
    let mut has_m = (raw_type & 0x4000_0000) != 0;
    let has_srid = (raw_type & 0x2000_0000) != 0;
    let mut base = raw_type & 0x1FFF_FFFF;
    if base >= 3000 && base <= 3007 {
        has_z = true;
        has_m = true;
        base -= 3000;
    } else if base >= 2000 && base <= 2007 {
        has_m = true;
        base -= 2000;
    } else if base >= 1000 && base <= 1007 {
        has_z = true;
        base -= 1000;
    }
    if (1..=7).contains(&base) {
        Some((base, has_z, has_m, has_srid))
    } else {
        None
    }
}

fn parse_wkb_header_type(bytes: &[u8]) -> Option<&'static str> {
    if bytes.len() < 9 || (bytes[0] != 0 && bytes[0] != 1) {
        return None;
    }
    let le = bytes[0] == 1;
    let mut off = 1usize;
    let raw_type = read_u32_endian(bytes, &mut off, le)?;
    let (base, _, _, _) = decode_wkb_type_flags(raw_type)?;
    Some(match base {
        1 => "Point",
        2 => "LineString",
        3 => "Polygon",
        4 => "MultiPoint",
        5 => "MultiLineString",
        6 => "MultiPolygon",
        7 => "GeometryCollection",
        _ => return None,
    })
}

fn detect_wkb_hex_type(s: &str) -> Option<&'static str> {
    // Fast header-only check on the first 96 bytes (192 hex chars) so table cell rendering stays instant
    let raw = s
        .strip_prefix("0x")
        .or_else(|| s.strip_prefix("0X"))
        .or_else(|| s.strip_prefix("\\x"))
        .unwrap_or(s);
    if raw.len() < 18 || raw.len() % 2 != 0 {
        return None;
    }
    let prefix_len = raw.len().min(192);
    let prefix = raw.get(..prefix_len)?;
    if !prefix.as_bytes().iter().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut bytes = Vec::with_capacity(prefix_len / 2);
    for pair in prefix.as_bytes().chunks_exact(2) {
        bytes.push((hex_val(pair[0])? << 4) | hex_val(pair[1])?);
    }
    let wkb = unwrap_wkb_slice(&bytes)?;
    parse_wkb_header_type(wkb)
}

fn read_wkb_point_coords(bytes: &[u8], off: &mut usize, le: bool, has_z: bool, has_m: bool) -> Option<Value> {
    let x = read_f64_endian(bytes, off, le)?;
    let y = read_f64_endian(bytes, off, le)?;
    if has_z {
        let _ = read_f64_endian(bytes, off, le)?;
    }
    if has_m {
        let _ = read_f64_endian(bytes, off, le)?;
    }
    Some(serde_json::json!([x, y]))
}

fn parse_wkb_geom(bytes: &[u8], off: &mut usize) -> Option<Value> {
    let order = *bytes.get(*off)?;
    if order != 0 && order != 1 {
        return None;
    }
    *off += 1;
    let le = order == 1;
    let raw_type = read_u32_endian(bytes, off, le)?;
    let (base, has_z, has_m, has_srid) = decode_wkb_type_flags(raw_type)?;
    if has_srid {
        let _srid = read_u32_endian(bytes, off, le)?;
    }
    match base {
        1 => {
            let pt = read_wkb_point_coords(bytes, off, le, has_z, has_m)?;
            Some(serde_json::json!({ "type": "Point", "coordinates": pt }))
        }
        2 => {
            let n = read_u32_endian(bytes, off, le)? as usize;
            if n > 200_000 { return None; }
            let mut pts = Vec::with_capacity(n.min(4096));
            for _ in 0..n {
                pts.push(read_wkb_point_coords(bytes, off, le, has_z, has_m)?);
            }
            Some(serde_json::json!({ "type": "LineString", "coordinates": pts }))
        }
        3 => {
            let num_rings = read_u32_endian(bytes, off, le)? as usize;
            if num_rings > 50_000 { return None; }
            let mut rings = Vec::with_capacity(num_rings.min(256));
            for _ in 0..num_rings {
                let n = read_u32_endian(bytes, off, le)? as usize;
                if n > 200_000 { return None; }
                let mut ring = Vec::with_capacity(n.min(4096));
                for _ in 0..n {
                    ring.push(read_wkb_point_coords(bytes, off, le, has_z, has_m)?);
                }
                rings.push(Value::Array(ring));
            }
            Some(serde_json::json!({ "type": "Polygon", "coordinates": rings }))
        }
        4 => {
            let n = read_u32_endian(bytes, off, le)? as usize;
            if n > 100_000 { return None; }
            let mut pts = Vec::with_capacity(n.min(1024));
            for _ in 0..n {
                let g = parse_wkb_geom(bytes, off)?;
                if let Some(c) = g.get("coordinates") {
                    pts.push(c.clone());
                }
            }
            Some(serde_json::json!({ "type": "MultiPoint", "coordinates": pts }))
        }
        5 => {
            let n = read_u32_endian(bytes, off, le)? as usize;
            if n > 50_000 { return None; }
            let mut lines = Vec::with_capacity(n.min(1024));
            for _ in 0..n {
                let g = parse_wkb_geom(bytes, off)?;
                if let Some(c) = g.get("coordinates") {
                    lines.push(c.clone());
                }
            }
            Some(serde_json::json!({ "type": "MultiLineString", "coordinates": lines }))
        }
        6 => {
            let n = read_u32_endian(bytes, off, le)? as usize;
            if n > 50_000 { return None; }
            let mut polys = Vec::with_capacity(n.min(1024));
            for _ in 0..n {
                let g = parse_wkb_geom(bytes, off)?;
                if let Some(c) = g.get("coordinates") {
                    polys.push(c.clone());
                }
            }
            Some(serde_json::json!({ "type": "MultiPolygon", "coordinates": polys }))
        }
        7 => {
            let n = read_u32_endian(bytes, off, le)? as usize;
            if n > 50_000 { return None; }
            let mut geoms = Vec::with_capacity(n.min(256));
            for _ in 0..n {
                geoms.push(parse_wkb_geom(bytes, off)?);
            }
            Some(serde_json::json!({ "type": "GeometryCollection", "geometries": geoms }))
        }
        _ => None,
    }
}

fn parse_sqlserver_clr_geometry(bytes: &[u8]) -> Option<Value> {
    if bytes.len() < 6 {
        return None;
    }
    let version = bytes[4];
    if version != 1 && version != 2 {
        return None;
    }
    let props = bytes[5];
    let has_z = (props & 0x01) != 0;
    let has_m = (props & 0x02) != 0;
    let is_single_point = (props & 0x08) != 0;
    let is_single_line = (props & 0x10) != 0;
    let mut off = 6usize;

    let read_f64 = |o: &mut usize| -> Option<f64> {
        if *o + 8 > bytes.len() {
            return None;
        }
        let v = f64::from_le_bytes(bytes[*o..*o + 8].try_into().ok()?);
        *o += 8;
        v.is_finite().then_some(v)
    };
    let read_u32 = |o: &mut usize| -> Option<u32> {
        if *o + 4 > bytes.len() {
            return None;
        }
        let v = u32::from_le_bytes(bytes[*o..*o + 4].try_into().ok()?);
        *o += 4;
        Some(v)
    };
    let read_i32 = |o: &mut usize| -> Option<i32> {
        if *o + 4 > bytes.len() {
            return None;
        }
        let v = i32::from_le_bytes(bytes[*o..*o + 4].try_into().ok()?);
        *o += 4;
        Some(v)
    };
    let orient = |a: f64, b: f64| -> [f64; 2] {
        if a.abs() <= 90.0 && b.abs() > 90.0 && b.abs() <= 180.0 {
            [b, a]
        } else {
            [a, b]
        }
    };

    if is_single_point {
        let p = orient(read_f64(&mut off)?, read_f64(&mut off)?);
        return Some(serde_json::json!({ "type": "Point", "coordinates": [p[0], p[1]] }));
    }
    if is_single_line {
        let p1 = orient(read_f64(&mut off)?, read_f64(&mut off)?);
        let p2 = orient(read_f64(&mut off)?, read_f64(&mut off)?);
        return Some(serde_json::json!({ "type": "LineString", "coordinates": [[p1[0], p1[1]], [p2[0], p2[1]]] }));
    }

    let num_points = read_u32(&mut off)? as usize;
    if num_points == 0 || num_points > 2_000_000 {
        return None;
    }
    let mut points = Vec::with_capacity(num_points);
    for _ in 0..num_points {
        points.push(orient(read_f64(&mut off)?, read_f64(&mut off)?));
    }
    let skip = (if has_z { num_points * 8 } else { 0 }) + (if has_m { num_points * 8 } else { 0 });
    off = off.checked_add(skip)?;
    if off + 4 > bytes.len() {
        return None;
    }

    let num_figures = read_u32(&mut off)? as usize;
    if off + num_figures.saturating_mul(5) + 4 > bytes.len() {
        return None;
    }
    let mut figures = Vec::with_capacity(num_figures);
    for _ in 0..num_figures {
        let _attr = bytes[off];
        off += 1;
        let pt_off = read_u32(&mut off)? as usize;
        figures.push(pt_off);
    }

    let num_shapes = read_u32(&mut off)? as usize;
    if num_shapes == 0 || off + num_shapes.saturating_mul(9) > bytes.len() {
        return None;
    }
    let mut shapes = Vec::with_capacity(num_shapes);
    for _ in 0..num_shapes {
        let _parent = read_i32(&mut off)?;
        let fig_off = read_i32(&mut off)?;
        let gtype = bytes[off];
        off += 1;
        shapes.push((fig_off, gtype));
    }

    let slice_fig = |idx: usize| -> Vec<Value> {
        let start = *figures.get(idx).unwrap_or(&0);
        let end = figures.get(idx + 1).copied().unwrap_or(num_points).min(num_points);
        if start >= end {
            return Vec::new();
        }
        points[start..end].iter().map(|p| serde_json::json!([p[0], p[1]])).collect()
    };
    let fig_end = |shape_idx: usize| -> usize {
        for j in (shape_idx + 1)..num_shapes {
            if shapes[j].0 >= 0 {
                return shapes[j].0 as usize;
            }
        }
        num_figures
    };

    let (root_fig, root_type) = shapes[0];
    match root_type {
        1 => Some(serde_json::json!({ "type": "Point", "coordinates": [points[0][0], points[0][1]] })),
        2 if root_fig >= 0 => Some(serde_json::json!({ "type": "LineString", "coordinates": slice_fig(root_fig as usize) })),
        3 if root_fig >= 0 => {
            let rings: Vec<Value> = (root_fig as usize..fig_end(0))
                .map(|f| Value::Array(slice_fig(f)))
                .filter(|r| r.as_array().is_some_and(|a| a.len() >= 3))
                .collect();
            (!rings.is_empty()).then(|| serde_json::json!({ "type": "Polygon", "coordinates": rings }))
        }
        4 => Some(serde_json::json!({
            "type": "MultiPoint",
            "coordinates": points.iter().map(|p| serde_json::json!([p[0], p[1]])).collect::<Vec<_>>()
        })),
        5 => {
            let lines: Vec<Value> = (0..num_figures)
                .map(|f| Value::Array(slice_fig(f)))
                .filter(|l| l.as_array().is_some_and(|a| a.len() >= 2))
                .collect();
            (!lines.is_empty()).then(|| serde_json::json!({ "type": "MultiLineString", "coordinates": lines }))
        }
        6 => {
            let mut polys = Vec::new();
            for s in 1..num_shapes {
                let (fo, gt) = shapes[s];
                if gt != 3 || fo < 0 {
                    continue;
                }
                let rings: Vec<Value> = (fo as usize..fig_end(s))
                    .map(|f| Value::Array(slice_fig(f)))
                    .filter(|r| r.as_array().is_some_and(|a| a.len() >= 3))
                    .collect();
                if !rings.is_empty() {
                    polys.push(Value::Array(rings));
                }
            }
            (!polys.is_empty()).then(|| serde_json::json!({ "type": "MultiPolygon", "coordinates": polys }))
        }
        _ => None,
    }
}

fn parse_wkb_hex_to_geojson(s: &str) -> Option<Value> {
    let bytes = decode_hex_bytes(s)?;
    if let Some(wkb) = unwrap_wkb_slice(&bytes) {
        let mut off = 0usize;
        if let Some(geom) = parse_wkb_geom(wkb, &mut off) {
            // Standard OGC WKB / PostGIS EWKB / MySQL SRID-WKB must consume the entire slice.
            // Prevents SQL Server MS-SSCLRT with SRID=0 (0x00000000 01 ...) from being
            // misparsed as a 21-byte Big-Endian WKB Point(0, 0).
            if off == wkb.len() {
                return Some(geom);
            }
        }
    }
    parse_sqlserver_clr_geometry(&bytes)
}

fn strip_ewkt_srid(s: &str) -> &str {
    let trimmed = s.trim();
    if trimmed.as_bytes().len() > 5 && trimmed.as_bytes()[..5].eq_ignore_ascii_case(b"SRID=") {
        if let Some(idx) = trimmed.find(';') {
            return trimmed[idx + 1..].trim();
        }
    }
    trimmed
}

fn parse_coord_pair(tok: &str) -> Option<Value> {
    let mut nums = tok.split_whitespace().filter_map(|p| p.parse::<f64>().ok());
    let x = nums.next()?;
    let y = nums.next()?;
    Some(serde_json::json!([x, y]))
}

fn parse_coord_list(s: &str) -> Vec<Value> {
    s.split(',').filter_map(|part| parse_coord_pair(part.trim())).collect()
}

fn split_top_level_groups(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut depth = 0usize;
    let mut start = None;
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
                        out.push(&s[st..i]);
                    }
                }
            }
            _ => {}
        }
    }
    out
}

pub fn parse_geometry_to_geojson(val: &Value) -> Option<Value> {
    if let Some(obj) = val.as_object() {
        if obj.get("type").and_then(|x| x.as_str()).is_some()
            && (obj.contains_key("coordinates") || obj.contains_key("geometries"))
        {
            return Some(val.clone());
        }
        return None;
    }
    let raw = val.as_str()?.trim();
    if raw.starts_with('{') && raw.len() < 512_000 {
        if let Ok(parsed) = serde_json::from_str::<Value>(raw) {
            if parsed.get("type").and_then(|x| x.as_str()).is_some()
                && (parsed.get("coordinates").is_some() || parsed.get("geometries").is_some())
            {
                return Some(parsed);
            }
        }
        return None;
    }
    if let Some(geom) = parse_wkb_hex_to_geojson(raw) {
        return Some(geom);
    }
    let body = strip_ewkt_srid(raw);
    let paren = body.find('(')?;
    let kind = body[..paren].trim().to_ascii_uppercase();
    let inner = body[paren + 1..].trim().strip_suffix(')')?;
    if kind.starts_with("MULTIPOLYGON") {
        let polys: Vec<Value> = split_top_level_groups(inner)
            .into_iter()
            .map(|poly| {
                let rings: Vec<Value> = split_top_level_groups(poly)
                    .into_iter()
                    .map(|ring| Value::Array(parse_coord_list(ring)))
                    .collect();
                Value::Array(rings)
            })
            .collect();
        if !polys.is_empty() {
            return Some(serde_json::json!({ "type": "MultiPolygon", "coordinates": polys }));
        }
    } else if kind.starts_with("POLYGON") {
        let rings: Vec<Value> = split_top_level_groups(inner)
            .into_iter()
            .map(|ring| Value::Array(parse_coord_list(ring)))
            .collect();
        if !rings.is_empty() {
            return Some(serde_json::json!({ "type": "Polygon", "coordinates": rings }));
        }
    } else if kind.starts_with("MULTILINESTRING") {
        let lines: Vec<Value> = split_top_level_groups(inner)
            .into_iter()
            .map(|line| Value::Array(parse_coord_list(line)))
            .collect();
        if !lines.is_empty() {
            return Some(serde_json::json!({ "type": "MultiLineString", "coordinates": lines }));
        }
    } else if kind.starts_with("LINESTRING") {
        let pts = parse_coord_list(inner);
        if !pts.is_empty() {
            return Some(serde_json::json!({ "type": "LineString", "coordinates": pts }));
        }
    } else if kind.starts_with("MULTIPOINT") {
        let cleaned = inner.replace(['(', ')'], " ");
        let pts = parse_coord_list(&cleaned);
        if !pts.is_empty() {
            return Some(serde_json::json!({ "type": "MultiPoint", "coordinates": pts }));
        }
    } else if kind.starts_with("POINT") {
        let pt = parse_coord_pair(inner)?;
        return Some(serde_json::json!({ "type": "Point", "coordinates": pt }));
    }
    None
}

pub fn find_geometry_columns(qr: &QueryResult) -> Vec<String> {
    qr.columns
        .iter()
        .filter(|col| {
            qr.rows
                .iter()
                .take(40)
                .any(|row| geometry_badge_label(row.get(*col)).is_some())
        })
        .cloned()
        .collect()
}

// ---- P0-1: PostGIS 10-operation Spatial Processor (aligned with desktop postgis-processing.ts) ----

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PostgisOp {
    Buffer,
    Clip,
    Dissolve,
    Merge,
    Polygonize,
    Simplify,
    Centroid,
    Transform,
    Validate,
    MakeValid,
}

impl PostgisOp {
    pub const ALL: [PostgisOp; 10] = [
        PostgisOp::Buffer,
        PostgisOp::Clip,
        PostgisOp::Dissolve,
        PostgisOp::Merge,
        PostgisOp::Polygonize,
        PostgisOp::Simplify,
        PostgisOp::Centroid,
        PostgisOp::Transform,
        PostgisOp::Validate,
        PostgisOp::MakeValid,
    ];

    pub fn label(self) -> &'static str {
        match self {
            PostgisOp::Buffer => "缓冲区 (Buffer)",
            PostgisOp::Clip => "裁剪 (Clip)",
            PostgisOp::Dissolve => "融合 (Dissolve)",
            PostgisOp::Merge => "合并图层 (Merge)",
            PostgisOp::Polygonize => "线转面 (Polygonize)",
            PostgisOp::Simplify => "拓扑保留简化 (Simplify)",
            PostgisOp::Centroid => "质心 (Centroid)",
            PostgisOp::Transform => "重投影 (Transform)",
            PostgisOp::Validate => "几何有效性检查 (Validate)",
            PostgisOp::MakeValid => "修复几何 (MakeValid)",
        }
    }

    pub fn param_label(self) -> Option<&'static str> {
        match self {
            PostgisOp::Buffer => Some("缓冲距离"),
            PostgisOp::Simplify => Some("简化容差"),
            PostgisOp::Transform => Some("目标 SRID"),
            _ => None,
        }
    }

    pub fn helper(self) -> &'static str {
        match self {
            PostgisOp::Buffer => "几何字段使用当前 SRID 坐标单位；geography 字段以米计。",
            PostgisOp::Clip => "叠加图层需使用兼容坐标系；结果保留与叠加图层相交的几何部分。",
            PostgisOp::Dissolve => "可按属性分组；留空时融合整张图层。",
            PostgisOp::Merge => "保留两层同名且类型一致的普通字段，并统一输出几何列。",
            PostgisOp::Polygonize => "输入线段需要正确节点化；输出为 polygonize 几何集合。",
            PostgisOp::Simplify => "容差使用几何字段坐标系单位（ST_SimplifyPreserveTopology）。",
            PostgisOp::Centroid => "为每条记录生成质心几何。",
            PostgisOp::Transform => "例如 3857 或 4326；输出使用目标坐标系。",
            PostgisOp::Validate => "只返回无效几何与有效性原因，并包含空几何记录。",
            PostgisOp::MakeValid => "用 ST_MakeValid 生成修复结果；几何类型可能发生变化。",
        }
    }

    pub fn needs_secondary(self) -> bool {
        matches!(self, PostgisOp::Clip | PostgisOp::Merge)
    }
}

pub fn is_spatial_column_type(data_type: &str) -> bool {
    let dt = data_type.trim().to_ascii_lowercase();
    dt.starts_with("geometry") || dt.starts_with("geography") || dt == "user-defined"
}

pub struct PostgisProcessingParams<'a> {
    pub schema: &'a str,
    pub table: &'a str,
    pub geom_col: &'a str,
    pub is_geography: bool,
    pub columns: &'a [ColumnInfo],
    pub output_col: &'a str,
    pub op: PostgisOp,
    pub param_value: &'a str,
    pub group_by: &'a str,
    pub secondary_schema: &'a str,
    pub secondary_table: &'a str,
    pub secondary_geom_col: &'a str,
    pub secondary_is_geography: bool,
    pub secondary_columns: &'a [ColumnInfo],
}

pub fn build_postgis_processing_sql(p: &PostgisProcessingParams<'_>) -> Result<String, String> {
    if p.geom_col.trim().is_empty() {
        return Err("请选择空间字段。".into());
    }
    let source = quote_qualified(DatabaseEngine::Postgres, p.schema, p.table);
    let raw_src_geom = format!("src.{}", quote_ident(DatabaseEngine::Postgres, p.geom_col));
    let src_geom = if p.is_geography {
        format!("({raw_src_geom})::geometry")
    } else {
        raw_src_geom.clone()
    };
    let output = if p.op == PostgisOp::Validate {
        String::new()
    } else {
        let oc = p.output_col.trim();
        if oc.is_empty() {
            return Err("请输入输出几何列名称。".into());
        }
        quote_ident(DatabaseEngine::Postgres, oc)
    };

    match p.op {
        PostgisOp::Buffer => {
            let d: f64 = p.param_value.trim().parse().map_err(|_| "请输入有效的缓冲距离数值。")?;
            if !d.is_finite() {
                return Err("请输入有效的缓冲距离数值。".into());
            }
            Ok(format!("SELECT src.*, ST_Buffer({raw_src_geom}, {d}) AS {output}\nFROM {source} AS src;"))
        }
        PostgisOp::Simplify => {
            let tol: f64 = p.param_value.trim().parse().map_err(|_| "请输入有效的简化容差数值。")?;
            if !tol.is_finite() || tol < 0.0 {
                return Err("简化容差必须大于或等于 0。".into());
            }
            Ok(format!("SELECT src.*, ST_SimplifyPreserveTopology({src_geom}, {tol}) AS {output}\nFROM {source} AS src;"))
        }
        PostgisOp::Centroid => {
            Ok(format!("SELECT src.*, ST_Centroid({src_geom}) AS {output}\nFROM {source} AS src;"))
        }
        PostgisOp::Transform => {
            let srid: i64 = p.param_value.trim().parse().map_err(|_| "目标 SRID 必须是正整数。")?;
            if srid < 1 {
                return Err("目标 SRID 必须是正整数。".into());
            }
            Ok(format!("SELECT src.*, ST_Transform({src_geom}, {srid}) AS {output}\nFROM {source} AS src;"))
        }
        PostgisOp::Clip => {
            if p.secondary_table.trim().is_empty() || p.secondary_geom_col.trim().is_empty() {
                return Err("请选择叠加图层及其空间字段。".into());
            }
            let overlay = quote_qualified(DatabaseEngine::Postgres, p.secondary_schema, p.secondary_table);
            let raw_mask = format!("mask.{}", quote_ident(DatabaseEngine::Postgres, p.secondary_geom_col));
            let mask_geom = if p.secondary_is_geography { format!("({raw_mask})::geometry") } else { raw_mask };
            let inter = format!("ST_Intersection({src_geom}, {mask_geom})");
            Ok(format!(
                "SELECT src.*, {inter} AS {output}\nFROM {source} AS src\nJOIN {overlay} AS mask ON ST_Intersects({src_geom}, {mask_geom})\nWHERE NOT ST_IsEmpty({inter});"
            ))
        }
        PostgisOp::Dissolve => {
            let gb = p.group_by.trim();
            if gb.is_empty() {
                Ok(format!("SELECT ST_UnaryUnion(ST_Collect({src_geom})) AS {output}\nFROM {source} AS src;"))
            } else {
                let gexpr = format!("src.{}", quote_ident(DatabaseEngine::Postgres, gb));
                Ok(format!("SELECT {gexpr}, ST_UnaryUnion(ST_Collect({src_geom})) AS {output}\nFROM {source} AS src\nGROUP BY {gexpr};"))
            }
        }
        PostgisOp::Merge => {
            if p.secondary_table.trim().is_empty() || p.secondary_geom_col.trim().is_empty() {
                return Err("请选择第二个图层及其空间字段。".into());
            }
            let secondary = quote_qualified(DatabaseEngine::Postgres, p.secondary_schema, p.secondary_table);
            let raw_other = format!("other.{}", quote_ident(DatabaseEngine::Postgres, p.secondary_geom_col));
            let other_geom = if p.secondary_is_geography { format!("({raw_other})::geometry") } else { raw_other };
            let common: Vec<&str> = p
                .columns
                .iter()
                .filter(|c| {
                    c.name != p.geom_col
                        && !is_spatial_column_type(&c.data_type)
                        && p.secondary_columns.iter().any(|sc| {
                            sc.name == c.name
                                && sc.name != p.secondary_geom_col
                                && !is_spatial_column_type(&sc.data_type)
                                && sc.data_type.trim().eq_ignore_ascii_case(c.data_type.trim())
                        })
                })
                .map(|c| c.name.as_str())
                .collect();
            let mut left_parts: Vec<String> = common
                .iter()
                .map(|c| format!("src.{}", quote_ident(DatabaseEngine::Postgres, c)))
                .collect();
            left_parts.push(format!("{src_geom} AS {output}"));
            let mut right_parts: Vec<String> = common
                .iter()
                .map(|c| format!("other.{}", quote_ident(DatabaseEngine::Postgres, c)))
                .collect();
            right_parts.push(format!("{other_geom} AS {output}"));
            Ok(format!(
                "SELECT {} FROM {source} AS src\nUNION ALL\nSELECT {} FROM {secondary} AS other;",
                left_parts.join(", "),
                right_parts.join(", ")
            ))
        }
        PostgisOp::Polygonize => {
            Ok(format!("SELECT ST_Polygonize({src_geom}) AS {output}\nFROM {source} AS src;"))
        }
        PostgisOp::Validate => Ok(format!(
            "SELECT src.*, ST_IsValid({src_geom}) AS is_valid, ST_IsValidReason({src_geom}) AS validity_reason\nFROM {source} AS src\nWHERE {raw_src_geom} IS NULL OR NOT ST_IsValid({src_geom});"
        )),
        PostgisOp::MakeValid => {
            Ok(format!("SELECT src.*, ST_MakeValid({src_geom}) AS {output}\nFROM {source} AS src;"))
        }
    }
}

// ---- P0-2: Table Data Editor UPDATE SQL builder (aligned with desktop table-data-edit.ts) ----

pub fn is_editable_column(col: &ColumnInfo) -> bool {
    if col.primary_key {
        return false;
    }
    let dt = col.data_type.to_ascii_lowercase();
    for blocked in [
        "array", "binary", "blob", "bytea", "clob", "geography", "geometry", "image", "json",
        "large object", "object", "raster", "raw", "variant", "xml",
    ] {
        if dt.contains(blocked) {
            return false;
        }
    }
    true
}

fn format_typed_sql_literal(raw: &str, col: &ColumnInfo) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.eq_ignore_ascii_case("NULL") || (trimmed.is_empty() && col.nullable) {
        if !col.nullable {
            return Err(format!("{} 不允许为空", col.name));
        }
        return Ok("NULL".into());
    }
    let dt = col.data_type.to_ascii_lowercase();
    if dt.contains("bool") || dt == "bit" {
        return match trimmed.to_ascii_lowercase().as_str() {
            "true" | "1" | "yes" | "y" => Ok("TRUE".into()),
            "false" | "0" | "no" | "n" => Ok("FALSE".into()),
            _ => Err(format!("{} 请输入 true/false 或 1/0", col.name)),
        };
    }
    if ["int", "decimal", "numeric", "real", "float", "double", "number", "money"]
        .iter()
        .any(|k| dt.contains(k))
    {
        if trimmed.parse::<f64>().is_err() {
            return Err(format!("{} 需要有效的数值", col.name));
        }
        return Ok(trimmed.to_string());
    }
    Ok(format!("'{}'", raw.replace('\'', "''")))
}

pub fn build_table_row_update_sql(
    engine: DatabaseEngine,
    schema: &str,
    table: &str,
    columns: &[ColumnInfo],
    pk_cols: &[&ColumnInfo],
    original_row: &Map<String, Value>,
    edited_cells: &[(String, String)],
) -> Result<String, String> {
    if pk_cols.is_empty() {
        return Err("此表没有可识别的主键列，无法安全生成 UPDATE 语句。".into());
    }
    if edited_cells.is_empty() {
        return Err("没有待提交的单元格修改。".into());
    }
    let mut sets = Vec::new();
    for (col_name, new_val) in edited_cells {
        let Some(col) = columns.iter().find(|c| &c.name == col_name) else {
            continue;
        };
        let lit = format_typed_sql_literal(new_val, col)?;
        sets.push(format!("{} = {lit}", quote_ident(engine, col_name)));
    }
    let mut wheres = Vec::new();
    for pk in pk_cols {
        let orig = original_row.get(&pk.name);
        let cond = match orig {
            None | Some(Value::Null) => format!("{} IS NULL", quote_ident(engine, &pk.name)),
            Some(v) => format!("{} = {}", quote_ident(engine, &pk.name), sql_literal(Some(v))),
        };
        wheres.push(cond);
    }
    let target = quote_qualified(engine, schema, table);
    Ok(format!("UPDATE {target} SET {} WHERE {};", sets.join(", "), wheres.join(" AND ")))
}

// ---- P0-3: Object Browser Lazy Metadata Queries (Indexes / Foreign Keys / Partitions) ----

pub fn build_table_indexes_sql(engine: DatabaseEngine, schema: &str, table: &str) -> Option<String> {
    let sc = schema.replace('\'', "''");
    let tb = table.replace('\'', "''");
    match engine {
        DatabaseEngine::Postgres | DatabaseEngine::Greenplum => Some(format!(
            "SELECT indexname AS name, indexdef AS detail FROM pg_catalog.pg_indexes WHERE schemaname = '{sc}' AND tablename = '{tb}' ORDER BY indexname;"
        )),
        DatabaseEngine::Mysql | DatabaseEngine::Mariadb | DatabaseEngine::Oceanbase => Some(format!(
            "SELECT INDEX_NAME AS name, GROUP_CONCAT(COLUMN_NAME ORDER BY SEQ_IN_INDEX) AS detail FROM information_schema.STATISTICS WHERE TABLE_SCHEMA = '{sc}' AND TABLE_NAME = '{tb}' GROUP BY INDEX_NAME ORDER BY INDEX_NAME;"
        )),
        DatabaseEngine::Sqlite => Some(format!("PRAGMA index_list({});", quote_ident(engine, table))),
        DatabaseEngine::Sqlserver => Some(format!(
            "SELECT i.name AS name, i.type_desc AS detail FROM sys.indexes i JOIN sys.tables t ON i.object_id = t.object_id JOIN sys.schemas s ON t.schema_id = s.schema_id WHERE s.name = '{sc}' AND t.name = '{tb}' AND i.name IS NOT NULL ORDER BY i.name;"
        )),
        _ => None,
    }
}

pub fn build_table_foreign_keys_sql(engine: DatabaseEngine, schema: &str, table: &str) -> Option<String> {
    let sc = schema.replace('\'', "''");
    let tb = table.replace('\'', "''");
    match engine {
        DatabaseEngine::Postgres | DatabaseEngine::Greenplum => Some(format!(
            "SELECT tc.constraint_name AS name, kcu.column_name || ' -> ' || ccu.table_schema || '.' || ccu.table_name || '(' || ccu.column_name || ')' AS detail \
             FROM information_schema.table_constraints tc \
             JOIN information_schema.key_column_usage kcu ON tc.constraint_name = kcu.constraint_name AND tc.table_schema = kcu.table_schema \
             JOIN information_schema.constraint_column_usage ccu ON ccu.constraint_name = tc.constraint_name AND ccu.table_schema = tc.table_schema \
             WHERE tc.constraint_type = 'FOREIGN KEY' AND tc.table_schema = '{sc}' AND tc.table_name = '{tb}' ORDER BY tc.constraint_name;"
        )),
        DatabaseEngine::Mysql | DatabaseEngine::Mariadb | DatabaseEngine::Oceanbase => Some(format!(
            "SELECT CONSTRAINT_NAME AS name, CONCAT(COLUMN_NAME, ' -> ', REFERENCED_TABLE_SCHEMA, '.', REFERENCED_TABLE_NAME, '(', REFERENCED_COLUMN_NAME, ')') AS detail \
             FROM information_schema.KEY_COLUMN_USAGE \
             WHERE TABLE_SCHEMA = '{sc}' AND TABLE_NAME = '{tb}' AND REFERENCED_TABLE_NAME IS NOT NULL ORDER BY CONSTRAINT_NAME;"
        )),
        DatabaseEngine::Sqlite => Some(format!("PRAGMA foreign_key_list({});", quote_ident(engine, table))),
        _ => None,
    }
}

pub fn build_table_partitions_sql(engine: DatabaseEngine, schema: &str, table: &str) -> Option<String> {
    let sc = schema.replace('\'', "''");
    let tb = table.replace('\'', "''");
    match engine {
        DatabaseEngine::Postgres | DatabaseEngine::Greenplum => Some(format!(
            "SELECT child.relname AS name, pg_get_expr(child.relpartbound, child.oid) AS detail \
             FROM pg_inherits \
             JOIN pg_class parent ON pg_inherits.inhparent = parent.oid \
             JOIN pg_namespace pns ON parent.relnamespace = pns.oid \
             JOIN pg_class child ON pg_inherits.inhrelid = child.oid \
             WHERE pns.nspname = '{sc}' AND parent.relname = '{tb}' ORDER BY child.relname;"
        )),
        DatabaseEngine::Mysql | DatabaseEngine::Mariadb | DatabaseEngine::Oceanbase => Some(format!(
            "SELECT PARTITION_NAME AS name, PARTITION_EXPRESSION AS detail \
             FROM information_schema.PARTITIONS \
             WHERE TABLE_SCHEMA = '{sc}' AND TABLE_NAME = '{tb}' AND PARTITION_NAME IS NOT NULL ORDER BY PARTITION_ORDINAL_POSITION;"
        )),
        _ => None,
    }
}

// ---- P1-1: Multi-Statement SQL Splitter & UTF-8 Safe Find/Replace ----

fn has_executable_sql(stmt: &str) -> bool {
    let bytes = stmt.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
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
        return true;
    }
    false
}

pub fn split_sql_statements(sql: &str) -> Vec<String> {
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

        // Line comment --
        if b == b'-' && i + 1 < bytes.len() && bytes[i + 1] == b'-' {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        // Block comment /* ... */
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            continue;
        }
        // Dollar-quoted string $tag$...$tag$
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

pub fn find_all_match_ranges(haystack: &str, needle: &str, case_sensitive: bool) -> Vec<(usize, usize)> {
    if needle.is_empty() || haystack.is_empty() {
        return Vec::new();
    }
    if case_sensitive {
        let mut ranges = Vec::new();
        let mut pos = 0;
        while pos <= haystack.len() {
            if let Some(rel) = haystack[pos..].find(needle) {
                let s = pos + rel;
                let e = s + needle.len();
                ranges.push((s, e));
                pos = e.max(s + 1);
            } else {
                break;
            }
        }
        return ranges;
    }

    let needle_lc: Vec<char> = needle.chars().flat_map(|c| c.to_lowercase()).collect();
    if needle_lc.is_empty() {
        return Vec::new();
    }
    let mut hay_entries: Vec<(usize, usize, char)> = Vec::with_capacity(haystack.len());
    for (byte_idx, ch) in haystack.char_indices() {
        let end_idx = byte_idx + ch.len_utf8();
        for lc in ch.to_lowercase() {
            hay_entries.push((byte_idx, end_idx, lc));
        }
    }
    let m = needle_lc.len();
    let mut ranges = Vec::new();
    let mut i = 0;
    while i + m <= hay_entries.len() {
        let mut ok = true;
        for k in 0..m {
            if hay_entries[i + k].2 != needle_lc[k] {
                ok = false;
                break;
            }
        }
        if ok {
            ranges.push((hay_entries[i].0, hay_entries[i + m - 1].1));
            i += m;
        } else {
            i += 1;
        }
    }
    ranges
}

pub fn replace_match_at(
    haystack: &str,
    needle: &str,
    replacement: &str,
    match_idx: usize,
    case_sensitive: bool,
) -> Option<String> {
    let ranges = find_all_match_ranges(haystack, needle, case_sensitive);
    let &(s, e) = ranges.get(match_idx)?;
    let mut out = String::with_capacity(haystack.len() + replacement.len());
    out.push_str(&haystack[..s]);
    out.push_str(replacement);
    out.push_str(&haystack[e..]);
    Some(out)
}

pub fn replace_all_matches(
    haystack: &str,
    needle: &str,
    replacement: &str,
    case_sensitive: bool,
) -> (String, usize) {
    let ranges = find_all_match_ranges(haystack, needle, case_sensitive);
    if ranges.is_empty() {
        return (haystack.to_string(), 0);
    }
    let count = ranges.len();
    let mut out = String::with_capacity(haystack.len());
    let mut last = 0;
    for (s, e) in ranges {
        out.push_str(&haystack[last..s]);
        out.push_str(replacement);
        last = e;
    }
    out.push_str(&haystack[last..]);
    (out, count)
}

// ---- P2-1: Smart Connection Error Diagnostics ----

pub fn diagnose_connection_error(
    err: &str,
    password: Option<&str>,
    tls_mode: storage_core::TlsMode,
) -> String {
    let mut hints: Vec<&str> = Vec::new();
    if let Some(pw) = password {
        if pw.chars().any(|c| ('\u{FF01}'..='\u{FF5E}').contains(&c) || c == '\u{3000}') {
            hints.push("检测到密码包含中文全角字符，请切换英文输入法重新输入");
        }
    }
    let low = err.to_ascii_lowercase();
    if low.contains("tls")
        || low.contains("ssl")
        || low.contains("certificate")
        || low.contains("handshake")
    {
        if tls_mode != storage_core::TlsMode::Disable {
            hints.push("TLS 握手失败：若为内网自签名证书，可尝试切换为 Require 或禁用 TLS");
        } else {
            hints.push("服务端可能要求加密连接，请尝试将 TLS 模式改为 Require");
        }
    }
    if low.contains("connection refused") || low.contains("timed out") || low.contains("timeout") {
        hints.push("目标端口不可达：请检查主机地址、端口、防火墙及数据库服务状态");
    }
    if low.contains("password authentication failed") || low.contains("access denied") {
        hints.push("认证被拒绝：请核对用户名、密码及白名单权限");
    }
    if hints.is_empty() {
        err.to_string()
    } else {
        format!("{err}（诊断提示：{}）", hints.join("；"))
    }
}

// ---- P2-2: Multi-Database Listing SQL ----

pub fn build_list_databases_sql(engine: DatabaseEngine) -> Option<String> {
    match engine {
        DatabaseEngine::Postgres | DatabaseEngine::Greenplum => Some(
            "SELECT datname AS name FROM pg_database WHERE datistemplate = false ORDER BY datname;"
                .into(),
        ),
        DatabaseEngine::Mysql | DatabaseEngine::Mariadb | DatabaseEngine::Oceanbase => Some("SHOW DATABASES;".into()),
        DatabaseEngine::Sqlserver => {
            Some("SELECT name FROM sys.databases WHERE state = 0 ORDER BY name;".into())
        }
        _ => None,
    }
}

// ---- P3-1 & P3-2: SQL Autocomplete (Tables / Columns / Keywords / 35+ PostGIS) & Char-Range Helpers ----

pub fn char_range_to_byte_range(s: &str, start_char: usize, end_char: usize) -> (usize, usize) {
    let lo = start_char.min(end_char);
    let hi = start_char.max(end_char);
    let mut b_start = s.len();
    let mut b_end = s.len();
    for (ci, (bi, _)) in s.char_indices().enumerate() {
        if ci == lo {
            b_start = bi;
        }
        if ci == hi {
            b_end = bi;
            break;
        }
    }
    if lo == 0 && b_start > b_end {
        b_start = 0;
    }
    (b_start.min(b_end), b_end)
}

pub fn extract_prefix_token_before_cursor(s: &str, cursor_char: usize) -> (usize, usize, String) {
    let (byte_pos, _) = char_range_to_byte_range(s, cursor_char, cursor_char);
    let head = &s[..byte_pos];
    let mut token_start = byte_pos;
    for (bi, ch) in head.char_indices().rev() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            token_start = bi;
        } else {
            break;
        }
    }
    (token_start, byte_pos, s[token_start..byte_pos].to_string())
}

const POSTGIS_FUNCTIONS: &[(&str, &str)] = &[
    ("ST_AsGeoJSON(geom)", "导出 GeoJSON 字符串"),
    ("ST_AsText(geom)", "导出 WKT 文本"),
    ("ST_AsEWKT(geom)", "导出带 SRID 的 EWKT"),
    ("ST_GeomFromText('POINT(0 0)', 4326)", "从 WKT 构造几何"),
    ("ST_GeomFromGeoJSON(json)", "从 GeoJSON 构造几何"),
    ("ST_Buffer(geom, 100)", "缓冲区分析"),
    ("ST_Intersection(a, b)", "求交集几何"),
    ("ST_Union(geom)", "聚合/融合几何"),
    ("ST_Difference(a, b)", "求差集几何"),
    ("ST_SymDifference(a, b)", "对称差集"),
    ("ST_Intersects(a, b)", "空间相交判断"),
    ("ST_Contains(a, b)", "空间包含判断"),
    ("ST_Within(a, b)", "空间被包含判断"),
    ("ST_DWithin(a, b, 500)", "距离阈值内判断（走索引）"),
    ("ST_Distance(a, b)", "计算两几何距离"),
    ("ST_Area(geom)", "计算多边形面积"),
    ("ST_Length(geom)", "计算线长度"),
    ("ST_Perimeter(geom)", "计算周长"),
    ("ST_Centroid(geom)", "提取几何质心"),
    ("ST_PointOnSurface(geom)", "提取面内保证点"),
    ("ST_Simplify(geom, 0.001)", "道格拉斯抽稀"),
    ("ST_SimplifyPreserveTopology(geom, 0.001)", "保拓扑抽稀"),
    ("ST_Transform(geom, 4326)", "坐标系重投影"),
    ("ST_SetSRID(geom, 4326)", "设置空间参考 SRID"),
    ("ST_SRID(geom)", "获取 SRID"),
    ("ST_IsValid(geom)", "检查拓扑有效性"),
    ("ST_IsValidReason(geom)", "返回无效拓扑原因"),
    ("ST_MakeValid(geom)", "自动修复无效几何"),
    ("ST_Boundary(geom)", "提取几何边界"),
    ("ST_Envelope(geom)", "提取外接矩形"),
    ("ST_ConvexHull(geom)", "计算凸包"),
    ("ST_Collect(geom)", "合并为几何集合"),
    ("ST_Polygonize(geom)", "线转面构面"),
    ("ST_Dump(geom)", "拆解多部件几何"),
    ("ST_Multi(geom)", "转为 Multi* 类型"),
    ("ST_MakePoint(lon, lat)", "构造点几何"),
    ("ST_X(geom)", "提取点 X / 经度"),
    ("ST_Y(geom)", "提取点 Y / 纬度"),
    ("ST_NPoints(geom)", "统计顶点数"),
    ("ST_GeometryType(geom)", "返回几何类型名"),
];

const SQL_KEYWORDS: &[(&str, &str)] = &[
    ("SELECT", "查询列"),
    ("FROM", "指定表"),
    ("WHERE", "过滤条件"),
    ("GROUP BY", "分组聚合"),
    ("ORDER BY", "排序"),
    ("HAVING", "分组后过滤"),
    ("LIMIT", "限制返回行数"),
    ("OFFSET", "跳过行数"),
    ("LEFT JOIN", "左外连接"),
    ("INNER JOIN", "内连接"),
    ("DISTINCT", "去重"),
    ("WITH", "公共表表达式 CTE"),
    ("EXPLAIN ANALYZE", "查看实际执行计划"),
    ("CREATE TABLE", "创建表"),
    ("ALTER TABLE", "修改表结构"),
    ("INSERT INTO", "插入数据"),
    ("UPDATE", "更新数据"),
    ("DELETE FROM", "删除数据"),
    ("CASE WHEN", "条件表达式"),
];

pub fn sql_autocomplete_suggestions(
    prefix: &str,
    tables: &[db_core::TableInfo],
    columns: &[ColumnInfo],
) -> Vec<(&'static str, String, &'static str)> {
    let q = prefix.trim().to_ascii_lowercase();
    let mut out: Vec<(&'static str, String, &'static str)> = Vec::new();
    let max_items = 10usize;

    // 1. PostGIS functions (prioritized when prefix starts with st or _)
    for &(sig, desc) in POSTGIS_FUNCTIONS {
        if q.is_empty() || sig.to_ascii_lowercase().starts_with(&q) || (q.len() >= 2 && sig.to_ascii_lowercase().contains(&q)) {
            out.push(("PostGIS", sig.to_string(), desc));
            if out.len() >= max_items {
                return out;
            }
        }
    }
    // 2. Loaded columns
    for col in columns {
        if q.is_empty() || col.name.to_ascii_lowercase().contains(&q) {
            out.push(("列", col.name.clone(), "当前表字段"));
            if out.len() >= max_items {
                return out;
            }
        }
    }
    // 3. Loaded tables
    for tbl in tables {
        if q.is_empty() || tbl.name.to_ascii_lowercase().contains(&q) {
            out.push(("表", tbl.name.clone(), "当前库对象"));
            if out.len() >= max_items {
                return out;
            }
        }
    }
    // 4. SQL Keywords
    for &(kw, desc) in SQL_KEYWORDS {
        if q.is_empty() || kw.to_ascii_lowercase().starts_with(&q) {
            out.push(("SQL", kw.to_string(), desc));
            if out.len() >= max_items {
                return out;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use db_core::ColumnInfo;
    use storage_core::ConnectionProfile;

    #[test]
    fn phase_one_drafts() {
        let eng = DatabaseEngine::Oceanbase;
        assert_eq!(build_preview_sql(eng, "db", "orders", 10), "SELECT * FROM `db`.`orders` LIMIT 10;");
        assert!(build_table_indexes_sql(eng, "db", "orders").unwrap().contains("STATISTICS"));
        for policy in ["DISTRIBUTED BY (id)", "DISTRIBUTED RANDOMLY"] {
            assert!(build_table_structure_ddl(DatabaseEngine::Greenplum, "public", "orders", &[col("id", "int")], Some(policy)).ends_with(&format!("{policy};")));
        }
    }

    fn col(name: &str, data_type: &str) -> ColumnInfo {
        ColumnInfo {
            name: name.into(),
            data_type: data_type.into(),
            nullable: true,
            primary_key: false,
            default_value: None,
        }
    }

    fn base_cols() -> Vec<ColumnInfo> {
        vec![
            col("id", "integer"),
            col("name", "character varying"),
            col("shape\"src", "geometry"),
        ]
    }

    #[test]
    fn buffer_quotes_identifiers_and_uses_selected_geometry() {
        let cols = base_cols();
        let p = PostgisProcessingParams {
            schema: "odd schema",
            table: "roads\"main",
            geom_col: "shape\"src",
            is_geography: false,
            columns: &cols,
            output_col: "result_geom",
            op: PostgisOp::Buffer,
            param_value: "250",
            group_by: "",
            secondary_schema: "",
            secondary_table: "",
            secondary_geom_col: "",
            secondary_is_geography: false,
            secondary_columns: &[],
        };
        let sql = build_postgis_processing_sql(&p).unwrap();
        assert_eq!(
            sql,
            "SELECT src.*, ST_Buffer(src.\"shape\"\"src\", 250) AS \"result_geom\"\nFROM \"odd schema\".\"roads\"\"main\" AS src;"
        );
    }

    #[test]
    fn simplify_centroid_transform_and_polygonize_sql() {
        let cols = base_cols();
        let mk = |op: PostgisOp, param: &'static str| PostgisProcessingParams {
            schema: "public",
            table: "roads",
            geom_col: "shape\"src",
            is_geography: false,
            columns: &cols,
            output_col: "result_geom",
            op,
            param_value: param,
            group_by: "",
            secondary_schema: "",
            secondary_table: "",
            secondary_geom_col: "",
            secondary_is_geography: false,
            secondary_columns: &[],
        };
        assert!(build_postgis_processing_sql(&mk(PostgisOp::Simplify, "0.5")).unwrap().contains("ST_SimplifyPreserveTopology(src.\"shape\"\"src\", 0.5)"));
        assert!(build_postgis_processing_sql(&mk(PostgisOp::Centroid, "")).unwrap().contains("ST_Centroid(src.\"shape\"\"src\")"));
        assert!(build_postgis_processing_sql(&mk(PostgisOp::Transform, "3857")).unwrap().contains("ST_Transform(src.\"shape\"\"src\", 3857)"));
        assert!(build_postgis_processing_sql(&mk(PostgisOp::Polygonize, "")).unwrap().contains("ST_Polygonize(src.\"shape\"\"src\")"));
    }

    #[test]
    fn clip_requires_overlay_and_generates_spatial_join() {
        let cols = base_cols();
        let overlay = vec![col("outline", "geometry")];
        let mut p = PostgisProcessingParams {
            schema: "public",
            table: "roads",
            geom_col: "shape\"src",
            is_geography: false,
            columns: &cols,
            output_col: "result_geom",
            op: PostgisOp::Clip,
            param_value: "",
            group_by: "",
            secondary_schema: "mask data",
            secondary_table: "zones",
            secondary_geom_col: "outline",
            secondary_is_geography: false,
            secondary_columns: &overlay,
        };
        let sql = build_postgis_processing_sql(&p).unwrap();
        assert!(sql.contains("ST_Intersection(src.\"shape\"\"src\", mask.\"outline\") AS \"result_geom\""));
        assert!(sql.contains("JOIN \"mask data\".\"zones\" AS mask ON ST_Intersects(src.\"shape\"\"src\", mask.\"outline\")"));
        assert!(sql.contains("WHERE NOT ST_IsEmpty("));
        p.secondary_table = "";
        assert!(build_postgis_processing_sql(&p).is_err());
    }

    #[test]
    fn dissolve_all_or_grouped() {
        let cols = vec![col("region\"code", "text"), col("shape\"src", "geometry")];
        let mk = |group: &'static str| PostgisProcessingParams {
            schema: "public",
            table: "roads",
            geom_col: "shape\"src",
            is_geography: false,
            columns: &cols,
            output_col: "result_geom",
            op: PostgisOp::Dissolve,
            param_value: "",
            group_by: group,
            secondary_schema: "",
            secondary_table: "",
            secondary_geom_col: "",
            secondary_is_geography: false,
            secondary_columns: &[],
        };
        let all = build_postgis_processing_sql(&mk("")).unwrap();
        assert!(all.contains("ST_UnaryUnion(ST_Collect(src.\"shape\"\"src\"))"));
        let grouped = build_postgis_processing_sql(&mk("region\"code")).unwrap();
        assert!(grouped.contains("SELECT src.\"region\"\"code\", ST_UnaryUnion"));
        assert!(grouped.contains("GROUP BY src.\"region\"\"code\""));
    }

    #[test]
    fn merge_keeps_matching_attribute_columns_and_normalizes_geography() {
        let cols = base_cols();
        let other_cols = vec![
            col("id", "integer"),
            col("name", "character varying"),
            col("geom", "geography"),
            col("rank", "text"),
        ];
        let p = PostgisProcessingParams {
            schema: "public",
            table: "roads",
            geom_col: "shape\"src",
            is_geography: false,
            columns: &cols,
            output_col: "result_geom",
            op: PostgisOp::Merge,
            param_value: "",
            group_by: "",
            secondary_schema: "other",
            secondary_table: "roads_2",
            secondary_geom_col: "geom",
            secondary_is_geography: true,
            secondary_columns: &other_cols,
        };
        let sql = build_postgis_processing_sql(&p).unwrap();
        assert!(sql.contains("SELECT src.\"id\", src.\"name\", src.\"shape\"\"src\" AS \"result_geom\""));
        assert!(sql.contains("SELECT other.\"id\", other.\"name\", (other.\"geom\")::geometry AS \"result_geom\""));
        assert!(sql.contains("UNION ALL"));
        assert!(!sql.contains("\"rank\""));
    }

    #[test]
    fn validate_and_make_valid_queries() {
        let cols = base_cols();
        let mk = |op: PostgisOp| PostgisProcessingParams {
            schema: "public",
            table: "roads",
            geom_col: "shape\"src",
            is_geography: false,
            columns: &cols,
            output_col: "result_geom",
            op,
            param_value: "",
            group_by: "",
            secondary_schema: "",
            secondary_table: "",
            secondary_geom_col: "",
            secondary_is_geography: false,
            secondary_columns: &[],
        };
        let validate = build_postgis_processing_sql(&mk(PostgisOp::Validate)).unwrap();
        assert!(validate.contains("ST_IsValidReason(src.\"shape\"\"src\") AS validity_reason"));
        assert!(validate.contains("WHERE src.\"shape\"\"src\" IS NULL OR NOT ST_IsValid"));
        let make_valid = build_postgis_processing_sql(&mk(PostgisOp::MakeValid)).unwrap();
        assert!(make_valid.contains("ST_MakeValid(src.\"shape\"\"src\") AS \"result_geom\""));
    }

    #[test]
    fn geography_aware_buffer_and_planar_casts() {
        let cols = vec![col("geom", "geography")];
        let mk = |op: PostgisOp, param: &'static str| PostgisProcessingParams {
            schema: "public",
            table: "roads",
            geom_col: "geom",
            is_geography: true,
            columns: &cols,
            output_col: "result_geom",
            op,
            param_value: param,
            group_by: "",
            secondary_schema: "",
            secondary_table: "",
            secondary_geom_col: "",
            secondary_is_geography: false,
            secondary_columns: &[],
        };
        let buffer = build_postgis_processing_sql(&mk(PostgisOp::Buffer, "100")).unwrap();
        assert!(buffer.contains("ST_Buffer(src.\"geom\", 100)"));
        assert!(!buffer.contains("::geometry"));
        let simplify = build_postgis_processing_sql(&mk(PostgisOp::Simplify, "0.01")).unwrap();
        assert!(simplify.contains("ST_SimplifyPreserveTopology((src.\"geom\")::geometry, 0.01)"));
    }

    #[test]
    fn rejects_invalid_numeric_values_and_missing_operands() {
        let cols = base_cols();
        let mk = |op: PostgisOp, param: &'static str, output: &'static str| PostgisProcessingParams {
            schema: "public",
            table: "roads",
            geom_col: "shape\"src",
            is_geography: false,
            columns: &cols,
            output_col: output,
            op,
            param_value: param,
            group_by: "",
            secondary_schema: "",
            secondary_table: "",
            secondary_geom_col: "",
            secondary_is_geography: false,
            secondary_columns: &[],
        };
        assert!(build_postgis_processing_sql(&mk(PostgisOp::Buffer, "abc", "g")).is_err());
        assert!(build_postgis_processing_sql(&mk(PostgisOp::Simplify, "-1", "g")).is_err());
        assert!(build_postgis_processing_sql(&mk(PostgisOp::Transform, "0", "g")).is_err());
        assert!(build_postgis_processing_sql(&mk(PostgisOp::Clip, "", "g")).is_err());
        assert!(build_postgis_processing_sql(&mk(PostgisOp::Merge, "", "g")).is_err());
        assert!(build_postgis_processing_sql(&mk(PostgisOp::Buffer, "1", "  ")).is_err());
    }

    fn load_env_for_live() -> std::collections::BTreeMap<String, String> {
        let mut map = std::collections::BTreeMap::new();
        for path in ["docker/.env", "../docker/.env", "../../docker/.env", "../../../docker/.env"] {
            if let Ok(content) = std::fs::read_to_string(path) {
                for line in content.lines() {
                    let t = line.trim();
                    if t.is_empty() || t.starts_with('#') {
                        continue;
                    }
                    if let Some((k, v)) = t.split_once('=') {
                        map.insert(k.trim().to_string(), v.trim().to_string());
                    }
                }
                break;
            }
        }
        map
    }

    fn pg_live_profile(env: &std::collections::BTreeMap<String, String>) -> ConnectionProfile {
        let now = chrono::Utc::now();
        ConnectionProfile {
            id: "live-pg".into(),
            name: "live-pg".into(),
            engine: DatabaseEngine::Postgres,
            host: Some("127.0.0.1".into()),
            port: Some(env.get("DBSTUDIO_POSTGIS_PORT").and_then(|v| v.parse().ok()).unwrap_or(25432)),
            database: Some(env.get("DBSTUDIO_PG_DATABASE").cloned().unwrap_or_else(|| "dbstudio_test".into())),
            user: Some(env.get("DBSTUDIO_PG_USER").cloned().unwrap_or_else(|| "dbstudio".into())),
            password: Some(env.get("DBSTUDIO_PG_PASSWORD").cloned().unwrap_or_default()),
            path: None,
            uri: None,
            encrypt: None,
            trust_server_certificate: None,
            ssl: false,
            tls_mode: storage_core::TlsMode::Disable,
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

    #[test]
    fn live_postgis_processing_ops_reference_sql_executes() {
        let env = load_env_for_live();
        if env.is_empty() {
            eprintln!("skip: docker/.env not found");
            return;
        }
        let pg = pg_live_profile(&env);
        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        rt.block_on(async move {
            let setup = r#"
                DROP TABLE IF EXISTS public.h_i08_pts;
                DROP TABLE IF EXISTS public.h_i08_lines;
                DROP TABLE IF EXISTS public.h_i08_mask;
                DROP TABLE IF EXISTS public.h_i08_other;
                DROP TABLE IF EXISTS public.h_i08_invalid;
                CREATE TABLE public.h_i08_pts (id INTEGER, name TEXT, geom geometry(Point, 4326));
                INSERT INTO public.h_i08_pts VALUES
                    (1, 'a', ST_SetSRID(ST_MakePoint(104.0, 30.5), 4326)),
                    (2, 'b', ST_SetSRID(ST_MakePoint(104.1, 30.6), 4326));
                CREATE TABLE public.h_i08_lines (id INTEGER, name TEXT, geom geometry(LineString, 4326));
                INSERT INTO public.h_i08_lines VALUES
                    (1, 'l', ST_SetSRID(ST_GeomFromText('LINESTRING(0 0, 1 0)'), 4326)),
                    (2, 'l', ST_SetSRID(ST_GeomFromText('LINESTRING(1 0, 1 1)'), 4326)),
                    (3, 'l', ST_SetSRID(ST_GeomFromText('LINESTRING(1 1, 0 1)'), 4326)),
                    (4, 'l', ST_SetSRID(ST_GeomFromText('LINESTRING(0 1, 0 0)'), 4326));
                CREATE TABLE public.h_i08_mask (id INTEGER, name TEXT, geom geometry(Polygon, 4326));
                INSERT INTO public.h_i08_mask VALUES
                    (1, 'z', ST_SetSRID(ST_GeomFromText('POLYGON((103.9 30.4, 104.05 30.4, 104.05 30.55, 103.9 30.55, 103.9 30.4))'), 4326));
                CREATE TABLE public.h_i08_other (id INTEGER, name TEXT, geom geometry(Point, 4326));
                INSERT INTO public.h_i08_other VALUES
                    (3, 'c', ST_SetSRID(ST_MakePoint(104.2, 30.7), 4326));
                CREATE TABLE public.h_i08_invalid (id INTEGER, geom geometry(Polygon, 4326));
                INSERT INTO public.h_i08_invalid VALUES
                    (1, ST_SetSRID(ST_GeomFromText('POLYGON((0 0, 1 1, 1 0, 0 1, 0 0))'), 4326));
            "#;
            db_core::backup::execute_sql_script(&pg, setup).await.expect("setup postgis tables");

            let pts = db_core::list_columns(&pg, "public", "h_i08_pts").await.unwrap();
            let lines = db_core::list_columns(&pg, "public", "h_i08_lines").await.unwrap();
            let mask = db_core::list_columns(&pg, "public", "h_i08_mask").await.unwrap();
            let other = db_core::list_columns(&pg, "public", "h_i08_other").await.unwrap();
            let invalid = db_core::list_columns(&pg, "public", "h_i08_invalid").await.unwrap();

            let pg_ref = pg.clone();
            let run = move |sql: String| {
                let pg_ref = pg_ref.clone();
                async move {
                    db_core::execute_query(&pg_ref, &sql, 100).await.expect("postgis processing sql")
                }
            };
            fn base_params<'a>(table: &'a str, cols: &'a [ColumnInfo]) -> PostgisProcessingParams<'a> {
                PostgisProcessingParams {
                    schema: "public",
                    table,
                    geom_col: "geom",
                    is_geography: false,
                    columns: cols,
                    output_col: "result_geom",
                    op: PostgisOp::Buffer,
                    param_value: "100",
                    group_by: "",
                    secondary_schema: "public",
                    secondary_table: "",
                    secondary_geom_col: "",
                    secondary_is_geography: false,
                    secondary_columns: &[],
                }
            }

            // Buffer + centroid + transform + simplify on points.
            let qr = run(build_postgis_processing_sql(&base_params("h_i08_pts", &pts)).unwrap()).await;
            assert_eq!(qr.rows.len(), 2);
            let mut p = base_params("h_i08_pts", &pts);
            p.op = PostgisOp::Centroid;
            assert_eq!(run(build_postgis_processing_sql(&p).unwrap()).await.rows.len(), 2);
            p.op = PostgisOp::Transform;
            p.param_value = "3857";
            let transformed_sql = build_postgis_processing_sql(&p).unwrap();
            let wrapped = format!("SELECT ST_SRID(result_geom) AS srid FROM ({}) sub", transformed_sql.trim_end_matches(';'));
            let tr = run(wrapped).await;
            assert_eq!(tr.rows.len(), 2);
            let srid = tr.rows[0].get("srid").and_then(|v| v.as_i64().or_else(|| v.as_str().and_then(|s| s.parse().ok())));
            assert_eq!(srid, Some(3857), "row={:?}", tr.rows[0]);
            p.op = PostgisOp::Simplify;
            p.param_value = "0.01";
            assert_eq!(run(build_postgis_processing_sql(&p).unwrap()).await.rows.len(), 2);

            // Clip with overlay polygon: only the point inside the mask survives.
            let mut clip = base_params("h_i08_pts", &pts);
            clip.op = PostgisOp::Clip;
            clip.secondary_table = "h_i08_mask";
            clip.secondary_geom_col = "geom";
            clip.secondary_columns = &mask;
            let clipped = run(build_postgis_processing_sql(&clip).unwrap()).await;
            assert_eq!(clipped.rows.len(), 1, "clip rows={:?}", clipped.rows);
            assert_eq!(
                clipped.rows[0].get("id").and_then(|v| v.as_i64().or_else(|| v.as_str().and_then(|s| s.parse().ok()))),
                Some(1)
            );

            // Merge with second layer keeps 3 rows and normalizes geometry output.
            let mut merge = base_params("h_i08_pts", &pts);
            merge.op = PostgisOp::Merge;
            merge.secondary_table = "h_i08_other";
            merge.secondary_geom_col = "geom";
            merge.secondary_columns = &other;
            let merged = run(build_postgis_processing_sql(&merge).unwrap()).await;
            assert_eq!(merged.rows.len(), 3);

            // Dissolve grouped by attribute and ungrouped.
            let mut dissolve = base_params("h_i08_mask", &mask);
            dissolve.op = PostgisOp::Dissolve;
            dissolve.group_by = "name";
            let dissolved = run(build_postgis_processing_sql(&dissolve).unwrap()).await;
            assert_eq!(dissolved.rows.len(), 1);
            dissolve.group_by = "";
            assert_eq!(run(build_postgis_processing_sql(&dissolve).unwrap()).await.rows.len(), 1);

            // Polygonize lines into a polygon.
            let mut poly = base_params("h_i08_lines", &lines);
            poly.op = PostgisOp::Polygonize;
            let poly_sql = build_postgis_processing_sql(&poly).unwrap();
            let poly_wrapped = format!(
                "SELECT ST_GeometryType(result_geom) AS result_type, ST_NumGeometries(result_geom) AS n FROM ({}) sub",
                poly_sql.trim_end_matches(';')
            );
            let poly_qr = run(poly_wrapped).await;
            assert_eq!(poly_qr.rows.len(), 1);
            let gtype = poly_qr.rows[0].get("result_type").and_then(|v| v.as_str()).unwrap_or("");
            assert!(gtype.contains("POLYGON") || gtype.contains("GeometryCollection"), "polygonize type={gtype}");
            let n_geoms = poly_qr.rows[0]
                .get("n")
                .and_then(|v| v.as_i64().or_else(|| v.as_str().and_then(|s| s.parse().ok())))
                .unwrap_or(0);
            assert!(n_geoms >= 1, "polygonize geometry count={n_geoms}");

            // Validate detects the bow-tie polygon; MakeValid repairs it.
            let mut validate = base_params("h_i08_invalid", &invalid);
            validate.op = PostgisOp::Validate;
            let val_qr = run(build_postgis_processing_sql(&validate).unwrap()).await;
            assert_eq!(val_qr.rows.len(), 1);
            validate.op = PostgisOp::MakeValid;
            let fixed = run(build_postgis_processing_sql(&validate).unwrap()).await;
            assert_eq!(fixed.rows.len(), 1);

            let cleanup = "DROP TABLE public.h_i08_pts; DROP TABLE public.h_i08_lines; DROP TABLE public.h_i08_mask; DROP TABLE public.h_i08_other; DROP TABLE public.h_i08_invalid;";
            db_core::backup::execute_sql_script(&pg, cleanup).await.expect("cleanup postgis tables");
            eprintln!("I08 live postgis processing ops passed (10 operations verified)");
        });
    }


    #[test]
    fn d27_d28_result_selection_copy_formats_tsv_csv_json_and_headers() {
        use db_core::QueryResult;
        let mut r1 = serde_json::Map::new();
        r1.insert("id".into(), serde_json::json!(1));
        r1.insert("name".into(), serde_json::json!("Alice"));
        r1.insert("city".into(), serde_json::json!("Chengdu"));
        let mut r2 = serde_json::Map::new();
        r2.insert("id".into(), serde_json::json!(2));
        r2.insert("name".into(), serde_json::json!("Bob\tX"));
        r2.insert("city".into(), serde_json::json!("Chong,Du"));
        let qr = QueryResult {
            vector_columns: Vec::new(),
            columns: vec!["id".into(), "name".into(), "city".into()],
            rows: vec![r1, r2],
            row_count: 2,
            duration_ms: 1,
            command: "SELECT".into(),
            preview: None,
            graph: None,
        };
        let filtered = vec![1usize, 0usize];

        // Single-cell / range TSV without headers (Ctrl+C path).
        assert_eq!(format_selection_tsv(&qr, &filtered, 0, 0, 1, 1, false), "Bob\tX");
        assert_eq!(format_selection_tsv(&qr, &filtered, 0, 1, 0, 1, false), "2\tBob\tX\n1\tAlice");
        // With headers (Ctrl+Shift+C path) follows filtered row order.
        assert_eq!(
            format_selection_tsv(&qr, &filtered, 0, 1, 1, 2, true),
            "name\tcity\nBob\tX\tChong,Du\nAlice\tChengdu"
        );
        // Whole-result copy (no selection) and row/column copies.
        assert_eq!(format_result_tsv(&qr, false), "1\tAlice\tChengdu\n2\tBob\tX\tChong,Du");
        assert_eq!(format_row_tsv(&qr, 0), "1\tAlice\tChengdu");
        assert_eq!(format_column_text(&qr, 2, true), "city\nChengdu\nChong,Du");
        assert_eq!(format_selection_headers(&qr, 0, 2), "id\tname\tcity");
        // CSV escaping for selection.
        let csv = format_selection_csv(&qr, &filtered, 0, 0, 1, 2, true);
        assert!(csv.starts_with("name,city\n"), "csv={csv}");
        assert!(csv.contains("\"Chong,Du\""), "csv={csv}");
        // JSON selection preserves cell values.
        let json_txt = format_selection_json(&qr, &filtered, 0, 0, 0, 1);
        let parsed: serde_json::Value = serde_json::from_str(&json_txt).unwrap();
        assert_eq!(parsed[0]["id"], 2);
        assert_eq!(parsed[0]["name"], "Bob\tX");
        // Out-of-range selection is empty rather than panicking.
        assert_eq!(format_selection_tsv(&qr, &filtered, 5, 9, 0, 2, true), "");
        assert_eq!(format_selection_headers(&qr, 5, 9), "");

        // Ctrl+click multi-cell ranges keep grid alignment with empty gaps.
        let ranges = vec![(0usize, 0usize, 0usize, 0usize), (1, 1, 1, 2)];
        let multi = format_selection_tsv_multi(&qr, &filtered, &ranges, false);
        assert_eq!(multi, "2\t\t\n\tAlice\tChengdu");
        let multi_h = format_selection_tsv_multi(&qr, &filtered, &ranges, true);
        assert!(multi_h.starts_with("id\tname\tcity\n"), "multi_h={multi_h}");
        assert!(format_selection_tsv_multi(&qr, &filtered, &[], true).is_empty());
        assert!(format_selection_tsv_multi(&qr, &filtered, &[(99, 99, 0, 0)], true).is_empty());

        // Non-contiguous multi-column selection (col 0 + col 2) compacts to only those 2 columns.
        let non_adj_cols = vec![(0usize, 1usize, 0usize, 0usize), (0, 1, 2, 2)];
        assert_eq!(selection_dimensions(&qr, &filtered, &non_adj_cols), (2, 2));
        assert_eq!(format_selection_headers_multi(&qr, &filtered, &non_adj_cols), "id\tcity");
        assert_eq!(format_selection_tsv_multi(&qr, &filtered, &non_adj_cols, true), "id\tcity\n2\tChong,Du\n1\tChengdu");
        assert_eq!(format_selection_csv_multi(&qr, &filtered, &non_adj_cols, true), "id,city\n2,\"Chong,Du\"\n1,Chengdu");
        let json_multi = format_selection_json_multi(&qr, &filtered, &non_adj_cols);
        assert!(json_multi.contains("\"id\"") && json_multi.contains("\"city\"") && !json_multi.contains("\"name\""), "json={json_multi}");
        let ins_multi = format_selection_insert_multi(&qr, DatabaseEngine::Postgres, "public", "users", &filtered, &non_adj_cols);
        assert!(ins_multi.contains("\"id\", \"city\"") && !ins_multi.contains("\"name\""), "ins={ins_multi}");

        // Custom delimiter file export (pipe |) avoids quoting WKT/comma fields while preserving headers & BOM.
        let tmp = std::env::temp_dir().join(format!("db_studio_delim_test_{}.txt", std::process::id()));
        let tmp_str = tmp.to_string_lossy().to_string();
        let (rc, bytes) = write_delimited_rows_to_file(&tmp_str, &qr.columns, &qr.rows, "|", true, false).unwrap();
        assert_eq!(rc, 2);
        assert!(bytes > 0);
        let written = std::fs::read_to_string(&tmp).unwrap();
        let _ = std::fs::remove_file(&tmp);
        assert_eq!(written, "id|name|city\n1|Alice|Chengdu\n2|Bob\tX|Chong,Du\n");
    }

    #[test]
    fn redis_preview_commands_and_key_quoting() {
        assert_eq!(build_redis_preview_command("user:1001", "string", 100), "GET user:1001");
        assert_eq!(build_redis_preview_command("user:1001", "hash", 100), "HSCAN user:1001 0 COUNT 100");
        assert_eq!(build_redis_preview_command("queue:jobs", "list", 100), "LRANGE queue:jobs 0 99");
        assert_eq!(build_redis_preview_command("tags:active", "set", 100), "SSCAN tags:active 0 COUNT 100");
        assert_eq!(build_redis_preview_command("board:top", "zset", 100), "ZRANGE board:top 0 99 WITHSCORES");
        assert_eq!(build_redis_preview_command("events:main", "stream", 100), "XRANGE events:main - + COUNT 100");
        assert_eq!(build_redis_preview_command("unknown:key", "none", 100), "TYPE unknown:key");
        assert_eq!(build_redis_preview_command("unknown:key", "", 100), "TYPE unknown:key");

        // Keys with spaces, quotes, backslashes, or empty key are cleanly quoted.
        assert_eq!(
            build_redis_preview_command("my \"spaced\"\\key", "string", 100),
            "GET \"my \\\"spaced\\\"\\\\key\""
        );
        assert_eq!(quote_redis_key(""), "\"\"");
        assert_eq!(quote_redis_key("simple:key_1"), "simple:key_1");

        // Relational draft helpers return empty for Redis.
        assert!(build_maintenance_drafts(DatabaseEngine::Redis, "db0", "k").is_empty());
        assert!(build_view_definition_sql(DatabaseEngine::Redis, "db0", "v").is_empty());
        assert!(build_spatial_index_diagnostic_sql(DatabaseEngine::Redis, "db0", "k").is_empty());
    }

}
