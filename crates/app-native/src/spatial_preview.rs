//! Spatial preview sampling / vertex-budgeting mirrors legacy
//! `spatial-preview-sampling.ts` (E05/E14).

use serde_json::{Map, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpatialGeometryClass {
    Point,
    MultiPoint,
    Line,
    Polygon,
    Mixed,
}

impl SpatialGeometryClass {
    pub fn label(self) -> &'static str {
        match self {
            Self::Point => "点",
            Self::MultiPoint => "多点",
            Self::Line => "线",
            Self::Polygon => "面",
            Self::Mixed => "混合",
        }
    }
}

#[allow(dead_code)]
pub const SPATIAL_PREVIEW_VERTEX_BUDGET: usize = 200_000;
#[allow(dead_code)]
pub const MAX_VERTICES_PER_FEATURE: usize = 16_000;

pub fn classify_spatial_geometry_type(ty: &str) -> SpatialGeometryClass {
    let normalized: String = ty
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '_' && *c != '-')
        .collect::<String>()
        .to_ascii_lowercase();
    match normalized.as_str() {
        "point" => SpatialGeometryClass::Point,
        "multipoint" => SpatialGeometryClass::MultiPoint,
        "linestring" | "multilinestring" => SpatialGeometryClass::Line,
        "polygon" | "multipolygon" => SpatialGeometryClass::Polygon,
        _ => SpatialGeometryClass::Mixed,
    }
}

pub fn spatial_preview_feature_limit(class: SpatialGeometryClass) -> usize {
    match class {
        SpatialGeometryClass::Point => 100_000,
        SpatialGeometryClass::MultiPoint => 100_000,
        SpatialGeometryClass::Line => 100_000,
        SpatialGeometryClass::Polygon => 100_000,
        SpatialGeometryClass::Mixed => 100_000,
    }
}

/// Evenly spaced row indices preserve coverage across the complete result set.
pub fn sample_spatial_preview_row_indices(row_count: usize, limit: usize) -> Vec<usize> {
    let total = row_count as i64;
    let count = limit.min(row_count) as i64;
    if count <= 0 || total <= 0 {
        return Vec::new();
    }
    if count == total {
        return (0..row_count).collect();
    }
    if count == 1 {
        return vec![((total - 1) / 2) as usize];
    }
    let last = (total - 1) as f64;
    let denom = (count - 1) as f64;
    (0..count)
        .map(|index| ((index as f64 * last) / denom).round() as usize)
        .collect()
}

/// Per-feature cap apportions the global vertex budget instead of letting one
/// polygon consume it.
#[allow(dead_code)]
pub fn spatial_preview_vertices_per_feature(feature_count: usize) -> usize {
    if feature_count == 0 {
        return MAX_VERTICES_PER_FEATURE;
    }
    (SPATIAL_PREVIEW_VERTEX_BUDGET / feature_count).clamp(1, MAX_VERTICES_PER_FEATURE)
}

#[allow(dead_code)]
fn count_coord_positions(coords: &Value) -> usize {
    let Some(arr) = coords.as_array() else {
        return 0;
    };
    if arr.is_empty() {
        return 0;
    }
    if arr[0].is_number() {
        return 1;
    }
    arr.iter().map(count_coord_positions).sum()
}

#[allow(dead_code)]
pub fn count_geometry_vertices(geometry: &Value) -> usize {
    let Some(obj) = geometry.as_object() else {
        return 0;
    };
    match obj.get("type").and_then(|v| v.as_str()) {
        Some("GeometryCollection") => obj
            .get("geometries")
            .and_then(|v| v.as_array())
            .map(|arr| arr.iter().map(count_geometry_vertices).sum())
            .unwrap_or(0),
        Some("Point") => 1,
        Some(_) => obj
            .get("coordinates")
            .map(count_coord_positions)
            .unwrap_or(0),
        None => 0,
    }
}

#[allow(dead_code)]
fn geometry_obj(kind: &str, coordinates: Value) -> Value {
    let mut map = Map::new();
    map.insert("type".into(), Value::String(kind.into()));
    map.insert("coordinates".into(), coordinates);
    Value::Object(map)
}

#[allow(dead_code)]
fn take_positions(arr: &[Value], remaining: &mut usize, min_len: usize) -> Option<(Vec<Value>, bool)> {
    if arr.len() <= *remaining {
        *remaining -= arr.len();
        return Some((arr.to_vec(), false));
    }
    if *remaining >= min_len {
        let taken = arr[..*remaining].to_vec();
        *remaining = 0;
        Some((taken, true))
    } else {
        None
    }
}

