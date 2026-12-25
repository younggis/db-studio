//! Pure-Rust Native "超大幅面高清地图配图与后台出图" panel (`[rust]`).
//!
//! Built on the frozen `map_export::PrintJobSpec` v1 contract and AntD-styled
//! `antd_ui` controls:
//! - Left column (scrollable tabs):
//!   - Tab 1: 范围与纸张 (`bbox` / `centerScale`, 缩放至图层/全部, 纸张预设 + 横纵向互换, `mm` <-> `px` <-> `DPI` 双向联动, `marginMm`)
//!   - Tab 2: 底图与图层 (导入 `storage_core::BasemapConfig`, XYZ/headers/z/并发/缓存, 多图层 z-order 反转映射, 样式与中文标注编辑器)
//!   - Tab 3: 整饰与输出 (标题/副标题不自动填充, 图例/比例尺/指北针/图廓/经纬网, PNG/JPEG/GeoTIFF/PDF 输出配置)
//! - Right column:
//!   - `.mapprint.json` 模板保存/加载（缺失文件高亮标红并提供「重新定位」）
//!   - 轻量交互取景画布（锁定 `widthMm:heightMm` 纵横比拖拽/缩放打印框 + `fittedBbox4326` 虚线拓展框）
//!   - 后台出图预估摘要卡（防抖调用 `map_export::estimate_print_job`）
//!   - 后台出图执行、实时进度、取消与打开结果文件/目录

use std::collections::{BTreeMap, BTreeSet, hash_map::DefaultHasher};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use egui::{
    pos2, vec2, Color32, CornerRadius, FontId, Margin, Pos2, Rect, RichText, ScrollArea, Sense,
    Stroke, StrokeKind, Ui, Vec2,
};
use map_export::spec::{
    parse_hex_color, CornerPosition, LineCapStyle, LineJoinStyle, NorthArrowPosition, PointShape,
    ScaleBarPosition, WEB_MERCATOR_HALF_WORLD, WEB_MERCATOR_MAX_LAT,
};
use map_export::{
    classify_layer_rules, estimate_print_job, execute_print_job, inspect_layer_fields,
    ExportRuntimeOptions, ExtentCrs, ExtentMode, GeoTiffCompression, GraduatedMethod,
    LayerFieldSummary, OutputFormat, PrintBasemapSpec, PrintEstimateResult, PrintExtentSpec,
    PrintIssueSeverity, PrintJobProgressEvent, PrintJobSpec, PrintJobStatus, PrintLabelSpec,
    PrintLayerSource, PrintLayerSpec, PrintLayoutSpec, PrintOutputSpec, PrintPageSpec,
    PrintStyleRule, PrintStyleSpec, PrintSymbolSpec, RuntimePlatform, StyleKind, ZoomMode,
};
use db_core::QueryResult;
use serde_json::{Map, Value};
use storage_core::{BasemapConfig, ConnectionProfile};
use uuid::Uuid;

use crate::antd_ui::{
    antd_alert, antd_button, antd_checkbox, antd_empty_state, antd_field_label, antd_input,
    antd_modal_footer, antd_modal_frame, antd_modal_header, antd_select, antd_switch,
    antd_trash_btn, antd_underline_tabs, apply_antd_scope_visuals, AlertKind, AntPalette, BtnKind,
};
use crate::gpu_map::{
    self, color_to_rgba_f32, push_f32, push_u32, GpuLayerData, GpuMapCallback, GpuMapLayerEntry,
};
use crate::icons::Icon;
use crate::map_view::{triangulate_ear_clip, MapLayer};
use crate::sql_drafts::parse_geometry_to_geojson;
use crate::theme::{BRAND_DANGER, BRAND_EMERALD, BRAND_SKY, BRAND_SKY_DARK, BRAND_WARN};

// ---------------------------------------------------------------------------
// Presets & constants
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaperPreset {
    A4,
    A3,
    A2,
    A1,
    A0,
    Wall1m,
    Custom,
}

impl PaperPreset {
    pub const ALL: &'static [Self] = &[
        Self::A4,
        Self::A3,
        Self::A2,
        Self::A1,
        Self::A0,
        Self::Wall1m,
        Self::Custom,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::A4 => "A4 (210 × 297 mm)",
            Self::A3 => "A3 (297 × 420 mm)",
            Self::A2 => "A2 (420 × 594 mm)",
            Self::A1 => "A1 (594 × 841 mm)",
            Self::A0 => "A0 (841 × 1189 mm)",
            Self::Wall1m => "1m × 1m 墙图 (1000 × 1000 mm)",
            Self::Custom => "自定义",
        }
    }

    pub fn dimensions_mm(self) -> Option<(f64, f64)> {
        match self {
            Self::A4 => Some((210.0, 297.0)),
            Self::A3 => Some((297.0, 420.0)),
            Self::A2 => Some((420.0, 594.0)),
            Self::A1 => Some((594.0, 841.0)),
            Self::A0 => Some((841.0, 1189.0)),
            Self::Wall1m => Some((1000.0, 1000.0)),
            Self::Custom => None,
        }
    }

    pub fn detect(w_mm: f64, h_mm: f64) -> Self {
        for p in [
            Self::A4,
            Self::A3,
            Self::A2,
            Self::A1,
            Self::A0,
            Self::Wall1m,
        ] {
            if let Some((pw, ph)) = p.dimensions_mm() {
                if ((w_mm - pw).abs() < 0.2 && (h_mm - ph).abs() < 0.2)
                    || ((w_mm - ph).abs() < 0.2 && (h_mm - pw).abs() < 0.2)
                {
                    return p;
                }
            }
        }
        Self::Custom
    }
}

const DPI_PRESETS: &[u32] = &[72, 150, 254, 300, 600];
const SCALE_PRESETS: &[(&str, f64)] = &[
    ("1:2,000", 2_000.0),
    ("1:5,000", 5_000.0),
    ("1:10,000", 10_000.0),
    ("1:25,000", 25_000.0),
    ("1:50,000", 50_000.0),
    ("1:100,000", 100_000.0),
    ("1:250,000", 250_000.0),
    ("1:1,000,000", 1_000_000.0),
];

const CATEGORICAL_COLORS: &[&str] = &[
    "#1677ff", "#00b96b", "#fa8c16", "#722ed1", "#eb2f96", "#13c2c2", "#f5222d", "#fadb14",
    "#2f54eb", "#52c41a",
];

const GRADUATED_RAMPS: &[(&str, &[&str])] = &[
    (
        "晴空蓝渐变",
        &["#e6f4ff", "#91caff", "#4096ff", "#1677ff", "#003eb3"],
    ),
    (
        "热力橙红",
        &["#fff7e6", "#ffd591", "#ffa940", "#fa541c", "#a8071a"],
    ),
    (
        "翡翠绿渐变",
        &["#f6ffed", "#b7eb8f", "#73d13d", "#389e0d", "#135200"],
    ),
];

// ---------------------------------------------------------------------------
// Coordinate & unit conversion helpers
// ---------------------------------------------------------------------------

#[inline]
pub fn mm_to_px(mm: f64, dpi: u32) -> u32 {
    if !mm.is_finite() || mm <= 0.0 || dpi == 0 {
        return 0;
    }
    ((mm / 25.4) * dpi as f64).round().clamp(0.0, u32::MAX as f64) as u32
}

#[inline]
pub fn px_to_mm_1dec(px: f64, dpi: u32) -> f64 {
    if !px.is_finite() || px <= 0.0 || dpi == 0 {
        return 0.0;
    }
    (((px * 25.4) / dpi as f64) * 10.0).round() / 10.0
}

#[inline]
pub fn px_to_dpi(px: f64, mm: f64) -> u32 {
    if !px.is_finite() || !mm.is_finite() || px <= 0.0 || mm <= 0.0 {
        return 254;
    }
    ((px * 25.4) / mm).round().clamp(1.0, 9999.0) as u32
}

pub fn lon_lat_to_mercator(lon: f64, lat: f64) -> [f64; 2] {
    let mx = lon.clamp(-180.0, 180.0) * WEB_MERCATOR_HALF_WORLD / 180.0;
    let lat_rad = lat
        .clamp(-WEB_MERCATOR_MAX_LAT, WEB_MERCATOR_MAX_LAT)
        .to_radians();
    let my = ((std::f64::consts::FRAC_PI_4 + lat_rad * 0.5).tan().ln())
        * (WEB_MERCATOR_HALF_WORLD / std::f64::consts::PI);
    [mx, my]
}

pub fn mercator_to_lon_lat(mx: f64, my: f64) -> [f64; 2] {
    let lon = (mx / WEB_MERCATOR_HALF_WORLD * 180.0).clamp(-180.0, 180.0);
    let lat = (2.0
        * (my * std::f64::consts::PI / WEB_MERCATOR_HALF_WORLD)
            .exp()
            .atan()
        - std::f64::consts::FRAC_PI_2)
        .to_degrees()
        .clamp(-WEB_MERCATOR_MAX_LAT, WEB_MERCATOR_MAX_LAT);
    [lon, lat]
}

fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GiB", b / GB)
    } else if b >= MB {
        format!("{:.1} MiB", b / MB)
    } else if b >= KB {
        format!("{:.1} KiB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

fn format_thousands_u64(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, ch) in s.chars().rev().enumerate() {
        if i > 0 && i % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out.chars().rev().collect()
}

fn hex_to_color32(raw: &str) -> Color32 {
    if let Some([r, g, b, a]) = parse_hex_color(raw) {
        Color32::from_rgba_unmultiplied(r, g, b, a)
    } else {
        BRAND_SKY
    }
}

fn color32_to_hex(c: Color32) -> String {
    if c.a() == 255 {
        format!("#{:02x}{:02x}{:02x}", c.r(), c.g(), c.b())
    } else {
        format!("#{:02x}{:02x}{:02x}{:02x}", c.r(), c.g(), c.b(), c.a())
    }
}

fn output_format_ext(fmt: OutputFormat) -> &'static str {
    match fmt {
        OutputFormat::Png => "png",
        OutputFormat::Jpeg => "jpg",
        OutputFormat::GeoTiff => "tif",
        OutputFormat::Pdf => "pdf",
    }
}

fn output_format_label(fmt: OutputFormat) -> &'static str {
    match fmt {
        OutputFormat::Png => "PNG (无损 / 支持透明)",
        OutputFormat::Jpeg => "JPEG (有损 / 体积小)",
        OutputFormat::GeoTiff => "GeoTIFF (EPSG:3857 空间坐标)",
        OutputFormat::Pdf => "PDF (1:1 物理尺寸打印)",
    }
}

fn sync_path_extension(path: &mut String, fmt: OutputFormat) {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return;
    }
    let p = PathBuf::from(trimmed);
    if p.extension().is_some() {
        let mut updated = p;
        updated.set_extension(output_format_ext(fmt));
        *path = updated.display().to_string();
    }
}

fn expand_geojson_geom_bbox(
    geom: &Value,
    min_x: &mut f64,
    min_y: &mut f64,
    max_x: &mut f64,
    max_y: &mut f64,
) {
    if let Some(coords) = geom.get("coordinates") {
        expand_coords_bbox(coords, min_x, min_y, max_x, max_y);
    }
    if let Some(Value::Array(geoms)) = geom.get("geometries") {
        for g in geoms {
            expand_geojson_geom_bbox(g, min_x, min_y, max_x, max_y);
        }
    }
}

fn expand_coords_bbox(
    val: &Value,
    min_x: &mut f64,
    min_y: &mut f64,
    max_x: &mut f64,
    max_y: &mut f64,
) {
    let Some(arr) = val.as_array() else {
        return;
    };
    if arr.len() >= 2 && arr[0].is_number() && arr[1].is_number() {
        let x = arr[0].as_f64().unwrap_or(f64::NAN);
        let y = arr[1].as_f64().unwrap_or(f64::NAN);
        if x.is_finite() && y.is_finite() {
            *min_x = min_x.min(x);
            *min_y = min_y.min(y);
            *max_x = max_x.max(x);
            *max_y = max_y.max(y);
        }
        return;
    }
    for child in arr {
        expand_coords_bbox(child, min_x, min_y, max_x, max_y);
    }
}

fn bbox_of_geometries(geoms: &[Value]) -> Option<[f64; 4]> {
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for g in geoms {
        expand_geojson_geom_bbox(g, &mut min_x, &mut min_y, &mut max_x, &mut max_y);
    }
    if min_x.is_finite() && min_y.is_finite() && max_x.is_finite() && max_y.is_finite() {
        Some([min_x, min_y, max_x, max_y])
    } else {
        None
    }
}

fn infer_geom_kind(geoms: &[Value]) -> SymbolGeomKind {
    for g in geoms {
        if let Some(ty) = g.get("type").and_then(|v| v.as_str()) {
            return match ty {
                "LineString" | "MultiLineString" => SymbolGeomKind::Line,
                "Polygon" | "MultiPolygon" => SymbolGeomKind::Polygon,
                _ => SymbolGeomKind::Point,
            };
        }
    }
    SymbolGeomKind::Point
}

// ---------------------------------------------------------------------------
// Temp staging & orphan cleanup
// ---------------------------------------------------------------------------

pub fn temp_print_dir() -> PathBuf {
    std::env::temp_dir().join("dbstudio-map-print")
}

/// Remove staged temp files older than 24 hours on startup.
pub fn cleanup_orphan_temp_files() {
    let dir = temp_print_dir();
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return;
    };
    let cutoff = SystemTime::now()
        .checked_sub(Duration::from_secs(24 * 3600))
        .unwrap_or(SystemTime::UNIX_EPOCH);
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        if let Ok(meta) = entry.metadata() {
            let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            if modified < cutoff {
                let _ = std::fs::remove_file(&path);
            }
        }
    }
}

pub fn stage_geojson_features_temp(
    features: &[Value],
) -> Result<PathBuf, String> {
    let dir = temp_print_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("创建临时目录失败: {e}"))?;
    let path = dir.join(format!("stage_{}.geojsonl", Uuid::new_v4()));
    use std::io::Write;
    let file = std::fs::File::create(&path).map_err(|e| format!("创建临时 GeoJSONL 失败: {e}"))?;
    let mut writer = std::io::BufWriter::new(file);
    for feat in features {
        serde_json::to_writer(&mut writer, feat)
            .map_err(|e| format!("写入 GeoJSONL 失败: {e}"))?;
        writer
            .write_all(b"\n")
            .map_err(|e| format!("写入换行失败: {e}"))?;
    }
    writer.flush().map_err(|e| format!("刷盘失败: {e}"))?;
    Ok(path)
}

#[derive(Debug)]
pub struct StagedSqlGeoJsonl {
    pub path: PathBuf,
    pub exported_rows: usize,
    pub skipped_rows: usize,
    pub bbox_4326: Option<[f64; 4]>,
    pub preview_geometries: Vec<Value>,
    pub preview_properties: Vec<Map<String, Value>>,
}

/// Streams a `db_core::QueryResult` directly to `<tmpdir>/dbstudio-map-print/sql_<uuid>.geojsonl`,
/// preserving all attributes and computing the exact WGS84 bbox plus a bounded preview sample.
pub fn stage_sql_query_result_to_geojsonl(
    qr: &QueryResult,
    geom_col: &str,
) -> Result<StagedSqlGeoJsonl, String> {
    use std::io::Write;

    let dir = temp_print_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("创建临时目录失败: {e}"))?;
    let path = dir.join(format!("sql_{}.geojsonl", Uuid::new_v4()));
    let file = std::fs::File::create(&path).map_err(|e| format!("创建临时 GeoJSONL 失败: {e}"))?;
    let mut writer = std::io::BufWriter::new(file);

    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    let mut exported_rows = 0usize;
    let mut skipped_rows = 0usize;
    let mut preview_geometries = Vec::new();
    let mut preview_properties = Vec::new();
    let sample_stride = (qr.rows.len() / 2_000).max(1);

    for (idx, row) in qr.rows.iter().enumerate() {
        let Some(cell) = row.get(geom_col) else {
            skipped_rows += 1;
            continue;
        };
        let Some(geom) = parse_geometry_to_geojson(cell) else {
            skipped_rows += 1;
            continue;
        };
        expand_geojson_geom_bbox(&geom, &mut min_x, &mut min_y, &mut max_x, &mut max_y);

        let mut props = Map::new();
        for (k, v) in row {
            if k != geom_col {
                props.insert(k.clone(), v.clone());
            }
        }
        if idx % sample_stride == 0 && preview_geometries.len() < 2_000 {
            preview_geometries.push(geom.clone());
            preview_properties.push(props.clone());
        }
        let feat = serde_json::json!({
            "type": "Feature",
            "geometry": geom,
            "properties": props,
        });
        serde_json::to_writer(&mut writer, &feat)
            .map_err(|e| format!("写入 SQL GeoJSONL 失败: {e}"))?;
        writer
            .write_all(b"\n")
            .map_err(|e| format!("写入换行失败: {e}"))?;
        exported_rows += 1;
    }
    writer.flush().map_err(|e| format!("刷盘失败: {e}"))?;

    let bbox_4326 = if min_x.is_finite() && min_y.is_finite() && max_x.is_finite() && max_y.is_finite() {
        Some([min_x, min_y, max_x, max_y])
    } else {
        None
    };

    Ok(StagedSqlGeoJsonl {
        path,
        exported_rows,
        skipped_rows,
        bbox_4326,
        preview_geometries,
        preview_properties,
    })
}

// ---------------------------------------------------------------------------
// GDAL / PROJ runtime resolution & exact source bbox calculation
// ---------------------------------------------------------------------------

fn dir_contains_gdal_dll(dir: &Path) -> bool {
    if !dir.is_dir() {
        return false;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        #[cfg(target_os = "windows")]
        if name.starts_with("gdal") && name.ends_with(".dll") {
            return true;
        }
        #[cfg(target_os = "macos")]
        if name.starts_with("libgdal") && name.ends_with(".dylib") {
            return true;
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        if name.starts_with("libgdal") && name.contains(".so") {
            return true;
        }
    }
    false
}

/// Resolves bundled or configured `gdal/bin` plus `GDAL_DATA` / `PROJ_DATA` / `PROJ_LIB`
/// environment overrides for `ExportRuntimeOptions`.
pub fn resolve_gdal_bin_and_env() -> (Option<String>, BTreeMap<String, String>) {
    let mut gdal_bin: Option<PathBuf> = None;

    if let Ok(env_bin) = std::env::var("DBSTUDIO_GDAL_BIN") {
        let p = PathBuf::from(env_bin.trim());
        if !env_bin.trim().is_empty() && p.is_dir() {
            gdal_bin = Some(p);
        }
    }
    if gdal_bin.is_none() {
        if let Some(dir) = gis_core::gdal_ffi::gdal_bin_dir() {
            gdal_bin = Some(dir);
        }
    }
    if gdal_bin.is_none() {
        let mut bases: Vec<PathBuf> = Vec::new();
        if let Ok(exe) = std::env::current_exe() {
            if let Some(p) = exe.parent() {
                bases.push(p.to_path_buf());
            }
        }
        if let Ok(cwd) = std::env::current_dir() {
            bases.push(cwd);
        }
        'search: for base in bases {
            let mut cur: Option<&Path> = Some(base.as_path());
            for _ in 0..6 {
                let Some(anc) = cur else { break };
                for rel in [
                    PathBuf::from("gdal").join("bin"),
                    PathBuf::from("resources").join("gdal").join("bin"),
                    PathBuf::from("apps").join("desktop").join("resources").join("gdal").join("bin"),
                    PathBuf::from("src-tauri").join("target").join("release").join("gdal").join("bin"),
                    PathBuf::from("src-tauri").join("target").join("debug").join("gdal").join("bin"),
                ] {
                    let cand = anc.join(rel);
                    if dir_contains_gdal_dll(&cand) {
                        gdal_bin = Some(cand);
                        break 'search;
                    }
                }
                cur = anc.parent();
            }
        }
    }

    let mut env = BTreeMap::new();
    for key in ["GDAL_DATA", "PROJ_DATA", "PROJ_LIB"] {
        if let Ok(val) = std::env::var(key) {
            if !val.trim().is_empty() && Path::new(val.trim()).is_dir() {
                env.insert(key.to_string(), val.trim().to_string());
            }
        }
    }
    if let Some(ref bin_dir) = gdal_bin {
        let parent = bin_dir.parent().unwrap_or(bin_dir.as_path());
        if !env.contains_key("GDAL_DATA") {
            for cand in [
                bin_dir.join("gdal-data"),
                parent.join("share").join("gdal"),
                parent.join("data"),
                parent.join("gdal-data"),
            ] {
                if cand.is_dir() {
                    env.insert("GDAL_DATA".to_string(), cand.display().to_string());
                    break;
                }
            }
        }
        if !env.contains_key("PROJ_DATA") {
            for cand in [
                bin_dir.join("proj-data"),
                bin_dir.join("proj"),
                parent.join("share").join("proj"),
                parent.join("proj"),
                parent.join("proj-data"),
            ] {
                if cand.is_dir() {
                    let s = cand.display().to_string();
                    env.insert("PROJ_DATA".to_string(), s.clone());
                    env.entry("PROJ_LIB".to_string()).or_insert(s);
                    break;
                }
            }
        }
    }

    (gdal_bin.map(|p| p.display().to_string()), env)
}

fn transform_bbox_to_4326(
    bbox: [f64; 4],
    crs: Option<&str>,
    gdal_bin: Option<&str>,
) -> [f64; 4] {
    let [x0, y0, x1, y1] = bbox;
    let min_x = x0.min(x1);
    let min_y = y0.min(y1);
    let max_x = x0.max(x1);
    let max_y = y0.max(y1);

    let crs_str = crs.unwrap_or("").trim();
    let upper = crs_str.to_ascii_uppercase();

    if upper.contains("GCJ02") || upper.contains("GCJ-02") {
        let (lon0, lat0) = gis_core::china_crs::transform_china_coordinate(
            min_x,
            min_y,
            gis_core::china_crs::ChinaCrsKind::GCJ02,
            gis_core::china_crs::ChinaCrsKind::WGS84,
        );
        let (lon1, lat1) = gis_core::china_crs::transform_china_coordinate(
            max_x,
            max_y,
            gis_core::china_crs::ChinaCrsKind::GCJ02,
            gis_core::china_crs::ChinaCrsKind::WGS84,
        );
        return [lon0.min(lon1), lat0.min(lat1), lon0.max(lon1), lat0.max(lat1)];
    }
    if upper.contains("BD09") || upper.contains("BD-09") {
        let (lon0, lat0) = gis_core::china_crs::transform_china_coordinate(
            min_x,
            min_y,
            gis_core::china_crs::ChinaCrsKind::BD09,
            gis_core::china_crs::ChinaCrsKind::WGS84,
        );
        let (lon1, lat1) = gis_core::china_crs::transform_china_coordinate(
            max_x,
            max_y,
            gis_core::china_crs::ChinaCrsKind::BD09,
            gis_core::china_crs::ChinaCrsKind::WGS84,
        );
        return [lon0.min(lon1), lat0.min(lat1), lon0.max(lon1), lat0.max(lat1)];
    }
    if upper.contains("3857") || upper.contains("900913") || upper.contains("PSEUDO-MERCATOR") {
        let sw = mercator_to_lon_lat(min_x, min_y);
        let ne = mercator_to_lon_lat(max_x, max_y);
        return [sw[0], sw[1], ne[0], ne[1]];
    }

    let looks_lonlat = min_x >= -180.1 && max_x <= 180.1 && min_y >= -90.1 && max_y <= 90.1;
    if looks_lonlat
        && (crs_str.is_empty()
            || upper.contains("4326")
            || upper.contains("4490")
            || upper.contains("WGS 84")
            || upper.contains("WGS84")
            || upper.contains("CRS84"))
    {
        return [min_x, min_y, max_x, max_y];
    }

    if !crs_str.is_empty() {
        let mut xs = [min_x, min_x, max_x, max_x];
        let mut ys = [min_y, max_y, min_y, max_y];
        if gis_core::gdal_ffi::gdal_transform_coords_to_epsg(
            crs_str,
            4326,
            &mut xs,
            &mut ys,
            gdal_bin,
        )
        .is_ok()
        {
            let rx0 = xs.iter().copied().fold(f64::INFINITY, f64::min);
            let rx1 = xs.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            let ry0 = ys.iter().copied().fold(f64::INFINITY, f64::min);
            let ry1 = ys.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            if rx0.is_finite() && rx1.is_finite() && ry0.is_finite() && ry1.is_finite() {
                return [rx0, ry0, rx1, ry1];
            }
        }
    }

    [min_x, min_y, max_x, max_y]
}

fn scan_geojson_file_bbox(path: &Path) -> Option<[f64; 4]> {
    use std::io::BufRead;
    let file = std::fs::File::open(path).ok()?;
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();

    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;

    if ext == "geojsonl" || ext == "geojsonseq" || ext == "ndjson" {
        let reader = std::io::BufReader::new(file);
        for line in reader.lines().map_while(Result::ok) {
            let trimmed = line.trim().trim_start_matches('\u{1e}');
            if trimmed.is_empty() {
                continue;
            }
            if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
                if let Some(geom) = val.get("geometry") {
                    expand_geojson_geom_bbox(geom, &mut min_x, &mut min_y, &mut max_x, &mut max_y);
                } else {
                    expand_geojson_geom_bbox(&val, &mut min_x, &mut min_y, &mut max_x, &mut max_y);
                }
            }
        }
    } else if let Ok(val) = serde_json::from_reader::<_, Value>(std::io::BufReader::new(file)) {
        if let Some(features) = val.get("features").and_then(|v| v.as_array()) {
            for feat in features {
                if let Some(geom) = feat.get("geometry") {
                    expand_geojson_geom_bbox(geom, &mut min_x, &mut min_y, &mut max_x, &mut max_y);
                }
            }
        } else {
            expand_geojson_geom_bbox(&val, &mut min_x, &mut min_y, &mut max_x, &mut max_y);
        }
    }

    if min_x.is_finite() && min_y.is_finite() && max_x.is_finite() && max_y.is_finite() {
        Some([min_x, min_y, max_x, max_y])
    } else {
        None
    }
}

/// Computes an exact WGS84 (`EPSG:4326`) bounding box for any `PrintLayerSource`
/// (including `localFile` via GDAL OGR extent + OSR reprojection and streaming `geojsonFile`).
pub fn compute_source_bbox_4326(
    source: &PrintLayerSource,
    gdal_bin: Option<&str>,
    gdal_env: &BTreeMap<String, String>,
) -> Option<[f64; 4]> {
    match source {
        PrintLayerSource::InlineGeojson {
            feature_collection,
            source_crs,
        } => {
            let mut min_x = f64::INFINITY;
            let mut min_y = f64::INFINITY;
            let mut max_x = f64::NEG_INFINITY;
            let mut max_y = f64::NEG_INFINITY;
            if let Some(features) = feature_collection
                .get("features")
                .and_then(|v| v.as_array())
            {
                for feat in features {
                    if let Some(geom) = feat.get("geometry") {
                        expand_geojson_geom_bbox(
                            geom,
                            &mut min_x,
                            &mut min_y,
                            &mut max_x,
                            &mut max_y,
                        );
                    }
                }
            }
            if min_x.is_finite() && min_y.is_finite() && max_x.is_finite() && max_y.is_finite() {
                Some(transform_bbox_to_4326(
                    [min_x, min_y, max_x, max_y],
                    source_crs.as_deref(),
                    gdal_bin,
                ))
            } else {
                None
            }
        }
        PrintLayerSource::GeojsonFile { path, source_crs } => {
            let p = Path::new(path.trim());
            if !p.is_file() {
                return None;
            }
            let raw = scan_geojson_file_bbox(p)?;
            Some(transform_bbox_to_4326(raw, source_crs.as_deref(), gdal_bin))
        }
        PrintLayerSource::LocalFile {
            path,
            layer_name,
            source_crs,
            open_options,
            ..
        } => {
            let p = Path::new(path.trim());
            if !p.exists() {
                return None;
            }
            let req = gis_core::gdal_ffi::GdalInspectRequest {
                path: path.trim().to_string(),
                open_options: open_options.clone(),
                gdal_bin: gdal_bin.map(str::to_string),
                env: gdal_env.clone(),
            };
            if let Ok(info) = gis_core::gdal_ffi::gdal_inspect(&req) {
                let layer = layer_name
                    .as_deref()
                    .and_then(|ln| info.layers.iter().find(|l| l.name == ln))
                    .or_else(|| info.layers.first());
                if let Some(l) = layer {
                    if let Some(ext) = &l.extent {
                        let eff_crs = source_crs.as_deref().or(l.crs.as_deref());
                        return Some(transform_bbox_to_4326(
                            [ext.min_x, ext.min_y, ext.max_x, ext.max_y],
                            eff_crs,
                            gdal_bin,
                        ));
                    }
                }
            }
            let ext_lower = p
                .extension()
                .and_then(|e| e.to_str())
                .map(|s| s.to_ascii_lowercase())
                .unwrap_or_default();
            if matches!(
                ext_lower.as_str(),
                "geojson" | "json" | "geojsonl" | "geojsonseq"
            ) {
                let raw = scan_geojson_file_bbox(p)?;
                return Some(transform_bbox_to_4326(raw, source_crs.as_deref(), gdal_bin));
            }
            None
        }
    }
}

