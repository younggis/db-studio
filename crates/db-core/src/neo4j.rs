//! Neo4j HTTP Transactional Cypher API driver (no native driver / C dependency).
//!
//! Supports Basic auth, database selection, catalog discovery (labels,
//! relationship types, property keys, indexes and constraints), tabular rows
//! and normalized graph results (with row fallback when `graph` is absent).

use std::time::Instant;

use serde_json::{json, Map, Value};
use storage_core::ConnectionProfile;

use crate::graph::{normalize_graph, QueryResultGraph, GRAPH_RUST_NODE_LIMIT};
use crate::{rest, ColumnInfo, ConnectionTestResult, DbError, QueryPreviewMeta, QueryResult, Result, TableInfo};

const MAX_ROWS: usize = 1_000;

fn error(message: impl Into<String>) -> DbError {
    DbError::Query(message.into())
}

pub fn database_name(p: &ConnectionProfile) -> String {
    let name = p.database.as_deref().unwrap_or("neo4j").trim();
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
        "neo4j".to_owned()
    } else {
        name.to_owned()
    }
}

fn quote_label(label: &str) -> String {
    format!("`{}`", label.replace('`', "``"))
}

async fn cypher(p: &ConnectionProfile, statements: Vec<Value>) -> Result<Vec<Value>> {
    let db = database_name(p);
    let body = json!({
        "statements": statements.into_iter().map(|s| json!({
            "statement": s,
            "parameters": {},
            "resultDataContents": ["row", "graph"]
        })).collect::<Vec<_>>()
    });
    let mut request = rest::request(p, &["db", &db, "tx", "commit"], Some(&body))?;
    if let Some(user) = p.user.as_deref() {
        request = request.basic_auth(user, p.password.as_deref().or(Some("")));
    } else if let Some(token) = p.password.as_deref() {
        request = request.basic_auth(token, Some(""));
    }
    let response = rest::send(request).await?;
    if let Some(errors) = response.get("errors").and_then(Value::as_array) {
        if !errors.is_empty() {
            let message = errors.iter()
                .filter_map(|e| e.get("message").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("；");
            return Err(error(if message.is_empty() { "Neo4j Cypher 执行失败".into() } else { message }));
        }
    }
    Ok(response.get("results").and_then(Value::as_array).cloned().unwrap_or_default())
}

fn column_values(result: &Value, key: &str) -> Vec<String> {
    result.get("data").and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|row| row.get(key).and_then(Value::as_array))
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

pub async fn test_connection(p: &ConnectionProfile) -> Result<ConnectionTestResult> {
    let started = Instant::now();
    let results = cypher(p, vec![json!("RETURN 1 AS ok")]).await?;
    if results.is_empty() {
        return Err(error("Neo4j 未返回结果"));
    }
    Ok(ConnectionTestResult {
        ok: true,
        engine: p.engine,
        version: "Neo4j HTTP Cypher".into(),
        latency_ms: started.elapsed().as_millis() as u64,
        message: "Transactional Cypher API connected".into(),
    })
}

pub async fn list_schemas(p: &ConnectionProfile) -> Result<Vec<String>> {
    Ok(vec![database_name(p)])
}

fn collect_strings(results: &[Value], prefix: &str) -> Vec<String> {
    let mut out = Vec::new();
    for result in results {
        for value in column_values(result, "row").into_iter().chain(column_values(result, "graph")) {
            let text = value.strip_prefix(prefix).unwrap_or(&value);
            if !text.is_empty() && !out.iter().any(|existing| existing == text) {
                out.push(text.to_owned());
            }
        }
    }
    out.sort();
    out
}

/// Fetches labels / relationship types / property keys / indexes / constraints.
pub async fn catalog(p: &ConnectionProfile) -> Result<Neo4jCatalog> {
    let statements = vec![
        json!("CALL db.labels() YIELD label RETURN label ORDER BY label"),
        json!("CALL db.relationshipTypes() YIELD relationshipType RETURN relationshipType ORDER BY relationshipType"),
        json!("CALL db.propertyKeys() YIELD propertyKey RETURN propertyKey ORDER BY propertyKey"),
        json!("SHOW INDEXES YIELD name RETURN name ORDER BY name"),
        json!("SHOW CONSTRAINTS YIELD name RETURN name ORDER BY name"),
    ];
    let results = cypher(p, statements).await?;
    if results.len() < 5 {
        return Err(error("Neo4j 目录查询返回不完整"));
    }
    Ok(Neo4jCatalog {
        labels: collect_strings(&results[0..1], ""),
        relationship_types: collect_strings(&results[1..2], ""),
        property_keys: collect_strings(&results[2..3], ""),
        indexes: collect_strings(&results[3..4], ""),
        constraints: collect_strings(&results[4..5], ""),
    })
}

#[derive(Debug, Clone, Default)]
pub struct Neo4jCatalog {
    pub labels: Vec<String>,
    pub relationship_types: Vec<String>,
    pub property_keys: Vec<String>,
    pub indexes: Vec<String>,
    pub constraints: Vec<String>,
}

pub async fn list_tables(p: &ConnectionProfile, schema: &str, limit: usize) -> Result<Vec<TableInfo>> {
    let cat = catalog(p).await?;
    let mut out = Vec::new();
    let groups: [(&str, &[String]); 5] = [
        ("label", &cat.labels),
        ("relationship", &cat.relationship_types),
        ("property", &cat.property_keys),
        ("index", &cat.indexes),
        ("constraint", &cat.constraints),
    ];
    'outer: for (kind, names) in groups {
        for name in names {
            if out.len() >= limit {
                break 'outer;
            }
            out.push(TableInfo {
                schema: if schema.trim().is_empty() { database_name(p) } else { schema.to_owned() },
                name: name.clone(),
                table_type: kind.to_owned(),
                estimated_rows: None,
                geometry_columns: vec![],
                distribution: None,
                time_series_kind: None,
                stable_name: None,
            });
        }
    }
    Ok(out)
}

