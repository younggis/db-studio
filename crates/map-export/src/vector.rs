use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use gis_core::gdal_ffi::{
    gdal_inspect, gdal_preview_attributes_streaming, GdalInspectRequest, GdalPreviewRequest,
};
use gis_core::strtree::{BBox, StrTree};
use serde_json::{Map, Value};

use crate::crs::CrsTransformer;
use crate::spec::PrintLayerSource;
use crate::{LayerFieldSummary, MapExportError};

#[derive(Debug, Clone)]
pub enum FeatureGeom {
    Point(f64, f64),
    MultiPoint(Vec<(f64, f64)>),
    LineString(Vec<(f64, f64)>),
    MultiLineString(Vec<Vec<(f64, f64)>>),
    Polygon(Vec<Vec<(f64, f64)>>),
    MultiPolygon(Vec<Vec<Vec<(f64, f64)>>>),
    Collection(Vec<FeatureGeom>),
}

#[derive(Debug, Clone)]
pub struct LoadedFeature {
    pub geom: FeatureGeom,
    pub bbox: BBox,
    pub props: Map<String, Value>,
}

pub struct LoadedLayer {
    pub spec_index: usize,
    pub features: Vec<LoadedFeature>,
    pub tree: StrTree,
    pub skipped_geometries: u64,
    pub source_crs_resolved: Option<String>,
}

const LARGE_GEOJSON_STREAM_THRESHOLD_BYTES: u64 = 16 * 1024 * 1024;

fn is_large_geojson_file(path: &Path) -> bool {
    let is_json = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| matches!(e.to_ascii_lowercase().as_str(), "geojson" | "json"))
        .unwrap_or(false);
    if !is_json {
        return false;
    }
    std::fs::metadata(path)
        .map(|m| m.len() > LARGE_GEOJSON_STREAM_THRESHOLD_BYTES)
        .unwrap_or(false)
}

#[allow(clippy::too_many_arguments)]
fn load_via_gdal_streaming(
    path: &str,
    layer_name: Option<&str>,
    source_crs: Option<&str>,
    encoding: Option<&str>,
    open_options: &[String],
    gdal_bin: Option<&str>,
    gdal_env: &BTreeMap<String, String>,
    raw_features: &mut Vec<(Option<FeatureGeom>, Map<String, Value>)>,
    skipped: &mut u64,
    cancel: &Arc<AtomicBool>,
) -> Result<Option<String>, MapExportError> {
    let mut env = gdal_env.clone();
    if let Some(enc) = encoding.map(str::trim).filter(|s| !s.is_empty()) {
        env.insert("SHAPE_ENCODING".to_string(), enc.to_string());
    }
    let inspect = gdal_inspect(&GdalInspectRequest {
        path: path.to_string(),
        open_options: open_options.to_vec(),
        gdal_bin: gdal_bin.map(ToOwned::to_owned),
        env: env.clone(),
    })?;

    let target_layer = if let Some(req_name) = layer_name.filter(|s| !s.is_empty()) {
        inspect
            .layers
            .iter()
            .find(|l| l.name == req_name)
            .ok_or_else(|| MapExportError::Gis(format!("Layer '{req_name}' not found in {path}")))?
    } else {
        inspect
            .layers
            .first()
            .ok_or_else(|| MapExportError::Gis(format!("No layers found in vector file {path}")))?
    };

    let detected_crs = source_crs
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .or_else(|| target_layer.crs.clone());

    let req = GdalPreviewRequest {
        path: path.to_string(),
        layer_name: target_layer.name.clone(),
        limit: usize::MAX,
        max_bytes: Some(usize::MAX),
        open_options: open_options.to_vec(),
        gdal_bin: gdal_bin.map(ToOwned::to_owned),
        env,
    };

    let tail = gdal_preview_attributes_streaming(&req, 4096, 4096, |batch| {
        for (props, geom_val) in batch.rows.into_iter().zip(batch.geometries.into_iter()) {
            match parse_geojson_geom(&geom_val) {
                Some(g) => raw_features.push((Some(g), props)),
                None => *skipped += 1,
            }
        }
        !cancel.load(Ordering::Relaxed)
    })?;

    if cancel.load(Ordering::Relaxed) {
        return Err(MapExportError::Cancelled);
    }
    for (props, geom_val) in tail.rows.into_iter().zip(tail.geometries.into_iter()) {
        match parse_geojson_geom(&geom_val) {
            Some(g) => raw_features.push((Some(g), props)),
            None => *skipped += 1,
        }
    }
    Ok(detected_crs)
}

