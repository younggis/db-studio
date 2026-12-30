//! Oracle async adapter powered by pure-Rust `oracle-rs` (TNS/TTC Thin Mode).
//!
//! Zero OCI / ODPI-C / Oracle Instant Client DLL dependencies required.

use std::time::Instant;

use oracle_rs::{Config, Connection, LobData, LobValue, Value as OraVal};
use serde_json::{Map, Number, Value};
use storage_core::ConnectionProfile;

use crate::{ColumnInfo, DbError, QueryPreviewMeta, QueryResult, Result, TableInfo, PREVIEW_MAX_BYTES};

pub(crate) async fn connect_oracle(profile: &ConnectionProfile) -> Result<Connection> {
    let host = profile.host.as_deref().unwrap_or("127.0.0.1");
    let port = profile.port.unwrap_or(1521);
    let service = profile
        .service_name
        .as_deref()
        .filter(|s| !s.is_empty())
        .or(profile.database.as_deref())
        .unwrap_or("FREEPDB1");
    let user = profile.user.as_deref().unwrap_or("system");
    let pass = profile.password.as_deref().unwrap_or("");

    let config = Config::new(host, port, service, user, pass);
    Connection::connect_with_config(config)
        .await
        .map_err(|e| DbError::Connection(format!("Oracle connect failed: {e}")))
}

fn bytes_to_hex_preview(bytes: &[u8], max_bytes: usize) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let cap = bytes.len().min(max_bytes);
    let mut out = String::with_capacity(2 + cap * 2 + 16);
    out.push_str("0x");
    for &b in &bytes[..cap] {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    if bytes.len() > max_bytes {
        out.push_str(&format!("...({} bytes)", bytes.len()));
    }
    out
}

/// Decode an Oracle NUMBER raw byte slice (same wire format as `oracle-rs`) to `f64`.
fn decode_oracle_number_f64(bytes: &[u8]) -> Option<f64> {
    if bytes.is_empty() {
        return None;
    }
    // Zero is encoded as single byte 0x80
    if bytes.len() == 1 && bytes[0] == 0x80 {
        return Some(0.0);
    }
    let first = bytes[0];
    let is_positive = (first & 0x80) != 0;
    if is_positive {
        let exp = (first as i32) - 193; // base-100 exponent of first digit
        let mut val = 0.0_f64;
        for (i, &b) in bytes[1..].iter().enumerate() {
            let digit = (b as i32) - 1;
            if !(0..100).contains(&digit) {
                return None;
            }
            val += (digit as f64) * 100.0_f64.powi(exp - (i as i32));
        }
        Some(val)
    } else {
        // Negative number: exponent = 62 - first; digits are 101 - b; trailing 102 (0x66) is terminator
        let exp = 62 - (first as i32);
        let digits = if bytes.last() == Some(&102) {
            &bytes[1..bytes.len() - 1]
        } else {
            &bytes[1..]
        };
        let mut val = 0.0_f64;
        for (i, &b) in digits.iter().enumerate() {
            let digit = 101 - (b as i32);
            if !(0..100).contains(&digit) {
                return None;
            }
            val += (digit as f64) * 100.0_f64.powi(exp - (i as i32));
        }
        Some(-val)
    }
}

fn read_pickle_len(data: &[u8], pos: &mut usize) -> Option<usize> {
    let b = *data.get(*pos)?;
    *pos += 1;
    if b == 0xFE {
        if *pos + 4 > data.len() {
            return None;
        }
        let n = u32::from_be_bytes([data[*pos], data[*pos + 1], data[*pos + 2], data[*pos + 3]]) as usize;
        *pos += 4;
        Some(n)
    } else {
        Some(b as usize)
    }
}

fn read_pickle_number(data: &[u8], pos: &mut usize) -> Option<Option<f64>> {
    let len = *data.get(*pos)?;
    *pos += 1;
    if len == 0xFF || len == 0xFD {
        return Some(None);
    }
    let n = len as usize;
    if *pos + n > data.len() {
        return None;
    }
    let num = decode_oracle_number_f64(&data[*pos..*pos + n])?;
    *pos += n;
    Some(Some(num))
}

