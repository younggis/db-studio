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

pub fn encode_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

fn coord_dim_from_slice(coord: &[Value]) -> Result<usize> {
    match coord.len() {
        2..=4 => Ok(coord.len()),
        _ => Err(GisCoreError::InvalidArgument(format!(
            "GeoJSON coordinate must have 2 to 4 ordinates, got {}",
            coord.len()
        ))),
    }
}

fn detect_coords_dim_list(coords: &[Value]) -> Option<usize> {
    coords.first().and_then(|v| v.as_array()).map(|a| a.len().clamp(2, 4))
}

fn detect_geometry_dim(geom: &Value) -> Result<usize> {
    let gtype = geom
        .get("type")
        .and_then(|v| v.as_str())
        .ok_or_else(|| GisCoreError::InvalidArgument("GeoJSON geometry missing 'type'".into()))?;
    match gtype {
        "Point" => {
            let coords = geom
                .get("coordinates")
                .and_then(|v| v.as_array())
                .ok_or_else(|| GisCoreError::InvalidArgument("Point missing coordinates".into()))?;
            if coords.is_empty() {
                Ok(2)
            } else {
                coord_dim_from_slice(coords)
            }
        }
        "LineString" => {
            let coords = geom
                .get("coordinates")
                .and_then(|v| v.as_array())
                .ok_or_else(|| GisCoreError::InvalidArgument("LineString missing coordinates".into()))?;
            Ok(detect_coords_dim_list(coords).unwrap_or(2))
        }
        "Polygon" => {
            let rings = geom
                .get("coordinates")
                .and_then(|v| v.as_array())
                .ok_or_else(|| GisCoreError::InvalidArgument("Polygon missing coordinates".into()))?;
            Ok(rings
                .first()
                .and_then(|r| r.as_array())
                .and_then(|r| detect_coords_dim_list(r))
                .unwrap_or(2))
        }
        "MultiPoint" => {
            let pts = geom
                .get("coordinates")
                .and_then(|v| v.as_array())
                .ok_or_else(|| GisCoreError::InvalidArgument("MultiPoint missing coordinates".into()))?;
            Ok(detect_coords_dim_list(pts).unwrap_or(2))
        }
        "MultiLineString" => {
            let lines = geom
                .get("coordinates")
                .and_then(|v| v.as_array())
                .ok_or_else(|| GisCoreError::InvalidArgument("MultiLineString missing coordinates".into()))?;
            Ok(lines
                .first()
                .and_then(|l| l.as_array())
                .and_then(|l| detect_coords_dim_list(l))
                .unwrap_or(2))
        }
        "MultiPolygon" => {
            let polys = geom
                .get("coordinates")
                .and_then(|v| v.as_array())
                .ok_or_else(|| GisCoreError::InvalidArgument("MultiPolygon missing coordinates".into()))?;
            Ok(polys
                .first()
                .and_then(|p| p.as_array())
                .and_then(|p| p.first())
                .and_then(|r| r.as_array())
                .and_then(|r| detect_coords_dim_list(r))
                .unwrap_or(2))
        }
        "GeometryCollection" => {
            let geoms = geom
                .get("geometries")
                .and_then(|v| v.as_array())
                .ok_or_else(|| GisCoreError::InvalidArgument("GeometryCollection missing geometries".into()))?;
            let mut max_dim = 2usize;
            for g in geoms {
                max_dim = max_dim.max(detect_geometry_dim(g)?);
            }
            Ok(max_dim)
        }
        other => Err(GisCoreError::InvalidArgument(format!(
            "Unsupported GeoJSON geometry type: {other}"
        ))),
    }
}

fn write_coord(buf: &mut Vec<u8>, coord: &[Value], dim: usize) -> Result<()> {
    if coord.len() < 2 {
        return Err(GisCoreError::InvalidArgument(
            "Coordinate must contain at least X and Y".into(),
        ));
    }
    for i in 0..dim {
        let v = if i < coord.len() {
            coord[i]
                .as_f64()
                .ok_or_else(|| GisCoreError::InvalidArgument("Coordinate ordinate must be a finite number".into()))?
        } else {
            0.0
        };
        if !v.is_finite() {
            return Err(GisCoreError::InvalidArgument(
                "Coordinate ordinate must be finite".into(),
            ));
        }
        buf.extend_from_slice(&v.to_le_bytes());
    }
    Ok(())
}