pub fn load_layer(
    spec_index: usize,
    source: &PrintLayerSource,
    gdal_bin: Option<&str>,
    gdal_env: &BTreeMap<String, String>,
    cancel: &Arc<AtomicBool>,
) -> Result<LoadedLayer, MapExportError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(MapExportError::Cancelled);
    }

    let mut raw_features: Vec<(Option<FeatureGeom>, Map<String, Value>)> = Vec::new();
    let mut skipped: u64 = 0;
    let detected_crs: Option<String>;

    match source {
        PrintLayerSource::InlineGeojson {
            feature_collection,
            source_crs,
        } => {
            detected_crs = source_crs.clone();
            collect_geojson_value(feature_collection, &mut raw_features, &mut skipped);
        }
        PrintLayerSource::GeojsonFile { path, source_crs } => {
            let p = Path::new(path);
            if is_large_geojson_file(p) {
                if let Ok(crs) = load_via_gdal_streaming(
                    path,
                    None,
                    source_crs.as_deref(),
                    None,
                    &[],
                    gdal_bin,
                    gdal_env,
                    &mut raw_features,
                    &mut skipped,
                    cancel,
                ) {
                    detected_crs = crs;
                } else {
                    raw_features.clear();
                    skipped = 0;
                    detected_crs = source_crs.clone();
                    load_geojson_file(p, &mut raw_features, &mut skipped, cancel)?;
                }
            } else {
                detected_crs = source_crs.clone();
                load_geojson_file(p, &mut raw_features, &mut skipped, cancel)?;
            }
        }
        PrintLayerSource::LocalFile {
            path,
            layer_name,
            source_crs,
            encoding,
            open_options,
        } => {
            let p = Path::new(path);
            let is_geojson = p
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| {
                    matches!(
                        e.to_ascii_lowercase().as_str(),
                        "geojson" | "geojsonl" | "ndjson" | "json"
                    )
                })
                .unwrap_or(false);

            if is_geojson && layer_name.is_none() && !is_large_geojson_file(p) {
                detected_crs = source_crs.clone();
                load_geojson_file(p, &mut raw_features, &mut skipped, cancel)?;
            } else {
                detected_crs = load_via_gdal_streaming(
                    path,
                    layer_name.as_deref(),
                    source_crs.as_deref(),
                    encoding.as_deref(),
                    open_options,
                    gdal_bin,
                    gdal_env,
                    &mut raw_features,
                    &mut skipped,
                    cancel,
                )?;
            }
        }
    }

    if cancel.load(Ordering::Relaxed) {
        return Err(MapExportError::Cancelled);
    }

    let transformer = CrsTransformer::from_source_crs(detected_crs.as_deref(), gdal_bin);

    // Flatten coordinates for batch CRS transformation
    let mut xs: Vec<f64> = Vec::new();
    let mut ys: Vec<f64> = Vec::new();
    for (geom_opt, _) in &raw_features {
        if let Some(g) = geom_opt {
            collect_coords(g, &mut xs, &mut ys);
        }
    }

    if !xs.is_empty() {
        for (cx, cy) in xs.chunks_mut(65_536).zip(ys.chunks_mut(65_536)) {
            if cancel.load(Ordering::Relaxed) {
                return Err(MapExportError::Cancelled);
            }
            transformer.transform_coords(cx, cy)?;
        }
    }

    let mut cursor = 0usize;
    let mut features = Vec::with_capacity(raw_features.len());
    let mut tree_items = Vec::with_capacity(raw_features.len());

    for (geom_opt, props) in raw_features {
        let Some(mut g) = geom_opt else {
            continue;
        };
        apply_coords(&mut g, &xs, &ys, &mut cursor);
        if let Some(bbox) = compute_geom_bbox(&g) {
            let idx = features.len();
            features.push(LoadedFeature {
                geom: g,
                bbox,
                props,
            });
            tree_items.push((bbox, idx));
        } else {
            skipped += 1;
        }
    }

    let tree = StrTree::build(tree_items);

    Ok(LoadedLayer {
        spec_index,
        features,
        tree,
        skipped_geometries: skipped,
        source_crs_resolved: detected_crs,
    })
}

