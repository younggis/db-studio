//! Tier 2 Declarative Spatial SQL validator & routing layer.
//!
//! Enforces strict read-only SELECT/CTE sandboxing and routes execution to:
//! - `PostgisPushdown` when an authorized PostGIS connection is attached, or
//! - `LocalOgrSqlite` (embedded GDAL SQLite/SpatiaLite dialect) when working on
//!   local vector files with zero external database installation.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpatialSqlEngine {
    LocalOgrSqlite,
    PostgisPushdown,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SpatialSqlPlan {
    pub normalized_sql: String,
    pub engine: SpatialSqlEngine,
    pub uses_cte: bool,
    pub referenced_handles: Vec<String>,
}

const FORBIDDEN_KEYWORDS: &[&str] = &[
    "DROP",
    "DELETE",
    "INSERT",
    "UPDATE",
    "ALTER",
    "TRUNCATE",
    "CREATE",
    "REPLACE",
    "ATTACH",
    "DETACH",
    "PRAGMA",
    "VACUUM",
    "COPY",
    "GRANT",
    "REVOKE",
    "EXEC",
    "EXECUTE",
    "CALL",
    "LOAD_EXTENSION",
];

/// Quotes a SQL / OGR SQLite-dialect identifier, escaping embedded double quotes.
pub fn quote_sql_identifier(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// Rewrites logical handle ids (e.g. `L1`, `T1`) used as table references in a
/// Spatial SQL statement into the real layer names inside the source dataset.
///
/// `ogr2ogr -dialect SQLite -sql` exposes layers only by their **layer name**
/// (`parcels`), never by the agent's logical handle id (`L1`). Without this
/// mapping an LLM-authored `SELECT ... FROM L1` fails with `no such table: L1`.
///
/// Only bare identifiers (and `"quoted"` / `[bracketed]` / `` `backticked` ``
/// identifiers) are replaced; single-quoted string literals are copied verbatim.
pub fn rewrite_handle_references(sql: &str, handle_to_layer: &[(String, String)]) -> String {
    let aliases: Vec<(String, String)> = handle_to_layer
        .iter()
        .filter(|(handle, layer)| !handle.trim().is_empty() && !layer.trim().is_empty())
        .map(|(handle, layer)| (handle.trim().to_ascii_uppercase(), layer.trim().to_string()))
        .collect();
    if aliases.is_empty() {
        return sql.to_string();
    }
    let mapped = |candidate: &str| -> Option<String> {
        let upper = candidate.trim().to_ascii_uppercase();
        aliases
            .iter()
            .find(|(handle, _)| *handle == upper)
            .map(|(_, layer)| quote_sql_identifier(layer))
    };

    let chars: Vec<char> = sql.chars().collect();
    let mut out = String::with_capacity(sql.len() + 16);
    let mut i = 0usize;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '\'' || ch == '"' || ch == '`' {
            let start = i;
            let mut content = String::new();
            i += 1;
            while i < chars.len() {
                if chars[i] == ch {
                    if i + 1 < chars.len() && chars[i + 1] == ch {
                        content.push(ch);
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                content.push(chars[i]);
                i += 1;
            }
            if ch == '\'' {
                out.extend(&chars[start..i]);
            } else if let Some(name) = mapped(&content) {
                out.push_str(&name);
            } else {
                out.extend(&chars[start..i]);
            }
            continue;
        }
        if ch == '[' {
            let start = i;
            let mut j = i + 1;
            let mut content = String::new();
            while j < chars.len() && chars[j] != ']' {
                content.push(chars[j]);
                j += 1;
            }
            let end = if j < chars.len() { j + 1 } else { j };
            if let Some(name) = mapped(&content) {
                out.push_str(&name);
            } else {
                out.extend(&chars[start..end]);
            }
            i = end;
            continue;
        }
        if ch.is_ascii_alphabetic() || ch == '_' {
            let start = i;
            i += 1;
            while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '_' || chars[i] == '$') {
                i += 1;
            }
            let bare: String = chars[start..i].iter().collect();
            out.push_str(&mapped(&bare).unwrap_or(bare));
            continue;
        }
        out.push(ch);
        i += 1;
    }
    out
}

/// Validates that an AI-generated Spatial SQL query is strictly read-only,
/// single-statement, and free of DDL/DML/extension-loading escapes.
pub fn validate_safe_spatial_sql(
    raw_sql: &str,
    has_postgis_source: bool,
    referenced_handles: Vec<String>,
) -> Result<SpatialSqlPlan, String> {
    let trimmed = raw_sql.trim().trim_end_matches(';').trim();
    if trimmed.is_empty() {
        return Err("空间 SQL 不能为空。".into());
    }
    if trimmed.len() > 16_000 {
        return Err("空间 SQL 超过 16,000 字符安全上限。".into());
    }
    if trimmed.contains(';') {
        return Err("空间 SQL 仅允许单条只读查询语句，禁止包含分号多语句。".into());
    }
    if trimmed.contains("--") || trimmed.contains("/*") || trimmed.contains("*/") {
        return Err("空间 SQL 禁止包含注释符号（-- 或 /* */），请提交干净的查询语句。".into());
    }

    let upper = trimmed.to_ascii_uppercase();
    let uses_cte = upper.starts_with("WITH ") || upper.starts_with("WITH\n") || upper.starts_with("WITH\t");
    let starts_select = upper.starts_with("SELECT ") || upper.starts_with("SELECT\n") || upper.starts_with("SELECT\t");
    if !uses_cte && !starts_select {
        return Err("空间 SQL 必须以 SELECT 或 WITH (CTE) 开头。".into());
    }

    // Tokenize on non-alphanumeric/underscore boundaries outside single-quoted literals.
    let tokens = extract_unquoted_upper_tokens(trimmed);
    for kw in FORBIDDEN_KEYWORDS {
        if tokens.iter().any(|t| t == kw) {
            return Err(format!("空间 SQL 沙箱拦截：禁止使用写操作或管理关键字 `{kw}`。"));
        }
    }

    Ok(SpatialSqlPlan {
        normalized_sql: trimmed.to_string(),
        engine: if has_postgis_source {
            SpatialSqlEngine::PostgisPushdown
        } else {
            SpatialSqlEngine::LocalOgrSqlite
        },
        uses_cte,
        referenced_handles,
    })
}

fn extract_unquoted_upper_tokens(sql: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_single_quote = false;
    let mut chars = sql.chars().peekable();

    while let Some(ch) = chars.next() {
        if ch == '\'' {
            if in_single_quote && chars.peek() == Some(&'\'') {
                chars.next();
            } else {
                in_single_quote = !in_single_quote;
            }
            if !current.is_empty() {
                tokens.push(current.to_ascii_uppercase());
                current.clear();
            }
            continue;
        }
        if in_single_quote {
            continue;
        }
        if ch.is_ascii_alphanumeric() || ch == '_' {
            current.push(ch);
        } else if !current.is_empty() {
            tokens.push(current.to_ascii_uppercase());
            current.clear();
        }
    }
    if !current.is_empty() {
        tokens.push(current.to_ascii_uppercase());
    }
    tokens
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allows_clean_cte_spatial_sql_for_local_files() {
        let sql = "WITH ranked AS (SELECT id, area, ROW_NUMBER() OVER (PARTITION BY district ORDER BY area DESC) AS rn FROM L1) SELECT * FROM ranked WHERE rn <= 3";
        let plan = validate_safe_spatial_sql(sql, false, vec!["L1".into()]).expect("valid CTE");
        assert_eq!(plan.engine, SpatialSqlEngine::LocalOgrSqlite);
        assert!(plan.uses_cte);
    }

    #[test]
    fn routes_to_postgis_when_connected() {
        let sql = "SELECT id, ST_Area(geom) AS area_m2 FROM parcels WHERE ST_Area(geom) > 500";
        let plan = validate_safe_spatial_sql(sql, true, vec!["L1".into()]).expect("valid select");
        assert_eq!(plan.engine, SpatialSqlEngine::PostgisPushdown);
    }

    #[test]
    fn blocks_ddl_dml_and_multi_statements() {
        assert!(validate_safe_spatial_sql("DELETE FROM L1", false, vec![]).is_err());
        assert!(validate_safe_spatial_sql("SELECT * FROM L1; DROP TABLE L1", false, vec![]).is_err());
        assert!(validate_safe_spatial_sql("SELECT load_extension('evil')", false, vec![]).is_err());
    }

    #[test]
    fn rewrites_handle_ids_to_quoted_layer_names_outside_string_literals() {
        let mapping = vec![("L1".to_string(), "parcels 2024".to_string())];
        let sql = rewrite_handle_references(
            "SELECT l1.id, 'L1' AS tag, \"L1\".score FROM L1 WHERE L1.kind <> 'L1'",
            &mapping,
        );
        assert_eq!(
            sql,
            "SELECT \"parcels 2024\".id, 'L1' AS tag, \"parcels 2024\".score FROM \"parcels 2024\" WHERE \"parcels 2024\".kind <> 'L1'"
        );
    }

    #[test]
    fn quotes_embedded_double_quotes_in_layer_names() {
        assert_eq!(quote_sql_identifier("a\"b"), "\"a\"\"b\"");
    }
}