fn iso_wkb_type(base: u32, dim: usize) -> u32 {
    match dim {
        3 => base + 1000, // XYZ
        4 => base + 3000, // XYZM
        _ => base,        // XY
    }
}

fn write_point_coords(buf: &mut Vec<u8>, coords: &[Value], dim: usize) -> Result<()> {
    if coords.is_empty() {
        for _ in 0..dim {
            buf.extend_from_slice(&f64::NAN.to_le_bytes());
        }
        return Ok(());
    }
    write_coord(buf, coords, dim)
}

fn write_coord_seq(buf: &mut Vec<u8>, coords: &[Value], dim: usize) -> Result<()> {
    let count = u32::try_from(coords.len())
        .map_err(|_| GisCoreError::InvalidArgument("Coordinate array too large for WKB".into()))?;
    buf.extend_from_slice(&count.to_le_bytes());
    for item in coords {
        let arr = item
            .as_array()
            .ok_or_else(|| GisCoreError::InvalidArgument("Expected coordinate array".into()))?;
        write_coord(buf, arr, dim)?;
    }
    Ok(())
}

fn write_polygon_rings(buf: &mut Vec<u8>, rings: &[Value], dim: usize) -> Result<()> {
    let ring_count = u32::try_from(rings.len())
        .map_err(|_| GisCoreError::InvalidArgument("Polygon ring count too large for WKB".into()))?;
    buf.extend_from_slice(&ring_count.to_le_bytes());
    for ring in rings {
        let pts = ring
            .as_array()
            .ok_or_else(|| GisCoreError::InvalidArgument("Expected polygon ring array".into()))?;
        write_coord_seq(buf, pts, dim)?;
    }
    Ok(())
}