#[allow(dead_code)]
fn truncate_rings(rings: &[Value], remaining: &mut usize) -> Option<(Vec<Value>, bool)> {
    let mut out = Vec::new();
    let mut truncated = false;
    for ring in rings {
        let Some(arr) = ring.as_array() else {
            continue;
        };
        if arr.is_empty() {
            continue;
        }
        if arr.len() <= *remaining {
            out.push(Value::Array(arr.clone()));
            *remaining -= arr.len();
            continue;
        }
        if *remaining >= 4 {
            let keep = *remaining;
            let mut pts: Vec<Value> = arr[..keep - 1].to_vec();
            pts.push(arr[0].clone());
            out.push(Value::Array(pts));
            truncated = true;
            *remaining = 0;
            break;
        }
        truncated = true;
        break;
    }
    if out.is_empty() {
        None
    } else {
        Some((out, truncated))
    }
}

#[allow(dead_code)]
fn truncate_geometry_inner(geometry: &Value, remaining: &mut usize) -> Option<(Value, bool)> {
    let obj = geometry.as_object()?;
    let kind = obj.get("type").and_then(|v| v.as_str())?;
    match kind {
        "Point" => {
            if *remaining >= 1 {
                *remaining -= 1;
                Some((geometry.clone(), false))
            } else {
                None
            }
        }
        "MultiPoint" => {
            let arr = obj.get("coordinates")?.as_array()?;
            if arr.is_empty() {
                return Some((geometry.clone(), false));
            }
            let (pts, truncated) = take_positions(arr, remaining, 1)?;
            Some((geometry_obj("MultiPoint", Value::Array(pts)), truncated))
        }
        "LineString" => {
            let arr = obj.get("coordinates")?.as_array()?;
            let (pts, truncated) = take_positions(arr, remaining, 2)?;
            Some((geometry_obj("LineString", Value::Array(pts)), truncated))
        }
        "MultiLineString" => {
            let lines = obj.get("coordinates")?.as_array()?;
            let mut out = Vec::new();
            let mut truncated = false;
            for line in lines {
                let Some(arr) = line.as_array() else {
                    continue;
                };
                if let Some((pts, tr)) = take_positions(arr, remaining, 2) {
                    out.push(Value::Array(pts));
                    truncated |= tr;
                    if *remaining == 0 {
                        if out.len() < lines.len() {
                            truncated = true;
                        }
                        break;
                    }
                } else {
                    truncated = true;
                    break;
                }
            }
            if out.is_empty() {
                None
            } else {
                Some((geometry_obj("MultiLineString", Value::Array(out)), truncated))
            }
        }
        "Polygon" => {
            let rings = obj.get("coordinates")?.as_array()?;
            let (out, truncated) = truncate_rings(rings, remaining)?;
            Some((geometry_obj("Polygon", Value::Array(out)), truncated))
        }
        "MultiPolygon" => {
            let polys = obj.get("coordinates")?.as_array()?;
            let mut out = Vec::new();
            let mut truncated = false;
            for poly in polys {
                let Some(rings) = poly.as_array() else {
                    continue;
                };
                if let Some((kept, tr)) = truncate_rings(rings, remaining) {
                    out.push(Value::Array(kept));
                    truncated |= tr;
                    if *remaining == 0 {
                        if out.len() < polys.len() {
                            truncated = true;
                        }
                        break;
                    }
                } else {
                    truncated = true;
                    break;
                }
            }
            if out.is_empty() {
                None
            } else {
                Some((geometry_obj("MultiPolygon", Value::Array(out)), truncated))
            }
        }
        "GeometryCollection" => {
            let items = obj.get("geometries")?.as_array()?;
            let mut kept = Vec::new();
            let mut truncated = false;
            for item in items {
                if let Some((g, tr)) = truncate_geometry_inner(item, remaining) {
                    kept.push(g);
                    truncated |= tr;
                    if *remaining == 0 {
                        if kept.len() < items.len() {
                            truncated = true;
                        }
                        break;
                    }
                } else {
                    truncated = true;
                    break;
                }
            }
            if kept.is_empty() {
                None
            } else {
                let mut map = Map::new();
                map.insert("type".into(), Value::String("GeometryCollection".into()));
                map.insert("geometries".into(), Value::Array(kept));
                Some((Value::Object(map), truncated))
            }
        }
        _ => Some((geometry.clone(), false)),
    }
}

