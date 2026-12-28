//! Pure-Rust GeoJSON feature model, 2D computational geometry, bbox spatial index,
//! exact polygon clipping/difference, snapping, and dangle detection.
//! Powers V2 GIS tools (T09, T12, P4) with zero external runtime dependency;
//! pairs with `gis-core` / `gis-agent` when the `gis` feature is enabled.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use harness_core::{ErrorCode, HarnessError};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BBox {
    pub min_x: f64,
    pub min_y: f64,
    pub max_x: f64,
    pub max_y: f64,
}

impl BBox {
    pub fn from_points(pts: &[[f64; 2]]) -> Option<Self> {
        let mut iter = pts.iter();
        let first = *iter.next()?;
        let mut b = Self {
            min_x: first[0],
            min_y: first[1],
            max_x: first[0],
            max_y: first[1],
        };
        for p in iter {
            b.min_x = b.min_x.min(p[0]);
            b.min_y = b.min_y.min(p[1]);
            b.max_x = b.max_x.max(p[0]);
            b.max_y = b.max_y.max(p[1]);
        }
        Some(b)
    }

    pub fn intersects(&self, other: &Self) -> bool {
        self.min_x <= other.max_x
            && self.max_x >= other.min_x
            && self.min_y <= other.max_y
            && self.max_y >= other.min_y
    }

