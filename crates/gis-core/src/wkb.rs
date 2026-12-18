//! High-performance multi-core WKB / EWKB binary parser & Douglas-Peucker simplifier.
//!
//! Supports standard OGC WKB (Little/Big Endian), PostGIS EWKB (SRID + Z/M flags),
//! and ISO SQL/MM dimension codes (1000/2000/3000). Accelerates batch spatial query
//! result preview without blocking the Node.js event loop.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::parallel::par_map;
use crate::{GisCoreError, Result};

struct Cursor<'a> {
    bytes: &'a [u8],
    offset: usize,
    max_depth: usize,
}

impl<'a> Cursor<'a> {
    fn new(bytes: &'a [u8], max_depth: usize) -> Self {
        Self {
            bytes,
            offset: 0,
            max_depth,
        }
    }

    #[inline]
    fn read_u8(&mut self) -> Result<u8> {
        if self.offset + 1 > self.bytes.len() {
            return Err(GisCoreError::InvalidArgument(
                "WKB buffer truncated while reading byte".into(),
            ));
        }
        let v = self.bytes[self.offset];
        self.offset += 1;
        Ok(v)
    }

    #[inline]
    fn read_u32(&mut self, le: bool) -> Result<u32> {
        if self.offset + 4 > self.bytes.len() {
            return Err(GisCoreError::InvalidArgument(
                "WKB buffer truncated while reading uint32".into(),
            ));
        }
        let arr: [u8; 4] = self.bytes[self.offset..self.offset + 4].try_into().unwrap();
        self.offset += 4;
        Ok(if le {
            u32::from_le_bytes(arr)
        } else {
            u32::from_be_bytes(arr)
        })
    }

    #[inline]
    fn read_f64(&mut self, le: bool) -> Result<f64> {
        if self.offset + 8 > self.bytes.len() {
            return Err(GisCoreError::InvalidArgument(
                "WKB buffer truncated while reading double".into(),
            ));
        }
        let arr: [u8; 8] = self.bytes[self.offset..self.offset + 8].try_into().unwrap();
        self.offset += 8;
        Ok(if le {
            f64::from_le_bytes(arr)
        } else {
            f64::from_be_bytes(arr)
        })
    }

    fn read_coord(&mut self, le: bool, has_z: bool, has_m: bool, bbox: &mut [f64; 4]) -> Result<Vec<f64>> {
        let x = self.read_f64(le)?;
        let y = self.read_f64(le)?;
        if x.is_finite() && y.is_finite() {
            if x < bbox[0] { bbox[0] = x; }
            if y < bbox[1] { bbox[1] = y; }
            if x > bbox[2] { bbox[2] = x; }
            if y > bbox[3] { bbox[3] = y; }
        }
        let mut c = Vec::with_capacity(2 + usize::from(has_z) + usize::from(has_m));
        c.push(x);
        c.push(y);
        if has_z {
            c.push(self.read_f64(le)?);
        }
        if has_m {
            c.push(self.read_f64(le)?);
        }
        Ok(c)
    }
}

fn parse_type_flags(raw: u32) -> (u32, bool, bool, bool) {
    let mut has_z = (raw & 0x8000_0000) != 0;
    let mut has_m = (raw & 0x4000_0000) != 0;
    let has_srid = (raw & 0x2000_0000) != 0;
    let mut base = raw & 0x1fff_ffff;
    if !has_z && !has_m {
        if (3000..4000).contains(&base) {
            has_z = true;
            has_m = true;
            base -= 3000;
        } else if (2000..3000).contains(&base) {
            has_m = true;
            base -= 2000;
        } else if (1000..2000).contains(&base) {
            has_z = true;
            base -= 1000;
        }
    }
    (base, has_z, has_m, has_srid)
}

#[inline]
fn sq_seg_dist(px: f64, py: f64, ax: f64, ay: f64, bx: f64, by: f64) -> f64 {
    let mut x = ax;
    let mut y = ay;
    let mut dx = bx - x;
    let mut dy = by - y;
    if dx != 0.0 || dy != 0.0 {
        let t = ((px - x) * dx + (py - y) * dy) / (dx * dx + dy * dy);
        if t > 1.0 {
            x = bx;
            y = by;
        } else if t > 0.0 {
            x += dx * t;
            y += dy * t;
        }
    }
    dx = px - x;
    dy = py - y;
    dx * dx + dy * dy
}