fn read_pickle_number_varray(data: &[u8], pos: &mut usize) -> Option<Vec<f64>> {
    let first = *data.get(*pos)?;
    if first == 0xFF || first == 0xFD {
        *pos += 1;
        return Some(Vec::new());
    }
    let slice_len = read_pickle_len(data, pos)?;
    if *pos + slice_len > data.len() {
        return None;
    }
    let slice = &data[*pos..*pos + slice_len];
    *pos += slice_len;

    let mut cpos = 0usize;
    let flags = *slice.get(cpos)?;
    cpos += 1;
    let _version = *slice.get(cpos)?;
    cpos += 1;
    let _total_len = read_pickle_len(slice, &mut cpos)?;
    // Skip prefix segment if NO_PREFIX_SEG (0x04) is not set
    if (flags & 0x04) == 0 {
        let prefix_len = read_pickle_len(slice, &mut cpos)?;
        if cpos + prefix_len > slice.len() {
            return None;
        }
        cpos += prefix_len;
    }
    // Collection type byte (0 or 1/2/3)
    let _coll_type = *slice.get(cpos)?;
    cpos += 1;
    let num_elements = read_pickle_len(slice, &mut cpos)?;
    let mut out = Vec::with_capacity(num_elements.min(65536));
    for _ in 0..num_elements {
        match read_pickle_number(slice, &mut cpos)? {
            Some(v) => out.push(v),
            None => out.push(f64::NAN),
        }
    }
    Some(out)
}

fn fmt_coord(v: f64) -> String {
    if (v - v.round()).abs() < 1e-12 && v.abs() < 1e15 {
        format!("{}", v.round() as i64)
    } else {
        // Trim noisy floating point precision artifacts
        let s = format!("{v:.10}");
        let s = s.trim_end_matches('0').trim_end_matches('.');
        if s == "-0" { "0".to_string() } else { s.to_string() }
    }
}

fn fmt_coord_ring(ords: &[f64], start_idx: usize, end_idx: usize, dims: usize) -> Option<String> {
    if start_idx >= end_idx || end_idx > ords.len() || dims < 2 {
        return None;
    }
    let mut pts = Vec::new();
    let mut i = start_idx;
    while i + 1 < end_idx {
        pts.push(format!("{} {}", fmt_coord(ords[i]), fmt_coord(ords[i + 1])));
        i += dims;
    }
    if pts.is_empty() {
        return None;
    }
    Some(format!("({})", pts.join(", ")))
}

fn fmt_circle_ring(x1: f64, y1: f64, x2: f64, y2: f64, x3: f64, y3: f64) -> Option<String> {
    // Circumcenter of 3 non-collinear points on a circle (Oracle SDO interp = 4)
    let d = 2.0 * (x1 * (y2 - y3) + x2 * (y3 - y1) + x3 * (y1 - y2));
    if d.abs() < 1e-12 {
        return None;
    }
    let a1 = x1 * x1 + y1 * y1;
    let a2 = x2 * x2 + y2 * y2;
    let a3 = x3 * x3 + y3 * y3;
    let cx = (a1 * (y2 - y3) + a2 * (y3 - y1) + a3 * (y1 - y2)) / d;
    let cy = (a1 * (x3 - x2) + a2 * (x1 - x3) + a3 * (x2 - x1)) / d;
    let r = ((x1 - cx).powi(2) + (y1 - cy).powi(2)).sqrt();
    if !r.is_finite() || r <= 0.0 {
        return None;
    }
    const SEGMENTS: usize = 36;
    let mut pts = Vec::with_capacity(SEGMENTS + 1);
    for i in 0..=SEGMENTS {
        let angle = (i as f64) * std::f64::consts::TAU / (SEGMENTS as f64);
        let px = cx + r * angle.cos();
        let py = cy + r * angle.sin();
        pts.push(format!("{} {}", fmt_coord(px), fmt_coord(py)));
    }
    Some(format!("({})", pts.join(", ")))
}