pub fn open_output_file(path: &str) -> Result<(), String> {
    let p = Path::new(path);
    if !p.exists() {
        return Err(format!("文件不存在：{path}"));
    }
    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("cmd")
            .args(["/C", "start", "", path])
            .spawn()
            .map_err(|e| e.to_string())?;
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(path)
            .spawn()
            .map_err(|e| e.to_string())?;
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        std::process::Command::new("xdg-open")
            .arg(path)
            .spawn()
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

pub fn reveal_output_in_folder(path: &str) -> Result<(), String> {
    let p = Path::new(path);
    #[cfg(target_os = "windows")]
    {
        if p.exists() {
            std::process::Command::new("explorer")
                .args([format!("/select,{}", p.display())])
                .spawn()
                .map_err(|e| e.to_string())?;
        } else if let Some(parent) = p.parent() {
            std::process::Command::new("explorer")
                .arg(parent)
                .spawn()
                .map_err(|e| e.to_string())?;
        }
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .args(["-R", path])
            .spawn()
            .map_err(|e| e.to_string())?;
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Some(parent) = p.parent() {
            std::process::Command::new("xdg-open")
                .arg(parent)
                .spawn()
                .map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Lightweight framing canvas XYZ tile preview cache
// ---------------------------------------------------------------------------

type TileKey = (String, u32, u32, u32);
type TileResult = (TileKey, Result<(usize, usize, Vec<u8>), String>);

struct PrintTileCache {
    textures: BTreeMap<TileKey, egui::TextureHandle>,
    inflight: BTreeSet<TileKey>,
    failed: BTreeSet<TileKey>,
    tx: Sender<TileResult>,
    rx: Receiver<TileResult>,
    client: Option<reqwest::Client>,
}

impl Default for PrintTileCache {
    fn default() -> Self {
        let (tx, rx) = mpsc::channel();
        let client = reqwest::Client::builder()
            .user_agent("DB-Studio-Next/0.1")
            .timeout(Duration::from_secs(10))
            .build()
            .ok();
        Self {
            textures: BTreeMap::new(),
            inflight: BTreeSet::new(),
            failed: BTreeSet::new(),
            tx,
            rx,
            client,
        }
    }
}

impl PrintTileCache {
    fn poll_uploads(&mut self, ctx: &egui::Context) {
        let mut uploaded = false;
        while let Ok((key, res)) = self.rx.try_recv() {
            self.inflight.remove(&key);
            match res {
                Ok((w, h, rgba)) => {
                    if self.textures.len() >= 256 {
                        if let Some(first_k) = self.textures.keys().next().cloned() {
                            self.textures.remove(&first_k);
                        }
                    }
                    let img = egui::ColorImage::from_rgba_unmultiplied([w, h], &rgba);
                    let name = format!("print_xyz_{}_{}_{}", key.1, key.2, key.3);
                    let handle = ctx.load_texture(name, img, egui::TextureOptions::LINEAR);
                    self.textures.insert(key, handle);
                    uploaded = true;
                }
                Err(_) => {
                    self.failed.insert(key);
                }
            }
        }
        if uploaded {
            ctx.request_repaint();
        }
    }

    fn request_tile(
        &mut self,
        key: TileKey,
        url: String,
        headers: BTreeMap<String, String>,
        rt: &tokio::runtime::Runtime,
    ) {
        if self.textures.contains_key(&key)
            || self.inflight.contains(&key)
            || self.failed.contains(&key)
        {
            return;
        }
        self.inflight.insert(key.clone());
        let tx = self.tx.clone();
        let shared_client = self.client.clone();
        rt.spawn(async move {
            let client = match shared_client {
                Some(c) => Ok(c),
                None => reqwest::Client::builder()
                    .user_agent("DB-Studio-Next/0.1")
                    .timeout(Duration::from_secs(10))
                    .build(),
            };
            let res = match client {
                Ok(c) => {
                    let mut req = c.get(&url);
                    for (k, v) in &headers {
                        if !k.trim().is_empty() {
                            req = req.header(k.trim(), v.as_str());
                        }
                    }
                    match req.send().await {
                        Ok(resp) if resp.status().is_success() => match resp.bytes().await {
                            Ok(bytes) => match image::load_from_memory(&bytes) {
                                Ok(dyn_img) => {
                                    let rgba = dyn_img.to_rgba8();
                                    Ok((
                                        rgba.width() as usize,
                                        rgba.height() as usize,
                                        rgba.into_raw(),
                                    ))
                                }
                                Err(e) => Err(e.to_string()),
                            },
                            Err(e) => Err(e.to_string()),
                        },
                        Ok(resp) => Err(format!("HTTP {}", resp.status())),
                        Err(e) => Err(e.to_string()),
                    }
                }
                Err(e) => Err(e.to_string()),
            };
            let _ = tx.send((key, res));
        });
    }
}

// ---------------------------------------------------------------------------
// Layer & viewport state types
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SymbolGeomKind {
    Point,
    Line,
    Polygon,
}

impl SymbolGeomKind {
    fn from_symbol(sym: &PrintSymbolSpec) -> Self {
        match sym {
            PrintSymbolSpec::Point { .. } => Self::Point,
            PrintSymbolSpec::Line { .. } => Self::Line,
            PrintSymbolSpec::Polygon { .. } => Self::Polygon,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Point => "点 (Point)",
            Self::Line => "线 (Line)",
            Self::Polygon => "面 (Polygon)",
        }
    }
}

#[derive(Debug, Clone)]
pub struct AvailableSqlLayer {
    pub label: String,
    pub geom_col: String,
    pub query_result: QueryResult,
}

fn geom_kind_from_type_name(raw: &str) -> Option<SymbolGeomKind> {
    let s = raw.trim().to_ascii_lowercase();
    if s.is_empty() || s == "unknown" || s == "none" || s == "mixed" {
        return None;
    }
    if s.contains("poly") || s.contains("surface") {
        Some(SymbolGeomKind::Polygon)
    } else if s.contains("line") || s.contains("curve") || s.contains("string") {
        Some(SymbolGeomKind::Line)
    } else if s.contains("point") {
        Some(SymbolGeomKind::Point)
    } else {
        None
    }
}

fn infer_geom_kind_from_fields(fields: &[LayerFieldSummary]) -> Option<SymbolGeomKind> {
    for f in fields {
        if let Some(k) = geom_kind_from_type_name(&f.geometry_kind) {
            return Some(k);
        }
    }
    None
}

fn try_preview_gdal_features(
    path: &str,
    layer_name: &str,
    gdal_bin: Option<&str>,
    gdal_env: &BTreeMap<String, String>,
) -> (Vec<Value>, Vec<Map<String, Value>>) {
    let req = gis_core::gdal_ffi::GdalPreviewRequest {
        path: path.to_string(),
        layer_name: layer_name.to_string(),
        limit: 2_500,
        max_bytes: Some(64 * 1024 * 1024),
        open_options: Vec::new(),
        gdal_bin: gdal_bin.map(ToOwned::to_owned),
        env: gdal_env.clone(),
    };
    let Ok(preview) = gis_core::gdal_ffi::gdal_preview_attributes(&req) else {
        return (Vec::new(), Vec::new());
    };
    let mut geoms = Vec::new();
    let mut props = Vec::new();
    for (idx, g) in preview.geometries.into_iter().enumerate() {
        if !g.is_null() {
            geoms.push(g);
            let p = preview.rows.get(idx).cloned().unwrap_or_default();
            props.push(p);
        }
    }
    (geoms, props)
}

#[derive(Debug, Clone)]
pub struct UiLayerEntry {
    pub spec: PrintLayerSpec,
    pub preview_geometries: Vec<Value>,
    pub preview_properties: Vec<Map<String, Value>>,
    pub preview_bbox: Option<[f64; 4]>,
    pub inspected_fields: Vec<LayerFieldSummary>,
    pub geom_kind: SymbolGeomKind,
    pub graduated_class_count: usize,
    pub graduated_method: GraduatedMethod,
    pub graduated_ramp_idx: usize,
    pub dash_text: String,
    pub staged_temp_file: Option<PathBuf>,
    pub rule_gen_notice: Option<(bool, String)>,
}

impl UiLayerEntry {
    pub fn from_spec(spec: PrintLayerSpec) -> Self {
        let geom_kind = SymbolGeomKind::from_symbol(&spec.style.default_symbol);
        let dash_text = symbol_dash_text(&spec.style.default_symbol);
        let graduated_method = spec
            .style
            .classification_method
            .unwrap_or(GraduatedMethod::EqualInterval);
        let (preview_geometries, preview_properties, mut preview_bbox) = match &spec.source {
            PrintLayerSource::InlineGeojson {
                feature_collection, ..
            } => extract_preview_from_fc(feature_collection),
            PrintLayerSource::GeojsonFile { path, .. }
            | PrintLayerSource::LocalFile { path, .. } => {
                // Lightweight preview for small local GeoJSON files (< 4 MiB)
                try_preview_small_geojson(Path::new(path))
            }
        };
        let (gdal_bin, gdal_env) = resolve_gdal_bin_and_env();
        if preview_bbox.is_none() {
            preview_bbox = compute_source_bbox_4326(&spec.source, gdal_bin.as_deref(), &gdal_env);
        }
        let mut inspected_fields = infer_fields_from_props(&preview_properties, geom_kind);
        if inspected_fields.is_empty() {
            if let Ok(fields) = inspect_layer_fields(&spec.source, gdal_bin.as_deref()) {
                if !fields.is_empty() {
                    inspected_fields = fields;
                }
            }
        }
        Self {
            spec,
            preview_geometries,
            preview_properties,
            preview_bbox,
            inspected_fields,
            geom_kind,
            graduated_class_count: 5,
            graduated_method,
            graduated_ramp_idx: 0,
            dash_text,
            staged_temp_file: None,
            rule_gen_notice: None,
        }
    }

    pub fn is_source_missing(&self) -> bool {
        match &self.spec.source {
            PrintLayerSource::LocalFile { path, .. }
            | PrintLayerSource::GeojsonFile { path, .. } => {
                let p = path.trim();
                p.is_empty() || !Path::new(p).exists()
            }
            PrintLayerSource::InlineGeojson { .. } => false,
        }
    }

    pub fn missing_icon_paths(&self) -> Vec<String> {
        let mut missing = Vec::new();
        if let PrintSymbolSpec::Point {
            icon_path: Some(p), ..
        } = &self.spec.style.default_symbol
        {
            if !p.trim().is_empty() && !Path::new(p.trim()).exists() {
                missing.push(p.clone());
            }
        }
        for r in &self.spec.style.rules {
            if let PrintSymbolSpec::Point {
                icon_path: Some(p), ..
            } = &r.symbol
            {
                if !p.trim().is_empty() && !Path::new(p.trim()).exists() {
                    missing.push(p.clone());
                }
            }
        }
        missing
    }
}

fn symbol_dash_text(sym: &PrintSymbolSpec) -> String {
    let arr = match sym {
        PrintSymbolSpec::Line { dash_array_mm, .. }
        | PrintSymbolSpec::Polygon { dash_array_mm, .. } => dash_array_mm,
        PrintSymbolSpec::Point { .. } => return String::new(),
    };
    arr.iter()
        .map(|v| format!("{v}"))
        .collect::<Vec<_>>()
        .join(", ")
}

fn parse_dash_text(raw: &str) -> Vec<f32> {
    raw.split(|c: char| c == ',' || c == ' ' || c == ';')
        .filter_map(|s| {
            let t = s.trim();
            if t.is_empty() {
                None
            } else {
                t.parse::<f32>().ok().filter(|v| v.is_finite() && *v > 0.0)
            }
        })
        .collect()
}

fn extract_preview_from_fc(fc: &Value) -> (Vec<Value>, Vec<Map<String, Value>>, Option<[f64; 4]>) {
    let mut geoms = Vec::new();
    let mut props = Vec::new();
    if let Some(features) = fc.get("features").and_then(|v| v.as_array()) {
        for feat in features.iter().take(5_000) {
            if let Some(g) = feat.get("geometry") {
                if !g.is_null() {
                    geoms.push(g.clone());
                    let p = feat
                        .get("properties")
                        .and_then(|v| v.as_object())
                        .cloned()
                        .unwrap_or_default();
                    props.push(p);
                }
            }
        }
    }
    let bbox = bbox_of_geometries(&geoms);
    (geoms, props, bbox)
}

fn try_preview_small_geojson(
    path: &Path,
) -> (Vec<Value>, Vec<Map<String, Value>>, Option<[f64; 4]>) {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    if ext != "geojson" && ext != "json" {
        return (Vec::new(), Vec::new(), None);
    }
    let Ok(meta) = std::fs::metadata(path) else {
        return (Vec::new(), Vec::new(), None);
    };
    if meta.len() > 8 * 1024 * 1024 {
        return (Vec::new(), Vec::new(), None);
    }
    let Ok(text) = std::fs::read_to_string(path) else {
        return (Vec::new(), Vec::new(), None);
    };
    let Ok(val) = serde_json::from_str::<Value>(&text) else {
        return (Vec::new(), Vec::new(), None);
    };
    extract_preview_from_fc(&val)
}

fn infer_fields_from_props(
    props: &[Map<String, Value>],
    kind: SymbolGeomKind,
) -> Vec<LayerFieldSummary> {
    let mut seen: BTreeMap<String, bool> = BTreeMap::new();
    for p in props.iter().take(200) {
        for (k, v) in p {
            let is_num = v.is_number();
            seen.entry(k.clone())
                .and_modify(|prev| *prev = *prev && is_num)
                .or_insert(is_num);
        }
    }
    seen.into_iter()
        .map(|(name, is_numeric)| LayerFieldSummary {
            name,
            is_numeric,
            geometry_kind: kind.label().to_string(),
        })
        .collect()
}

#[derive(Debug, Clone)]
struct FramingViewportState {
    /// Mercator center X/Y in EPSG:3857 meters
    center_mx: f64,
    center_my: f64,
    /// Pixels per Mercator meter
    px_per_m: f64,
    drag_mode: Option<FrameDragMode>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FrameDragMode {
    PanMap,
    MoveFrame,
    ResizeNW,
    ResizeNE,
    ResizeSW,
    ResizeSE,
}

impl Default for FramingViewportState {
    fn default() -> Self {
        let [cx, cy] = lon_lat_to_mercator(116.40, 39.92);
        Self {
            center_mx: cx,
            center_my: cy,
            px_per_m: 0.008,
            drag_mode: None,
        }
    }
}

impl FramingViewportState {
    #[inline]
    fn to_screen(&self, rect: Rect, mx: f64, my: f64) -> Pos2 {
        Pos2::new(
            (rect.center().x as f64 + (mx - self.center_mx) * self.px_per_m) as f32,
            (rect.center().y as f64 - (my - self.center_my) * self.px_per_m) as f32,
        )
    }

    #[inline]
    fn to_merc(&self, rect: Rect, p: Pos2) -> [f64; 2] {
        [
            self.center_mx + (p.x as f64 - rect.center().x as f64) / self.px_per_m,
            self.center_my - (p.y as f64 - rect.center().y as f64) / self.px_per_m,
        ]
    }

    fn fit_merc_bbox(&mut self, bbox_3857: [f64; 4], viewport: Vec2) {
        let [min_x, min_y, max_x, max_y] = bbox_3857;
        if !min_x.is_finite() || !max_x.is_finite() {
            return;
        }
        self.center_mx = 0.5 * (min_x + max_x);
        self.center_my = 0.5 * (min_y + max_y);
        let dx = (max_x - min_x).abs().max(100.0);
        let dy = (max_y - min_y).abs().max(100.0);
        let sx = (viewport.x as f64 * 0.76) / dx;
        let sy = (viewport.y as f64 * 0.76) / dy;
        self.px_per_m = sx.min(sy).clamp(1e-7, 100.0);
    }
}

// ---------------------------------------------------------------------------
// Background Job Events (delivered via internal mpsc or caller BgEvent)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct SqlSourceContext {
    pub profile: ConnectionProfile,
    pub sql: String,
    pub geom_col: String,
    pub target_layer_id: String,
    pub is_truncated: bool,
    pub preview_rows: usize,
    pub total_rows: usize,
    pub prompt_dismissed: bool,
}

#[derive(Debug, Clone)]
pub enum PrintLayoutModalAction {
    None,
    Closed,
    Toast { is_error: bool, message: String },
}

// ---------------------------------------------------------------------------
// Main Panel State
// ---------------------------------------------------------------------------

pub struct PrintLayoutState {
    pub initialized: bool,
    pub maximize_preview: bool,
    pub active_tab: usize,

    // Extent
    pub extent_mode: ExtentMode,
    pub extent_crs: ExtentCrs,
    pub min_x_str: String,
    pub min_y_str: String,
    pub max_x_str: String,
    pub max_y_str: String,
    pub center_lon_str: String,
    pub center_lat_str: String,
    pub scale_denom_str: String,

    // Page & DPI
    pub paper_preset: PaperPreset,
    pub width_mm_str: String,
    pub height_mm_str: String,
    pub dpi_str: String,
    pub margin_mm_str: String,
    pub width_px_str: String,
    pub height_px_str: String,
    pub lock_physical_on_px_edit: bool,

    // Basemap
    pub basemap_enabled: bool,
    pub basemap_import_selected: String,
    pub basemap_url: String,
    pub basemap_subdomains: String,
    pub basemap_headers: Vec<(String, String)>,
    pub basemap_opacity: f32,
    pub basemap_zoom_mode: ZoomMode,
    pub basemap_fixed_zoom_str: String,
    pub basemap_min_zoom_str: String,
    pub basemap_max_zoom_str: String,
    pub basemap_max_concurrency: usize,
    pub basemap_timeout_sec: u64,
    pub basemap_retries: u32,
    pub basemap_cache_dir: String,
    pub basemap_import_notice: Option<String>,

    // Layers (UI order: index 0 = TOP-MOST; serialized reversed to PrintJobSpec.layers)
    pub ui_layers: Vec<UiLayerEntry>,
    pub selected_layer_idx: Option<usize>,

    // Layout & Title (NO automatic "专题地图" filling!)
    pub title: String,
    pub subtitle: String,
    pub layout: PrintLayoutSpec,

    // Output
    pub output_path: String,
    pub output_format: OutputFormat,
    pub jpeg_quality: u8,
    pub geotiff_compression: GeoTiffCompression,
    pub transparent_background: bool,
    pub background_color: String,

    // Viewport & Estimate
    viewport: FramingViewportState,
    tile_cache: PrintTileCache,
    last_spec_hash: u64,
    last_spec_change_at: Option<Instant>,
    pub estimate: Option<PrintEstimateResult>,
    pub risk_confirmed: bool,
    pub sql_truncation_notice: Option<String>,
    pub sql_context: Option<SqlSourceContext>,
    pub available_sql_layers: Vec<AvailableSqlLayer>,
    sql_export_running: bool,
    sql_export_rx: Option<Receiver<Result<StagedSqlGeoJsonl, String>>>,
    pub sql_export_status: Option<(bool, String)>,

    // Cached bundled GDAL runtime paths
    gdal_bin: Option<String>,
    gdal_env: BTreeMap<String, String>,

    // Template status
    pub template_notice: Option<(bool, String)>,

    // Background execution handle
    pub job_running: bool,
    pub active_job_id: Option<String>,
    cancel_flag: Option<Arc<AtomicBool>>,
    job_started_at: Option<Instant>,
    pub last_progress: Option<PrintJobProgressEvent>,
    progress_rx: Option<Receiver<PrintJobProgressEvent>>,

    // Session temp files (cleaned up on layer removal / close when idle)
    staged_temp_files: Vec<PathBuf>,

    // Persistent wgpu GPU layer cache (renders 130,000+ polygons smoothly!)
    gpu_layer_cache: BTreeMap<String, GpuLayerCacheEntry>,
    gpu_load_tx: Sender<GpuLayerLoadMsg>,
    gpu_load_rx: Receiver<GpuLayerLoadMsg>,
}

struct GpuLayerCacheEntry {
    fingerprint: u64,
    data: Arc<GpuLayerData>,
    feature_count: usize,
    loading: bool,
}

struct GpuLayerLoadMsg {
    layer_id: String,
    fingerprint: u64,
    feature_count: usize,
    data: Option<Arc<GpuLayerData>>,
}

impl Default for PrintLayoutState {
    fn default() -> Self {
        Self::new()
    }
}

impl PrintLayoutState {
    pub fn new() -> Self {
        let width_mm = 1000.0;
        let height_mm = 1000.0;
        let dpi = 254;
        let width_px = mm_to_px(width_mm, dpi);
        let height_px = mm_to_px(height_mm, dpi);
        let (gdal_bin, gdal_env) = resolve_gdal_bin_and_env();
        let (gpu_tx, gpu_rx) = mpsc::channel();
        Self {
            initialized: false,
            maximize_preview: false,
            active_tab: 0,
            extent_mode: ExtentMode::Bbox,
            extent_crs: ExtentCrs::Epsg4326,
            min_x_str: "116.200000".into(),
            min_y_str: "39.800000".into(),
            max_x_str: "116.600000".into(),
            max_y_str: "40.050000".into(),
            center_lon_str: "116.400000".into(),
            center_lat_str: "39.925000".into(),
            scale_denom_str: "50000".into(),
            paper_preset: PaperPreset::Wall1m,
            width_mm_str: format!("{width_mm:.1}"),
            height_mm_str: format!("{height_mm:.1}"),
            dpi_str: dpi.to_string(),
            margin_mm_str: "12.0".into(),
            width_px_str: width_px.to_string(),
            height_px_str: height_px.to_string(),
            lock_physical_on_px_edit: false,
            basemap_enabled: false,
            basemap_import_selected: "选择端内底图配置导入…".into(),
            basemap_url: String::new(),
            basemap_subdomains: String::new(),
            basemap_headers: Vec::new(),
            basemap_opacity: 1.0,
            basemap_zoom_mode: ZoomMode::Auto,
            basemap_fixed_zoom_str: "14".into(),
            basemap_min_zoom_str: "0".into(),
            basemap_max_zoom_str: "19".into(),
            basemap_max_concurrency: 6,
            basemap_timeout_sec: 15,
            basemap_retries: 2,
            basemap_cache_dir: String::new(),
            basemap_import_notice: None,
            ui_layers: Vec::new(),
            selected_layer_idx: None,
            title: String::new(),
            subtitle: String::new(),
            layout: PrintLayoutSpec::default(),
            output_path: String::new(),
            output_format: OutputFormat::Png,
            jpeg_quality: 90,
            geotiff_compression: GeoTiffCompression::Lzw,
            transparent_background: false,
            background_color: "#ffffff".into(),
            viewport: FramingViewportState::default(),
            tile_cache: PrintTileCache::default(),
            last_spec_hash: 0,
            last_spec_change_at: None,
            estimate: None,
            risk_confirmed: false,
            sql_truncation_notice: None,
            sql_context: None,
            available_sql_layers: Vec::new(),
            sql_export_running: false,
            sql_export_rx: None,
            sql_export_status: None,
            gdal_bin,
            gdal_env,
            template_notice: None,
            job_running: false,
            active_job_id: None,
            cancel_flag: None,
            job_started_at: None,
            last_progress: None,
            progress_rx: None,
            staged_temp_files: Vec::new(),
            gpu_layer_cache: BTreeMap::new(),
            gpu_load_tx: gpu_tx,
            gpu_load_rx: gpu_rx,
        }
    }

    pub fn open_global(&mut self, basemaps: &[BasemapConfig], active_basemap_name: Option<&str>) {
        self.open_global_with_sql(basemaps, active_basemap_name, Vec::new());
    }

    pub fn open_global_with_sql(
        &mut self,
        basemaps: &[BasemapConfig],
        active_basemap_name: Option<&str>,
        available_sql_layers: Vec<AvailableSqlLayer>,
    ) {
        self.available_sql_layers = available_sql_layers;
        if !self.initialized {
            self.initialized = true;
            if let Some(name) = active_basemap_name {
                if let Some(bm) = basemaps.iter().find(|b| b.name == name && b.enabled) {
                    self.import_basemap_config(bm);
                }
            } else if let Some(bm) = basemaps.iter().find(|b| b.enabled && b.crs == "EPSG:3857") {
                self.import_basemap_config(bm);
            }
        }
        self.sql_truncation_notice = None;
        self.sql_context = None;
        self.sql_export_status = None;
        self.refresh_estimate_now();
        self.fit_viewport_to_current_extent();
    }

    fn add_local_vector_file(&mut self, path: &Path) -> Result<usize, String> {
        let path_str = path.display().to_string();
        let file_stem = path
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "本地图层".into());
        let was_empty = self.ui_layers.is_empty();
        let mut added_count = 0usize;
        let mut first_bbox: Option<[f64; 4]> = None;

        // Inspect all sub-layers via GDAL so multi-layer GPKG/GDB and exact geometry types work.
        let req = gis_core::gdal_ffi::GdalInspectRequest {
            path: path_str.clone(),
            open_options: Vec::new(),
            gdal_bin: self.gdal_bin.clone(),
            env: self.gdal_env.clone(),
        };
        let inspected_layers = gis_core::gdal_ffi::gdal_inspect(&req)
            .ok()
            .map(|info| info.layers)
            .unwrap_or_default();

        if !inspected_layers.is_empty() {
            let multi = inspected_layers.len() > 1;
            for (li, linfo) in inspected_layers.iter().enumerate() {
                let raw_gtype = linfo
                    .base_geometry_type
                    .as_deref()
                    .unwrap_or("");
                let mut geom_kind = geom_kind_from_type_name(raw_gtype);
                let lyr_name_opt = if multi || !linfo.name.is_empty() {
                    Some(linfo.name.clone())
                } else {
                    None
                };
                let source_crs = linfo.crs.clone();
                let src = PrintLayerSource::LocalFile {
                    path: path_str.clone(),
                    layer_name: lyr_name_opt.clone(),
                    source_crs: source_crs.clone(),
                    encoding: None,
                    open_options: Vec::new(),
                };
                let mut fields: Vec<LayerFieldSummary> = linfo
                    .fields
                    .iter()
                    .map(|f| LayerFieldSummary {
                        name: f.name.clone(),
                        is_numeric: matches!(f.field_type.as_str(), "Integer" | "Integer64" | "Real"),
                        geometry_kind: geom_kind.map(|k| match k {
                            SymbolGeomKind::Point => "point",
                            SymbolGeomKind::Line => "line",
                            SymbolGeomKind::Polygon => "polygon",
                        }).unwrap_or("mixed").to_string(),
                    })
                    .collect();
                if geom_kind.is_none() {
                    if let Ok(extra_fields) = inspect_layer_fields(&src, self.gdal_bin.as_deref()) {
                        geom_kind = infer_geom_kind_from_fields(&extra_fields);
                        if fields.is_empty() {
                            fields = extra_fields;
                        }
                    }
                }
                let (mut preview_geoms, preview_props) = if path
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "geojson" | "json" | "geojsonl" | "ndjson"))
                {
                    let (g, p, _) = try_preview_small_geojson(path);
                    if g.is_empty() {
                        // Large GeoJSON (> 8 MiB, e.g. city grids) — stream preview via GDAL
                        try_preview_gdal_features(
                            &path_str,
                            &linfo.name,
                            self.gdal_bin.as_deref(),
                            &self.gdal_env,
                        )
                    } else {
                        (g, p)
                    }
                } else {
                    try_preview_gdal_features(
                        &path_str,
                        &linfo.name,
                        self.gdal_bin.as_deref(),
                        &self.gdal_env,
                    )
                };
                if geom_kind.is_none() && !preview_geoms.is_empty() {
                    geom_kind = Some(infer_geom_kind(&preview_geoms));
                }
                let resolved_kind = geom_kind.unwrap_or(SymbolGeomKind::Point);
                let color_hex = CATEGORICAL_COLORS[(self.ui_layers.len() + li) % CATEGORICAL_COLORS.len()];
                let color = hex_to_color32(color_hex);
                let display_name = if multi {
                    format!("{file_stem} · {}", linfo.name)
                } else if !linfo.name.is_empty() {
                    linfo.name.clone()
                } else {
                    file_stem.clone()
                };
                // Reuse extent directly from the single gdal_inspect call so 400MB+ files are NOT scanned twice!
                let preview_bbox = linfo.extent.as_ref().map(|ext| {
                    transform_bbox_to_4326(
                        [ext.min_x, ext.min_y, ext.max_x, ext.max_y],
                        source_crs.as_deref(),
                        self.gdal_bin.as_deref(),
                    )
                });
                if first_bbox.is_none() {
                    first_bbox = preview_bbox;
                }
                if preview_geoms.len() > 2_500 {
                    preview_geoms.truncate(2_500);
                }
                let entry = UiLayerEntry {
                    spec: PrintLayerSpec {
                        id: Uuid::new_v4().to_string(),
                        name: display_name,
                        visible: true,
                        opacity: 1.0,
                        source: src,
                        style: PrintStyleSpec {
                            default_symbol: default_symbol_for_kind(resolved_kind, Some(color)),
                            ..PrintStyleSpec::default()
                        },
                        label: PrintLabelSpec::default(),
                    },
                    preview_geometries: preview_geoms,
                    preview_properties: preview_props,
                    preview_bbox,
                    inspected_fields: fields,
                    geom_kind: resolved_kind,
                    graduated_class_count: 5,
                    graduated_method: GraduatedMethod::EqualInterval,
                    graduated_ramp_idx: 0,
                    dash_text: String::new(),
                    staged_temp_file: None,
                    rule_gen_notice: None,
                };
                self.ui_layers.insert(0, entry);
                self.selected_layer_idx = Some(0);
                added_count += 1;
            }
        } else {
            // Fallback when GDAL inspect is unavailable (e.g. plain GeoJSON)
            let src = PrintLayerSource::LocalFile {
                path: path_str,
                layer_name: None,
                source_crs: None,
                encoding: None,
                open_options: Vec::new(),
            };
            let mut entry = UiLayerEntry::from_spec(PrintLayerSpec {
                id: Uuid::new_v4().to_string(),
                name: file_stem,
                visible: true,
                opacity: 1.0,
                source: src,
                style: PrintStyleSpec::default(),
                label: PrintLabelSpec::default(),
            });
            let mut detected = infer_geom_kind_from_fields(&entry.inspected_fields);
            if detected.is_none() && !entry.preview_geometries.is_empty() {
                detected = Some(infer_geom_kind(&entry.preview_geometries));
            }
            if let Some(k) = detected {
                entry.geom_kind = k;
                let color_hex = CATEGORICAL_COLORS[self.ui_layers.len() % CATEGORICAL_COLORS.len()];
                entry.spec.style.default_symbol = default_symbol_for_kind(k, Some(hex_to_color32(color_hex)));
            }
            first_bbox = entry.preview_bbox;
            self.ui_layers.insert(0, entry);
            self.selected_layer_idx = Some(0);
            added_count = 1;
        }

        if was_empty {
            if let Some(bb) = first_bbox {
                self.set_bbox_4326(bb, 0.08);
                if self.extent_mode == ExtentMode::CenterScale {
                    self.sync_center_scale_from_bbox();
                }
                self.fit_viewport_to_current_extent();
            }
        }
        self.refresh_estimate_now();
        Ok(added_count)
    }

    fn add_sql_layer_from_available(&mut self, idx: usize) -> Result<String, String> {
        let Some(item) = self.available_sql_layers.get(idx).cloned() else {
            return Err("未找到所选 SQL 查询结果".into());
        };
        let was_empty = self.ui_layers.is_empty();
        let staged = stage_sql_query_result_to_geojsonl(&item.query_result, &item.geom_col)?;
        if staged.exported_rows == 0 {
            let _ = std::fs::remove_file(&staged.path);
            return Err(format!("查询结果「{}」的几何列「{}」没有有效要素", item.label, item.geom_col));
        }
        let preview_geoms = staged.preview_geometries;
        let preview_props = staged.preview_properties;
        let geom_kind = if !preview_geoms.is_empty() {
            infer_geom_kind(&preview_geoms)
        } else {
            SymbolGeomKind::Point
        };
        let color_hex = CATEGORICAL_COLORS[self.ui_layers.len() % CATEGORICAL_COLORS.len()];
        let color = hex_to_color32(color_hex);
        let bbox = staged.bbox_4326;
        let src = PrintLayerSource::GeojsonFile {
            path: staged.path.display().to_string(),
            source_crs: None,
        };
        let inspected_fields = infer_fields_from_props(&preview_props, geom_kind);
        self.staged_temp_files.push(staged.path.clone());
        let entry = UiLayerEntry {
            spec: PrintLayerSpec {
                id: Uuid::new_v4().to_string(),
                name: item.label.clone(),
                visible: true,
                opacity: 1.0,
                source: src,
                style: PrintStyleSpec {
                    default_symbol: default_symbol_for_kind(geom_kind, Some(color)),
                    ..PrintStyleSpec::default()
                },
                label: PrintLabelSpec::default(),
            },
            preview_geometries: preview_geoms,
            preview_properties: preview_props,
            preview_bbox: bbox,
            inspected_fields,
            geom_kind,
            graduated_class_count: 5,
            graduated_method: GraduatedMethod::EqualInterval,
            graduated_ramp_idx: 0,
            dash_text: String::new(),
            staged_temp_file: Some(staged.path),
            rule_gen_notice: None,
        };
        self.ui_layers.insert(0, entry);
        self.selected_layer_idx = Some(0);
        if was_empty {
            if let Some(bb) = bbox {
                self.set_bbox_4326(bb, 0.08);
                if self.extent_mode == ExtentMode::CenterScale {
                    self.sync_center_scale_from_bbox();
                }
                self.fit_viewport_to_current_extent();
            }
        }
        self.refresh_estimate_now();
        Ok(item.label)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn open_from_spatial_preview(
        &mut self,
        layer: Option<&MapLayer>,
        geom_col: &str,
        renderer: &str,
        theme_col: &str,
        basemaps: &[BasemapConfig],
        active_basemap_name: &str,
        viewport_bbox_4326: Option<[f64; 4]>,
        omitted_rows: usize,
        total_rows: usize,
        has_more: bool,
        full_qr: Option<&QueryResult>,
        profile: Option<ConnectionProfile>,
        executed_sql: Option<String>,
    ) {
        self.initialized = true;
        self.cleanup_unused_staged_files();
        self.ui_layers.clear();
        self.selected_layer_idx = None;
        self.sql_context = None;
        self.sql_export_running = false;
        self.sql_export_rx = None;
        self.sql_export_status = None;

        let db_truncated = omitted_rows > 0 || has_more;
        self.sql_truncation_notice = if db_truncated {
            Some(format!(
                "当前 SQL 结果预览已截断（已加载 {} 行{}）；可点击下方「导出完整 SQL 结果用于出图」将完整结果流式写入临时 .geojsonl。",
                total_rows.saturating_sub(omitted_rows),
                if omitted_rows > 0 { format!("，已省略 {omitted_rows} 行") } else { "（可能仍有更多行）".into() }
            ))
        } else {
            None
        };

        if let Some(bm) = basemaps.iter().find(|b| b.name == active_basemap_name && b.enabled) {
            self.import_basemap_config(bm);
        } else if active_basemap_name == "无底图" {
            self.basemap_enabled = false;
        }

        let mut created_layer_id: Option<String> = None;
        let mut created_preview_rows = 0usize;

        // If DB was NOT truncated and full_qr has more rows than the sampled preview layer
        // (e.g. spatial_preview.rs sampled 10k polygons out of 15k rows), build from full_qr directly!
        let use_full_qr_directly = !db_truncated
            && full_qr.is_some_and(|qr| {
                !geom_col.trim().is_empty()
                    && qr.rows.len() > layer.map(|l| l.geometries.len()).unwrap_or(0)
            });

        if use_full_qr_directly {
            if let Some(qr) = full_qr {
                let kind_style = match renderer {
                    "分类渲染" => StyleKind::Categorized,
                    "分级渲染" => StyleKind::Graduated,
                    _ => StyleKind::Single,
                };
                let layer_name = format!("SQL 结果 ({geom_col})");
                let layer_id = Uuid::new_v4().to_string();
                let mut features: Vec<Value> = Vec::new();
                let mut preview_geoms = Vec::new();
                let mut preview_props = Vec::new();
                let stride = (qr.rows.len() / 2_000).max(1);
                let mut staged_opt: Option<StagedSqlGeoJsonl> = None;

                if qr.rows.len() > map_export::spec::RUST_INLINE_MAX_FEATURES {
                    if let Ok(staged) = stage_sql_query_result_to_geojsonl(qr, geom_col) {
                        staged_opt = Some(staged);
                    }
                }
                if staged_opt.is_none() {
                    for (idx, row) in qr.rows.iter().enumerate() {
                        let Some(cell) = row.get(geom_col) else { continue };
                        let Some(geom) = parse_geometry_to_geojson(cell) else { continue };
                        let mut props = Map::new();
                        for (k, v) in row {
                            if k != geom_col {
                                props.insert(k.clone(), v.clone());
                            }
                        }
                        if idx % stride == 0 && preview_geoms.len() < 2_000 {
                            preview_geoms.push(geom.clone());
                            preview_props.push(props.clone());
                        }
                        features.push(serde_json::json!({
                            "type": "Feature",
                            "geometry": geom,
                            "properties": props,
                        }));
                    }
                }

                let (source, staged_path, preview_bbox, p_geoms, p_props) = if let Some(staged) = staged_opt {
                    let s = staged.path.display().to_string();
                    self.staged_temp_files.push(staged.path.clone());
                    (
                        PrintLayerSource::GeojsonFile {
                            path: s,
                            source_crs: Some("EPSG:4326".into()),
                        },
                        Some(staged.path),
                        staged.bbox_4326,
                        staged.preview_geometries,
                        staged.preview_properties,
                    )
                } else {
                    let fc = serde_json::json!({
                        "type": "FeatureCollection",
                        "features": features,
                    });
                    let approx_bytes = serde_json::to_vec(&fc).map(|v| v.len()).unwrap_or(usize::MAX);
                    if features.len() <= map_export::spec::RUST_INLINE_MAX_FEATURES
                        && approx_bytes <= map_export::spec::RUST_INLINE_MAX_BYTES
                    {
                        let bb = bbox_of_geometries(&preview_geoms).or_else(|| {
                            let geoms: Vec<Value> = features.iter().filter_map(|f| f.get("geometry").cloned()).collect();
                            bbox_of_geometries(&geoms)
                        });
                        (
                            PrintLayerSource::InlineGeojson {
                                feature_collection: fc,
                                source_crs: Some("EPSG:4326".into()),
                            },
                            None,
                            bb,
                            preview_geoms,
                            preview_props,
                        )
                    } else if let Ok(p) = stage_geojson_features_temp(&features) {
                        let s = p.display().to_string();
                        self.staged_temp_files.push(p.clone());
                        let bb = bbox_of_geometries(&preview_geoms);
                        (
                            PrintLayerSource::GeojsonFile {
                                path: s,
                                source_crs: Some("EPSG:4326".into()),
                            },
                            Some(p),
                            bb,
                            preview_geoms,
                            preview_props,
                        )
                    } else {
                        let bb = bbox_of_geometries(&preview_geoms);
                        (
                            PrintLayerSource::InlineGeojson {
                                feature_collection: fc,
                                source_crs: Some("EPSG:4326".into()),
                            },
                            None,
                            bb,
                            preview_geoms,
                            preview_props,
                        )
                    }
                };

                let kind = infer_geom_kind(&p_geoms);
                let default_sym = default_symbol_for_kind(kind, layer.map(|l| l.color));
                let mut entry = UiLayerEntry {
                    spec: PrintLayerSpec {
                        id: layer_id.clone(),
                        name: layer_name,
                        visible: true,
                        opacity: 1.0,
                        source,
                        style: PrintStyleSpec {
                            kind: kind_style,
                            field: if theme_col.trim().is_empty() { None } else { Some(theme_col.to_string()) },
                            classification_method: Some(GraduatedMethod::EqualInterval),
                            default_symbol: default_sym,
                            rules: Vec::new(),
                        },
                        label: PrintLabelSpec::default(),
                    },
                    inspected_fields: infer_fields_from_props(&p_props, kind),
                    preview_geometries: p_geoms,
                    preview_properties: p_props,
                    preview_bbox,
                    geom_kind: kind,
                    graduated_class_count: 5,
                    graduated_method: GraduatedMethod::EqualInterval,
                    graduated_ramp_idx: 0,
                    dash_text: String::new(),
                    staged_temp_file: staged_path,
                    rule_gen_notice: None,
                };
                if entry.spec.style.kind != StyleKind::Single {
                    if let Some(f) = entry.spec.style.field.clone() {
                        let _ = auto_generate_rules_for_entry(&mut entry, &f, self.gdal_bin.as_deref());
                    }
                }
                created_layer_id = Some(layer_id);
                created_preview_rows = qr.rows.len();
                self.ui_layers.push(entry);
                self.selected_layer_idx = Some(0);
            }
        } else if let Some(ml) = layer {
            if !ml.geometries.is_empty() {
                let mut features: Vec<Value> = Vec::with_capacity(ml.geometries.len());
                for (i, g) in ml.geometries.iter().enumerate() {
                    let props = ml
                        .properties
                        .get(i)
                        .map(|m| Value::Object(m.clone()))
                        .unwrap_or_else(|| serde_json::json!({}));
                    features.push(serde_json::json!({
                        "type": "Feature",
                        "geometry": g,
                        "properties": props,
                    }));
                }
                let kind = infer_geom_kind(&ml.geometries);
                let default_sym = default_symbol_for_kind(kind, Some(ml.color));
                let style_kind = match renderer {
                    "分类渲染" => StyleKind::Categorized,
                    "分级渲染" => StyleKind::Graduated,
                    _ => StyleKind::Single,
                };
                let fc = serde_json::json!({
                    "type": "FeatureCollection",
                    "features": features,
                });
                let approx_bytes = serde_json::to_vec(&fc).map(|v| v.len()).unwrap_or(usize::MAX);
                let (source, staged_path) = if features.len()
                    <= map_export::spec::RUST_INLINE_MAX_FEATURES
                    && approx_bytes <= map_export::spec::RUST_INLINE_MAX_BYTES
                {
                    (
                        PrintLayerSource::InlineGeojson {
                            feature_collection: fc,
                            source_crs: Some("EPSG:4326".into()),
                        },
                        None,
                    )
                } else {
                    match stage_geojson_features_temp(&features) {
                        Ok(p) => {
                            let s = p.display().to_string();
                            self.staged_temp_files.push(p.clone());
                            (
                                PrintLayerSource::GeojsonFile {
                                    path: s,
                                    source_crs: Some("EPSG:4326".into()),
                                },
                                Some(p),
                            )
                        }
                        Err(_) => (
                            PrintLayerSource::InlineGeojson {
                                feature_collection: fc,
                                source_crs: Some("EPSG:4326".into()),
                            },
                            None,
                        ),
                    }
                };
                let layer_name = if geom_col.trim().is_empty() {
                    ml.name.clone()
                } else {
                    format!("SQL 结果 ({geom_col})")
                };
                let layer_id = Uuid::new_v4().to_string();
                let mut entry = UiLayerEntry {
                    spec: PrintLayerSpec {
                        id: layer_id.clone(),
                        name: layer_name,
                        visible: true,
                        opacity: 1.0,
                        source,
                        style: PrintStyleSpec {
                            kind: style_kind,
                            field: if theme_col.trim().is_empty() {
                                None
                            } else {
                                Some(theme_col.to_string())
                            },
                            classification_method: Some(GraduatedMethod::EqualInterval),
                            default_symbol: default_sym,
                            rules: Vec::new(),
                        },
                        label: PrintLabelSpec::default(),
                    },
                    preview_geometries: ml.geometries.clone(),
                    preview_properties: ml.properties.clone(),
                    preview_bbox: bbox_of_geometries(&ml.geometries),
                    inspected_fields: infer_fields_from_props(&ml.properties, kind),
                    geom_kind: kind,
                    graduated_class_count: 5,
                    graduated_method: GraduatedMethod::EqualInterval,
                    graduated_ramp_idx: 0,
                    dash_text: String::new(),
                    staged_temp_file: staged_path,
                    rule_gen_notice: None,
                };
                if entry.spec.style.kind != StyleKind::Single {
                    if let Some(f) = entry.spec.style.field.clone() {
                        let _ = auto_generate_rules_for_entry(&mut entry, &f, self.gdal_bin.as_deref());
                    }
                }
                created_layer_id = Some(layer_id);
                created_preview_rows = ml.geometries.len();
                self.ui_layers.push(entry);
                self.selected_layer_idx = Some(0);
            }
        }

        if db_truncated {
            if let (Some(prof), Some(sql), Some(lid)) = (profile, executed_sql, created_layer_id) {
                let up = sql.trim_start().to_ascii_uppercase();
                let is_read = up.starts_with("SELECT")
                    || up.starts_with("WITH")
                    || up.starts_with("SHOW")
                    || up.starts_with("PRAGMA");
                if is_read && !geom_col.trim().is_empty() {
                    self.sql_context = Some(SqlSourceContext {
                        profile: prof,
                        sql,
                        geom_col: geom_col.to_string(),
                        target_layer_id: lid,
                        is_truncated: true,
                        preview_rows: created_preview_rows,
                        total_rows,
                        prompt_dismissed: false,
                    });
                }
            }
        }

        if let Some(bb) = viewport_bbox_4326.or_else(|| self.union_visible_layers_bbox()) {
            self.set_bbox_4326(bb, 0.05);
        }
        self.refresh_estimate_now();
        self.fit_viewport_to_current_extent();
    }

    #[allow(clippy::too_many_arguments)]
    pub fn open_from_gis_exchange(
        &mut self,
        file_path: &str,
        layer_name: Option<&str>,
        source_crs: Option<&str>,
        encoding: Option<&str>,
        preview_layers: &[MapLayer],
        basemaps: &[BasemapConfig],
        active_basemap_name: &str,
    ) {
        self.initialized = true;
        self.cleanup_unused_staged_files();
        self.ui_layers.clear();
        self.selected_layer_idx = None;
        self.sql_truncation_notice = None;
        self.sql_context = None;
        self.sql_export_running = false;
        self.sql_export_rx = None;
        self.sql_export_status = None;

        if let Some(bm) = basemaps.iter().find(|b| b.name == active_basemap_name && b.enabled) {
            self.import_basemap_config(bm);
        } else if active_basemap_name == "无底图" {
            self.basemap_enabled = false;
        }

        let trimmed_path = file_path.trim();
        if !trimmed_path.is_empty() {
            let display_name = layer_name
                .filter(|s| !s.trim().is_empty())
                .map(|s| s.to_string())
                .or_else(|| {
                    Path::new(trimmed_path)
                        .file_stem()
                        .map(|s| s.to_string_lossy().to_string())
                })
                .unwrap_or_else(|| "矢量图层".into());
            let preview_ml = preview_layers.first();
            let preview_geoms = preview_ml
                .map(|l| l.geometries.clone())
                .unwrap_or_default();
            let preview_props = preview_ml
                .map(|l| l.properties.clone())
                .unwrap_or_default();
            let kind = infer_geom_kind(&preview_geoms);
            let default_sym = default_symbol_for_kind(kind, preview_ml.map(|l| l.color));
            let spec = PrintLayerSpec {
                id: Uuid::new_v4().to_string(),
                name: display_name,
                visible: true,
                opacity: 1.0,
                source: PrintLayerSource::LocalFile {
                    path: trimmed_path.to_string(),
                    layer_name: layer_name
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string),
                    source_crs: source_crs
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string),
                    encoding: encoding
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string),
                    open_options: Vec::new(),
                },
                style: PrintStyleSpec {
                    kind: StyleKind::Single,
                    field: None,
                    classification_method: None,
                    default_symbol: default_sym,
                    rules: Vec::new(),
                },
                label: PrintLabelSpec::default(),
            };
            let mut entry = UiLayerEntry {
                spec,
                preview_bbox: bbox_of_geometries(&preview_geoms),
                inspected_fields: infer_fields_from_props(&preview_props, kind),
                preview_geometries: preview_geoms,
                preview_properties: preview_props,
                geom_kind: kind,
                graduated_class_count: 5,
                graduated_method: GraduatedMethod::EqualInterval,
                graduated_ramp_idx: 0,
                dash_text: String::new(),
                staged_temp_file: None,
                rule_gen_notice: None,
            };
            if entry.preview_bbox.is_none() {
                entry.preview_bbox = compute_source_bbox_4326(
                    &entry.spec.source,
                    self.gdal_bin.as_deref(),
                    &self.gdal_env,
                );
            }
            if let Ok(fields) = inspect_layer_fields(&entry.spec.source, self.gdal_bin.as_deref()) {
                if !fields.is_empty() {
                    entry.inspected_fields = fields;
                }
            }
            self.ui_layers.push(entry);
            self.selected_layer_idx = Some(0);
            if let Some(bb) = self.union_visible_layers_bbox() {
                self.set_bbox_4326(bb, 0.05);
            }
        }
        self.refresh_estimate_now();
        self.fit_viewport_to_current_extent();
    }

    pub fn import_basemap_config(&mut self, cfg: &BasemapConfig) {
        self.basemap_enabled = true;
        self.basemap_import_selected = cfg.name.clone();
        self.basemap_url = cfg.url_template.clone();
        self.basemap_subdomains = cfg.subdomains.clone();
        self.basemap_headers.clear(); // BasemapConfig has no headers field -> default {}
        self.basemap_opacity = cfg.opacity.clamp(0.0, 1.0);
        self.basemap_min_zoom_str = cfg.min_zoom.to_string();
        self.basemap_max_zoom_str = cfg.max_zoom.to_string();
        self.basemap_import_notice = if !cfg.crs.eq_ignore_ascii_case("EPSG:3857")
            && !cfg.crs.trim().is_empty()
        {
            Some(format!(
                "已导入底图「{}」（坐标系标记为 {}）：后台出图将按标准 Web Mercator XYZ 拼接，请注意核对与 WGS84 图层的对齐情况。",
                cfg.name, cfg.crs
            ))
        } else {
            None
        };
    }

    pub fn cleanup_unused_staged_files(&mut self) {
        if self.job_running {
            return;
        }
        let still_referenced: BTreeSet<PathBuf> = self
            .ui_layers
            .iter()
            .filter_map(|l| l.staged_temp_file.clone())
            .collect();
        self.staged_temp_files.retain(|p| {
            if still_referenced.contains(p) {
                true
            } else {
                let _ = std::fs::remove_file(p);
                false
            }
        });
    }

    pub fn cleanup_all_staged_on_close(&mut self) {
        if self.job_running {
            return;
        }
        for p in self.staged_temp_files.drain(..) {
            let _ = std::fs::remove_file(p);
        }
    }

    fn parse_bbox(&self) -> [f64; 4] {
        let min_x = self.min_x_str.trim().parse::<f64>().unwrap_or(116.20);
        let min_y = self.min_y_str.trim().parse::<f64>().unwrap_or(39.80);
        let max_x = self.max_x_str.trim().parse::<f64>().unwrap_or(116.60);
        let max_y = self.max_y_str.trim().parse::<f64>().unwrap_or(40.05);
        [min_x, min_y, max_x, max_y]
    }

    fn parse_bbox_4326(&self) -> [f64; 4] {
        let [x0, y0, x1, y1] = self.parse_bbox();
        match self.extent_crs {
            ExtentCrs::Epsg4326 => [x0, y0, x1, y1],
            ExtentCrs::Epsg3857 => {
                let sw = mercator_to_lon_lat(x0, y0);
                let ne = mercator_to_lon_lat(x1, y1);
                [sw[0], sw[1], ne[0], ne[1]]
            }
        }
    }

    fn set_bbox_4326(&mut self, bbox: [f64; 4], pad_ratio: f64) {
        let dx = (bbox[2] - bbox[0]).abs().max(1e-5);
        let dy = (bbox[3] - bbox[1]).abs().max(1e-5);
        let pad_x = dx * pad_ratio;
        let pad_y = dy * pad_ratio;
        let min_lon = (bbox[0] - pad_x).clamp(-180.0, 180.0);
        let min_lat = (bbox[1] - pad_y).clamp(-89.9, 89.9);
        let max_lon = (bbox[2] + pad_x).clamp(-180.0, 180.0);
        let max_lat = (bbox[3] + pad_y).clamp(-89.9, 89.9);

        match self.extent_crs {
            ExtentCrs::Epsg4326 => {
                self.min_x_str = format!("{min_lon:.6}");
                self.min_y_str = format!("{min_lat:.6}");
                self.max_x_str = format!("{max_lon:.6}");
                self.max_y_str = format!("{max_lat:.6}");
            }
            ExtentCrs::Epsg3857 => {
                let sw = lon_lat_to_mercator(min_lon, min_lat);
                let ne = lon_lat_to_mercator(max_lon, max_lat);
                self.min_x_str = format!("{:.2}", sw[0]);
                self.min_y_str = format!("{:.2}", sw[1]);
                self.max_x_str = format!("{:.2}", ne[0]);
                self.max_y_str = format!("{:.2}", ne[1]);
            }
        }
        self.center_lon_str = format!("{:.6}", 0.5 * (min_lon + max_lon));
        self.center_lat_str = format!("{:.6}", 0.5 * (min_lat + max_lat));
    }

    fn set_bbox_from_merc(&mut self, bbox_3857: [f64; 4]) {
        match self.extent_crs {
            ExtentCrs::Epsg3857 => {
                self.min_x_str = format!("{:.2}", bbox_3857[0]);
                self.min_y_str = format!("{:.2}", bbox_3857[1]);
                self.max_x_str = format!("{:.2}", bbox_3857[2]);
                self.max_y_str = format!("{:.2}", bbox_3857[3]);
            }
            ExtentCrs::Epsg4326 => {
                let sw = mercator_to_lon_lat(bbox_3857[0], bbox_3857[1]);
                let ne = mercator_to_lon_lat(bbox_3857[2], bbox_3857[3]);
                self.min_x_str = format!("{:.6}", sw[0]);
                self.min_y_str = format!("{:.6}", sw[1]);
                self.max_x_str = format!("{:.6}", ne[0]);
                self.max_y_str = format!("{:.6}", ne[1]);
            }
        }
        let sw = mercator_to_lon_lat(bbox_3857[0], bbox_3857[1]);
        let ne = mercator_to_lon_lat(bbox_3857[2], bbox_3857[3]);
        self.center_lon_str = format!("{:.6}", 0.5 * (sw[0] + ne[0]));
        self.center_lat_str = format!("{:.6}", 0.5 * (sw[1] + ne[1]));
    }

    fn sync_center_scale_from_bbox(&mut self) {
        let [w, s, e, n] = self.parse_bbox_4326();
        let clon = 0.5 * (w + e);
        let clat = 0.5 * (s + n);
        let sw = lon_lat_to_mercator(w, s);
        let ne = lon_lat_to_mercator(e, n);
        let w_mm = self.width_mm_str.trim().parse::<f64>().unwrap_or(1000.0);
        let margin_mm = self.margin_mm_str.trim().parse::<f64>().unwrap_or(12.0);
        let map_w_m = ((w_mm - 2.0 * margin_mm).max(10.0)) / 1000.0;
        let cos_lat = clat.to_radians().cos().abs().max(0.05);
        let ground_w_m = (ne[0] - sw[0]).abs() * cos_lat;
        let scale = (ground_w_m / map_w_m).max(100.0).round();
        self.center_lon_str = format!("{clon:.6}");
        self.center_lat_str = format!("{clat:.6}");
        self.scale_denom_str = format!("{scale:.0}");
    }

    fn sync_bbox_from_center_scale(&mut self) {
        let clon = self.center_lon_str.trim().parse::<f64>().unwrap_or(116.40);
        let clat = self.center_lat_str.trim().parse::<f64>().unwrap_or(39.92);
        let scale = self.scale_denom_str.trim().parse::<f64>().unwrap_or(50_000.0).max(1.0);
        let w_mm = self.width_mm_str.trim().parse::<f64>().unwrap_or(1000.0);
        let h_mm = self.height_mm_str.trim().parse::<f64>().unwrap_or(1000.0);
        let margin_mm = self.margin_mm_str.trim().parse::<f64>().unwrap_or(12.0);
        let title_mm = if self.layout.show_title
            && (!self.title.trim().is_empty() || !self.subtitle.trim().is_empty())
        {
            map_export::spec::TITLE_RESERVE_MM
        } else {
            0.0
        };
        let map_w_m = ((w_mm - 2.0 * margin_mm).max(10.0)) / 1000.0;
        let map_h_m = ((h_mm - 2.0 * margin_mm - title_mm).max(10.0)) / 1000.0;
        let cos_lat = clat.to_radians().cos().abs().max(0.05);
        let half_mx = 0.5 * (map_w_m * scale) / cos_lat;
        let half_my = 0.5 * (map_h_m * scale) / cos_lat;
        let [cx, cy] = lon_lat_to_mercator(clon, clat);
        self.set_bbox_from_merc([cx - half_mx, cy - half_my, cx + half_mx, cy + half_my]);
    }

    fn current_target_merc_bbox(&self) -> [f64; 4] {
        match self.extent_mode {
            ExtentMode::Bbox => {
                let [w, s, e, n] = self.parse_bbox_4326();
                let sw = lon_lat_to_mercator(w.min(e), s.min(n));
                let ne = lon_lat_to_mercator(w.max(e), s.max(n));
                [sw[0], sw[1], ne[0], ne[1]]
            }
            ExtentMode::CenterScale => {
                let clon = self.center_lon_str.trim().parse::<f64>().unwrap_or(116.40);
                let clat = self.center_lat_str.trim().parse::<f64>().unwrap_or(39.92);
                let scale = self.scale_denom_str.trim().parse::<f64>().unwrap_or(50_000.0).max(1.0);
                let w_mm = self.width_mm_str.trim().parse::<f64>().unwrap_or(1000.0);
                let h_mm = self.height_mm_str.trim().parse::<f64>().unwrap_or(1000.0);
                let margin_mm = self.margin_mm_str.trim().parse::<f64>().unwrap_or(12.0);
                let map_w_m = ((w_mm - 2.0 * margin_mm).max(10.0)) / 1000.0;
                let map_h_m = ((h_mm - 2.0 * margin_mm).max(10.0)) / 1000.0;
                let cos_lat = clat.to_radians().cos().abs().max(0.05);
                let half_mx = 0.5 * (map_w_m * scale) / cos_lat;
                let half_my = 0.5 * (map_h_m * scale) / cos_lat;
                let [cx, cy] = lon_lat_to_mercator(clon, clat);
                [cx - half_mx, cy - half_my, cx + half_mx, cy + half_my]
            }
        }
    }

    fn fit_viewport_to_current_extent(&mut self) {
        let bb = self.current_target_merc_bbox();
        self.viewport.fit_merc_bbox(bb, vec2(440.0, 320.0));
    }

    fn union_visible_layers_bbox(&mut self) -> Option<[f64; 4]> {
        let mut min_x = f64::INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        let gdal_bin = self.gdal_bin.clone();
        let gdal_env = self.gdal_env.clone();
        for layer in &mut self.ui_layers {
            if !layer.spec.visible {
                continue;
            }
            if layer.preview_bbox.is_none() {
                layer.preview_bbox = compute_source_bbox_4326(
                    &layer.spec.source,
                    gdal_bin.as_deref(),
                    &gdal_env,
                );
            }
            if let Some(bb) = layer.preview_bbox {
                min_x = min_x.min(bb[0]);
                min_y = min_y.min(bb[1]);
                max_x = max_x.max(bb[2]);
                max_y = max_y.max(bb[3]);
            }
        }
        if min_x.is_finite() && min_y.is_finite() && max_x.is_finite() && max_y.is_finite() {
            Some([min_x, min_y, max_x, max_y])
        } else {
            None
        }
    }

    pub fn build_runtime_options(&self) -> ExportRuntimeOptions {
        let mut opts = ExportRuntimeOptions::new(RuntimePlatform::RustNative);
        opts.gdal_bin = self.gdal_bin.clone();
        opts.gdal_env = self.gdal_env.clone();
        opts
    }

    fn start_full_sql_export(&mut self, rt: &tokio::runtime::Runtime) {
        if self.sql_export_running {
            return;
        }
        let Some(ctx) = self.sql_context.clone() else {
            return;
        };
        let (tx, rx) = mpsc::channel();
        self.sql_export_running = true;
        self.sql_export_rx = Some(rx);
        self.sql_export_status = Some((false, "正在执行完整 SQL 查询并流式写入临时 .geojsonl…".into()));

        rt.spawn(async move {
            let res = match db_core::execute_query_full(&ctx.profile, &ctx.sql).await {
                Ok(full_qr) => {
                    let geom_col = ctx.geom_col.clone();
                    match tokio::task::spawn_blocking(move || {
                        stage_sql_query_result_to_geojsonl(&full_qr, &geom_col)
                    })
                    .await
                    {
                        Ok(r) => r,
                        Err(e) => Err(format!("写入临时 GeoJSONL 线程异常：{e}")),
                    }
                }
                Err(e) => Err(format!("读取完整 SQL 结果失败：{e}")),
            };
            let _ = tx.send(res);
        });
    }

    fn poll_full_sql_export(&mut self, ctx: &egui::Context) {
        let Some(rx) = &self.sql_export_rx else {
            return;
        };
        let Ok(res) = rx.try_recv() else {
            if self.sql_export_running {
                ctx.request_repaint_after(Duration::from_millis(120));
            }
            return;
        };
        self.sql_export_running = false;
        self.sql_export_rx = None;

        match res {
            Ok(staged) => {
                let target_id = self
                    .sql_context
                    .as_ref()
                    .map(|c| c.target_layer_id.clone())
                    .unwrap_or_default();
                let new_path = staged.path.clone();
                let new_path_str = new_path.display().to_string();
                let exported = staged.exported_rows;
                let skipped = staged.skipped_rows;
                let full_bbox = staged.bbox_4326;
                let gdal_bin = self.gdal_bin.clone();

                self.staged_temp_files.push(new_path.clone());
                if let Some(entry) = self
                    .ui_layers
                    .iter_mut()
                    .find(|l| l.spec.id == target_id)
                {
                    entry.spec.source = PrintLayerSource::GeojsonFile {
                        path: new_path_str,
                        source_crs: Some("EPSG:4326".into()),
                    };
                    entry.staged_temp_file = Some(new_path);
                    if !staged.preview_geometries.is_empty() {
                        entry.preview_geometries = staged.preview_geometries;
                        entry.preview_properties = staged.preview_properties;
                        entry.inspected_fields = infer_fields_from_props(
                            &entry.preview_properties,
                            entry.geom_kind,
                        );
                    }
                    if let Some(bb) = full_bbox {
                        entry.preview_bbox = Some(bb);
                    }
                    if entry.spec.style.kind != StyleKind::Single {
                        if let Some(f) = entry.spec.style.field.clone() {
                            let _ = auto_generate_rules_for_entry(entry, &f, gdal_bin.as_deref());
                        }
                    }
                }
                self.cleanup_unused_staged_files();
                if let Some(ref mut sc) = self.sql_context {
                    sc.is_truncated = false;
                    sc.prompt_dismissed = true;
                }
                self.sql_truncation_notice = None;
                self.sql_export_status = Some((
                    false,
                    format!(
                        "已切换为完整 SQL 结果（{} 个要素{}）",
                        format_thousands_u64(exported as u64),
                        if skipped > 0 {
                            format!("，跳过 {skipped} 个空/无效几何")
                        } else {
                            String::new()
                        }
                    ),
                ));
                if let Some(bb) = full_bbox {
                    self.set_bbox_4326(bb, 0.05);
                    if self.extent_mode == ExtentMode::CenterScale {
                        self.sync_center_scale_from_bbox();
                    }
                    self.fit_viewport_to_current_extent();
                }
                self.refresh_estimate_now();
            }
            Err(err) => {
                self.sql_export_status = Some((true, err));
            }
        }
    }

    /// Build `PrintJobSpec` v1, reversing UI layer order so `spec.layers[0]` is
    /// bottom-most and `spec.layers[n - 1]` is top-most.
    pub fn build_print_job_spec(&self) -> PrintJobSpec {
        let width_mm = self.width_mm_str.trim().parse::<f64>().unwrap_or(1000.0);
        let height_mm = self.height_mm_str.trim().parse::<f64>().unwrap_or(1000.0);
        let dpi = self.dpi_str.trim().parse::<u32>().unwrap_or(254);
        let margin_mm = self.margin_mm_str.trim().parse::<f64>().unwrap_or(12.0);

        let extent = match self.extent_mode {
            ExtentMode::Bbox => PrintExtentSpec {
                mode: ExtentMode::Bbox,
                crs: self.extent_crs,
                min_x: self.min_x_str.trim().parse::<f64>().ok(),
                min_y: self.min_y_str.trim().parse::<f64>().ok(),
                max_x: self.max_x_str.trim().parse::<f64>().ok(),
                max_y: self.max_y_str.trim().parse::<f64>().ok(),
                center_lon: None,
                center_lat: None,
                scale_denominator: None,
            },
            ExtentMode::CenterScale => PrintExtentSpec {
                mode: ExtentMode::CenterScale,
                crs: self.extent_crs,
                min_x: None,
                min_y: None,
                max_x: None,
                max_y: None,
                center_lon: self.center_lon_str.trim().parse::<f64>().ok(),
                center_lat: self.center_lat_str.trim().parse::<f64>().ok(),
                scale_denominator: self.scale_denom_str.trim().parse::<f64>().ok(),
            },
        };

        let subdomains: Vec<String> = self
            .basemap_subdomains
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        let mut headers = BTreeMap::new();
        for (k, v) in &self.basemap_headers {
            let kt = k.trim();
            if !kt.is_empty() {
                headers.insert(kt.to_string(), v.clone());
            }
        }
        let fixed_zoom = self.basemap_fixed_zoom_str.trim().parse::<u8>().ok();
        let min_zoom = self.basemap_min_zoom_str.trim().parse::<u8>().unwrap_or(0);
        let max_zoom = self.basemap_max_zoom_str.trim().parse::<u8>().unwrap_or(19);
        let cache_dir = {
            let t = self.basemap_cache_dir.trim();
            if t.is_empty() {
                None
            } else {
                Some(t.to_string())
            }
        };

        let basemap = PrintBasemapSpec {
            enabled: Some(self.basemap_enabled),
            url_template: self.basemap_url.trim().to_string(),
            subdomains,
            zoom_mode: self.basemap_zoom_mode,
            fixed_zoom,
            min_zoom,
            max_zoom,
            opacity: self.basemap_opacity.clamp(0.0, 1.0),
            headers,
            max_concurrency: self.basemap_max_concurrency.clamp(1, 16),
            timeout_sec: self.basemap_timeout_sec.clamp(3, 120),
            retries: self.basemap_retries.clamp(0, 5),
            cache_dir,
        };

        // Contract order: layers[0] = bottom-most, layers[n-1] = top-most
        let layers: Vec<PrintLayerSpec> = self
            .ui_layers
            .iter()
            .rev()
            .map(|entry| entry.spec.clone())
            .collect();

        PrintJobSpec {
            version: map_export::spec::PRINT_JOB_SPEC_VERSION,
            title: self.title.clone(),
            subtitle: self.subtitle.clone(),
            extent,
            page: PrintPageSpec {
                width_mm,
                height_mm,
                dpi,
                margin_mm,
            },
            output: PrintOutputSpec {
                path: self.output_path.trim().to_string(),
                format: self.output_format,
                jpeg_quality: self.jpeg_quality.clamp(1, 100),
                geotiff_compression: self.geotiff_compression,
                transparent_background: self.transparent_background,
                background_color: self.background_color.trim().to_string(),
            },
            basemap,
            layers,
            layout: self.layout.clone(),
        }
    }

    /// Apply a loaded `PrintJobSpec`, reversing `spec.layers` back to UI top-to-bottom order.
    pub fn apply_print_job_spec(&mut self, spec: PrintJobSpec) {
        self.initialized = true;
        self.title = spec.title;
        self.subtitle = spec.subtitle;

        self.extent_mode = spec.extent.mode;
        self.extent_crs = spec.extent.crs;
        if let Some(v) = spec.extent.min_x {
            self.min_x_str = format_coord_for_crs(v, self.extent_crs);
        }
        if let Some(v) = spec.extent.min_y {
            self.min_y_str = format_coord_for_crs(v, self.extent_crs);
        }
        if let Some(v) = spec.extent.max_x {
            self.max_x_str = format_coord_for_crs(v, self.extent_crs);
        }
        if let Some(v) = spec.extent.max_y {
            self.max_y_str = format_coord_for_crs(v, self.extent_crs);
        }
        if let Some(v) = spec.extent.center_lon {
            self.center_lon_str = format!("{v:.6}");
        }
        if let Some(v) = spec.extent.center_lat {
            self.center_lat_str = format!("{v:.6}");
        }
        if let Some(v) = spec.extent.scale_denominator {
            self.scale_denom_str = format!("{v:.0}");
        }

        self.paper_preset = PaperPreset::detect(spec.page.width_mm, spec.page.height_mm);
        self.width_mm_str = format!("{:.1}", spec.page.width_mm);
        self.height_mm_str = format!("{:.1}", spec.page.height_mm);
        self.dpi_str = spec.page.dpi.to_string();
        self.margin_mm_str = format!("{:.1}", spec.page.margin_mm);
        self.width_px_str = mm_to_px(spec.page.width_mm, spec.page.dpi).to_string();
        self.height_px_str = mm_to_px(spec.page.height_mm, spec.page.dpi).to_string();

        self.basemap_enabled = spec.basemap.is_enabled();
        self.basemap_url = spec.basemap.url_template;
        self.basemap_subdomains = spec.basemap.subdomains.join(",");
        self.basemap_headers = spec.basemap.headers.into_iter().collect();
        self.basemap_opacity = spec.basemap.opacity;
        self.basemap_zoom_mode = spec.basemap.zoom_mode;
        self.basemap_fixed_zoom_str = spec
            .basemap
            .fixed_zoom
            .map(|z| z.to_string())
            .unwrap_or_else(|| "14".into());
        self.basemap_min_zoom_str = spec.basemap.min_zoom.to_string();
        self.basemap_max_zoom_str = spec.basemap.max_zoom.to_string();
        self.basemap_max_concurrency = spec.basemap.max_concurrency;
        self.basemap_timeout_sec = spec.basemap.timeout_sec;
        self.basemap_retries = spec.basemap.retries;
        self.basemap_cache_dir = spec.basemap.cache_dir.unwrap_or_default();
        self.basemap_import_notice = None;

        self.ui_layers = spec
            .layers
            .into_iter()
            .rev()
            .map(UiLayerEntry::from_spec)
            .collect();
        self.selected_layer_idx = if self.ui_layers.is_empty() {
            None
        } else {
            Some(0)
        };

        self.layout = spec.layout;
        self.output_path = spec.output.path;
        self.output_format = spec.output.format;
        self.jpeg_quality = spec.output.jpeg_quality;
        self.geotiff_compression = spec.output.geotiff_compression;
        self.transparent_background = spec.output.transparent_background;
        self.background_color = spec.output.background_color;

        self.risk_confirmed = false;
        self.refresh_estimate_now();
        self.fit_viewport_to_current_extent();
    }

    pub fn refresh_estimate_now(&mut self) {
        let spec = self.build_print_job_spec();
        let hash = hash_spec(&spec);
        self.last_spec_hash = hash;
        self.last_spec_change_at = None;
        let opts = self.build_runtime_options();
        self.estimate = Some(estimate_print_job(&spec, &opts));
    }

    fn tick_debounced_estimate(&mut self) {
        let spec = self.build_print_job_spec();
        let hash = hash_spec(&spec);
        if hash != self.last_spec_hash {
            self.last_spec_hash = hash;
            self.last_spec_change_at = Some(Instant::now());
            self.risk_confirmed = false;
        }
        if let Some(changed_at) = self.last_spec_change_at {
            if changed_at.elapsed() >= Duration::from_millis(280) {
                self.last_spec_change_at = None;
                let opts = self.build_runtime_options();
                self.estimate = Some(estimate_print_job(&spec, &opts));
            }
        }
    }

    fn poll_job_progress(&mut self, ctx: &egui::Context) {
        let Some(rx) = &self.progress_rx else {
            return;
        };
        let mut finished = false;
        while let Ok(ev) = rx.try_recv() {
            if matches!(
                ev.status,
                PrintJobStatus::Completed | PrintJobStatus::Failed | PrintJobStatus::Cancelled
            ) {
                finished = true;
            }
            self.last_progress = Some(ev);
        }
        if finished {
            self.job_running = false;
            self.cancel_flag = None;
            self.progress_rx = None;
        } else if self.job_running {
            ctx.request_repaint_after(Duration::from_millis(120));
        }
    }

    fn start_background_export(&mut self) {
        if self.job_running {
            return;
        }
        self.refresh_estimate_now();
        if let Some(est) = &self.estimate {
            if !est.valid {
                return;
            }
        }
        let spec = self.build_print_job_spec();
        let job_id = Uuid::new_v4().to_string();
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();
        self.job_running = true;
        self.active_job_id = Some(job_id.clone());
        self.cancel_flag = Some(cancel.clone());
        self.job_started_at = Some(Instant::now());
        self.last_progress = Some(PrintJobProgressEvent {
            job_id: job_id.clone(),
            status: PrintJobStatus::Queued,
            stage: "queued".into(),
            progress: 0.0,
            tiles_done: 0,
            tiles_total: self.estimate.as_ref().map(|e| e.tiles_total).unwrap_or(0),
            failed_tiles: 0,
            bands_done: 0,
            bands_total: 0,
            message: "已提交后台出图任务…".into(),
            output_path: None,
            output_bytes: None,
            duration_ms: None,
            skipped_geometries: 0,
            warnings: Vec::new(),
            error: None,
        });
        self.progress_rx = Some(rx);

        let opts = self.build_runtime_options();
        std::thread::spawn(move || {
            let mut saw_terminal = false;
            let res = execute_print_job(&job_id, &spec, &opts, cancel, |ev| {
                if matches!(
                    ev.status,
                    PrintJobStatus::Completed | PrintJobStatus::Failed | PrintJobStatus::Cancelled
                ) {
                    saw_terminal = true;
                }
                let _ = tx.send(ev);
            });
            if !saw_terminal {
                match res {
                    Ok(ev) => {
                        let _ = tx.send(ev);
                    }
                    Err(err) => {
                        let status = if matches!(err, map_export::MapExportError::Cancelled) {
                            PrintJobStatus::Cancelled
                        } else {
                            PrintJobStatus::Failed
                        };
                        let _ = tx.send(PrintJobProgressEvent {
                            job_id,
                            status,
                            stage: "error".into(),
                            progress: 0.0,
                            tiles_done: 0,
                            tiles_total: 0,
                            failed_tiles: 0,
                            bands_done: 0,
                            bands_total: 0,
                            message: err.to_string(),
                            output_path: None,
                            output_bytes: None,
                            duration_ms: None,
                            skipped_geometries: 0,
                            warnings: Vec::new(),
                            error: Some(err.to_string()),
                        });
                    }
                }
            }
        });
    }

    fn poll_gpu_layer_loads(&mut self, ctx: &egui::Context) {
        let mut updated = false;
        while let Ok(msg) = self.gpu_load_rx.try_recv() {
            if let Some(entry) = self.gpu_layer_cache.get_mut(&msg.layer_id) {
                if entry.fingerprint == msg.fingerprint {
                    entry.loading = false;
                    entry.feature_count = msg.feature_count;
                    if let Some(data) = msg.data {
                        entry.data = data;
                    }
                    updated = true;
                }
            }
        }
        if updated {
            ctx.request_repaint();
        }
    }

    fn ensure_gpu_layer_loads(&mut self) {
        // Evict cache entries for removed layers
        let active_ids: BTreeSet<String> =
            self.ui_layers.iter().map(|l| l.spec.id.clone()).collect();
        self.gpu_layer_cache.retain(|k, _| active_ids.contains(k));

        for entry in &self.ui_layers {
            if !entry.spec.visible {
                continue;
            }
            let fp = layer_gpu_fingerprint(&entry.spec);
            let needs_load = match self.gpu_layer_cache.get(&entry.spec.id) {
                Some(c) => c.fingerprint != fp,
                None => true,
            };
            if !needs_load {
                continue;
            }
            let layer_id = entry.spec.id.clone();
            let style = entry.spec.style.clone();
            let opacity = entry.spec.opacity;
            let source = entry.spec.source.clone();
            let fallback_bbox = entry.preview_bbox;
            let gdal_bin = self.gdal_bin.clone();
            let gdal_env = self.gdal_env.clone();
            let fallback_geoms = entry.preview_geometries.clone();
            let fallback_props = entry.preview_properties.clone();
            let tx = self.gpu_load_tx.clone();

            self.gpu_layer_cache.insert(
                layer_id.clone(),
                GpuLayerCacheEntry {
                    fingerprint: fp,
                    data: Arc::new(GpuLayerData::default()),
                    feature_count: 0,
                    loading: true,
                },
            );

            std::thread::spawn(move || {
                let (data, count) = build_print_gpu_layer_data(
                    fp,
                    &source,
                    &style,
                    opacity,
                    fallback_bbox,
                    gdal_bin.as_deref(),
                    &gdal_env,
                    &fallback_geoms,
                    &fallback_props,
                );
                let _ = tx.send(GpuLayerLoadMsg {
                    layer_id,
                    fingerprint: fp,
                    feature_count: count,
                    data: Some(Arc::new(data)),
                });
            });
        }
    }

    pub fn cancel_export(&mut self) {
        if let Some(flag) = &self.cancel_flag {
            flag.store(true, Ordering::Relaxed);
        }
    }

    // -----------------------------------------------------------------------
    // Modal UI entry
    // -----------------------------------------------------------------------

    pub fn show_modal(
        &mut self,
        ctx: &egui::Context,
        basemaps: &[BasemapConfig],
        rt: &tokio::runtime::Runtime,
        dark: bool,
    ) -> PrintLayoutModalAction {
        self.tile_cache.poll_uploads(ctx);
        self.poll_gpu_layer_loads(ctx);
        self.ensure_gpu_layer_loads();
        self.tick_debounced_estimate();
        self.poll_job_progress(ctx);
        self.poll_full_sql_export(ctx);

        let pal = AntPalette::for_theme(dark);
        let screen = ctx.screen_rect();
        let modal_w = (screen.width() - 48.0).clamp(880.0, 1340.0);
        let modal_h = (screen.height() - 56.0).clamp(560.0, 860.0);
        let backdrop = if dark {
            Color32::from_rgba_unmultiplied(0, 0, 0, 132)
        } else {
            Color32::from_rgba_unmultiplied(0, 0, 0, 76)
        };

        let mut action = PrintLayoutModalAction::None;
        let mut close_clicked = false;

        let modal_area = egui::Modal::default_area(egui::Id::new("map_print_layout_modal"))
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO);
        let modal_resp = egui::Modal::new(egui::Id::new("map_print_layout_modal"))
            .area(modal_area)
            .backdrop_color(backdrop)
            .frame(antd_modal_frame(dark))
            .show(ctx, |ui| {
                ui.set_width(modal_w);
                ui.spacing_mut().item_spacing.y = 0.0;
                apply_antd_scope_visuals(ui, dark);

                if antd_modal_header(
                    ui,
                    modal_w,
                    Some(Icon::MapPin),
                    "高清地图配图与后台出图",
                    Some("所见即配图 · 共享条带流式渲染引擎（支持 10,000 × 10,000 及超大幅面输出）"),
                    dark,
                ) {
                    close_clicked = true;
                }

                let body_h = (modal_h - 118.0).max(380.0);
                let inner_w = (modal_w - 32.0).max(820.0);
                let left_w = if self.maximize_preview {
                    0.0
                } else {
                    (inner_w * 0.50).clamp(410.0, 620.0)
                };
                let right_w = if self.maximize_preview {
                    inner_w
                } else {
                    (inner_w - left_w - 14.0).max(360.0)
                };

                egui::Frame::new()
                    .fill(pal.surface)
                    .inner_margin(Margin::symmetric(16, 12))
                    .show(ui, |ui| {
                        ui.set_width(inner_w);
                        ui.set_min_height(body_h);
                        ui.set_max_height(body_h);

                        ui.horizontal_top(|ui| {
                            if !self.maximize_preview {
                                ui.spacing_mut().item_spacing.x = 14.0;
                                // ---- LEFT COLUMN: Scrollable Config Tabs ----
                                ui.allocate_ui_with_layout(
                                    vec2(left_w, body_h),
                                    egui::Layout::top_down(egui::Align::Min),
                                    |ui| {
                                        self.render_left_tabs(ui, left_w, body_h, basemaps, dark, &mut action);
                                    },
                                );

                                // Vertical divider
                                let (div_rect, _) = ui.allocate_exact_size(vec2(1.0, body_h), Sense::hover());
                                ui.painter().line_segment(
                                    [div_rect.center_top(), div_rect.center_bottom()],
                                    Stroke::new(1.0_f32, pal.border),
                                );
                            }

                            // ---- RIGHT COLUMN: Template bar + Framing Canvas + Estimate + Progress ----
                            ui.allocate_ui_with_layout(
                                vec2(right_w, body_h),
                                egui::Layout::top_down(egui::Align::Min),
                                |ui| {
                                    self.render_right_pane(ui, right_w, body_h, rt, dark, &mut action);
                                },
                            );
                        });
                    });

                // Footer
                antd_modal_footer(ui, modal_w, dark, |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let can_start = self.can_start_export();
                    if self.job_running {
                        if antd_button(ui, "取消出图", Some(Icon::X), BtnKind::Danger, dark).clicked()
                        {
                            self.cancel_export();
                        }
                    } else if ui
                        .add_enabled_ui(can_start, |ui| {
                            antd_button(ui, "开始后台出图", Some(Icon::Play), BtnKind::Primary, dark)
                        })
                        .inner
                        .clicked()
                    {
                        self.start_background_export();
                    }
                    if antd_button(ui, "刷新预估", Some(Icon::Refresh), BtnKind::Default, dark)
                        .clicked()
                    {
                        self.refresh_estimate_now();
                    }
                    if antd_button(ui, "关闭", None, BtnKind::Default, dark).clicked() {
                        close_clicked = true;
                    }
                });
            });

        if close_clicked || modal_resp.should_close() {
            if !self.job_running {
                self.cleanup_all_staged_on_close();
            }
            return PrintLayoutModalAction::Closed;
        }
        action
    }

    fn can_start_export(&self) -> bool {
        if self.job_running {
            return false;
        }
        let Some(est) = &self.estimate else {
            return false;
        };
        if !est.valid {
            return false;
        }
        let has_warnings = est
            .issues
            .iter()
            .any(|i| i.severity == PrintIssueSeverity::Warning);
        !has_warnings || self.risk_confirmed
    }

    // -----------------------------------------------------------------------
    // Left Column: Tabs
    // -----------------------------------------------------------------------

    fn render_left_tabs(
        &mut self,
        ui: &mut Ui,
        width: f32,
        height: f32,
        basemaps: &[BasemapConfig],
        dark: bool,
        action: &mut PrintLayoutModalAction,
    ) {
        antd_underline_tabs(
            ui,
            &["1. 范围与纸张", "2. 底图与图层", "3. 整饰与输出"],
            &mut self.active_tab,
            dark,
        );
        ui.add_space(8.0);
        let scroll_h = (height - 42.0).max(200.0);
        ScrollArea::vertical()
            .id_salt("map_print_left_scroll")
            .max_height(scroll_h)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_width((width - 12.0).max(240.0));
                ui.spacing_mut().item_spacing.y = 8.0;
                match self.active_tab {
                    0 => self.render_tab_extent_and_page(ui, (width - 16.0).max(240.0), dark),
                    1 => self.render_tab_basemap_and_layers(
                        ui,
                        (width - 16.0).max(240.0),
                        basemaps,
                        dark,
                        action,
                    ),
                    _ => self.render_tab_layout_and_output(ui, (width - 16.0).max(240.0), dark),
                }
            });
    }

    fn render_tab_extent_and_page(&mut self, ui: &mut Ui, w: f32, dark: bool) {
        let pal = AntPalette::for_theme(dark);

        // ---- Card A: 出图范围 ----
        section_card(ui, w, "出图范围 (Extent)", dark, |ui, cw| {
            let half = ((cw - 10.0) * 0.5).max(120.0);
            ui.horizontal(|ui| {
                antd_field_label(ui, "范围模式", false, dark);
                ui.add_space(8.0);
                let mut mode = self.extent_mode;
                if antd_button(
                    ui,
                    "经纬度 / 投影 BBox",
                    None,
                    if mode == ExtentMode::Bbox {
                        BtnKind::Primary
                    } else {
                        BtnKind::Default
                    },
                    dark,
                )
                .clicked()
                {
                    mode = ExtentMode::Bbox;
                }
                if antd_button(
                    ui,
                    "中心点 + 比例尺",
                    None,
                    if mode == ExtentMode::CenterScale {
                        BtnKind::Primary
                    } else {
                        BtnKind::Default
                    },
                    dark,
                )
                .clicked()
                {
                    mode = ExtentMode::CenterScale;
                }
                if mode != self.extent_mode {
                    match mode {
                        ExtentMode::CenterScale => self.sync_center_scale_from_bbox(),
                        ExtentMode::Bbox => self.sync_bbox_from_center_scale(),
                    }
                    self.extent_mode = mode;
                }
            });

            ui.add_space(6.0);
            if self.extent_mode == ExtentMode::Bbox {
                ui.horizontal(|ui| {
                    antd_field_label(ui, "范围坐标系", false, dark);
                    ui.add_space(6.0);
                    let crs_label = match self.extent_crs {
                        ExtentCrs::Epsg4326 => "EPSG:4326 (经纬度)",
                        ExtentCrs::Epsg3857 => "EPSG:3857 (Web Mercator 米)",
                    };
                    let prev_crs = self.extent_crs;
                    antd_select(ui, "mp_extent_crs", crs_label, 210.0, dark, |ui| {
                        ui.selectable_value(
                            &mut self.extent_crs,
                            ExtentCrs::Epsg4326,
                            "EPSG:4326 (经纬度)",
                        );
                        ui.selectable_value(
                            &mut self.extent_crs,
                            ExtentCrs::Epsg3857,
                            "EPSG:3857 (Web Mercator 米)",
                        );
                    });
                    if self.extent_crs != prev_crs {
                        let [x0, y0, x1, y1] = self.parse_bbox();
                        if prev_crs == ExtentCrs::Epsg4326 && self.extent_crs == ExtentCrs::Epsg3857
                        {
                            let sw = lon_lat_to_mercator(x0, y0);
                            let ne = lon_lat_to_mercator(x1, y1);
                            self.min_x_str = format!("{:.2}", sw[0]);
                            self.min_y_str = format!("{:.2}", sw[1]);
                            self.max_x_str = format!("{:.2}", ne[0]);
                            self.max_y_str = format!("{:.2}", ne[1]);
                        } else if prev_crs == ExtentCrs::Epsg3857
                            && self.extent_crs == ExtentCrs::Epsg4326
                        {
                            let sw = mercator_to_lon_lat(x0, y0);
                            let ne = mercator_to_lon_lat(x1, y1);
                            self.min_x_str = format!("{:.6}", sw[0]);
                            self.min_y_str = format!("{:.6}", sw[1]);
                            self.max_x_str = format!("{:.6}", ne[0]);
                            self.max_y_str = format!("{:.6}", ne[1]);
                        }
                    }
                });

                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        antd_field_label(ui, "minX (西经 / Xmin)", true, dark);
                        antd_input(ui, &mut self.min_x_str, "116.200000", half, false, dark);
                    });
                    ui.add_space(10.0);
                    ui.vertical(|ui| {
                        antd_field_label(ui, "maxX (东经 / Xmax)", true, dark);
                        antd_input(ui, &mut self.max_x_str, "116.600000", half, false, dark);
                    });
                });
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        antd_field_label(ui, "minY (南纬 / Ymin)", true, dark);
                        antd_input(ui, &mut self.min_y_str, "39.800000", half, false, dark);
                    });
                    ui.add_space(10.0);
                    ui.vertical(|ui| {
                        antd_field_label(ui, "maxY (北纬 / Ymax)", true, dark);
                        antd_input(ui, &mut self.max_y_str, "40.050000", half, false, dark);
                    });
                });
            } else {
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        antd_field_label(ui, "中心经度 (WGS84)", true, dark);
                        antd_input(
                            ui,
                            &mut self.center_lon_str,
                            "116.400000",
                            half,
                            false,
                            dark,
                        );
                    });
                    ui.add_space(10.0);
                    ui.vertical(|ui| {
                        antd_field_label(ui, "中心纬度 (WGS84)", true, dark);
                        antd_input(
                            ui,
                            &mut self.center_lat_str,
                            "39.925000",
                            half,
                            false,
                            dark,
                        );
                    });
                });
                ui.add_space(4.0);
                antd_field_label(ui, "比例尺分母 (1 : N)", true, dark);
                ui.horizontal(|ui| {
                    antd_input(ui, &mut self.scale_denom_str, "50000", 140.0, false, dark);
                    let current_scale_lbl = format!(
                        "1:{}",
                        self.scale_denom_str
                            .trim()
                            .parse::<u64>()
                            .map(format_thousands_u64)
                            .unwrap_or_else(|_| self.scale_denom_str.clone())
                    );
                    antd_select(ui, "mp_scale_presets", &current_scale_lbl, 140.0, dark, |ui| {
                        for (lbl, val) in SCALE_PRESETS {
                            if ui.selectable_label(false, *lbl).clicked() {
                                self.scale_denom_str = format!("{val:.0}");
                            }
                        }
                    });
                });
            }

            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let has_visible_bbox = self.union_visible_layers_bbox().is_some();
                if ui
                    .add_enabled_ui(has_visible_bbox, |ui| {
                        antd_button(
                            ui,
                            "缩放至全部图层",
                            Some(Icon::Maximize),
                            BtnKind::Default,
                            dark,
                        )
                    })
                    .inner
                    .clicked()
                {
                    if let Some(bb) = self.union_visible_layers_bbox() {
                        self.set_bbox_4326(bb, 0.05);
                        if self.extent_mode == ExtentMode::CenterScale {
                            self.sync_center_scale_from_bbox();
                        }
                        self.fit_viewport_to_current_extent();
                    }
                }
                let sel_bbox = self
                    .selected_layer_idx
                    .and_then(|idx| {
                        let gdal_bin = self.gdal_bin.clone();
                        let gdal_env = self.gdal_env.clone();
                        let entry = self.ui_layers.get_mut(idx)?;
                        if entry.preview_bbox.is_none() {
                            entry.preview_bbox = compute_source_bbox_4326(
                                &entry.spec.source,
                                gdal_bin.as_deref(),
                                &gdal_env,
                            );
                        }
                        entry.preview_bbox
                    });
                if ui
                    .add_enabled_ui(sel_bbox.is_some(), |ui| {
                        antd_button(ui, "缩放至当前图层", Some(Icon::MapPin), BtnKind::Default, dark)
                    })
                    .inner
                    .clicked()
                {
                    if let Some(bb) = sel_bbox {
                        self.set_bbox_4326(bb, 0.05);
                        if self.extent_mode == ExtentMode::CenterScale {
                            self.sync_center_scale_from_bbox();
                        }
                        self.fit_viewport_to_current_extent();
                    }
                }
                if antd_button(ui, "同步取景框到画布", Some(Icon::ScanSearch), BtnKind::Default, dark)
                    .clicked()
                {
                    self.fit_viewport_to_current_extent();
                }
            });
        });

        // ---- Card B: 纸张物理尺寸、DPI 与像素联动 ----
        section_card(ui, w, "纸张尺寸、DPI 与像素（双向联动）", dark, |ui, cw| {
            let half = ((cw - 10.0) * 0.5).max(120.0);

            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    antd_field_label(ui, "常用纸张预设", false, dark);
                    let mut chosen = self.paper_preset;
                    antd_select(
                        ui,
                        "mp_paper_preset",
                        chosen.label(),
                        (cw - 126.0).max(160.0),
                        dark,
                        |ui| {
                            for p in PaperPreset::ALL {
                                if ui.selectable_label(chosen == *p, p.label()).clicked() {
                                    chosen = *p;
                                }
                            }
                        },
                    );
                    if chosen != self.paper_preset {
                        self.paper_preset = chosen;
                        if let Some((pw, ph)) = chosen.dimensions_mm() {
                            self.width_mm_str = format!("{pw:.1}");
                            self.height_mm_str = format!("{ph:.1}");
                            self.recompute_pixels_from_mm_dpi();
                        }
                    }
                });
                ui.add_space(8.0);
                ui.vertical(|ui| {
                    ui.add_space(18.0);
                    if antd_button(ui, "横纵向互换", Some(Icon::DataSync), BtnKind::Default, dark)
                        .clicked()
                    {
                        std::mem::swap(&mut self.width_mm_str, &mut self.height_mm_str);
                        self.recompute_pixels_from_mm_dpi();
                    }
                });
            });

            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    antd_field_label(ui, "物理宽度 (mm)", true, dark);
                    if antd_input(ui, &mut self.width_mm_str, "1000.0", half, false, dark).changed()
                    {
                        self.update_preset_from_mm();
                        self.recompute_pixels_from_mm_dpi();
                    }
                });
                ui.add_space(10.0);
                ui.vertical(|ui| {
                    antd_field_label(ui, "物理高度 (mm)", true, dark);
                    if antd_input(ui, &mut self.height_mm_str, "1000.0", half, false, dark)
                        .changed()
                    {
                        self.update_preset_from_mm();
                        self.recompute_pixels_from_mm_dpi();
                    }
                });
            });

            ui.add_space(4.0);
            antd_field_label(ui, "分辨率 (DPI · 72 ~ 1200)", true, dark);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                if antd_input(ui, &mut self.dpi_str, "254", 84.0, false, dark).changed() {
                    self.recompute_pixels_from_mm_dpi();
                }
                let cur_dpi = self.dpi_str.trim().parse::<u32>().unwrap_or(0);
                for &preset_dpi in DPI_PRESETS {
                    let lbl = if preset_dpi == 254 {
                        "254 (墙图)".to_string()
                    } else {
                        preset_dpi.to_string()
                    };
                    if antd_button(
                        ui,
                        &lbl,
                        None,
                        if cur_dpi == preset_dpi {
                            BtnKind::Primary
                        } else {
                            BtnKind::Default
                        },
                        dark,
                    )
                    .clicked()
                    {
                        self.dpi_str = preset_dpi.to_string();
                        self.recompute_pixels_from_mm_dpi();
                    }
                }
            });

            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    antd_field_label(ui, "目标宽 (px)", false, dark);
                    if antd_input(ui, &mut self.width_px_str, "10000", half, false, dark).changed()
                    {
                        self.on_pixel_edited(true);
                    }
                });
                ui.add_space(10.0);
                ui.vertical(|ui| {
                    antd_field_label(ui, "目标高 (px)", false, dark);
                    if antd_input(ui, &mut self.height_px_str, "10000", half, false, dark)
                        .changed()
                    {
                        self.on_pixel_edited(false);
                    }
                });
            });

            ui.horizontal(|ui| {
                antd_checkbox(
                    ui,
                    &mut self.lock_physical_on_px_edit,
                    "改像素时锁定物理尺寸（反算 DPI；默认固定 DPI 反算 mm）",
                    dark,
                );
            });

            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    antd_field_label(ui, "页边距 marginMm", false, dark);
                    antd_input(ui, &mut self.margin_mm_str, "12.0", 110.0, false, dark);
                });
                ui.add_space(12.0);
                ui.vertical(|ui| {
                    ui.add_space(20.0);
                    ui.label(
                        RichText::new("建议 8 ~ 20 mm；2 × marginMm 须小于纸张宽高")
                            .size(11.0)
                            .color(pal.text_muted),
                    );
                });
            });
        });
    }

    fn update_preset_from_mm(&mut self) {
        if let (Ok(w), Ok(h)) = (
            self.width_mm_str.trim().parse::<f64>(),
            self.height_mm_str.trim().parse::<f64>(),
        ) {
            self.paper_preset = PaperPreset::detect(w, h);
        } else {
            self.paper_preset = PaperPreset::Custom;
        }
    }

    fn recompute_pixels_from_mm_dpi(&mut self) {
        let dpi = self.dpi_str.trim().parse::<u32>().unwrap_or(0);
        if dpi == 0 {
            return;
        }
        if let Ok(w_mm) = self.width_mm_str.trim().parse::<f64>() {
            if w_mm.is_finite() && w_mm > 0.0 {
                self.width_px_str = mm_to_px(w_mm, dpi).to_string();
            }
        }
        if let Ok(h_mm) = self.height_mm_str.trim().parse::<f64>() {
            if h_mm.is_finite() && h_mm > 0.0 {
                self.height_px_str = mm_to_px(h_mm, dpi).to_string();
            }
        }
    }

    fn on_pixel_edited(&mut self, edited_width: bool) {
        let px_val = if edited_width {
            self.width_px_str.trim().parse::<f64>().ok()
        } else {
            self.height_px_str.trim().parse::<f64>().ok()
        };
        let Some(px) = px_val.filter(|v| v.is_finite() && *v > 0.0) else {
            return;
        };

        if self.lock_physical_on_px_edit {
            let mm = if edited_width {
                self.width_mm_str.trim().parse::<f64>().ok()
            } else {
                self.height_mm_str.trim().parse::<f64>().ok()
            };
            if let Some(mm_val) = mm.filter(|v| v.is_finite() && *v > 0.0) {
                let new_dpi = px_to_dpi(px, mm_val);
                self.dpi_str = new_dpi.to_string();
                if edited_width {
                    if let Ok(h_mm) = self.height_mm_str.trim().parse::<f64>() {
                        if h_mm > 0.0 {
                            self.height_px_str = mm_to_px(h_mm, new_dpi).to_string();
                        }
                    }
                } else if let Ok(w_mm) = self.width_mm_str.trim().parse::<f64>() {
                    if w_mm > 0.0 {
                        self.width_px_str = mm_to_px(w_mm, new_dpi).to_string();
                    }
                }
            }
        } else {
            let dpi = self.dpi_str.trim().parse::<u32>().unwrap_or(254).max(1);
            let new_mm = px_to_mm_1dec(px, dpi);
            if edited_width {
                self.width_mm_str = format!("{new_mm:.1}");
            } else {
                self.height_mm_str = format!("{new_mm:.1}");
            }
            self.update_preset_from_mm();
        }
    }

    // -----------------------------------------------------------------------
    // Tab 2: 底图与图层
    // -----------------------------------------------------------------------

    fn render_tab_basemap_and_layers(
        &mut self,
        ui: &mut Ui,
        w: f32,
        basemaps: &[BasemapConfig],
        dark: bool,
        action: &mut PrintLayoutModalAction,
    ) {
        let pal = AntPalette::for_theme(dark);

        // ---- Basemap Config (reuses saved basemaps cleanly; advanced collapsed) ----
        section_card(ui, w, "底图选择（复用端内「地图配置」）", dark, |ui, cw| {
            let half = ((cw - 10.0) * 0.5).max(120.0);
            let current_bm_label = if !self.basemap_enabled {
                "无底图".to_string()
            } else if !self.basemap_import_selected.is_empty()
                && self.basemap_import_selected != "选择端内底图配置导入…"
            {
                self.basemap_import_selected.clone()
            } else if !self.basemap_url.trim().is_empty() {
                "自定义 XYZ 底图".to_string()
            } else {
                "无底图".to_string()
            };

            let mut disable_bm = false;
            let mut picked: Option<BasemapConfig> = None;
            let mut choose_custom = false;
            ui.horizontal(|ui| {
                ui.label(RichText::new("当前底图").size(12.0).color(pal.text_muted));
                antd_select(
                    ui,
                    "mp_basemap_import",
                    &current_bm_label,
                    (cw - 70.0).max(160.0),
                    dark,
                    |ui| {
                        if ui.selectable_label(!self.basemap_enabled, "无底图").clicked() {
                            disable_bm = true;
                        }
                        for bm in basemaps {
                            let lbl = format!("{} ({})", bm.name, bm.crs);
                            let selected = self.basemap_enabled
                                && self.basemap_import_selected == bm.name;
                            if ui.selectable_label(selected, lbl).clicked() {
                                picked = Some(bm.clone());
                            }
                        }
                        if ui.selectable_label(false, "自定义 XYZ URL…").clicked() {
                            choose_custom = true;
                        }
                    },
                );
            });
            if disable_bm {
                self.basemap_enabled = false;
                self.basemap_import_selected = "无底图".into();
                self.basemap_import_notice = None;
            }
            if let Some(cfg) = picked {
                self.import_basemap_config(&cfg);
            }
            if choose_custom {
                self.basemap_enabled = true;
                self.basemap_import_selected = "自定义 XYZ 底图".into();
            }

            if basemaps.is_empty() && !self.basemap_enabled {
                ui.add_space(4.0);
                ui.label(
                    RichText::new("提示：可在顶部「地图配置」预先添加底图，或展开下方高级设置填写自定义 XYZ 地址。")
                        .size(11.0)
                        .color(pal.text_muted),
                );
            }

            if let Some(notice) = &self.basemap_import_notice {
                ui.add_space(4.0);
                antd_alert(ui, AlertKind::Info, notice, dark);
            }

            if self.basemap_enabled {
                ui.add_space(4.0);
                egui::CollapsingHeader::new(
                    RichText::new("高级底图设置（可选：URL / 缩放层级 / 并发缓存）")
                        .size(11.5)
                        .color(pal.text_muted),
                )
                .id_salt("mp_basemap_adv")
                .default_open(self.basemap_import_selected == "自定义 XYZ 底图")
                .show(ui, |ui| {
                antd_field_label(ui, "XYZ URL 模板（须含 {z}、{x}、{y}）", true, dark);
                antd_input(
                    ui,
                    &mut self.basemap_url,
                    "https://tile.openstreetmap.org/{z}/{x}/{y}.png",
                    cw,
                    false,
                    dark,
                );

                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        antd_field_label(ui, "子域 {s}（逗号分隔）", false, dark);
                        antd_input(ui, &mut self.basemap_subdomains, "a,b,c", half, false, dark);
                    });
                    ui.add_space(10.0);
                    ui.vertical(|ui| {
                        antd_field_label(
                            ui,
                            &format!("底图透明度 ({:.0}%)", self.basemap_opacity * 100.0),
                            false,
                            dark,
                        );
                        antd_slider_f32(ui, &mut self.basemap_opacity, 0.0..=1.0, half, dark);
                    });
                });

                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        antd_field_label(ui, "缩放层级模式", false, dark);
                        let z_lbl = match self.basemap_zoom_mode {
                            ZoomMode::Auto => "自动反算最佳层级 (auto)",
                            ZoomMode::Fixed => "锁定固定层级 (fixed)",
                        };
                        antd_select(ui, "mp_bm_zmode", z_lbl, half, dark, |ui| {
                            ui.selectable_value(
                                &mut self.basemap_zoom_mode,
                                ZoomMode::Auto,
                                "自动反算最佳层级 (auto)",
                            );
                            ui.selectable_value(
                                &mut self.basemap_zoom_mode,
                                ZoomMode::Fixed,
                                "锁定固定层级 (fixed)",
                            );
                        });
                    });
                    ui.add_space(10.0);
                    ui.vertical(|ui| {
                        if self.basemap_zoom_mode == ZoomMode::Fixed {
                            antd_field_label(ui, "锁定层级 fixedZoom (0~22)", true, dark);
                            antd_input(
                                ui,
                                &mut self.basemap_fixed_zoom_str,
                                "14",
                                half,
                                false,
                                dark,
                            );
                        } else {
                            antd_field_label(ui, "minZoom / maxZoom", false, dark);
                            ui.horizontal(|ui| {
                                antd_input(
                                    ui,
                                    &mut self.basemap_min_zoom_str,
                                    "0",
                                    (half - 10.0) * 0.5,
                                    false,
                                    dark,
                                );
                                antd_input(
                                    ui,
                                    &mut self.basemap_max_zoom_str,
                                    "19",
                                    (half - 10.0) * 0.5,
                                    false,
                                    dark,
                                );
                            });
                        }
                    });
                });

                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        antd_field_label(ui, "并发数 (1~16)", false, dark);
                        ui.add(egui::DragValue::new(&mut self.basemap_max_concurrency).range(1..=16));
                    });
                    ui.add_space(12.0);
                    ui.vertical(|ui| {
                        antd_field_label(ui, "超时 (秒)", false, dark);
                        ui.add(egui::DragValue::new(&mut self.basemap_timeout_sec).range(3..=120));
                    });
                    ui.add_space(12.0);
                    ui.vertical(|ui| {
                        antd_field_label(ui, "重试次数", false, dark);
                        ui.add(egui::DragValue::new(&mut self.basemap_retries).range(0..=5));
                    });
                });

                ui.add_space(4.0);
                antd_field_label(ui, "瓦片磁盘缓存目录（留空使用应用默认缓存目录）", false, dark);
                ui.horizontal(|ui| {
                    antd_input(
                        ui,
                        &mut self.basemap_cache_dir,
                        "默认本地缓存目录",
                        (cw - 92.0).max(120.0),
                        false,
                        dark,
                    );
                    if antd_button(ui, "选择目录", Some(Icon::FolderOpen), BtnKind::Default, dark)
                        .clicked()
                    {
                        if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                            self.basemap_cache_dir = dir.display().to_string();
                        }
                    }
                });

                // Custom HTTP Headers
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    antd_field_label(ui, "自定义 HTTP Headers", false, dark);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if antd_button(ui, "添加 Header", Some(Icon::Plus), BtnKind::Default, dark)
                            .clicked()
                        {
                            self.basemap_headers.push((String::new(), String::new()));
                        }
                    });
                });
                let mut remove_hdr: Option<usize> = None;
                let hdr_w = ((cw - 44.0) * 0.5).max(80.0);
                for (hi, (hk, hv)) in self.basemap_headers.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        antd_input(ui, hk, "Header 名 (如 Referer)", hdr_w, false, dark);
                        antd_input(ui, hv, "值", hdr_w, false, dark);
                        if antd_trash_btn(ui, dark).clicked() {
                            remove_hdr = Some(hi);
                        }
                    });
                }
                if let Some(idx) = remove_hdr {
                    self.basemap_headers.remove(idx);
                }
                });
            }
        });

        // ---- Multi-layer List ----
        section_card(ui, w, "矢量图层列表（上方图层覆盖下方图层）", dark, |ui, cw| {
            ui.horizontal_wrapped(|ui| {
                if antd_button(ui, "添加本地矢量文件", Some(Icon::Plus), BtnKind::Primary, dark)
                    .clicked()
                {
                    if let Some(files) = rfd::FileDialog::new()
                        .add_filter(
                            "矢量文件",
                            &[
                                "shp", "geojson", "json", "geojsonl", "gpkg", "tab", "kml", "gml",
                                "fgb", "sqlite", "parquet",
                            ],
                        )
                        .pick_files()
                    {
                        let mut total_added = 0usize;
                        for p in files {
                            if let Ok(n) = self.add_local_vector_file(&p) {
                                total_added += n;
                            }
                        }
                        if total_added > 0 {
                            *action = PrintLayoutModalAction::Toast {
                                is_error: false,
                                message: format!("已添加 {total_added} 个矢量图层（已自动识别几何类型并定位）"),
                            };
                        }
                    }
                }
                let mut picked_sql_idx: Option<usize> = None;
                let sql_label = if self.available_sql_layers.is_empty() {
                    "从 SQL 结果添加 (暂无)"
                } else {
                    "从 SQL 结果添加…"
                };
                ui.add_enabled_ui(!self.available_sql_layers.is_empty(), |ui| {
                    antd_select(ui, "mp_add_sql_layer", sql_label, 185.0, dark, |ui| {
                        for (idx, item) in self.available_sql_layers.iter().enumerate() {
                            let lbl = format!("{} ({} 行)", item.label, item.query_result.rows.len());
                            if ui.selectable_label(false, lbl).clicked() {
                                picked_sql_idx = Some(idx);
                            }
                        }
                    });
                });
                if let Some(idx) = picked_sql_idx {
                    match self.add_sql_layer_from_available(idx) {
                        Ok(name) => {
                            *action = PrintLayoutModalAction::Toast {
                                is_error: false,
                                message: format!("已从 SQL 查询结果添加图层「{name}」"),
                            };
                        }
                        Err(e) => {
                            *action = PrintLayoutModalAction::Toast {
                                is_error: true,
                                message: e,
                            };
                        }
                    }
                }
                if antd_button(ui, "添加 .gdb 目录", Some(Icon::FolderOpen), BtnKind::Default, dark)
                    .clicked()
                {
                    if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                        match self.add_local_vector_file(&dir) {
                            Ok(n) => {
                                *action = PrintLayoutModalAction::Toast {
                                    is_error: false,
                                    message: format!("已添加 {n} 个 FileGDB 图层"),
                                };
                            }
                            Err(e) => {
                                *action = PrintLayoutModalAction::Toast {
                                    is_error: true,
                                    message: e,
                                };
                            }
                        }
                    }
                }
            });

            if self.ui_layers.is_empty() {
                antd_empty_state(
                    ui,
                    "暂无矢量图层；可点击上方「添加本地矢量文件」，或仅使用底图出图",
                    92.0,
                    dark,
                );
                return;
            }

            let layer_count = self.ui_layers.len();
            let mut move_up: Option<usize> = None;
            let mut move_down: Option<usize> = None;
            let mut remove_idx: Option<usize> = None;
            let mut zoom_to_idx: Option<usize> = None;
            let mut relocate_idx: Option<usize> = None;

            for i in 0..layer_count {
                let is_sel = self.selected_layer_idx == Some(i);
                let is_missing = self.ui_layers[i].is_source_missing()
                    || !self.ui_layers[i].missing_icon_paths().is_empty();
                let row_bg = if is_missing {
                    if dark {
                        Color32::from_rgb(0x3A, 0x1E, 0x1F)
                    } else {
                        Color32::from_rgb(0xFF, 0xF1, 0xF0)
                    }
                } else if is_sel {
                    pal.brand_soft
                } else {
                    pal.subtle
                };
                let row_border = if is_missing {
                    BRAND_DANGER
                } else if is_sel {
                    pal.brand
                } else {
                    pal.border
                };

                egui::Frame::new()
                    .fill(row_bg)
                    .stroke(Stroke::new(1.0_f32, row_border))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(Margin::symmetric(10, 6))
                    .show(ui, |ui| {
                        ui.set_width((cw - 22.0).max(200.0));
                        ui.horizontal(|ui| {
                            antd_checkbox(
                                ui,
                                &mut self.ui_layers[i].spec.visible,
                                "",
                                dark,
                            );
                            let name_resp = ui.add(
                                egui::Label::new(
                                    RichText::new(&self.ui_layers[i].spec.name)
                                        .strong()
                                        .size(12.0)
                                        .color(if is_missing { BRAND_DANGER } else { pal.text }),
                                )
                                .sense(Sense::click()),
                            );
                            if name_resp.clicked() {
                                self.selected_layer_idx = Some(i);
                            }
                            let kind_badge = match self.ui_layers[i].geom_kind {
                                SymbolGeomKind::Point => "点",
                                SymbolGeomKind::Line => "线",
                                SymbolGeomKind::Polygon => "面",
                            };
                            let z_badge = if i == 0 {
                                "顶层"
                            } else if i + 1 == layer_count {
                                "底层"
                            } else {
                                "中间"
                            };
                            ui.label(
                                RichText::new(format!("[{kind_badge} · {z_badge}]"))
                                    .size(10.0)
                                    .color(pal.text_muted),
                            );

                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                ui.spacing_mut().item_spacing.x = 3.0;
                                if antd_trash_btn(ui, dark).on_hover_text("移除图层").clicked() {
                                    remove_idx = Some(i);
                                }
                                if ui
                                    .add_enabled_ui(i + 1 < layer_count, |ui| {
                                        antd_button(ui, "↓", None, BtnKind::Ghost, dark)
                                    })
                                    .inner
                                    .on_hover_text("下移一层（绘制更靠下）")
                                    .clicked()
                                {
                                    move_down = Some(i);
                                }
                                if ui
                                    .add_enabled_ui(i > 0, |ui| {
                                        antd_button(ui, "↑", None, BtnKind::Ghost, dark)
                                    })
                                    .inner
                                    .on_hover_text("上移一层（覆盖下方图层）")
                                    .clicked()
                                {
                                    move_up = Some(i);
                                }
                                if (self.ui_layers[i].preview_bbox.is_some()
                                    || !self.ui_layers[i].is_source_missing())
                                    && antd_button(ui, "定位", None, BtnKind::Ghost, dark)
                                        .on_hover_text("缩放至该图层")
                                        .clicked()
                                {
                                    zoom_to_idx = Some(i);
                                }
                                if antd_button(
                                    ui,
                                    if is_sel { "收起" } else { "编辑" },
                                    None,
                                    if is_sel {
                                        BtnKind::Primary
                                    } else {
                                        BtnKind::Default
                                    },
                                    dark,
                                )
                                .clicked()
                                {
                                    self.selected_layer_idx = if is_sel { None } else { Some(i) };
                                }
                            });
                        });

                        let src_summary = match &self.ui_layers[i].spec.source {
                            PrintLayerSource::LocalFile { path, .. } => format!("本地文件: {path}"),
                            PrintLayerSource::GeojsonFile { path, .. } => {
                                format!("GeoJSON 文件: {path}")
                            }
                            PrintLayerSource::InlineGeojson {
                                feature_collection, ..
                            } => {
                                let cnt = feature_collection
                                    .get("features")
                                    .and_then(|v| v.as_array())
                                    .map(|a| a.len())
                                    .unwrap_or(0);
                                format!("内联要素 ({cnt} 个)")
                            }
                        };
                        ui.add(
                            egui::Label::new(
                                RichText::new(src_summary).size(10.5).color(pal.text_muted),
                            )
                            .truncate(),
                        );

                        if self.ui_layers[i].is_source_missing() {
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new("⚠ 文件不存在或已移动，请重新定位！")
                                        .size(11.0)
                                        .color(BRAND_DANGER),
                                );
                                if antd_button(ui, "重新定位", Some(Icon::FolderOpen), BtnKind::Danger, dark)
                                    .clicked()
                                {
                                    relocate_idx = Some(i);
                                }
                            });
                        }
                    });
            }

            if let Some(i) = move_up {
                self.ui_layers.swap(i, i - 1);
                if self.selected_layer_idx == Some(i) {
                    self.selected_layer_idx = Some(i - 1);
                } else if self.selected_layer_idx == Some(i - 1) {
                    self.selected_layer_idx = Some(i);
                }
            }
            if let Some(i) = move_down {
                self.ui_layers.swap(i, i + 1);
                if self.selected_layer_idx == Some(i) {
                    self.selected_layer_idx = Some(i + 1);
                } else if self.selected_layer_idx == Some(i + 1) {
                    self.selected_layer_idx = Some(i);
                }
            }
            if let Some(i) = zoom_to_idx {
                if self.ui_layers[i].preview_bbox.is_none() {
                    self.ui_layers[i].preview_bbox = compute_source_bbox_4326(
                        &self.ui_layers[i].spec.source,
                        self.gdal_bin.as_deref(),
                        &self.gdal_env,
                    );
                }
                if let Some(bb) = self.ui_layers[i].preview_bbox {
                    self.set_bbox_4326(bb, 0.05);
                    if self.extent_mode == ExtentMode::CenterScale {
                        self.sync_center_scale_from_bbox();
                    }
                    self.fit_viewport_to_current_extent();
                } else {
                    *action = PrintLayoutModalAction::Toast {
                        is_error: true,
                        message: "未能从该图层读取到有效空间边界范围".into(),
                    };
                }
            }
            if let Some(i) = relocate_idx {
                if let Some(p) = rfd::FileDialog::new()
                    .add_filter(
                        "矢量文件",
                        &[
                            "shp", "geojson", "json", "geojsonl", "gpkg", "tab", "kml", "gml",
                            "fgb", "sqlite", "parquet",
                        ],
                    )
                    .pick_file()
                {
                    let new_path = p.display().to_string();
                    match &mut self.ui_layers[i].spec.source {
                        PrintLayerSource::LocalFile { path, .. }
                        | PrintLayerSource::GeojsonFile { path, .. } => {
                            *path = new_path;
                        }
                        PrintLayerSource::InlineGeojson { .. } => {}
                    }
                    *action = PrintLayoutModalAction::Toast {
                        is_error: false,
                        message: "已重新定位图层文件路径".into(),
                    };
                }
            }
            if let Some(i) = remove_idx {
                self.ui_layers.remove(i);
                self.cleanup_unused_staged_files();
                if self.ui_layers.is_empty() {
                    self.selected_layer_idx = None;
                } else if let Some(sel) = self.selected_layer_idx {
                    if sel >= self.ui_layers.len() {
                        self.selected_layer_idx = Some(self.ui_layers.len() - 1);
                    } else if sel > i {
                        self.selected_layer_idx = Some(sel - 1);
                    }
                }
            }
        });

        // ---- Selected Layer Style & Label Editor ----
        if let Some(sel_idx) = self.selected_layer_idx {
            if sel_idx < self.ui_layers.len() {
                self.render_selected_layer_editor(ui, w, sel_idx, dark, action);
            }
        }
    }

    fn render_selected_layer_editor(
        &mut self,
        ui: &mut Ui,
        w: f32,
        idx: usize,
        dark: bool,
        action: &mut PrintLayoutModalAction,
    ) {
        let pal = AntPalette::for_theme(dark);
        let gdal_bin = self.gdal_bin.clone();
        let layer_title = format!("图层样式与标注 — {}", self.ui_layers[idx].spec.name);
        section_card(ui, w, &layer_title, dark, |ui, cw| {
            let half = ((cw - 10.0) * 0.5).max(120.0);
            let entry = &mut self.ui_layers[idx];

            // Basic info: rename, opacity, source CRS/layerName
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    antd_field_label(ui, "图层名称（同步至图例）", false, dark);
                    antd_input(ui, &mut entry.spec.name, "图层名称", half, false, dark);
                });
                ui.add_space(10.0);
                ui.vertical(|ui| {
                    antd_field_label(
                        ui,
                        &format!("图层不透明度 ({:.0}%)", entry.spec.opacity * 100.0),
                        false,
                        dark,
                    );
                    antd_slider_f32(ui, &mut entry.spec.opacity, 0.0..=1.0, half, dark);
                });
            });

            if let PrintLayerSource::LocalFile {
                layer_name,
                source_crs,
                encoding,
                ..
            } = &mut entry.spec.source
            {
                let mut ln_buf = layer_name.clone().unwrap_or_default();
                let mut crs_buf = source_crs.clone().unwrap_or_default();
                let mut enc_buf = encoding.clone().unwrap_or_default();
                let third = ((cw - 16.0) / 3.0).max(80.0);
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        antd_field_label(ui, "子图层名 (可选)", false, dark);
                        if antd_input(ui, &mut ln_buf, "默认首图层", third, false, dark).changed()
                        {
                            *layer_name = if ln_buf.trim().is_empty() {
                                None
                            } else {
                                Some(ln_buf)
                            };
                        }
                    });
                    ui.add_space(8.0);
                    ui.vertical(|ui| {
                        antd_field_label(ui, "源 CRS (可选)", false, dark);
                        if antd_input(ui, &mut crs_buf, "自动 / EPSG:4326", third, false, dark)
                            .changed()
                        {
                            *source_crs = if crs_buf.trim().is_empty() {
                                None
                            } else {
                                Some(crs_buf)
                            };
                        }
                    });
                    ui.add_space(8.0);
                    ui.vertical(|ui| {
                        antd_field_label(ui, "编码 (可选)", false, dark);
                        if antd_input(ui, &mut enc_buf, "自动 / UTF-8", third, false, dark)
                            .changed()
                        {
                            *encoding = if enc_buf.trim().is_empty() {
                                None
                            } else {
                                Some(enc_buf)
                            };
                        }
                    });
                });
            }

            ui.add_space(4.0);
            ui.separator();
            ui.add_space(4.0);

            // Style mode & geometry symbol type
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    antd_field_label(ui, "符号渲染模式", false, dark);
                    let sk_lbl = match entry.spec.style.kind {
                        StyleKind::Single => "单一符号 (single)",
                        StyleKind::Categorized => "分类渲染 (categorized)",
                        StyleKind::Graduated => "分级渲染 (graduated)",
                    };
                    antd_select(ui, ("mp_style_kind", idx), sk_lbl, half, dark, |ui| {
                        ui.selectable_value(
                            &mut entry.spec.style.kind,
                            StyleKind::Single,
                            "单一符号 (single)",
                        );
                        ui.selectable_value(
                            &mut entry.spec.style.kind,
                            StyleKind::Categorized,
                            "分类渲染 (categorized)",
                        );
                        ui.selectable_value(
                            &mut entry.spec.style.kind,
                            StyleKind::Graduated,
                            "分级渲染 (graduated)",
                        );
                    });
                });
                ui.add_space(10.0);
                ui.vertical(|ui| {
                    antd_field_label(ui, "默认几何符号类型", false, dark);
                    let mut gk = entry.geom_kind;
                    antd_select(ui, ("mp_sym_kind", idx), gk.label(), half, dark, |ui| {
                        ui.selectable_value(&mut gk, SymbolGeomKind::Point, "点 (Point)");
                        ui.selectable_value(&mut gk, SymbolGeomKind::Line, "线 (Line)");
                        ui.selectable_value(&mut gk, SymbolGeomKind::Polygon, "面 (Polygon)");
                    });
                    if gk != entry.geom_kind {
                        entry.geom_kind = gk;
                        entry.spec.style.default_symbol = default_symbol_for_kind(gk, None);
                        entry.dash_text = symbol_dash_text(&entry.spec.style.default_symbol);
                    }
                });
            });

            // Default symbol editor
            ui.add_space(4.0);
            ui.label(
                RichText::new("默认符号样式 (物理单位 mm，按 DPI 自动矢量化缩放)")
                    .strong()
                    .size(11.5)
                    .color(pal.text),
            );
            render_symbol_editor(
                ui,
                ("mp_def_sym", idx),
                &mut entry.spec.style.default_symbol,
                &mut entry.dash_text,
                cw,
                dark,
            );

            // Categorized / Graduated rules editor
            if entry.spec.style.kind != StyleKind::Single {
                ui.add_space(6.0);
                ui.separator();
                ui.add_space(4.0);
                let mut field_str = entry.spec.style.field.clone().unwrap_or_default();
                let field_names: Vec<String> = entry
                    .inspected_fields
                    .iter()
                    .filter(|f| entry.spec.style.kind == StyleKind::Categorized || f.is_numeric)
                    .map(|f| f.name.clone())
                    .collect();

                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        antd_field_label(ui, "分类 / 分级属性字段", true, dark);
                        ui.horizontal(|ui| {
                            if antd_input(
                                ui,
                                &mut field_str,
                                "字段名",
                                (half - 78.0).max(80.0),
                                false,
                                dark,
                            )
                            .changed()
                            {
                                entry.spec.style.field = if field_str.trim().is_empty() {
                                    None
                                } else {
                                    Some(field_str.clone())
                                };
                            }
                            if !field_names.is_empty() {
                                antd_select(ui, ("mp_field_pick", idx), "选字段", 72.0, dark, |ui| {
                                    for fnm in &field_names {
                                        if ui.selectable_label(field_str == *fnm, fnm).clicked() {
                                            field_str = fnm.clone();
                                            entry.spec.style.field = Some(fnm.clone());
                                        }
                                    }
                                });
                            }
                        });
                    });
                    ui.add_space(10.0);
                    if entry.spec.style.kind == StyleKind::Graduated {
                        ui.vertical(|ui| {
                            antd_field_label(ui, "分级方法与级数", false, dark);
                            ui.horizontal(|ui| {
                                let m_lbl = match entry.graduated_method {
                                    GraduatedMethod::EqualInterval => "等间距",
                                    GraduatedMethod::Quantile => "分位数",
                                };
                                antd_select(ui, ("mp_grad_method", idx), m_lbl, 86.0, dark, |ui| {
                                    ui.selectable_value(
                                        &mut entry.graduated_method,
                                        GraduatedMethod::EqualInterval,
                                        "等间距",
                                    );
                                    ui.selectable_value(
                                        &mut entry.graduated_method,
                                        GraduatedMethod::Quantile,
                                        "分位数",
                                    );
                                });
                                entry.spec.style.classification_method =
                                    Some(entry.graduated_method);
                                ui.add(
                                    egui::DragValue::new(&mut entry.graduated_class_count)
                                        .range(3..=9)
                                        .suffix(" 级"),
                                );
                            });
                        });
                    }
                });

                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    if entry.spec.style.kind == StyleKind::Graduated {
                        let ramp_name = GRADUATED_RAMPS[entry.graduated_ramp_idx].0;
                        antd_select(ui, ("mp_grad_ramp", idx), ramp_name, 130.0, dark, |ui| {
                            for (ri, (rname, _)) in GRADUATED_RAMPS.iter().enumerate() {
                                if ui
                                    .selectable_label(entry.graduated_ramp_idx == ri, *rname)
                                    .clicked()
                                {
                                    entry.graduated_ramp_idx = ri;
                                }
                            }
                        });
                    }
                    if antd_button(
                        ui,
                        "自动生成色板规则",
                        Some(Icon::Sparkles),
                        BtnKind::Primary,
                        dark,
                    )
                    .clicked()
                    {
                        if let Some(f) = entry.spec.style.field.clone() {
                            match auto_generate_rules_for_entry(entry, &f, gdal_bin.as_deref()) {
                                Ok(count) => {
                                    let msg = format!("已为字段「{f}」生成 {count} 条样式规则");
                                    entry.rule_gen_notice = Some((false, msg.clone()));
                                    *action = PrintLayoutModalAction::Toast {
                                        is_error: false,
                                        message: msg,
                                    };
                                }
                                Err(err_msg) => {
                                    entry.rule_gen_notice = Some((true, err_msg.clone()));
                                    *action = PrintLayoutModalAction::Toast {
                                        is_error: true,
                                        message: err_msg,
                                    };
                                }
                            }
                        } else {
                            let msg = "请先选择或填写属性字段名".to_string();
                            entry.rule_gen_notice = Some((true, msg.clone()));
                            *action = PrintLayoutModalAction::Toast {
                                is_error: true,
                                message: msg,
                            };
                        }
                    }
                    if antd_button(ui, "手动添加规则", Some(Icon::Plus), BtnKind::Default, dark)
                        .clicked()
                    {
                        entry.rule_gen_notice = None;
                        let n = entry.spec.style.rules.len();
                        let col = CATEGORICAL_COLORS[n % CATEGORICAL_COLORS.len()];
                        let sym = symbol_with_primary_color(&entry.spec.style.default_symbol, col);
                        entry.spec.style.rules.push(PrintStyleRule {
                            label: format!("规则 {}", n + 1),
                            value: if entry.spec.style.kind == StyleKind::Categorized {
                                Some(Value::String(format!("val_{}", n + 1)))
                            } else {
                                None
                            },
                            min: if entry.spec.style.kind == StyleKind::Graduated {
                                Some((n * 100) as f64)
                            } else {
                                None
                            },
                            max: if entry.spec.style.kind == StyleKind::Graduated {
                                Some(((n + 1) * 100) as f64)
                            } else {
                                None
                            },
                            inclusive_max: false,
                            symbol: sym,
                        });
                    }
                });

                let mut del_rule: Option<usize> = None;
                let sk = entry.spec.style.kind;
                for (ri, rule) in entry.spec.style.rules.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        let mut hex = symbol_primary_color(&rule.symbol).to_string();
                        if color_chip_and_hex(ui, ("mp_rule_col", idx, ri), &mut hex, dark) {
                            rule.symbol = symbol_with_primary_color(&rule.symbol, &hex);
                        }
                        antd_input(ui, &mut rule.label, "图例标签", 110.0, false, dark);
                        if sk == StyleKind::Categorized {
                            let mut val_s = rule
                                .value
                                .as_ref()
                                .map(json_scalar_to_string)
                                .unwrap_or_default();
                            if antd_input(ui, &mut val_s, "匹配值", 96.0, false, dark).changed() {
                                rule.value = Some(parse_scalar_value(&val_s));
                            }
                        } else {
                            let mut min_v = rule.min.unwrap_or(0.0);
                            let mut max_v = rule.max.unwrap_or(0.0);
                            if ui.add(egui::DragValue::new(&mut min_v).prefix("≥")).changed() {
                                rule.min = Some(min_v);
                            }
                            if ui.add(egui::DragValue::new(&mut max_v).prefix("<")).changed() {
                                rule.max = Some(max_v);
                            }
                            antd_checkbox(ui, &mut rule.inclusive_max, "闭区间", dark);
                        }
                        if antd_trash_btn(ui, dark).clicked() {
                            del_rule = Some(ri);
                        }
                        if let PrintSymbolSpec::Point {
                            icon_path: Some(ip), ..
                        } = &mut rule.symbol
                        {
                            if !ip.trim().is_empty() && !Path::new(ip.trim()).exists() {
                                if antd_button(ui, "重定图标", None, BtnKind::Danger, dark)
                                    .on_hover_text(format!("缺失图标: {ip}"))
                                    .clicked()
                                {
                                    if let Some(p) = rfd::FileDialog::new()
                                        .add_filter("图标 (PNG / SVG)", &["png", "svg"])
                                        .pick_file()
                                    {
                                        *ip = p.display().to_string();
                                    }
                                }
                            }
                        }
                    });
                }
                if let Some(ri) = del_rule {
                    entry.spec.style.rules.remove(ri);
                }
                if let Some((is_err, msg)) = &entry.rule_gen_notice {
                    antd_alert(
                        ui,
                        if *is_err { AlertKind::Warning } else { AlertKind::Success },
                        msg,
                        dark,
                    );
                }
            }

            // ---- Chinese Label Editor ----
            ui.add_space(6.0);
            ui.separator();
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                antd_switch(ui, &mut entry.spec.label.enabled, "启用中文标注 (Labels)", dark);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    antd_checkbox(
                        ui,
                        &mut entry.spec.label.allow_overlap,
                        "允许标注重叠 (默认防重叠)",
                        dark,
                    );
                });
            });

            if entry.spec.label.enabled {
                ui.add_space(4.0);
                let field_names: Vec<String> = entry
                    .inspected_fields
                    .iter()
                    .map(|f| f.name.clone())
                    .collect();
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        antd_field_label(ui, "标注字段", true, dark);
                        ui.horizontal(|ui| {
                            antd_input(
                                ui,
                                &mut entry.spec.label.field,
                                "name / title",
                                (half - 78.0).max(80.0),
                                false,
                                dark,
                            );
                            if !field_names.is_empty() {
                                antd_select(
                                    ui,
                                    ("mp_lbl_field_pick", idx),
                                    "选字段",
                                    72.0,
                                    dark,
                                    |ui| {
                                        for fnm in &field_names {
                                            if ui
                                                .selectable_label(
                                                    entry.spec.label.field == *fnm,
                                                    fnm,
                                                )
                                                .clicked()
                                            {
                                                entry.spec.label.field = fnm.clone();
                                            }
                                        }
                                    },
                                );
                            }
                        });
                    });
                    ui.add_space(10.0);
                    ui.vertical(|ui| {
                        antd_field_label(ui, "字体名（留空自动中文字体+内置兜底）", false, dark);
                        let mut fam = entry.spec.label.font_family.clone().unwrap_or_default();
                        if antd_input(ui, &mut fam, "自动 (YaHei / Noto Sans SC)", half, false, dark)
                            .changed()
                        {
                            entry.spec.label.font_family = if fam.trim().is_empty() {
                                None
                            } else {
                                Some(fam)
                            };
                        }
                    });
                });

                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        antd_field_label(ui, "字号 (pt)", false, dark);
                        ui.add(
                            egui::DragValue::new(&mut entry.spec.label.font_size_pt)
                                .range(4.0..=144.0)
                                .speed(0.5)
                                .suffix(" pt"),
                        );
                    });
                    ui.add_space(10.0);
                    ui.vertical(|ui| {
                        antd_field_label(ui, "文字颜色", false, dark);
                        color_chip_and_hex(
                            ui,
                            ("mp_lbl_col", idx),
                            &mut entry.spec.label.color,
                            dark,
                        );
                    });
                    ui.add_space(10.0);
                    ui.vertical(|ui| {
                        antd_field_label(ui, "Halo 光晕色", false, dark);
                        color_chip_and_hex(
                            ui,
                            ("mp_lbl_halo_col", idx),
                            &mut entry.spec.label.halo_color,
                            dark,
                        );
                    });
                });

                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        antd_field_label(ui, "Halo 宽度 (mm, 0=关闭)", false, dark);
                        ui.add(
                            egui::DragValue::new(&mut entry.spec.label.halo_width_mm)
                                .range(0.0..=5.0)
                                .speed(0.05)
                                .suffix(" mm"),
                        );
                    });
                    ui.add_space(12.0);
                    ui.vertical(|ui| {
                        antd_field_label(ui, "偏移 offsetXMm (mm)", false, dark);
                        ui.add(
                            egui::DragValue::new(&mut entry.spec.label.offset_x_mm)
                                .range(-50.0..=50.0)
                                .speed(0.2)
                                .suffix(" mm"),
                        );
                    });
                    ui.add_space(12.0);
                    ui.vertical(|ui| {
                        antd_field_label(ui, "偏移 offsetYMm (mm)", false, dark);
                        ui.add(
                            egui::DragValue::new(&mut entry.spec.label.offset_y_mm)
                                .range(-50.0..=50.0)
                                .speed(0.2)
                                .suffix(" mm"),
                        );
                    });
                });
            }
        });
    }

    // -----------------------------------------------------------------------
    // Tab 3: 整饰与输出
    // -----------------------------------------------------------------------

    fn render_tab_layout_and_output(&mut self, ui: &mut Ui, w: f32, dark: bool) {
        let pal = AntPalette::for_theme(dark);

        section_card(ui, w, "制图标题与整饰要素 (Layout Elements)", dark, |ui, cw| {
            let half = ((cw - 10.0) * 0.5).max(120.0);
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    antd_field_label(ui, "主标题（留空则不预留 14mm 标题区）", false, dark);
                    antd_input(ui, &mut self.title, "可选标题", half, false, dark);
                });
                ui.add_space(10.0);
                ui.vertical(|ui| {
                    antd_field_label(ui, "副标题（可选）", false, dark);
                    antd_input(ui, &mut self.subtitle, "可选副标题 / 制图说明", half, false, dark);
                });
            });

            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                antd_checkbox(ui, &mut self.layout.show_title, "显示标题区", dark);
                antd_checkbox(ui, &mut self.layout.show_border, "显示内外图廓边框", dark);
                antd_checkbox(ui, &mut self.layout.show_graticule, "显示经纬网与坐标注记", dark);
            });

            ui.add_space(4.0);
            ui.horizontal(|ui| {
                antd_checkbox(ui, &mut self.layout.show_legend, "显示自动图例", dark);
                if self.layout.show_legend {
                    antd_select(
                        ui,
                        "mp_legend_pos",
                        corner_label(self.layout.legend_position),
                        120.0,
                        dark,
                        |ui| {
                            for p in [
                                CornerPosition::TopLeft,
                                CornerPosition::TopRight,
                                CornerPosition::BottomLeft,
                                CornerPosition::BottomRight,
                            ] {
                                ui.selectable_value(
                                    &mut self.layout.legend_position,
                                    p,
                                    corner_label(p),
                                );
                            }
                        },
                    );
                }
            });

            ui.horizontal(|ui| {
                antd_checkbox(ui, &mut self.layout.show_scale_bar, "显示自动比例尺", dark);
                if self.layout.show_scale_bar {
                    let lbl = match self.layout.scale_bar_position {
                        ScaleBarPosition::BottomLeft => "左下 (bottom-left)",
                        ScaleBarPosition::BottomRight => "右下 (bottom-right)",
                    };
                    antd_select(ui, "mp_scale_pos", lbl, 145.0, dark, |ui| {
                        ui.selectable_value(
                            &mut self.layout.scale_bar_position,
                            ScaleBarPosition::BottomLeft,
                            "左下 (bottom-left)",
                        );
                        ui.selectable_value(
                            &mut self.layout.scale_bar_position,
                            ScaleBarPosition::BottomRight,
                            "右下 (bottom-right)",
                        );
                    });
                }
            });

            ui.horizontal(|ui| {
                antd_checkbox(ui, &mut self.layout.show_north_arrow, "显示指北针", dark);
                if self.layout.show_north_arrow {
                    let lbl = match self.layout.north_arrow_position {
                        NorthArrowPosition::TopLeft => "左上 (top-left)",
                        NorthArrowPosition::TopRight => "右上 (top-right)",
                    };
                    antd_select(ui, "mp_north_pos", lbl, 145.0, dark, |ui| {
                        ui.selectable_value(
                            &mut self.layout.north_arrow_position,
                            NorthArrowPosition::TopLeft,
                            "左上 (top-left)",
                        );
                        ui.selectable_value(
                            &mut self.layout.north_arrow_position,
                            NorthArrowPosition::TopRight,
                            "右上 (top-right)",
                        );
                    });
                }
            });

            ui.add_space(6.0);
            egui::CollapsingHeader::new(
                RichText::new("更多样式配置（字体大小 / 颜色 / 部件缩放 / 距边框距离）")
                    .size(11.5)
                    .color(pal.text_muted),
            )
            .id_salt("mp_layout_more_style")
            .default_open(false)
            .show(ui, |ui| {
                ui.add_space(4.0);
                let col_w = ((cw - 24.0) * 0.5).max(120.0);
                let row_gap = 12.0;

                ui.horizontal(|ui| {
                    ui.allocate_ui_with_layout(vec2(col_w, 46.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                        antd_field_label(ui, &format!("主标题字号 ({:.0} pt)", self.layout.title_font_size_pt), false, dark);
                        antd_slider_f32(ui, &mut self.layout.title_font_size_pt, 8.0..=48.0, col_w, dark);
                    });
                    ui.add_space(row_gap);
                    ui.allocate_ui_with_layout(vec2(col_w, 46.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                        antd_field_label(ui, "主标题颜色", false, dark);
                        color_chip_and_hex(ui, "mp_title_color", &mut self.layout.title_color, dark);
                    });
                });
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.allocate_ui_with_layout(vec2(col_w, 46.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                        antd_field_label(ui, &format!("副标题字号 ({:.0} pt)", self.layout.subtitle_font_size_pt), false, dark);
                        antd_slider_f32(ui, &mut self.layout.subtitle_font_size_pt, 6.0..=28.0, col_w, dark);
                    });
                    ui.add_space(row_gap);
                    ui.allocate_ui_with_layout(vec2(col_w, 46.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                        antd_field_label(ui, "副标题颜色", false, dark);
                        color_chip_and_hex(ui, "mp_subtitle_color", &mut self.layout.subtitle_color, dark);
                    });
                });
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.allocate_ui_with_layout(vec2(col_w, 44.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                        antd_field_label(ui, &format!("图例大小 ({:.1}×)", self.layout.legend_scale), false, dark);
                        antd_slider_f32(ui, &mut self.layout.legend_scale, 0.5..=2.5, col_w, dark);
                    });
                    ui.add_space(row_gap);
                    ui.allocate_ui_with_layout(vec2(col_w, 44.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                        antd_field_label(ui, &format!("图例距边框 ({:.1} mm)", self.layout.legend_offset_mm), false, dark);
                        antd_slider_f32(ui, &mut self.layout.legend_offset_mm, 0.0..=40.0, col_w, dark);
                    });
                });
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.allocate_ui_with_layout(vec2(col_w, 44.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                        antd_field_label(ui, &format!("比例尺大小 ({:.1}×)", self.layout.scale_bar_scale), false, dark);
                        antd_slider_f32(ui, &mut self.layout.scale_bar_scale, 0.5..=2.5, col_w, dark);
                    });
                    ui.add_space(row_gap);
                    ui.allocate_ui_with_layout(vec2(col_w, 44.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                        antd_field_label(ui, &format!("比例尺距边框 ({:.1} mm)", self.layout.scale_bar_offset_mm), false, dark);
                        antd_slider_f32(ui, &mut self.layout.scale_bar_offset_mm, 0.0..=40.0, col_w, dark);
                    });
                });
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.allocate_ui_with_layout(vec2(col_w, 44.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                        antd_field_label(ui, &format!("指北针大小 ({:.1}×)", self.layout.north_arrow_scale), false, dark);
                        antd_slider_f32(ui, &mut self.layout.north_arrow_scale, 0.5..=2.5, col_w, dark);
                    });
                    ui.add_space(row_gap);
                    ui.allocate_ui_with_layout(vec2(col_w, 44.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                        antd_field_label(ui, &format!("指北针距边框 ({:.1} mm)", self.layout.north_arrow_offset_mm), false, dark);
                        antd_slider_f32(ui, &mut self.layout.north_arrow_offset_mm, 0.0..=40.0, col_w, dark);
                    });
                });
            });
        });

        section_card(ui, w, "输出格式与路径 (Output)", dark, |ui, cw| {
            antd_field_label(ui, "输出格式", true, dark);
            let prev_fmt = self.output_format;
            ui.horizontal_wrapped(|ui| {
                for (fmt, short_lbl) in [
                    (OutputFormat::Png, "PNG"),
                    (OutputFormat::Jpeg, "JPEG"),
                    (OutputFormat::GeoTiff, "GeoTIFF"),
                    (OutputFormat::Pdf, "PDF (1:1)"),
                ] {
                    if antd_button(
                        ui,
                        short_lbl,
                        None,
                        if self.output_format == fmt {
                            BtnKind::Primary
                        } else {
                            BtnKind::Default
                        },
                        dark,
                    )
                    .clicked()
                    {
                        self.output_format = fmt;
                    }
                }
            });
            ui.label(
                RichText::new(output_format_label(self.output_format))
                    .size(11.0)
                    .color(pal.text_muted),
            );
            if self.output_format != prev_fmt {
                sync_path_extension(&mut self.output_path, self.output_format);
            }

            ui.add_space(4.0);
            match self.output_format {
                OutputFormat::Jpeg | OutputFormat::Pdf => {
                    ui.vertical(|ui| {
                        antd_field_label(
                            ui,
                            &format!("JPEG 压缩质量 ({})", self.jpeg_quality),
                            false,
                            dark,
                        );
                        antd_slider_u8(ui, &mut self.jpeg_quality, 1..=100, cw.min(280.0), dark);
                    });
                }
                OutputFormat::GeoTiff => {
                    ui.horizontal(|ui| {
                        antd_field_label(ui, "GeoTIFF 压缩算法", false, dark);
                        let c_lbl = match self.geotiff_compression {
                            GeoTiffCompression::Lzw => "LZW (推荐，兼容 QGIS)",
                            GeoTiffCompression::Deflate => "DEFLATE (高压缩比)",
                            GeoTiffCompression::None => "无压缩 (NONE)",
                        };
                        antd_select(ui, "mp_tif_comp", c_lbl, 200.0, dark, |ui| {
                            ui.selectable_value(
                                &mut self.geotiff_compression,
                                GeoTiffCompression::Lzw,
                                "LZW (推荐，兼容 QGIS)",
                            );
                            ui.selectable_value(
                                &mut self.geotiff_compression,
                                GeoTiffCompression::Deflate,
                                "DEFLATE (高压缩比)",
                            );
                            ui.selectable_value(
                                &mut self.geotiff_compression,
                                GeoTiffCompression::None,
                                "无压缩 (NONE)",
                            );
                        });
                    });
                }
                OutputFormat::Png => {}
            }

            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if matches!(self.output_format, OutputFormat::Png | OutputFormat::GeoTiff) {
                    antd_checkbox(
                        ui,
                        &mut self.transparent_background,
                        "透明背景（无底图时生效）",
                        dark,
                    );
                    ui.add_space(12.0);
                }
                antd_field_label(ui, "画布底色", false, dark);
                color_chip_and_hex(ui, "mp_bg_color", &mut self.background_color, dark);
            });

            ui.add_space(6.0);
            antd_field_label(ui, "保存文件路径", true, dark);
            ui.horizontal(|ui| {
                antd_input(
                    ui,
                    &mut self.output_path,
                    &format!("选择输出 .{} 文件路径", output_format_ext(self.output_format)),
                    (cw - 102.0).max(150.0),
                    false,
                    dark,
                );
                if antd_button(ui, "浏览保存…", Some(Icon::Save), BtnKind::Default, dark).clicked()
                {
                    let ext = output_format_ext(self.output_format);
                    let default_name = format!("map-print.{ext}");
                    let dialog = rfd::FileDialog::new()
                        .add_filter(ext.to_uppercase(), &[ext])
                        .set_file_name(&default_name);
                    if let Some(p) = dialog.save_file() {
                        let mut s = p.display().to_string();
                        if p.extension().is_none() {
                            s.push('.');
                            s.push_str(ext);
                        }
                        self.output_path = s;
                    }
                }
            });
        });
    }

    // -----------------------------------------------------------------------
    // Right Column: Template Bar + Framing Viewport + Estimate + Progress
    // -----------------------------------------------------------------------

    fn render_right_pane(
        &mut self,
        ui: &mut Ui,
        w: f32,
        h: f32,
        rt: &tokio::runtime::Runtime,
        dark: bool,
        action: &mut PrintLayoutModalAction,
    ) {
        let pal = AntPalette::for_theme(dark);

        // Template Bar
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("取景与出图预估")
                    .strong()
                    .size(13.0)
                    .color(pal.text),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                if antd_button(ui, "保存模板", Some(Icon::Save), BtnKind::Default, dark).clicked()
                {
                    if let Some(p) = rfd::FileDialog::new()
                        .add_filter("Map Print Template", &["mapprint.json", "json"])
                        .set_file_name("map-layout.mapprint.json")
                        .save_file()
                    {
                        let spec = self.build_print_job_spec();
                        match serde_json::to_string_pretty(&spec) {
                            Ok(json) => match std::fs::write(&p, json) {
                                Ok(_) => {
                                    self.template_notice = Some((
                                        false,
                                        format!("已保存模板至 {}", p.display()),
                                    ));
                                }
                                Err(e) => {
                                    self.template_notice =
                                        Some((true, format!("保存模板失败：{e}")));
                                }
                            },
                            Err(e) => {
                                self.template_notice =
                                    Some((true, format!("序列化模板失败：{e}")));
                            }
                        }
                    }
                }
                if antd_button(ui, "加载模板", Some(Icon::FolderOpen), BtnKind::Default, dark)
                    .clicked()
                {
                    if let Some(p) = rfd::FileDialog::new()
                        .add_filter("Map Print Template", &["mapprint.json", "json"])
                        .pick_file()
                    {
                        match std::fs::read_to_string(&p) {
                            Ok(text) => match serde_json::from_str::<PrintJobSpec>(&text) {
                                Ok(spec) => {
                                    self.apply_print_job_spec(spec);
                                    let missing_cnt = self
                                        .ui_layers
                                        .iter()
                                        .filter(|l| {
                                            l.is_source_missing()
                                                || !l.missing_icon_paths().is_empty()
                                        })
                                        .count();
                                    if missing_cnt > 0 {
                                        self.template_notice = Some((
                                            true,
                                            format!(
                                                "模板已加载，但有 {missing_cnt} 个图层引用的本地文件/图标不存在（已在左侧列表标红，请点击「重新定位」）。"
                                            ),
                                        ));
                                    } else {
                                        self.template_notice = Some((
                                            false,
                                            format!("已加载模板：{}", p.display()),
                                        ));
                                    }
                                    *action = PrintLayoutModalAction::Toast {
                                        is_error: false,
                                        message: "已加载配图模板".into(),
                                    };
                                }
                                Err(e) => {
                                    self.template_notice =
                                        Some((true, format!("模板 JSON 解析失败：{e}")));
                                }
                            },
                            Err(e) => {
                                self.template_notice = Some((true, format!("读取模板失败：{e}")));
                            }
                        }
                    }
                }
            });
        });

        if let Some((is_err, msg)) = &self.template_notice {
            ui.add_space(4.0);
            antd_alert(
                ui,
                if *is_err {
                    AlertKind::Warning
                } else {
                    AlertKind::Success
                },
                msg,
                dark,
            );
        }

        if let Some((is_err, msg)) = &self.sql_export_status {
            ui.add_space(4.0);
            antd_alert(
                ui,
                if *is_err { AlertKind::Danger } else { AlertKind::Success },
                msg,
                dark,
            );
        }

        let sql_choice_info = self
            .sql_context
            .as_ref()
            .filter(|sc| sc.is_truncated && !sc.prompt_dismissed)
            .map(|sc| (sc.preview_rows, sc.total_rows));
        if let Some((preview_rows, total_rows)) = sql_choice_info {
            ui.add_space(4.0);
            let sql_msg = self
                .sql_truncation_notice
                .clone()
                .unwrap_or_else(|| format!("当前 SQL 结果仅预览了 {preview_rows}/{total_rows} 行，可导出完整结果用于出图。"));
            antd_alert(ui, AlertKind::Warning, &sql_msg, dark);
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                if self.sql_export_running {
                    ui.spinner();
                    ui.label(
                        RichText::new("正在导出完整 SQL 结果至临时 .geojsonl…")
                            .size(11.5)
                            .color(pal.text_muted),
                    );
                } else {
                    if antd_button(
                        ui,
                        "导出完整 SQL 结果用于出图 (.geojsonl)",
                        Some(Icon::Download),
                        BtnKind::Primary,
                        dark,
                    )
                    .on_hover_text(format!("当前预览 {preview_rows} / {total_rows} 行；点击将执行完整查询并流式写入临时 .geojsonl"))
                    .clicked()
                    {
                        self.start_full_sql_export(rt);
                    }
                    if antd_button(ui, "仅使用当前预览样本", None, BtnKind::Default, dark).clicked()
                    {
                        if let Some(ref mut sc) = self.sql_context {
                            sc.prompt_dismissed = true;
                        }
                    }
                }
            });
        } else if let Some(sql_msg) = &self.sql_truncation_notice {
            ui.add_space(4.0);
            antd_alert(ui, AlertKind::Warning, sql_msg, dark);
        }

        ui.add_space(6.0);
        let canvas_h = if self.maximize_preview {
            (h - 68.0).max(460.0)
        } else {
            (h * 0.48).clamp(230.0, 360.0)
        };
        self.render_framing_canvas(ui, w, canvas_h, rt, dark);

        if !self.maximize_preview {
            ui.add_space(6.0);
            let remaining_h = (ui.available_height() - 4.0).max(150.0);
            ScrollArea::vertical()
                .id_salt("map_print_right_scroll")
                .max_height(remaining_h)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.set_width((w - 8.0).max(200.0));
                    ui.spacing_mut().item_spacing.y = 8.0;
                    self.render_estimate_card(ui, (w - 10.0).max(200.0), dark);
                    self.render_progress_card(ui, (w - 10.0).max(200.0), dark, action);
                });
        }
    }

    fn render_framing_canvas(
        &mut self,
        ui: &mut Ui,
        w: f32,
        canvas_h: f32,
        rt: &tokio::runtime::Runtime,
        dark: bool,
    ) {
        let pal = AntPalette::for_theme(dark);
        let canvas_w = (w - 2.0).max(240.0);

        // Quick framing toolbar
        let gpu_total_features: usize = self
            .ui_layers
            .iter()
            .filter(|l| l.spec.visible)
            .filter_map(|l| self.gpu_layer_cache.get(&l.spec.id))
            .map(|c| c.feature_count)
            .sum();
        let gpu_any_loading = self
            .ui_layers
            .iter()
            .filter(|l| l.spec.visible)
            .any(|l| self.gpu_layer_cache.get(&l.spec.id).is_some_and(|c| c.loading));
        let toolbar_hint = if gpu_any_loading {
            "GPU 正在后台全量构建矢量缓冲… · 拖动蓝框调整范围 · 滚轮缩放"
        } else if gpu_total_features > 0 {
            "GPU 全量渲染已就绪 · 拖动蓝框调整范围 · 拖四角等比缩放 · 滚轮缩放"
        } else {
            "拖动蓝框调整范围 · 拖四角等比缩放 · 滚轮缩放画布"
        };
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(toolbar_hint)
                    .size(10.5)
                    .color(if gpu_any_loading { BRAND_WARN } else { pal.text_muted }),
            );
            if gpu_total_features > 0 && !gpu_any_loading {
                ui.label(
                    RichText::new(format!("({gpu_total_features} 要素)"))
                        .size(10.5)
                        .color(BRAND_EMERALD),
                );
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let max_lbl = if self.maximize_preview { "还原预览" } else { "最大化" };
                if antd_button(ui, max_lbl, None, if self.maximize_preview { BtnKind::Primary } else { BtnKind::Default }, dark).clicked() {
                    self.maximize_preview = !self.maximize_preview;
                }
                if antd_button(ui, "居中框", None, BtnKind::Ghost, dark).clicked() {
                    let bb = self.current_target_merc_bbox();
                    let hw = 0.5 * (bb[2] - bb[0]).abs().max(100.0);
                    let hh = 0.5 * (bb[3] - bb[1]).abs().max(100.0);
                    let cx = self.viewport.center_mx;
                    let cy = self.viewport.center_my;
                    self.set_bbox_from_merc([cx - hw, cy - hh, cx + hw, cy + hh]);
                    if self.extent_mode == ExtentMode::CenterScale {
                        self.sync_center_scale_from_bbox();
                    }
                }
                if antd_button(ui, "对齐视口", None, BtnKind::Ghost, dark).clicked() {
                    self.fit_viewport_to_current_extent();
                }
            });
        });

        let (rect, resp) = ui.allocate_exact_size(vec2(canvas_w, canvas_h), Sense::click_and_drag());
        let painter = ui.painter_at(rect);

        // Background
        let bg_col = if self.transparent_background && !self.basemap_enabled {
            pal.subtle
        } else {
            hex_to_color32(&self.background_color)
        };
        let canvas_bg = Color32::from_rgba_unmultiplied(bg_col.r(), bg_col.g(), bg_col.b(), 235);
        painter.rect_filled(rect, CornerRadius::same(6), if dark { pal.track } else { canvas_bg });

        // Subtle grid
        let grid_col = if dark {
            Color32::from_rgba_unmultiplied(255, 255, 255, 14)
        } else {
            Color32::from_rgba_unmultiplied(0, 0, 0, 14)
        };
        let mut gx = rect.left();
        while gx < rect.right() {
            painter.line_segment(
                [pos2(gx, rect.top()), pos2(gx, rect.bottom())],
                Stroke::new(1.0_f32, grid_col),
            );
            gx += 48.0;
        }
        let mut gy = rect.top();
        while gy < rect.bottom() {
            painter.line_segment(
                [pos2(rect.left(), gy), pos2(rect.right(), gy)],
                Stroke::new(1.0_f32, grid_col),
            );
            gy += 48.0;
        }

        // Lightweight XYZ Basemap tile preview (max 24 tiles)
        if self.basemap_enabled && self.basemap_url.contains("{z}") {
            let max_z = self
                .basemap_max_zoom_str
                .trim()
                .parse::<i32>()
                .unwrap_or(19)
                .clamp(0, 19);
            let min_z = self
                .basemap_min_zoom_str
                .trim()
                .parse::<i32>()
                .unwrap_or(0)
                .clamp(0, max_z);
            let z = ((WEB_MERCATOR_HALF_WORLD * 2.0 * self.viewport.px_per_m / 256.0)
                .log2()
                .round() as i32)
                .clamp(min_z, max_z) as u32;
            let n = (1u64 << z) as f64;
            let tile_span = (WEB_MERCATOR_HALF_WORLD * 2.0) / n;
            let tl_m = self.viewport.to_merc(rect, rect.left_top());
            let br_m = self.viewport.to_merc(rect, rect.right_bottom());
            let x0 = (((tl_m[0].min(br_m[0]) + WEB_MERCATOR_HALF_WORLD) / tile_span).floor() as i64)
                .clamp(0, n as i64 - 1) as u32;
            let x1 = (((tl_m[0].max(br_m[0]) + WEB_MERCATOR_HALF_WORLD) / tile_span).floor() as i64)
                .clamp(0, n as i64 - 1) as u32;
            let y0 = (((WEB_MERCATOR_HALF_WORLD - tl_m[1].max(br_m[1])) / tile_span).floor() as i64)
                .clamp(0, n as i64 - 1) as u32;
            let y1 = (((WEB_MERCATOR_HALF_WORLD - tl_m[1].min(br_m[1])) / tile_span).floor() as i64)
                .clamp(0, n as i64 - 1) as u32;

            let subs: Vec<&str> = self
                .basemap_subdomains
                .split(',')
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .collect();
            let mut hdr_map = BTreeMap::new();
            for (k, v) in &self.basemap_headers {
                if !k.trim().is_empty() {
                    hdr_map.insert(k.trim().to_string(), v.clone());
                }
            }
            let tint = Color32::from_white_alpha(
                (self.basemap_opacity.clamp(0.05, 1.0) * 255.0).round() as u8,
            );
            let mut drawn = 0usize;
            'tiles: for ty in y0..=y1 {
                for tx in x0..=x1 {
                    if drawn >= 64 {
                        break 'tiles;
                    }
                    drawn += 1;
                    let mx_w = -WEB_MERCATOR_HALF_WORLD + tx as f64 * tile_span;
                    let mx_e = mx_w + tile_span;
                    let my_n = WEB_MERCATOR_HALF_WORLD - ty as f64 * tile_span;
                    let my_s = my_n - tile_span;
                    let p_tl = self.viewport.to_screen(rect, mx_w, my_n);
                    let p_br = self.viewport.to_screen(rect, mx_e, my_s);
                    let trect = Rect::from_min_max(p_tl, p_br);
                    let key: TileKey = (self.basemap_url.clone(), z, tx, ty);
                    if let Some(tex) = self.tile_cache.textures.get(&key) {
                        painter.image(
                            tex.id(),
                            trect,
                            Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)),
                            tint,
                        );
                    } else {
                        let sub = if subs.is_empty() {
                            ["a", "b", "c"][(tx as usize + ty as usize) % 3]
                        } else {
                            subs[(tx as usize + ty as usize) % subs.len()]
                        };
                        let url = self
                            .basemap_url
                            .replace("{z}", &z.to_string())
                            .replace("{x}", &tx.to_string())
                            .replace("{y}", &ty.to_string())
                            .replace("{s}", sub);
                        self.tile_cache.request_tile(key, url, hdr_map.clone(), rt);
                    }
                }
            }
        }

        // Persistent wgpu GPU vector layer rendering (renders 130,000+ polygons smoothly!)
        let target_bb_for_scale = self.current_target_merc_bbox();
        let dpi_f = self.dpi_str.trim().parse::<f64>().unwrap_or(254.0).max(1.0);
        let out_w_mm = self.width_mm_str.trim().parse::<f64>().unwrap_or(1000.0).max(1.0);
        let out_w_px = (out_w_mm / 25.4 * dpi_f).max(1.0);
        let frame_screen_w_px = ((target_bb_for_scale[2] - target_bb_for_scale[0]).abs() * self.viewport.px_per_m).max(1.0);
        let preview_scale_ratio = frame_screen_w_px / out_w_px;
        let px_per_mm_preview = (dpi_f / 25.4) * preview_scale_ratio;

        let mut gpu_entries: Vec<GpuMapLayerEntry> = Vec::new();
        for (slot, entry) in self.ui_layers.iter().enumerate().rev() {
            if !entry.spec.visible {
                continue;
            }
            if let Some(cached) = self.gpu_layer_cache.get(&entry.spec.id) {
                if !cached.data.is_empty() {
                    gpu_entries.push(GpuMapLayerEntry {
                        slot,
                        data: Arc::clone(&cached.data),
                    });
                }
            }
        }
        if !gpu_entries.is_empty() {
            let callback = GpuMapCallback {
                canvas_id: 0x5052_494E_5401_u64,
                center_x: self.viewport.center_mx,
                center_y: self.viewport.center_my,
                scale: self.viewport.px_per_m,
                viewport: [rect.width(), rect.height()],
                layers: gpu_entries,
            };
            painter.add(gpu_map::make_gpu_map_shape(rect, callback));
        }

        // Draw CPU fallback (only for layers whose GPU buffer is still loading) + Chinese labels on top
        for entry in self.ui_layers.iter().rev() {
            if !entry.spec.visible {
                continue;
            }
            let has_gpu = self
                .gpu_layer_cache
                .get(&entry.spec.id)
                .is_some_and(|c| !c.data.is_empty());
            let alpha = (entry.spec.opacity.clamp(0.05, 1.0) * 215.0) as u8;
            let step = (entry.preview_geometries.len() / 2_500).max(1);
            let sym_stroke_mm = match &entry.spec.style.default_symbol {
                PrintSymbolSpec::Line { width_mm, .. } => *width_mm,
                PrintSymbolSpec::Polygon { stroke_width_mm, .. } => *stroke_width_mm,
                PrintSymbolSpec::Point { stroke_width_mm, .. } => *stroke_width_mm,
            };
            let preview_stroke_px = (sym_stroke_mm as f64 * px_per_mm_preview).clamp(0.6, 4.0) as f32;
            let mut placed_labels: Vec<Rect> = Vec::new();
            let label_field = if entry.spec.label.enabled {
                let f = entry.spec.label.field.trim();
                if f.is_empty() { None } else { Some(f) }
            } else {
                None
            };

            if has_gpu && label_field.is_none() {
                continue;
            }

            for (idx, geom) in entry.preview_geometries.iter().enumerate().step_by(step) {
                let props = entry.preview_properties.get(idx);
                if !has_gpu {
                    let base_col = resolve_preview_feature_color(&entry.spec.style, props);
                    let col = Color32::from_rgba_unmultiplied(
                        base_col.r(),
                        base_col.g(),
                        base_col.b(),
                        alpha,
                    );
                    draw_preview_geom_with_width(&painter, &self.viewport, rect, geom, col, preview_stroke_px);
                }

                if let (Some(lf), Some(p)) = (label_field, props) {
                    if placed_labels.len() < 120 {
                        if let Some(val) = p.get(lf) {
                            let text = match val {
                                Value::String(s) => s.clone(),
                                Value::Number(n) => n.to_string(),
                                Value::Bool(b) => b.to_string(),
                                _ => String::new(),
                            };
                            let text = text.trim();
                            if !text.is_empty() {
                                if let Some([mx, my]) = geom_anchor_merc(geom) {
                                    let sp = self.viewport.to_screen(rect, mx, my);
                                    if rect.contains(sp) {
                                        let est_w = (text.chars().count() as f32 * 9.5).max(18.0);
                                        let lrect = Rect::from_center_size(sp, vec2(est_w, 13.0));
                                        let overlaps = !entry.spec.label.allow_overlap
                                            && placed_labels.iter().any(|r| r.intersects(lrect));
                                        if !overlaps {
                                            let lcol = hex_to_color32(&entry.spec.label.color);
                                            let hcol = hex_to_color32(&entry.spec.label.halo_color);
                                            let font = FontId::proportional(10.0);
                                            for (dx, dy) in [(-1.0, 0.0), (1.0, 0.0), (0.0, -1.0), (0.0, 1.0)] {
                                                painter.text(
                                                    pos2(sp.x + dx, sp.y + dy),
                                                    egui::Align2::CENTER_CENTER,
                                                    text,
                                                    font.clone(),
                                                    hcol,
                                                );
                                            }
                                            painter.text(sp, egui::Align2::CENTER_CENTER, text, font, lcol);
                                            placed_labels.push(lrect);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        // Draw fittedBbox4326 dashed expanded coverage hint (when available & extended)
        if let Some(est) = &self.estimate {
            let [fx0, fy0, fx1, fy1] = est.fitted_extent_3857;
            if fx0.is_finite() && fx1 > fx0 && fy1 > fy0 {
                let f_tl = self.viewport.to_screen(rect, fx0, fy1);
                let f_br = self.viewport.to_screen(rect, fx1, fy0);
                let fitted_rect = Rect::from_min_max(f_tl, f_br);
                if fitted_rect.width() > 6.0 && fitted_rect.height() > 6.0 {
                    draw_dashed_rect_painter(
                        &painter,
                        fitted_rect,
                        Color32::from_rgb(0xFA, 0x8C, 0x16),
                    );
                    painter.text(
                        pos2(fitted_rect.left() + 4.0, fitted_rect.top() - 11.0),
                        egui::Align2::LEFT_CENTER,
                        "实际出图拓展覆盖区 (fittedBbox)",
                        FontId::proportional(9.5),
                        Color32::from_rgb(0xFA, 0x8C, 0x16),
                    );
                }
            }
        }

        // Compute current print frame rect (aspect-locked visually or from user bbox)
        let target_bb = self.current_target_merc_bbox();
        let p_tl = self.viewport.to_screen(rect, target_bb[0], target_bb[3]);
        let p_br = self.viewport.to_screen(rect, target_bb[2], target_bb[1]);
        let frame_rect = Rect::from_min_max(
            pos2(p_tl.x.min(p_br.x), p_tl.y.min(p_br.y)),
            pos2(p_tl.x.max(p_br.x), p_tl.y.max(p_br.y)),
        );

        let frame_col = if dark { BRAND_SKY_DARK } else { BRAND_SKY };
        painter.rect_filled(
            frame_rect,
            CornerRadius::ZERO,
            Color32::from_rgba_unmultiplied(frame_col.r(), frame_col.g(), frame_col.b(), 22),
        );
        painter.rect_stroke(
            frame_rect,
            CornerRadius::ZERO,
            Stroke::new(2.0_f32, frame_col),
            StrokeKind::Inside,
        );

        // Visual miniature guides inside print frame (reflecting marginMm & fine-tuned layout styling!)
        let margin_mm_val = self.margin_mm_str.trim().parse::<f64>().unwrap_or(12.0).max(0.0);
        let max_margin_px = (frame_rect.width().min(frame_rect.height()) * 0.25).max(0.0) as f32;
        let margin_px = ((margin_mm_val * px_per_mm_preview) as f32).clamp(2.0, max_margin_px.max(2.0));
        let inner_rect = frame_rect.shrink(margin_px);

        if self.layout.show_graticule && inner_rect.width() > 60.0 && inner_rect.height() > 60.0 {
            let gc = Color32::from_rgba_unmultiplied(frame_col.r(), frame_col.g(), frame_col.b(), 80);
            for i in 1..4 {
                let t = i as f32 / 4.0;
                let gx = inner_rect.left() + inner_rect.width() * t;
                let gy = inner_rect.top() + inner_rect.height() * t;
                painter.line_segment([pos2(gx, inner_rect.top()), pos2(gx, inner_rect.bottom())], Stroke::new(0.7_f32, gc));
                painter.line_segment([pos2(inner_rect.left(), gy), pos2(inner_rect.right(), gy)], Stroke::new(0.7_f32, gc));
            }
        }
        if self.layout.show_border && inner_rect.width() > 24.0 && inner_rect.height() > 24.0 {
            painter.rect_stroke(
                inner_rect,
                CornerRadius::ZERO,
                Stroke::new(
                    0.9_f32,
                    Color32::from_rgba_unmultiplied(frame_col.r(), frame_col.g(), frame_col.b(), 160),
                ),
                StrokeKind::Inside,
            );
        }
        if self.layout.show_title
            && (!self.title.trim().is_empty() || !self.subtitle.trim().is_empty())
            && inner_rect.height() > 48.0
        {
            let title_pt = (self.layout.title_font_size_pt * 0.62).clamp(7.0, 28.0);
            let sub_pt = (self.layout.subtitle_font_size_pt * 0.72).clamp(6.0, 18.0);
            let title_col = hex_to_color32(&self.layout.title_color);
            let sub_col = hex_to_color32(&self.layout.subtitle_color);
            let header_h = if !self.title.trim().is_empty() && !self.subtitle.trim().is_empty() {
                title_pt + sub_pt + 12.0
            } else {
                title_pt + 10.0
            };
            let hrect = Rect::from_min_max(
                inner_rect.left_top() + vec2(1.0, 1.0),
                pos2(inner_rect.right() - 1.0, inner_rect.top() + 1.0 + header_h),
            );
            painter.rect_filled(hrect, CornerRadius::same(2), Color32::from_rgba_unmultiplied(255, 255, 255, 224));
            if !self.title.trim().is_empty() {
                painter.text(
                    pos2(hrect.center().x, hrect.top() + 5.0 + title_pt * 0.5),
                    egui::Align2::CENTER_CENTER,
                    &self.title,
                    FontId::proportional(title_pt),
                    title_col,
                );
            }
            if !self.subtitle.trim().is_empty() {
                let sy = if self.title.trim().is_empty() {
                    hrect.center().y
                } else {
                    hrect.top() + 8.0 + title_pt + sub_pt * 0.5
                };
                painter.text(
                    pos2(hrect.center().x, sy),
                    egui::Align2::CENTER_CENTER,
                    &self.subtitle,
                    FontId::proportional(sub_pt),
                    sub_col,
                );
            }
        }
        if self.layout.show_north_arrow && inner_rect.width() > 60.0 && inner_rect.height() > 60.0 {
            let s = self.layout.north_arrow_scale.clamp(0.5, 2.5);
            let off = ((self.layout.north_arrow_offset_mm as f64 * px_per_mm_preview) as f32).max(4.0);
            let nw = 22.0 * s;
            let nh = 26.0 * s;
            let na_pos = match self.layout.north_arrow_position {
                NorthArrowPosition::TopLeft => pos2(inner_rect.left() + off + nw * 0.5, inner_rect.top() + off + nh * 0.5 + 16.0),
                NorthArrowPosition::TopRight => pos2(inner_rect.right() - off - nw * 0.5, inner_rect.top() + off + nh * 0.5 + 16.0),
            };
            let nrect = Rect::from_center_size(na_pos, vec2(nw, nh));
            painter.rect_filled(nrect, CornerRadius::same(3), Color32::from_rgba_unmultiplied(255, 255, 255, 215));
            painter.rect_stroke(nrect, CornerRadius::same(3), Stroke::new(0.8_f32, Color32::from_rgb(0x94, 0xA3, 0xB8)), StrokeKind::Inside);
            painter.text(pos2(na_pos.x, na_pos.y - 6.0 * s), egui::Align2::CENTER_CENTER, "N", FontId::proportional(8.5 * s), Color32::from_rgb(0x11, 0x18, 0x27));
            painter.text(pos2(na_pos.x, na_pos.y + 5.0 * s), egui::Align2::CENTER_CENTER, "↑", FontId::proportional(11.0 * s), Color32::from_rgb(0x11, 0x18, 0x27));
        }
        if self.layout.show_scale_bar && inner_rect.width() > 110.0 && inner_rect.height() > 60.0 {
            let s = self.layout.scale_bar_scale.clamp(0.5, 2.5);
            let off = ((self.layout.scale_bar_offset_mm as f64 * px_per_mm_preview) as f32).max(4.0);
            let sb_w = ((inner_rect.width() * 0.22).clamp(48.0, 96.0) * s).min(inner_rect.width() * 0.5);
            let sb_h = 14.0 * s;
            let sb_pos = match self.layout.scale_bar_position {
                ScaleBarPosition::BottomLeft => pos2(inner_rect.left() + off, inner_rect.bottom() - off - sb_h),
                ScaleBarPosition::BottomRight => pos2(inner_rect.right() - off - sb_w, inner_rect.bottom() - off - sb_h),
            };
            let srect = Rect::from_min_size(sb_pos, vec2(sb_w, sb_h));
            painter.rect_filled(srect, CornerRadius::same(2), Color32::from_rgba_unmultiplied(255, 255, 255, 215));
            let bar_y = srect.bottom() - 4.0 * s;
            painter.line_segment([pos2(srect.left() + 4.0, bar_y), pos2(srect.right() - 4.0, bar_y)], Stroke::new((2.0 * s).clamp(1.0, 4.0), Color32::from_rgb(0x11, 0x18, 0x27)));
            painter.text(pos2(srect.center().x, srect.top() + 5.0 * s), egui::Align2::CENTER_CENTER, "比例尺", FontId::proportional(7.5 * s), Color32::from_rgb(0x37, 0x41, 0x51));
        }
        if self.layout.show_legend && !self.ui_layers.is_empty() && inner_rect.width() > 110.0 && inner_rect.height() > 80.0 {
            let s = self.layout.legend_scale.clamp(0.5, 2.5);
            let off = ((self.layout.legend_offset_mm as f64 * px_per_mm_preview) as f32).max(4.0);
            // Collect legend items expanding categorized / graduated rules!
            let mut legend_items: Vec<(Color32, String)> = Vec::new();
            let mut overflow_count = 0usize;
            const MAX_LEGEND_ITEMS: usize = 12;
            for entry in self.ui_layers.iter().filter(|l| l.spec.visible) {
                if !entry.spec.style.rules.is_empty() {
                    for rule in &entry.spec.style.rules {
                        if legend_items.len() >= MAX_LEGEND_ITEMS {
                            overflow_count += 1;
                            continue;
                        }
                        let swatch = hex_to_color32(symbol_primary_color(&rule.symbol));
                        let raw_lbl = if !rule.label.trim().is_empty() {
                            rule.label.trim().to_string()
                        } else if let Some(v) = &rule.value {
                            match v {
                                Value::String(st) => st.clone(),
                                Value::Number(n) => n.to_string(),
                                Value::Bool(b) => b.to_string(),
                                other => other.to_string(),
                            }
                        } else if let (Some(lo), Some(hi)) = (rule.min, rule.max) {
                            format!("{lo} ~ {hi}")
                        } else {
                            entry.spec.name.clone()
                        };
                        let short_lbl: String = raw_lbl.chars().take(12).collect();
                        legend_items.push((swatch, short_lbl));
                    }
                } else {
                    if legend_items.len() >= MAX_LEGEND_ITEMS {
                        overflow_count += 1;
                        continue;
                    }
                    let swatch = hex_to_color32(symbol_primary_color(&entry.spec.style.default_symbol));
                    let short_name: String = entry.spec.name.chars().take(12).collect();
                    legend_items.push((swatch, short_name));
                }
            }
            if !legend_items.is_empty() {
                let row_h = 11.5_f32 * s;
                let extra_row = if overflow_count > 0 { 1.0 } else { 0.0 };
                let lw = 104.0_f32 * s;
                let lh = (16.0 * s + (legend_items.len() as f32 + extra_row) * row_h)
                    .min((inner_rect.height() - 42.0).max(36.0));
                let max_visible_rows = (((lh - 16.0 * s) / row_h).floor() as usize).max(1);
                let lpos = match self.layout.legend_position {
                    CornerPosition::TopLeft => pos2(inner_rect.left() + off, inner_rect.top() + off + 24.0),
                    CornerPosition::TopRight => pos2(inner_rect.right() - off - lw, inner_rect.top() + off + 24.0),
                    CornerPosition::BottomLeft => pos2(inner_rect.left() + off, inner_rect.bottom() - off - lh - 18.0 * s),
                    CornerPosition::BottomRight => pos2(inner_rect.right() - off - lw, inner_rect.bottom() - off - lh - 18.0 * s),
                };
                let lrect = Rect::from_min_size(lpos, vec2(lw, lh));
                painter.rect_filled(lrect, CornerRadius::same(3), Color32::from_rgba_unmultiplied(255, 255, 255, 228));
                painter.rect_stroke(lrect, CornerRadius::same(3), Stroke::new(0.8_f32, Color32::from_rgb(0xCB, 0xD5, 0xE1)), StrokeKind::Inside);
                painter.text(pos2(lrect.left() + 6.0 * s, lrect.top() + 8.0 * s), egui::Align2::LEFT_CENTER, "图例", FontId::proportional(8.5 * s), Color32::from_rgb(0x11, 0x18, 0x27));
                for (li, (swatch, lbl)) in legend_items.iter().take(max_visible_rows).enumerate() {
                    let ry = lrect.top() + 19.0 * s + li as f32 * row_h;
                    painter.rect_filled(Rect::from_center_size(pos2(lrect.left() + 11.0 * s, ry), vec2(8.0 * s, 6.0 * s)), CornerRadius::same(1), *swatch);
                    painter.text(pos2(lrect.left() + 19.0 * s, ry), egui::Align2::LEFT_CENTER, lbl, FontId::proportional(7.5 * s), Color32::from_rgb(0x37, 0x41, 0x51));
                }
                if overflow_count > 0 && max_visible_rows < legend_items.len() + 1 {
                    let total_more = overflow_count + legend_items.len().saturating_sub(max_visible_rows);
                    let ry = lrect.bottom() - 6.0 * s;
                    painter.text(pos2(lrect.left() + 6.0 * s, ry), egui::Align2::LEFT_CENTER, format!("…共 +{total_more} 项"), FontId::proportional(7.0 * s), Color32::from_rgb(0x6B, 0x72, 0x80));
                }
            }
        }

        // Corner handles for aspect-locked resizing
        let handles = [
            (frame_rect.left_top(), FrameDragMode::ResizeNW),
            (frame_rect.right_top(), FrameDragMode::ResizeNE),
            (frame_rect.left_bottom(), FrameDragMode::ResizeSW),
            (frame_rect.right_bottom(), FrameDragMode::ResizeSE),
        ];
        for (hp, _) in &handles {
            let hr = Rect::from_center_size(*hp, vec2(8.0, 8.0));
            painter.rect_filled(hr, CornerRadius::same(2), Color32::WHITE);
            painter.rect_stroke(
                hr,
                CornerRadius::same(2),
                Stroke::new(1.5_f32, frame_col),
                StrokeKind::Inside,
            );
        }

        // Canvas interactions: wheel zoom + drag frame/handles/map
        if let Some(hover) = resp.hover_pos() {
            if resp.hovered() {
                let scroll = ui.input_mut(|i| {
                    let dy = i.smooth_scroll_delta.y;
                    if dy != 0.0 || i.raw_scroll_delta.y != 0.0 {
                        i.smooth_scroll_delta = Vec2::ZERO;
                        i.raw_scroll_delta = Vec2::ZERO;
                    }
                    dy
                });
                if scroll != 0.0 {
                    let before = self.viewport.to_merc(rect, hover);
                    let factor = (1.0 + scroll as f64 * 0.0025).clamp(0.7, 1.4);
                    self.viewport.px_per_m = (self.viewport.px_per_m * factor).clamp(1e-7, 100.0);
                    let after = self.viewport.to_merc(rect, hover);
                    self.viewport.center_mx += before[0] - after[0];
                    self.viewport.center_my += before[1] - after[1];
                }
            }
        }

        if resp.drag_started() {
            if let Some(pos) = resp.interact_pointer_pos() {
                let mut hit_mode = None;
                for (hp, mode) in &handles {
                    if hp.distance(pos) <= 10.0 {
                        hit_mode = Some(*mode);
                        break;
                    }
                }
                if hit_mode.is_none() && frame_rect.contains(pos) {
                    hit_mode = Some(FrameDragMode::MoveFrame);
                }
                self.viewport.drag_mode = Some(hit_mode.unwrap_or(FrameDragMode::PanMap));
            }
        }
        if resp.dragged() {
            let delta = resp.drag_delta();
            if delta != Vec2::ZERO {
                let dx_m = delta.x as f64 / self.viewport.px_per_m;
                let dy_m = -delta.y as f64 / self.viewport.px_per_m;
                match self.viewport.drag_mode {
                    Some(FrameDragMode::PanMap) | None => {
                        self.viewport.center_mx -= dx_m;
                        self.viewport.center_my -= dy_m;
                    }
                    Some(FrameDragMode::MoveFrame) => {
                        let [x0, y0, x1, y1] = target_bb;
                        self.set_bbox_from_merc([x0 + dx_m, y0 + dy_m, x1 + dx_m, y1 + dy_m]);
                        if self.extent_mode == ExtentMode::CenterScale {
                            self.sync_center_scale_from_bbox();
                        }
                    }
                    Some(mode) => {
                        // Aspect-locked resize around opposite corner using paper widthMm:heightMm
                        let w_mm = self
                            .width_mm_str
                            .trim()
                            .parse::<f64>()
                            .unwrap_or(1000.0)
                            .max(10.0);
                        let h_mm = self
                            .height_mm_str
                            .trim()
                            .parse::<f64>()
                            .unwrap_or(1000.0)
                            .max(10.0);
                        let aspect = w_mm / h_mm;
                        let [x0, y0, x1, y1] = target_bb;
                        let pointer_m = resp
                            .interact_pointer_pos()
                            .map(|p| self.viewport.to_merc(rect, p))
                            .unwrap_or([x1, y1]);
                        let min_span = 50.0_f64;
                        let new_bb = match mode {
                            FrameDragMode::ResizeSE => {
                                let w_m = (pointer_m[0] - x0).max(min_span);
                                let h_m = (w_m / aspect).max(min_span);
                                [x0, y1 - h_m, x0 + w_m, y1]
                            }
                            FrameDragMode::ResizeNE => {
                                let w_m = (pointer_m[0] - x0).max(min_span);
                                let h_m = (w_m / aspect).max(min_span);
                                [x0, y0, x0 + w_m, y0 + h_m]
                            }
                            FrameDragMode::ResizeSW => {
                                let w_m = (x1 - pointer_m[0]).max(min_span);
                                let h_m = (w_m / aspect).max(min_span);
                                [x1 - w_m, y1 - h_m, x1, y1]
                            }
                            FrameDragMode::ResizeNW => {
                                let w_m = (x1 - pointer_m[0]).max(min_span);
                                let h_m = (w_m / aspect).max(min_span);
                                [x1 - w_m, y0, x1, y0 + h_m]
                            }
                            _ => target_bb,
                        };
                        self.set_bbox_from_merc(new_bb);
                        if self.extent_mode == ExtentMode::CenterScale {
                            self.sync_center_scale_from_bbox();
                        }
                    }
                }
            }
        }
        if resp.drag_stopped() {
            self.viewport.drag_mode = None;
        }

        // Border around framing canvas
        painter.rect_stroke(
            rect,
            CornerRadius::same(6),
            Stroke::new(1.0_f32, pal.border),
            StrokeKind::Inside,
        );
    }

    // -----------------------------------------------------------------------
    // Estimate Summary Card
    // -----------------------------------------------------------------------

    fn render_estimate_card(&mut self, ui: &mut Ui, w: f32, dark: bool) {
        let pal = AntPalette::for_theme(dark);
        section_card(ui, w, "后台出图预估摘要", dark, |ui, cw| {
            let Some(est) = self.estimate.clone() else {
                ui.label(RichText::new("正在计算预估…").size(11.5).color(pal.text_muted));
                return;
            };

            egui::Grid::new("mp_estimate_grid")
                .num_columns(4)
                .spacing([12.0, 5.0])
                .show(ui, |ui| {
                    ui.label(RichText::new("输出像素").size(11.0).color(pal.text_muted));
                    ui.label(
                        RichText::new(format!(
                            "{} × {} px",
                            format_thousands_u64(est.width_px as u64),
                            format_thousands_u64(est.height_px as u64)
                        ))
                        .strong()
                        .size(11.5)
                        .color(pal.text),
                    );
                    ui.label(RichText::new("有效绘图区").size(11.0).color(pal.text_muted));
                    ui.label(
                        RichText::new(format!(
                            "{} × {} px",
                            format_thousands_u64(est.map_width_px as u64),
                            format_thousands_u64(est.map_height_px as u64)
                        ))
                        .size(11.5)
                        .color(pal.text),
                    );
                    ui.end_row();

                    ui.label(RichText::new("底图层级 z").size(11.0).color(pal.text_muted));
                    let z_txt = match (est.resolved_zoom, est.ideal_zoom) {
                        (Some(z), Some(iz)) => format!("z={z} (理想 {iz:.2})"),
                        (Some(z), None) => format!("z={z}"),
                        _ => "未启用底图".into(),
                    };
                    ui.label(RichText::new(z_txt).size(11.5).color(pal.text));
                    ui.label(RichText::new("预计瓦片数").size(11.0).color(pal.text_muted));
                    ui.label(
                        RichText::new(if est.tiles_total > 0 {
                            format!(
                                "{} 张 ({} × {})",
                                format_thousands_u64(est.tiles_total as u64),
                                est.tiles_x,
                                est.tiles_y
                            )
                        } else {
                            "0 张".into()
                        })
                        .size(11.5)
                        .color(pal.text),
                    );
                    ui.end_row();

                    ui.label(RichText::new("峰值内存").size(11.0).color(pal.text_muted));
                    ui.label(
                        RichText::new(format!("~{} MiB", est.estimated_peak_memory_mib))
                            .strong()
                            .size(11.5)
                            .color(if est.estimated_peak_memory_mib <= 256 {
                                BRAND_EMERALD
                            } else {
                                BRAND_WARN
                            }),
                    );
                    ui.label(RichText::new("预计体积").size(11.0).color(pal.text_muted));
                    ui.label(
                        RichText::new(format!(
                            "{} ~ {}",
                            format_bytes(est.estimated_file_size_min_bytes),
                            format_bytes(est.estimated_file_size_max_bytes)
                        ))
                        .size(11.5)
                        .color(pal.text),
                    );
                    ui.end_row();

                    if let Some(avail) = est.available_disk_bytes {
                        ui.label(RichText::new("可用磁盘").size(11.0).color(pal.text_muted));
                        ui.label(RichText::new(format_bytes(avail)).size(11.5).color(pal.text));
                        ui.label(RichText::new("扩展范围").size(11.0).color(pal.text_muted));
                        let [w4, s4, e4, n4] = est.fitted_bbox_4326;
                        ui.add_sized(
                            vec2((cw * 0.35).max(110.0), 16.0),
                            egui::Label::new(
                                RichText::new(format!("{w4:.3},{s4:.3} ~ {e4:.3},{n4:.3}"))
                                    .size(10.5)
                                    .color(pal.text_muted),
                            )
                            .truncate(),
                        );
                        ui.end_row();
                    }
                });

            let errors: Vec<_> = est
                .issues
                .iter()
                .filter(|i| i.severity == PrintIssueSeverity::Error)
                .collect();
            let warnings: Vec<_> = est
                .issues
                .iter()
                .filter(|i| i.severity == PrintIssueSeverity::Warning)
                .collect();

            if !errors.is_empty() {
                ui.add_space(6.0);
                for err in errors {
                    antd_alert(
                        ui,
                        AlertKind::Danger,
                        &format!("[{}] {}", err.code, err.message),
                        dark,
                    );
                }
            }
            if !warnings.is_empty() {
                ui.add_space(6.0);
                for warn in &warnings {
                    antd_alert(
                        ui,
                        AlertKind::Warning,
                        &format!("[{}] {}", warn.code, warn.message),
                        dark,
                    );
                }
                ui.add_space(4.0);
                antd_checkbox(
                    ui,
                    &mut self.risk_confirmed,
                    "我已确认上述风险告警并继续出图",
                    dark,
                );
            }
        });
    }

    // -----------------------------------------------------------------------
    // Background Progress & Result Card
    // -----------------------------------------------------------------------

    fn render_progress_card(
        &mut self,
        ui: &mut Ui,
        w: f32,
        dark: bool,
        action: &mut PrintLayoutModalAction,
    ) {
        let Some(ev) = self.last_progress.clone() else {
            return;
        };
        let pal = AntPalette::for_theme(dark);
        section_card(ui, w, "后台出图任务状态", dark, |ui, _cw| {
            let pct = (ev.progress.clamp(0.0, 1.0) * 100.0).round();
            let elapsed = self
                .job_started_at
                .map(|t| t.elapsed().as_secs_f32())
                .unwrap_or(0.0);

            ui.horizontal(|ui| {
                let status_lbl = match ev.status {
                    PrintJobStatus::Queued => "排队中",
                    PrintJobStatus::Validating => "校验规格",
                    PrintJobStatus::FetchingTiles => "下载底图瓦片",
                    PrintJobStatus::LoadingLayers => "加载矢量图层",
                    PrintJobStatus::Rendering => "条带流式渲染",
                    PrintJobStatus::Finalizing => "封装写出",
                    PrintJobStatus::Completed => "出图完成",
                    PrintJobStatus::Failed => "出图失败",
                    PrintJobStatus::Cancelled => "已取消",
                };
                ui.label(RichText::new(status_lbl).strong().size(12.0).color(pal.text));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        RichText::new(format!("{pct:.0}% · {elapsed:.1}s"))
                            .size(11.0)
                            .color(pal.text_muted),
                    );
                });
            });

            let prev_extreme = ui.visuals().extreme_bg_color;
            ui.visuals_mut().extreme_bg_color = if dark {
                Color32::from_rgb(0x33, 0x3A, 0x47)
            } else {
                Color32::from_rgb(0xE2, 0xE8, 0xF0)
            };
            let bar_col = if dark { BRAND_SKY_DARK } else { BRAND_SKY };
            ui.add(
                egui::ProgressBar::new(ev.progress.clamp(0.0, 1.0))
                    .desired_height(10.0)
                    .corner_radius(CornerRadius::same(5))
                    .fill(bar_col)
                    .animate(self.job_running),
            );
            ui.visuals_mut().extreme_bg_color = prev_extreme;

            if ev.tiles_total > 0 || ev.bands_total > 0 {
                ui.label(
                    RichText::new(format!(
                        "瓦片: {}/{} (失败 {}) · 条带: {}/{}",
                        ev.tiles_done,
                        ev.tiles_total,
                        ev.failed_tiles,
                        ev.bands_done,
                        ev.bands_total
                    ))
                    .size(11.0)
                    .color(pal.text_muted),
                );
            }

            if !ev.message.is_empty() {
                ui.label(RichText::new(&ev.message).size(11.5).color(pal.text));
            }
            for warn in &ev.warnings {
                antd_alert(ui, AlertKind::Warning, warn, dark);
            }
            if let Some(err) = &ev.error {
                antd_alert(ui, AlertKind::Danger, err, dark);
            }

            if ev.status == PrintJobStatus::Completed {
                if let Some(out_path) = &ev.output_path {
                    let size_txt = ev
                        .output_bytes
                        .map(format_bytes)
                        .unwrap_or_else(|| "未知".into());
                    let dur_txt = ev
                        .duration_ms
                        .map(|ms| format!("{:.2}s", ms as f64 / 1000.0))
                        .unwrap_or_else(|| format!("{elapsed:.2}s"));
                    antd_alert(
                        ui,
                        AlertKind::Success,
                        &format!(
                            "已导出：{out_path}（大小 {size_txt}，耗时 {dur_txt}，跳过无效几何 {}）",
                            ev.skipped_geometries
                        ),
                        dark,
                    );
                    ui.horizontal(|ui| {
                        if antd_button(ui, "打开文件", Some(Icon::Play), BtnKind::Primary, dark)
                            .clicked()
                        {
                            if let Err(e) = open_output_file(out_path) {
                                *action = PrintLayoutModalAction::Toast {
                                    is_error: true,
                                    message: format!("打开文件失败：{e}"),
                                };
                            }
                        }
                        if antd_button(
                            ui,
                            "打开所在目录",
                            Some(Icon::FolderOpen),
                            BtnKind::Default,
                            dark,
                        )
                        .clicked()
                        {
                            if let Err(e) = reveal_output_in_folder(out_path) {
                                *action = PrintLayoutModalAction::Toast {
                                    is_error: true,
                                    message: format!("打开目录失败：{e}"),
                                };
                            }
                        }
                    });
                }
            }
        });
    }
}

// ---------------------------------------------------------------------------
// Reusable UI helpers
// ---------------------------------------------------------------------------

fn section_card(
    ui: &mut Ui,
    width: f32,
    title: &str,
    dark: bool,
    add_body: impl FnOnce(&mut Ui, f32),
) {
    let pal = AntPalette::for_theme(dark);
    egui::Frame::new()
        .fill(pal.surface)
        .stroke(Stroke::new(1.0_f32, pal.border))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::same(12))
        .show(ui, |ui| {
            let cw = (width - 26.0).max(180.0);
            ui.set_width(cw);
            ui.spacing_mut().item_spacing.y = 6.0;
            ui.label(RichText::new(title).strong().size(12.5).color(pal.text));
            add_body(ui, cw);
        });
}

fn corner_label(pos: CornerPosition) -> &'static str {
    match pos {
        CornerPosition::TopLeft => "左上 (top-left)",
        CornerPosition::TopRight => "右上 (top-right)",
        CornerPosition::BottomLeft => "左下 (bottom-left)",
        CornerPosition::BottomRight => "右下 (bottom-right)",
    }
}

fn antd_slider_f32(
    ui: &mut Ui,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    width: f32,
    dark: bool,
) -> egui::Response {
    let min = *range.start();
    let max = *range.end();
    let span = (max - min).max(1e-6);
    let desired_h = 22.0_f32;
    let (rect, mut resp) = ui.allocate_exact_size(vec2(width.max(80.0), desired_h), Sense::click_and_drag());
    let track_pad = 7.0_f32;
    let track_x0 = rect.left() + track_pad;
    let track_x1 = rect.right() - track_pad;
    let track_w = (track_x1 - track_x0).max(1.0);
    let track_y = rect.center().y;

    if (resp.clicked() || resp.dragged()) && rect.width() > 0.0 {
        if let Some(pos) = resp.interact_pointer_pos() {
            let t = ((pos.x - track_x0) / track_w).clamp(0.0, 1.0);
            *value = min + t * span;
            resp.mark_changed();
        }
    }

    let t = ((*value - min) / span).clamp(0.0, 1.0);
    let thumb_x = track_x0 + t * track_w;

    let rail_col = if dark {
        Color32::from_rgb(0x3F, 0x46, 0x54)
    } else {
        Color32::from_rgb(0xDC, 0xE2, 0xEA)
    };
    let active_col = if dark { BRAND_SKY_DARK } else { BRAND_SKY };
    let rail_h = 5.0_f32;

    let rail_rect = Rect::from_min_max(
        pos2(track_x0, track_y - rail_h * 0.5),
        pos2(track_x1, track_y + rail_h * 0.5),
    );
    ui.painter().rect_filled(rail_rect, CornerRadius::same(3), rail_col);

    let fill_rect = Rect::from_min_max(
        pos2(track_x0, track_y - rail_h * 0.5),
        pos2(thumb_x.max(track_x0), track_y + rail_h * 0.5),
    );
    ui.painter().rect_filled(fill_rect, CornerRadius::same(3), active_col);

    let thumb_r = if resp.hovered() || resp.dragged() { 7.0 } else { 6.0 };
    if resp.hovered() || resp.dragged() {
        ui.painter().circle_filled(
            pos2(thumb_x, track_y),
            thumb_r + 3.0,
            Color32::from_rgba_unmultiplied(active_col.r(), active_col.g(), active_col.b(), 40),
        );
    }
    ui.painter().circle_filled(pos2(thumb_x, track_y), thumb_r, Color32::WHITE);
    ui.painter().circle_stroke(pos2(thumb_x, track_y), thumb_r, Stroke::new(2.0_f32, active_col));

    resp
}

fn antd_slider_u8(
    ui: &mut Ui,
    value: &mut u8,
    range: std::ops::RangeInclusive<u8>,
    width: f32,
    dark: bool,
) -> egui::Response {
    let mut f = *value as f32;
    let resp = antd_slider_f32(ui, &mut f, (*range.start() as f32)..=(*range.end() as f32), width, dark);
    if resp.changed() {
        *value = f.round().clamp(*range.start() as f32, *range.end() as f32) as u8;
    }
    resp
}

fn color_chip_and_hex(
    ui: &mut Ui,
    id_salt: impl Hash,
    hex_str: &mut String,
    dark: bool,
) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        let mut c32 = hex_to_color32(hex_str);
        if egui::color_picker::color_edit_button_srgba(
            ui,
            &mut c32,
            egui::color_picker::Alpha::OnlyBlend,
        )
        .changed()
        {
            *hex_str = color32_to_hex(c32);
            changed = true;
        }
        let resp = ui.push_id(id_salt, |ui| {
            antd_input(ui, hex_str, "#1677ff", 82.0, false, dark)
        });
        if resp.inner.changed() {
            changed = true;
        }
    });
    changed
}