pub async fn list_columns(p: &ConnectionProfile, label: &str) -> Result<Vec<ColumnInfo>> {
    let statement = format!("MATCH (n:{}) RETURN DISTINCT keys(n) AS properties LIMIT 100", quote_label(label));
    let results = cypher(p, vec![Value::String(statement)]).await?;
    let mut keys = Vec::new();
    for result in &results {
        for row in result.get("data").and_then(Value::as_array).into_iter().flatten() {
            if let Some(first) = row.get("row").and_then(Value::as_array).and_then(|r| r.first()) {
                if let Some(arr) = first.as_array() {
                    for key in arr.iter().filter_map(Value::as_str) {
                        if !keys.iter().any(|existing: &String| existing == key) {
                            keys.push(key.to_owned());
                        }
                    }
                }
            }
        }
    }
    Ok(keys.into_iter()
        .map(|name| ColumnInfo { name, data_type: "ANY".into(), nullable: true, primary_key: false, default_value: None })
        .collect())
}

fn string_id(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn parse_graph_obj(value: &Value, nodes: &mut Vec<Value>, edges: &mut Vec<Value>) {
    match value {
        Value::Array(arr) => {
            for item in arr {
                parse_graph_obj(item, nodes, edges);
            }
        }
        Value::Object(obj) => {
            if let Some(labels) = obj.get("labels").and_then(Value::as_array) {
                let _ = labels;
                if obj.contains_key("properties") {
                    nodes.push(Value::Object(obj.clone()));
                    return;
                }
            }
            if obj.contains_key("start") && obj.contains_key("end") && obj.contains_key("type") {
                edges.push(Value::Object(obj.clone()));
                return;
            }
            for v in obj.values() {
                parse_graph_obj(v, nodes, edges);
            }
        }
        _ => {}
    }
}

/// Extracts graph results from the transactional API's `graph` section, or
/// falls back to node/relationship maps inside `row` values.
pub fn extract_graph(results: &[Value]) -> Option<QueryResultGraph> {
    let mut raw_nodes = Vec::new();
    let mut raw_edges = Vec::new();
    for result in results {
        for item in result.get("data").and_then(Value::as_array).into_iter().flatten() {
            if let Some(graph) = item.get("graph") {
                if let Some(nodes) = graph.get("nodes").and_then(Value::as_array) {
                    for node in nodes {
                        if let Some(obj) = node.as_object() {
                            let mut normalized = obj.clone();
                            normalized.insert("id".into(), json!(string_id(obj.get("id"))
                                .or_else(|| string_id(obj.get("elementId"))).unwrap_or_default()));
                            raw_nodes.push(Value::Object(normalized));
                        }
                    }
                }
                if let Some(rels) = graph.get("relationships").and_then(Value::as_array) {
                    for rel in rels {
                        if let Some(obj) = rel.as_object() {
                            let mut normalized = obj.clone();
                            normalized.insert("id".into(), json!(string_id(obj.get("id"))
                                .or_else(|| string_id(obj.get("elementId"))).unwrap_or_default()));
                            normalized.insert("source".into(), json!(string_id(obj.get("startNode"))
                                .or_else(|| string_id(obj.get("startNodeId"))).unwrap_or_default()));
                            normalized.insert("target".into(), json!(string_id(obj.get("endNode"))
                                .or_else(|| string_id(obj.get("endNodeId"))).unwrap_or_default()));
                            if let Some(kind) = obj.get("type").and_then(Value::as_str) {
                                normalized.insert("type".into(), json!(kind));
                            }
                            raw_edges.push(Value::Object(normalized));
                        }
                    }
                }
            } else if let Some(row) = item.get("row") {
                parse_graph_obj(row, &mut raw_nodes, &mut raw_edges);
            }
        }
    }
    if raw_nodes.is_empty() && raw_edges.is_empty() {
        return None;
    }
    normalize_graph(&json!({ "nodes": raw_nodes, "edges": raw_edges }), GRAPH_RUST_NODE_LIMIT)
}

/// Executes a Cypher statement and returns tabular rows plus optional graph.
pub async fn execute_query_full(p: &ConnectionProfile, query: &str) -> Result<QueryResult> {
    let started = Instant::now();
    let statement = query.trim();
    if statement.is_empty() {
        return Err(error("请输入 Cypher 查询语句"));
    }
    let results = cypher(p, vec![Value::String(statement.to_owned())]).await?;
    let first = results.first();
    let columns: Vec<String> = first
        .and_then(|r| r.get("columns"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    let mut rows = Vec::new();
    let mut bytes = 0usize;
    let mut omitted_rows = 0usize;
    for result in &results {
        for item in result.get("data").and_then(Value::as_array).into_iter().flatten() {
            let values = item.get("row").and_then(Value::as_array).cloned().unwrap_or_default();
            if rows.len() >= MAX_ROWS {
                omitted_rows += 1;
                continue;
            }
            let row_bytes = serde_json::to_vec(&values).map_err(|e| error(e.to_string()))?.len();
            if bytes + row_bytes > 16 * 1024 * 1024 {
                omitted_rows += 1;
                continue;
            }
            bytes += row_bytes;
            let mut row = Map::new();
            for (col, val) in columns.iter().zip(values) {
                row.insert(col.clone(), val);
            }
            rows.push(row);
        }
    }
    let row_count = rows.len() + omitted_rows;
    Ok(QueryResult {
        vector_columns: Vec::new(),
        columns,
        rows,
        row_count,
        duration_ms: started.elapsed().as_millis() as u64,
        command: "CYPHER".into(),
        preview: (omitted_rows > 0).then_some(QueryPreviewMeta {
            has_more: true,
            omitted_rows,
            omitted_cells: 0,
            total_bytes: bytes,
        }),
        graph: extract_graph(&results),
    })
}

pub fn neighbor_query(node_id: &str) -> String {
    let escaped = node_id.replace('\\', "\\\\").replace('\'', "\\'");
    format!("MATCH (n)-[r]-(m) WHERE elementId(n) = '{escaped}' OR toString(id(n)) = '{escaped}' RETURN n, r, m LIMIT 50")
}

pub fn label_draft(label: &str) -> String {
    format!("MATCH (n:{}) RETURN n LIMIT 25", quote_label(label))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

    async fn mock_cypher(responses: Vec<&'static str>) -> (ConnectionProfile, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut p = ConnectionProfile::new_sqlite("mock", ":memory:");
        p.engine = storage_core::DatabaseEngine::Neo4j;
        p.host = Some("127.0.0.1".into());
        p.port = Some(listener.local_addr().unwrap().port());
        p.user = Some("neo4j".into());
        p.password = Some("secret".into());
        p.database = Some("graphdb".into());
        let server = tokio::spawn(async move {
            for response in responses {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut reader = BufReader::new(&mut stream);
                let mut head = String::new();
                while !head.ends_with("\r\n\r\n") {
                    assert!(reader.read_line(&mut head).await.unwrap() > 0);
                }
                let head_lower = head.to_ascii_lowercase();
                assert!(head_lower.starts_with("post /db/graphdb/tx/commit "));
                assert!(head_lower.contains(&"authorization: basic bmVvNGo6c2VjcmV0\r\n".to_ascii_lowercase()), "headers: {head_lower}");
                let length: usize = head_lower
                    .lines()
                    .find_map(|s| s.strip_prefix("content-length: "))
                    .unwrap()
                    .parse()
                    .unwrap();
                let mut body = vec![0; length];
                reader.read_exact(&mut body).await.unwrap();
                assert!(!String::from_utf8(body).unwrap().contains("secret"));
                stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}", response.len()).as_bytes()).await.unwrap();
            }
        });
        (p, server)
    }

    #[tokio::test]
    async fn mock_cypher_catalog_and_graph_payload() {
        let catalog_json = r#"{"results":[
            {"columns":["label"],"data":[{"row":["City"]}]},
            {"columns":["relationshipType"],"data":[{"row":["ROUTE"]}]},
            {"columns":["propertyKey"],"data":[{"row":["lat"]},{"row":["lon"]}]},
            {"columns":["name"],"data":[{"row":["idx_city"]}]},
            {"columns":["name"],"data":[{"row":["uniq_city"]}]}
        ],"errors":[]}"#;
        let graph = r#"{"results":[{"columns":["n","r","m"],"data":[{"row":[],"graph":{
            "nodes":[{"id":1,"labels":["City"],"properties":{"name":"SH","lat":31.2,"lon":121.5}},
                     {"id":2,"labels":["City"],"properties":{"name":"BJ","lat":39.9,"lon":116.4}}],
            "relationships":[{"id":10,"type":"ROUTE","startNode":1,"endNode":2,"properties":{}}]
        }}]}],"errors":[]}"#;
        let (p, server) = mock_cypher(vec![
            r#"{"results":[{"columns":["ok"],"data":[{"row":[1]}]}],"errors":[]}"#,
            catalog_json,
            catalog_json,
            graph,
        ]).await;
        assert!(crate::test_connection(&p).await.unwrap().ok);
        let cat = catalog(&p).await.unwrap();
        assert_eq!(cat.labels, vec!["City"]);
        assert_eq!(cat.relationship_types, vec!["ROUTE"]);
        assert_eq!(cat.indexes, vec!["idx_city"]);
        let tables = crate::list_tables(&p, "neo4j", 10).await.unwrap();
        assert_eq!(tables[0].table_type, "label");
        let res = execute_query_full(&p, "MATCH (n)-[r]->(m) RETURN n,r,m").await.unwrap();
        let graph = res.graph.unwrap();
        assert_eq!(graph.nodes.len(), 2);
        assert_eq!(graph.edges[0].source, "1");
        assert_eq!(graph.edges[0].target, "2");
        let (points, lines) = crate::graph::graph_spatial_lines(&graph);
        assert_eq!(points.len(), 2);
        assert_eq!(lines.len(), 1);
        server.await.unwrap();
    }

    #[test]
    fn row_fallback_extracts_graph_and_deduplicates_ids() {
        let results = vec![json!({"columns": ["n"], "data": [
            {"row": [{"elementId": "4:a", "labels": ["Person"], "properties": {"lat": 30, "lon": 120}}]},
            {"row": [{"elementId": "4:b", "labels": ["Person"], "properties": {"lat": 31, "lon": 121}}]},
            {"row": [{"type": "KNOWS", "start": "4:a", "end": "4:b", "properties": {}}]}
        ]})];
        let graph = extract_graph(&results).unwrap();
        assert_eq!(graph.nodes.len(), 2);
        assert_eq!(graph.edges.len(), 1);
        assert_eq!(graph.edges[0].source, "4:a");
    }

    #[test]
    fn builds_safe_cypher_drafts() {
        assert_eq!(label_draft("City"), "MATCH (n:`City`) RETURN n LIMIT 25");
        assert!(neighbor_query("4:abc").contains("elementId(n) = '4:abc'"));
        assert_eq!(database_name(&ConnectionProfile::new_sqlite("x", ":memory:")), "neo4j");
    }
}