fn fmt_sdo_ring(ords: &[f64], start: usize, end: usize, dims: usize, interp: i32) -> Option<String> {
    if interp == 3 && start + dims + 1 < ords.len() {
        // Optimized rectangle: (minx, miny, maxx, maxy)
        let (x1, y1) = (ords[start], ords[start + 1]);
        let (x2, y2) = (ords[start + dims], ords[start + dims + 1]);
        return Some(format!(
            "({x1} {y1}, {x2} {y1}, {x2} {y2}, {x1} {y2}, {x1} {y1})",
            x1 = fmt_coord(x1),
            y1 = fmt_coord(y1),
            x2 = fmt_coord(x2),
            y2 = fmt_coord(y2),
        ));
    }
    if interp == 4 && start + 2 * dims + 1 < ords.len() {
        // Circle defined by 3 points on circumference
        return fmt_circle_ring(
            ords[start],
            ords[start + 1],
            ords[start + dims],
            ords[start + dims + 1],
            ords[start + 2 * dims],
            ords[start + 2 * dims + 1],
        );
    }
    fmt_coord_ring(ords, start, end, dims)
}

/// Decode Oracle `MDSYS.SDO_GEOMETRY` raw TNS pickle bytes into standard WKT
/// so both Web & Rust grids and Spatial Preview render Oracle spatial columns natively.
/// Compatible with Oracle 8i/9i/10g/11g legacy 1-digit GTYPEs and 11g/12c/19c/21c/23ai/26ai 4-digit GTYPEs.
pub(crate) fn decode_sdo_geometry_pickle_to_wkt(data: &[u8]) -> Option<String> {
    if data.len() < 4 {
        return None;
    }
    let mut pos = 0usize;
    let flags = *data.get(pos)?;
    pos += 1;
    // Degenerate (LOB-stored) object cannot be decoded inline
    if (flags & 0x10) != 0 {
        return None;
    }
    let _version = *data.get(pos)?;
    pos += 1;
    let _total_len = read_pickle_len(data, &mut pos)?;
    if (flags & 0x04) == 0 {
        let prefix_len = read_pickle_len(data, &mut pos)?;
        if pos + prefix_len > data.len() {
            return None;
        }
        pos += prefix_len;
    }

    let gtype = read_pickle_number(data, &mut pos)??.round() as u32;
    let _srid = read_pickle_number(data, &mut pos)?;

    // SDO_POINT: either ATOMIC_NULL (0xFD / 0xFF) or 3 inline NUMBERs (X, Y, Z)
    let point = if matches!(data.get(pos), Some(0xFD) | Some(0xFF)) {
        pos += 1;
        None
    } else {
        let x = read_pickle_number(data, &mut pos)?;
        let y = read_pickle_number(data, &mut pos)?;
        let _z = read_pickle_number(data, &mut pos)?;
        match (x, y) {
            (Some(xv), Some(yv)) => Some((xv, yv)),
            _ => None,
        }
    };

    let elem_info = if pos < data.len() {
        read_pickle_number_varray(data, &mut pos)?
    } else {
        Vec::new()
    };
    let ordinates = if pos < data.len() {
        read_pickle_number_varray(data, &mut pos)?
    } else {
        Vec::new()
    };

    // Legacy 1-digit GTYPE (1..=7 from Oracle 8i/9i/10g/11g) defaults to 2D
    let dims = if gtype < 100 {
        2usize
    } else {
        ((gtype / 1000) as usize).max(2)
    };
    let geom_type = gtype % 100;

    match geom_type {
        // POINT
        1 => {
            if let Some((x, y)) = point {
                return Some(format!("POINT ({} {})", fmt_coord(x), fmt_coord(y)));
            }
            if ordinates.len() >= 2 {
                return Some(format!(
                    "POINT ({} {})",
                    fmt_coord(ordinates[0]),
                    fmt_coord(ordinates[1])
                ));
            }
            None
        }
        // LINESTRING (handles both simple etype=2 and compound etype=4)
        2 => {
            let ring = fmt_coord_ring(&ordinates, 0, ordinates.len(), dims)?;
            Some(format!("LINESTRING {ring}"))
        }
        // POLYGON (supports exterior 1003, interior holes 2003, compound 1005/2005, rectangles interp=3, circles interp=4)
        3 => {
            let mut rings = Vec::new();
            let triplets = elem_info.len() / 3;
            if triplets == 0 {
                rings.push(fmt_coord_ring(&ordinates, 0, ordinates.len(), dims)?);
            } else {
                let mut t = 0;
                while t < triplets {
                    let start = (elem_info[t * 3].round() as usize).saturating_sub(1);
                    let etype = elem_info[t * 3 + 1].round() as i32;
                    let interp = elem_info[t * 3 + 2].round() as i32;
                    if etype == 1005 || etype == 2005 {
                        // Compound ring: interp = number of sub-elements; span from this start to after sub-elements
                        let sub_count = (interp.max(1)) as usize;
                        let next_t = (t + 1 + sub_count).min(triplets);
                        let end = if next_t < triplets {
                            (elem_info[next_t * 3].round() as usize).saturating_sub(1)
                        } else {
                            ordinates.len()
                        };
                        if let Some(r) = fmt_coord_ring(&ordinates, start, end, dims) {
                            rings.push(r);
                        }
                        t = next_t;
                        continue;
                    }
                    let end = if t + 1 < triplets {
                        (elem_info[(t + 1) * 3].round() as usize).saturating_sub(1)
                    } else {
                        ordinates.len()
                    };
                    if let Some(r) = fmt_sdo_ring(&ordinates, start, end, dims, interp) {
                        rings.push(r);
                    }
                    t += 1;
                }
            }
            if rings.is_empty() {
                None
            } else {
                Some(format!("POLYGON ({})", rings.join(", ")))
            }
        }
        // GEOMETRYCOLLECTION (SDO_GTYPE xx04)
        4 => {
            let triplets = elem_info.len() / 3;
            let mut geoms = Vec::new();
            let mut t = 0;
            while t < triplets {
                let start = (elem_info[t * 3].round() as usize).saturating_sub(1);
                let etype = elem_info[t * 3 + 1].round() as i32;
                let interp = elem_info[t * 3 + 2].round() as i32;
                let end = if t + 1 < triplets {
                    (elem_info[(t + 1) * 3].round() as usize).saturating_sub(1)
                } else {
                    ordinates.len()
                };
                match etype {
                    1 if start + 1 < ordinates.len() => {
                        geoms.push(format!(
                            "POINT ({} {})",
                            fmt_coord(ordinates[start]),
                            fmt_coord(ordinates[start + 1])
                        ));
                    }
                    2 => {
                        if let Some(l) = fmt_coord_ring(&ordinates, start, end, dims) {
                            geoms.push(format!("LINESTRING {l}"));
                        }
                    }
                    1003 | 2003 => {
                        if let Some(r) = fmt_sdo_ring(&ordinates, start, end, dims, interp) {
                            geoms.push(format!("POLYGON ({r})"));
                        }
                    }
                    _ => {}
                }
                t += 1;
            }
            if geoms.is_empty() {
                None
            } else {
                Some(format!("GEOMETRYCOLLECTION ({})", geoms.join(", ")))
            }
        }
        // MULTIPOINT
        5 => {
            let mut pts = Vec::new();
            let mut i = 0;
            while i + 1 < ordinates.len() {
                pts.push(format!(
                    "({} {})",
                    fmt_coord(ordinates[i]),
                    fmt_coord(ordinates[i + 1])
                ));
                i += dims;
            }
            if pts.is_empty() {
                None
            } else {
                Some(format!("MULTIPOINT ({})", pts.join(", ")))
            }
        }
        // MULTILINESTRING
        6 => {
            let triplets = elem_info.len() / 3;
            let mut lines = Vec::new();
            for t in 0..triplets {
                let start = (elem_info[t * 3].round() as usize).saturating_sub(1);
                let end = if t + 1 < triplets {
                    (elem_info[(t + 1) * 3].round() as usize).saturating_sub(1)
                } else {
                    ordinates.len()
                };
                if let Some(l) = fmt_coord_ring(&ordinates, start, end, dims) {
                    lines.push(l);
                }
            }
            if lines.is_empty() {
                None
            } else {
                Some(format!("MULTILINESTRING ({})", lines.join(", ")))
            }
        }
        // MULTIPOLYGON
        7 => {
            let triplets = elem_info.len() / 3;
            let mut polys: Vec<Vec<String>> = Vec::new();
            let mut t = 0;
            while t < triplets {
                let start = (elem_info[t * 3].round() as usize).saturating_sub(1);
                let etype = elem_info[t * 3 + 1].round() as i32;
                let interp = elem_info[t * 3 + 2].round() as i32;
                if etype == 1005 || etype == 2005 {
                    let sub_count = (interp.max(1)) as usize;
                    let next_t = (t + 1 + sub_count).min(triplets);
                    let end = if next_t < triplets {
                        (elem_info[next_t * 3].round() as usize).saturating_sub(1)
                    } else {
                        ordinates.len()
                    };
                    if let Some(r) = fmt_coord_ring(&ordinates, start, end, dims) {
                        if etype == 2005 && !polys.is_empty() {
                            polys.last_mut().unwrap().push(r);
                        } else {
                            polys.push(vec![r]);
                        }
                    }
                    t = next_t;
                    continue;
                }
                let end = if t + 1 < triplets {
                    (elem_info[(t + 1) * 3].round() as usize).saturating_sub(1)
                } else {
                    ordinates.len()
                };
                if let Some(r) = fmt_sdo_ring(&ordinates, start, end, dims, interp) {
                    if etype == 2003 && !polys.is_empty() {
                        polys.last_mut().unwrap().push(r);
                    } else {
                        polys.push(vec![r]);
                    }
                }
                t += 1;
            }
            if polys.is_empty() {
                None
            } else {
                let body: Vec<String> = polys
                    .into_iter()
                    .map(|rings| format!("({})", rings.join(", ")))
                    .collect();
                Some(format!("MULTIPOLYGON ({})", body.join(", ")))
            }
        }
        _ => None,
    }
}