fn render_symbol_editor(
    ui: &mut Ui,
    id_salt: impl Hash + Copy,
    sym: &mut PrintSymbolSpec,
    dash_text: &mut String,
    cw: f32,
    dark: bool,
) {
    let half = ((cw - 14.0) * 0.5).max(110.0);
    match sym {
        PrintSymbolSpec::Point {
            shape,
            icon_path,
            size_mm,
            rotation_deg,
            color,
            stroke_color,
            stroke_width_mm,
        } => {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    antd_field_label(ui, "点符号形态 (6 种内置)", false, dark);
                    let sh_lbl = match shape {
                        PointShape::Circle => "圆形 (circle)",
                        PointShape::Square => "方形 (square)",
                        PointShape::Diamond => "菱形 (diamond)",
                        PointShape::Triangle => "三角形 (triangle)",
                        PointShape::Star => "星形 (star)",
                        PointShape::Cross => "十字 (cross)",
                    };
                    antd_select(ui, (id_salt, "pt_shape"), sh_lbl, half, dark, |ui| {
                        for (s, lbl) in [
                            (PointShape::Circle, "圆形 (circle)"),
                            (PointShape::Square, "方形 (square)"),
                            (PointShape::Diamond, "菱形 (diamond)"),
                            (PointShape::Triangle, "三角形 (triangle)"),
                            (PointShape::Star, "星形 (star)"),
                            (PointShape::Cross, "十字 (cross)"),
                        ] {
                            ui.selectable_value(shape, s, lbl);
                        }
                    });
                });
                ui.add_space(10.0);
                ui.vertical(|ui| {
                    antd_field_label(ui, "大小 (mm) / 旋转 (°)", false, dark);
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::DragValue::new(size_mm)
                                .range(0.5..=50.0)
                                .speed(0.1)
                                .suffix(" mm"),
                        );
                        ui.add(
                            egui::DragValue::new(rotation_deg)
                                .range(-360.0..=360.0)
                                .speed(1.0)
                                .suffix("°"),
                        );
                    });
                });
            });

            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    antd_field_label(ui, "填充色", false, dark);
                    color_chip_and_hex(ui, (id_salt, "pt_fill"), color, dark);
                });
                ui.add_space(10.0);
                ui.vertical(|ui| {
                    antd_field_label(ui, "描边色", false, dark);
                    color_chip_and_hex(ui, (id_salt, "pt_stroke"), stroke_color, dark);
                });
                ui.add_space(10.0);
                ui.vertical(|ui| {
                    antd_field_label(ui, "描边宽 (mm)", false, dark);
                    ui.add(
                        egui::DragValue::new(stroke_width_mm)
                            .range(0.0..=10.0)
                            .speed(0.05)
                            .suffix(" mm"),
                    );
                });
            });

            // Custom PNG / SVG icon
            let mut icon_buf = icon_path.clone().unwrap_or_default();
            let icon_missing = !icon_buf.trim().is_empty() && !Path::new(icon_buf.trim()).exists();
            antd_field_label(ui, "自定义图标 (PNG / SVG，留空使用内置形态)", false, dark);
            ui.horizontal(|ui| {
                if antd_input(
                    ui,
                    &mut icon_buf,
                    "可选 .png / .svg 图标路径",
                    (cw - 146.0).max(110.0),
                    false,
                    dark,
                )
                .changed()
                {
                    *icon_path = if icon_buf.trim().is_empty() {
                        None
                    } else {
                        Some(icon_buf.clone())
                    };
                }
                if antd_button(
                    ui,
                    if icon_missing { "重新定位" } else { "选择图标" },
                    Some(Icon::FolderOpen),
                    if icon_missing {
                        BtnKind::Danger
                    } else {
                        BtnKind::Default
                    },
                    dark,
                )
                .clicked()
                {
                    if let Some(p) = rfd::FileDialog::new()
                        .add_filter("图标 (PNG / SVG)", &["png", "svg"])
                        .pick_file()
                    {
                        *icon_path = Some(p.display().to_string());
                    }
                }
                if icon_path.is_some()
                    && antd_button(ui, "清除", None, BtnKind::Ghost, dark).clicked()
                {
                    *icon_path = None;
                }
            });
            if icon_missing {
                ui.label(
                    RichText::new("⚠ 图标文件不存在，请重新定位或清除。")
                        .size(10.5)
                        .color(BRAND_DANGER),
                );
            }
        }
        PrintSymbolSpec::Line {
            color,
            width_mm,
            dash_array_mm,
            line_cap,
            line_join,
        } => {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    antd_field_label(ui, "线颜色", false, dark);
                    color_chip_and_hex(ui, (id_salt, "ln_col"), color, dark);
                });
                ui.add_space(10.0);
                ui.vertical(|ui| {
                    antd_field_label(ui, "线宽 (mm)", false, dark);
                    ui.add(
                        egui::DragValue::new(width_mm)
                            .range(0.05..=20.0)
                            .speed(0.05)
                            .suffix(" mm"),
                    );
                });
                ui.add_space(10.0);
                ui.vertical(|ui| {
                    antd_field_label(ui, "端点 / 拐角", false, dark);
                    ui.horizontal(|ui| {
                        let cap_lbl = match line_cap {
                            LineCapStyle::Butt => "平头",
                            LineCapStyle::Round => "圆头",
                            LineCapStyle::Square => "方头",
                        };
                        antd_select(ui, (id_salt, "ln_cap"), cap_lbl, 64.0, dark, |ui| {
                            ui.selectable_value(line_cap, LineCapStyle::Round, "圆头");
                            ui.selectable_value(line_cap, LineCapStyle::Butt, "平头");
                            ui.selectable_value(line_cap, LineCapStyle::Square, "方头");
                        });
                        let join_lbl = match line_join {
                            LineJoinStyle::Miter => "尖角",
                            LineJoinStyle::Round => "圆角",
                            LineJoinStyle::Bevel => "斜角",
                        };
                        antd_select(ui, (id_salt, "ln_join"), join_lbl, 64.0, dark, |ui| {
                            ui.selectable_value(line_join, LineJoinStyle::Round, "圆角");
                            ui.selectable_value(line_join, LineJoinStyle::Miter, "尖角");
                            ui.selectable_value(line_join, LineJoinStyle::Bevel, "斜角");
                        });
                    });
                });
            });
            ui.horizontal(|ui| {
                antd_field_label(ui, "虚线模式 (mm)", false, dark);
                if antd_input(ui, dash_text, "空为实线，如 3, 2", 140.0, false, dark).changed() {
                    *dash_array_mm = parse_dash_text(dash_text);
                }
                for (lbl, arr) in [
                    ("实线", &[][..]),
                    ("虚线", &[3.0, 2.0][..]),
                    ("点线", &[1.0, 1.5][..]),
                    ("点划", &[4.0, 1.5, 1.0, 1.5][..]),
                ] {
                    if antd_button(ui, lbl, None, BtnKind::Ghost, dark).clicked() {
                        *dash_array_mm = arr.to_vec();
                        *dash_text = arr
                            .iter()
                            .map(|v| format!("{v}"))
                            .collect::<Vec<_>>()
                            .join(", ");
                    }
                }
            });
        }
        PrintSymbolSpec::Polygon {
            fill_color,
            fill_opacity,
            stroke_color,
            stroke_width_mm,
            dash_array_mm,
        } => {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    antd_field_label(ui, "填充色", false, dark);
                    color_chip_and_hex(ui, (id_salt, "pg_fill"), fill_color, dark);
                });
                ui.add_space(10.0);
                ui.vertical(|ui| {
                    antd_field_label(
                        ui,
                        &format!("填充透明度 ({:.0}%)", *fill_opacity * 100.0),
                        false,
                        dark,
                    );
                    antd_slider_f32(ui, fill_opacity, 0.0..=1.0, 150.0, dark);
                });
            });
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    antd_field_label(ui, "边界描边色", false, dark);
                    color_chip_and_hex(ui, (id_salt, "pg_stroke"), stroke_color, dark);
                });
                ui.add_space(10.0);
                ui.vertical(|ui| {
                    antd_field_label(ui, "描边线宽 (mm)", false, dark);
                    ui.add(
                        egui::DragValue::new(stroke_width_mm)
                            .range(0.0..=10.0)
                            .speed(0.05)
                            .suffix(" mm"),
                    );
                });
                ui.add_space(10.0);
                ui.vertical(|ui| {
                    antd_field_label(ui, "描边虚线 (mm)", false, dark);
                    if antd_input(ui, dash_text, "空为实线", 110.0, false, dark).changed() {
                        *dash_array_mm = parse_dash_text(dash_text);
                    }
                });
            });
        }
    }
}

