//! Pure-Rust, zero-dependency Mapbox Vector Tile (MVT v2.1) protobuf decoder.
//!
//! Decodes `ST_AsMVT` / `.mvt` / `.pbf` payloads from PostgreSQL bytea hex (`\x...`),
//! `0x...`, raw hex strings, JSON byte arrays, or `{"type":"Buffer","data":[...]}`
//! into GeoJSON geometries and feature property maps.

use std::borrow::Cow;
use std::io::Read;

use flate2::read::GzDecoder;
use serde_json::{json, Map, Value};

#[derive(Debug, Clone)]
pub struct MvtFeature {
    #[allow(dead_code)]
    pub layer_name: String,
    pub geometry: Value,
    pub properties: Map<String, Value>,
}

#[derive(Debug, Clone)]
pub struct MvtTile {
    pub layers: Vec<String>,
    pub features: Vec<MvtFeature>,
}

/// Extract optional `(z, x, y)` tile coordinates from SQL text such as
/// `ST_TileEnvelope(12, 3368, 1672)` or `ST_MakeEnvelope(xmin, ymin, xmax, ymax, 3857)`.
pub fn extract_zxy_from_sql(sql: &str) -> Option<(u32, u32, u32)> {
    let lower = sql.to_ascii_lowercase();
    if let Some(pos) = lower.find("st_tileenvelope") {
        let rest = &lower[pos + "st_tileenvelope".len()..];
        if let Some(open) = rest.find('(') {
            let after = &rest[open + 1..];
            if let Some(close) = after.find(')') {
                let args: Vec<&str> = after[..close].split(',').map(|s| s.trim()).collect();
                if args.len() >= 3 {
                    if let (Ok(z), Ok(x), Ok(y)) = (
                        args[0].parse::<u32>(),
                        args[1].parse::<u32>(),
                        args[2].parse::<u32>(),
                    ) {
                        if z <= 24 {
                            return Some((z, x, y));
                        }
                    }
                }
            }
        }
    }
    // Fallback: parse ST_MakeEnvelope(xmin, ymin, xmax, ymax, 3857|4326) and infer XYZ tile
    const HALF_WORLD: f64 = 20037508.342789244;
    let mut search_from = 0usize;
    let mut fallback_4326: Option<(f64, f64, f64, f64)> = None;
    let mut env_3857: Option<(f64, f64, f64, f64)> = None;
    while let Some(rel) = lower[search_from..].find("st_makeenvelope") {
        let pos = search_from + rel + "st_makeenvelope".len();
        search_from = pos;
        let rest = &lower[pos..];
        let Some(open) = rest.find('(') else { continue };
        let after = &rest[open + 1..];
        let Some(close) = after.find(')') else { continue };
        let args: Vec<&str> = after[..close].split(',').map(|s| s.trim()).collect();
        if args.len() < 4 {
            continue;
        }
        let (Ok(x1), Ok(y1), Ok(x2), Ok(y2)) = (
            args[0].parse::<f64>(),
            args[1].parse::<f64>(),
            args[2].parse::<f64>(),
            args[3].parse::<f64>(),
        ) else {
            continue;
        };
        let srid = args.get(4).and_then(|s| s.parse::<i32>().ok());
        let (min_x, max_x) = (x1.min(x2), x1.max(x2));
        let (min_y, max_y) = (y1.min(y2), y1.max(y2));
        if max_x <= min_x || max_y <= min_y {
            continue;
        }
        let is_3857 = matches!(srid, Some(3857 | 900913 | 3785))
            || (srid.is_none() && (max_x.abs() > 180.0 || max_y.abs() > 90.0));
        if is_3857 {
            env_3857 = Some((min_x, min_y, max_x, max_y));
            break;
        }
        let is_4326 = matches!(srid, Some(4326 | 4490))
            || (srid.is_none() && min_x.abs() <= 180.0 && max_x.abs() <= 180.0 && min_y.abs() <= 90.0 && max_y.abs() <= 90.0);
        if is_4326 && fallback_4326.is_none() {
            let to_m = |lon: f64, lat: f64| -> (f64, f64) {
                let clat = lat.clamp(-85.0511287798066, 85.0511287798066);
                let mx = lon * HALF_WORLD / 180.0;
                let my = (std::f64::consts::FRAC_PI_4 + clat.to_radians() / 2.0).tan().ln() * HALF_WORLD / std::f64::consts::PI;
                (mx, my)
            };
            let (mx1, my1) = to_m(min_x, min_y);
            let (mx2, my2) = to_m(max_x, max_y);
            fallback_4326 = Some((mx1.min(mx2), my1.min(my2), mx1.max(mx2), my1.max(my2)));
        }
    }
    if let Some((min_x, min_y, max_x, max_y)) = env_3857.or(fallback_4326) {
        let world = HALF_WORLD * 2.0;
        let span_x = max_x - min_x;
        let span_y = max_y - min_y;
        let z_f = (world / span_x).log2().round();
        if z_f >= 0.0 && z_f <= 22.0 {
            let z = z_f as u32;
            let tile_span = world / (1u64 << z) as f64;
            if ((span_x - tile_span).abs() / tile_span <= 0.05)
                && ((span_y - tile_span).abs() / tile_span <= 0.05)
            {
                let cx = (min_x + max_x) / 2.0;
                let cy = (min_y + max_y) / 2.0;
                let x = ((cx + HALF_WORLD) / tile_span).floor();
                let y = ((HALF_WORLD - cy) / tile_span).floor();
                let max_idx = (1u64 << z) as f64;
                if x >= 0.0 && y >= 0.0 && x < max_idx && y < max_idx {
                    return Some((z, x as u32, y as u32));
                }
            }
        }
    }
    None
}