fn format_oracle_date(d: &oracle_rs::types::OracleDate) -> String {
    if d.hour == 0 && d.minute == 0 && d.second == 0 {
        format!("{:04}-{:02}-{:02}", d.year, d.month, d.day)
    } else {
        format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
            d.year, d.month, d.day, d.hour, d.minute, d.second
        )
    }
}

fn format_oracle_timestamp(ts: &oracle_rs::types::OracleTimestamp) -> String {
    let mut s = format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        ts.year, ts.month, ts.day, ts.hour, ts.minute, ts.second
    );
    if ts.microsecond > 0 {
        let frac = format!("{:06}", ts.microsecond);
        let frac = frac.trim_end_matches('0');
        s.push('.');
        s.push_str(frac);
    }
    if ts.has_timezone() {
        let sign = if ts.tz_hour_offset < 0 || ts.tz_minute_offset < 0 {
            '-'
        } else {
            '+'
        };
        s.push_str(&format!(
            "{}{:02}:{:02}",
            sign,
            ts.tz_hour_offset.abs(),
            ts.tz_minute_offset.abs()
        ));
    }
    s
}

const ORACLE_CLOB_PREVIEW_CHARS: u64 = 256 * 1024;
const ORACLE_BLOB_PREVIEW_BYTES: u64 = 16 * 1024 * 1024;