fn load_geojson_file(
    path: &Path,
    out: &mut Vec<(Option<FeatureGeom>, Map<String, Value>)>,
    skipped: &mut u64,
    cancel: &Arc<AtomicBool>,
) -> Result<(), MapExportError> {
    let file = File::open(path)?;
    let mut reader = BufReader::with_capacity(128 * 1024, file);

    // Inspect first non-empty line to distinguish GeoJSONL vs multi-line FeatureCollection
    let mut first_line = String::new();
    loop {
        first_line.clear();
        let n = reader.read_line(&mut first_line)?;
        if n == 0 {
            return Ok(());
        }
        if !first_line.trim().is_empty() {
            break;
        }
    }

    let trimmed = first_line.trim();
    if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
        let ty = val.get("type").and_then(|v| v.as_str()).unwrap_or("");
        if ty == "FeatureCollection" {
            collect_geojson_value(&val, out, skipped);
            // Continue reading in case there are multiple FeatureCollection lines
        } else {
            collect_single_feature_or_geom(&val, out, skipped);
        }

        let mut line = String::new();
        let mut count = 0usize;
        loop {
            if count & 1023 == 0 && cancel.load(Ordering::Relaxed) {
                return Err(MapExportError::Cancelled);
            }
            line.clear();
            let n = reader.read_line(&mut line)?;
            if n == 0 {
                break;
            }
            let t = line.trim();
            if t.is_empty() {
                continue;
            }
            if let Ok(v) = serde_json::from_str::<Value>(t) {
                collect_geojson_value(&v, out, skipped);
            }
            count += 1;
        }
        return Ok(());
    }

    // Fallback: multi-line GeoJSON document
    let full_file = File::open(path)?;
    let doc: Value = serde_json::from_reader(BufReader::new(full_file))
        .map_err(|e| MapExportError::Gis(format!("Invalid GeoJSON {}: {e}", path.display())))?;
    collect_geojson_value(&doc, out, skipped);
    Ok(())
}

fn collect_geojson_value(
    val: &Value,
    out: &mut Vec<(Option<FeatureGeom>, Map<String, Value>)>,
    skipped: &mut u64,
) {
    let ty = val.get("type").and_then(|v| v.as_str()).unwrap_or("");
    if ty == "FeatureCollection" {
        if let Some(arr) = val.get("features").and_then(|v| v.as_array()) {
            out.reserve(arr.len());
            for f in arr {
                collect_single_feature_or_geom(f, out, skipped);
            }
        }
    } else {
        collect_single_feature_or_geom(val, out, skipped);
    }
}

fn collect_single_feature_or_geom(
    val: &Value,
    out: &mut Vec<(Option<FeatureGeom>, Map<String, Value>)>,
    skipped: &mut u64,
) {
    let ty = val.get("type").and_then(|v| v.as_str()).unwrap_or("");
    if ty == "Feature" {
        let props = val
            .get("properties")
            .and_then(|v| v.as_object())
            .cloned()
            .unwrap_or_default();
        let geom_val = val.get("geometry").unwrap_or(&Value::Null);
        match parse_geojson_geom(geom_val) {
            Some(g) => out.push((Some(g), props)),
            None => *skipped += 1,
        }
    } else if let Some(g) = parse_geojson_geom(val) {
        out.push((Some(g), Map::new()));
    } else if !val.is_null() {
        *skipped += 1;
    }
}