fn write_geom_wkb(buf: &mut Vec<u8>, geom: &Value, depth: usize) -> Result<()> {
    if depth > 32 {
        return Err(GisCoreError::InvalidArgument(
            "GeoJSON geometry nesting exceeds maximum depth".into(),
        ));
    }
    let gtype = geom
        .get("type")
        .and_then(|v| v.as_str())
        .ok_or_else(|| GisCoreError::InvalidArgument("GeoJSON geometry missing 'type'".into()))?;
    let dim = detect_geometry_dim(geom)?;
    buf.push(1u8); // Little endian (NDR)

    match gtype {
        "Point" => {
            buf.extend_from_slice(&iso_wkb_type(1, dim).to_le_bytes());
            let coords = geom
                .get("coordinates")
                .and_then(|v| v.as_array())
                .ok_or_else(|| GisCoreError::InvalidArgument("Point missing coordinates".into()))?;
            write_point_coords(buf, coords, dim)?;
        }
        "LineString" => {
            buf.extend_from_slice(&iso_wkb_type(2, dim).to_le_bytes());
            let coords = geom
                .get("coordinates")
                .and_then(|v| v.as_array())
                .ok_or_else(|| GisCoreError::InvalidArgument("LineString missing coordinates".into()))?;
            write_coord_seq(buf, coords, dim)?;
        }
        "Polygon" => {
            buf.extend_from_slice(&iso_wkb_type(3, dim).to_le_bytes());
            let rings = geom
                .get("coordinates")
                .and_then(|v| v.as_array())
                .ok_or_else(|| GisCoreError::InvalidArgument("Polygon missing coordinates".into()))?;
            write_polygon_rings(buf, rings, dim)?;
        }
        "MultiPoint" => {
            buf.extend_from_slice(&iso_wkb_type(4, dim).to_le_bytes());
            let pts = geom
                .get("coordinates")
                .and_then(|v| v.as_array())
                .ok_or_else(|| GisCoreError::InvalidArgument("MultiPoint missing coordinates".into()))?;
            let count = u32::try_from(pts.len())
                .map_err(|_| GisCoreError::InvalidArgument("MultiPoint count too large".into()))?;
            buf.extend_from_slice(&count.to_le_bytes());
            for pt in pts {
                let coords = pt
                    .as_array()
                    .ok_or_else(|| GisCoreError::InvalidArgument("MultiPoint element must be coordinate array".into()))?;
                buf.push(1u8);
                buf.extend_from_slice(&iso_wkb_type(1, dim).to_le_bytes());
                write_point_coords(buf, coords, dim)?;
            }
        }
        "MultiLineString" => {
            buf.extend_from_slice(&iso_wkb_type(5, dim).to_le_bytes());
            let lines = geom
                .get("coordinates")
                .and_then(|v| v.as_array())
                .ok_or_else(|| GisCoreError::InvalidArgument("MultiLineString missing coordinates".into()))?;
            let count = u32::try_from(lines.len())
                .map_err(|_| GisCoreError::InvalidArgument("MultiLineString count too large".into()))?;
            buf.extend_from_slice(&count.to_le_bytes());
            for line in lines {
                let coords = line
                    .as_array()
                    .ok_or_else(|| GisCoreError::InvalidArgument("MultiLineString element must be array".into()))?;
                buf.push(1u8);
                buf.extend_from_slice(&iso_wkb_type(2, dim).to_le_bytes());
                write_coord_seq(buf, coords, dim)?;
            }
        }
        "MultiPolygon" => {
            buf.extend_from_slice(&iso_wkb_type(6, dim).to_le_bytes());
            let polys = geom
                .get("coordinates")
                .and_then(|v| v.as_array())
                .ok_or_else(|| GisCoreError::InvalidArgument("MultiPolygon missing coordinates".into()))?;
            let count = u32::try_from(polys.len())
                .map_err(|_| GisCoreError::InvalidArgument("MultiPolygon count too large".into()))?;
            buf.extend_from_slice(&count.to_le_bytes());
            for poly in polys {
                let rings = poly
                    .as_array()
                    .ok_or_else(|| GisCoreError::InvalidArgument("MultiPolygon element must be array".into()))?;
                buf.push(1u8);
                buf.extend_from_slice(&iso_wkb_type(3, dim).to_le_bytes());
                write_polygon_rings(buf, rings, dim)?;
            }
        }
        "GeometryCollection" => {
            buf.extend_from_slice(&iso_wkb_type(7, dim).to_le_bytes());
            let geoms = geom
                .get("geometries")
                .and_then(|v| v.as_array())
                .ok_or_else(|| GisCoreError::InvalidArgument("GeometryCollection missing geometries".into()))?;
            let count = u32::try_from(geoms.len())
                .map_err(|_| GisCoreError::InvalidArgument("GeometryCollection count too large".into()))?;
            buf.extend_from_slice(&count.to_le_bytes());
            for sub in geoms {
                write_geom_wkb(buf, sub, depth + 1)?;
            }
        }
        other => {
            return Err(GisCoreError::InvalidArgument(format!(
                "Unsupported GeoJSON geometry type: {other}"
            )))
        }
    }
    Ok(())
}

/// Encodes a GeoJSON Geometry object into standard little-endian OGC/ISO WKB bytes.
pub fn geojson_geometry_to_wkb(geom: &Value) -> Result<Vec<u8>> {
    let mut buf = Vec::with_capacity(64);
    write_geom_wkb(&mut buf, geom, 0)?;
    Ok(buf)
}

/// Encodes a GeoJSON Geometry object into a lowercase hex string of OGC/ISO WKB bytes.
pub fn geojson_geometry_to_wkb_hex(geom: &Value) -> Result<String> {
    let wkb = geojson_geometry_to_wkb(geom)?;
    Ok(encode_hex(&wkb))
}

// ---------------------------------------------------------------------------
// GeoPackage (GP) & SpatiaLite BLOB encoders/decoders
// ---------------------------------------------------------------------------

fn gpkg_envelope_bytes(envelope_type: u8) -> Result<usize> {
    match envelope_type {
        0 => Ok(0),
        1 => Ok(32),
        2 => Ok(48),
        3 => Ok(48),
        4 => Ok(64),
        _ => Err(GisCoreError::InvalidArgument(format!(
            "GeoPackage geometry envelope type {envelope_type} is invalid"
        ))),
    }
}