async fn resolve_ora_val_to_json(conn: &Connection, v: &OraVal) -> Value {
    if let OraVal::Lob(lob) = v {
        return match lob {
            LobValue::Null => Value::Null,
            LobValue::Empty => Value::String(String::new()),
            LobValue::Inline(b) => match std::str::from_utf8(b) {
                Ok(s) => Value::String(s.to_string()),
                Err(_) => Value::String(bytes_to_hex_preview(b, ORACLE_BLOB_PREVIEW_BYTES as usize)),
            },
            LobValue::Locator(loc) => {
                let total = loc.size();
                if total == 0 {
                    return Value::String(String::new());
                }
                let is_char = loc.is_clob();
                let cap = if is_char {
                    ORACLE_CLOB_PREVIEW_CHARS
                } else {
                    ORACLE_BLOB_PREVIEW_BYTES
                };
                let to_read = total.min(cap);
                match conn.read_lob_range(loc, 1, to_read).await {
                    Ok(LobData::String(mut s)) => {
                        if total > to_read {
                            s.push_str(&format!("… (已截断，共 {total} 字符)"));
                        }
                        Value::String(s)
                    }
                    Ok(LobData::Bytes(b)) => {
                        let mut hex = bytes_to_hex_preview(&b, ORACLE_BLOB_PREVIEW_BYTES as usize);
                        if total > to_read {
                            hex.push_str(&format!("… (共 {total} bytes)"));
                        }
                        Value::String(hex)
                    }
                    Err(_) => Value::String(format!(
                        "<{} {} bytes>",
                        if is_char { "CLOB" } else { "BLOB" },
                        total
                    )),
                }
            }
        };
    }
    ora_val_to_json(v)
}

