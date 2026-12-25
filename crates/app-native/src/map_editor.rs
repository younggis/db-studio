//! Interactive GIS Layer Editor state, snapping, vertex/edge editing,
//! reference image decoding, and interactive GCP georeferencing (`[rust-only]`).

use std::path::Path;

use egui::Color32;
use gis_core::gdal_ffi::{gdal_inspect_raster, gdal_read_raster_band, GdalInspectRasterRequest};
use gis_core::georef::{
    pixel_to_map, solve_georeference, GeorefSolution, GeorefTransformMode, GroundControlPoint,
};
use gis_core::layer_edit::{
    make_valid_edit_geometry, translate_geojson_geometry, validate_edit_geometry_with_geos,
    EditFeature, EditFieldDef, EditGeometryType, EditLayerSession, FeatureSyncState,
    GeometryValidationResult,
};
use gis_core::snapping::{SnapConfig, SnapExcludeVertex, SnapIndex, SnapResult};
use serde_json::{json, Map, Value};

pub const DEFAULT_VIEWPORT_4326: [f64; 4] = [116.25, 39.80, 116.55, 40.00];
pub const MAX_REFERENCE_IMAGE_DIM: u32 = 4096;
const EARTH_RADIUS_M: f64 = 6_378_137.0;
const MERCATOR_MAX_M: f64 = 20_037_508.342_789_244;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EditorToolMode {
    #[default]
    Select,
    Pan,
    Draw,
    EditVertices,
    AdjustEdge,
    PickGcp,
}

impl EditorToolMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Select => "选择/移动",
            Self::Pan => "平移画布",
            Self::Draw => "绘制要素",
            Self::EditVertices => "编辑节点",
            Self::AdjustEdge => "调整边界",
            Self::PickGcp => "拾取控制点",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditorCrsKind {
    Geographic4326,
    WebMercator3857,
    OtherProjected,
}

pub fn detect_editor_crs_kind(crs: &str) -> EditorCrsKind {
    let norm = crs.trim().to_ascii_uppercase();
    if norm.is_empty()
        || norm == "EPSG:4326"
        || norm == "EPSG:4490"
        || norm == "CRS:84"
        || norm == "OGC:CRS84"
        || norm.contains("WGS 84")
        || norm.contains("WGS84")
        || norm.contains("CGCS2000")
        || norm.contains("AUTHORITY[\"EPSG\",\"4326\"]")
        || norm.contains("AUTHORITY[\"EPSG\",\"4490\"]")
    {
        if !norm.contains("PSEUDO") && !norm.contains("3857") && !norm.contains("MERCATOR") {
            return EditorCrsKind::Geographic4326;
        }
    }
    if norm == "EPSG:3857"
        || norm == "EPSG:900913"
        || norm == "EPSG:3785"
        || norm == "EPSG:102100"
        || norm.contains("AUTHORITY[\"EPSG\",\"3857\"]")
        || norm.contains("WEB MERCATOR")
        || norm.contains("PSEUDO-MERCATOR")
    {
        return EditorCrsKind::WebMercator3857;
    }
    EditorCrsKind::OtherProjected
}

pub fn lon_lat_to_3857(lon: f64, lat: f64) -> [f64; 2] {
    let clamped_lat = lat.clamp(-85.051_128_78, 85.051_128_78);
    let x = lon.to_radians() * EARTH_RADIUS_M;
    let y = (std::f64::consts::FRAC_PI_4 + 0.5 * clamped_lat.to_radians())
        .tan()
        .ln()
        * EARTH_RADIUS_M;
    [
        x.clamp(-MERCATOR_MAX_M, MERCATOR_MAX_M),
        y.clamp(-MERCATOR_MAX_M, MERCATOR_MAX_M),
    ]
}

pub fn default_viewport_bounds(crs: &str) -> [f64; 4] {
    match detect_editor_crs_kind(crs) {
        EditorCrsKind::Geographic4326 => DEFAULT_VIEWPORT_4326,
        EditorCrsKind::WebMercator3857 => {
            let bl = lon_lat_to_3857(DEFAULT_VIEWPORT_4326[0], DEFAULT_VIEWPORT_4326[1]);
            let tr = lon_lat_to_3857(DEFAULT_VIEWPORT_4326[2], DEFAULT_VIEWPORT_4326[3]);
            [bl[0], bl[1], tr[0], tr[1]]
        }
        EditorCrsKind::OtherProjected => [0.0, 0.0, 1000.0, 1000.0],
    }
}

pub fn basemap_crs_warning(crs: &str) -> Option<&'static str> {
    match detect_editor_crs_kind(crs) {
        EditorCrsKind::OtherProjected => Some(
            "当前图层使用非 4326/3857 投影坐标系，已暂停在线 XYZ 底图叠加；仍可基于参考图与已有要素坐标进行配准与矢量化",
        ),
        _ => None,
    }
}

pub fn parse_epsg_code(crs: &str) -> Option<i32> {
    let trimmed = crs.trim();
    if let Some(rest) = trimmed
        .strip_prefix("EPSG:")
        .or_else(|| trimmed.strip_prefix("epsg:"))
    {
        return rest.trim().parse::<i32>().ok();
    }
    if let Some(pos) = trimmed.rfind("AUTHORITY[\"EPSG\",\"") {
        let tail = &trimmed[pos + 18..];
        if let Some(end) = tail.find('"') {
            return tail[..end].parse::<i32>().ok();
        }
    }
    None
}

#[derive(Debug, Clone)]
pub struct DecodedReferenceImage {
    pub path: String,
    pub width: u32,
    pub height: u32,
    pub original_width: u32,
    pub original_height: u32,
    pub rgba: Vec<u8>,
}

fn downsample_rgba_if_needed(
    img: image::DynamicImage,
    max_dim: u32,
) -> (u32, u32, u32, u32, Vec<u8>) {
    let orig_w = img.width();
    let orig_h = img.height();
    let capped = max_dim.max(1);
    let resized = if orig_w > capped || orig_h > capped {
        img.resize(capped, capped, image::imageops::FilterType::Triangle)
    } else {
        img
    };
    let rgba = resized.to_rgba8();
    let (w, h) = rgba.dimensions();
    (w, h, orig_w, orig_h, rgba.into_raw())
}

pub fn decode_reference_image_from_bytes(
    bytes: &[u8],
    path_label: &str,
    max_dim: u32,
) -> Result<DecodedReferenceImage, String> {
    let dyn_img = image::load_from_memory(bytes)
        .map_err(|e| format!("无法解码参考图片「{path_label}」: {e}"))?;
    let (width, height, original_width, original_height, rgba) =
        downsample_rgba_if_needed(dyn_img, max_dim);
    Ok(DecodedReferenceImage {
        path: path_label.to_string(),
        width,
        height,
        original_width,
        original_height,
        rgba,
    })
}

fn decode_raster_via_gdal(path: &str, max_dim: u32) -> Result<DecodedReferenceImage, String> {
    let info = gdal_inspect_raster(&GdalInspectRasterRequest {
        path: path.to_string(),
        gdal_bin: None,
        env: Default::default(),
    })
    .map_err(|e| format!("无法通过 GDAL 读取栅格参考图: {e}"))?;

    if info.width <= 0 || info.height <= 0 || info.band_count <= 0 {
        return Err("栅格参考图尺寸或波段无效".into());
    }
    let orig_w = info.width as u32;
    let orig_h = info.height as u32;
    let max_pixels = 64_000_000_u64;
    let read_bands = info.band_count.min(4);

    let mut band_arrays = Vec::with_capacity(read_bands as usize);
    for b in 1..=read_bands {
        let arr = gdal_read_raster_band(path, b, max_pixels)
            .map_err(|e| format!("读取栅格第 {b} 波段失败: {e}"))?;
        band_arrays.push(arr);
    }

    let pixel_count = (orig_w as usize) * (orig_h as usize);
    let mut rgba = vec![255u8; pixel_count * 4];

    let normalize_channel = |vals: &[f64], nodata: Option<f64>| -> (f64, f64) {
        let mut min_v = f64::INFINITY;
        let mut max_v = f64::NEG_INFINITY;
        for &v in vals {
            if !v.is_finite() {
                continue;
            }
            if let Some(nd) = nodata {
                if (v - nd).abs() < 1e-12 {
                    continue;
                }
            }
            if v < min_v {
                min_v = v;
            }
            if v > max_v {
                max_v = v;
            }
        }
        if !min_v.is_finite() || !max_v.is_finite() {
            (0.0, 255.0)
        } else if min_v >= 0.0 && max_v <= 255.0 && (max_v - min_v) > 1.0 {
            (0.0, 255.0)
        } else if (max_v - min_v).abs() <= 1e-12 {
            (min_v, min_v + 1.0)
        } else {
            (min_v, max_v)
        }
    };

    let to_u8 = |v: f64, lo: f64, hi: f64| -> u8 {
        if !v.is_finite() {
            return 0;
        }
        let norm = ((v - lo) / (hi - lo)).clamp(0.0, 1.0);
        (norm * 255.0).round() as u8
    };

    if read_bands == 1 {
        let b0 = &band_arrays[0];
        let (lo, hi) = normalize_channel(&b0.values, b0.nodata);
        for i in 0..pixel_count {
            let v = b0.values[i];
            let is_nd = !v.is_finite()
                || b0.nodata.is_some_and(|nd| (v - nd).abs() < 1e-12);
            let g = to_u8(v, lo, hi);
            let off = i * 4;
            rgba[off] = g;
            rgba[off + 1] = g;
            rgba[off + 2] = g;
            rgba[off + 3] = if is_nd { 0 } else { 255 };
        }
    } else {
        let ranges: Vec<(f64, f64)> = band_arrays
            .iter()
            .map(|b| normalize_channel(&b.values, b.nodata))
            .collect();
        for i in 0..pixel_count {
            let off = i * 4;
            let mut is_nd = false;
            for ch in 0..3 {
                let b = &band_arrays[ch.min(band_arrays.len() - 1)];
                let v = b.values[i];
                if !v.is_finite() || b.nodata.is_some_and(|nd| (v - nd).abs() < 1e-12) {
                    is_nd = true;
                }
                let (lo, hi) = ranges[ch.min(ranges.len() - 1)];
                rgba[off + ch] = to_u8(v, lo, hi);
            }
            if band_arrays.len() >= 4 {
                let ba = &band_arrays[3];
                let (lo, hi) = ranges[3];
                rgba[off + 3] = if is_nd { 0 } else { to_u8(ba.values[i], lo, hi) };
            } else {
                rgba[off + 3] = if is_nd { 0 } else { 255 };
            }
        }
    }

    let buf = image::RgbaImage::from_raw(orig_w, orig_h, rgba)
        .ok_or_else(|| "构建栅格 RGBA 缓冲区失败".to_string())?;
    let dyn_img = image::DynamicImage::ImageRgba8(buf);
    let (width, height, original_width, original_height, out_rgba) =
        downsample_rgba_if_needed(dyn_img, max_dim);
    Ok(DecodedReferenceImage {
        path: path.to_string(),
        width,
        height,
        original_width,
        original_height,
        rgba: out_rgba,
    })
}