/// Iterative Douglas-Peucker simplification for 2D/3D/4D coordinate sequences.
pub fn simplify_coords(coords: Vec<Vec<f64>>, tolerance: f64, is_ring: bool) -> Vec<Vec<f64>> {
    let min_pts = if is_ring { 4 } else { 2 };
    if tolerance <= 0.0 || coords.len() <= min_pts {
        return coords;
    }
    let sq_tol = tolerance * tolerance;
    let n = coords.len();
    let mut keep = vec![false; n];
    keep[0] = true;
    keep[n - 1] = true;

    let mut stack: Vec<(usize, usize)> = vec![(0, n - 1)];
    while let Some((first, last)) = stack.pop() {
        let mut max_sq_dist = sq_tol;
        let mut index = 0usize;
        let ax = coords[first][0];
        let ay = coords[first][1];
        let bx = coords[last][0];
        let by = coords[last][1];
        for i in (first + 1)..last {
            let d = sq_seg_dist(coords[i][0], coords[i][1], ax, ay, bx, by);
            if d > max_sq_dist {
                index = i;
                max_sq_dist = d;
            }
        }
        if max_sq_dist > sq_tol && index > first && index < last {
            keep[index] = true;
            stack.push((first, index));
            stack.push((index, last));
        }
    }

    let simplified: Vec<Vec<f64>> = coords
        .iter()
        .enumerate()
        .filter_map(|(i, c)| if keep[i] { Some(c.clone()) } else { None })
        .collect();
    if simplified.len() < min_pts {
        coords
    } else {
        simplified
    }
}

fn coords_to_json(coords: &[Vec<f64>]) -> Value {
    Value::Array(
        coords
            .iter()
            .map(|c| Value::Array(c.iter().map(|&n| json!(n)).collect()))
            .collect(),
    )
}

fn parse_geom(
    cur: &mut Cursor<'_>,
    depth: usize,
    simplify_tol: f64,
    bbox: &mut [f64; 4],
) -> Result<(Value, Option<i32>, bool, bool)> {
    if depth > cur.max_depth {
        return Err(GisCoreError::InvalidArgument(
            "WKB geometry nesting exceeds maxDepth".into(),
        ));
    }
    let byte_order = cur.read_u8()?;
    let le = match byte_order {
        1 => true,
        0 => false,
        _ => {
            return Err(GisCoreError::InvalidArgument(format!(
                "Invalid WKB byte order: {byte_order}"
            )))
        }
    };
    let raw_type = cur.read_u32(le)?;
    let (base_type, has_z, has_m, has_srid) = parse_type_flags(raw_type);
    let srid = if has_srid {
        Some(cur.read_u32(le)? as i32)
    } else {
        None
    };

    let geom = match base_type {
        1 => {
            let pt = cur.read_coord(le, has_z, has_m, bbox)?;
            let is_empty = pt[0].is_nan() && pt[1].is_nan();
            json!({
                "type": "Point",
                "coordinates": if is_empty { Value::Array(vec![]) } else { Value::Array(pt.into_iter().map(|n| json!(n)).collect()) }
            })
        }
        2 => {
            let count = cur.read_u32(le)? as usize;
            let mut pts = Vec::with_capacity(count.min(65536));
            for _ in 0..count {
                pts.push(cur.read_coord(le, has_z, has_m, bbox)?);
            }
            let pts = simplify_coords(pts, simplify_tol, false);
            json!({ "type": "LineString", "coordinates": coords_to_json(&pts) })
        }
        3 => {
            let ring_count = cur.read_u32(le)? as usize;
            let mut rings = Vec::with_capacity(ring_count.min(4096));
            for _ in 0..ring_count {
                let pt_count = cur.read_u32(le)? as usize;
                let mut pts = Vec::with_capacity(pt_count.min(65536));
                for _ in 0..pt_count {
                    pts.push(cur.read_coord(le, has_z, has_m, bbox)?);
                }
                let pts = simplify_coords(pts, simplify_tol, true);
                rings.push(coords_to_json(&pts));
            }
            json!({ "type": "Polygon", "coordinates": Value::Array(rings) })
        }
        4 => {
            let count = cur.read_u32(le)? as usize;
            let mut points = Vec::with_capacity(count.min(65536));
            for _ in 0..count {
                let (sub, _, _, _) = parse_geom(cur, depth + 1, simplify_tol, bbox)?;
                if let Some(c) = sub.get("coordinates") {
                    points.push(c.clone());
                }
            }
            json!({ "type": "MultiPoint", "coordinates": Value::Array(points) })
        }
        5 => {
            let count = cur.read_u32(le)? as usize;
            let mut lines = Vec::with_capacity(count.min(65536));
            for _ in 0..count {
                let (sub, _, _, _) = parse_geom(cur, depth + 1, simplify_tol, bbox)?;
                if let Some(c) = sub.get("coordinates") {
                    lines.push(c.clone());
                }
            }
            json!({ "type": "MultiLineString", "coordinates": Value::Array(lines) })
        }
        6 => {
            let count = cur.read_u32(le)? as usize;
            let mut polys = Vec::with_capacity(count.min(65536));
            for _ in 0..count {
                let (sub, _, _, _) = parse_geom(cur, depth + 1, simplify_tol, bbox)?;
                if let Some(c) = sub.get("coordinates") {
                    polys.push(c.clone());
                }
            }
            json!({ "type": "MultiPolygon", "coordinates": Value::Array(polys) })
        }
        7 => {
            let count = cur.read_u32(le)? as usize;
            let mut geoms = Vec::with_capacity(count.min(4096));
            for _ in 0..count {
                let (sub, _, _, _) = parse_geom(cur, depth + 1, simplify_tol, bbox)?;
                geoms.push(sub);
            }
            json!({ "type": "GeometryCollection", "geometries": Value::Array(geoms) })
        }
        other => {
            return Err(GisCoreError::InvalidArgument(format!(
                "Unsupported WKB geometry type: {other}"
            )))
        }
    };

    Ok((geom, srid, has_z, has_m))
}

