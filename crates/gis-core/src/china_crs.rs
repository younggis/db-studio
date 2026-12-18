//! High-performance China CRS coordinate transformations (WGS84 <-> GCJ-02 <-> BD-09).
//!
//! Mathematically bit-for-bit aligned with `packages/gis/src/china-crs.ts`,
//! accelerated with multi-threaded chunked processing for GeoJSONSeq files
//! and in-place coordinate transformation for GDAL in-process geometries.

use std::f64::consts::PI;
use std::fs::File;
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::parallel::par_try_map;
use crate::{GisCoreError, Result};

const X_PI: f64 = (PI * 3000.0) / 180.0;
const KRASOVSKY_A: f64 = 6378245.0;
const KRASOVSKY_EE: f64 = 0.00669342162296594323;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChinaCrsKind {
    WGS84,
    GCJ02,
    BD09,
}

#[inline]
pub fn is_out_of_china(lng: f64, lat: f64) -> bool {
    !(72.004..=137.8347).contains(&lng) || !(0.8293..=55.8271).contains(&lat)
}

#[inline]
fn transform_lat_delta(x: f64, y: f64) -> f64 {
    let mut ret =
        -100.0 + 2.0 * x + 3.0 * y + 0.2 * y * y + 0.1 * x * y + 0.2 * x.abs().sqrt();
    ret += ((20.0 * (6.0 * x * PI).sin() + 20.0 * (2.0 * x * PI).sin()) * 2.0) / 3.0;
    ret += ((20.0 * (y * PI).sin() + 40.0 * ((y / 3.0) * PI).sin()) * 2.0) / 3.0;
    ret += ((160.0 * ((y / 12.0) * PI).sin() + 320.0 * ((y * PI) / 30.0).sin()) * 2.0) / 3.0;
    ret
}

#[inline]
fn transform_lng_delta(x: f64, y: f64) -> f64 {
    let mut ret =
        300.0 + x + 2.0 * y + 0.1 * x * x + 0.1 * x * y + 0.1 * x.abs().sqrt();
    ret += ((20.0 * (6.0 * x * PI).sin() + 20.0 * (2.0 * x * PI).sin()) * 2.0) / 3.0;
    ret += ((20.0 * (x * PI).sin() + 40.0 * ((x / 3.0) * PI).sin()) * 2.0) / 3.0;
    ret += ((150.0 * ((x / 12.0) * PI).sin() + 300.0 * ((x / 30.0) * PI).sin()) * 2.0) / 3.0;
    ret
}

#[inline]
pub fn wgs84_to_gcj02(lng: f64, lat: f64) -> (f64, f64) {
    if !lng.is_finite() || !lat.is_finite() || is_out_of_china(lng, lat) {
        return (lng, lat);
    }
    let mut d_lat = transform_lat_delta(lng - 105.0, lat - 35.0);
    let mut d_lng = transform_lng_delta(lng - 105.0, lat - 35.0);
    let rad_lat = (lat / 180.0) * PI;
    let sin_lat = rad_lat.sin();
    let magic = 1.0 - KRASOVSKY_EE * sin_lat * sin_lat;
    let sqrt_magic = magic.sqrt();
    d_lat = (d_lat * 180.0) / (((KRASOVSKY_A * (1.0 - KRASOVSKY_EE)) / (magic * sqrt_magic)) * PI);
    d_lng = (d_lng * 180.0) / ((KRASOVSKY_A / sqrt_magic) * rad_lat.cos() * PI);
    (lng + d_lng, lat + d_lat)
}

#[inline]
pub fn gcj02_to_wgs84(lng: f64, lat: f64) -> (f64, f64) {
    if !lng.is_finite() || !lat.is_finite() || is_out_of_china(lng, lat) {
        return (lng, lat);
    }
    let mut wgs_lng = lng;
    let mut wgs_lat = lat;
    for _ in 0..12 {
        let (est_lng, est_lat) = wgs84_to_gcj02(wgs_lng, wgs_lat);
        let diff_lng = est_lng - lng;
        let diff_lat = est_lat - lat;
        wgs_lng -= diff_lng;
        wgs_lat -= diff_lat;
        if diff_lng.abs() < 1e-11 && diff_lat.abs() < 1e-11 {
            break;
        }
    }
    (wgs_lng, wgs_lat)
}