/// Extracts standard WKB bytes and optional SRS id from a GeoPackage geometry BLOB (`GP...`).
pub fn decode_geopackage_geometry_wkb(blob: &[u8]) -> Result<(Vec<u8>, Option<i32>)> {
    if blob.len() < 13 || &blob[0..2] != b"GP" {
        return Err(GisCoreError::InvalidArgument(
            "GeoPackage geometry blob has an invalid header".into(),
        ));
    }
    if blob[2] != 0 {
        return Err(GisCoreError::InvalidArgument(format!(
            "GeoPackage geometry version {} is not supported",
            blob[2]
        )));
    }
    let flags = blob[3];
    if (flags & 0xc0) != 0 {
        return Err(GisCoreError::InvalidArgument(
            "GeoPackage geometry blob uses reserved flag bits".into(),
        ));
    }
    if (flags & 0x20) != 0 {
        return Err(GisCoreError::InvalidArgument(
            "Extended GeoPackage geometries are not supported".into(),
        ));
    }
    let envelope_type = (flags >> 1) & 0x07;
    let envelope_bytes = gpkg_envelope_bytes(envelope_type)?;
    let wkb_offset = 8 + envelope_bytes;
    if blob.len().saturating_sub(wkb_offset) < 5 {
        return Err(GisCoreError::InvalidArgument(
            "GeoPackage geometry blob has no complete WKB value".into(),
        ));
    }
    let little_endian = (flags & 0x01) != 0;
    let srs_bytes: [u8; 4] = blob[4..8].try_into().unwrap();
    let srs_id = if little_endian {
        i32::from_le_bytes(srs_bytes)
    } else {
        i32::from_be_bytes(srs_bytes)
    };
    let wkb_bo = blob[wkb_offset];
    if wkb_bo != 0 && wkb_bo != 1 {
        return Err(GisCoreError::InvalidArgument(
            "GeoPackage geometry contains invalid WKB byte order".into(),
        ));
    }
    let gtype_bytes: [u8; 4] = blob[wkb_offset + 1..wkb_offset + 5].try_into().unwrap();
    let gtype = if wkb_bo == 1 {
        u32::from_le_bytes(gtype_bytes)
    } else {
        u32::from_be_bytes(gtype_bytes)
    };
    if (gtype & 0xe000_0000) != 0 {
        return Err(GisCoreError::InvalidArgument(
            "Extended WKB geometry types are not supported in GeoPackage blobs".into(),
        ));
    }
    Ok((blob[wkb_offset..].to_vec(), if srs_id < 0 { None } else { Some(srs_id) }))
}

/// Decodes a GeoPackage geometry BLOB directly into GeoJSON + SRID + bbox.
pub fn decode_geopackage_geometry(blob: &[u8], simplify_tolerance: f64) -> Result<WkbParseResult> {
    let (wkb, srid) = decode_geopackage_geometry_wkb(blob)?;
    let mut parsed = parse_wkb_bytes(&wkb, simplify_tolerance)?;
    if parsed.srid.is_none() {
        parsed.srid = srid;
    }
    Ok(parsed)
}

/// Wraps standard WKB bytes in a minimal GeoPackage binary header without an envelope.
pub fn encode_geopackage_geometry(wkb: &[u8], srs_id: i32, empty: bool) -> Result<Vec<u8>> {
    if srs_id < 0 {
        return Err(GisCoreError::InvalidArgument(
            "GeoPackage SRS id must be non-negative".into(),
        ));
    }
    if wkb.len() < 5 {
        return Err(GisCoreError::InvalidArgument(
            "WKB buffer has no complete geometry header".into(),
        ));
    }
    let bo = wkb[0];
    if bo != 0 && bo != 1 {
        return Err(GisCoreError::InvalidArgument(
            "WKB has an invalid byte order".into(),
        ));
    }
    let gtype_bytes: [u8; 4] = wkb[1..5].try_into().unwrap();
    let gtype = if bo == 1 {
        u32::from_le_bytes(gtype_bytes)
    } else {
        u32::from_be_bytes(gtype_bytes)
    };
    if gtype == 0 || (gtype & 0xe000_0000) != 0 {
        return Err(GisCoreError::InvalidArgument(
            "WKB uses an unsupported or extended geometry type for GeoPackage".into(),
        ));
    }
    let mut out = Vec::with_capacity(8 + wkb.len());
    out.extend_from_slice(b"GP");
    out.push(0u8); // version 0
    out.push(0x01 | if empty { 0x10 } else { 0x00 }); // little endian header
    out.extend_from_slice(&srs_id.to_le_bytes());
    out.extend_from_slice(wkb);
    Ok(out)
}