pub fn parse_geojson_geom(val: &Value) -> Option<FeatureGeom> {
    let obj = val.as_object()?;
    let ty = obj.get("type")?.as_str()?;
    match ty {
        "Point" => {
            let coords = obj.get("coordinates")?;
            let pt = parse_pos(coords)?;
            Some(FeatureGeom::Point(pt.0, pt.1))
        }
        "MultiPoint" => {
            let arr = obj.get("coordinates")?.as_array()?;
            let pts: Vec<(f64, f64)> = arr.iter().filter_map(parse_pos).collect();
            if pts.is_empty() {
                None
            } else {
                Some(FeatureGeom::MultiPoint(pts))
            }
        }
        "LineString" => {
            let pts = parse_pos_list(obj.get("coordinates")?)?;
            if pts.len() < 2 {
                None
            } else {
                Some(FeatureGeom::LineString(pts))
            }
        }
        "MultiLineString" => {
            let arr = obj.get("coordinates")?.as_array()?;
            let lines: Vec<Vec<(f64, f64)>> = arr
                .iter()
                .filter_map(parse_pos_list)
                .filter(|l| l.len() >= 2)
                .collect();
            if lines.is_empty() {
                None
            } else {
                Some(FeatureGeom::MultiLineString(lines))
            }
        }
        "Polygon" => {
            let rings = parse_polygon_rings(obj.get("coordinates")?)?;
            Some(FeatureGeom::Polygon(rings))
        }
        "MultiPolygon" => {
            let arr = obj.get("coordinates")?.as_array()?;
            let polys: Vec<Vec<Vec<(f64, f64)>>> =
                arr.iter().filter_map(parse_polygon_rings).collect();
            if polys.is_empty() {
                None
            } else {
                Some(FeatureGeom::MultiPolygon(polys))
            }
        }
        "GeometryCollection" => {
            let geoms = obj.get("geometries")?.as_array()?;
            let parsed: Vec<FeatureGeom> = geoms.iter().filter_map(parse_geojson_geom).collect();
            if parsed.is_empty() {
                None
            } else {
                Some(FeatureGeom::Collection(parsed))
            }
        }
        _ => None,
    }
}

fn parse_pos(val: &Value) -> Option<(f64, f64)> {
    let arr = val.as_array()?;
    if arr.len() < 2 {
        return None;
    }
    let x = arr[0].as_f64()?;
    let y = arr[1].as_f64()?;
    if x.is_finite() && y.is_finite() {
        Some((x, y))
    } else {
        None
    }
}

fn parse_pos_list(val: &Value) -> Option<Vec<(f64, f64)>> {
    let arr = val.as_array()?;
    let mut pts = Vec::with_capacity(arr.len());
    for item in arr {
        let pt = parse_pos(item)?;
        pts.push(pt);
    }
    Some(pts)
}

fn parse_polygon_rings(val: &Value) -> Option<Vec<Vec<(f64, f64)>>> {
    let arr = val.as_array()?;
    let mut rings = Vec::new();
    for (i, ring_val) in arr.iter().enumerate() {
        let pts = parse_pos_list(ring_val)?;
        if pts.len() >= 3 {
            rings.push(pts);
        } else if i == 0 {
            // Outer ring invalid
            return None;
        }
    }
    if rings.is_empty() {
        None
    } else {
        Some(rings)
    }
}

fn collect_coords(geom: &FeatureGeom, xs: &mut Vec<f64>, ys: &mut Vec<f64>) {
    match geom {
        FeatureGeom::Point(x, y) => {
            xs.push(*x);
            ys.push(*y);
        }
        FeatureGeom::MultiPoint(pts) | FeatureGeom::LineString(pts) => {
            for (x, y) in pts {
                xs.push(*x);
                ys.push(*y);
            }
        }
        FeatureGeom::MultiLineString(lines) | FeatureGeom::Polygon(lines) => {
            for line in lines {
                for (x, y) in line {
                    xs.push(*x);
                    ys.push(*y);
                }
            }
        }
        FeatureGeom::MultiPolygon(polys) => {
            for poly in polys {
                for ring in poly {
                    for (x, y) in ring {
                        xs.push(*x);
                        ys.push(*y);
                    }
                }
            }
        }
        FeatureGeom::Collection(items) => {
            for item in items {
                collect_coords(item, xs, ys);
            }
        }
    }
}