fn ora_val_to_json(v: &OraVal) -> Value {
    match v {
        OraVal::Null => Value::Null,
        OraVal::Boolean(b) => Value::Bool(*b),
        OraVal::Integer(i) => Value::from(*i),
        OraVal::Float(f) => Number::from_f64(*f).map(Value::Number).unwrap_or(Value::Null),
        OraVal::Number(n) => Value::String(n.as_str().to_string()),
        OraVal::String(s) => Value::String(s.clone()),
        OraVal::Date(d) => Value::String(format_oracle_date(d)),
        OraVal::Timestamp(ts) => Value::String(format_oracle_timestamp(ts)),
        OraVal::RowId(r) => Value::String(r.to_string().unwrap_or_default()),
        OraVal::Json(j) => j.clone(),
        OraVal::Bytes(b) => Value::String(bytes_to_hex_preview(b, 16 * 1024 * 1024)),
        OraVal::Lob(LobValue::Null) => Value::Null,
        OraVal::Lob(LobValue::Empty) => Value::String(String::new()),
        OraVal::Lob(LobValue::Inline(b)) => match std::str::from_utf8(b) {
            Ok(s) => Value::String(s.to_string()),
            Err(_) => Value::String(bytes_to_hex_preview(b, 16 * 1024 * 1024)),
        },
        OraVal::Lob(LobValue::Locator(loc)) => {
            Value::String(format!("<LOB {} bytes>", loc.size()))
        }
        OraVal::Collection(obj) => {
            if let Some(OraVal::Bytes(raw)) = obj.get("_raw_data") {
                let tn = obj.type_name.to_ascii_uppercase();
                if tn == "SDO_GEOMETRY" || tn.ends_with(".SDO_GEOMETRY") {
                    if let Some(wkt) = decode_sdo_geometry_pickle_to_wkt(raw) {
                        return Value::String(wkt);
                    }
                    return Value::String(format!(
                        "SDO_GEOMETRY({})",
                        bytes_to_hex_preview(raw, 4096)
                    ));
                }
                if tn == "ST_GEOMETRY" || tn.ends_with(".ST_GEOMETRY") {
                    return Value::String(format!(
                        "ST_GEOMETRY({})",
                        bytes_to_hex_preview(raw, 4096)
                    ));
                }
                return Value::String(format!(
                    "<{} {}>",
                    obj.type_name,
                    bytes_to_hex_preview(raw, 4096)
                ));
            }
            if obj.is_collection {
                return Value::Array(obj.elements.iter().map(ora_val_to_json).collect());
            }
            Value::String(format!("<{}>", obj.type_name))
        }
        _ => {
            if let Some(i) = v.as_i64() {
                return Value::from(i);
            }
            if let Some(f) = v.as_f64() {
                return Number::from_f64(f).map(Value::Number).unwrap_or(Value::Null);
            }
            if let Some(s) = v.as_str() {
                return Value::String(s.to_string());
            }
            Value::String(format!("{v:?}"))
        }
    }
}

pub async fn oracle_version(profile: &ConnectionProfile) -> Result<String> {
    let conn = connect_oracle(profile).await?;
    let res = conn
        .query("SELECT banner FROM v$version WHERE ROWNUM = 1", &[])
        .await
        .map_err(|e| DbError::Query(e.to_string()))?;
    let ver = res
        .rows
        .first()
        .and_then(|r| r.get_string(0))
        .unwrap_or("Oracle Database")
        .to_string();
    Ok(ver)
}