fn default_symbol_for_kind(kind: SymbolGeomKind, color_override: Option<Color32>) -> PrintSymbolSpec {
    let hex = color_override
        .map(color32_to_hex)
        .unwrap_or_else(|| "#1677ff".to_string());
    match kind {
        SymbolGeomKind::Point => PrintSymbolSpec::Point {
            shape: PointShape::Circle,
            icon_path: None,
            size_mm: 4.0,
            rotation_deg: 0.0,
            color: hex,
            stroke_color: "#ffffff".into(),
            stroke_width_mm: 0.4,
        },
        SymbolGeomKind::Line => PrintSymbolSpec::Line {
            color: hex,
            width_mm: 0.25,
            dash_array_mm: Vec::new(),
            line_cap: LineCapStyle::Round,
            line_join: LineJoinStyle::Round,
        },
        SymbolGeomKind::Polygon => PrintSymbolSpec::Polygon {
            fill_color: hex,
            fill_opacity: 0.35,
            stroke_color: "#0958d9".into(),
            stroke_width_mm: 0.15,
            dash_array_mm: Vec::new(),
        },
    }
}

fn symbol_primary_color(sym: &PrintSymbolSpec) -> &str {
    match sym {
        PrintSymbolSpec::Point { color, .. } => color,
        PrintSymbolSpec::Line { color, .. } => color,
        PrintSymbolSpec::Polygon { fill_color, .. } => fill_color,
    }
}