/// Read `(z, x, y)` tile coordinates directly from a result row when present
/// (supports `z`/`zoom`/`zoom_level`, `x`/`tile_x`/`tile_column`, `y`/`tile_y`/`tile_row`, case-insensitive;
/// automatically converts MBTiles TMS-origin `tile_row` to Google XYZ).
pub fn read_row_tile_zxy(row: &Map<String, Value>) -> Option<(u32, u32, u32)> {
    let find_u32 = |names: &[&str]| -> Option<(String, u32)> {
        for (k, v) in row {
            let kl = k.to_ascii_lowercase();
            if names.contains(&kl.as_str()) {
                if let Some(n) = v.as_u64() {
                    return u32::try_from(n).ok().map(|v| (kl, v));
                }
                if let Some(s) = v.as_str() {
                    if let Ok(n) = s.trim().parse::<u32>() {
                        return Some((kl, n));
                    }
                }
            }
        }
        None
    };
    let (zk, z) = find_u32(&["z", "zoom", "tile_z", "tile_zoom", "zoom_level"])?;
    let (xk, x) = find_u32(&["x", "tile_x", "col", "tile_col", "tile_column"])?;
    let (yk, y_raw) = find_u32(&["y", "tile_y", "row", "tile_row"])?;
    if z > 22 {
        return None;
    }
    let max = 1u64 << z;
    if (x as u64) >= max || (y_raw as u64) >= max {
        return None;
    }
    let is_mbtiles_tms = zk == "zoom_level" && xk == "tile_column" && yk == "tile_row";
    let y = if is_mbtiles_tms {
        (max - 1 - y_raw as u64) as u32
    } else {
        y_raw
    };
    Some((z, x, y))
}

fn maybe_decompress_gzip(data: &[u8]) -> Result<Cow<'_, [u8]>, String> {
    if data.len() >= 2 && data[0] == 0x1F && data[1] == 0x8B {
        let mut decoder = GzDecoder::new(data);
        let mut out = Vec::new();
        decoder
            .read_to_end(&mut out)
            .map_err(|e| format!("MVT Gzip 解压失败: {e}"))?;
        Ok(Cow::Owned(out))
    } else {
        Ok(Cow::Borrowed(data))
    }
}