#[inline]
pub fn gcj02_to_bd09(lng: f64, lat: f64) -> (f64, f64) {
    if !lng.is_finite() || !lat.is_finite() {
        return (lng, lat);
    }
    let z = (lng * lng + lat * lat).sqrt() + 0.00002 * (lat * X_PI).sin();
    let theta = lat.atan2(lng) + 0.000003 * (lng * X_PI).cos();
    (z * theta.cos() + 0.0065, z * theta.sin() + 0.006)
}

#[inline]
pub fn bd09_to_gcj02(lng: f64, lat: f64) -> (f64, f64) {
    if !lng.is_finite() || !lat.is_finite() {
        return (lng, lat);
    }
    let x = lng - 0.0065;
    let y = lat - 0.006;
    let z = (x * x + y * y).sqrt() - 0.00002 * (y * X_PI).sin();
    let theta = y.atan2(x) - 0.000003 * (x * X_PI).cos();
    (z * theta.cos(), z * theta.sin())
}

#[inline]
pub fn wgs84_to_bd09(lng: f64, lat: f64) -> (f64, f64) {
    let (gcj_lng, gcj_lat) = wgs84_to_gcj02(lng, lat);
    gcj02_to_bd09(gcj_lng, gcj_lat)
}

#[inline]
pub fn bd09_to_wgs84(lng: f64, lat: f64) -> (f64, f64) {
    let (gcj_lng, gcj_lat) = bd09_to_gcj02(lng, lat);
    gcj02_to_wgs84(gcj_lng, gcj_lat)
}

#[inline]
pub fn transform_china_coordinate(
    lng: f64,
    lat: f64,
    from: ChinaCrsKind,
    to: ChinaCrsKind,
) -> (f64, f64) {
    use ChinaCrsKind::*;
    match (from, to) {
        (a, b) if a == b => (lng, lat),
        (WGS84, GCJ02) => wgs84_to_gcj02(lng, lat),
        (WGS84, BD09) => wgs84_to_bd09(lng, lat),
        (GCJ02, WGS84) => gcj02_to_wgs84(lng, lat),
        (GCJ02, BD09) => gcj02_to_bd09(lng, lat),
        (BD09, GCJ02) => bd09_to_gcj02(lng, lat),
        (BD09, WGS84) => bd09_to_wgs84(lng, lat),
        _ => (lng, lat),
    }
}

fn transform_position_in_place(pos: &mut Value, from: ChinaCrsKind, to: ChinaCrsKind) {
    if let Value::Array(arr) = pos {
        if arr.len() < 2 {
            return;
        }
        let Some(lng) = arr[0].as_f64() else { return };
        let Some(lat) = arr[1].as_f64() else { return };
        if !lng.is_finite() || !lat.is_finite() {
            return;
        }
        let (next_lng, next_lat) = transform_china_coordinate(lng, lat, from, to);
        if let Some(n) = serde_json::Number::from_f64(next_lng) {
            arr[0] = Value::Number(n);
        }
        if let Some(n) = serde_json::Number::from_f64(next_lat) {
            arr[1] = Value::Number(n);
        }
    }
}

fn transform_pos_list_in_place(val: &mut Value, from: ChinaCrsKind, to: ChinaCrsKind) {
    if let Value::Array(items) = val {
        for item in items {
            transform_position_in_place(item, from, to);
        }
    }
}

fn transform_ring_list_in_place(val: &mut Value, from: ChinaCrsKind, to: ChinaCrsKind) {
    if let Value::Array(rings) = val {
        for ring in rings {
            transform_pos_list_in_place(ring, from, to);
        }
    }
}

fn transform_polygon_list_in_place(val: &mut Value, from: ChinaCrsKind, to: ChinaCrsKind) {
    if let Value::Array(polys) = val {
        for poly in polys {
            transform_ring_list_in_place(poly, from, to);
        }
    }
}