fn apply_coords(geom: &mut FeatureGeom, xs: &[f64], ys: &[f64], cursor: &mut usize) {
    match geom {
        FeatureGeom::Point(x, y) => {
            *x = xs[*cursor];
            *y = ys[*cursor];
            *cursor += 1;
        }
        FeatureGeom::MultiPoint(pts) | FeatureGeom::LineString(pts) => {
            for (x, y) in pts.iter_mut() {
                *x = xs[*cursor];
                *y = ys[*cursor];
                *cursor += 1;
            }
        }
        FeatureGeom::MultiLineString(lines) | FeatureGeom::Polygon(lines) => {
            for line in lines.iter_mut() {
                for (x, y) in line.iter_mut() {
                    *x = xs[*cursor];
                    *y = ys[*cursor];
                    *cursor += 1;
                }
            }
        }
        FeatureGeom::MultiPolygon(polys) => {
            for poly in polys.iter_mut() {
                for ring in poly.iter_mut() {
                    for (x, y) in ring.iter_mut() {
                        *x = xs[*cursor];
                        *y = ys[*cursor];
                        *cursor += 1;
                    }
                }
            }
        }
        FeatureGeom::Collection(items) => {
            for item in items.iter_mut() {
                apply_coords(item, xs, ys, cursor);
            }
        }
    }
}

fn compute_geom_bbox(geom: &FeatureGeom) -> Option<BBox> {
    let mut b = BBox::empty();
    let mut has_any = false;
    let mut push = |x: f64, y: f64| {
        if x.is_finite() && y.is_finite() {
            if x < b.min_x {
                b.min_x = x;
            }
            if y < b.min_y {
                b.min_y = y;
            }
            if x > b.max_x {
                b.max_x = x;
            }
            if y > b.max_y {
                b.max_y = y;
            }
            has_any = true;
        }
    };
    visit_coords(geom, &mut push);
    if has_any {
        Some(b)
    } else {
        None
    }
}

fn visit_coords<F: FnMut(f64, f64)>(geom: &FeatureGeom, f: &mut F) {
    match geom {
        FeatureGeom::Point(x, y) => f(*x, *y),
        FeatureGeom::MultiPoint(pts) | FeatureGeom::LineString(pts) => {
            for (x, y) in pts {
                f(*x, *y);
            }
        }
        FeatureGeom::MultiLineString(lines) | FeatureGeom::Polygon(lines) => {
            for line in lines {
                for (x, y) in line {
                    f(*x, *y);
                }
            }
        }
        FeatureGeom::MultiPolygon(polys) => {
            for poly in polys {
                for ring in poly {
                    for (x, y) in ring {
                        f(*x, *y);
                    }
                }
            }
        }
        FeatureGeom::Collection(items) => {
            for item in items {
                visit_coords(item, f);
            }
        }
    }
}