/// Try extracting raw binary bytes from a JSON cell value returned by a DB driver.
pub fn extract_bytes_from_value(val: &Value) -> Option<Vec<u8>> {
    match val {
        Value::String(s) => {
            let t = s.trim();
            if t.is_empty() {
                return None;
            }
            let hex_str = if let Some(stripped) = t.strip_prefix("\\x").or_else(|| t.strip_prefix("\\X")) {
                stripped
            } else if let Some(stripped) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
                stripped
            } else {
                t
            };
            if hex_str.len() >= 8 && hex_str.len() % 2 == 0 && hex_str.bytes().all(|b| b.is_ascii_hexdigit()) {
                return hex_decode(hex_str);
            }
            None
        }
        Value::Array(arr) => {
            if arr.len() < 4 {
                return None;
            }
            let mut out = Vec::with_capacity(arr.len());
            for item in arr {
                let n = item.as_u64()?;
                if n > 255 {
                    return None;
                }
                out.push(n as u8);
            }
            Some(out)
        }
        Value::Object(obj) => {
            if obj.get("type").and_then(|v| v.as_str()) == Some("Buffer") {
                if let Some(data) = obj.get("data") {
                    return extract_bytes_from_value(data);
                }
            }
            None
        }
        _ => None,
    }
}

fn hex_decode(s: &str) -> Option<Vec<u8>> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / 2);
    let hex_val = |b: u8| -> Option<u8> {
        match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'a'..=b'f' => Some(b - b'a' + 10),
            b'A'..=b'F' => Some(b - b'A' + 10),
            _ => None,
        }
    };
    let mut i = 0;
    while i + 1 < bytes.len() {
        let hi = hex_val(bytes[i])?;
        let lo = hex_val(bytes[i + 1])?;
        out.push((hi << 4) | lo);
        i += 2;
    }
    Some(out)
}

/// Fast heuristic check whether a DB cell value looks like a valid MVT protobuf tile.
pub fn is_mvt_value(val: &Value) -> bool {
    let Some(bytes) = extract_bytes_from_value(val) else {
        return false;
    };
    // Avoid confusing EWKB/WKB geometries (byte order 0 or 1 at byte 0).
    if bytes.is_empty() || bytes[0] == 0x00 || bytes[0] == 0x01 {
        return false;
    }
    // Accept gzip-compressed MVT (0x1F 0x8B) or raw MVT Tile field 3 (0x1A).
    let is_gzip = bytes.len() >= 2 && bytes[0] == 0x1F && bytes[1] == 0x8B;
    if !is_gzip && bytes[0] != 0x1A {
        return false;
    }
    decode_mvt(&bytes, None).is_ok_and(|t| !t.layers.is_empty())
}

/// Decode a binary MVT v2.1 protobuf payload (raw or gzip-compressed) into GeoJSON features.
/// When `zxy` is provided, coordinates are inverse-projected to EPSG:4326 lon/lat;
/// otherwise they are normalized into local `[0..1]` space (Y flipped north-up).
pub fn decode_mvt(data: &[u8], zxy: Option<(u32, u32, u32)>) -> Result<MvtTile, String> {
    let raw = maybe_decompress_gzip(data)?;
    let mut r = PbReader::new(&raw);
    let mut layers = Vec::new();
    let mut features = Vec::new();

    while !r.eof() {
        let (field_num, wire_type) = r.read_tag()?;
        if field_num == 3 && wire_type == 2 {
            let layer_bytes = r.read_bytes()?;
            let (lname, mut lfeats) = decode_layer(layer_bytes, zxy)?;
            layers.push(lname);
            features.append(&mut lfeats);
        } else {
            r.skip_field(wire_type)?;
        }
    }

    if layers.is_empty() {
        return Err("未在 PBF 数据中找到有效的 MVT 图层".into());
    }
    Ok(MvtTile { layers, features })
}

/// Convenience helper: decode directly from a database cell JSON value.
pub fn decode_mvt_from_value(val: &Value, zxy: Option<(u32, u32, u32)>) -> Option<MvtTile> {
    let bytes = extract_bytes_from_value(val)?;
    decode_mvt(&bytes, zxy).ok()
}