/// Detects SpatiaLite's native geometry BLOB header (`0x00`, endianness, ..., `0x7C`, ..., `0xFE`).
pub fn is_spatialite_geometry_blob(blob: &[u8]) -> bool {
    blob.len() >= 44
        && blob[0] == 0x00
        && (blob[1] == 0x00 || blob[1] == 0x01)
        && blob[38] == 0x7c
        && blob[blob.len() - 1] == 0xfe
}

#[derive(Clone, Copy)]
struct SpatiaLiteLayout {
    compressed: bool,
    dimension: u32,
    base_type: u32,
    ordinate_count: usize,
}

fn spatialite_layout_of(raw_type: u32) -> Result<SpatiaLiteLayout> {
    if raw_type < 1 {
        return Err(GisCoreError::InvalidArgument(format!(
            "SpatiaLite geometry class {raw_type} is invalid"
        )));
    }
    let compressed = raw_type >= 1_000_000;
    let code = if compressed { raw_type - 1_000_000 } else { raw_type };
    let dimension = code / 1000;
    let base_type = code % 1000;
    if !(1..=7).contains(&base_type) || dimension > 3 {
        return Err(GisCoreError::InvalidArgument(format!(
            "SpatiaLite geometry class {raw_type} is not supported"
        )));
    }
    let has_z = dimension == 1 || dimension == 3;
    let has_m = dimension == 2 || dimension == 3;
    Ok(SpatiaLiteLayout {
        compressed,
        dimension,
        base_type,
        ordinate_count: 2 + usize::from(has_z) + usize::from(has_m),
    })
}

fn normalize_wkb_type_for_spatialite(raw_type: u32) -> Result<(u32, u32)> {
    let has_z_flag = (raw_type & 0x8000_0000) != 0;
    let has_m_flag = (raw_type & 0x4000_0000) != 0;
    let mut base_type = raw_type & 0x1fff_ffff;
    let mut dimension = 0u32;
    if has_z_flag || has_m_flag {
        dimension = if has_z_flag {
            if has_m_flag { 3 } else { 1 }
        } else {
            2
        };
    } else if (1000..4000).contains(&base_type) {
        dimension = base_type / 1000;
        base_type -= dimension * 1000;
    }
    if !(1..=7).contains(&base_type) {
        return Err(GisCoreError::InvalidArgument(format!(
            "WKB geometry type {raw_type} is not supported for SpatiaLite conversion"
        )));
    }
    Ok((base_type, dimension))
}

fn sl_read_u32(bytes: &[u8], offset: &mut usize, le: bool) -> Result<u32> {
    if *offset + 4 > bytes.len() {
        return Err(GisCoreError::InvalidArgument("SpatiaLite geometry BLOB is truncated".into()));
    }
    let arr: [u8; 4] = bytes[*offset..*offset + 4].try_into().unwrap();
    *offset += 4;
    Ok(if le { u32::from_le_bytes(arr) } else { u32::from_be_bytes(arr) })
}

fn sl_read_f32(bytes: &[u8], offset: &mut usize, le: bool) -> Result<f32> {
    if *offset + 4 > bytes.len() {
        return Err(GisCoreError::InvalidArgument("SpatiaLite geometry BLOB is truncated".into()));
    }
    let arr: [u8; 4] = bytes[*offset..*offset + 4].try_into().unwrap();
    *offset += 4;
    Ok(if le { f32::from_le_bytes(arr) } else { f32::from_be_bytes(arr) })
}

fn sl_read_f64(bytes: &[u8], offset: &mut usize, le: bool) -> Result<f64> {
    if *offset + 8 > bytes.len() {
        return Err(GisCoreError::InvalidArgument("SpatiaLite geometry BLOB is truncated".into()));
    }
    let arr: [u8; 8] = bytes[*offset..*offset + 8].try_into().unwrap();
    *offset += 8;
    Ok(if le { f64::from_le_bytes(arr) } else { f64::from_be_bytes(arr) })
}