pub fn inspect_layer_fields_impl(
    source: &PrintLayerSource,
    gdal_bin: Option<&str>,
) -> Result<Vec<LayerFieldSummary>, MapExportError> {
    match source {
        PrintLayerSource::LocalFile {
            path,
            layer_name,
            encoding,
            open_options,
            ..
        } => {
            let p = Path::new(path);
            let is_geojson = p
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| {
                    matches!(
                        e.to_ascii_lowercase().as_str(),
                        "geojson" | "geojsonl" | "ndjson" | "json"
                    )
                })
                .unwrap_or(false);
            if is_geojson && layer_name.is_none() && !is_large_geojson_file(p) {
                return inspect_geojson_fields_from_file(p);
            }
            let mut env = BTreeMap::new();
            if let Some(enc) = encoding.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                env.insert("SHAPE_ENCODING".to_string(), enc.to_string());
            }
            let inspect = gdal_inspect(&GdalInspectRequest {
                path: path.clone(),
                open_options: open_options.clone(),
                gdal_bin: gdal_bin.map(ToOwned::to_owned),
                env,
            })?;
            let layer = if let Some(req_name) = layer_name.as_deref().filter(|s| !s.is_empty()) {
                inspect
                    .layers
                    .iter()
                    .find(|l| l.name == req_name)
                    .ok_or_else(|| {
                        MapExportError::Gis(format!("Layer '{req_name}' not found in {path}"))
                    })?
            } else {
                inspect
                    .layers
                    .first()
                    .ok_or_else(|| MapExportError::Gis(format!("No layers in {path}")))?
            };
            let gkind = normalize_geom_kind(layer.base_geometry_type.as_deref().unwrap_or("mixed"));
            Ok(layer
                .fields
                .iter()
                .map(|f| LayerFieldSummary {
                    name: f.name.clone(),
                    is_numeric: matches!(
                        f.field_type.as_str(),
                        "Integer" | "Integer64" | "Real"
                    ),
                    geometry_kind: gkind.to_string(),
                })
                .collect())
        }
        PrintLayerSource::GeojsonFile { path, .. } => inspect_geojson_fields_from_file(Path::new(path)),
        PrintLayerSource::InlineGeojson {
            feature_collection, ..
        } => {
            let mut features = Vec::new();
            let mut skipped = 0;
            collect_geojson_value(feature_collection, &mut features, &mut skipped);
            Ok(summarize_feature_fields(&features))
        }
    }
}

fn inspect_geojson_fields_from_file(path: &Path) -> Result<Vec<LayerFieldSummary>, MapExportError> {
    let mut raw = Vec::new();
    let mut skipped = 0;
    let cancel = Arc::new(AtomicBool::new(false));
    load_geojson_file(path, &mut raw, &mut skipped, &cancel)?;
    Ok(summarize_feature_fields(&raw))
}

fn summarize_feature_fields(
    features: &[(Option<FeatureGeom>, Map<String, Value>)],
) -> Vec<LayerFieldSummary> {
    let mut geom_kinds = BTreeSet::new();
    let mut field_numeric: BTreeMap<String, (bool, bool)> = BTreeMap::new(); // (seen_num, seen_non_num)

    for (g_opt, props) in features.iter().take(512) {
        if let Some(g) = g_opt {
            geom_kinds.insert(geom_kind_str(g));
        }
        for (k, v) in props {
            let entry = field_numeric.entry(k.clone()).or_insert((false, false));
            match v {
                Value::Number(_) => entry.0 = true,
                Value::Null => {}
                _ => entry.1 = true,
            }
        }
    }

    let gkind = if geom_kinds.len() == 1 {
        geom_kinds.into_iter().next().unwrap_or("mixed")
    } else {
        "mixed"
    };

    field_numeric
        .into_iter()
        .map(|(name, (seen_num, seen_non_num))| LayerFieldSummary {
            name,
            is_numeric: seen_num && !seen_non_num,
            geometry_kind: gkind.to_string(),
        })
        .collect()
}

fn geom_kind_str(geom: &FeatureGeom) -> &'static str {
    match geom {
        FeatureGeom::Point(_, _) | FeatureGeom::MultiPoint(_) => "point",
        FeatureGeom::LineString(_) | FeatureGeom::MultiLineString(_) => "line",
        FeatureGeom::Polygon(_) | FeatureGeom::MultiPolygon(_) => "polygon",
        FeatureGeom::Collection(_) => "mixed",
    }
}

fn normalize_geom_kind(base: &str) -> &'static str {
    let lower = base.to_ascii_lowercase();
    if lower.contains("point") {
        "point"
    } else if lower.contains("line") || lower.contains("curve") {
        "line"
    } else if lower.contains("polygon") || lower.contains("surface") {
        "polygon"
    } else {
        "mixed"
    }
}