pub fn decode_hex(hex: &str) -> Result<Vec<u8>> {
    let trimmed = hex.trim().strip_prefix("0x").or_else(|| hex.trim().strip_prefix("\\x")).unwrap_or(hex.trim());
    if trimmed.len() % 2 != 0 {
        return Err(GisCoreError::InvalidArgument("Odd hex string length".into()));
    }
    let bytes = trimmed.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / 2);
    let val = |b: u8| -> Option<u8> {
        match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'a'..=b'f' => Some(b - b'a' + 10),
            b'A'..=b'F' => Some(b - b'A' + 10),
            _ => None,
        }
    };
    for pair in bytes.chunks_exact(2) {
        let hi = val(pair[0]).ok_or_else(|| GisCoreError::InvalidArgument("Invalid hex char".into()))?;
        let lo = val(pair[1]).ok_or_else(|| GisCoreError::InvalidArgument("Invalid hex char".into()))?;
        out.push((hi << 4) | lo);
    }
    Ok(out)
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WkbParseResult {
    pub geometry: Value,
    pub srid: Option<i32>,
    pub has_z: bool,
    pub has_m: bool,
    pub coordinate_dimension: u8,
    pub bbox: Option<[f64; 4]>,
}

pub fn parse_wkb_bytes(bytes: &[u8], simplify_tolerance: f64) -> Result<WkbParseResult> {
    let mut cur = Cursor::new(bytes, 32);
    let mut bbox = [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY];
    let (geometry, srid, has_z, has_m) = parse_geom(&mut cur, 0, simplify_tolerance, &mut bbox)?;
    let valid_bbox = if bbox[0].is_finite() && bbox[1].is_finite() && bbox[2].is_finite() && bbox[3].is_finite() {
        Some(bbox)
    } else {
        None
    };
    Ok(WkbParseResult {
        geometry,
        srid,
        has_z,
        has_m,
        coordinate_dimension: 2 + u8::from(has_z) + u8::from(has_m),
        bbox: valid_bbox,
    })
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchWkbRequest {
    pub items: Vec<Option<String>>,
    #[serde(default)]
    pub simplify_tolerance: f64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchWkbResponse {
    pub results: Vec<Option<WkbParseResult>>,
    pub parsed_count: usize,
    pub failed_count: usize,
}

/// Multi-core batch EWKB/WKB hex -> GeoJSON + optional simplification.
pub fn batch_wkb_hex_to_geojson(req: &BatchWkbRequest) -> BatchWkbResponse {
    let tol = req.simplify_tolerance;
    let decoded: Vec<(Option<WkbParseResult>, bool)> = par_map(&req.items, 128, |item| {
        let Some(ref hex) = item else {
            return (None, false);
        };
        match decode_hex(hex).and_then(|bytes| parse_wkb_bytes(&bytes, tol)) {
            Ok(parsed) => (Some(parsed), false),
            Err(_) => (None, true),
        }
    });

    let mut results = Vec::with_capacity(decoded.len());
    let mut parsed_count = 0usize;
    let mut failed_count = 0usize;
    for (res, failed) in decoded {
        if res.is_some() {
            parsed_count += 1;
        }
        if failed {
            failed_count += 1;
        }
        results.push(res);
    }
    BatchWkbResponse {
        results,
        parsed_count,
        failed_count,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ewkb_point_with_srid_and_z() {
        // Little-endian EWKB PointZ with SRID=4326: (116.4, 39.9, 50.0)
        let mut buf = Vec::new();
        buf.push(1u8); // LE
        buf.extend_from_slice(&(1u32 | 0x8000_0000 | 0x2000_0000).to_le_bytes());
        buf.extend_from_slice(&4326u32.to_le_bytes());
        buf.extend_from_slice(&116.4f64.to_le_bytes());
        buf.extend_from_slice(&39.9f64.to_le_bytes());
        buf.extend_from_slice(&50.0f64.to_le_bytes());

        let parsed = parse_wkb_bytes(&buf, 0.0).unwrap();
        assert_eq!(parsed.srid, Some(4326));
        assert!(parsed.has_z);
        assert!(!parsed.has_m);
        assert_eq!(parsed.coordinate_dimension, 3);
        assert_eq!(parsed.geometry["type"], "Point");
        assert_eq!(parsed.geometry["coordinates"], json!([116.4, 39.9, 50.0]));
        assert_eq!(parsed.bbox, Some([116.4, 39.9, 116.4, 39.9]));
    }

    #[test]
    fn simplifies_dense_linestring_preserving_endpoints() {
        let mut pts = Vec::new();
        for i in 0..100 {
            pts.push(vec![i as f64, (i as f64 * 0.01).sin() * 0.001]);
        }
        let simplified = simplify_coords(pts, 0.01, false);
        assert_eq!(simplified.len(), 2);
        assert_eq!(simplified[0][0], 0.0);
        assert_eq!(simplified[1][0], 99.0);
    }
}
