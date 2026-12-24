//! ArcMap-style spatial snapping engine (`Endpoint` > `Vertex` > `Edge`).
//!
//! Uses `StrTree` + `BBox` culling for deterministic O(log N) candidate lookup
//! and zero external runtime dependencies (100% Windows Server 2012 R2 safe).

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::strtree::{BBox, StrTree};
use crate::{GisCoreError, Result};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SnapConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_true")]
    pub endpoint: bool,
    #[serde(default = "default_true")]
    pub vertex: bool,
    #[serde(default = "default_true")]
    pub edge: bool,
    #[serde(default = "default_tolerance_px")]
    pub tolerance_px: f64,
}

fn default_true() -> bool {
    true
}

fn default_tolerance_px() -> f64 {
    12.0
}

impl Default for SnapConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            endpoint: true,
            vertex: true,
            edge: true,
            tolerance_px: default_tolerance_px(),
        }
    }
}

impl SnapConfig {
    pub fn clamped_tolerance_px(&self) -> f64 {
        if self.tolerance_px.is_finite() {
            self.tolerance_px.clamp(1.0, 100.0)
        } else {
            default_tolerance_px()
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum SnapKind {
    Endpoint,
    Vertex,
    Edge,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SnapResult {
    pub snapped: bool,
    pub kind: Option<SnapKind>,
    pub point: [f64; 2],
    pub distance_world: f64,
    pub distance_px: f64,
    pub layer_index: Option<usize>,
    pub feature_index: Option<usize>,
    pub part_index: Option<usize>,
    pub vertex_index: Option<usize>,
}

impl SnapResult {
    pub fn none(cursor: [f64; 2]) -> Self {
        Self {
            snapped: false,
            kind: None,
            point: cursor,
            distance_world: 0.0,
            distance_px: 0.0,
            layer_index: None,
            feature_index: None,
            part_index: None,
            vertex_index: None,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SnapExcludeVertex {
    #[serde(default)]
    pub layer_index: Option<usize>,
    pub feature_index: usize,
    pub part_index: usize,
    pub vertex_index: usize,
}

#[derive(Debug, Clone)]
pub struct SnapPart {
    pub layer_index: usize,
    pub feature_index: usize,
    pub part_index: usize,
    pub coords: Vec<[f64; 2]>,
    pub has_endpoints: bool, // Point/MultiPoint & LineString/MultiLineString have endpoints; Polygon rings are closed loops
    pub is_closed_ring: bool,
    pub is_point: bool,
    pub bbox: BBox,
}

#[derive(Debug, Clone)]
pub struct SnapIndex {
    parts: Vec<SnapPart>,
    tree: StrTree,
}

impl Default for SnapIndex {
    fn default() -> Self {
        Self {
            parts: Vec::new(),
            tree: StrTree::build(Vec::new()),
        }
    }
}

fn compute_bbox(coords: &[[f64; 2]]) -> Option<BBox> {
    let mut bbox = BBox::empty();
    let mut any = false;
    for &[x, y] in coords {
        if x.is_finite() && y.is_finite() {
            if x < bbox.min_x { bbox.min_x = x; }
            if y < bbox.min_y { bbox.min_y = y; }
            if x > bbox.max_x { bbox.max_x = x; }
            if y > bbox.max_y { bbox.max_y = y; }
            any = true;
        }
    }
    if any { Some(bbox) } else { None }
}

fn extract_xy(val: &Value) -> Option<[f64; 2]> {
    let arr = val.as_array()?;
    if arr.len() < 2 {
        return None;
    }
    let x = arr[0].as_f64()?;
    let y = arr[1].as_f64()?;
    if x.is_finite() && y.is_finite() {
        Some([x, y])
    } else {
        None
    }
}

fn extract_coord_seq(val: &Value) -> Vec<[f64; 2]> {
    val.as_array()
        .map(|arr| arr.iter().filter_map(extract_xy).collect())
        .unwrap_or_default()
}

fn push_geojson_parts(
    geom: &Value,
    layer_index: usize,
    feature_index: usize,
    part_counter: &mut usize,
    parts: &mut Vec<SnapPart>,
) {
    let Some(gtype) = geom.get("type").and_then(|v| v.as_str()) else {
        return;
    };
    match gtype {
        "Point" => {
            if let Some(coords) = geom.get("coordinates").and_then(extract_xy) {
                let p_idx = *part_counter;
                *part_counter += 1;
                parts.push(SnapPart {
                    layer_index,
                    feature_index,
                    part_index: p_idx,
                    coords: vec![coords],
                    has_endpoints: true,
                    is_closed_ring: false,
                    is_point: true,
                    bbox: BBox::new(coords[0], coords[1], coords[0], coords[1]),
                });
            }
        }
        "MultiPoint" => {
            if let Some(arr) = geom.get("coordinates").and_then(|v| v.as_array()) {
                for item in arr {
                    if let Some(coords) = extract_xy(item) {
                        let p_idx = *part_counter;
                        *part_counter += 1;
                        parts.push(SnapPart {
                            layer_index,
                            feature_index,
                            part_index: p_idx,
                            coords: vec![coords],
                            has_endpoints: true,
                            is_closed_ring: false,
                            is_point: true,
                            bbox: BBox::new(coords[0], coords[1], coords[0], coords[1]),
                        });
                    }
                }
            }
        }
        "LineString" => {
            let coords = geom
                .get("coordinates")
                .map(extract_coord_seq)
                .unwrap_or_default();
            if let Some(bbox) = compute_bbox(&coords) {
                let p_idx = *part_counter;
                *part_counter += 1;
                parts.push(SnapPart {
                    layer_index,
                    feature_index,
                    part_index: p_idx,
                    coords,
                    has_endpoints: true,
                    is_closed_ring: false,
                    is_point: false,
                    bbox,
                });
            }
        }
        "MultiLineString" => {
            if let Some(lines) = geom.get("coordinates").and_then(|v| v.as_array()) {
                for line in lines {
                    let coords = extract_coord_seq(line);
                    if let Some(bbox) = compute_bbox(&coords) {
                        let p_idx = *part_counter;
                        *part_counter += 1;
                        parts.push(SnapPart {
                            layer_index,
                            feature_index,
                            part_index: p_idx,
                            coords,
                            has_endpoints: true,
                            is_closed_ring: false,
                            is_point: false,
                            bbox,
                        });
                    }
                }
            }
        }
        "Polygon" => {
            if let Some(rings) = geom.get("coordinates").and_then(|v| v.as_array()) {
                for ring in rings {
                    let coords = extract_coord_seq(ring);
                    if let Some(bbox) = compute_bbox(&coords) {
                        let p_idx = *part_counter;
                        *part_counter += 1;
                        let is_closed = coords.len() >= 2 && coords.first() == coords.last();
                        parts.push(SnapPart {
                            layer_index,
                            feature_index,
                            part_index: p_idx,
                            coords,
                            has_endpoints: false,
                            is_closed_ring: is_closed,
                            is_point: false,
                            bbox,
                        });
                    }
                }
            }
        }
        "MultiPolygon" => {
            if let Some(polys) = geom.get("coordinates").and_then(|v| v.as_array()) {
                for poly in polys {
                    if let Some(rings) = poly.as_array() {
                        for ring in rings {
                            let coords = extract_coord_seq(ring);
                            if let Some(bbox) = compute_bbox(&coords) {
                                let p_idx = *part_counter;
                                *part_counter += 1;
                                let is_closed = coords.len() >= 2 && coords.first() == coords.last();
                                parts.push(SnapPart {
                                    layer_index,
                                    feature_index,
                                    part_index: p_idx,
                                    coords,
                                    has_endpoints: false,
                                    is_closed_ring: is_closed,
                                    is_point: false,
                                    bbox,
                                });
                            }
                        }
                    }
                }
            }
        }
        "GeometryCollection" => {
            if let Some(geoms) = geom.get("geometries").and_then(|v| v.as_array()) {
                for sub in geoms {
                    push_geojson_parts(sub, layer_index, feature_index, part_counter, parts);
                }
            }
        }
        _ => {}
    }
}

impl SnapIndex {
    pub fn from_parts(parts: Vec<SnapPart>) -> Self {
        let items: Vec<(BBox, usize)> = parts
            .iter()
            .enumerate()
            .map(|(idx, p)| (p.bbox, idx))
            .collect();
        let tree = StrTree::build(items);
        Self { parts, tree }
    }

    pub fn from_geojson_geometries(geometries: &[Option<Value>]) -> Self {
        let mut parts = Vec::new();
        for (f_idx, geom_opt) in geometries.iter().enumerate() {
            if let Some(ref geom) = geom_opt {
                let mut p_counter = 0usize;
                push_geojson_parts(geom, 0, f_idx, &mut p_counter, &mut parts);
            }
        }
        Self::from_parts(parts)
    }

    pub fn from_layered_geojson<'a>(
        layers: impl IntoIterator<Item = (usize, &'a [Option<Value>])>,
    ) -> Self {
        let mut parts = Vec::new();
        for (layer_idx, geoms) in layers {
            for (f_idx, geom_opt) in geoms.iter().enumerate() {
                if let Some(ref geom) = geom_opt {
                    let mut p_counter = 0usize;
                    push_geojson_parts(geom, layer_idx, f_idx, &mut p_counter, &mut parts);
                }
            }
        }
        Self::from_parts(parts)
    }

    pub fn is_empty(&self) -> bool {
        self.parts.is_empty()
    }

    pub fn snap(
        &self,
        cursor: [f64; 2],
        scale_px_per_world: f64,
        config: &SnapConfig,
        exclude: Option<SnapExcludeVertex>,
    ) -> SnapResult {
        if !config.enabled
            || (!config.endpoint && !config.vertex && !config.edge)
            || self.parts.is_empty()
            || !cursor[0].is_finite()
            || !cursor[1].is_finite()
            || !scale_px_per_world.is_finite()
            || scale_px_per_world <= 0.0
        {
            return SnapResult::none(cursor);
        }

        let tol_px = config.clamped_tolerance_px();
        let tol_world = tol_px / scale_px_per_world;
        let tol_sq = tol_world * tol_world;

        let query_bbox = BBox::new(cursor[0], cursor[1], cursor[0], cursor[1]).expanded_by(tol_world);
        let mut candidate_indices = Vec::new();
        self.tree.query(&query_bbox, &mut candidate_indices);
        if candidate_indices.is_empty() {
            return SnapResult::none(cursor);
        }

        let is_excluded_vertex = |part: &SnapPart, v_idx: usize| -> bool {
            let Some(ex) = exclude else {
                return false;
            };
            if let Some(ex_layer) = ex.layer_index {
                if part.layer_index != ex_layer {
                    return false;
                }
            }
            if part.feature_index != ex.feature_index || part.part_index != ex.part_index {
                return false;
            }
            if v_idx == ex.vertex_index {
                return true;
            }
            if part.is_closed_ring && part.coords.len() >= 2 {
                let last = part.coords.len() - 1;
                if (ex.vertex_index == 0 && v_idx == last)
                    || (ex.vertex_index == last && v_idx == 0)
                {
                    return true;
                }
            }
            false
        };

        let is_excluded_edge = |part: &SnapPart, seg_start_idx: usize| -> bool {
            let Some(ex) = exclude else {
                return false;
            };
            if let Some(ex_layer) = ex.layer_index {
                if part.layer_index != ex_layer {
                    return false;
                }
            }
            if part.feature_index != ex.feature_index || part.part_index != ex.part_index {
                return false;
            }
            let seg_end_idx = seg_start_idx + 1;
            is_excluded_vertex(part, seg_start_idx) || is_excluded_vertex(part, seg_end_idx)
        };

        let mut best_endpoint: Option<(f64, [f64; 2], usize, usize, usize, usize)> = None;
        let mut best_vertex: Option<(f64, [f64; 2], usize, usize, usize, usize)> = None;
        let mut best_edge: Option<(f64, [f64; 2], usize, usize, usize, usize)> = None;

        for &part_vec_idx in &candidate_indices {
            let part = &self.parts[part_vec_idx];
            if part.coords.is_empty() {
                continue;
            }

            if config.endpoint && part.has_endpoints {
                let last_idx = part.coords.len() - 1;
                let endpoints: &[usize] = if last_idx == 0 { &[0] } else { &[0, last_idx] };
                for &v_idx in endpoints {
                    if is_excluded_vertex(part, v_idx) {
                        continue;
                    }
                    let pt = part.coords[v_idx];
                    let dx = cursor[0] - pt[0];
                    let dy = cursor[1] - pt[1];
                    let d2 = dx * dx + dy * dy;
                    if d2 <= tol_sq {
                        if best_endpoint.map_or(true, |b| d2 < b.0) {
                            best_endpoint = Some((
                                d2,
                                pt,
                                part.layer_index,
                                part.feature_index,
                                part.part_index,
                                v_idx,
                            ));
                        }
                    }
                }
            }

            if config.vertex {
                for (v_idx, &pt) in part.coords.iter().enumerate() {
                    if is_excluded_vertex(part, v_idx) {
                        continue;
                    }
                    let dx = cursor[0] - pt[0];
                    let dy = cursor[1] - pt[1];
                    let d2 = dx * dx + dy * dy;
                    if d2 <= tol_sq {
                        if best_vertex.map_or(true, |b| d2 < b.0) {
                            best_vertex = Some((
                                d2,
                                pt,
                                part.layer_index,
                                part.feature_index,
                                part.part_index,
                                v_idx,
                            ));
                        }
                    }
                }
            }

            if config.edge && !part.is_point && part.coords.len() >= 2 {
                for seg_idx in 0..(part.coords.len() - 1) {
                    if is_excluded_edge(part, seg_idx) {
                        continue;
                    }
                    let a = part.coords[seg_idx];
                    let b = part.coords[seg_idx + 1];
                    let abx = b[0] - a[0];
                    let aby = b[1] - a[1];
                    let len2 = abx * abx + aby * aby;
                    let proj = if len2 > 0.0 {
                        let t = (((cursor[0] - a[0]) * abx + (cursor[1] - a[1]) * aby) / len2)
                            .clamp(0.0, 1.0);
                        [a[0] + abx * t, a[1] + aby * t]
                    } else {
                        a
                    };
                    let dx = cursor[0] - proj[0];
                    let dy = cursor[1] - proj[1];
                    let d2 = dx * dx + dy * dy;
                    if d2 <= tol_sq {
                        if best_edge.map_or(true, |best| d2 < best.0) {
                            best_edge = Some((
                                d2,
                                proj,
                                part.layer_index,
                                part.feature_index,
                                part.part_index,
                                seg_idx,
                            ));
                        }
                    }
                }
            }
        }

        // Strict ArcMap priority: Endpoint > Vertex > Edge
        let chosen = if let Some(hit) = best_endpoint {
            Some((SnapKind::Endpoint, hit))
        } else if let Some(hit) = best_vertex {
            Some((SnapKind::Vertex, hit))
        } else if let Some(hit) = best_edge {
            Some((SnapKind::Edge, hit))
        } else {
            None
        };

        if let Some((kind, (d2, pt, l_idx, f_idx, p_idx, v_idx))) = chosen {
            let d_world = d2.sqrt();
            SnapResult {
                snapped: true,
                kind: Some(kind),
                point: pt,
                distance_world: d_world,
                distance_px: d_world * scale_px_per_world,
                layer_index: Some(l_idx),
                feature_index: Some(f_idx),
                part_index: Some(p_idx),
                vertex_index: Some(v_idx),
            }
        } else {
            SnapResult::none(cursor)
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapPointRequest {
    pub cursor: [f64; 2],
    #[serde(default = "default_scale")]
    pub scale: f64,
    #[serde(default)]
    pub config: SnapConfig,
    #[serde(default)]
    pub geometries: Vec<Option<Value>>,
    #[serde(default)]
    pub exclude_vertex: Option<SnapExcludeVertex>,
}

fn default_scale() -> f64 {
    1.0
}

pub fn snap_point_json(request_json: &str) -> Result<String> {
    let req: SnapPointRequest = serde_json::from_str(request_json)
        .map_err(|e| GisCoreError::InvalidArgument(format!("Invalid snap request JSON: {e}")))?;
    let index = SnapIndex::from_geojson_geometries(&req.geometries);
    let result = index.snap(req.cursor, req.scale, &req.config, req.exclude_vertex);
    Ok(serde_json::to_string(&result)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn prioritizes_endpoint_over_vertex_and_edge() {
        let line = json!({
            "type": "LineString",
            "coordinates": [[0.0, 0.0], [5.0, 0.0], [10.0, 0.0]]
        });
        let index = SnapIndex::from_geojson_geometries(&[Some(line)]);
        let cfg = SnapConfig {
            enabled: true,
            endpoint: true,
            vertex: true,
            edge: true,
            tolerance_px: 12.0,
        };

        // Near endpoint [0, 0] -> Endpoint wins over Vertex and Edge
        let res_ep = index.snap([0.5, 0.4], 10.0, &cfg, None);
        assert!(res_ep.snapped);
        assert_eq!(res_ep.kind, Some(SnapKind::Endpoint));
        assert_eq!(res_ep.point, [0.0, 0.0]);

        // Near middle vertex [5, 0] -> Vertex wins over Edge
        let res_v = index.snap([5.2, 0.3], 10.0, &cfg, None);
        assert!(res_v.snapped);
        assert_eq!(res_v.kind, Some(SnapKind::Vertex));
        assert_eq!(res_v.point, [5.0, 0.0]);

        // Near segment [7.5, 0.4] -> Edge snap
        let res_edge = index.snap([7.5, 0.4], 10.0, &cfg, None);
        assert!(res_edge.snapped);
        assert_eq!(res_edge.kind, Some(SnapKind::Edge));
        assert!((res_edge.point[0] - 7.5).abs() < 1e-12);
        assert!(res_edge.point[1].abs() < 1e-12);

        // Outside tolerance (12 px / 10 = 1.2 world)
        let res_far = index.snap([7.5, 1.5], 10.0, &cfg, None);
        assert!(!res_far.snapped);
        assert_eq!(res_far.kind, None);
        assert_eq!(res_far.point, [7.5, 1.5]);
    }

    #[test]
    fn excludes_dragged_vertex_from_self_snap() {
        let poly = json!({
            "type": "Polygon",
            "coordinates": [[[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0], [0.0, 0.0]]]
        });
        let index = SnapIndex::from_geojson_geometries(&[Some(poly)]);
        let cfg = SnapConfig::default();

        // Excluding vertex 0 also excludes closing vertex 4 and incident edges (0-1, 3-4)
        let res = index.snap(
            [0.1, 0.1],
            10.0,
            &cfg,
            Some(SnapExcludeVertex {
                layer_index: None,
                feature_index: 0,
                part_index: 0,
                vertex_index: 0,
            }),
        );
        assert!(!res.snapped);

        // Dragging vertex 0 near vertex 2 ([10, 10]) STILL snaps to vertex 2
        let res_other = index.snap(
            [9.9, 9.9],
            10.0,
            &cfg,
            Some(SnapExcludeVertex {
                layer_index: None,
                feature_index: 0,
                part_index: 0,
                vertex_index: 0,
            }),
        );
        assert!(res_other.snapped);
        assert_eq!(res_other.kind, Some(SnapKind::Vertex));
        assert_eq!(res_other.point, [10.0, 10.0]);
    }
}