pub async fn list_schemas(profile: &ConnectionProfile) -> Result<Vec<String>> {
    let conn = connect_oracle(profile).await?;
    let res = conn
        .query("SELECT username FROM all_users ORDER BY username", &[])
        .await
        .map_err(|e| DbError::Query(e.to_string()))?;
    Ok(res
        .rows
        .iter()
        .filter_map(|r| r.get_string(0).map(|s| s.to_string()))
        .collect())
}

pub async fn list_tables(
    profile: &ConnectionProfile,
    schema: &str,
    limit: usize,
) -> Result<Vec<TableInfo>> {
    let conn = connect_oracle(profile).await?;
    let owner = schema.trim().to_ascii_uppercase().replace('\'', "''");
    // Use ROWNUM wrapper instead of 12c-only `FETCH FIRST N ROWS ONLY` so Oracle 11g is also supported.
    let sql = format!(
        "SELECT table_name, obj_type FROM ( \
           SELECT table_name, 'TABLE' AS obj_type FROM all_tables WHERE owner = '{owner}' \
           UNION ALL \
           SELECT view_name, 'VIEW' AS obj_type FROM all_views WHERE owner = '{owner}' \
           ORDER BY obj_type, table_name \
         ) WHERE ROWNUM <= {limit}"
    );
    let res = conn
        .query(&sql, &[])
        .await
        .map_err(|e| DbError::Query(e.to_string()))?;
    Ok(res
        .rows
        .iter()
        .map(|r| {
            let name = r.get_string(0).unwrap_or("").to_string();
            let otype = r.get_string(1).unwrap_or("TABLE");
            TableInfo {
                schema: owner.clone(),
                name,
                table_type: if otype == "VIEW" { "view".into() } else { "table".into() },
                estimated_rows: None,
                geometry_columns: Vec::new(),
                distribution: None,
                time_series_kind: None,
                stable_name: None,
            }
        })
        .collect())
}

pub async fn list_columns(
    profile: &ConnectionProfile,
    schema: &str,
    table: &str,
) -> Result<Vec<ColumnInfo>> {
    let conn = connect_oracle(profile).await?;
    let owner = schema.trim().to_ascii_uppercase().replace('\'', "''");
    let tbl = table.trim().to_ascii_uppercase().replace('\'', "''");
    let sql = format!(
        "SELECT c.column_name, c.data_type, c.nullable, c.data_default, \
                CASE WHEN EXISTS ( \
                  SELECT 1 \
                  FROM all_constraints pk \
                  JOIN all_cons_columns pkc \
                    ON pkc.owner = pk.owner AND pkc.constraint_name = pk.constraint_name \
                   AND pkc.table_name = pk.table_name \
                  WHERE pk.constraint_type = 'P' \
                    AND pk.owner = c.owner AND pk.table_name = c.table_name \
                    AND pkc.column_name = c.column_name \
                ) THEN 1 ELSE 0 END AS is_pk \
         FROM all_tab_columns c \
         WHERE c.owner = '{owner}' AND c.table_name = '{tbl}' \
         ORDER BY c.column_id"
    );
    let res = conn
        .query(&sql, &[])
        .await
        .map_err(|e| DbError::Query(e.to_string()))?;
    Ok(res
        .rows
        .iter()
        .map(|r| ColumnInfo {
            name: r.get_string(0).unwrap_or("").to_string(),
            data_type: r.get_string(1).unwrap_or("").to_string(),
            nullable: r.get_string(2).unwrap_or("Y") == "Y",
            primary_key: r.get_i64(4).unwrap_or(0) == 1,
            default_value: r.get_string(3).map(|s| s.to_string()),
        })
        .collect())
}

pub async fn execute_query(
    profile: &ConnectionProfile,
    sql: &str,
    max_rows: usize,
) -> Result<QueryResult> {
    execute_query_inner(profile, sql, max_rows, PREVIEW_MAX_BYTES).await
}

pub async fn execute_query_full(
    profile: &ConnectionProfile,
    sql: &str,
) -> Result<QueryResult> {
    execute_query_inner(profile, sql, usize::MAX / 4, usize::MAX / 4).await
}