fn decode_layer(data: &[u8], zxy: Option<(u32, u32, u32)>) -> Result<(String, Vec<MvtFeature>), String> {
    let mut r = PbReader::new(data);
    let mut name = String::new();
    let mut extent: u32 = 4096;
    let mut keys: Vec<String> = Vec::new();
    let mut values: Vec<Value> = Vec::new();
    let mut raw_features: Vec<&[u8]> = Vec::new();

    while !r.eof() {
        let (field_num, wire_type) = r.read_tag()?;
        match (field_num, wire_type) {
            (1, 2) => {
                let b = r.read_bytes()?;
                name = String::from_utf8_lossy(b).into_owned();
            }
            (2, 2) => {
                raw_features.push(r.read_bytes()?);
            }
            (3, 2) => {
                let b = r.read_bytes()?;
                keys.push(String::from_utf8_lossy(b).into_owned());
            }
            (4, 2) => {
                let b = r.read_bytes()?;
                values.push(decode_value(b)?);
            }
            (5, 0) => {
                let e = r.read_varint()? as u32;
                if e > 0 {
                    extent = e;
                }
            }
            (15, 0) => {
                let _version = r.read_varint()?;
            }
            _ => r.skip_field(wire_type)?,
        }
    }

    let extent_f = extent as f64;
    let mut out = Vec::with_capacity(raw_features.len());
    for fb in raw_features {
        if let Some(feat) = decode_feature(fb, &name, &keys, &values, extent_f, zxy)? {
            out.push(feat);
        }
    }
    Ok((name, out))
}

fn decode_value(data: &[u8]) -> Result<Value, String> {
    let mut r = PbReader::new(data);
    let mut out = Value::Null;
    while !r.eof() {
        let (field_num, wire_type) = r.read_tag()?;
        match (field_num, wire_type) {
            (1, 2) => {
                let b = r.read_bytes()?;
                out = Value::String(String::from_utf8_lossy(b).into_owned());
            }
            (2, 5) => {
                let v = r.read_fixed32()?;
                let f = f32::from_bits(v) as f64;
                out = serde_json::Number::from_f64(f).map(Value::Number).unwrap_or(Value::Null);
            }
            (3, 1) => {
                let v = r.read_fixed64()?;
                let f = f64::from_bits(v);
                out = serde_json::Number::from_f64(f).map(Value::Number).unwrap_or(Value::Null);
            }
            (4, 0) => {
                let v = r.read_varint()? as i64;
                out = Value::Number(v.into());
            }
            (5, 0) => {
                let v = r.read_varint()?;
                out = Value::Number(v.into());
            }
            (6, 0) => {
                let v = zigzag_decode_i64(r.read_varint()?);
                out = Value::Number(v.into());
            }
            (7, 0) => {
                let v = r.read_varint()? != 0;
                out = Value::Bool(v);
            }
            _ => r.skip_field(wire_type)?,
        }
    }
    Ok(out)
}

fn decode_feature(
    data: &[u8],
    layer_name: &str,
    keys: &[String],
    values: &[Value],
    extent: f64,
    zxy: Option<(u32, u32, u32)>,
) -> Result<Option<MvtFeature>, String> {
    let mut r = PbReader::new(data);
    let mut id: Option<u64> = None;
    let mut tags: Vec<u32> = Vec::new();
    let mut geom_type: u32 = 0;
    let mut geom_cmds: Vec<u32> = Vec::new();

    while !r.eof() {
        let (field_num, wire_type) = r.read_tag()?;
        match (field_num, wire_type) {
            (1, 0) => id = Some(r.read_varint()?),
            (2, 2) => {
                let b = r.read_bytes()?;
                read_packed_varints(b, &mut tags)?;
            }
            (2, 0) => tags.push(r.read_varint()? as u32),
            (3, 0) => geom_type = r.read_varint()? as u32,
            (4, 2) => {
                let b = r.read_bytes()?;
                read_packed_varints(b, &mut geom_cmds)?;
            }
            (4, 0) => geom_cmds.push(r.read_varint()? as u32),
            _ => r.skip_field(wire_type)?,
        }
    }

    let geometry = match decode_geometry(geom_type, &geom_cmds, extent, zxy) {
        Some(g) => g,
        None => return Ok(None),
    };

    let mut props = Map::new();
    if !layer_name.is_empty() {
        props.insert("_layer".into(), Value::String(layer_name.to_string()));
    }
    if let Some(fid) = id {
        props.insert("_id".into(), Value::Number(fid.into()));
    }
    if let Some((z, x, y)) = zxy {
        props.insert("_tile".into(), Value::String(format!("{z}/{x}/{y}")));
    }
    let mut i = 0;
    while i + 1 < tags.len() {
        let ki = tags[i] as usize;
        let vi = tags[i + 1] as usize;
        if let (Some(k), Some(v)) = (keys.get(ki), values.get(vi)) {
            props.insert(k.clone(), v.clone());
        }
        i += 2;
    }

    Ok(Some(MvtFeature {
        layer_name: layer_name.to_string(),
        geometry,
        properties: props,
    }))
}