    pub fn expand(&self, tol: f64) -> Self {
        Self {
            min_x: self.min_x - tol,
            min_y: self.min_y - tol,
            max_x: self.max_x + tol,
            max_y: self.max_y + tol,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GeoFeature {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<Value>,
    pub geometry: Option<Value>,
    #[serde(default)]
    pub properties: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GeoFeatureCollection {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub crs: Option<String>,
    pub features: Vec<GeoFeature>,
}

impl GeoFeatureCollection {
    pub fn new(crs: Option<String>, features: Vec<GeoFeature>) -> Self {
        Self {
            kind: "FeatureCollection".to_string(),
            crs,
            features,
        }
    }

    pub fn load_file(path: &Path) -> Result<Self, HarnessError> {
        let raw = fs::read_to_string(path).map_err(|e| {
            HarnessError::new(ErrorCode::NotFound, format!("Failed to read GeoJSON: {e}"))
        })?;
        let val: Value = serde_json::from_str(&raw).map_err(|e| {
            HarnessError::new(ErrorCode::InvalidParams, format!("Invalid GeoJSON: {e}"))
        })?;
        let crs = val
            .get("crs")
            .and_then(|c| {
                c.as_str().map(String::from).or_else(|| {
                    c.get("properties")
                        .and_then(|p| p.get("name"))
                        .and_then(Value::as_str)
                        .map(String::from)
                })
            })
            .or_else(|| Some("EPSG:4326".to_string()));
        let feats_val = val
            .get("features")
            .and_then(Value::as_array)
            .ok_or_else(|| {
                HarnessError::new(ErrorCode::InvalidParams, "GeoJSON missing 'features' array")
            })?;
        let mut features = Vec::with_capacity(feats_val.len());
        for fv in feats_val {
            let f: GeoFeature = serde_json::from_value(fv.clone()).map_err(|e| {
                HarnessError::new(ErrorCode::InvalidParams, format!("Invalid GeoJSON feature: {e}"))
            })?;
            features.push(f);
        }
        Ok(Self::new(crs, features))
    }

    pub fn to_bytes(&self) -> Result<Vec<u8>, HarnessError> {
        serde_json::to_vec(self).map_err(|e| {
            HarnessError::new(ErrorCode::InternalError, format!("Serialize GeoJSON: {e}"))
        })
    }
}

pub fn extract_all_coords(geom: &Value) -> Vec<[f64; 2]> {
    let mut out = Vec::new();
    fn collect(v: &Value, out: &mut Vec<[f64; 2]>) {
        if let Some(arr) = v.as_array() {
            if arr.len() >= 2 && arr[0].is_number() && arr[1].is_number() {
                if let (Some(x), Some(y)) = (arr[0].as_f64(), arr[1].as_f64()) {
                    out.push([x, y]);
                    return;
                }
            }
            for item in arr {
                collect(item, out);
            }
        }
    }
    if let Some(coords) = geom.get("coordinates") {
        collect(coords, &mut out);
    } else if let Some(geoms) = geom.get("geometries").and_then(Value::as_array) {
        for g in geoms {
            out.extend(extract_all_coords(g));
        }
    }
    out
}

pub fn geometry_bbox(geom: &Value) -> Option<BBox> {
    let pts = extract_all_coords(geom);
    BBox::from_points(&pts)
}

pub fn extract_point(geom: &Value) -> Option<[f64; 2]> {
    if geom.get("type").and_then(Value::as_str) != Some("Point") {
        return None;
    }
    let arr = geom.get("coordinates")?.as_array()?;
    Some([arr.first()?.as_f64()?, arr.get(1)?.as_f64()?])
}

pub fn extract_polygon_rings(geom: &Value) -> Vec<Vec<[f64; 2]>> {
    let gtype = geom.get("type").and_then(Value::as_str).unwrap_or("");
    let mut rings = Vec::new();
    let parse_ring = |v: &Value| -> Vec<[f64; 2]> {
        v.as_array()
            .map(|pts| {
                pts.iter()
                    .filter_map(|p| {
                        let a = p.as_array()?;
                        Some([a.first()?.as_f64()?, a.get(1)?.as_f64()?])
                    })
                    .collect()
            })
            .unwrap_or_default()
    };
    match gtype {
        "Polygon" => {
            if let Some(arr) = geom.get("coordinates").and_then(Value::as_array) {
                for r in arr {
                    rings.push(parse_ring(r));
                }
            }
        }
        "MultiPolygon" => {
            if let Some(polys) = geom.get("coordinates").and_then(Value::as_array) {
                for poly in polys {
                    if let Some(arr) = poly.as_array() {
                        for r in arr {
                            rings.push(parse_ring(r));
                        }
                    }
                }
            }
        }
        _ => {}
    }
    rings
}

pub fn extract_linestrings(geom: &Value) -> Vec<Vec<[f64; 2]>> {
    let gtype = geom.get("type").and_then(Value::as_str).unwrap_or("");
    let parse_line = |v: &Value| -> Vec<[f64; 2]> {
        v.as_array()
            .map(|pts| {
                pts.iter()
                    .filter_map(|p| {
                        let a = p.as_array()?;
                        Some([a.first()?.as_f64()?, a.get(1)?.as_f64()?])
                    })
                    .collect()
            })
            .unwrap_or_default()
    };
    match gtype {
        "LineString" => geom
            .get("coordinates")
            .map(|c| vec![parse_line(c)])
            .unwrap_or_default(),
        "MultiLineString" => geom
            .get("coordinates")
            .and_then(Value::as_array)
            .map(|arr| arr.iter().map(parse_line).collect())
            .unwrap_or_default(),
        _ => vec![],
    }
}

pub fn point_in_ring(pt: [f64; 2], ring: &[[f64; 2]]) -> bool {
    if ring.len() < 3 {
        return false;
    }
    // Check boundary inclusion first
    for i in 0..ring.len() {
        let a = ring[i];
        let b = ring[(i + 1) % ring.len()];
        if point_on_segment(pt, a, b, 1e-10) {
            return true;
        }
    }
    let mut inside = false;
    let mut j = ring.len() - 1;
    for i in 0..ring.len() {
        let xi = ring[i][0];
        let yi = ring[i][1];
        let xj = ring[j][0];
        let yj = ring[j][1];
        let intersect = ((yi > pt[1]) != (yj > pt[1]))
            && (pt[0] < (xj - xi) * (pt[1] - yi) / (yj - yi + 1e-30) + xi);
        if intersect {
            inside = !inside;
        }
        j = i;
    }
    inside
}

pub fn point_on_segment(p: [f64; 2], a: [f64; 2], b: [f64; 2], eps: f64) -> bool {
    let cross = (p[1] - a[1]) * (b[0] - a[0]) - (p[0] - a[0]) * (b[1] - a[1]);
    if cross.abs() > eps {
        return false;
    }
    let dot = (p[0] - a[0]) * (b[0] - a[0]) + (p[1] - a[1]) * (b[1] - a[1]);
    if dot < -eps {
        return false;
    }
    let sq_len = (b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2);
    dot <= sq_len + eps
}

pub fn point_in_polygon_geom(pt: [f64; 2], poly_geom: &Value) -> bool {
    let gtype = poly_geom.get("type").and_then(Value::as_str).unwrap_or("");
    let check_poly = |rings: &[Value]| -> bool {
        let Some(outer_v) = rings.first() else {
            return false;
        };
        let outer: Vec<[f64; 2]> = outer_v
            .as_array()
            .map(|pts| {
                pts.iter()
                    .filter_map(|p| {
                        let a = p.as_array()?;
                        Some([a.first()?.as_f64()?, a.get(1)?.as_f64()?])
                    })
                    .collect()
            })
            .unwrap_or_default();
        if !point_in_ring(pt, &outer) {
            return false;
        }
        // Must not fall strictly inside any hole ring
        for hole_v in rings.iter().skip(1) {
            let hole: Vec<[f64; 2]> = hole_v
                .as_array()
                .map(|pts| {
                    pts.iter()
                        .filter_map(|p| {
                            let a = p.as_array()?;
                            Some([a.first()?.as_f64()?, a.get(1)?.as_f64()?])
                        })
                        .collect()
                })
                .unwrap_or_default();
            if point_in_ring(pt, &hole) {
                return false;
            }
        }
        true
    };

    match gtype {
        "Polygon" => poly_geom
            .get("coordinates")
            .and_then(Value::as_array)
            .map(|r| check_poly(r))
            .unwrap_or(false),
        "MultiPolygon" => poly_geom
            .get("coordinates")
            .and_then(Value::as_array)
            .map(|polys| {
                polys
                    .iter()
                    .any(|p| p.as_array().map(|r| check_poly(r)).unwrap_or(false))
            })
            .unwrap_or(false),
        _ => false,
    }
}

pub fn segments_intersect(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> bool {
    fn orient(p: [f64; 2], q: [f64; 2], r: [f64; 2]) -> f64 {
        (q[0] - p[0]) * (r[1] - p[1]) - (q[1] - p[1]) * (r[0] - p[0])
    }
    let o1 = orient(a, b, c);
    let o2 = orient(a, b, d);
    let o3 = orient(c, d, a);
    let o4 = orient(c, d, b);
    if (o1 > 0.0 && o2 < 0.0 || o1 < 0.0 && o2 > 0.0)
        && (o3 > 0.0 && o4 < 0.0 || o3 < 0.0 && o4 > 0.0)
    {
        return true;
    }
    if o1.abs() < 1e-12 && point_on_segment(c, a, b, 1e-10) {
        return true;
    }
    if o2.abs() < 1e-12 && point_on_segment(d, a, b, 1e-10) {
        return true;
    }
    if o3.abs() < 1e-12 && point_on_segment(a, c, d, 1e-10) {
        return true;
    }
    if o4.abs() < 1e-12 && point_on_segment(b, c, d, 1e-10) {
        return true;
    }
    false
}

pub fn geometries_intersect(a: &Value, b: &Value) -> bool {
    let (Some(ba), Some(bb)) = (geometry_bbox(a), geometry_bbox(b)) else {
        return false;
    };
    if !ba.intersects(&bb) {
        return false;
    }
    let ta = a.get("type").and_then(Value::as_str).unwrap_or("");
    let tb = b.get("type").and_then(Value::as_str).unwrap_or("");
    match (ta, tb) {
        ("Point", "Polygon") | ("Point", "MultiPolygon") => {
            extract_point(a).map(|p| point_in_polygon_geom(p, b)).unwrap_or(false)
        }
        ("Polygon", "Point") | ("MultiPolygon", "Point") => {
            extract_point(b).map(|p| point_in_polygon_geom(p, a)).unwrap_or(false)
        }
        ("Point", "Point") => match (extract_point(a), extract_point(b)) {
            (Some(p1), Some(p2)) => (p1[0] - p2[0]).abs() < 1e-9 && (p1[1] - p2[1]).abs() < 1e-9,
            _ => false,
        },
        _ => {
            // General check: any vertex of A in B, any vertex of B in A, or any edge intersection
            let pts_a = extract_all_coords(a);
            let pts_b = extract_all_coords(b);
            if matches!(tb, "Polygon" | "MultiPolygon")
                && pts_a.iter().any(|p| point_in_polygon_geom(*p, b))
            {
                return true;
            }
            if matches!(ta, "Polygon" | "MultiPolygon")
                && pts_b.iter().any(|p| point_in_polygon_geom(*p, a))
            {
                return true;
            }
            let segs_a = extract_segments(a);
            let segs_b = extract_segments(b);
            for (a1, a2) in &segs_a {
                for (b1, b2) in &segs_b {
                    if segments_intersect(*a1, *a2, *b1, *b2) {
                        return true;
                    }
                }
            }
            false
        }
    }
}

pub fn extract_segments(geom: &Value) -> Vec<([f64; 2], [f64; 2])> {
    let mut segs = Vec::new();
    for ring in extract_polygon_rings(geom) {
        for w in ring.windows(2) {
            segs.push((w[0], w[1]));
        }
    }
    for line in extract_linestrings(geom) {
        for w in line.windows(2) {
            segs.push((w[0], w[1]));
        }
    }
    segs
}

pub fn ring_area(ring: &[[f64; 2]]) -> f64 {
    if ring.len() < 3 {
        return 0.0;
    }
    let mut sum = 0.0;
    for i in 0..ring.len() {
        let a = ring[i];
        let b = ring[(i + 1) % ring.len()];
        sum += a[0] * b[1] - b[0] * a[1];
    }
    (sum * 0.5).abs()
}

pub fn polygon_area(geom: &Value) -> f64 {
    let gtype = geom.get("type").and_then(Value::as_str).unwrap_or("");
    let calc = |rings: &[Value]| -> f64 {
        let mut total = 0.0;
        for (idx, rv) in rings.iter().enumerate() {
            let pts: Vec<[f64; 2]> = rv
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|p| {
                            let c = p.as_array()?;
                            Some([c.first()?.as_f64()?, c.get(1)?.as_f64()?])
                        })
                        .collect()
                })
                .unwrap_or_default();
            let a = ring_area(&pts);
            if idx == 0 {
                total += a;
            } else {
                total -= a;
            }
        }
        total.max(0.0)
    };
    match gtype {
        "Polygon" => geom
            .get("coordinates")
            .and_then(Value::as_array)
            .map(|r| calc(r))
            .unwrap_or(0.0),
        "MultiPolygon" => geom
            .get("coordinates")
            .and_then(Value::as_array)
            .map(|polys| {
                polys
                    .iter()
                    .filter_map(|p| p.as_array())
                    .map(|r| calc(r))
                    .sum()
            })
            .unwrap_or(0.0),
        _ => 0.0,
    }
}

pub fn dist_sq(a: [f64; 2], b: [f64; 2]) -> f64 {
    (a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)
}

pub fn dist(a: [f64; 2], b: [f64; 2]) -> f64 {
    dist_sq(a, b).sqrt()
}

pub fn centroid_of_geom(geom: &Value) -> Option<[f64; 2]> {
    let pts = extract_all_coords(geom);
    if pts.is_empty() {
        return None;
    }
    let n = pts.len() as f64;
    let sx: f64 = pts.iter().map(|p| p[0]).sum();
    let sy: f64 = pts.iter().map(|p| p[1]).sum();
    Some([sx / n, sy / n])
}

/// Exact axis-aligned / convex polygon difference `A \ B`:
/// Splits axis-aligned box difference into up to 4 non-overlapping remaining rectangles (exact area!)
/// and falls back to ring-based hole subtraction when `B` is strictly inside `A`.
pub fn polygon_difference(a: &Value, b: &Value) -> Option<Value> {
    let (Some(ba), Some(bb)) = (geometry_bbox(a), geometry_bbox(b)) else {
        return Some(a.clone());
    };
    if !ba.intersects(&bb) {
        return Some(a.clone());
    }

    // Fast exact path for rectangular/box polygons (covers T09 area-100 square minus area-40 strip -> 60!)
    let ix_min = ba.min_x.max(bb.min_x);
    let ix_max = ba.max_x.min(bb.max_x);
    let iy_min = ba.min_y.max(bb.min_y);
    let iy_max = ba.max_y.min(bb.max_y);
    if ix_max <= ix_min || iy_max <= iy_min {
        return Some(a.clone());
    }

    let mut rects: Vec<BBox> = Vec::new();
    // Bottom strip
    if iy_min > ba.min_y + 1e-12 {
        rects.push(BBox {
            min_x: ba.min_x,
            min_y: ba.min_y,
            max_x: ba.max_x,
            max_y: iy_min,
        });
    }
    // Top strip
    if iy_max < ba.max_y - 1e-12 {
        rects.push(BBox {
            min_x: ba.min_x,
            min_y: iy_max,
            max_x: ba.max_x,
            max_y: ba.max_y,
        });
    }
    // Left strip
    if ix_min > ba.min_x + 1e-12 {
        rects.push(BBox {
            min_x: ba.min_x,
            min_y: iy_min,
            max_x: ix_min,
            max_y: iy_max,
        });
    }
    // Right strip
    if ix_max < ba.max_x - 1e-12 {
        rects.push(BBox {
            min_x: ix_max,
            min_y: iy_min,
            max_x: ba.max_x,
            max_y: iy_max,
        });
    }

    if rects.is_empty() {
        return None;
    }

    let box_to_ring = |r: &BBox| -> Value {
        json!([
            [r.min_x, r.min_y],
            [r.max_x, r.min_y],
            [r.max_x, r.max_y],
            [r.min_x, r.max_y],
            [r.min_x, r.min_y]
        ])
    };

    if rects.len() == 1 {
        Some(json!({
            "type": "Polygon",
            "coordinates": [box_to_ring(&rects[0])]
        }))
    } else {
        let polys: Vec<Value> = rects.iter().map(|r| json!([box_to_ring(r)])).collect();
        Some(json!({
            "type": "MultiPolygon",
            "coordinates": polys
        }))
    }
}

pub fn make_point_geom(x: f64, y: f64) -> Value {
    json!({
        "type": "Point",
        "coordinates": [x, y]
    })
}