pub fn decode_reference_image(path: &str, max_dim: u32) -> Result<DecodedReferenceImage, String> {
    let p = Path::new(path);
    let ext = p
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    if matches!(ext.as_str(), "tif" | "tiff") {
        if let Ok(decoded) = decode_raster_via_gdal(path, max_dim) {
            return Ok(decoded);
        }
    }
    let bytes = std::fs::read(p).map_err(|e| format!("读取参考图片失败: {e}"))?;
    match decode_reference_image_from_bytes(&bytes, path, max_dim) {
        Ok(decoded) => Ok(decoded),
        Err(img_err) => {
            if let Ok(decoded) = decode_raster_via_gdal(path, max_dim) {
                Ok(decoded)
            } else {
                Err(img_err)
            }
        }
    }
}

#[cfg(test)]
pub fn encode_rgba_to_png_bytes(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, String> {
    let img = image::RgbaImage::from_raw(width, height, rgba.to_vec())
        .ok_or_else(|| "Invalid RGBA buffer dimensions".to_string())?;
    let mut out = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(img)
        .write_to(&mut out, image::ImageFormat::Png)
        .map_err(|e| e.to_string())?;
    Ok(out.into_inner())
}

#[derive(Clone)]
pub struct ReferenceImageState {
    pub path: String,
    pub width: u32,
    pub height: u32,
    pub original_width: u32,
    pub original_height: u32,
    pub rgba: Vec<u8>,
    pub texture: Option<egui::TextureHandle>,
    pub opacity: f32,
    pub visible: bool,
    pub preview_zoom: f32,
    pub preview_pan: [f32; 2],
}

impl ReferenceImageState {
    pub fn from_decoded(decoded: DecodedReferenceImage) -> Self {
        Self {
            path: decoded.path,
            width: decoded.width,
            height: decoded.height,
            original_width: decoded.original_width,
            original_height: decoded.original_height,
            rgba: decoded.rgba,
            texture: None,
            opacity: 0.75,
            visible: true,
            preview_zoom: 1.0,
            preview_pan: [0.0, 0.0],
        }
    }

    pub fn ensure_texture(&mut self, ctx: &egui::Context) -> Option<egui::TextureId> {
        if self.texture.is_none() && self.width > 0 && self.height > 0 && !self.rgba.is_empty() {
            let color_image = egui::ColorImage::from_rgba_unmultiplied(
                [self.width as usize, self.height as usize],
                &self.rgba,
            );
            let name = format!("gis_editor_ref_{}_{}x{}", self.path, self.width, self.height);
            self.texture = Some(ctx.load_texture(name, color_image, egui::TextureOptions::LINEAR));
        }
        self.texture.as_ref().map(|t| t.id())
    }
}

#[derive(Debug, Clone)]
pub struct EditablePart {
    pub part_index: usize,
    pub coords: Vec<[f64; 2]>,
    pub is_closed_ring: bool,
    pub is_point: bool,
}

pub fn extract_editable_parts(geom: &Value) -> Vec<EditablePart> {
    let mut parts = Vec::new();
    let mut counter = 0usize;
    extract_parts_rec(geom, &mut counter, &mut parts);
    parts
}

fn parse_xy_val(v: &Value) -> Option<[f64; 2]> {
    let arr = v.as_array()?;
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

fn parse_seq_val(v: &Value) -> Vec<[f64; 2]> {
    v.as_array()
        .map(|a| a.iter().filter_map(parse_xy_val).collect())
        .unwrap_or_default()
}

fn extract_parts_rec(geom: &Value, counter: &mut usize, out: &mut Vec<EditablePart>) {
    let Some(gtype) = geom.get("type").and_then(|v| v.as_str()) else {
        return;
    };
    match gtype {
        "Point" => {
            if let Some(xy) = geom.get("coordinates").and_then(parse_xy_val) {
                let p_idx = *counter;
                *counter += 1;
                out.push(EditablePart {
                    part_index: p_idx,
                    coords: vec![xy],
                    is_closed_ring: false,
                    is_point: true,
                });
            }
        }
        "MultiPoint" => {
            if let Some(arr) = geom.get("coordinates").and_then(|v| v.as_array()) {
                for item in arr {
                    if let Some(xy) = parse_xy_val(item) {
                        let p_idx = *counter;
                        *counter += 1;
                        out.push(EditablePart {
                            part_index: p_idx,
                            coords: vec![xy],
                            is_closed_ring: false,
                            is_point: true,
                        });
                    }
                }
            }
        }
        "LineString" => {
            let coords = geom.get("coordinates").map(parse_seq_val).unwrap_or_default();
            if !coords.is_empty() {
                let p_idx = *counter;
                *counter += 1;
                out.push(EditablePart {
                    part_index: p_idx,
                    coords,
                    is_closed_ring: false,
                    is_point: false,
                });
            }
        }
        "MultiLineString" => {
            if let Some(lines) = geom.get("coordinates").and_then(|v| v.as_array()) {
                for line in lines {
                    let coords = parse_seq_val(line);
                    if !coords.is_empty() {
                        let p_idx = *counter;
                        *counter += 1;
                        out.push(EditablePart {
                            part_index: p_idx,
                            coords,
                            is_closed_ring: false,
                            is_point: false,
                        });
                    }
                }
            }
        }
        "Polygon" => {
            if let Some(rings) = geom.get("coordinates").and_then(|v| v.as_array()) {
                for ring in rings {
                    let coords = parse_seq_val(ring);
                    if !coords.is_empty() {
                        let p_idx = *counter;
                        *counter += 1;
                        let is_closed = coords.len() >= 2 && coords.first() == coords.last();
                        out.push(EditablePart {
                            part_index: p_idx,
                            coords,
                            is_closed_ring: is_closed,
                            is_point: false,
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
                            let coords = parse_seq_val(ring);
                            if !coords.is_empty() {
                                let p_idx = *counter;
                                *counter += 1;
                                let is_closed =
                                    coords.len() >= 2 && coords.first() == coords.last();
                                out.push(EditablePart {
                                    part_index: p_idx,
                                    coords,
                                    is_closed_ring: is_closed,
                                    is_point: false,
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
                    extract_parts_rec(sub, counter, out);
                }
            }
        }
        _ => {}
    }
}

fn dist_sq_to_segment_world(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> (f64, [f64; 2]) {
    let abx = b[0] - a[0];
    let aby = b[1] - a[1];
    let len2 = abx * abx + aby * aby;
    if len2 <= 1e-24 {
        let dx = p[0] - a[0];
        let dy = p[1] - a[1];
        return (dx * dx + dy * dy, a);
    }
    let t = (((p[0] - a[0]) * abx + (p[1] - a[1]) * aby) / len2).clamp(0.0, 1.0);
    let proj = [a[0] + abx * t, a[1] + aby * t];
    let dx = p[0] - proj[0];
    let dy = p[1] - proj[1];
    (dx * dx + dy * dy, proj)
}

fn point_in_ring_world(ring: &[[f64; 2]], p: [f64; 2]) -> bool {
    if ring.len() < 3 {
        return false;
    }
    let mut inside = false;
    let mut j = ring.len() - 1;
    for i in 0..ring.len() {
        let xi = ring[i][0];
        let yi = ring[i][1];
        let xj = ring[j][0];
        let yj = ring[j][1];
        let intersect = ((yi > p[1]) != (yj > p[1]))
            && (p[0] < (xj - xi) * (p[1] - yi) / (yj - yi + 1e-18) + xi);
        if intersect {
            inside = !inside;
        }
        j = i;
    }
    inside
}

fn compute_geom_bounds(geom: &Value, bounds: &mut [f64; 4]) {
    for part in extract_editable_parts(geom) {
        for [x, y] in part.coords {
            if x < bounds[0] {
                bounds[0] = x;
            }
            if y < bounds[1] {
                bounds[1] = y;
            }
            if x > bounds[2] {
                bounds[2] = x;
            }
            if y > bounds[3] {
                bounds[3] = y;
            }
        }
    }
}

pub fn compute_features_bounds(features: &[EditFeature]) -> Option<[f64; 4]> {
    let mut b = [
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    ];
    for f in features {
        if f.state == FeatureSyncState::Deleted {
            continue;
        }
        if let Some(ref g) = f.geometry {
            compute_geom_bounds(g, &mut b);
        }
    }
    if b[0].is_finite() && b[1].is_finite() && b[2].is_finite() && b[3].is_finite() {
        Some(b)
    } else {
        None
    }
}

#[derive(Debug, Clone)]
pub enum DragKind {
    MoveFeature {
        feature_idx: usize,
        start_world: [f64; 2],
        orig_geometry: Value,
    },
    MoveVertex {
        feature_idx: usize,
        part_idx: usize,
        vertex_idx: usize,
    },
    AdjustEdge {
        feature_idx: usize,
        part_idx: usize,
        segment_idx: usize,
        start_world: [f64; 2],
    },
}

#[derive(Debug, Clone)]
pub struct EditorDragState {
    pub kind: DragKind,
    pub preview_geometry: Option<Value>,
}

pub struct GisEditorState {
    pub session: EditLayerSession,
    pub revision: u64,
    pub tool_mode: EditorToolMode,
    pub snap_config: SnapConfig,
    pub snap_index: SnapIndex,
    pub last_snap: Option<SnapResult>,
    pub selected_feature_idx: Option<usize>,
    pub selected_vertex: Option<(usize, usize)>,
    pub sketch_points: Vec<[f64; 2]>,
    pub hover_world: Option<[f64; 2]>,
    pub drag_state: Option<EditorDragState>,
    pub reference_image: Option<ReferenceImageState>,
    pub gcps: Vec<GroundControlPoint>,
    pub next_gcp_seq: usize,
    pub georef_mode: GeorefTransformMode,
    pub georef_solution: Option<GeorefSolution>,
    pub georef_error: Option<String>,
    pub active_gcp_id: Option<String>,
    pub pending_pixel_xy: Option<[f64; 2]>,
    pub auto_fitted_georef: bool,
    pub validation_status: Option<GeometryValidationResult>,
    pub truncated: bool,
    pub omitted_rows: usize,
    pub load_warnings: Vec<String>,
    pub spatial_type: String,
    pub srid: i32,
    pub source_database: Option<String>,
    pub last_error: Option<String>,
    pub pending_viewport_fit: Option<[f64; 4]>,
    pub active_color: Color32,
}

impl GisEditorState {
    pub fn new_empty(
        layer_name: impl Into<String>,
        geometry_type: EditGeometryType,
        crs: impl Into<String>,
        fields: Vec<EditFieldDef>,
    ) -> Result<Self, String> {
        let crs_str = crs.into();
        let session = EditLayerSession::new_layer(layer_name, geometry_type, &crs_str, fields)
            .map_err(|e| e.to_string())?;
        let srid = parse_epsg_code(&session.crs).unwrap_or(4326);
        let init_bounds = default_viewport_bounds(&session.crs);
        Ok(Self {
            session,
            revision: 1,
            tool_mode: EditorToolMode::Draw,
            snap_config: SnapConfig::default(),
            snap_index: SnapIndex::default(),
            last_snap: None,
            selected_feature_idx: None,
            selected_vertex: None,
            sketch_points: Vec::new(),
            hover_world: None,
            drag_state: None,
            reference_image: None,
            gcps: Vec::new(),
            next_gcp_seq: 1,
            georef_mode: GeorefTransformMode::Affine,
            georef_solution: None,
            georef_error: None,
            active_gcp_id: None,
            pending_pixel_xy: None,
            auto_fitted_georef: false,
            validation_status: None,
            truncated: false,
            omitted_rows: 0,
            load_warnings: Vec::new(),
            spatial_type: "geometry".into(),
            srid,
            source_database: None,
            last_error: None,
            pending_viewport_fit: Some(init_bounds),
            active_color: Color32::from_rgb(0x25, 0x63, 0xEB),
        })
    }

    pub fn from_loaded_session(
        session: EditLayerSession,
        srid: Option<i32>,
        spatial_type: Option<String>,
        truncated: bool,
        omitted_rows: usize,
        load_warnings: Vec<String>,
    ) -> Self {
        let resolved_srid = srid
            .filter(|&s| s > 0)
            .or_else(|| parse_epsg_code(&session.crs))
            .unwrap_or(4326);
        let bounds = compute_features_bounds(&session.features)
            .unwrap_or_else(|| default_viewport_bounds(&session.crs));
        let mut state = Self {
            session,
            revision: 1,
            tool_mode: EditorToolMode::Select,
            snap_config: SnapConfig::default(),
            snap_index: SnapIndex::default(),
            last_snap: None,
            selected_feature_idx: None,
            selected_vertex: None,
            sketch_points: Vec::new(),
            hover_world: None,
            drag_state: None,
            reference_image: None,
            gcps: Vec::new(),
            next_gcp_seq: 1,
            georef_mode: GeorefTransformMode::Affine,
            georef_solution: None,
            georef_error: None,
            active_gcp_id: None,
            pending_pixel_xy: None,
            auto_fitted_georef: false,
            validation_status: None,
            truncated,
            omitted_rows,
            load_warnings,
            spatial_type: spatial_type.unwrap_or_else(|| "geometry".into()),
            srid: resolved_srid,
            source_database: None,
            last_error: None,
            pending_viewport_fit: Some(bounds),
            active_color: Color32::from_rgb(0x25, 0x63, 0xEB),
        };
        state.rebuild_snap_index();
        state
    }

    pub fn new_default() -> Self {
        let default_fields = vec![EditFieldDef {
            name: "name".into(),
            data_type: gis_core::layer_edit::FieldDataType::String,
            nullable: true,
            default_value: None,
            width: Some(120),
            primary_key: false,
            auto_generated: false,
        }];
        Self::new_empty("new_layer", EditGeometryType::Polygon, "EPSG:4326", default_fields)
            .expect("default empty edit layer should always be valid")
    }

    pub fn replace_session_keeping_reference(&mut self, mut next: Self) {
        next.reference_image = self.reference_image.take();
        next.gcps = std::mem::take(&mut self.gcps);
        next.next_gcp_seq = self.next_gcp_seq;
        next.georef_mode = self.georef_mode;
        next.georef_solution = self.georef_solution.take();
        next.georef_error = self.georef_error.take();
        next.active_gcp_id = self.active_gcp_id.take();
        next.pending_pixel_xy = self.pending_pixel_xy.take();
        next.auto_fitted_georef = self.auto_fitted_georef;
        *self = next;
    }

    pub fn set_crs(&mut self, crs: &str) {
        let trimmed = crs.trim();
        if trimmed.is_empty() {
            return;
        }
        self.session.crs = trimmed.to_string();
        if let Some(code) = parse_epsg_code(trimmed) {
            self.srid = code;
        }
        if self.session.features.is_empty() && self.georef_solution.is_none() {
            self.pending_viewport_fit = Some(default_viewport_bounds(&self.session.crs));
        }
        self.revision += 1;
    }

    pub fn rebuild_snap_index(&mut self) {
        let geoms: Vec<Option<Value>> = self
            .session
            .features
            .iter()
            .map(|f| {
                if f.state == FeatureSyncState::Deleted {
                    None
                } else {
                    f.geometry.clone()
                }
            })
            .collect();
        self.snap_index = SnapIndex::from_geojson_geometries(&geoms);
    }

    pub fn query_snap(
        &mut self,
        cursor: [f64; 2],
        scale_px_per_world: f64,
        exclude: Option<SnapExcludeVertex>,
    ) -> SnapResult {
        let res = self
            .snap_index
            .snap(cursor, scale_px_per_world, &self.snap_config, exclude);
        self.last_snap = if res.snapped { Some(res) } else { None };
        res
    }

    pub fn is_polygon_mode(&self) -> bool {
        matches!(
            self.session.geometry_type,
            EditGeometryType::Polygon | EditGeometryType::MultiPolygon
        )
    }

    pub fn is_point_mode(&self) -> bool {
        matches!(
            self.session.geometry_type,
            EditGeometryType::Point | EditGeometryType::MultiPoint
        )
    }

    pub fn select_feature(&mut self, idx: Option<usize>) {
        self.selected_feature_idx = idx.filter(|&i| i < self.session.features.len());
        self.selected_vertex = None;
        self.validate_selected_geometry();
    }

    pub fn validate_selected_geometry(&mut self) -> Option<GeometryValidationResult> {
        let idx = self.selected_feature_idx?;
        let feat = self.session.features.get(idx)?;
        let geom = feat.geometry.as_ref()?;
        let res = validate_edit_geometry_with_geos(geom, Some(self.session.geometry_type), None);
        self.validation_status = Some(res.clone());
        Some(res)
    }

    pub fn repair_selected_geometry(&mut self) -> Result<bool, String> {
        let idx = self
            .selected_feature_idx
            .ok_or_else(|| "请先选择要修复的要素".to_string())?;
        let geom = self
            .session
            .features
            .get(idx)
            .and_then(|f| f.geometry.as_ref())
            .ok_or_else(|| "选中要素没有几何对象".to_string())?
            .clone();
        let repaired = make_valid_edit_geometry(&geom, None).map_err(|e| e.to_string())?;
        self.commit_repaired_geometry(idx, repaired)
    }

    fn commit_repaired_geometry(&mut self, idx: usize, repaired: Value) -> Result<bool, String> {
        self.session
            .replace_geometry(idx, Some(repaired))
            .map_err(|e| {
                let s = e.to_string();
                self.last_error = Some(s.clone());
                s
            })?;
        self.revision += 1;
        self.rebuild_snap_index();
        self.validate_selected_geometry();
        self.last_error = None;
        Ok(true)
    }

    pub fn commit_sketch_point(
        &mut self,
        cursor: [f64; 2],
        scale_px_per_world: f64,
    ) -> Result<Option<usize>, String> {
        let snapped = self.query_snap(cursor, scale_px_per_world, None);
        let pt = snapped.point;
        if self.is_point_mode() {
            let geom = if self.session.geometry_type == EditGeometryType::MultiPoint {
                json!({ "type": "MultiPoint", "coordinates": [pt] })
            } else {
                json!({ "type": "Point", "coordinates": pt })
            };
            let idx = self
                .session
                .add_feature(geom, None)
                .map_err(|e| e.to_string())?;
            self.revision += 1;
            self.rebuild_snap_index();
            self.select_feature(Some(idx));
            self.last_error = None;
            return Ok(Some(idx));
        }
        self.sketch_points.push(pt);
        self.last_error = None;
        Ok(None)
    }

    pub fn pop_sketch_point(&mut self) {
        self.sketch_points.pop();
    }

    pub fn cancel_sketch(&mut self) {
        self.sketch_points.clear();
        self.last_snap = None;
    }

    pub fn finish_sketch(&mut self) -> Result<usize, String> {
        let min_pts = if self.is_polygon_mode() { 3 } else { 2 };
        // Deduplicate consecutive identical points
        let mut pts: Vec<[f64; 2]> = Vec::with_capacity(self.sketch_points.len());
        for &p in &self.sketch_points {
            if let Some(&prev) = pts.last() {
                if (p[0] - prev[0]).hypot(p[1] - prev[1]) <= 1e-12 {
                    continue;
                }
            }
            pts.push(p);
        }
        if pts.len() < min_pts {
            let msg = if self.is_polygon_mode() {
                "多边形至少需要 3 个不重复顶点".to_string()
            } else {
                "线要素至少需要 2 个不重复顶点".to_string()
            };
            self.last_error = Some(msg.clone());
            return Err(msg);
        }

        let geom = match self.session.geometry_type {
            EditGeometryType::LineString => json!({ "type": "LineString", "coordinates": pts }),
            EditGeometryType::MultiLineString => {
                json!({ "type": "MultiLineString", "coordinates": [pts] })
            }
            EditGeometryType::Polygon => {
                if pts.first() != pts.last() {
                    pts.push(pts[0]);
                }
                json!({ "type": "Polygon", "coordinates": [pts] })
            }
            EditGeometryType::MultiPolygon => {
                if pts.first() != pts.last() {
                    pts.push(pts[0]);
                }
                json!({ "type": "MultiPolygon", "coordinates": [[pts]] })
            }
            EditGeometryType::Point => json!({ "type": "Point", "coordinates": pts[0] }),
            EditGeometryType::MultiPoint => json!({ "type": "MultiPoint", "coordinates": pts }),
        };

        let idx = self.session.add_feature(geom, None).map_err(|e| {
            let s = e.to_string();
            self.last_error = Some(s.clone());
            s
        })?;
        self.sketch_points.clear();
        self.revision += 1;
        self.rebuild_snap_index();
        self.select_feature(Some(idx));
        self.last_error = None;
        Ok(idx)
    }

    pub fn delete_selected_feature(&mut self) -> Result<(), String> {
        let Some(idx) = self.selected_feature_idx else {
            return Err("未选中任何要素".into());
        };
        self.session.delete_feature(idx).map_err(|e| e.to_string())?;
        self.selected_feature_idx = None;
        self.selected_vertex = None;
        self.validation_status = None;
        self.revision += 1;
        self.rebuild_snap_index();
        self.last_error = None;
        Ok(())
    }

    pub fn move_selected_feature(&mut self, dx: f64, dy: f64) -> Result<(), String> {
        let Some(idx) = self.selected_feature_idx else {
            return Err("未选中任何要素".into());
        };
        self.session
            .move_feature(idx, dx, dy)
            .map_err(|e| e.to_string())?;
        self.revision += 1;
        self.rebuild_snap_index();
        self.validate_selected_geometry();
        self.last_error = None;
        Ok(())
    }

    pub fn move_vertex(
        &mut self,
        feature_idx: usize,
        part_idx: usize,
        vertex_idx: usize,
        new_xy: [f64; 2],
    ) -> Result<(), String> {
        self.session
            .move_vertex(feature_idx, part_idx, vertex_idx, new_xy)
            .map_err(|e| {
                let s = e.to_string();
                self.last_error = Some(s.clone());
                s
            })?;
        self.revision += 1;
        self.rebuild_snap_index();
        if self.selected_feature_idx == Some(feature_idx) {
            self.validate_selected_geometry();
        }
        self.last_error = None;
        Ok(())
    }

    pub fn insert_vertex(
        &mut self,
        feature_idx: usize,
        part_idx: usize,
        segment_idx: usize,
        new_xy: [f64; 2],
    ) -> Result<(), String> {
        self.session
            .insert_vertex(feature_idx, part_idx, segment_idx, new_xy)
            .map_err(|e| {
                let s = e.to_string();
                self.last_error = Some(s.clone());
                s
            })?;
        self.revision += 1;
        self.rebuild_snap_index();
        if self.selected_feature_idx == Some(feature_idx) {
            self.validate_selected_geometry();
        }
        self.last_error = None;
        Ok(())
    }

    pub fn delete_vertex(
        &mut self,
        feature_idx: usize,
        part_idx: usize,
        vertex_idx: usize,
    ) -> Result<(), String> {
        self.session
            .delete_vertex(feature_idx, part_idx, vertex_idx)
            .map_err(|e| {
                let s = e.to_string();
                self.last_error = Some(s.clone());
                s
            })?;
        self.selected_vertex = None;
        self.revision += 1;
        self.rebuild_snap_index();
        if self.selected_feature_idx == Some(feature_idx) {
            self.validate_selected_geometry();
        }
        self.last_error = None;
        Ok(())
    }

    pub fn adjust_edge(
        &mut self,
        feature_idx: usize,
        part_idx: usize,
        segment_idx: usize,
        dx: f64,
        dy: f64,
    ) -> Result<(), String> {
        self.session
            .adjust_edge(feature_idx, part_idx, segment_idx, dx, dy)
            .map_err(|e| {
                let s = e.to_string();
                self.last_error = Some(s.clone());
                s
            })?;
        self.revision += 1;
        self.rebuild_snap_index();
        if self.selected_feature_idx == Some(feature_idx) {
            self.validate_selected_geometry();
        }
        self.last_error = None;
        Ok(())
    }

    pub fn update_selected_attributes(&mut self, updates: Map<String, Value>) -> Result<(), String> {
        let Some(idx) = self.selected_feature_idx else {
            return Err("未选中任何要素".into());
        };
        self.session
            .update_attributes(idx, updates)
            .map_err(|e| {
                let s = e.to_string();
                self.last_error = Some(s.clone());
                s
            })?;
        self.revision += 1;
        self.last_error = None;
        Ok(())
    }

    pub fn update_field_schema(&mut self, fields: Vec<EditFieldDef>) -> Result<(), String> {
        self.session.update_field_schema(fields).map_err(|e| {
            let s = e.to_string();
            self.last_error = Some(s.clone());
            s
        })?;
        self.revision += 1;
        self.last_error = None;
        Ok(())
    }

    pub fn undo(&mut self) -> bool {
        if self.session.undo() {
            self.revision += 1;
            self.rebuild_snap_index();
            if self
                .selected_feature_idx
                .is_some_and(|i| i >= self.session.features.len())
            {
                self.selected_feature_idx = None;
                self.selected_vertex = None;
            }
            self.validate_selected_geometry();
            self.last_error = None;
            true
        } else {
            false
        }
    }

    pub fn redo(&mut self) -> bool {
        if self.session.redo() {
            self.revision += 1;
            self.rebuild_snap_index();
            if self
                .selected_feature_idx
                .is_some_and(|i| i >= self.session.features.len())
            {
                self.selected_feature_idx = None;
                self.selected_vertex = None;
            }
            self.validate_selected_geometry();
            self.last_error = None;
            true
        } else {
            false
        }
    }

    // -------------------------------------------------------------------------
    // Hit testing (world-space + screen scale)
    // -------------------------------------------------------------------------

    pub fn hit_test_feature(&self, world: [f64; 2], scale_px_per_world: f64) -> Option<usize> {
        let tol_world = (10.0 / scale_px_per_world.max(1e-9)).max(1e-12);
        let tol_sq = tol_world * tol_world;
        for (idx, feat) in self.session.features.iter().enumerate().rev() {
            if feat.state == FeatureSyncState::Deleted {
                continue;
            }
            let Some(ref geom) = feat.geometry else {
                continue;
            };
            let parts = extract_editable_parts(geom);
            for part in &parts {
                if part.is_point {
                    if let Some(&pt) = part.coords.first() {
                        let d2 = (world[0] - pt[0]).powi(2) + (world[1] - pt[1]).powi(2);
                        if d2 <= tol_sq {
                            return Some(idx);
                        }
                    }
                } else if part.is_closed_ring {
                    if point_in_ring_world(&part.coords, world) {
                        return Some(idx);
                    }
                    for w in part.coords.windows(2) {
                        if dist_sq_to_segment_world(world, w[0], w[1]).0 <= tol_sq {
                            return Some(idx);
                        }
                    }
                } else {
                    for w in part.coords.windows(2) {
                        if dist_sq_to_segment_world(world, w[0], w[1]).0 <= tol_sq {
                            return Some(idx);
                        }
                    }
                }
            }
        }
        None
    }

    pub fn hit_test_vertex(
        &self,
        feature_idx: usize,
        world: [f64; 2],
        scale_px_per_world: f64,
    ) -> Option<(usize, usize)> {
        let geom = self.session.features.get(feature_idx)?.geometry.as_ref()?;
        let tol_world = (10.0 / scale_px_per_world.max(1e-9)).max(1e-12);
        let tol_sq = tol_world * tol_world;
        let mut best: Option<(f64, usize, usize)> = None;
        for part in extract_editable_parts(geom) {
            let count = if part.is_closed_ring && part.coords.len() >= 2 {
                part.coords.len() - 1
            } else {
                part.coords.len()
            };
            for v_idx in 0..count {
                let pt = part.coords[v_idx];
                let d2 = (world[0] - pt[0]).powi(2) + (world[1] - pt[1]).powi(2);
                if d2 <= tol_sq && best.map_or(true, |b| d2 < b.0) {
                    best = Some((d2, part.part_index, v_idx));
                }
            }
        }
        best.map(|(_, p, v)| (p, v))
    }

    pub fn hit_test_midpoint(
        &self,
        feature_idx: usize,
        world: [f64; 2],
        scale_px_per_world: f64,
    ) -> Option<(usize, usize, [f64; 2])> {
        let geom = self.session.features.get(feature_idx)?.geometry.as_ref()?;
        let tol_world = (10.0 / scale_px_per_world.max(1e-9)).max(1e-12);
        let tol_sq = tol_world * tol_world;
        let mut best: Option<(f64, usize, usize, [f64; 2])> = None;
        for part in extract_editable_parts(geom) {
            if part.is_point || part.coords.len() < 2 {
                continue;
            }
            for seg_idx in 0..(part.coords.len() - 1) {
                let a = part.coords[seg_idx];
                let b = part.coords[seg_idx + 1];
                let mid = [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])];
                let d2 = (world[0] - mid[0]).powi(2) + (world[1] - mid[1]).powi(2);
                if d2 <= tol_sq && best.map_or(true, |best| d2 < best.0) {
                    best = Some((d2, part.part_index, seg_idx, mid));
                }
            }
        }
        best.map(|(_, p, s, mid)| (p, s, mid))
    }

    pub fn hit_test_edge(
        &self,
        feature_idx: usize,
        world: [f64; 2],
        scale_px_per_world: f64,
    ) -> Option<(usize, usize)> {
        let geom = self.session.features.get(feature_idx)?.geometry.as_ref()?;
        let tol_world = (10.0 / scale_px_per_world.max(1e-9)).max(1e-12);
        let tol_sq = tol_world * tol_world;
        let mut best: Option<(f64, usize, usize)> = None;
        for part in extract_editable_parts(geom) {
            if part.is_point || part.coords.len() < 2 {
                continue;
            }
            for seg_idx in 0..(part.coords.len() - 1) {
                let (d2, _) =
                    dist_sq_to_segment_world(world, part.coords[seg_idx], part.coords[seg_idx + 1]);
                if d2 <= tol_sq && best.map_or(true, |b| d2 < b.0) {
                    best = Some((d2, part.part_index, seg_idx));
                }
            }
        }
        best.map(|(_, p, s)| (p, s))
    }

    // -------------------------------------------------------------------------
    // Canvas interaction handlers (shared by egui canvas & headless unit tests)
    // -------------------------------------------------------------------------

    pub fn on_canvas_hover(&mut self, world: [f64; 2], scale_px_per_world: f64) {
        self.hover_world = Some(world);
        let exclude = match self.drag_state.as_ref().map(|d| &d.kind) {
            Some(DragKind::MoveVertex {
                feature_idx,
                part_idx,
                vertex_idx,
            }) => Some(SnapExcludeVertex {
                layer_index: Some(0),
                feature_index: *feature_idx,
                part_index: *part_idx,
                vertex_index: *vertex_idx,
            }),
            _ => None,
        };
        if matches!(
            self.tool_mode,
            EditorToolMode::Draw
                | EditorToolMode::EditVertices
                | EditorToolMode::AdjustEdge
                | EditorToolMode::PickGcp
                | EditorToolMode::Select
        ) {
            self.query_snap(world, scale_px_per_world, exclude);
        } else {
            self.last_snap = None;
        }
    }

    pub fn on_canvas_click(&mut self, world: [f64; 2], scale_px_per_world: f64) {
        match self.tool_mode {
            EditorToolMode::Select => {
                let hit = self.hit_test_feature(world, scale_px_per_world);
                self.select_feature(hit);
            }
            EditorToolMode::Pan => {}
            EditorToolMode::Draw => {
                let _ = self.commit_sketch_point(world, scale_px_per_world);
            }
            EditorToolMode::EditVertices => {
                if let Some(f_idx) = self.selected_feature_idx {
                    if let Some((p_idx, v_idx)) =
                        self.hit_test_vertex(f_idx, world, scale_px_per_world)
                    {
                        self.selected_vertex = Some((p_idx, v_idx));
                        return;
                    }
                    if let Some((p_idx, seg_idx, mid_xy)) =
                        self.hit_test_midpoint(f_idx, world, scale_px_per_world)
                    {
                        let _ = self.insert_vertex(f_idx, p_idx, seg_idx, mid_xy);
                        return;
                    }
                }
                let hit = self.hit_test_feature(world, scale_px_per_world);
                self.select_feature(hit);
            }
            EditorToolMode::AdjustEdge => {
                let hit = self.hit_test_feature(world, scale_px_per_world);
                self.select_feature(hit);
            }
            EditorToolMode::PickGcp => {
                self.pick_map_gcp(world, scale_px_per_world);
            }
        }
    }

    pub fn on_canvas_double_click(&mut self) {
        if self.tool_mode == EditorToolMode::Draw && !self.is_point_mode() {
            let _ = self.finish_sketch();
        }
    }

    pub fn on_canvas_secondary_click(&mut self, world: [f64; 2], scale_px_per_world: f64) {
        match self.tool_mode {
            EditorToolMode::Draw => {
                if !self.sketch_points.is_empty() {
                    self.pop_sketch_point();
                }
            }
            EditorToolMode::EditVertices => {
                if let Some(f_idx) = self.selected_feature_idx {
                    if let Some((p_idx, v_idx)) =
                        self.hit_test_vertex(f_idx, world, scale_px_per_world)
                    {
                        let _ = self.delete_vertex(f_idx, p_idx, v_idx);
                    }
                }
            }
            _ => {}
        }
    }

    /// Returns `true` if the editor captured the primary drag (so canvas should NOT pan).
    pub fn on_canvas_drag_start(&mut self, world: [f64; 2], scale_px_per_world: f64) -> bool {
        match self.tool_mode {
            EditorToolMode::Select => {
                if let Some(f_idx) = self.hit_test_feature(world, scale_px_per_world) {
                    self.select_feature(Some(f_idx));
                    if let Some(orig) = self.session.features.get(f_idx).and_then(|f| f.geometry.clone())
                    {
                        self.drag_state = Some(EditorDragState {
                            kind: DragKind::MoveFeature {
                                feature_idx: f_idx,
                                start_world: world,
                                orig_geometry: orig.clone(),
                            },
                            preview_geometry: Some(orig),
                        });
                        return true;
                    }
                }
                false
            }
            EditorToolMode::EditVertices => {
                if let Some(f_idx) = self.selected_feature_idx {
                    if let Some((p_idx, v_idx)) =
                        self.hit_test_vertex(f_idx, world, scale_px_per_world)
                    {
                        self.selected_vertex = Some((p_idx, v_idx));
                        let preview = self.session.features.get(f_idx).and_then(|f| f.geometry.clone());
                        self.drag_state = Some(EditorDragState {
                            kind: DragKind::MoveVertex {
                                feature_idx: f_idx,
                                part_idx: p_idx,
                                vertex_idx: v_idx,
                            },
                            preview_geometry: preview,
                        });
                        return true;
                    }
                }
                false
            }
            EditorToolMode::AdjustEdge => {
                if let Some(f_idx) = self.selected_feature_idx {
                    if let Some((p_idx, seg_idx)) =
                        self.hit_test_edge(f_idx, world, scale_px_per_world)
                    {
                        let preview = self.session.features.get(f_idx).and_then(|f| f.geometry.clone());
                        self.drag_state = Some(EditorDragState {
                            kind: DragKind::AdjustEdge {
                                feature_idx: f_idx,
                                part_idx: p_idx,
                                segment_idx: seg_idx,
                                start_world: world,
                            },
                            preview_geometry: preview,
                        });
                        return true;
                    }
                }
                false
            }
            _ => false,
        }
    }

    pub fn on_canvas_drag_update(&mut self, world: [f64; 2], scale_px_per_world: f64) {
        self.hover_world = Some(world);
        let Some(drag) = self.drag_state.clone() else {
            return;
        };
        match drag.kind {
            DragKind::MoveFeature {
                start_world,
                ref orig_geometry,
                ..
            } => {
                let snapped = self.query_snap(world, scale_px_per_world, None);
                let target = snapped.point;
                let dx = target[0] - start_world[0];
                let dy = target[1] - start_world[1];
                if let Ok(moved) = translate_geojson_geometry(orig_geometry, dx, dy) {
                    if let Some(ds) = self.drag_state.as_mut() {
                        ds.preview_geometry = Some(moved);
                    }
                }
            }
            DragKind::MoveVertex {
                feature_idx,
                part_idx,
                vertex_idx,
            } => {
                let snapped = self.query_snap(
                    world,
                    scale_px_per_world,
                    Some(SnapExcludeVertex {
                        layer_index: Some(0),
                        feature_index: feature_idx,
                        part_index: part_idx,
                        vertex_index: vertex_idx,
                    }),
                );
                let target = snapped.point;
                if let Some(ds) = self.drag_state.as_mut() {
                    if let Some(orig) = self
                        .session
                        .features
                        .get(feature_idx)
                        .and_then(|f| f.geometry.clone())
                    {
                        ds.preview_geometry =
                            Some(preview_moved_vertex(&orig, part_idx, vertex_idx, target));
                    }
                }
            }
            DragKind::AdjustEdge {
                feature_idx,
                part_idx,
                segment_idx,
                start_world,
            } => {
                let snapped = self.query_snap(world, scale_px_per_world, None);
                let target = snapped.point;
                let dx = target[0] - start_world[0];
                let dy = target[1] - start_world[1];
                if let Some(ds) = self.drag_state.as_mut() {
                    if let Some(orig) = self
                        .session
                        .features
                        .get(feature_idx)
                        .and_then(|f| f.geometry.clone())
                    {
                        ds.preview_geometry =
                            Some(preview_adjusted_edge(&orig, part_idx, segment_idx, dx, dy));
                    }
                }
            }
        }
    }

    pub fn on_canvas_drag_end(&mut self, world: [f64; 2], scale_px_per_world: f64) {
        let Some(drag) = self.drag_state.take() else {
            return;
        };
        match drag.kind {
            DragKind::MoveFeature {
                feature_idx,
                start_world,
                ..
            } => {
                let snapped = self.query_snap(world, scale_px_per_world, None);
                let target = snapped.point;
                let dx = target[0] - start_world[0];
                let dy = target[1] - start_world[1];
                if dx.hypot(dy) > 1e-12 {
                    self.selected_feature_idx = Some(feature_idx);
                    let _ = self.move_selected_feature(dx, dy);
                }
            }
            DragKind::MoveVertex {
                feature_idx,
                part_idx,
                vertex_idx,
            } => {
                let snapped = self.query_snap(
                    world,
                    scale_px_per_world,
                    Some(SnapExcludeVertex {
                        layer_index: Some(0),
                        feature_index: feature_idx,
                        part_index: part_idx,
                        vertex_index: vertex_idx,
                    }),
                );
                let _ = self.move_vertex(feature_idx, part_idx, vertex_idx, snapped.point);
            }
            DragKind::AdjustEdge {
                feature_idx,
                part_idx,
                segment_idx,
                start_world,
            } => {
                let snapped = self.query_snap(world, scale_px_per_world, None);
                let target = snapped.point;
                let dx = target[0] - start_world[0];
                let dy = target[1] - start_world[1];
                if dx.hypot(dy) > 1e-12 {
                    let _ = self.adjust_edge(feature_idx, part_idx, segment_idx, dx, dy);
                }
            }
        }
    }

    // -------------------------------------------------------------------------
    // Reference Image & GCP Georeferencing
    // -------------------------------------------------------------------------

    pub fn set_reference_image(&mut self, decoded: DecodedReferenceImage) {
        self.reference_image = Some(ReferenceImageState::from_decoded(decoded));
        self.auto_fitted_georef = false;
        self.solve_georef();
    }

    pub fn clear_reference_image(&mut self) {
        self.reference_image = None;
        self.georef_solution = None;
        self.georef_error = None;
        self.auto_fitted_georef = false;
    }

    pub fn add_or_pair_gcp(
        &mut self,
        pixel_x: f64,
        pixel_y: f64,
        map_x: f64,
        map_y: f64,
    ) -> String {
        let id = format!("GCP-{}", self.next_gcp_seq);
        self.next_gcp_seq += 1;
        self.gcps.push(GroundControlPoint {
            id: id.clone(),
            pixel_x,
            pixel_y,
            map_x,
            map_y,
            enabled: true,
        });
        self.active_gcp_id = None;
        self.pending_pixel_xy = None;
        self.solve_georef();
        id
    }

    pub fn pick_image_gcp(&mut self, pixel_x: f64, pixel_y: f64) {
        if let Some(ref active_id) = self.active_gcp_id {
            if let Some(gcp) = self.gcps.iter_mut().find(|g| &g.id == active_id) {
                gcp.pixel_x = pixel_x;
                gcp.pixel_y = pixel_y;
                self.pending_pixel_xy = None;
                self.solve_georef();
                return;
            }
        }
        self.pending_pixel_xy = Some([pixel_x, pixel_y]);
    }

    pub fn pick_map_gcp(&mut self, cursor: [f64; 2], scale_px_per_world: f64) {
        let snapped = self.query_snap(cursor, scale_px_per_world, None);
        let [mx, my] = snapped.point;
        if let Some([px, py]) = self.pending_pixel_xy.take() {
            self.add_or_pair_gcp(px, py, mx, my);
            return;
        }
        if let Some(active_id) = self.active_gcp_id.take() {
            if let Some(gcp) = self.gcps.iter_mut().find(|g| g.id == active_id) {
                gcp.map_x = mx;
                gcp.map_y = my;
                self.solve_georef();
                return;
            }
        }
        // Fallback: if no pending pixel, use center of reference image if loaded
        if let Some(ref img) = self.reference_image {
            let px = img.width as f64 * 0.5;
            let py = img.height as f64 * 0.5;
            self.add_or_pair_gcp(px, py, mx, my);
        }
    }

    pub fn remove_gcp(&mut self, id: &str) {
        self.gcps.retain(|g| g.id != id);
        if self.active_gcp_id.as_deref() == Some(id) {
            self.active_gcp_id = self.gcps.last().map(|g| g.id.clone());
        }
        self.solve_georef();
    }

    pub fn solve_georef(&mut self) {
        let (img_w, img_h) = self
            .reference_image
            .as_ref()
            .map(|r| (Some(r.width as f64), Some(r.height as f64)))
            .unwrap_or((None, None));
        let min_needed = match self.georef_mode {
            GeorefTransformMode::Affine => 3,
            GeorefTransformMode::Polynomial2 => 6,
        };
        let enabled_count = self.gcps.iter().filter(|g| g.enabled).count();
        if enabled_count < min_needed {
            self.georef_solution = None;
            self.georef_error = if enabled_count == 0 {
                None
            } else {
                Some(format!("当前已启用 {enabled_count} 个控制点，至少需要 {min_needed} 个"))
            };
            return;
        }
        match solve_georeference(&self.gcps, self.georef_mode, img_w, img_h) {
            Ok(sol) => {
                self.georef_error = None;
                let bounds = sol.corners.as_ref().map(|c| {
                    let xs = [c.top_left[0], c.top_right[0], c.bottom_right[0], c.bottom_left[0]];
                    let ys = [c.top_left[1], c.top_right[1], c.bottom_right[1], c.bottom_left[1]];
                    [
                        xs.into_iter().fold(f64::INFINITY, f64::min),
                        ys.into_iter().fold(f64::INFINITY, f64::min),
                        xs.into_iter().fold(f64::NEG_INFINITY, f64::max),
                        ys.into_iter().fold(f64::NEG_INFINITY, f64::max),
                    ]
                });
                self.georef_solution = Some(sol);
                if !self.auto_fitted_georef {
                    if let Some(b) = bounds {
                        self.pending_viewport_fit = Some(b);
                        self.auto_fitted_georef = true;
                    }
                }
            }
            Err(e) => {
                self.georef_solution = None;
                self.georef_error = Some(e.to_string());
            }
        }
    }

    pub fn georef_bounds(&self) -> Option<[f64; 4]> {
        let sol = self.georef_solution.as_ref()?;
        if let Some(ref c) = sol.corners {
            let xs = [c.top_left[0], c.top_right[0], c.bottom_right[0], c.bottom_left[0]];
            let ys = [c.top_left[1], c.top_right[1], c.bottom_right[1], c.bottom_left[1]];
            return Some([
                xs.into_iter().fold(f64::INFINITY, f64::min),
                ys.into_iter().fold(f64::INFINITY, f64::min),
                xs.into_iter().fold(f64::NEG_INFINITY, f64::max),
                ys.into_iter().fold(f64::NEG_INFINITY, f64::max),
            ]);
        }
        if let Some(ref img) = self.reference_image {
            let pts = [
                pixel_to_map(sol, 0.0, 0.0).ok()?,
                pixel_to_map(sol, img.width as f64, 0.0).ok()?,
                pixel_to_map(sol, img.width as f64, img.height as f64).ok()?,
                pixel_to_map(sol, 0.0, img.height as f64).ok()?,
            ];
            let min_x = pts.iter().map(|p| p[0]).fold(f64::INFINITY, f64::min);
            let min_y = pts.iter().map(|p| p[1]).fold(f64::INFINITY, f64::min);
            let max_x = pts.iter().map(|p| p[0]).fold(f64::NEG_INFINITY, f64::max);
            let max_y = pts.iter().map(|p| p[1]).fold(f64::NEG_INFINITY, f64::max);
            return Some([min_x, min_y, max_x, max_y]);
        }
        None
    }

    pub fn request_zoom_to_reference(&mut self) -> bool {
        if let Some(bounds) = self.georef_bounds() {
            self.pending_viewport_fit = Some(bounds);
            true
        } else {
            false
        }
    }

    pub fn request_zoom_to_layer(&mut self) {
        if let Some(bounds) = compute_features_bounds(&self.session.features) {
            self.pending_viewport_fit = Some(bounds);
        } else {
            self.pending_viewport_fit = Some(default_viewport_bounds(&self.session.crs));
        }
    }
}

fn preview_moved_vertex(geom: &Value, part_idx: usize, vertex_idx: usize, new_xy: [f64; 2]) -> Value {
    let mut cloned = geom.clone();
    if let Ok(mut tmp_session) = EditLayerSession::new_layer(
        "_preview",
        EditGeometryType::Polygon,
        "EPSG:4326",
        Vec::new(),
    ) {
        tmp_session.features.push(EditFeature {
            client_id: "p".into(),
            fid: None,
            primary_key_values: None,
            geometry: Some(geom.clone()),
            properties: Map::new(),
            state: FeatureSyncState::Inserted,
        });
        if tmp_session.move_vertex(0, part_idx, vertex_idx, new_xy).is_ok() {
            if let Some(g) = tmp_session.features[0].geometry.take() {
                cloned = g;
            }
        }
    }
    cloned
}

fn preview_adjusted_edge(
    geom: &Value,
    part_idx: usize,
    segment_idx: usize,
    dx: f64,
    dy: f64,
) -> Value {
    let mut cloned = geom.clone();
    if let Ok(mut tmp_session) = EditLayerSession::new_layer(
        "_preview",
        EditGeometryType::Polygon,
        "EPSG:4326",
        Vec::new(),
    ) {
        tmp_session.features.push(EditFeature {
            client_id: "p".into(),
            fid: None,
            primary_key_values: None,
            geometry: Some(geom.clone()),
            properties: Map::new(),
            state: FeatureSyncState::Inserted,
        });
        if tmp_session.adjust_edge(0, part_idx, segment_idx, dx, dy).is_ok() {
            if let Some(g) = tmp_session.features[0].geometry.take() {
                cloned = g;
            }
        }
    }
    cloned
}

#[cfg(test)]
mod tests {
    use super::*;
    use gis_core::layer_edit::FieldDataType;
    use gis_core::snapping::SnapKind;
    use std::io::Cursor;

    fn sample_fields() -> Vec<EditFieldDef> {
        vec![EditFieldDef {
            name: "label".into(),
            data_type: FieldDataType::String,
            nullable: true,
            default_value: Some(json!("default_label")),
            width: Some(64),
            primary_key: false,
            auto_generated: false,
        }]
    }

    #[test]
    fn empty_layer_initializes_valid_viewport_bounds_for_4326_and_3857() {
        let s4326 =
            GisEditorState::new_empty("pts", EditGeometryType::Point, "EPSG:4326", sample_fields())
                .unwrap();
        assert_eq!(s4326.pending_viewport_fit, Some(DEFAULT_VIEWPORT_4326));
        assert!(basemap_crs_warning("EPSG:4326").is_none());

        let s3857 =
            GisEditorState::new_empty("pts", EditGeometryType::Point, "EPSG:3857", sample_fields())
                .unwrap();
        let b = s3857.pending_viewport_fit.unwrap();
        assert!(b[0] > 1.2e7 && b[2] > b[0]);
        assert!(b[1] > 4.5e6 && b[3] > b[1]);
        assert!(basemap_crs_warning("EPSG:3857").is_none());

        assert!(basemap_crs_warning("EPSG:32650").is_some());
    }

    #[test]
    fn draws_snaps_edits_vertices_and_adjusts_edges_with_undo_redo() {
        let mut ed = GisEditorState::new_empty(
            "parcels",
            EditGeometryType::Polygon,
            "EPSG:4326",
            sample_fields(),
        )
        .unwrap();

        // Draw polygon 1: [0,0] -> [10,0] -> [10,10] -> [0,10]
        ed.tool_mode = EditorToolMode::Draw;
        for pt in [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]] {
            ed.on_canvas_click(pt, 10.0);
        }
        let f0 = ed.finish_sketch().unwrap();
        assert_eq!(f0, 0);
        assert_eq!(ed.session.features.len(), 1);
        assert_eq!(ed.session.features[0].properties["label"], json!("default_label"));

        // Hover near vertex [10, 0] -> Vertex snap wins within 12 px at scale 10 (tol = 1.2 world)
        ed.on_canvas_hover([10.3, 0.4], 10.0);
        let snap = ed.last_snap.expect("should snap to polygon vertex");
        assert_eq!(snap.kind, Some(SnapKind::Vertex));
        assert_eq!(snap.point, [10.0, 0.0]);

        // Outside tolerance -> no snap
        ed.on_canvas_hover([12.0, 0.0], 10.0);
        assert!(ed.last_snap.is_none());

        // Move vertex 0 to [1, 1] -> keeps closing vertex synced
        ed.tool_mode = EditorToolMode::EditVertices;
        ed.select_feature(Some(0));
        ed.on_canvas_drag_start([0.0, 0.0], 10.0);
        // Self-snap exclusion: hovering near [0.1, 0.1] during vertex 0 drag must NOT snap to self!
        ed.on_canvas_drag_update([0.1, 0.1], 10.0);
        assert!(ed.last_snap.is_none());
        ed.on_canvas_drag_end([1.0, 1.0], 10.0);

        let ring = ed.session.features[0].geometry.as_ref().unwrap()["coordinates"][0]
            .as_array()
            .unwrap();
        assert_eq!(ring[0], json!([1.0, 1.0]));
        assert_eq!(ring[4], json!([1.0, 1.0]));

        // Insert midpoint vertex on segment 1 ([10,0] -> [10,10])
        ed.on_canvas_click([10.0, 5.0], 10.0);
        let ring_ins = ed.session.features[0].geometry.as_ref().unwrap()["coordinates"][0]
            .as_array()
            .unwrap();
        assert_eq!(ring_ins.len(), 6);

        // Adjust edge 0 ([1,1] -> [10,0]) by (+0.0, +2.0)
        ed.tool_mode = EditorToolMode::AdjustEdge;
        ed.adjust_edge(0, 0, 0, 0.0, 2.0).unwrap();
        let ring_adj = ed.session.features[0].geometry.as_ref().unwrap()["coordinates"][0]
            .as_array()
            .unwrap();
        assert_eq!(ring_adj[0], json!([1.0, 3.0]));
        assert_eq!(ring_adj[5], json!([1.0, 3.0]));

        // Undo restores pre-edge state
        assert!(ed.undo());
        let ring_undo = ed.session.features[0].geometry.as_ref().unwrap()["coordinates"][0]
            .as_array()
            .unwrap();
        assert_eq!(ring_undo[0], json!([1.0, 1.0]));

        // Redo reapplies
        assert!(ed.redo());
        let ring_redo = ed.session.features[0].geometry.as_ref().unwrap()["coordinates"][0]
            .as_array()
            .unwrap();
        assert_eq!(ring_redo[0], json!([1.0, 3.0]));
    }

    #[test]
    fn decodes_reference_image_and_solves_georeference_with_autofit() {
        // Generate an in-memory 200x100 PNG image
        let img = image::RgbaImage::from_fn(200, 100, |x, y| {
            image::Rgba([(x % 255) as u8, (y % 255) as u8, 128, 255])
        });
        let mut png_bytes = Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut png_bytes, image::ImageFormat::Png)
            .unwrap();

        let decoded =
            decode_reference_image_from_bytes(png_bytes.get_ref(), "grid.png", MAX_REFERENCE_IMAGE_DIM)
                .unwrap();
        assert_eq!(decoded.width, 200);
        assert_eq!(decoded.height, 100);

        let mut ed =
            GisEditorState::new_empty("ref_test", EditGeometryType::Point, "EPSG:4326", sample_fields())
                .unwrap();
        ed.pending_viewport_fit = None; // consume initial viewport
        ed.set_reference_image(decoded);

        // Pick 3 non-collinear GCP pairs (X = 116.3 + 0.001*u, Y = 40.0 - 0.001*v)
        ed.pick_image_gcp(0.0, 0.0);
        ed.pick_map_gcp([116.3, 40.0], 1000.0);
        ed.pick_image_gcp(200.0, 0.0);
        ed.pick_map_gcp([116.5, 40.0], 1000.0);
        ed.pick_image_gcp(200.0, 100.0);
        ed.pick_map_gcp([116.5, 39.9], 1000.0);

        let sol = ed.georef_solution.as_ref().expect("3 GCPs should solve Affine");
        assert!(sol.rms_error < 1e-10);
        let bounds = ed.pending_viewport_fit.expect("first >=3 GCP solve should auto-fit viewport");
        assert!((bounds[0] - 116.3).abs() < 1e-9);
        assert!((bounds[1] - 39.9).abs() < 1e-9);
        assert!((bounds[2] - 116.5).abs() < 1e-9);
        assert!((bounds[3] - 40.0).abs() < 1e-9);

        assert!(ed.request_zoom_to_reference());
    }

    #[test]
    fn decodes_bmp_webp_jpeg_and_downsamples_oversized_reference_image() {
        let img = image::RgbaImage::from_fn(64, 32, |x, y| {
            image::Rgba([(x * 3) as u8, (y * 6) as u8, 200, 255])
        });
        let dyn_img = image::DynamicImage::ImageRgba8(img);

        for (fmt, label) in [
            (image::ImageFormat::Bmp, "ref.bmp"),
            (image::ImageFormat::WebP, "ref.webp"),
            (image::ImageFormat::Jpeg, "ref.jpg"),
        ] {
            let mut buf = Cursor::new(Vec::new());
            if fmt == image::ImageFormat::Jpeg {
                dyn_img.to_rgb8().write_to(&mut buf, fmt).unwrap();
            } else {
                dyn_img.write_to(&mut buf, fmt).unwrap();
            }
            let decoded =
                decode_reference_image_from_bytes(buf.get_ref(), label, 32).unwrap();
            assert_eq!(decoded.original_width, 64);
            assert_eq!(decoded.original_height, 32);
            assert!(decoded.width <= 32 && decoded.height <= 32);
            assert_eq!(decoded.rgba.len(), (decoded.width * decoded.height * 4) as usize);
        }
    }

    #[test]
    fn draws_point_and_linestring_and_validates_bowtie() {
        let mut pt_ed =
            GisEditorState::new_empty("pts", EditGeometryType::Point, "EPSG:4326", sample_fields())
                .unwrap();
        pt_ed.tool_mode = EditorToolMode::Draw;
        pt_ed.on_canvas_click([116.4, 39.9], 100.0);
        assert_eq!(pt_ed.session.features.len(), 1);
        assert_eq!(
            pt_ed.session.features[0].geometry.as_ref().unwrap()["type"],
            json!("Point")
        );

        let mut ln_ed = GisEditorState::new_empty(
            "lines",
            EditGeometryType::LineString,
            "EPSG:4326",
            sample_fields(),
        )
        .unwrap();
        ln_ed.tool_mode = EditorToolMode::Draw;
        ln_ed.on_canvas_click([0.0, 0.0], 10.0);
        ln_ed.on_canvas_click([10.0, 0.0], 10.0);
        ln_ed.on_canvas_click([15.0, 5.0], 10.0);
        ln_ed.pop_sketch_point();
        let line_idx = ln_ed.finish_sketch().unwrap();
        assert_eq!(line_idx, 0);

        // Endpoint snap > Edge snap
        ln_ed.on_canvas_hover([0.3, 0.2], 10.0);
        assert_eq!(ln_ed.last_snap.unwrap().kind, Some(SnapKind::Endpoint));
        ln_ed.on_canvas_hover([5.0, 0.4], 10.0);
        assert_eq!(ln_ed.last_snap.unwrap().kind, Some(SnapKind::Edge));

        // Move feature & delete
        ln_ed.move_selected_feature(1.0, 2.0).unwrap();
        assert_eq!(
            ln_ed.session.features[0].geometry.as_ref().unwrap()["coordinates"][0],
            json!([1.0, 2.0])
        );
        ln_ed.delete_selected_feature().unwrap();
        assert_eq!(ln_ed.session.features.len(), 0);
        assert!(ln_ed.undo());
        assert_eq!(ln_ed.session.features.len(), 1);
    }

    #[test]
    fn repair_geometry_participates_in_undo_and_redo() {
        let bowtie = json!({
            "type": "Polygon",
            "coordinates": [[[0.0, 0.0], [10.0, 10.0], [10.0, 0.0], [0.0, 10.0], [0.0, 0.0]]]
        });
        let session = EditLayerSession::from_loaded(
            "poly_repair",
            EditGeometryType::Polygon,
            "EPSG:4326",
            sample_fields(),
            gis_core::layer_edit::EditSourceKind::NewLayer,
            vec![EditFeature {
                client_id: "f_1".into(),
                fid: Some(1),
                primary_key_values: None,
                geometry: Some(bowtie.clone()),
                properties: Map::new(),
                state: FeatureSyncState::Unchanged,
            }],
        )
        .unwrap();
        let mut ed = GisEditorState::from_loaded_session(session, Some(4326), None, false, 0, vec![]);
        ed.select_feature(Some(0));
        assert!(!ed.validation_status.as_ref().unwrap().valid);

        // If GEOS DLL is available in the environment, test end-to-end repair_selected_geometry();
        // otherwise verify the replace_geometry undo/redo wiring with a valid polygon.
        match ed.repair_selected_geometry() {
            Ok(true) => {
                assert!(ed.validation_status.as_ref().unwrap().valid);
            }
            Ok(false) => {
                panic!(
                    "expected repair_selected_geometry to repair invalid bowtie (Ok(true)) or return Err when GEOS is unavailable"
                );
            }
            Err(_) => {
                let valid_poly = json!({
                    "type": "Polygon",
                    "coordinates": [[[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0], [0.0, 0.0]]]
                });
                assert!(ed.commit_repaired_geometry(0, valid_poly).unwrap());
                assert!(ed.validation_status.as_ref().unwrap().valid);
            }
        }
        assert_eq!(ed.session.features[0].state, FeatureSyncState::Updated);
        assert!(ed.session.can_undo());

        // Undo restores the original bowtie and Unchanged state
        assert!(ed.undo());
        assert_eq!(ed.session.features[0].geometry.as_ref(), Some(&bowtie));
        assert_eq!(ed.session.features[0].state, FeatureSyncState::Unchanged);
        assert!(!ed.validation_status.as_ref().unwrap().valid);

        // Redo reapplies the repaired valid geometry
        assert!(ed.redo());
        assert_eq!(ed.session.features[0].state, FeatureSyncState::Updated);
        assert!(ed.validation_status.as_ref().unwrap().valid);
    }

    #[test]
    fn encodes_rgba_to_png_bytes_roundtrip_and_rejects_bad_dims() {
        let rgba = vec![
            255, 0, 0, 255, 0, 255, 0, 255,
            0, 0, 255, 255, 255, 255, 255, 255,
        ];
        let png = encode_rgba_to_png_bytes(2, 2, &rgba).unwrap();
        let decoded =
            decode_reference_image_from_bytes(&png, "roundtrip.png", MAX_REFERENCE_IMAGE_DIM)
                .unwrap();
        assert_eq!(decoded.width, 2);
        assert_eq!(decoded.height, 2);
        assert_eq!(decoded.rgba, rgba);

        assert!(encode_rgba_to_png_bytes(4, 4, &rgba).is_err());
    }
}