fn sl_read_coords(
    bytes: &[u8],
    offset: &mut usize,
    le: bool,
    count: usize,
    layout: SpatiaLiteLayout,
    geom_type: u32,
    out: &mut Vec<u8>,
) -> Result<()> {
    let use_delta = layout.compressed && (geom_type == 2 || geom_type == 3);
    let mut last = vec![0.0f64; layout.ordinate_count];
    for idx in 0..count {
        for axis in 0..layout.ordinate_count {
            let val = if use_delta && idx > 0 && idx + 1 < count {
                last[axis] + f64::from(sl_read_f32(bytes, offset, le)?)
            } else {
                sl_read_f64(bytes, offset, le)?
            };
            last[axis] = val;
            out.extend_from_slice(&val.to_le_bytes());
        }
    }
    Ok(())
}

fn sl_read_geom(
    bytes: &[u8],
    offset: &mut usize,
    le: bool,
    raw_type: u32,
    out: &mut Vec<u8>,
    depth: usize,
) -> Result<()> {
    if depth > 32 {
        return Err(GisCoreError::InvalidArgument(
            "SpatiaLite geometry nesting exceeds max depth".into(),
        ));
    }
    let layout = spatialite_layout_of(raw_type)?;
    match layout.base_type {
        1 => sl_read_coords(bytes, offset, le, 1, layout, 1, out)?,
        2 => {
            let count = sl_read_u32(bytes, offset, le)? as usize;
            let max_possible = (bytes.len().saturating_sub(*offset)) / (layout.ordinate_count * 4);
            if count > max_possible {
                return Err(GisCoreError::InvalidArgument(
                    "SpatiaLite geometry BLOB declares an invalid point count".into(),
                ));
            }
            out.extend_from_slice(&(count as u32).to_le_bytes());
            sl_read_coords(bytes, offset, le, count, layout, 2, out)?;
        }
        3 => {
            let ring_count = sl_read_u32(bytes, offset, le)? as usize;
            let max_rings = (bytes.len().saturating_sub(*offset)) / 4;
            if ring_count > max_rings {
                return Err(GisCoreError::InvalidArgument(
                    "SpatiaLite geometry BLOB declares an invalid ring count".into(),
                ));
            }
            out.extend_from_slice(&(ring_count as u32).to_le_bytes());
            for _ in 0..ring_count {
                let count = sl_read_u32(bytes, offset, le)? as usize;
                let max_pts = (bytes.len().saturating_sub(*offset)) / (layout.ordinate_count * 4);
                if count > max_pts {
                    return Err(GisCoreError::InvalidArgument(
                        "SpatiaLite geometry BLOB declares an invalid ring point count".into(),
                    ));
                }
                out.extend_from_slice(&(count as u32).to_le_bytes());
                sl_read_coords(bytes, offset, le, count, layout, 3, out)?;
            }
        }
        _ => {
            let count = sl_read_u32(bytes, offset, le)? as usize;
            let max_elems = (bytes.len().saturating_sub(*offset)) / 5;
            if count > max_elems {
                return Err(GisCoreError::InvalidArgument(
                    "SpatiaLite geometry BLOB declares an invalid element count".into(),
                ));
            }
            out.extend_from_slice(&(count as u32).to_le_bytes());
            for _ in 0..count {
                if *offset >= bytes.len() || bytes[*offset] != 0x69 {
                    return Err(GisCoreError::InvalidArgument(
                        "SpatiaLite geometry BLOB has an invalid element marker".into(),
                    ));
                }
                *offset += 1;
                let child_type = sl_read_u32(bytes, offset, le)?;
                let child_layout = spatialite_layout_of(child_type)?;
                out.push(1u8);
                out.extend_from_slice(&(child_layout.base_type + child_layout.dimension * 1000).to_le_bytes());
                sl_read_geom(bytes, offset, le, child_type, out, depth + 1)?;
            }
        }
    }
    Ok(())
}