/// Truncates a GeoJSON geometry to at most `max_vertices` positions. Returns
/// `(Value::Null, true)` when no valid geometry of the given class can be kept.
#[allow(dead_code)]
pub fn truncate_geometry_vertices(geometry: &Value, max_vertices: usize) -> (Value, bool) {
    let total = count_geometry_vertices(geometry);
    if max_vertices == 0 {
        return (Value::Null, total > 0);
    }
    if total <= max_vertices {
        return (geometry.clone(), false);
    }
    let mut remaining = max_vertices;
    match truncate_geometry_inner(geometry, &mut remaining) {
        Some((g, truncated)) => {
            let kept = count_geometry_vertices(&g);
            let was_truncated = truncated || kept < total;
            (g, was_truncated)
        }
        None => (Value::Null, true),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn feature_limits_follow_geometry_class() {
        assert_eq!(classify_spatial_geometry_type("Point"), SpatialGeometryClass::Point);
        assert_eq!(classify_spatial_geometry_type("MultiPoint"), SpatialGeometryClass::MultiPoint);
        assert_eq!(classify_spatial_geometry_type("LineString"), SpatialGeometryClass::Line);
        assert_eq!(classify_spatial_geometry_type("MultiLineString"), SpatialGeometryClass::Line);
        assert_eq!(classify_spatial_geometry_type("MultiPolygon"), SpatialGeometryClass::Polygon);
        assert_eq!(spatial_preview_feature_limit(SpatialGeometryClass::Point), 100_000);
        assert_eq!(spatial_preview_feature_limit(SpatialGeometryClass::MultiPoint), 50_000);
        assert_eq!(spatial_preview_feature_limit(SpatialGeometryClass::Line), 40_000);
        assert_eq!(spatial_preview_feature_limit(SpatialGeometryClass::Polygon), 10_000);
        assert_eq!(spatial_preview_feature_limit(SpatialGeometryClass::Mixed), 10_000);
    }

    #[test]
    fn sampling_is_even_and_preserves_endpoints() {
        let indices = sample_spatial_preview_row_indices(10_000_000, 100_000);
        assert_eq!(indices.len(), 100_000);
        assert_eq!(indices[0], 0);
        assert_eq!(*indices.last().unwrap(), 9_999_999);
        assert!(indices[50_000] > 4_999_000 && indices[50_000] < 5_001_000);
        assert_eq!(sample_spatial_preview_row_indices(10, 100), (0..10).collect::<Vec<_>>());
        assert_eq!(sample_spatial_preview_row_indices(10, 1), vec![4]);
        assert!(sample_spatial_preview_row_indices(0, 100).is_empty());
    }

    #[test]
    fn vertex_budget_is_apportioned_per_feature() {
        assert_eq!(spatial_preview_vertices_per_feature(100_000), 2);
        assert_eq!(spatial_preview_vertices_per_feature(10_000), 20);
        assert_eq!(spatial_preview_vertices_per_feature(1_000), 200);
        assert_eq!(spatial_preview_vertices_per_feature(1), 16_000);
        assert_eq!(spatial_preview_vertices_per_feature(0), 16_000);
    }

    #[test]
    fn geometry_vertex_counting_handles_nested_types() {
        assert_eq!(count_geometry_vertices(&json!({"type":"Point","coordinates":[1,2]})), 1);
        assert_eq!(count_geometry_vertices(&json!({"type":"LineString","coordinates":[[0,0],[1,1],[2,2]]})), 3);
        assert_eq!(
            count_geometry_vertices(&json!({"type":"Polygon","coordinates":[[[0,0],[0,1],[1,1],[1,0],[0,0]]]})),
            5
        );
        assert_eq!(
            count_geometry_vertices(&json!({"type":"GeometryCollection","geometries":[
                {"type":"Point","coordinates":[0,0]},
                {"type":"LineString","coordinates":[[0,0],[1,1]]}
            ]})),
            3
        );
    }

    #[test]
    fn truncation_keeps_valid_lines_and_closed_polygons() {
        let line = json!({"type":"LineString","coordinates":[[0,0],[1,1],[2,2],[3,3],[4,4]]});
        let (kept, truncated) = truncate_geometry_vertices(&line, 3);
        assert!(truncated);
        assert_eq!(kept["type"], "LineString");
        assert_eq!(kept["coordinates"].as_array().unwrap().len(), 3);

        let ring = json!({"type":"Polygon","coordinates":[[[0,0],[0,1],[1,1],[1,0],[0.5,0.5],[0,0]]]});
        let (kept, truncated) = truncate_geometry_vertices(&ring, 5);
        assert!(truncated);
        let coords = kept["coordinates"][0].as_array().unwrap();
        assert_eq!(coords.len(), 5);
        assert_eq!(coords[0], json!([0, 0]));
        assert_eq!(coords.last().unwrap(), &json!([0, 0]));

        let (unchanged, truncated) = truncate_geometry_vertices(&ring, 100);
        assert!(!truncated);
        assert_eq!(unchanged, ring);

        let (dropped, truncated) = truncate_geometry_vertices(&ring, 2);
        assert!(truncated);
        assert!(dropped.is_null());

        let geom = json!({"type":"GeometryCollection","geometries":[
            {"type":"Point","coordinates":[0,0]},
            {"type":"LineString","coordinates":[[0,0],[1,1],[2,2]]}
        ]});
        let (kept, truncated) = truncate_geometry_vertices(&geom, 3);
        assert!(truncated);
        assert_eq!(kept["geometries"].as_array().unwrap().len(), 2);
    }
}