const CATEGORIZED_PALETTE: &[&str] = &[
    "#1677ff", "#52c41a", "#fa8c16", "#eb2f96", "#722ed1", "#13c2c2", "#f5222d", "#faad14",
    "#2f54eb", "#a0d911", "#fadb14", "#1890ff", "#ff4d4f", "#36cfc9", "#9254de", "#ff7a45",
];

const GRADUATED_STOPS: &[[u8; 3]] = &[
    [219, 234, 254], // #dbeafe
    [96, 165, 250],  // #60a5fa
    [37, 99, 235],   // #2563eb
    [245, 158, 11],  // #f59e0b
    [220, 38, 38],   // #dc2626
];

pub fn classify_layer_rules_impl(
    source: &PrintLayerSource,
    field: &str,
    kind: crate::spec::StyleKind,
    method: crate::spec::GraduatedMethod,
    class_count: usize,
    base_symbol: &crate::spec::PrintSymbolSpec,
    gdal_bin: Option<&str>,
) -> Result<Vec<crate::spec::PrintStyleRule>, MapExportError> {
    use crate::spec::{GraduatedMethod, PrintStyleRule, StyleKind};

    let field = field.trim();
    if field.is_empty() || kind == StyleKind::Single {
        return Ok(Vec::new());
    }

    let cancel = Arc::new(AtomicBool::new(false));
    let empty_env = BTreeMap::new();
    let loaded = load_layer(0, source, gdal_bin, &empty_env, &cancel)?;

    match kind {
        StyleKind::Single => Ok(Vec::new()),
        StyleKind::Categorized => {
            let mut seen: BTreeMap<String, Value> = BTreeMap::new();
            for feat in &loaded.features {
                let Some(val) = feat.props.get(field) else {
                    continue;
                };
                if val.is_null() {
                    continue;
                }
                let key = match val {
                    Value::String(s) => {
                        let t = s.trim();
                        if t.is_empty() {
                            continue;
                        }
                        t.to_string()
                    }
                    Value::Number(n) => n.to_string(),
                    Value::Bool(b) => b.to_string(),
                    _ => continue,
                };
                seen.entry(key).or_insert_with(|| val.clone());
                if seen.len() >= 64 {
                    break;
                }
            }

            let rules = seen
                .into_iter()
                .enumerate()
                .map(|(i, (label, val))| {
                    let color = CATEGORIZED_PALETTE[i % CATEGORIZED_PALETTE.len()];
                    PrintStyleRule {
                        label,
                        value: Some(val),
                        min: None,
                        max: None,
                        inclusive_max: false,
                        symbol: symbol_with_color(base_symbol, color),
                    }
                })
                .collect();
            Ok(rules)
        }
        StyleKind::Graduated => {
            let mut nums: Vec<f64> = loaded
                .features
                .iter()
                .filter_map(|f| f.props.get(field).and_then(value_as_f64))
                .collect();
            if nums.is_empty() {
                return Ok(Vec::new());
            }
            nums.sort_by(|a, b| a.total_cmp(b));
            let k = class_count.clamp(3, 9);
            let min_v = nums[0];
            let max_v = nums[nums.len() - 1];

            if (max_v - min_v).abs() < 1e-12 {
                let color = sample_graduated_ramp(0.5);
                return Ok(vec![PrintStyleRule {
                    label: format_break_range(min_v, max_v),
                    value: None,
                    min: Some(min_v),
                    max: Some(max_v),
                    inclusive_max: true,
                    symbol: symbol_with_color(base_symbol, &color),
                }]);
            }

            let mut breaks = Vec::with_capacity(k + 1);
            breaks.push(min_v);
            match method {
                GraduatedMethod::EqualInterval => {
                    let step = (max_v - min_v) / (k as f64);
                    for i in 1..k {
                        breaks.push(min_v + step * (i as f64));
                    }
                }
                GraduatedMethod::Quantile => {
                    let n = nums.len();
                    for i in 1..k {
                        let idx = (i * (n - 1)) / k;
                        let val = nums[idx];
                        if val > *breaks.last().unwrap() {
                            breaks.push(val);
                        }
                    }
                }
            }
            if *breaks.last().unwrap() < max_v {
                breaks.push(max_v);
            } else {
                *breaks.last_mut().unwrap() = max_v;
            }

            let actual_k = breaks.len().saturating_sub(1);
            let mut rules = Vec::with_capacity(actual_k);
            for i in 0..actual_k {
                let lo = breaks[i];
                let hi = breaks[i + 1];
                let t = if actual_k <= 1 {
                    0.5
                } else {
                    (i as f64) / ((actual_k - 1) as f64)
                };
                let color = sample_graduated_ramp(t);
                rules.push(PrintStyleRule {
                    label: format_break_range(lo, hi),
                    value: None,
                    min: Some(lo),
                    max: Some(hi),
                    inclusive_max: i + 1 == actual_k,
                    symbol: symbol_with_color(base_symbol, &color),
                });
            }
            Ok(rules)
        }
    }
}

