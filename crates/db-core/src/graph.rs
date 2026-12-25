//! Shared graph normalization and spatial projection for Neo4j results.
//! Mirrors `packages/shared/src/graph.ts`; IDs are strings, dangling edges are
//! dropped, and node count is bounded so the UI can render without stalling.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

pub const GRAPH_WEB_NODE_LIMIT: usize = 200;
pub const GRAPH_RUST_NODE_LIMIT: usize = 500;

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct GraphNode {
    pub id: String,
    #[serde(default)]
    pub labels: Vec<String>,
    #[serde(default)]
    pub properties: Map<String, Value>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct GraphEdge {
    pub id: String,
    pub source: String,
    pub target: String,
    #[serde(rename = "type", default)]
    pub kind: String,
    #[serde(default)]
    pub properties: Map<String, Value>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct QueryResultGraph {
    pub nodes: Vec<GraphNode>,
    pub edges: Vec<GraphEdge>,
    #[serde(default)]
    pub truncated: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GraphSpatialPoint {
    pub id: String,
    pub lon: f64,
    pub lat: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GraphSpatialLine {
    pub id: String,
    pub source: String,
    pub target: String,
    pub kind: String,
    pub from: (f64, f64),
    pub to: (f64, f64),
}

fn string_id(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::String(s) => {
            let trimmed = s.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_owned())
        }
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn as_object(value: Option<&Value>) -> Option<&Map<String, Value>> {
    value.and_then(Value::as_object)
}

fn field<'a>(obj: &'a Map<String, Value>, names: &[&str]) -> Option<&'a Value> {
    names.iter().find_map(|name| obj.get(*name).filter(|v| !v.is_null()))
}

/// Normalizes raw graph nodes/edges into bounded string-ID graph data.
pub fn normalize_graph(value: &Value, limit: usize) -> Option<QueryResultGraph> {
    let obj = as_object(Some(value))?;
    let raw_nodes = obj.get("nodes").and_then(Value::as_array);
    let raw_edges = obj.get("edges").and_then(Value::as_array);
    if raw_nodes.is_none() && raw_edges.is_none() {
        return None;
    }
    let cap = limit.max(1);
    let mut nodes = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut truncated = false;
    for item in raw_nodes.into_iter().flatten() {
        let Some(rec) = as_object(Some(item)) else { continue };
        let Some(id) = string_id(field(rec, &["id", "elementId", "nodeId"])) else { continue };
        if !seen.insert(id.clone()) {
            continue;
        }
        if nodes.len() >= cap {
            truncated = true;
            seen.remove(&id);
            continue;
        }
        let labels = match rec.get("labels").and_then(Value::as_array) {
            Some(arr) => arr.iter().filter_map(Value::as_str).map(str::to_owned).collect(),
            None => rec.get("label").and_then(Value::as_str).map(|s| vec![s.to_owned()]).unwrap_or_default(),
        };
        let properties = as_object(field(rec, &["properties"]))
            .filter(|_| rec.contains_key("properties"))
            .unwrap_or(rec)
            .clone();
        nodes.push(GraphNode { id, labels, properties });
    }
    let mut edges = Vec::new();
    let mut edge_ids = std::collections::HashSet::new();
    for item in raw_edges.into_iter().flatten() {
        let Some(rec) = as_object(Some(item)) else { continue };
        let Some(source) = string_id(field(rec, &["source", "start", "startNode", "startNodeId"])) else { continue };
        let Some(target) = string_id(field(rec, &["target", "end", "endNode", "endNodeId"])) else { continue };
        if !seen.contains(&source) || !seen.contains(&target) {
            continue;
        }
        let kind = rec.get("type").and_then(Value::as_str).unwrap_or("").to_owned();
        let id = string_id(field(rec, &["id", "relationshipId", "elementId"]))
            .unwrap_or_else(|| format!("{source}->{target}:{kind}:{}", edges.len()));
        if !edge_ids.insert(id.clone()) {
            continue;
        }
        let properties = as_object(field(rec, &["properties"]))
            .filter(|_| rec.contains_key("properties"))
            .unwrap_or(rec)
            .clone();
        edges.push(GraphEdge { id, source, target, kind, properties });
    }
    Some(QueryResultGraph { nodes, edges, truncated })
}

fn coordinate(value: Option<&Value>) -> Option<f64> {
    let num = match value? {
        Value::Number(n) => n.as_f64()?,
        Value::String(s) => s.trim().parse::<f64>().ok()?,
        _ => return None,
    };
    num.is_finite().then_some(num)
}

fn wkt_point(text: &str) -> Option<(f64, f64)> {
    let trimmed = text.trim();
    let rest = trimmed.strip_prefix("SRID=4326;").unwrap_or(trimmed).trim();
    let inner = rest
        .strip_prefix("POINT(")
        .or_else(|| rest.strip_prefix("POINT ("))
        .and_then(|s| s.strip_suffix(')'))?;
    let mut parts = inner.split_whitespace();
    let lon = parts.next()?.parse::<f64>().ok()?;
    let lat = parts.next()?.parse::<f64>().ok()?;
    valid_point(lon, lat)
}

fn valid_point(lon: f64, lat: f64) -> Option<(f64, f64)> {
    (lon.abs() <= 180.0 && lat.abs() <= 90.0).then_some((lon, lat))
}

fn object_point(obj: &Map<String, Value>) -> Option<(f64, f64)> {
    if let Some(coords) = obj.get("coordinates").and_then(Value::as_array) {
        if coords.len() >= 2 {
            return valid_point(coordinate(coords.first())?, coordinate(coords.get(1))?);
        }
    }
    valid_point(
        coordinate(field(obj, &["lon", "lng", "longitude"]))?,
        coordinate(field(obj, &["lat", "latitude"]))?,
    )
}

fn node_coordinates(properties: &Map<String, Value>) -> Option<(f64, f64)> {
    if let Some((lon, lat)) = valid_point(
        coordinate(field(properties, &["lon", "lng", "longitude"]))?,
        coordinate(field(properties, &["lat", "latitude"]))?,
    ) {
        return Some((lon, lat));
    }
    for name in ["location", "geo", "geometry", "wkt", "geom"] {
        let Some(value) = properties.get(name) else { continue };
        if let Some(obj) = value.as_object() {
            if let Some(point) = object_point(obj) {
                return Some(point);
            }
        } else if let Some(text) = value.as_str() {
            if let Some(point) = wkt_point(text) {
                return Some(point);
            }
        }
    }
    None
}

/// Extracts WGS84 points and directed lines for the spatial preview tab.
pub fn graph_spatial_lines(graph: &QueryResultGraph) -> (Vec<GraphSpatialPoint>, Vec<GraphSpatialLine>) {
    let mut coords = std::collections::HashMap::new();
    let mut points = Vec::new();
    for node in &graph.nodes {
        if let Some((lon, lat)) = node_coordinates(&node.properties) {
            coords.insert(node.id.clone(), (lon, lat));
            points.push(GraphSpatialPoint { id: node.id.clone(), lon, lat });
        }
    }
    let mut lines = Vec::new();
    for edge in &graph.edges {
        if let (Some(&from), Some(&to)) = (coords.get(&edge.source), coords.get(&edge.target)) {
            lines.push(GraphSpatialLine {
                id: edge.id.clone(),
                source: edge.source.clone(),
                target: edge.target.clone(),
                kind: edge.kind.clone(),
                from,
                to,
            });
        }
    }
    (points, lines)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn deduplicates_and_drops_dangling_edges() {
        let raw = json!({
            "nodes": [
                {"id": 1, "labels": ["City"], "properties": {"lat": 31.2, "lon": 121.5}},
                {"id": "1", "labels": ["City"], "properties": {"lat": 31.2, "lon": 121.5}},
                {"id": 2, "labels": ["City"], "properties": {"lat": 39.9, "lon": 116.4}}
            ],
            "edges": [
                {"id": "e1", "source": 1, "target": 2, "type": "ROUTE"},
                {"id": "e1", "source": "1", "target": "2", "type": "ROUTE"},
                {"id": "bad", "source": "1", "target": "999", "type": "ROUTE"}
            ]
        });
        let graph = normalize_graph(&raw, GRAPH_WEB_NODE_LIMIT).unwrap();
        assert_eq!(graph.nodes.len(), 2);
        assert_eq!(graph.edges.len(), 1);
        assert!(!graph.truncated);
        let (points, lines) = graph_spatial_lines(&graph);
        assert_eq!(points.len(), 2);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].from, (121.5, 31.2));
    }

    #[test]
    fn truncates_above_cap_and_ignores_invalid_coordinates() {
        let nodes: Vec<_> = (0..GRAPH_RUST_NODE_LIMIT + 3)
            .map(|i| json!({"id": i.to_string(), "properties": {"lat": 999, "lon": 999}}))
            .collect();
        let graph = normalize_graph(&json!({"nodes": nodes}), GRAPH_RUST_NODE_LIMIT).unwrap();
        assert_eq!(graph.nodes.len(), GRAPH_RUST_NODE_LIMIT);
        assert!(graph.truncated);
        assert!(graph_spatial_lines(&graph).0.is_empty());
        assert!(normalize_graph(&json!({"columns": [], "rows": []}), 10).is_none());
    }
}
