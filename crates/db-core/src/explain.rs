//! Visual Explain Plan engine & parsers (P0-1).

use serde::{Deserialize, Serialize};
use serde_json::Value;
use storage_core::{ConnectionProfile, DatabaseEngine, ExplainMode};

use crate::{execute_query, DbError, Result};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExplainNode {
    pub operation: String,
    pub relation: Option<String>,
    pub estimated_rows: Option<f64>,
    pub actual_rows: Option<f64>,
    pub total_cost: Option<f64>,
    pub actual_time_ms: Option<f64>,
    pub warning: Option<String>,
    pub children: Vec<ExplainNode>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExplainPlan {
    pub mode: ExplainMode,
    pub summary: String,
    pub root_nodes: Vec<ExplainNode>,
    pub warnings: Vec<String>,
    pub raw_text: String,
}

/// Parses PostgreSQL `EXPLAIN (FORMAT JSON)` output into a structured tree.
pub fn parse_postgres_explain_json(json_str: &str) -> Result<ExplainPlan> {
    let parsed: Value = serde_json::from_str(json_str)
        .map_err(|e| DbError::Query(format!("解析 PostgreSQL 执行计划 JSON 失败：{e}")))?;
    let mut warnings = Vec::new();
    let root_obj = parsed
        .as_array()
        .and_then(|a| a.first())
        .and_then(|v| v.get("Plan"))
        .ok_or_else(|| DbError::Query("PostgreSQL 执行计划缺少 Plan 节点".into()))?;

    fn walk(plan: &Value, warnings: &mut Vec<String>) -> ExplainNode {
        let op = plan
            .get("Node Type")
            .and_then(Value::as_str)
            .unwrap_or("Unknown")
            .to_string();
        let rel = plan
            .get("Relation Name")
            .and_then(Value::as_str)
            .map(String::from);
        let warning = if op == "Seq Scan" {
            let msg = format!(
                "全表扫描：{}",
                rel.as_deref().unwrap_or("未知表")
            );
            warnings.push(msg.clone());
            Some(msg)
        } else {
            None
        };
        let children = plan
            .get("Plans")
            .and_then(Value::as_array)
            .map(|arr| arr.iter().map(|c| walk(c, warnings)).collect())
            .unwrap_or_default();
        ExplainNode {
            operation: op,
            relation: rel,
            estimated_rows: plan.get("Plan Rows").and_then(Value::as_f64),
            actual_rows: plan.get("Actual Rows").and_then(Value::as_f64),
            total_cost: plan.get("Total Cost").and_then(Value::as_f64),
            actual_time_ms: plan.get("Actual Total Time").and_then(Value::as_f64),
            warning,
            children,
        }
    }

    let root = walk(root_obj, &mut warnings);
    let summary = format!(
        "根节点：{} · 预估代价 {:.2}{}",
        root.operation,
        root.total_cost.unwrap_or(0.0),
        if warnings.is_empty() {
            String::new()
        } else {
            format!(" · {} 项警告", warnings.len())
        }
    );
    Ok(ExplainPlan {
        mode: ExplainMode::StructuredTree,
        summary,
        root_nodes: vec![root],
        warnings,
        raw_text: json_str.to_string(),
    })
}

/// Parses MySQL 8+ `EXPLAIN FORMAT=JSON` output and flags `ALL` full table scans.
pub fn parse_mysql_explain_json(json_str: &str) -> Result<ExplainPlan> {
    let parsed: Value = serde_json::from_str(json_str)
        .map_err(|e| DbError::Query(format!("解析 MySQL 执行计划 JSON 失败：{e}")))?;
    let mut warnings = Vec::new();
    let mut root_nodes = Vec::new();

    fn walk_mysql(v: &Value, warnings: &mut Vec<String>, out: &mut Vec<ExplainNode>) {
        if let Some(tbl) = v.get("table") {
            let access = tbl.get("access_type").and_then(Value::as_str).unwrap_or("unknown");
            let name = tbl.get("table_name").and_then(Value::as_str).map(String::from);
            let warning = if access.eq_ignore_ascii_case("ALL") {
                let msg = format!("全表扫描 (ALL)：{}", name.as_deref().unwrap_or("未知表"));
                warnings.push(msg.clone());
                Some(msg)
            } else {
                None
            };
            out.push(ExplainNode {
                operation: format!("Table Scan ({access})"),
                relation: name,
                estimated_rows: tbl.get("rows_examined_per_scan").and_then(Value::as_f64),
                actual_rows: None,
                total_cost: tbl
                    .pointer("/cost_info/read_cost")
                    .and_then(|c| c.as_f64().or_else(|| c.as_str().and_then(|s| s.parse().ok()))),
                actual_time_ms: None,
                warning,
                children: Vec::new(),
            });
        }
        if let Some(nl) = v.get("nested_loop").and_then(Value::as_array) {
            for item in nl {
                walk_mysql(item, warnings, out);
            }
        }
        if let Some(qb) = v.get("query_block") {
            walk_mysql(qb, warnings, out);
        }
    }

    walk_mysql(&parsed, &mut warnings, &mut root_nodes);
    let summary = format!(
        "MySQL 执行计划：{} 个扫描节点{}",
        root_nodes.len(),
        if warnings.is_empty() {
            String::new()
        } else {
            format!(" · {} 项全表扫描警告", warnings.len())
        }
    );
    Ok(ExplainPlan {
        mode: ExplainMode::StructuredTree,
        summary,
        root_nodes,
        warnings,
        raw_text: json_str.to_string(),
    })
}

/// Runs `EXPLAIN` against any supported engine and returns a unified `ExplainPlan`.
pub async fn explain_query(
    profile: &ConnectionProfile,
    sql: &str,
    analyze: bool,
) -> Result<ExplainPlan> {
    let trimmed = sql.trim().trim_end_matches(';').trim();
    if trimmed.is_empty() {
        return Err(DbError::Query("SQL 语句为空".into()));
    }
    let caps = profile.engine.commercial_capabilities();
    if caps.explain_mode == ExplainMode::None {
        return Err(DbError::Unsupported(format!(
            "{} 不支持执行计划",
            profile.engine.display_name()
        )));
    }

    match profile.engine {
        DatabaseEngine::Postgres | DatabaseEngine::Kingbase | DatabaseEngine::Opengauss | DatabaseEngine::Greenplum => {
            let explain_sql = if analyze {
                format!("EXPLAIN (ANALYZE, BUFFERS, FORMAT JSON) {trimmed}")
            } else {
                format!("EXPLAIN (FORMAT JSON) {trimmed}")
            };
            let res = execute_query(profile, &explain_sql, 100).await?;
            let raw = res
                .rows
                .first()
                .and_then(|r| r.values().next())
                .map(|v| match v {
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                })
                .unwrap_or_else(|| "[]".into());
            parse_postgres_explain_json(&raw)
        }
        DatabaseEngine::Mysql | DatabaseEngine::Mariadb | DatabaseEngine::Tidb | DatabaseEngine::Oceanbase => {
            let res = execute_query(profile, &format!("EXPLAIN FORMAT=JSON {trimmed}"), 100).await?;
            let raw = res
                .rows
                .first()
                .and_then(|r| r.values().next())
                .map(|v| match v {
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                })
                .unwrap_or_else(|| "{}".into());
            parse_mysql_explain_json(&raw)
        }
        DatabaseEngine::Sqlite => {
            let res = execute_query(profile, &format!("EXPLAIN QUERY PLAN {trimmed}"), 200).await?;
            let mut warnings = Vec::new();
            let mut nodes = Vec::new();
            let mut lines = Vec::new();
            for row in &res.rows {
                let detail = row
                    .get("detail")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let warn = if detail.starts_with("SCAN ") {
                    warnings.push(detail.clone());
                    Some(detail.clone())
                } else {
                    None
                };
                lines.push(detail.clone());
                nodes.push(ExplainNode {
                    operation: detail,
                    relation: None,
                    estimated_rows: None,
                    actual_rows: None,
                    total_cost: None,
                    actual_time_ms: None,
                    warning: warn,
                    children: Vec::new(),
                });
            }
            Ok(ExplainPlan {
                mode: ExplainMode::TextOnly,
                summary: format!("SQLite 执行计划：{} 步", nodes.len()),
                root_nodes: nodes,
                warnings,
                raw_text: lines.join("\n"),
            })
        }
        DatabaseEngine::Clickhouse => {
            let res = execute_query(profile, &format!("EXPLAIN PLAN actions=1 {trimmed}"), 500).await?;
            let text = res
                .rows
                .iter()
                .filter_map(|r| r.values().next().and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("\n");
            Ok(ExplainPlan {
                mode: ExplainMode::TextOnly,
                summary: "ClickHouse 执行计划（文本视图）".into(),
                root_nodes: Vec::new(),
                warnings: Vec::new(),
                raw_text: text,
            })
        }
        DatabaseEngine::Doris | DatabaseEngine::Starrocks | DatabaseEngine::Tdengine => {
            let res = execute_query(profile, &format!("EXPLAIN {trimmed}"), 500).await?;
            let text = res
                .rows
                .iter()
                .filter_map(|r| r.values().next().and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("\n");
            Ok(ExplainPlan {
                mode: ExplainMode::TextOnly,
                summary: format!("{} 执行计划（文本视图）", profile.engine.display_name()),
                root_nodes: Vec::new(),
                warnings: Vec::new(),
                raw_text: text,
            })
        }
        DatabaseEngine::Trino => {
            let res = execute_query(profile, &format!("EXPLAIN (FORMAT JSON) {trimmed}"), 100).await?;
            let text = res
                .rows
                .first()
                .and_then(|r| r.values().next())
                .map(|v| match v {
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                })
                .unwrap_or_default();
            Ok(ExplainPlan {
                mode: ExplainMode::StructuredTree,
                summary: "Trino 执行计划（JSON）".into(),
                root_nodes: Vec::new(),
                warnings: Vec::new(),
                raw_text: text,
            })
        }
        DatabaseEngine::Dm8 => {
            let res = execute_query(profile, &format!("EXPLAIN {trimmed}"), 500).await?;
            let mut lines = Vec::new();
            let mut warnings = Vec::new();
            for r in &res.rows {
                if let Some(line) = r.values().next().and_then(Value::as_str) {
                    if line.contains("CSCN") {
                        warnings.push(format!("全表扫描 (CSCN)：{}", line.trim()));
                    }
                    lines.push(line.to_string());
                }
            }
            let summary = if warnings.is_empty() {
                format!("达梦 DM8 执行计划（{} 行）", lines.len())
            } else {
                format!("达梦 DM8 执行计划（{} 行 · {} 项全表扫描警告）", lines.len(), warnings.len())
            };
            Ok(ExplainPlan {
                mode: ExplainMode::TextOnly,
                summary,
                root_nodes: Vec::new(),
                warnings,
                raw_text: lines.join("\n"),
            })
        }
        DatabaseEngine::Oracle => {
            execute_query(profile, &format!("EXPLAIN PLAN FOR {trimmed}"), 1).await?;
            let res = execute_query(
                profile,
                "SELECT PLAN_TABLE_OUTPUT FROM TABLE(DBMS_XPLAN.DISPLAY())",
                500,
            )
            .await?;
            let text = res
                .rows
                .iter()
                .filter_map(|r| r.values().next().and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("\n");
            let mut warnings = Vec::new();
            if text.contains("TABLE ACCESS FULL") {
                warnings.push("检测到全表扫描 (TABLE ACCESS FULL)".into());
            }
            Ok(ExplainPlan {
                mode: ExplainMode::TextOnly,
                summary: "Oracle 执行计划 (DBMS_XPLAN)".into(),
                root_nodes: Vec::new(),
                warnings,
                raw_text: text,
            })
        }
        DatabaseEngine::Sqlserver => {
            let batch = format!("SET SHOWPLAN_TEXT ON;\nGO\n{trimmed};\nGO\nSET SHOWPLAN_TEXT OFF;");
            let res = execute_query(profile, &format!("SET SHOWPLAN_TEXT ON; {trimmed}"), 500)
                .await
                .unwrap_or(crate::QueryResult {
                    vector_columns: Vec::new(),
                    columns: Vec::new(),
                    rows: Vec::new(),
                    row_count: 0,
                    duration_ms: 0,
                    command: batch,
                    preview: None,
                    graph: None,
                });
            let text = res
                .rows
                .iter()
                .filter_map(|r| r.values().next().and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("\n");
            let mut warnings = Vec::new();
            if text.contains("Table Scan") {
                warnings.push("检测到全表扫描 (Table Scan)".into());
            }
            Ok(ExplainPlan {
                mode: ExplainMode::TextOnly,
                summary: "SQL Server 执行计划 (SHOWPLAN_TEXT)".into(),
                root_nodes: Vec::new(),
                warnings,
                raw_text: if text.is_empty() {
                    "请使用 SSMS 或开启单独 SHOWPLAN 会话查看完整 XML 计划。".into()
                } else {
                    text
                },
            })
        }
        DatabaseEngine::Elasticsearch => {
            let host = profile.host.as_deref().unwrap_or("127.0.0.1");
            let port = profile.port.unwrap_or(9200);
            let scheme = if profile.ssl { "https" } else { "http" };
            let client = reqwest::Client::builder()
                .danger_accept_invalid_certs(profile.trust_server_certificate.unwrap_or(false))
                .build()
                .map_err(|e| DbError::Connection(e.to_string()))?;
            let (url, body) = if trimmed.starts_with('{') {
                let mut v: Value = serde_json::from_str(trimmed)
                    .map_err(|e| DbError::Query(format!("Query DSL JSON 无效：{e}")))?;
                let idx = v
                    .as_object_mut()
                    .and_then(|o| o.remove("index"))
                    .and_then(|x| x.as_str().map(String::from))
                    .unwrap_or_else(|| "_all".into());
                if let Some(obj) = v.as_object_mut() {
                    obj.insert("profile".into(), Value::Bool(true));
                }
                (format!("{scheme}://{host}:{port}/{idx}/_search"), v)
            } else {
                let clean = trimmed.replace("\"indices\".", "").replace("indices.", "");
                (
                    format!("{scheme}://{host}:{port}/_sql/translate"),
                    serde_json::json!({ "query": clean }),
                )
            };
            let mut req = client.post(&url).json(&body);
            if let Some(u) = profile.user.as_deref().filter(|s| !s.is_empty()) {
                req = req.basic_auth(u, profile.password.as_deref());
            }
            let resp = req.send().await.map_err(|e| DbError::Connection(e.to_string()))?;
            let raw = resp.text().await.unwrap_or_default();
            Ok(ExplainPlan {
                mode: ExplainMode::DocumentProfile,
                summary: "Elasticsearch 执行计划 / Profile".into(),
                root_nodes: Vec::new(),
                warnings: Vec::new(),
                raw_text: raw,
            })
        }
        DatabaseEngine::Mongodb => {
            // Expect either a JSON command (e.g. {"find": "coll", "filter": {}})
            // or a collection name fallback.
            let inner: Value = if trimmed.starts_with('{') {
                serde_json::from_str(trimmed)
                    .map_err(|e| DbError::Query(format!("MongoDB 命令 JSON 无效：{e}")))?
            } else {
                serde_json::json!({ "find": trimmed, "filter": {} })
            };
            let explain_cmd = serde_json::json!({
                "explain": inner,
                "verbosity": "executionStats",
            })
            .to_string();
            let res = crate::mongodb::run_command(profile, &explain_cmd, 1).await?;
            let raw = res
                .rows
                .first()
                .map(|r| Value::Object(r.clone()).to_string())
                .unwrap_or_else(|| "{}".into());
            let mut warnings = Vec::new();
            if raw.contains("\"COLLSCAN\"") {
                warnings.push("检测到全集合扫描 (COLLSCAN)".into());
            }
            Ok(ExplainPlan {
                mode: ExplainMode::DocumentProfile,
                summary: if warnings.is_empty() {
                    "MongoDB 执行剖析 (executionStats)".into()
                } else {
                    "MongoDB 执行剖析 (检测到 COLLSCAN)".into()
                },
                root_nodes: Vec::new(),
                warnings,
                raw_text: raw,
            })
        }
        DatabaseEngine::Redis => Err(DbError::Unsupported(
            "Redis 不支持执行计划 (EXPLAIN)".into(),
        )),
        DatabaseEngine::Duckdb => {
            #[cfg(feature = "duckdb-bundled")]
            {
                let explain_sql = format!("EXPLAIN {sql}");
                let path = profile.path.clone().unwrap_or_else(|| ":memory:".into());
                let res = tokio::task::spawn_blocking(move || crate::duckdb::execute_query(&path, &explain_sql, 500))
                    .await
                    .map_err(|e| DbError::Query(e.to_string()))??;
                let raw_text = res
                    .rows
                    .iter()
                    .map(|r| {
                        r.values()
                            .filter_map(serde_json::Value::as_str)
                            .collect::<Vec<_>>()
                            .join(" | ")
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                Ok(ExplainPlan {
                    mode: ExplainMode::TextOnly,
                    summary: "DuckDB 文本执行计划".into(),
                    root_nodes: Vec::new(),
                    warnings: Vec::new(),
                    raw_text,
                })
            }
            #[cfg(not(feature = "duckdb-bundled"))]
            {
                Err(DbError::Unsupported(
                    "Embedded DuckDB driver is disabled in this build (duckdb-bundled feature off).".into(),
                ))
            }
        }
        other => Err(DbError::Unsupported(format!(
            "{} 执行计划暂未接入",
            other.display_name()
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_pg_and_mysql_explain_json_with_warnings() {
        let pg_json = r#"[{"Plan":{"Node Type":"Seq Scan","Relation Name":"roads","Plan Rows":1000,"Total Cost":42.5}}]"#;
        let pg = parse_postgres_explain_json(pg_json).unwrap();
        assert_eq!(pg.mode, ExplainMode::StructuredTree);
        assert_eq!(pg.root_nodes[0].operation, "Seq Scan");
        assert_eq!(pg.warnings.len(), 1);

        let my_json = r#"{"query_block":{"table":{"table_name":"orders","access_type":"ALL","rows_examined_per_scan":500}}}"#;
        let my = parse_mysql_explain_json(my_json).unwrap();
        assert_eq!(my.root_nodes.len(), 1);
        assert_eq!(my.warnings.len(), 1);
    }

    #[tokio::test]
    async fn rejects_explain_for_redis() {
        let mut p = ConnectionProfile::new_sqlite("redis", ":memory:");
        p.engine = DatabaseEngine::Redis;
        let err = explain_query(&p, "GET k", false).await.expect_err("redis explain must fail");
        assert!(matches!(err, DbError::Unsupported(_)));
    }
}