fn value_as_f64(val: &Value) -> Option<f64> {
    match val {
        Value::Number(n) => n.as_f64().filter(|x| x.is_finite()),
        Value::String(s) => s.trim().parse::<f64>().ok().filter(|x| x.is_finite()),
        _ => None,
    }
}

fn sample_graduated_ramp(t: f64) -> String {
    let t = t.clamp(0.0, 1.0);
    let segs = GRADUATED_STOPS.len() - 1;
    let scaled = t * (segs as f64);
    let idx = (scaled.floor() as usize).min(segs - 1);
    let frac = scaled - (idx as f64);
    let c0 = GRADUATED_STOPS[idx];
    let c1 = GRADUATED_STOPS[idx + 1];
    let r = (c0[0] as f64 + (c1[0] as f64 - c0[0] as f64) * frac).round() as u8;
    let g = (c0[1] as f64 + (c1[1] as f64 - c0[1] as f64) * frac).round() as u8;
    let b = (c0[2] as f64 + (c1[2] as f64 - c0[2] as f64) * frac).round() as u8;
    format!("#{r:02x}{g:02x}{b:02x}")
}

fn format_break_range(lo: f64, hi: f64) -> String {
    if (lo.fract().abs() < 1e-6) && (hi.fract().abs() < 1e-6) {
        format!("{:.0} ~ {:.0}", lo, hi)
    } else {
        format!("{:.2} ~ {:.2}", lo, hi)
    }
}

fn symbol_with_color(base: &crate::spec::PrintSymbolSpec, hex: &str) -> crate::spec::PrintSymbolSpec {
    use crate::spec::PrintSymbolSpec;
    match base {
        PrintSymbolSpec::Point {
            shape,
            icon_path,
            size_mm,
            rotation_deg,
            stroke_color,
            stroke_width_mm,
            ..
        } => PrintSymbolSpec::Point {
            shape: *shape,
            icon_path: icon_path.clone(),
            size_mm: *size_mm,
            rotation_deg: *rotation_deg,
            color: hex.to_string(),
            stroke_color: stroke_color.clone(),
            stroke_width_mm: *stroke_width_mm,
        },
        PrintSymbolSpec::Line {
            width_mm,
            dash_array_mm,
            line_cap,
            line_join,
            ..
        } => PrintSymbolSpec::Line {
            color: hex.to_string(),
            width_mm: *width_mm,
            dash_array_mm: dash_array_mm.clone(),
            line_cap: *line_cap,
            line_join: *line_join,
        },
        PrintSymbolSpec::Polygon {
            fill_opacity,
            stroke_color,
            stroke_width_mm,
            dash_array_mm,
            ..
        } => PrintSymbolSpec::Polygon {
            fill_color: hex.to_string(),
            fill_opacity: *fill_opacity,
            stroke_color: stroke_color.clone(),
            stroke_width_mm: *stroke_width_mm,
            dash_array_mm: dash_array_mm.clone(),
        },
    }
}