fn project_pt(gx: i64, gy: i64, extent: f64, zxy: Option<(u32, u32, u32)>) -> [f64; 2] {
    if let Some((z, x, y)) = zxy {
        let n = (1u64 << z.min(30)) as f64;
        let lon = (x as f64 + gx as f64 / extent) / n * 360.0 - 180.0;
        let lat_rad = (std::f64::consts::PI * (1.0 - 2.0 * (y as f64 + gy as f64 / extent) / n))
            .sinh()
            .atan();
        [lon, lat_rad.to_degrees()]
    } else {
        // Local normalized tile space, Y flipped north-up
        [gx as f64 / extent, 1.0 - gy as f64 / extent]
    }
}

fn signed_area(ring: &[[f64; 2]]) -> f64 {
    if ring.len() < 3 {
        return 0.0;
    }
    let mut sum = 0.0;
    for i in 0..ring.len() {
        let p1 = ring[i];
        let p2 = ring[(i + 1) % ring.len()];
        sum += p1[0] * p2[1] - p2[0] * p1[1];
    }
    sum * 0.5
}

fn decode_geometry(
    geom_type: u32,
    cmds: &[u32],
    extent: f64,
    zxy: Option<(u32, u32, u32)>,
) -> Option<Value> {
    let mut i = 0usize;
    let mut cx: i64 = 0;
    let mut cy: i64 = 0;
    let mut parts: Vec<Vec<[f64; 2]>> = Vec::new();
    let mut current: Vec<[f64; 2]> = Vec::new();

    while i < cmds.len() {
        let cmd_int = cmds[i];
        i += 1;
        let cmd_id = cmd_int & 0x7;
        let count = (cmd_int >> 3) as usize;
        match cmd_id {
            1 => {
                // MoveTo
                if !current.is_empty() {
                    parts.push(std::mem::take(&mut current));
                }
                for _ in 0..count {
                    if i + 1 >= cmds.len() {
                        break;
                    }
                    cx += zigzag_decode_i32(cmds[i]) as i64;
                    cy += zigzag_decode_i32(cmds[i + 1]) as i64;
                    i += 2;
                    let pt = project_pt(cx, cy, extent, zxy);
                    if geom_type == 1 {
                        parts.push(vec![pt]);
                    } else {
                        current.push(pt);
                    }
                }
            }
            2 => {
                // LineTo
                for _ in 0..count {
                    if i + 1 >= cmds.len() {
                        break;
                    }
                    cx += zigzag_decode_i32(cmds[i]) as i64;
                    cy += zigzag_decode_i32(cmds[i + 1]) as i64;
                    i += 2;
                    current.push(project_pt(cx, cy, extent, zxy));
                }
            }
            7 => {
                // ClosePath
                if let Some(&first) = current.first() {
                    if current.last() != Some(&first) {
                        current.push(first);
                    }
                }
                if !current.is_empty() {
                    parts.push(std::mem::take(&mut current));
                }
            }
            _ => break,
        }
    }
    if !current.is_empty() {
        parts.push(current);
    }

    match geom_type {
        1 => {
            // POINT
            let pts: Vec<[f64; 2]> = parts.into_iter().filter_map(|p| p.into_iter().next()).collect();
            if pts.is_empty() {
                None
            } else if pts.len() == 1 {
                Some(json!({ "type": "Point", "coordinates": pts[0] }))
            } else {
                Some(json!({ "type": "MultiPoint", "coordinates": pts }))
            }
        }
        2 => {
            // LINESTRING
            let lines: Vec<Vec<[f64; 2]>> = parts.into_iter().filter(|l| l.len() >= 2).collect();
            if lines.is_empty() {
                None
            } else if lines.len() == 1 {
                Some(json!({ "type": "LineString", "coordinates": lines[0] }))
            } else {
                Some(json!({ "type": "MultiLineString", "coordinates": lines }))
            }
        }
        3 => {
            // POLYGON: exterior rings have positive CCW area after Y-flip (north-up)
            let mut polygons: Vec<Vec<Vec<[f64; 2]>>> = Vec::new();
            for mut ring in parts {
                if ring.len() < 3 {
                    continue;
                }
                if ring.first() != ring.last() {
                    ring.push(ring[0]);
                }
                let area = signed_area(&ring);
                if polygons.is_empty() || area > 0.0 {
                    polygons.push(vec![ring]);
                } else if let Some(last_poly) = polygons.last_mut() {
                    last_poly.push(ring);
                }
            }
            if polygons.is_empty() {
                None
            } else if polygons.len() == 1 {
                Some(json!({ "type": "Polygon", "coordinates": polygons.into_iter().next().unwrap() }))
            } else {
                Some(json!({ "type": "MultiPolygon", "coordinates": polygons }))
            }
        }
        _ => None,
    }
}