/// Decodes a SpatiaLite-native geometry BLOB into standard WKB bytes and optional SRID.
pub fn decode_spatialite_geometry_wkb(blob: &[u8]) -> Result<(Vec<u8>, Option<i32>)> {
    if !is_spatialite_geometry_blob(blob) {
        return Err(GisCoreError::InvalidArgument(
            "SpatiaLite geometry BLOB has an invalid header".into(),
        ));
    }
    let le = blob[1] == 1;
    let srid_bytes: [u8; 4] = blob[2..6].try_into().unwrap();
    let srid = if le { i32::from_le_bytes(srid_bytes) } else { i32::from_be_bytes(srid_bytes) };
    let root_bytes: [u8; 4] = blob[39..43].try_into().unwrap();
    let root_raw = if le { u32::from_le_bytes(root_bytes) } else { u32::from_be_bytes(root_bytes) };
    let root_layout = spatialite_layout_of(root_raw)?;

    let mut out = Vec::with_capacity(blob.len());
    out.push(1u8);
    out.extend_from_slice(&(root_layout.base_type + root_layout.dimension * 1000).to_le_bytes());

    let mut offset = 43usize;
    sl_read_geom(blob, &mut offset, le, root_raw, &mut out, 0)?;
    if offset != blob.len() - 1 || blob[offset] != 0xfe {
        return Err(GisCoreError::InvalidArgument(
            "SpatiaLite geometry BLOB has trailing data or a missing end marker".into(),
        ));
    }
    Ok((out, if srid <= 0 { None } else { Some(srid) }))
}

/// Decodes a SpatiaLite geometry BLOB directly into GeoJSON + SRID + bbox.
pub fn decode_spatialite_geometry(blob: &[u8], simplify_tolerance: f64) -> Result<WkbParseResult> {
    let (wkb, srid) = decode_spatialite_geometry_wkb(blob)?;
    let mut parsed = parse_wkb_bytes(&wkb, simplify_tolerance)?;
    if parsed.srid.is_none() {
        parsed.srid = srid;
    }
    Ok(parsed)
}

fn sl_walk_wkb_to_body(
    wkb: &[u8],
    cursor: &mut usize,
    is_root: bool,
    root_class: &mut u32,
    mbr: &mut [f64; 4],
    body: &mut Vec<u8>,
    depth: usize,
) -> Result<()> {
    if depth > 32 {
        return Err(GisCoreError::InvalidArgument(
            "WKB geometry nesting exceeds max depth".into(),
        ));
    }
    if *cursor >= wkb.len() {
        return Err(GisCoreError::InvalidArgument(
            "SpatiaLite geometry conversion received truncated WKB".into(),
        ));
    }
    let bo = wkb[*cursor];
    *cursor += 1;
    let le = match bo {
        1 => true,
        0 => false,
        _ => {
            return Err(GisCoreError::InvalidArgument(format!(
                "Invalid WKB byte order: {bo}"
            )))
        }
    };
    let raw_type = sl_read_u32(wkb, cursor, le)?;
    // Skip EWKB SRID if present in raw_type
    if (raw_type & 0x2000_0000) != 0 {
        let _ = sl_read_u32(wkb, cursor, le)?;
    }
    let (base_type, dimension) = normalize_wkb_type_for_spatialite(raw_type)?;
    let has_z = dimension == 1 || dimension == 3;
    let has_m = dimension == 2 || dimension == 3;
    let ord_count = 2 + usize::from(has_z) + usize::from(has_m);
    let class_type = base_type + dimension * 1000;
    if is_root {
        *root_class = class_type;
    } else {
        body.push(0x69);
        body.extend_from_slice(&class_type.to_le_bytes());
    }

    let copy_point = |wkb: &[u8], cursor: &mut usize, body: &mut Vec<u8>, mbr: &mut [f64; 4]| -> Result<()> {
        let mut x = 0.0f64;
        let mut y = 0.0f64;
        for axis in 0..ord_count {
            let v = sl_read_f64(wkb, cursor, le)?;
            if axis == 0 { x = v; }
            if axis == 1 { y = v; }
            body.extend_from_slice(&v.to_le_bytes());
        }
        if x.is_finite() && y.is_finite() {
            if x < mbr[0] { mbr[0] = x; }
            if y < mbr[1] { mbr[1] = y; }
            if x > mbr[2] { mbr[2] = x; }
            if y > mbr[3] { mbr[3] = y; }
        }
        Ok(())
    };

    match base_type {
        1 => copy_point(wkb, cursor, body, mbr)?,
        2 => {
            let count = sl_read_u32(wkb, cursor, le)?;
            body.extend_from_slice(&count.to_le_bytes());
            for _ in 0..count {
                copy_point(wkb, cursor, body, mbr)?;
            }
        }
        3 => {
            let ring_count = sl_read_u32(wkb, cursor, le)?;
            body.extend_from_slice(&ring_count.to_le_bytes());
            for _ in 0..ring_count {
                let count = sl_read_u32(wkb, cursor, le)?;
                body.extend_from_slice(&count.to_le_bytes());
                for _ in 0..count {
                    copy_point(wkb, cursor, body, mbr)?;
                }
            }
        }
        _ => {
            let count = sl_read_u32(wkb, cursor, le)?;
            body.extend_from_slice(&count.to_le_bytes());
            for _ in 0..count {
                sl_walk_wkb_to_body(wkb, cursor, false, root_class, mbr, body, depth + 1)?;
            }
        }
    }
    Ok(())
}