async fn execute_query_inner(
    profile: &ConnectionProfile,
    sql: &str,
    max_rows: usize,
    max_bytes: usize,
) -> Result<QueryResult> {
    let started = Instant::now();
    let trimmed = sql.trim().trim_end_matches(';');
    if trimmed.is_empty() {
        return Err(DbError::Query("SQL statement is empty".into()));
    }
    let conn = connect_oracle(profile).await?;
    let res = conn
        .query(trimmed, &[])
        .await
        .map_err(|e| DbError::Query(e.to_string()))?;

    let columns: Vec<String> = crate::unique_columns(
        res.columns.iter().map(|c| c.name.clone()).collect(),
    );
    let mut out_rows = Vec::with_capacity(res.rows.len().min(max_rows));
    let mut total_bytes = 0usize;
    let mut omitted_rows = 0usize;
    for row in &res.rows {
        if out_rows.len() >= max_rows || total_bytes >= max_bytes {
            omitted_rows += 1;
            continue;
        }
        let mut obj = Map::with_capacity(columns.len());
        for (i, col) in columns.iter().enumerate() {
            let val = match row.get(i) {
                Some(v) => resolve_ora_val_to_json(&conn, v).await,
                None => Value::Null,
            };
            total_bytes += val.to_string().len() + col.len() + 3;
            obj.insert(col.clone(), val);
        }
        out_rows.push(obj);
    }

    Ok(QueryResult {
        vector_columns: Vec::new(),
        columns,
        row_count: out_rows.len() + omitted_rows,
        rows: out_rows,
        duration_ms: started.elapsed().as_millis() as u64,
        command: trimmed
            .split_whitespace()
            .next()
            .unwrap_or("QUERY")
            .to_ascii_uppercase(),
        preview: if omitted_rows > 0 {
            Some(QueryPreviewMeta {
                has_more: true,
                omitted_rows,
                omitted_cells: 0,
            total_bytes,
            })
        } else {
            None
        },
        graph: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_sdo_geometry_point_and_polygon_pickles() {
        // Live Oracle 26ai pickle for SDO_GEOMETRY(2001, 4326, SDO_POINT_TYPE(105.05, 30.05, NULL), NULL, NULL)
        let pt_bytes: &[u8] = &[
            132, 1, 254, 0, 0, 0, 27, 3, 194, 21, 2, 3, 194, 44, 27, 4, 194, 2, 6, 6, 3, 193, 31,
            6, 255, 255, 255,
        ];
        assert_eq!(
            decode_sdo_geometry_pickle_to_wkt(pt_bytes).as_deref(),
            Some("POINT (105.05 30.05)")
        );

        // Live Oracle 26ai pickle for SDO_GEOMETRY(2003, 4326, NULL, SDO_ELEM_INFO_ARRAY(1,1003,1), SDO_ORDINATE_ARRAY(105,30, 105.1,30, 105.1,30.1, 105,30.1, 105,30))
        let poly_bytes: &[u8] = &[
            132, 1, 254, 0, 0, 0, 81, 3, 194, 21, 4, 3, 194, 44, 27, 253, 17, 136, 1, 17, 1, 1, 0,
            3, 2, 193, 2, 3, 194, 11, 4, 2, 193, 2, 46, 136, 1, 46, 1, 1, 0, 10, 3, 194, 2, 6, 2,
            193, 31, 4, 194, 2, 6, 11, 2, 193, 31, 4, 194, 2, 6, 11, 3, 193, 31, 11, 3, 194, 2, 6,
            3, 193, 31, 11, 3, 194, 2, 6, 2, 193, 31,
        ];
        assert_eq!(
            decode_sdo_geometry_pickle_to_wkt(poly_bytes).as_deref(),
            Some("POLYGON ((105 30, 105.1 30, 105.1 30.1, 105 30.1, 105 30))")
        );
    }

    #[test]
    fn decodes_negative_oracle_number() {
        // -105.05 in Oracle NUMBER: exp = 62 - first => first = 61 (0x3D); digits: 101-1=100, 101-5=96, 101-5=96, term 102
        let neg = decode_oracle_number_f64(&[61, 100, 96, 96, 102]).unwrap();
        assert!((neg - (-105.05)).abs() < 1e-9);
        assert_eq!(decode_oracle_number_f64(&[0x80]), Some(0.0));
    }
}