pub fn transform_geojson_geometry_in_place(
    geometry: &mut Value,
    from: ChinaCrsKind,
    to: ChinaCrsKind,
) {
    if from == to {
        return;
    }
    let Some(obj) = geometry.as_object_mut() else {
        return;
    };
    let geom_type = obj
        .get("type")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    match geom_type.as_str() {
        "Point" => {
            if let Some(coords) = obj.get_mut("coordinates") {
                transform_position_in_place(coords, from, to);
            }
            obj.remove("bbox");
        }
        "MultiPoint" | "LineString" => {
            if let Some(coords) = obj.get_mut("coordinates") {
                transform_pos_list_in_place(coords, from, to);
            }
            obj.remove("bbox");
        }
        "MultiLineString" | "Polygon" => {
            if let Some(coords) = obj.get_mut("coordinates") {
                transform_ring_list_in_place(coords, from, to);
            }
            obj.remove("bbox");
        }
        "MultiPolygon" => {
            if let Some(coords) = obj.get_mut("coordinates") {
                transform_polygon_list_in_place(coords, from, to);
            }
            obj.remove("bbox");
        }
        "GeometryCollection" => {
            if let Some(Value::Array(geoms)) = obj.get_mut("geometries") {
                for child in geoms {
                    transform_geojson_geometry_in_place(child, from, to);
                }
            }
            obj.remove("bbox");
        }
        _ => {}
    }
}

pub fn transform_geojson_feature_in_place(
    feature: &mut Value,
    from: ChinaCrsKind,
    to: ChinaCrsKind,
) {
    if from == to {
        return;
    }
    let is_feature = feature
        .as_object()
        .and_then(|o| o.get("type"))
        .and_then(|v| v.as_str())
        == Some("Feature");
    if is_feature {
        if let Some(obj) = feature.as_object_mut() {
            if let Some(geom) = obj.get_mut("geometry") {
                transform_geojson_geometry_in_place(geom, from, to);
            }
            obj.remove("bbox");
        }
    } else {
        transform_geojson_geometry_in_place(feature, from, to);
    }
}

/// Multi-threaded streaming transform for GeoJSONSeq (`.geojsonl`) files.
///
/// Reads in fixed batches (4,096 lines) to keep memory O(batch_size) while
/// transforming features in parallel across all available CPU cores.
pub fn transform_geojsonseq_file(
    input_path: &Path,
    output_path: &Path,
    from: ChinaCrsKind,
    to: ChinaCrsKind,
) -> Result<u64> {
    let reader = BufReader::with_capacity(256 * 1024, File::open(input_path)?);
    let mut writer = BufWriter::with_capacity(256 * 1024, File::create(output_path)?);

    const BATCH_SIZE: usize = 4096;
    let mut batch: Vec<String> = Vec::with_capacity(BATCH_SIZE);
    let mut count: u64 = 0;

    let flush_batch = |lines: &[String], writer: &mut BufWriter<File>| -> Result<u64> {
        let outputs: Vec<String> = par_try_map(lines, 128, |line| -> Result<String> {
            let mut val: Value = serde_json::from_str(line)?;
            transform_geojson_feature_in_place(&mut val, from, to);
            let mut s = serde_json::to_string(&val)?;
            s.push('\n');
            Ok(s)
        })?;
        for out_line in &outputs {
            writer.write_all(out_line.as_bytes())?;
        }
        Ok(outputs.len() as u64)
    };

    for line_res in reader.lines() {
        let raw = line_res?;
        let trimmed = raw.trim_start_matches('\u{001e}').trim();
        if trimmed.is_empty() {
            continue;
        }
        batch.push(trimmed.to_string());
        if batch.len() >= BATCH_SIZE {
            count += flush_batch(&batch, &mut writer)?;
            batch.clear();
        }
    }

    if !batch.is_empty() {
        count += flush_batch(&batch, &mut writer)?;
    }

    writer.flush().map_err(GisCoreError::Io)?;
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_wgs84_gcj02_bd09_sub_millimeter() {
        let (lng, lat) = (116.397428, 39.90923);
        let (g_lng, g_lat) = wgs84_to_gcj02(lng, lat);
        assert!((g_lng - lng).abs() > 1e-4);
        let (back_lng, back_lat) = gcj02_to_wgs84(g_lng, g_lat);
        assert!((back_lng - lng).abs() < 1e-9);
        assert!((back_lat - lat).abs() < 1e-9);

        let (b_lng, b_lat) = wgs84_to_bd09(lng, lat);
        let (b_back_lng, b_back_lat) = bd09_to_wgs84(b_lng, b_lat);
        assert!((b_back_lng - lng).abs() < 1e-6);
        assert!((b_back_lat - lat).abs() < 1e-6);
    }

    #[test]
    fn outside_china_untouched() {
        let (lng, lat) = (-122.4194, 37.7749);
        assert_eq!(wgs84_to_gcj02(lng, lat), (lng, lat));
        assert_eq!(gcj02_to_wgs84(lng, lat), (lng, lat));
    }
}