/// Wraps standard WKB bytes in an uncompressed SpatiaLite geometry BLOB.
pub fn encode_spatialite_geometry(wkb: &[u8], srid: i32) -> Result<Vec<u8>> {
    if srid < 0 {
        return Err(GisCoreError::InvalidArgument(
            "SpatiaLite SRID must be non-negative".into(),
        ));
    }
    let mut cursor = 0usize;
    let mut root_class = 0u32;
    let mut mbr = [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY];
    let mut body = Vec::with_capacity(wkb.len());
    sl_walk_wkb_to_body(wkb, &mut cursor, true, &mut root_class, &mut mbr, &mut body, 0)?;
    if cursor != wkb.len() {
        return Err(GisCoreError::InvalidArgument(
            "SpatiaLite geometry conversion received trailing WKB bytes".into(),
        ));
    }
    let env = if mbr[0].is_finite() && mbr[1].is_finite() && mbr[2].is_finite() && mbr[3].is_finite() {
        mbr
    } else {
        [0.0, 0.0, 0.0, 0.0]
    };

    let mut out = Vec::with_capacity(43 + body.len() + 1);
    out.push(0x00);
    out.push(0x01); // little endian
    out.extend_from_slice(&srid.to_le_bytes());
    for v in env {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.push(0x7c);
    out.extend_from_slice(&root_class.to_le_bytes());
    out.extend_from_slice(&body);
    out.push(0xfe);
    Ok(out)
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

    #[test]
    fn roundtrips_geojson_wkb_geopackage_and_spatialite() {
        let poly = json!({
            "type": "Polygon",
            "coordinates": [[[116.3, 39.9], [116.4, 39.9], [116.4, 40.0], [116.3, 40.0], [116.3, 39.9]]]
        });
        let wkb = geojson_geometry_to_wkb(&poly).unwrap();
        let hex = geojson_geometry_to_wkb_hex(&poly).unwrap();
        assert_eq!(hex, encode_hex(&wkb));

        let parsed = parse_wkb_bytes(&wkb, 0.0).unwrap();
        assert_eq!(parsed.geometry, poly);

        let gpkg_blob = encode_geopackage_geometry(&wkb, 4326, false).unwrap();
        assert_eq!(&gpkg_blob[0..2], b"GP");
        let gpkg_decoded = decode_geopackage_geometry(&gpkg_blob, 0.0).unwrap();
        assert_eq!(gpkg_decoded.srid, Some(4326));
        assert_eq!(gpkg_decoded.geometry, poly);

        let sl_blob = encode_spatialite_geometry(&wkb, 4326).unwrap();
        assert!(is_spatialite_geometry_blob(&sl_blob));
        let sl_decoded = decode_spatialite_geometry(&sl_blob, 0.0).unwrap();
        assert_eq!(sl_decoded.srid, Some(4326));
        assert_eq!(sl_decoded.geometry, poly);

        // Also verify 3D LineString
        let line3d = json!({
            "type": "LineString",
            "coordinates": [[10.0, 20.0, 5.5], [11.0, 21.0, 6.5]]
        });
        let line_wkb = geojson_geometry_to_wkb(&line3d).unwrap();
        let line_parsed = parse_wkb_bytes(&line_wkb, 0.0).unwrap();
        assert!(line_parsed.has_z);
        assert_eq!(line_parsed.geometry, line3d);
    }
}