fn symbol_with_primary_color(sym: &PrintSymbolSpec, new_hex: &str) -> PrintSymbolSpec {
    let mut cloned = sym.clone();
    match &mut cloned {
        PrintSymbolSpec::Point { color, .. } => *color = new_hex.to_string(),
        PrintSymbolSpec::Line { color, .. } => *color = new_hex.to_string(),
        PrintSymbolSpec::Polygon { fill_color, .. } => *fill_color = new_hex.to_string(),
    }
    cloned
}

fn json_scalar_to_string(v: &Value) -> String {
    match v {
        Value::Null => "null".into(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn parse_scalar_value(s: &str) -> Value {
    let t = s.trim();
    if t.eq_ignore_ascii_case("null") {
        Value::Null
    } else if t.eq_ignore_ascii_case("true") {
        Value::Bool(true)
    } else if t.eq_ignore_ascii_case("false") {
        Value::Bool(false)
    } else if let Ok(i) = t.parse::<i64>() {
        Value::Number(i.into())
    } else if let Ok(f) = t.parse::<f64>() {
        serde_json::Number::from_f64(f)
            .map(Value::Number)
            .unwrap_or_else(|| Value::String(s.to_string()))
    } else {
        Value::String(s.to_string())
    }
}

fn scan_geojson_properties_for_rules(
    source: &PrintLayerSource,
    max_samples: usize,
) -> Vec<Map<String, Value>> {
    use std::io::BufRead;
    let path = match source {
        PrintLayerSource::GeojsonFile { path, .. }
        | PrintLayerSource::LocalFile { path, .. } => Path::new(path.trim()),
        PrintLayerSource::InlineGeojson { .. } => return Vec::new(),
    };
    if !path.is_file() {
        return Vec::new();
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    let Ok(file) = std::fs::File::open(path) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    if ext == "geojsonl" || ext == "geojsonseq" || ext == "ndjson" {
        for line in std::io::BufReader::new(file).lines().map_while(Result::ok) {
            let trimmed = line.trim().trim_start_matches('\u{1e}');
            if trimmed.is_empty() {
                continue;
            }
            if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
                if let Some(p) = val.get("properties").and_then(|v| v.as_object()) {
                    out.push(p.clone());
                    if out.len() >= max_samples {
                        break;
                    }
                }
            }
        }
    } else if ext == "geojson" || ext == "json" {
        if let Ok(meta) = std::fs::metadata(path) {
            if meta.len() <= 32 * 1024 * 1024 {
                if let Ok(val) = serde_json::from_reader::<_, Value>(std::io::BufReader::new(file)) {
                    if let Some(features) = val.get("features").and_then(|v| v.as_array()) {
                        for feat in features.iter().take(max_samples) {
                            if let Some(p) = feat.get("properties").and_then(|v| v.as_object()) {
                                out.push(p.clone());
                            }
                        }
                    }
                }
            }
        }
    }
    out
}

fn auto_generate_rules_for_entry(
    entry: &mut UiLayerEntry,
    field: &str,
    gdal_bin: Option<&str>,
) -> Result<usize, String> {
    let field_trimmed = field.trim();
    if field_trimmed.is_empty() {
        return Err("请先选择或填写属性字段名。".into());
    }
    if entry.inspected_fields.is_empty() {
        if let Ok(fields) = inspect_layer_fields(&entry.spec.source, gdal_bin) {
            if !fields.is_empty() {
                entry.inspected_fields = fields;
            }
        }
    }
    if !entry.inspected_fields.is_empty() {
        if let Some(finfo) = entry.inspected_fields.iter().find(|f| f.name == field_trimmed) {
            if entry.spec.style.kind == StyleKind::Graduated && !finfo.is_numeric {
                return Err(format!(
                    "字段「{field_trimmed}」不是数值类型，分级渲染仅支持数值字段。"
                ));
            }
        } else {
            return Err(format!(
                "图层中未找到字段「{field_trimmed}」，请检查字段名称。"
            ));
        }
    }

    match classify_layer_rules(
        &entry.spec.source,
        field_trimmed,
        entry.spec.style.kind,
        entry.graduated_method,
        entry.graduated_class_count,
        &entry.spec.style.default_symbol,
        gdal_bin,
    ) {
        Ok(rules) if !rules.is_empty() => {
            let count = rules.len();
            entry.spec.style.rules = rules;
            return Ok(count);
        }
        Err(e) => return Err(format!("生成分类/分级规则失败：{e}")),
        Ok(_) => {}
    }

    // Fallback: in-memory preview properties or streaming GeoJSON/GeoJSONL scan
    let scanned;
    let props_slice: &[Map<String, Value>] = if !entry.preview_properties.is_empty() {
        &entry.preview_properties
    } else {
        scanned = scan_geojson_properties_for_rules(&entry.spec.source, 5_000);
        &scanned
    };
    if props_slice.is_empty() {
        return Err("未能从数据源提取到可用于分类/分级的属性值。".into());
    }

    match entry.spec.style.kind {
        StyleKind::Categorized => {
            let mut uniques: Vec<Value> = Vec::new();
            let mut seen_keys: BTreeSet<String> = BTreeSet::new();
            for p in props_slice {
                if let Some(v) = p.get(field_trimmed) {
                    if v.is_null() {
                        continue;
                    }
                    let k = json_scalar_to_string(v);
                    if seen_keys.insert(k) {
                        uniques.push(v.clone());
                        if uniques.len() >= 12 {
                            break;
                        }
                    }
                }
            }
            if uniques.is_empty() {
                return Err(format!("字段「{field_trimmed}」缺少有效分类值。"));
            }
            let count = uniques.len();
            entry.spec.style.rules = uniques
                .into_iter()
                .enumerate()
                .map(|(i, val)| {
                    let col = CATEGORICAL_COLORS[i % CATEGORICAL_COLORS.len()];
                    PrintStyleRule {
                        label: json_scalar_to_string(&val),
                        value: Some(val),
                        min: None,
                        max: None,
                        inclusive_max: false,
                        symbol: symbol_with_primary_color(&entry.spec.style.default_symbol, col),
                    }
                })
                .collect();
            Ok(count)
        }
        StyleKind::Graduated => {
            let mut vals: Vec<f64> = props_slice
                .iter()
                .filter_map(|p| {
                    p.get(field_trimmed).and_then(|v| {
                        v.as_f64()
                            .or_else(|| v.as_str().and_then(|s| s.trim().parse::<f64>().ok()))
                    })
                })
                .filter(|v| v.is_finite())
                .collect();
            if vals.is_empty() {
                return Err(format!(
                    "字段「{field_trimmed}」未检测到有效数值，无法生成分级规则。"
                ));
            }
            vals.sort_by(|a, b| a.total_cmp(b));
            let k = entry.graduated_class_count.clamp(3, 9);
            let min_v = vals[0];
            let max_v = vals[vals.len() - 1];
            let ramp = GRADUATED_RAMPS[entry.graduated_ramp_idx].1;
            let mut rules = Vec::with_capacity(k);
            for i in 0..k {
                let (lo, hi) = if entry.graduated_method == GraduatedMethod::Quantile {
                    let i0 = (i * (vals.len() - 1)) / k;
                    let i1 = ((i + 1) * (vals.len() - 1)) / k;
                    (vals[i0], vals[i1])
                } else {
                    let step = (max_v - min_v) / k as f64;
                    (min_v + step * i as f64, min_v + step * (i + 1) as f64)
                };
                let col_idx = (i * (ramp.len() - 1)) / (k.saturating_sub(1).max(1));
                let col = ramp[col_idx];
                let inclusive_max = i + 1 == k;
                rules.push(PrintStyleRule {
                    label: format!("{lo:.2} ~ {hi:.2}"),
                    value: None,
                    min: Some(lo),
                    max: Some(hi),
                    inclusive_max,
                    symbol: symbol_with_primary_color(&entry.spec.style.default_symbol, col),
                });
            }
            let count = rules.len();
            entry.spec.style.rules = rules;
            Ok(count)
        }
        StyleKind::Single => Err("单一符号模式无需生成规则。".into()),
    }
}

fn format_coord_for_crs(v: f64, crs: ExtentCrs) -> String {
    match crs {
        ExtentCrs::Epsg4326 => format!("{v:.6}"),
        ExtentCrs::Epsg3857 => format!("{v:.2}"),
    }
}

fn hash_spec(spec: &PrintJobSpec) -> u64 {
    let mut hasher = DefaultHasher::new();
    if let Ok(json) = serde_json::to_string(spec) {
        json.hash(&mut hasher);
    }
    hasher.finish()
}

fn draw_dashed_rect_painter(painter: &egui::Painter, rect: Rect, color: Color32) {
    let stroke = Stroke::new(1.5_f32, color);
    for (a, b) in [
        (rect.left_top(), rect.right_top()),
        (rect.right_top(), rect.right_bottom()),
        (rect.right_bottom(), rect.left_bottom()),
        (rect.left_bottom(), rect.left_top()),
    ] {
        let delta = b - a;
        let len = delta.length();
        if len < 1.0 {
            continue;
        }
        let dir = delta / len;
        let mut d = 0.0_f32;
        while d < len {
            let end = (d + 6.0).min(len);
            painter.line_segment([a + dir * d, a + dir * end], stroke);
            d += 10.0;
        }
    }
}

fn layer_gpu_fingerprint(spec: &PrintLayerSpec) -> u64 {
    let mut h = DefaultHasher::new();
    spec.id.hash(&mut h);
    spec.opacity.to_bits().hash(&mut h);
    if let Ok(s) = serde_json::to_string(&spec.source) {
        s.hash(&mut h);
    }
    if let Ok(s) = serde_json::to_string(&spec.style) {
        s.hash(&mut h);
    }
    h.finish()
}

#[allow(clippy::too_many_arguments)]
fn build_print_gpu_layer_data(
    fingerprint: u64,
    source: &PrintLayerSource,
    style: &PrintStyleSpec,
    opacity: f32,
    fallback_bbox: Option<[f64; 4]>,
    gdal_bin: Option<&str>,
    gdal_env: &BTreeMap<String, String>,
    fallback_geoms: &[Value],
    fallback_props: &[Map<String, Value>],
) -> (GpuLayerData, usize) {
    let origin = if let Some([x0, y0, x1, y1]) = fallback_bbox {
        lon_lat_to_mercator(0.5 * (x0 + x1), 0.5 * (y0 + y1))
    } else {
        [0.0, 0.0]
    };

    let mut data = GpuLayerData {
        fingerprint,
        origin,
        ..GpuLayerData::default()
    };
    let mut feature_count = 0usize;
    let alpha_mul = opacity.clamp(0.05, 1.0);
    let fill_opacity = match &style.default_symbol {
        PrintSymbolSpec::Polygon { fill_opacity, .. } => *fill_opacity,
        _ => 0.35,
    };
    let stroke_col_hex = match &style.default_symbol {
        PrintSymbolSpec::Polygon { stroke_color, .. } => stroke_color.as_str(),
        PrintSymbolSpec::Line { color, .. } => color.as_str(),
        PrintSymbolSpec::Point { stroke_color, .. } => stroke_color.as_str(),
    };
    let base_stroke_c = hex_to_color32(stroke_col_hex);
    let stroke_rgba = color_to_rgba_f32(Color32::from_rgba_unmultiplied(
        base_stroke_c.r(),
        base_stroke_c.g(),
        base_stroke_c.b(),
        (alpha_mul * 220.0) as u8,
    ));

    let mut push_feature = |geom: &Value, props: Option<&Map<String, Value>>| -> bool {
        if geom.is_null() {
            return true;
        }
        let c = resolve_preview_feature_color(style, props);
        let fill_rgba = color_to_rgba_f32(Color32::from_rgba_unmultiplied(
            c.r(),
            c.g(),
            c.b(),
            (fill_opacity * alpha_mul * 255.0) as u8,
        ));
        let line_rgba = color_to_rgba_f32(Color32::from_rgba_unmultiplied(
            c.r(),
            c.g(),
            c.b(),
            (alpha_mul * 230.0) as u8,
        ));
        pack_geojson_into_gpu(&mut data, origin, geom, fill_rgba, stroke_rgba, line_rgba);
        feature_count += 1;
        feature_count < 250_000
    };

    // Stream ALL features (up to 250,000) via GDAL for local files / GeoJSONL!
    let streamed_ok = match source {
        PrintLayerSource::LocalFile {
            path,
            layer_name,
            open_options,
            ..
        } => {
            let lyr = layer_name.clone().unwrap_or_default();
            let req = gis_core::gdal_ffi::GdalPreviewRequest {
                path: path.clone(),
                layer_name: lyr,
                limit: 250_000,
                max_bytes: Some(usize::MAX),
                open_options: open_options.clone(),
                gdal_bin: gdal_bin.map(ToOwned::to_owned),
                env: gdal_env.clone(),
            };
            gis_core::gdal_ffi::gdal_preview_attributes_streaming(&req, 4096, 4096, |batch| {
                let mut keep_going = true;
                for (props, geom) in batch.rows.iter().zip(batch.geometries.iter()) {
                    keep_going = push_feature(geom, Some(props));
                    if !keep_going {
                        break;
                    }
                }
                keep_going
            })
            .map(|tail| {
                for (props, geom) in tail.rows.iter().zip(tail.geometries.iter()) {
                    if !push_feature(geom, Some(props)) {
                        break;
                    }
                }
            })
            .is_ok()
        }
        PrintLayerSource::GeojsonFile { path, .. } => {
            let req = gis_core::gdal_ffi::GdalPreviewRequest {
                path: path.clone(),
                layer_name: String::new(),
                limit: 250_000,
                max_bytes: Some(usize::MAX),
                open_options: Vec::new(),
                gdal_bin: gdal_bin.map(ToOwned::to_owned),
                env: gdal_env.clone(),
            };
            gis_core::gdal_ffi::gdal_preview_attributes_streaming(&req, 4096, 4096, |batch| {
                let mut keep_going = true;
                for (props, geom) in batch.rows.iter().zip(batch.geometries.iter()) {
                    keep_going = push_feature(geom, Some(props));
                    if !keep_going {
                        break;
                    }
                }
                keep_going
            })
            .map(|tail| {
                for (props, geom) in tail.rows.iter().zip(tail.geometries.iter()) {
                    if !push_feature(geom, Some(props)) {
                        break;
                    }
                }
            })
            .is_ok()
        }
        PrintLayerSource::InlineGeojson { .. } => false,
    };

    drop(push_feature);
    if !streamed_ok || feature_count == 0 {
        for (i, geom) in fallback_geoms.iter().enumerate() {
            let c = resolve_preview_feature_color(style, fallback_props.get(i));
            let fill_rgba = color_to_rgba_f32(Color32::from_rgba_unmultiplied(
                c.r(),
                c.g(),
                c.b(),
                (fill_opacity * alpha_mul * 255.0) as u8,
            ));
            let line_rgba = color_to_rgba_f32(Color32::from_rgba_unmultiplied(
                c.r(),
                c.g(),
                c.b(),
                (alpha_mul * 230.0) as u8,
            ));
            pack_geojson_into_gpu(&mut data, origin, geom, fill_rgba, stroke_rgba, line_rgba);
            feature_count += 1;
        }
    }

    (data, feature_count)
}

fn pack_geojson_into_gpu(
    data: &mut GpuLayerData,
    origin: [f64; 2],
    geom: &Value,
    fill_rgba: [f32; 4],
    stroke_rgba: [f32; 4],
    line_rgba: [f32; 4],
) {
    let Some(ty) = geom.get("type").and_then(|v| v.as_str()) else {
        return;
    };
    let coords_to_merc_rel = |arr: &[Value]| -> Option<[f32; 2]> {
        let x = arr.first()?.as_f64()?;
        let y = arr.get(1)?.as_f64()?;
        let [mx, my] = lon_lat_to_mercator(x, y);
        Some([(mx - origin[0]) as f32, (my - origin[1]) as f32])
    };
    match ty {
        "Point" => {
            if let Some(arr) = geom.get("coordinates").and_then(|v| v.as_array()) {
                if let Some([dx, dy]) = coords_to_merc_rel(arr) {
                    push_f32(&mut data.point_instances, dx);
                    push_f32(&mut data.point_instances, dy);
                    for c in line_rgba {
                        push_f32(&mut data.point_instances, c);
                    }
                    push_f32(&mut data.point_instances, 4.0);
                    push_f32(&mut data.point_instances, 1.0);
                    data.point_count += 1;
                }
            }
        }
        "MultiPoint" => {
            if let Some(pts) = geom.get("coordinates").and_then(|v| v.as_array()) {
                for pt in pts {
                    if let Some(arr) = pt.as_array() {
                        if let Some([dx, dy]) = coords_to_merc_rel(arr) {
                            push_f32(&mut data.point_instances, dx);
                            push_f32(&mut data.point_instances, dy);
                            for c in line_rgba {
                                push_f32(&mut data.point_instances, c);
                            }
                            push_f32(&mut data.point_instances, 4.0);
                            push_f32(&mut data.point_instances, 1.0);
                            data.point_count += 1;
                        }
                    }
                }
            }
        }
        "LineString" => {
            if let Some(pts) = geom.get("coordinates").and_then(|v| v.as_array()) {
                pack_ring_lines(data, origin, pts, false, line_rgba, 1.4);
            }
        }
        "MultiLineString" => {
            if let Some(lines) = geom.get("coordinates").and_then(|v| v.as_array()) {
                for line in lines {
                    if let Some(pts) = line.as_array() {
                        pack_ring_lines(data, origin, pts, false, line_rgba, 1.4);
                    }
                }
            }
        }
        "Polygon" => {
            if let Some(rings) = geom.get("coordinates").and_then(|v| v.as_array()) {
                if let Some(outer) = rings.first().and_then(|v| v.as_array()) {
                    pack_polygon_ring_gpu(data, origin, outer, fill_rgba, stroke_rgba);
                }
            }
        }
        "MultiPolygon" => {
            if let Some(polys) = geom.get("coordinates").and_then(|v| v.as_array()) {
                for poly in polys {
                    if let Some(rings) = poly.as_array() {
                        if let Some(outer) = rings.first().and_then(|v| v.as_array()) {
                            pack_polygon_ring_gpu(data, origin, outer, fill_rgba, stroke_rgba);
                        }
                    }
                }
            }
        }
        "GeometryCollection" => {
            if let Some(geoms) = geom.get("geometries").and_then(|v| v.as_array()) {
                for g in geoms {
                    pack_geojson_into_gpu(data, origin, g, fill_rgba, stroke_rgba, line_rgba);
                }
            }
        }
        _ => {}
    }
}

fn pack_ring_lines(
    data: &mut GpuLayerData,
    origin: [f64; 2],
    pts: &[Value],
    closed: bool,
    rgba: [f32; 4],
    width_px: f32,
) {
    let mut prev: Option<[f32; 2]> = None;
    let mut first: Option<[f32; 2]> = None;
    for pt in pts {
        let Some(arr) = pt.as_array() else { continue };
        let (Some(x), Some(y)) = (
            arr.first().and_then(|v| v.as_f64()),
            arr.get(1).and_then(|v| v.as_f64()),
        ) else {
            continue;
        };
        let [mx, my] = lon_lat_to_mercator(x, y);
        let cur = [(mx - origin[0]) as f32, (my - origin[1]) as f32];
        if let Some(p) = prev {
            push_f32(&mut data.line_instances, p[0]);
            push_f32(&mut data.line_instances, p[1]);
            push_f32(&mut data.line_instances, cur[0]);
            push_f32(&mut data.line_instances, cur[1]);
            for c in rgba {
                push_f32(&mut data.line_instances, c);
            }
            push_f32(&mut data.line_instances, width_px);
            data.line_count += 1;
        } else {
            first = Some(cur);
        }
        prev = Some(cur);
    }
    if closed {
        if let (Some(p), Some(f)) = (prev, first) {
            if (p[0] - f[0]).abs() > 1e-4 || (p[1] - f[1]).abs() > 1e-4 {
                push_f32(&mut data.line_instances, p[0]);
                push_f32(&mut data.line_instances, p[1]);
                push_f32(&mut data.line_instances, f[0]);
                push_f32(&mut data.line_instances, f[1]);
                for c in rgba {
                    push_f32(&mut data.line_instances, c);
                }
                push_f32(&mut data.line_instances, width_px);
                data.line_count += 1;
            }
        }
    }
}

fn pack_polygon_ring_gpu(
    data: &mut GpuLayerData,
    origin: [f64; 2],
    ring: &[Value],
    fill_rgba: [f32; 4],
    stroke_rgba: [f32; 4],
) {
    let mut pts: Vec<[f32; 2]> = Vec::with_capacity(ring.len());
    for pt in ring {
        let Some(arr) = pt.as_array() else { continue };
        let (Some(x), Some(y)) = (
            arr.first().and_then(|v| v.as_f64()),
            arr.get(1).and_then(|v| v.as_f64()),
        ) else {
            continue;
        };
        // Reject NaN/Inf, out-of-range, and bogus (0, 0) vertices that create rays toward origin
        if !x.is_finite()
            || !y.is_finite()
            || x.abs() > 180.0
            || y.abs() > 90.0
            || (x == 0.0 && y == 0.0)
        {
            continue;
        }
        let [mx, my] = lon_lat_to_mercator(x, y);
        let dx = (mx - origin[0]) as f32;
        let dy = (my - origin[1]) as f32;
        if dx.is_finite() && dy.is_finite() {
            pts.push([dx, dy]);
        }
    }
    if pts.len() >= 2 {
        let f = pts[0];
        let l = pts[pts.len() - 1];
        if (f[0] - l[0]).abs() < 1e-4 && (f[1] - l[1]).abs() < 1e-4 {
            pts.pop();
        }
    }
    if pts.len() < 3 {
        return;
    }

    // Proper ear-clipping triangulation (prevents concave rays / spikes from naive fan triangulation).
    // For very dense administrative boundaries (> 1024 vertices), downsample only the FILL ring
    // evenly to ~900 vertices so every county STILL gets its categorized fill color cleanly!
    let fill_pts_storage: Vec<[f32; 2]>;
    let fill_pts: &[[f32; 2]] = if pts.len() > 1024 {
        let step = (pts.len() / 900).max(2);
        fill_pts_storage = pts.iter().copied().step_by(step).collect();
        &fill_pts_storage
    } else {
        &pts
    };
    if fill_pts.len() >= 3 {
        // Normalize local ring coordinates around its bbox for numerical stability
        let mut min_x = f32::INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        for p in fill_pts {
            min_x = min_x.min(p[0]);
            min_y = min_y.min(p[1]);
            max_x = max_x.max(p[0]);
            max_y = max_y.max(p[1]);
        }
        let span = (max_x - min_x).max(max_y - min_y).max(1e-3);
        let cx = 0.5 * (min_x + max_x);
        let cy = 0.5 * (min_y + max_y);
        let local_pts: Vec<Pos2> = fill_pts
            .iter()
            .map(|p| pos2((p[0] - cx) / span * 512.0, (p[1] - cy) / span * 512.0))
            .collect();
        let tris = triangulate_ear_clip(&local_pts);
        if !tris.is_empty() {
            let base_idx = (data.fill_verts.len() / 24) as u32;
            for p in fill_pts {
                push_f32(&mut data.fill_verts, p[0]);
                push_f32(&mut data.fill_verts, p[1]);
                for c in fill_rgba {
                    push_f32(&mut data.fill_verts, c);
                }
            }
            for [a, b, c] in tris {
                push_u32(&mut data.fill_indices, base_idx + a);
                push_u32(&mut data.fill_indices, base_idx + b);
                push_u32(&mut data.fill_indices, base_idx + c);
                data.fill_index_count += 3;
            }
        }
    }

    // Add thin anti-aliased GPU outline segments
    for i in 0..pts.len() {
        let a = pts[i];
        let b = pts[(i + 1) % pts.len()];
        if (a[0] - b[0]).abs() < 1e-4 && (a[1] - b[1]).abs() < 1e-4 {
            continue;
        }
        push_f32(&mut data.line_instances, a[0]);
        push_f32(&mut data.line_instances, a[1]);
        push_f32(&mut data.line_instances, b[0]);
        push_f32(&mut data.line_instances, b[1]);
        for c in stroke_rgba {
            push_f32(&mut data.line_instances, c);
        }
        push_f32(&mut data.line_instances, 1.0);
        data.line_count += 1;
    }
}

fn resolve_preview_feature_color(
    style: &PrintStyleSpec,
    props: Option<&Map<String, Value>>,
) -> Color32 {
    if !style.rules.is_empty() {
        if let (Some(field), Some(p)) = (style.field.as_deref().map(str::trim).filter(|s| !s.is_empty()), props) {
            if let Some(val) = p.get(field) {
                match style.kind {
                    StyleKind::Categorized => {
                        let key = match val {
                            Value::String(s) => s.clone(),
                            Value::Number(n) => n.to_string(),
                            Value::Bool(b) => b.to_string(),
                            Value::Null => String::new(),
                            other => other.to_string(),
                        };
                        for r in &style.rules {
                            let rkey = match &r.value {
                                Some(Value::String(s)) => s.clone(),
                                Some(Value::Number(n)) => n.to_string(),
                                Some(Value::Bool(b)) => b.to_string(),
                                _ => continue,
                            };
                            if rkey == key {
                                return hex_to_color32(symbol_primary_color(&r.symbol));
                            }
                        }
                    }
                    StyleKind::Graduated => {
                        let num = val.as_f64().or_else(|| val.as_str().and_then(|s| s.parse::<f64>().ok()));
                        if let Some(n) = num {
                            for r in &style.rules {
                                let lo = r.min.unwrap_or(f64::NEG_INFINITY);
                                let hi = r.max.unwrap_or(f64::INFINITY);
                                if n >= lo && n <= hi {
                                    return hex_to_color32(symbol_primary_color(&r.symbol));
                                }
                            }
                        }
                    }
                    StyleKind::Single => {}
                }
            }
        }
    }
    hex_to_color32(symbol_primary_color(&style.default_symbol))
}

fn geom_anchor_merc(geom: &Value) -> Option<[f64; 2]> {
    let ty = geom.get("type").and_then(|v| v.as_str())?;
    let first_pt = match ty {
        "Point" => geom.get("coordinates")?.as_array(),
        "MultiPoint" => geom.get("coordinates")?.as_array()?.first()?.as_array(),
        "LineString" => {
            let pts = geom.get("coordinates")?.as_array()?;
            pts.get(pts.len() / 2)?.as_array()
        }
        "MultiLineString" => {
            let line = geom.get("coordinates")?.as_array()?.first()?.as_array()?;
            line.get(line.len() / 2)?.as_array()
        }
        "Polygon" => {
            let ring = geom.get("coordinates")?.as_array()?.first()?.as_array()?;
            let (mut sx, mut sy, mut c) = (0.0, 0.0, 0usize);
            for pt in ring {
                if let Some(a) = pt.as_array() {
                    if let (Some(x), Some(y)) = (a.first().and_then(|v| v.as_f64()), a.get(1).and_then(|v| v.as_f64())) {
                        sx += x;
                        sy += y;
                        c += 1;
                    }
                }
            }
            if c > 0 {
                return Some(lon_lat_to_mercator(sx / c as f64, sy / c as f64));
            }
            return None;
        }
        "MultiPolygon" => {
            let ring = geom.get("coordinates")?.as_array()?.first()?.as_array()?.first()?.as_array()?;
            let (mut sx, mut sy, mut c) = (0.0, 0.0, 0usize);
            for pt in ring {
                if let Some(a) = pt.as_array() {
                    if let (Some(x), Some(y)) = (a.first().and_then(|v| v.as_f64()), a.get(1).and_then(|v| v.as_f64())) {
                        sx += x;
                        sy += y;
                        c += 1;
                    }
                }
            }
            if c > 0 {
                return Some(lon_lat_to_mercator(sx / c as f64, sy / c as f64));
            }
            return None;
        }
        _ => None,
    }?;
    let x = first_pt.first()?.as_f64()?;
    let y = first_pt.get(1)?.as_f64()?;
    Some(lon_lat_to_mercator(x, y))
}

fn draw_preview_geom_with_width(
    painter: &egui::Painter,
    vp: &FramingViewportState,
    rect: Rect,
    geom: &Value,
    color: Color32,
    stroke_w: f32,
) {
    let Some(ty) = geom.get("type").and_then(|v| v.as_str()) else {
        return;
    };
    match ty {
        "Point" => {
            if let Some(arr) = geom.get("coordinates").and_then(|v| v.as_array()) {
                if arr.len() >= 2 {
                    if let (Some(x), Some(y)) = (arr[0].as_f64(), arr[1].as_f64()) {
                        let [mx, my] = lon_lat_to_mercator(x, y);
                        let p = vp.to_screen(rect, mx, my);
                        if rect.expand(6.0).contains(p) {
                            painter.circle_filled(p, 2.5, color);
                        }
                    }
                }
            }
        }
        "MultiPoint" => {
            if let Some(pts) = geom.get("coordinates").and_then(|v| v.as_array()) {
                for pt in pts {
                    if let Some(arr) = pt.as_array() {
                        if arr.len() >= 2 {
                            if let (Some(x), Some(y)) = (arr[0].as_f64(), arr[1].as_f64()) {
                                let [mx, my] = lon_lat_to_mercator(x, y);
                                let p = vp.to_screen(rect, mx, my);
                                if rect.expand(6.0).contains(p) {
                                    painter.circle_filled(p, 2.5, color);
                                }
                            }
                        }
                    }
                }
            }
        }
        "LineString" => {
            if let Some(pts) = geom.get("coordinates").and_then(|v| v.as_array()) {
                draw_coord_ring_with_width(painter, vp, rect, pts, false, color, stroke_w);
            }
        }
        "MultiLineString" => {
            if let Some(lines) = geom.get("coordinates").and_then(|v| v.as_array()) {
                for line in lines {
                    if let Some(pts) = line.as_array() {
                        draw_coord_ring_with_width(painter, vp, rect, pts, false, color, stroke_w);
                    }
                }
            }
        }
        "Polygon" => {
            if let Some(rings) = geom.get("coordinates").and_then(|v| v.as_array()) {
                if let Some(outer) = rings.first().and_then(|v| v.as_array()) {
                    draw_coord_ring_with_width(painter, vp, rect, outer, true, color, stroke_w);
                }
            }
        }
        "MultiPolygon" => {
            if let Some(polys) = geom.get("coordinates").and_then(|v| v.as_array()) {
                for poly in polys {
                    if let Some(rings) = poly.as_array() {
                        if let Some(outer) = rings.first().and_then(|v| v.as_array()) {
                            draw_coord_ring_with_width(painter, vp, rect, outer, true, color, stroke_w);
                        }
                    }
                }
            }
        }
        "GeometryCollection" => {
            if let Some(geoms) = geom.get("geometries").and_then(|v| v.as_array()) {
                for g in geoms {
                    draw_preview_geom_with_width(painter, vp, rect, g, color, stroke_w);
                }
            }
        }
        _ => {}
    }
}

fn draw_coord_ring_with_width(
    painter: &egui::Painter,
    vp: &FramingViewportState,
    rect: Rect,
    pts: &[Value],
    closed: bool,
    color: Color32,
    stroke_w: f32,
) {
    let step = (pts.len() / 200).max(1);
    let mut screen: Vec<Pos2> = pts
        .iter()
        .step_by(step)
        .filter_map(|v| {
            let arr = v.as_array()?;
            let x = arr.first()?.as_f64()?;
            let y = arr.get(1)?.as_f64()?;
            let [mx, my] = lon_lat_to_mercator(x, y);
            Some(vp.to_screen(rect, mx, my))
        })
        .collect();
    if closed && screen.len() >= 3 {
        screen.push(screen[0]);
        let fill = Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 55);
        painter.add(egui::Shape::convex_polygon(screen[..screen.len() - 1].to_vec(), fill, Stroke::NONE));
    }
    if screen.len() >= 2 {
        painter.add(egui::Shape::line(screen, Stroke::new(stroke_w.max(0.5), color)));
    }
}

// ---------------------------------------------------------------------------
// Unit Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn large_420mb_geojson_does_not_crash_on_add() {
        let p = Path::new(r"E:\Agent\shanxi\geodata\ads_res_base_property_full.geojson");
        if !p.exists() {
            return;
        }
        let mut state = PrintLayoutState::new();
        let added = state.add_local_vector_file(p).expect("add_local_vector_file 420MB");
        assert!(added >= 1);
        let entry = &state.ui_layers[0];
        println!(
            "420MB file loaded: kind={:?} preview_geoms={} preview_props={} bbox={:?}",
            entry.geom_kind,
            entry.preview_geometries.len(),
            entry.preview_properties.len(),
            entry.preview_bbox
        );
    }

    #[test]
    fn large_geojson_loads_polygon_preview_and_symbol() {
        let p = Path::new(r"F:\temp\t_gis_grid_city.geojson");
        if !p.exists() {
            return;
        }
        let mut state = PrintLayoutState::new();
        let added = state.add_local_vector_file(p).expect("add_local_vector_file");
        assert!(added >= 1);
        let entry = &state.ui_layers[0];
        assert_eq!(entry.geom_kind, SymbolGeomKind::Polygon);
        assert!(!entry.preview_geometries.is_empty(), "expected non-empty preview geometries for large GeoJSON");
        assert!(entry.preview_bbox.is_some(), "expected bbox for large GeoJSON");
    }

    #[test]
    fn layer_z_order_reverses_between_ui_and_spec() {
        let mut state = PrintLayoutState::new();
        let bottom = PrintLayerSpec {
            id: "bottom".into(),
            name: "底层行政区".into(),
            visible: true,
            opacity: 1.0,
            source: PrintLayerSource::InlineGeojson {
                feature_collection: serde_json::json!({"type": "FeatureCollection", "features": []}),
                source_crs: None,
            },
            style: PrintStyleSpec::default(),
            label: PrintLabelSpec::default(),
        };
        let top = PrintLayerSpec {
            id: "top".into(),
            name: "顶层标注点".into(),
            visible: true,
            opacity: 1.0,
            source: PrintLayerSource::InlineGeojson {
                feature_collection: serde_json::json!({"type": "FeatureCollection", "features": []}),
                source_crs: None,
            },
            style: PrintStyleSpec::default(),
            label: PrintLabelSpec::default(),
        };
        // UI order: index 0 = top-most, index 1 = bottom-most
        state.ui_layers = vec![UiLayerEntry::from_spec(top), UiLayerEntry::from_spec(bottom)];

        let spec = state.build_print_job_spec();
        assert_eq!(spec.layers.len(), 2);
        assert_eq!(spec.layers[0].id, "bottom");
        assert_eq!(spec.layers[1].id, "top");

        let mut restored = PrintLayoutState::new();
        restored.apply_print_job_spec(spec);
        assert_eq!(restored.ui_layers[0].spec.id, "top");
        assert_eq!(restored.ui_layers[1].spec.id, "bottom");
    }

    #[test]
    fn bidirectional_mm_px_dpi_linkage_matches_prd_formula() {
        let mut state = PrintLayoutState::new();
        assert_eq!(state.width_px_str, "10000");
        assert_eq!(state.height_px_str, "10000");

        // Change DPI to 300 -> updates pixels from 1000 mm
        state.dpi_str = "300".into();
        state.recompute_pixels_from_mm_dpi();
        assert_eq!(state.width_px_str, "11811");
        assert_eq!(state.height_px_str, "11811");

        // Default mode: edit width_px -> keeps DPI 300 fixed, back-computes mm
        state.lock_physical_on_px_edit = false;
        state.width_px_str = "6000".into();
        state.on_pixel_edited(true);
        assert_eq!(state.dpi_str, "300");
        assert_eq!(state.width_mm_str, "508.0");
        assert_eq!(state.paper_preset, PaperPreset::Custom);

        // Lock physical size mode: edit width_px -> back-computes DPI
        state.width_mm_str = "1000.0".into();
        state.height_mm_str = "1000.0".into();
        state.lock_physical_on_px_edit = true;
        state.width_px_str = "10000".into();
        state.on_pixel_edited(true);
        assert_eq!(state.dpi_str, "254");
    }

    #[test]
    fn importing_basemap_config_sets_empty_headers_and_non_3857_notice() {
        let mut state = PrintLayoutState::new();
        let amap = BasemapConfig::defaults()
            .into_iter()
            .find(|b| b.id == "amap-vec")
            .unwrap();
        state.import_basemap_config(&amap);
        assert!(state.basemap_enabled);
        assert!(state.basemap_headers.is_empty());
        assert!(state
            .basemap_import_notice
            .as_deref()
            .unwrap_or("")
            .contains("GCJ02"));

        let spec = state.build_print_job_spec();
        assert!(spec.basemap.headers.is_empty());
        assert_eq!(spec.basemap.enabled, Some(true));
    }

    #[test]
    fn empty_title_is_never_autofilled_and_missing_files_flag_safely() {
        let mut state = PrintLayoutState::new();
        let spec = state.build_print_job_spec();
        assert_eq!(spec.title, "");
        assert!(!spec.has_visible_title());

        let missing_layer = PrintLayerSpec {
            id: "missing-1".into(),
            name: "缺失矢量".into(),
            visible: true,
            opacity: 1.0,
            source: PrintLayerSource::LocalFile {
                path: "/nonexistent/path/roads.shp".into(),
                layer_name: None,
                source_crs: None,
                encoding: None,
                open_options: Vec::new(),
            },
            style: PrintStyleSpec {
                default_symbol: PrintSymbolSpec::Point {
                    shape: PointShape::Circle,
                    icon_path: Some("/nonexistent/icon.svg".into()),
                    size_mm: 4.0,
                    rotation_deg: 0.0,
                    color: "#1677ff".into(),
                    stroke_color: "#ffffff".into(),
                    stroke_width_mm: 0.4,
                },
                ..Default::default()
            },
            label: PrintLabelSpec::default(),
        };
        let mut full_spec = state.build_print_job_spec();
        full_spec.layers.push(missing_layer);
        let json = serde_json::to_string_pretty(&full_spec).unwrap();
        let parsed: PrintJobSpec = serde_json::from_str(&json).unwrap();
        state.apply_print_job_spec(parsed);

        assert_eq!(state.ui_layers.len(), 1);
        assert!(state.ui_layers[0].is_source_missing());
        assert_eq!(state.ui_layers[0].missing_icon_paths().len(), 1);
    }

    #[test]
    fn stage_sql_result_to_geojsonl_and_compute_bbox() {
        let mut r1 = Map::new();
        r1.insert("id".into(), Value::from(1));
        r1.insert("name".into(), Value::from("点A"));
        r1.insert("geom".into(), Value::from("POINT(116.30 39.90)"));
        let mut r2 = Map::new();
        r2.insert("id".into(), Value::from(2));
        r2.insert("name".into(), Value::from("点B"));
        r2.insert("geom".into(), Value::from("POINT(116.50 40.10)"));
        let mut r3 = Map::new();
        r3.insert("id".into(), Value::from(3));
        r3.insert("geom".into(), Value::Null);

        let qr = QueryResult {
            vector_columns: Vec::new(),
            columns: vec!["id".into(), "name".into(), "geom".into()],
            rows: vec![r1, r2, r3],
            row_count: 3,
            duration_ms: 5,
            command: "SELECT".into(),
            preview: None,
            graph: None,
        };

        let staged = stage_sql_query_result_to_geojsonl(&qr, "geom").expect("stage geojsonl");
        assert_eq!(staged.exported_rows, 2);
        assert_eq!(staged.skipped_rows, 1);
        assert_eq!(staged.bbox_4326, Some([116.30, 39.90, 116.50, 40.10]));
        assert!(staged.path.is_file());

        let src = PrintLayerSource::GeojsonFile {
            path: staged.path.display().to_string(),
            source_crs: Some("EPSG:4326".into()),
        };
        let env = BTreeMap::new();
        let computed_bb = compute_source_bbox_4326(&src, None, &env);
        assert_eq!(computed_bb, Some([116.30, 39.90, 116.50, 40.10]));

        let _ = std::fs::remove_file(&staged.path);
    }

    #[test]
    fn rule_generation_validates_numeric_and_missing_fields() {
        let spec = PrintLayerSpec {
            id: "l1".into(),
            name: "测试".into(),
            visible: true,
            opacity: 1.0,
            source: PrintLayerSource::InlineGeojson {
                feature_collection: serde_json::json!({
                    "type": "FeatureCollection",
                    "features": [
                        {
                            "type": "Feature",
                            "properties": { "name": "A", "score": 10.0 },
                            "geometry": { "type": "Point", "coordinates": [116.4, 39.9] }
                        },
                        {
                            "type": "Feature",
                            "properties": { "name": "B", "score": 50.0 },
                            "geometry": { "type": "Point", "coordinates": [116.5, 40.0] }
                        }
                    ]
                }),
                source_crs: Some("EPSG:4326".into()),
            },
            style: PrintStyleSpec {
                kind: StyleKind::Graduated,
                field: Some("name".into()),
                classification_method: Some(GraduatedMethod::EqualInterval),
                default_symbol: PrintSymbolSpec::default(),
                rules: Vec::new(),
            },
            label: PrintLabelSpec::default(),
        };
        let mut entry = UiLayerEntry::from_spec(spec);
        // Non-numeric field in graduated mode must fail cleanly
        let err = auto_generate_rules_for_entry(&mut entry, "name", None).unwrap_err();
        assert!(err.contains("数值"));
        // Missing field must fail cleanly
        let err2 = auto_generate_rules_for_entry(&mut entry, "unknown_col", None).unwrap_err();
        assert!(err2.contains("未找到字段"));
        // Valid numeric field succeeds
        entry.graduated_class_count = 3;
        let count = auto_generate_rules_for_entry(&mut entry, "score", None).unwrap();
        assert_eq!(count, 3);
        assert_eq!(entry.spec.style.rules.len(), 3);
    }
}