#[inline]
fn zigzag_decode_i32(v: u32) -> i32 {
    ((v >> 1) as i32) ^ (-((v & 1) as i32))
}

#[inline]
fn zigzag_decode_i64(v: u64) -> i64 {
    ((v >> 1) as i64) ^ (-((v & 1) as i64))
}

fn read_packed_varints(data: &[u8], out: &mut Vec<u32>) -> Result<(), String> {
    let mut r = PbReader::new(data);
    while !r.eof() {
        out.push(r.read_varint()? as u32);
    }
    Ok(())
}

struct PbReader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> PbReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn eof(&self) -> bool {
        self.pos >= self.data.len()
    }

    fn read_varint(&mut self) -> Result<u64, String> {
        let mut result: u64 = 0;
        let mut shift = 0;
        while self.pos < self.data.len() {
            let byte = self.data[self.pos];
            self.pos += 1;
            result |= ((byte & 0x7F) as u64) << shift;
            if (byte & 0x80) == 0 {
                return Ok(result);
            }
            shift += 7;
            if shift >= 64 {
                return Err("Protobuf varint 溢出".into());
            }
        }
        Err("Protobuf 数据意外截断".into())
    }

    fn read_tag(&mut self) -> Result<(u32, u32), String> {
        let tag = self.read_varint()? as u32;
        Ok((tag >> 3, tag & 0x7))
    }

    fn read_bytes(&mut self) -> Result<&'a [u8], String> {
        let len = self.read_varint()? as usize;
        if self.pos + len > self.data.len() {
            return Err("Protobuf 字节段越界".into());
        }
        let slice = &self.data[self.pos..self.pos + len];
        self.pos += len;
        Ok(slice)
    }

    fn read_fixed32(&mut self) -> Result<u32, String> {
        if self.pos + 4 > self.data.len() {
            return Err("Protobuf fixed32 越界".into());
        }
        let v = u32::from_le_bytes(self.data[self.pos..self.pos + 4].try_into().unwrap());
        self.pos += 4;
        Ok(v)
    }

    fn read_fixed64(&mut self) -> Result<u64, String> {
        if self.pos + 8 > self.data.len() {
            return Err("Protobuf fixed64 越界".into());
        }
        let v = u64::from_le_bytes(self.data[self.pos..self.pos + 8].try_into().unwrap());
        self.pos += 8;
        Ok(v)
    }

    fn skip_field(&mut self, wire_type: u32) -> Result<(), String> {
        match wire_type {
            0 => {
                let _ = self.read_varint()?;
            }
            1 => {
                let _ = self.read_fixed64()?;
            }
            2 => {
                let _ = self.read_bytes()?;
            }
            5 => {
                let _ = self.read_fixed32()?;
            }
            _ => return Err(format!("不支持的 Protobuf wire type: {wire_type}")),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn enc_varint(mut v: u64, out: &mut Vec<u8>) {
        loop {
            let mut b = (v & 0x7F) as u8;
            v >>= 7;
            if v != 0 {
                b |= 0x80;
            }
            out.push(b);
            if v == 0 {
                break;
            }
        }
    }

    fn enc_zigzag(v: i32) -> u64 {
        ((v << 1) ^ (v >> 31)) as u32 as u64
    }

    fn enc_bytes_field(field_num: u64, payload: &[u8], out: &mut Vec<u8>) {
        enc_varint((field_num << 3) | 2, out);
        enc_varint(payload.len() as u64, out);
        out.extend_from_slice(payload);
    }

    #[test]
    fn decode_mvt_point_and_properties() {
        let mut val_bytes = Vec::new();
        enc_bytes_field(1, b"Chengdu", &mut val_bytes);

        let mut geom = Vec::new();
        // MoveTo(1): dx=2048, dy=2048
        enc_varint((1 << 3) | 1, &mut geom);
        enc_varint(enc_zigzag(2048), &mut geom);
        enc_varint(enc_zigzag(2048), &mut geom);

        let mut tags = Vec::new();
        enc_varint(0, &mut tags);
        enc_varint(0, &mut tags);

        let mut feat = Vec::new();
        enc_varint((1 << 3) | 0, &mut feat);
        enc_varint(42, &mut feat);
        enc_bytes_field(2, &tags, &mut feat);
        enc_varint((3 << 3) | 0, &mut feat);
        enc_varint(1, &mut feat); // POINT
        enc_bytes_field(4, &geom, &mut feat);

        let mut layer = Vec::new();
        enc_varint((15 << 3) | 0, &mut layer);
        enc_varint(2, &mut layer);
        enc_bytes_field(1, b"cities", &mut layer);
        enc_bytes_field(2, &feat, &mut layer);
        enc_bytes_field(3, b"name", &mut layer);
        enc_bytes_field(4, &val_bytes, &mut layer);
        enc_varint((5 << 3) | 0, &mut layer);
        enc_varint(4096, &mut layer);

        let mut tile = Vec::new();
        enc_bytes_field(3, &layer, &mut tile);

        let decoded = decode_mvt(&tile, Some((10, 809, 419))).expect("should decode mvt");
        assert_eq!(decoded.layers, vec!["cities"]);
        assert_eq!(decoded.features.len(), 1);
        let f = &decoded.features[0];
        assert_eq!(f.properties.get("name").and_then(|v| v.as_str()), Some("Chengdu"));
        assert_eq!(f.properties.get("_layer").and_then(|v| v.as_str()), Some("cities"));
        assert_eq!(f.geometry.get("type").and_then(|v| v.as_str()), Some("Point"));
        let coords = f.geometry.get("coordinates").unwrap().as_array().unwrap();
        let lon = coords[0].as_f64().unwrap();
        let lat = coords[1].as_f64().unwrap();
        assert!((104.0..105.0).contains(&lon), "lon={lon}");
        assert!((30.0..32.0).contains(&lat), "lat={lat}");
    }

    #[test]
    fn extract_zxy_from_tileenvelope_sql() {
        let sql = "SELECT ST_AsMVT(q) FROM (SELECT ST_AsMVTGeom(geom, ST_TileEnvelope(12, 3368, 1672))) q;";
        assert_eq!(extract_zxy_from_sql(sql), Some((12, 3368, 1672)));
    }

    #[test]
    fn decode_gzip_compressed_mvt_tile() {
        use flate2::{write::GzEncoder, Compression};
        use std::io::Write;

        let mut geom = Vec::new();
        enc_varint((1 << 3) | 1, &mut geom);
        enc_varint(enc_zigzag(1024), &mut geom);
        enc_varint(enc_zigzag(1024), &mut geom);

        let mut feat = Vec::new();
        enc_varint((3 << 3) | 0, &mut feat);
        enc_varint(1, &mut feat);
        enc_bytes_field(4, &geom, &mut feat);

        let mut layer = Vec::new();
        enc_varint((15 << 3) | 0, &mut layer);
        enc_varint(2, &mut layer);
        enc_bytes_field(1, b"gz_layer", &mut layer);
        enc_bytes_field(2, &feat, &mut layer);
        enc_varint((5 << 3) | 0, &mut layer);
        enc_varint(4096, &mut layer);

        let mut tile = Vec::new();
        enc_bytes_field(3, &layer, &mut tile);

        let mut enc = GzEncoder::new(Vec::new(), Compression::fast());
        enc.write_all(&tile).unwrap();
        let gz = enc.finish().unwrap();

        let decoded = decode_mvt(&gz, Some((5, 26, 13))).expect("gzip mvt should decode");
        assert_eq!(decoded.layers, vec!["gz_layer"]);
        assert_eq!(
            decoded.features[0].properties.get("_tile").and_then(|v| v.as_str()),
            Some("5/26/13")
        );
    }

    #[test]
    fn read_row_zxy_from_columns() {
        let mut row = Map::new();
        row.insert("z".into(), json!(10));
        row.insert("x".into(), json!(809));
        row.insert("y".into(), json!(419));
        assert_eq!(read_row_tile_zxy(&row), Some((10, 809, 419)));
    }

    #[test]
    fn live_postgis_st_asmvt_decodes_layer_and_features() {
        let mut env = std::collections::BTreeMap::new();
        for path in ["docker/.env", "../docker/.env", "../../docker/.env", "../../../docker/.env"] {
            if let Ok(content) = std::fs::read_to_string(path) {
                for line in content.lines() {
                    let text = line.trim();
                    if text.is_empty() || text.starts_with('#') {
                        continue;
                    }
                    if let Some((k, v)) = text.split_once('=') {
                        env.insert(k.trim().to_string(), v.trim().to_string());
                    }
                }
                break;
            }
        }
        if env.is_empty() {
            eprintln!("skip: docker/.env not found");
            return;
        }
        let now = chrono::Utc::now();
        let pg = storage_core::ConnectionProfile {
            id: "live-pg-mvt".into(),
            name: "live-pg-mvt".into(),
            engine: storage_core::DatabaseEngine::Postgres,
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
        };
        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        rt.block_on(async move {
            let sql = r#"SELECT encode(ST_AsMVT(q, 'cities', 4096, 'geom'), 'hex') AS mvt FROM (SELECT 1 AS id, 'Chengdu' AS name, ST_AsMVTGeom(ST_SetSRID(ST_MakePoint(0, 0), 3857), ST_TileEnvelope(0, 0, 0), 4096, 0, true) AS geom) q"#;
            let qr = db_core::execute_query(&pg, sql, 10).await.expect("ST_AsMVT query");
            let cell = qr.rows[0].get("mvt").expect("mvt column");
            assert!(is_mvt_value(cell), "cell={cell}");
            let tile = decode_mvt_from_value(cell, Some((0, 0, 0))).expect("decode ST_AsMVT tile");
            assert_eq!(tile.layers, vec!["cities"]);
            assert_eq!(tile.features.len(), 1);
            let feature = &tile.features[0];
            assert_eq!(feature.layer_name, "cities");
            assert_eq!(feature.properties.get("name").and_then(|v| v.as_str()), Some("Chengdu"));
            assert_eq!(feature.geometry.get("type").and_then(|v| v.as_str()), Some("Point"));
            assert_eq!(extract_zxy_from_sql(sql), Some((0, 0, 0)));
        });
    }
}
