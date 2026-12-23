use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const PRINT_JOB_SPEC_VERSION: u32 = 1;
pub const DEFAULT_BAND_HEIGHT_PX: u32 = 512;
pub const MAX_SINGLE_SIDE_PX: u32 = 30_000;
pub const MIN_SINGLE_SIDE_PX: u32 = 100;
pub const MAX_TOTAL_PIXELS: u64 = 900_000_000;
pub const MAX_TILES_HARD_LIMIT: u32 = 10_000;
pub const WARN_TILES_THRESHOLD: u32 = 2_500;
pub const TITLE_RESERVE_MM: f64 = 14.0;

pub const WEB_MERCATOR_HALF_WORLD: f64 = 20_037_508.342_789_244;
pub const WEB_MERCATOR_WORLD_SIZE: f64 = 40_075_016.685_578_49;
pub const WEB_MERCATOR_MAX_LAT: f64 = 85.051_128_779_806_6;
pub const TILE_SIZE_PX: f64 = 256.0;

pub const WEB_WARN_SINGLE_SIDE_PX: u32 = 15_000;
pub const WEB_WARN_TOTAL_PIXELS: u64 = 225_000_000;
pub const RUST_WARN_SINGLE_SIDE_PX: u32 = 20_000;
pub const RUST_WARN_TOTAL_PIXELS: u64 = 400_000_000;

pub const WEB_INLINE_MAX_FEATURES: usize = 2_000;
pub const WEB_INLINE_MAX_BYTES: usize = 4 * 1024 * 1024;
pub const RUST_INLINE_MAX_FEATURES: usize = 20_000;
pub const RUST_INLINE_MAX_BYTES: usize = 32 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RuntimePlatform {
    Web,
    RustNative,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrintJobSpec {
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub subtitle: String,
    pub extent: PrintExtentSpec,
    #[serde(default)]
    pub page: PrintPageSpec,
    pub output: PrintOutputSpec,
    #[serde(default)]
    pub basemap: PrintBasemapSpec,
    #[serde(default)]
    pub layers: Vec<PrintLayerSpec>,
    #[serde(default)]
    pub layout: PrintLayoutSpec,
}

impl PrintJobSpec {
    /// Only reserve the 14.0 mm title band when `layout.show_title` is true
    /// AND at least one of `title` / `subtitle` is non-empty after trimming.
    #[inline]
    pub fn has_visible_title(&self) -> bool {
        self.layout.show_title
            && (!self.title.trim().is_empty() || !self.subtitle.trim().is_empty())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum ExtentMode {
    #[default]
    Bbox,
    CenterScale,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ExtentCrs {
    #[default]
    #[serde(rename = "EPSG:4326")]
    Epsg4326,
    #[serde(rename = "EPSG:3857")]
    Epsg3857,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PrintExtentSpec {
    #[serde(default)]
    pub mode: ExtentMode,
    #[serde(default)]
    pub crs: ExtentCrs,
    /// Required when `mode == ExtentMode::Bbox`.
    pub min_x: Option<f64>,
    pub min_y: Option<f64>,
    pub max_x: Option<f64>,
    pub max_y: Option<f64>,
    /// Required when `mode == ExtentMode::CenterScale` (always interpreted as WGS84 lon/lat).
    pub center_lon: Option<f64>,
    pub center_lat: Option<f64>,
    pub scale_denominator: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrintPageSpec {
    #[serde(default = "default_width_mm")]
    pub width_mm: f64,
    #[serde(default = "default_height_mm")]
    pub height_mm: f64,
    #[serde(default = "default_dpi")]
    pub dpi: u32,
    #[serde(default = "default_margin_mm")]
    pub margin_mm: f64,
}

impl Default for PrintPageSpec {
    fn default() -> Self {
        Self {
            width_mm: default_width_mm(),
            height_mm: default_height_mm(),
            dpi: default_dpi(),
            margin_mm: default_margin_mm(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum OutputFormat {
    #[default]
    Png,
    Jpeg,
    #[serde(rename = "geotiff")]
    GeoTiff,
    Pdf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum GeoTiffCompression {
    #[default]
    Lzw,
    Deflate,
    None,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrintOutputSpec {
    pub path: String,
    #[serde(default)]
    pub format: OutputFormat,
    #[serde(default = "default_jpeg_quality")]
    pub jpeg_quality: u8,
    #[serde(default)]
    pub geotiff_compression: GeoTiffCompression,
    #[serde(default)]
    pub transparent_background: bool,
    #[serde(default = "default_background_color")]
    pub background_color: String,
}

impl Default for PrintOutputSpec {
    fn default() -> Self {
        Self {
            path: String::new(),
            format: OutputFormat::default(),
            jpeg_quality: default_jpeg_quality(),
            geotiff_compression: GeoTiffCompression::default(),
            transparent_background: false,
            background_color: default_background_color(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum ZoomMode {
    #[default]
    Auto,
    Fixed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrintBasemapSpec {
    /// When omitted (`None`), falls back to `!url_template.trim().is_empty()`.
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub url_template: String,
    #[serde(default)]
    pub subdomains: Vec<String>,
    #[serde(default)]
    pub zoom_mode: ZoomMode,
    pub fixed_zoom: Option<u8>,
    #[serde(default)]
    pub min_zoom: u8,
    #[serde(default = "default_max_zoom")]
    pub max_zoom: u8,
    #[serde(default = "default_one_f32")]
    pub opacity: f32,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    #[serde(default = "default_max_concurrency")]
    pub max_concurrency: usize,
    #[serde(default = "default_timeout_sec")]
    pub timeout_sec: u64,
    #[serde(default = "default_retries")]
    pub retries: u32,
    pub cache_dir: Option<String>,
}

impl Default for PrintBasemapSpec {
    fn default() -> Self {
        Self {
            enabled: None,
            url_template: String::new(),
            subdomains: Vec::new(),
            zoom_mode: ZoomMode::default(),
            fixed_zoom: None,
            min_zoom: 0,
            max_zoom: default_max_zoom(),
            opacity: default_one_f32(),
            headers: BTreeMap::new(),
            max_concurrency: default_max_concurrency(),
            timeout_sec: default_timeout_sec(),
            retries: default_retries(),
            cache_dir: None,
        }
    }
}

impl PrintBasemapSpec {
    #[inline]
    pub fn is_enabled(&self) -> bool {
        self.enabled
            .unwrap_or_else(|| !self.url_template.trim().is_empty())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrintLayerSpec {
    pub id: String,
    pub name: String,
    #[serde(default = "default_true")]
    pub visible: bool,
    #[serde(default = "default_one_f32")]
    pub opacity: f32,
    pub source: PrintLayerSource,
    #[serde(default)]
    pub style: PrintStyleSpec,
    #[serde(default)]
    pub label: PrintLabelSpec,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum PrintLayerSource {
    LocalFile {
        path: String,
        #[serde(rename = "layerName")]
        layer_name: Option<String>,
        #[serde(rename = "sourceCrs")]
        source_crs: Option<String>,
        encoding: Option<String>,
        #[serde(rename = "openOptions", default)]
        open_options: Vec<String>,
    },
    GeojsonFile {
        path: String,
        #[serde(rename = "sourceCrs")]
        source_crs: Option<String>,
    },
    InlineGeojson {
        #[serde(rename = "featureCollection")]
        feature_collection: Value,
        #[serde(rename = "sourceCrs")]
        source_crs: Option<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum StyleKind {
    #[default]
    Single,
    Categorized,
    Graduated,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum GraduatedMethod {
    #[default]
    EqualInterval,
    Quantile,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PrintStyleSpec {
    #[serde(default)]
    pub kind: StyleKind,
    pub field: Option<String>,
    pub classification_method: Option<GraduatedMethod>,
    #[serde(default)]
    pub default_symbol: PrintSymbolSpec,
    #[serde(default)]
    pub rules: Vec<PrintStyleRule>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrintStyleRule {
    pub label: String,
    pub value: Option<Value>,
    pub min: Option<f64>,
    pub max: Option<f64>,
    #[serde(default)]
    pub inclusive_max: bool,
    pub symbol: PrintSymbolSpec,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum PointShape {
    #[default]
    Circle,
    Square,
    Diamond,
    Triangle,
    Star,
    Cross,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum LineCapStyle {
    Butt,
    #[default]
    Round,
    Square,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum LineJoinStyle {
    Miter,
    #[default]
    Round,
    Bevel,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum PrintSymbolSpec {
    Point {
        #[serde(default)]
        shape: PointShape,
        #[serde(rename = "iconPath")]
        icon_path: Option<String>,
        #[serde(rename = "sizeMm", default = "default_point_size_mm")]
        size_mm: f32,
        #[serde(rename = "rotationDeg", default)]
        rotation_deg: f32,
        #[serde(default = "default_brand_blue")]
        color: String,
        #[serde(rename = "strokeColor", default = "default_white")]
        stroke_color: String,
        #[serde(rename = "strokeWidthMm", default = "default_point_stroke_mm")]
        stroke_width_mm: f32,
    },
    Line {
        #[serde(default = "default_brand_blue")]
        color: String,
        #[serde(rename = "widthMm", default = "default_line_width_mm")]
        width_mm: f32,
        #[serde(rename = "dashArrayMm", default)]
        dash_array_mm: Vec<f32>,
        #[serde(rename = "lineCap", default)]
        line_cap: LineCapStyle,
        #[serde(rename = "lineJoin", default)]
        line_join: LineJoinStyle,
    },
    Polygon {
        #[serde(rename = "fillColor", default = "default_brand_blue")]
        fill_color: String,
        #[serde(rename = "fillOpacity", default = "default_poly_fill_opacity")]
        fill_opacity: f32,
        #[serde(rename = "strokeColor", default = "default_poly_stroke_blue")]
        stroke_color: String,
        #[serde(rename = "strokeWidthMm", default = "default_poly_stroke_mm")]
        stroke_width_mm: f32,
        #[serde(rename = "dashArrayMm", default)]
        dash_array_mm: Vec<f32>,
    },
}

impl Default for PrintSymbolSpec {
    fn default() -> Self {
        Self::Point {
            shape: PointShape::default(),
            icon_path: None,
            size_mm: default_point_size_mm(),
            rotation_deg: 0.0,
            color: default_brand_blue(),
            stroke_color: default_white(),
            stroke_width_mm: default_point_stroke_mm(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrintLabelSpec {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub field: String,
    pub font_family: Option<String>,
    #[serde(default = "default_font_size_pt")]
    pub font_size_pt: f32,
    #[serde(default = "default_label_color")]
    pub color: String,
    #[serde(default = "default_white")]
    pub halo_color: String,
    #[serde(default = "default_halo_width_mm")]
    pub halo_width_mm: f32,
    #[serde(default)]
    pub offset_x_mm: f32,
    #[serde(default)]
    pub offset_y_mm: f32,
    #[serde(default)]
    pub allow_overlap: bool,
}

impl Default for PrintLabelSpec {
    fn default() -> Self {
        Self {
            enabled: false,
            field: String::new(),
            font_family: None,
            font_size_pt: default_font_size_pt(),
            color: default_label_color(),
            halo_color: default_white(),
            halo_width_mm: default_halo_width_mm(),
            offset_x_mm: 0.0,
            offset_y_mm: 0.0,
            allow_overlap: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum CornerPosition {
    TopLeft,
    TopRight,
    BottomLeft,
    #[default]
    BottomRight,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum ScaleBarPosition {
    #[default]
    BottomLeft,
    BottomRight,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum NorthArrowPosition {
    TopLeft,
    #[default]
    TopRight,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrintLayoutSpec {
    #[serde(default = "default_true")]
    pub show_title: bool,
    #[serde(default = "default_true")]
    pub show_legend: bool,
    #[serde(default)]
    pub legend_position: CornerPosition,
    #[serde(default = "default_true")]
    pub show_scale_bar: bool,
    #[serde(default)]
    pub scale_bar_position: ScaleBarPosition,
    #[serde(default = "default_true")]
    pub show_north_arrow: bool,
    #[serde(default)]
    pub north_arrow_position: NorthArrowPosition,
    #[serde(default = "default_true")]
    pub show_border: bool,
    #[serde(default)]
    pub show_graticule: bool,
    // Fine-grained optional styling & placement (progressive disclosure; backwards-compatible)
    #[serde(default = "default_title_font_pt")]
    pub title_font_size_pt: f32,
    #[serde(default = "default_title_color")]
    pub title_color: String,
    #[serde(default = "default_subtitle_font_pt")]
    pub subtitle_font_size_pt: f32,
    #[serde(default = "default_subtitle_color")]
    pub subtitle_color: String,
    #[serde(default = "default_one_f32")]
    pub legend_scale: f32,
    #[serde(default = "default_offset_mm")]
    pub legend_offset_mm: f32,
    #[serde(default = "default_one_f32")]
    pub scale_bar_scale: f32,
    #[serde(default = "default_offset_mm")]
    pub scale_bar_offset_mm: f32,
    #[serde(default = "default_one_f32")]
    pub north_arrow_scale: f32,
    #[serde(default = "default_offset_mm")]
    pub north_arrow_offset_mm: f32,
}

fn default_title_font_pt() -> f32 { 18.0 }
fn default_title_color() -> String { "#111827".to_string() }
fn default_subtitle_font_pt() -> f32 { 11.0 }
fn default_subtitle_color() -> String { "#4b5563".to_string() }
fn default_offset_mm() -> f32 { 4.0 }

impl Default for PrintLayoutSpec {
    fn default() -> Self {
        Self {
            show_title: true,
            show_legend: true,
            legend_position: CornerPosition::default(),
            show_scale_bar: true,
            scale_bar_position: ScaleBarPosition::default(),
            show_north_arrow: true,
            north_arrow_position: NorthArrowPosition::default(),
            show_border: true,
            show_graticule: false,
            title_font_size_pt: default_title_font_pt(),
            title_color: default_title_color(),
            subtitle_font_size_pt: default_subtitle_font_pt(),
            subtitle_color: default_subtitle_color(),
            legend_scale: 1.0,
            legend_offset_mm: default_offset_mm(),
            scale_bar_scale: 1.0,
            scale_bar_offset_mm: default_offset_mm(),
            north_arrow_scale: 1.0,
            north_arrow_offset_mm: default_offset_mm(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PrintIssueSeverity {
    Error,
    Warning,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrintValidationIssue {
    pub code: String,
    pub severity: PrintIssueSeverity,
    pub message: String,
    pub field: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrintEstimateResult {
    pub valid: bool,
    pub width_px: u32,
    pub height_px: u32,
    pub map_width_px: u32,
    pub map_height_px: u32,
    pub fitted_bbox_4326: [f64; 4],
    pub fitted_extent_3857: [f64; 4],
    pub resolved_zoom: Option<u8>,
    pub ideal_zoom: Option<f64>,
    pub tiles_x: u32,
    pub tiles_y: u32,
    pub tiles_total: u32,
    #[serde(rename = "estimatedPeakMemoryMiB")]
    pub estimated_peak_memory_mib: u32,
    pub estimated_file_size_min_bytes: u64,
    pub estimated_file_size_max_bytes: u64,
    pub available_disk_bytes: Option<u64>,
    pub issues: Vec<PrintValidationIssue>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PrintJobStatus {
    Queued,
    Validating,
    FetchingTiles,
    LoadingLayers,
    Rendering,
    Finalizing,
    Completed,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrintJobProgressEvent {
    pub job_id: String,
    pub status: PrintJobStatus,
    pub stage: String,
    pub progress: f32,
    pub tiles_done: u32,
    pub tiles_total: u32,
    pub failed_tiles: u32,
    pub bands_done: u32,
    pub bands_total: u32,
    pub message: String,
    pub output_path: Option<String>,
    pub output_bytes: Option<u64>,
    pub duration_ms: Option<u64>,
    pub skipped_geometries: u64,
    pub warnings: Vec<String>,
    pub error: Option<String>,
}

pub fn estimate_print_job_impl(
    spec: &PrintJobSpec,
    opts: &crate::ExportRuntimeOptions,
) -> PrintEstimateResult {
    let mut issues = Vec::new();

    if !spec.basemap.is_enabled() && !spec.layers.iter().any(|l| l.visible) {
        issues.push(PrintValidationIssue {
            code: "ERR_EMPTY_CONTENT".to_string(),
            severity: PrintIssueSeverity::Error,
            message: "请至少启用一个底图或勾选至少一个可见矢量图层后再出图。".to_string(),
            field: Some("layers".to_string()),
        });
    }

    // Validate page & DPI
    let page_valid_nums = spec.page.width_mm.is_finite()
        && spec.page.height_mm.is_finite()
        && spec.page.margin_mm.is_finite()
        && spec.page.width_mm >= 10.0
        && spec.page.width_mm <= 5000.0
        && spec.page.height_mm >= 10.0
        && spec.page.height_mm <= 5000.0
        && spec.page.margin_mm >= 0.0
        && spec.page.margin_mm <= 100.0
        && 2.0 * spec.page.margin_mm < spec.page.width_mm.min(spec.page.height_mm);
    if !page_valid_nums {
        issues.push(PrintValidationIssue {
            code: "ERR_INVALID_PAGE_SIZE".to_string(),
            severity: PrintIssueSeverity::Error,
            message: "物理尺寸或页边距无效：页边距的两倍必须小于纸张宽度与高度。".to_string(),
            field: Some("page".to_string()),
        });
    }

    if spec.page.dpi < 72 || spec.page.dpi > 1200 {
        issues.push(PrintValidationIssue {
            code: "ERR_INVALID_DPI".to_string(),
            severity: PrintIssueSeverity::Error,
            message: "DPI 须在 72 ~ 1200 之间，请调整分辨率后重试。".to_string(),
            field: Some("page.dpi".to_string()),
        });
    }

    // Validate extent
    let (extent_valid, extent_out_of_range) = validate_extent(&spec.extent);
    if !extent_valid {
        issues.push(PrintValidationIssue {
            code: "ERR_INVALID_EXTENT".to_string(),
            severity: PrintIssueSeverity::Error,
            message: "出图范围无效：请确保西经小于东经、南纬小于北纬，且坐标/比例尺为有效数值。".to_string(),
            field: Some("extent".to_string()),
        });
    } else if extent_out_of_range {
        issues.push(PrintValidationIssue {
            code: "ERR_EXTENT_OUT_OF_RANGE".to_string(),
            severity: PrintIssueSeverity::Error,
            message: "经纬度范围超出有效值域（经度 [-180, 180]，纬度 [-90, 90]）。".to_string(),
            field: Some("extent".to_string()),
        });
    }

    // Pixel computation (best-effort even when extent has errors)
    let width_px = if spec.page.width_mm.is_finite() && spec.page.width_mm > 0.0 {
        crate::crs::mm_to_px_round(spec.page.width_mm, spec.page.dpi)
    } else {
        0
    };
    let height_px = if spec.page.height_mm.is_finite() && spec.page.height_mm > 0.0 {
        crate::crs::mm_to_px_round(spec.page.height_mm, spec.page.dpi)
    } else {
        0
    };
    let margin_px = if spec.page.margin_mm.is_finite() && spec.page.margin_mm >= 0.0 {
        crate::crs::mm_to_px_round(spec.page.margin_mm, spec.page.dpi)
    } else {
        0
    };
    let title_reserve_px = if spec.has_visible_title() {
        crate::crs::mm_to_px_round(TITLE_RESERVE_MM, spec.page.dpi)
    } else {
        0
    };
    let raw_map_w = width_px.saturating_sub(margin_px.saturating_mul(2));
    let raw_map_h = height_px
        .saturating_sub(margin_px.saturating_mul(2))
        .saturating_sub(title_reserve_px);
    let total_px = (width_px as u64) * (height_px as u64);

    if width_px < MIN_SINGLE_SIDE_PX
        || width_px > MAX_SINGLE_SIDE_PX
        || height_px < MIN_SINGLE_SIDE_PX
        || height_px > MAX_SINGLE_SIDE_PX
        || total_px > MAX_TOTAL_PIXELS
        || raw_map_w < 32
        || raw_map_h < 32
    {
        issues.push(PrintValidationIssue {
            code: "ERR_PIXEL_OUT_OF_BOUNDS".to_string(),
            severity: PrintIssueSeverity::Error,
            message: "输出画布尺寸超出允许范围（单边需在 100 ~ 30,000 px，有效绘图区不少于 32 px）。".to_string(),
            field: Some("page".to_string()),
        });
    } else {
        match opts.platform {
            RuntimePlatform::Web => {
                if width_px > WEB_WARN_SINGLE_SIDE_PX
                    || height_px > WEB_WARN_SINGLE_SIDE_PX
                    || total_px > WEB_WARN_TOTAL_PIXELS
                {
                    issues.push(PrintValidationIssue {
                        code: "WARN_LARGE_PIXELS_WEB".to_string(),
                        severity: PrintIssueSeverity::Warning,
                        message: format!(
                            "当前输出规格为 {width_px} × {height_px} px，耗时与磁盘占用较高；建议确认磁盘空间充足后继续，或适当降低 DPI。"
                        ),
                        field: Some("page".to_string()),
                    });
                }
            }
            RuntimePlatform::RustNative => {
                if width_px > RUST_WARN_SINGLE_SIDE_PX
                    || height_px > RUST_WARN_SINGLE_SIDE_PX
                    || total_px > RUST_WARN_TOTAL_PIXELS
                {
                    issues.push(PrintValidationIssue {
                        code: "WARN_LARGE_PIXELS_RUST".to_string(),
                        severity: PrintIssueSeverity::Warning,
                        message: format!(
                            "当前超大幅面规格为 {width_px} × {height_px} px，渲染耗时与磁盘占用较大，请确认磁盘空间充足后继续。"
                        ),
                        field: Some("page".to_string()),
                    });
                }
            }
        }
    }

    // Validate basemap
    if spec.basemap.is_enabled() {
        let url_trim = spec.basemap.url_template.trim();
        let lower = url_trim.to_ascii_lowercase();
        let valid_scheme = lower.starts_with("http://") || lower.starts_with("https://");
        let has_placeholders =
            url_trim.contains("{z}") && url_trim.contains("{x}") && url_trim.contains("{y}");
        if !valid_scheme || !has_placeholders {
            issues.push(PrintValidationIssue {
                code: "ERR_INVALID_BASEMAP_URL".to_string(),
                severity: PrintIssueSeverity::Error,
                message: "底图 URL 模板无效：必须以 http:// 或 https:// 开头，并包含 {z}、{x} 和 {y}。".to_string(),
                field: Some("basemap.urlTemplate".to_string()),
            });
        }

        let bad_fixed = spec.basemap.zoom_mode == ZoomMode::Fixed
            && match spec.basemap.fixed_zoom {
                Some(z) => z > 22,
                None => true,
            };
        let bad_range = spec.basemap.min_zoom > spec.basemap.max_zoom || spec.basemap.max_zoom > 22;
        if bad_fixed || bad_range {
            issues.push(PrintValidationIssue {
                code: "ERR_INVALID_FIXED_ZOOM".to_string(),
                severity: PrintIssueSeverity::Error,
                message: "已选择锁定瓦片层级，请填写 0 ~ 22 之间的有效层级 z。".to_string(),
                field: Some("basemap.fixedZoom".to_string()),
            });
        }
    }

    // Validate colors
    issues.extend(validate_spec_colors(spec));

    // Validate layers: missing files, inline threshold, missing source CRS warning
    let mut total_source_bytes: u64 = 0;
    for (idx, layer) in spec.layers.iter().enumerate() {
        match &layer.source {
            PrintLayerSource::LocalFile {
                path, source_crs, ..
            } => {
                let p = std::path::Path::new(path);
                if layer.visible && (path.trim().is_empty() || !p.is_file()) {
                    issues.push(PrintValidationIssue {
                        code: "ERR_SOURCE_FILE_MISSING".to_string(),
                        severity: PrintIssueSeverity::Error,
                        message: format!(
                            "图层「{}」引用的文件不存在：{}，请重新选择或移除该图层。",
                            layer.name, path
                        ),
                        field: Some(format!("layers[{idx}].source.path")),
                    });
                } else if let Ok(meta) = std::fs::metadata(p) {
                    total_source_bytes = total_source_bytes.saturating_add(meta.len());
                    if layer.visible && source_crs.as_deref().map(str::trim).unwrap_or("").is_empty()
                    {
                        if let Some(ext) = p.extension().and_then(|e| e.to_str()) {
                            let ext_l = ext.to_ascii_lowercase();
                            if (ext_l == "geojson" || ext_l == "geojsonl" || ext_l == "ndjson")
                                && quick_geojson_file_exceeds_lonlat(p)
                            {
                                issues.push(PrintValidationIssue {
                                    code: "WARN_MISSING_SOURCE_CRS".to_string(),
                                    severity: PrintIssueSeverity::Warning,
                                    message: format!(
                                        "图层「{}」缺少坐标系定义且坐标数值较大，当前按 EPSG:4326 解析可能出现位置偏移。",
                                        layer.name
                                    ),
                                    field: Some(format!("layers[{idx}].source.sourceCrs")),
                                });
                            }
                        }
                    }
                }
            }
            PrintLayerSource::GeojsonFile { path, source_crs } => {
                let p = std::path::Path::new(path);
                if layer.visible && (path.trim().is_empty() || !p.is_file()) {
                    issues.push(PrintValidationIssue {
                        code: "ERR_SOURCE_FILE_MISSING".to_string(),
                        severity: PrintIssueSeverity::Error,
                        message: format!(
                            "图层「{}」引用的文件不存在：{}，请重新选择或移除该图层。",
                            layer.name, path
                        ),
                        field: Some(format!("layers[{idx}].source.path")),
                    });
                } else if let Ok(meta) = std::fs::metadata(p) {
                    total_source_bytes = total_source_bytes.saturating_add(meta.len());
                    if layer.visible
                        && source_crs.as_deref().map(str::trim).unwrap_or("").is_empty()
                        && quick_geojson_file_exceeds_lonlat(p)
                    {
                        issues.push(PrintValidationIssue {
                            code: "WARN_MISSING_SOURCE_CRS".to_string(),
                            severity: PrintIssueSeverity::Warning,
                            message: format!(
                                "图层「{}」缺少坐标系定义且坐标数值较大，当前按 EPSG:4326 解析可能出现位置偏移。",
                                layer.name
                            ),
                            field: Some(format!("layers[{idx}].source.sourceCrs")),
                        });
                    }
                }
            }
            PrintLayerSource::InlineGeojson {
                feature_collection,
                source_crs,
            } => {
                let feat_count = feature_collection
                    .get("features")
                    .and_then(|v| v.as_array())
                    .map(|a| a.len())
                    .unwrap_or(0);
                let byte_len = serde_json::to_vec(feature_collection)
                    .map(|v| v.len())
                    .unwrap_or(usize::MAX);
                total_source_bytes = total_source_bytes.saturating_add(byte_len as u64);

                let (max_feats, max_bytes) = match opts.platform {
                    RuntimePlatform::Web => (WEB_INLINE_MAX_FEATURES, WEB_INLINE_MAX_BYTES),
                    RuntimePlatform::RustNative => (RUST_INLINE_MAX_FEATURES, RUST_INLINE_MAX_BYTES),
                };
                if feat_count > max_feats || byte_len > max_bytes {
                    issues.push(PrintValidationIssue {
                        code: "ERR_INLINE_THRESHOLD".to_string(),
                        severity: PrintIssueSeverity::Error,
                        message: "内联矢量数据超出安全限制，请转为临时 GeoJSON 文件后提交后台出图。".to_string(),
                        field: Some(format!("layers[{idx}].source")),
                    });
                }
                if layer.visible
                    && source_crs.as_deref().map(str::trim).unwrap_or("").is_empty()
                    && json_value_exceeds_lonlat(feature_collection)
                {
                    issues.push(PrintValidationIssue {
                        code: "WARN_MISSING_SOURCE_CRS".to_string(),
                        severity: PrintIssueSeverity::Warning,
                        message: format!(
                            "图层「{}」缺少坐标系定义且坐标数值较大，当前按 EPSG:4326 解析可能出现位置偏移。",
                            layer.name
                        ),
                        field: Some(format!("layers[{idx}].source.sourceCrs")),
                    });
                }
            }
        }

        if layer.visible {
            check_icon_paths(layer, idx, &mut issues);
        }
    }

    // Geometry, zoom, tile count
    let geom = if extent_valid && !extent_out_of_range {
        crate::crs::compute_canvas_geometry(spec)
    } else {
        None
    };

    let (
        fitted_bbox_4326,
        fitted_extent_3857,
        resolved_zoom,
        ideal_zoom,
        tiles_x,
        tiles_y,
        tiles_total,
    ) = if let Some(ref g) = geom {
        if g.lat_clamped {
            issues.push(PrintValidationIssue {
                code: "WARN_LATITUDE_CLAMPED".to_string(),
                severity: PrintIssueSeverity::Warning,
                message: "Web Mercator 投影有效纬度范围为 [-85.0511°, 85.0511°]，超出极区部分将自动截断。".to_string(),
                field: Some("extent".to_string()),
            });
        }
        if g.zoom_clamped {
            if let (Some(iz), Some(az)) = (g.ideal_zoom, g.resolved_zoom) {
                issues.push(PrintValidationIssue {
                    code: "WARN_ZOOM_CLAMPED".to_string(),
                    severity: PrintIssueSeverity::Warning,
                    message: format!(
                        "理想印刷层级为 z={:.2}，已按底图最大/最小层级限制调整为 z={}，放大后底图可能略显模糊。",
                        iz, az
                    ),
                    field: Some("basemap".to_string()),
                });
            }
        }
        let (tx, ty, tt) = if let Some(grid) = g.tile_grid {
            let tt_u32 = grid.tiles_total.min(u32::MAX as u64) as u32;
            if grid.tiles_total > MAX_TILES_HARD_LIMIT as u64 {
                issues.push(PrintValidationIssue {
                    code: "ERR_TILES_HARD_LIMIT".to_string(),
                    severity: PrintIssueSeverity::Error,
                    message: format!(
                        "预计需拉取 {} 张瓦片，已超出单次安全上限（10,000 张）。请缩小出图范围、降低 DPI 或手动锁定更低的缩放层级 z。",
                        grid.tiles_total
                    ),
                    field: Some("basemap".to_string()),
                });
            } else if grid.tiles_total > WARN_TILES_THRESHOLD as u64 {
                issues.push(PrintValidationIssue {
                    code: "WARN_TOO_MANY_TILES".to_string(),
                    severity: PrintIssueSeverity::Warning,
                    message: format!(
                        "预计需下载 {} 张底图瓦片（层级 z={}），耗时可能较长且存在被瓦片服务限流的风险，建议锁定更低层级或缩小范围。",
                        grid.tiles_total, grid.zoom
                    ),
                    field: Some("basemap".to_string()),
                });
            }
            (grid.tiles_x, grid.tiles_y, tt_u32)
        } else {
            (0, 0, 0)
        };
        (
            g.fitted_bbox_4326,
            g.fitted_extent_3857,
            g.resolved_zoom,
            g.ideal_zoom,
            tx,
            ty,
            tt,
        )
    } else {
        ([0.0; 4], [0.0; 4], None, None, 0, 0, 0)
    };

    // Peak memory estimate (PRD §6.4)
    let band_rows = height_px.min(DEFAULT_BAND_HEIGHT_PX) as u64;
    let m_band = 2u64 * (width_px as u64) * band_rows * 4;
    let tile_slots = if spec.basemap.is_enabled() {
        (tiles_x as u64 * 2 + spec.basemap.max_concurrency.clamp(1, 16) as u64).min(256)
    } else {
        0
    };
    let m_tile = tile_slots * (256 * 256 * 4);
    let m_vec = ((24 * 1024 * 1024) as u64 + total_source_bytes / 4)
        .clamp(24 * 1024 * 1024, 80 * 1024 * 1024);
    let m_enc = 24 * 1024 * 1024u64;
    let estimated_peak_memory_mib = (m_band + m_tile + m_vec + m_enc).div_ceil(1024 * 1024) as u32;

    // File size estimate (PRD §6.5)
    let (est_min_bytes, est_max_bytes) = estimate_file_size_range(
        total_px,
        spec.output.format,
        spec.output.jpeg_quality,
        spec.output.geotiff_compression,
    );

    if spec.output.format == OutputFormat::GeoTiff
        && total_px.saturating_mul(4) > 3_758_096_384
    {
        issues.push(PrintValidationIssue {
            code: "WARN_TIFF_BIGTIFF".to_string(),
            severity: PrintIssueSeverity::Warning,
            message: "GeoTIFF 输出体积较大，后台将自动启用 BigTIFF 与 LZW 分块压缩以确保文件可读。".to_string(),
            field: Some("output.geotiffCompression".to_string()),
        });
    }

    // Validate output path and disk space
    if let Err(reason) = validate_output_path(&spec.output.path, spec.output.format) {
        issues.push(PrintValidationIssue {
            code: "ERR_OUTPUT_PATH_INVALID".to_string(),
            severity: PrintIssueSeverity::Error,
            message: format!("输出路径无效或无写入权限（{reason}），请重新选择可写目录与文件名。"),
            field: Some("output.path".to_string()),
        });
    }

    let available_disk_bytes = query_available_disk_bytes(&spec.output.path);
    if let Some(avail) = available_disk_bytes {
        if avail < est_min_bytes {
            let avail_mb = avail / (1024 * 1024);
            let need_mb = est_min_bytes.div_ceil(1024 * 1024);
            issues.push(PrintValidationIssue {
                code: "ERR_DISK_SPACE_CRITICAL".to_string(),
                severity: PrintIssueSeverity::Error,
                message: format!(
                    "目标磁盘剩余空间不足（可用 {avail_mb} MiB，预计至少需要 {need_mb} MiB），无法启动出图。"
                ),
                field: Some("output.path".to_string()),
            });
        } else {
            let tight_threshold = ((est_max_bytes as f64) * 1.5) as u64;
            let tight_threshold = tight_threshold.max(100 * 1024 * 1024);
            if avail < tight_threshold {
                let avail_mb = avail / (1024 * 1024);
                let est_mb = est_max_bytes.div_ceil(1024 * 1024);
                issues.push(PrintValidationIssue {
                    code: "WARN_DISK_SPACE_TIGHT".to_string(),
                    severity: PrintIssueSeverity::Warning,
                    message: format!(
                        "目标磁盘可用空间较紧张（剩余 {avail_mb} MiB，预计输出约 {est_mb} MiB），建议清理空间后再执行。"
                    ),
                    field: Some("output.path".to_string()),
                });
            }
        }
    }

    let valid = !issues
        .iter()
        .any(|i| i.severity == PrintIssueSeverity::Error);

    PrintEstimateResult {
        valid,
        width_px,
        height_px,
        map_width_px: raw_map_w.max(1),
        map_height_px: raw_map_h.max(1),
        fitted_bbox_4326,
        fitted_extent_3857,
        resolved_zoom,
        ideal_zoom,
        tiles_x,
        tiles_y,
        tiles_total,
        estimated_peak_memory_mib,
        estimated_file_size_min_bytes: est_min_bytes,
        estimated_file_size_max_bytes: est_max_bytes,
        available_disk_bytes,
        issues,
    }
}

fn validate_extent(extent: &PrintExtentSpec) -> (bool, bool) {
    match extent.mode {
        ExtentMode::Bbox => {
            let (Some(min_x), Some(min_y), Some(max_x), Some(max_y)) =
                (extent.min_x, extent.min_y, extent.max_x, extent.max_y)
            else {
                return (false, false);
            };
            if !min_x.is_finite()
                || !min_y.is_finite()
                || !max_x.is_finite()
                || !max_y.is_finite()
                || min_x >= max_x
                || min_y >= max_y
            {
                return (false, false);
            }
            let out = match extent.crs {
                ExtentCrs::Epsg4326 => {
                    min_x < -180.0 || max_x > 180.0 || min_y < -90.0 || max_y > 90.0
                }
                ExtentCrs::Epsg3857 => false,
            };
            (true, out)
        }
        ExtentMode::CenterScale => {
            let (Some(lon), Some(lat), Some(scale)) = (
                extent.center_lon,
                extent.center_lat,
                extent.scale_denominator,
            ) else {
                return (false, false);
            };
            if !lon.is_finite() || !lat.is_finite() || !scale.is_finite() || scale <= 0.0 {
                return (false, false);
            }
            let out = !(-180.0..=180.0).contains(&lon) || !(-90.0..=90.0).contains(&lat);
            (true, out)
        }
    }
}

fn estimate_file_size_range(
    total_px: u64,
    format: OutputFormat,
    jpeg_quality: u8,
    compression: GeoTiffCompression,
) -> (u64, u64) {
    let px = total_px as f64;
    match format {
        OutputFormat::Png => {
            let min_b = (px * 4.0 * 0.15).round() as u64;
            let max_b = (px * 4.0 * 0.60).round() as u64;
            (min_b, max_b.max(min_b))
        }
        OutputFormat::Jpeg => {
            let q = (jpeg_quality.clamp(1, 100) as f64) / 100.0;
            let est = px * 3.0 * (0.04 + 0.16 * q * q);
            let min_b = (est * 0.5).round() as u64;
            let max_b = (est * 1.6).round() as u64;
            (min_b, max_b.max(min_b))
        }
        OutputFormat::GeoTiff => match compression {
            GeoTiffCompression::None => {
                let raw = (px * 4.0).round() as u64;
                (raw, raw.saturating_add(1024 * 1024))
            }
            GeoTiffCompression::Lzw | GeoTiffCompression::Deflate => {
                let min_b = (px * 4.0 * 0.30).round() as u64;
                let max_b = (px * 4.0 * 0.75).round() as u64;
                (min_b, max_b.max(min_b))
            }
        },
        OutputFormat::Pdf => {
            let q = (jpeg_quality.clamp(1, 100) as f64) / 100.0;
            let est = px * 3.0 * (0.04 + 0.16 * q * q) * 1.1;
            let min_b = (est * 0.5).round() as u64;
            let max_b = (est * 1.6).round() as u64;
            (min_b, max_b.max(min_b))
        }
    }
}

fn validate_output_path(raw: &str, format: OutputFormat) -> Result<(), String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("输出路径为空".to_string());
    }
    let path = std::path::Path::new(trimmed);
    if path.is_dir() {
        return Err("路径指向已有目录".to_string());
    }
    let Some(file_name) = path.file_name().and_then(|s| s.to_str()) else {
        return Err("缺少文件名".to_string());
    };
    if file_name.trim().is_empty() {
        return Err("文件名为空".to_string());
    }
    if file_name
        .chars()
        .any(|c| matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*') || c.is_control())
    {
        return Err("文件名包含非法字符".to_string());
    }
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        let ext_l = ext.to_ascii_lowercase();
        let valid_ext = match format {
            OutputFormat::Png => ext_l == "png",
            OutputFormat::Jpeg => ext_l == "jpg" || ext_l == "jpeg",
            OutputFormat::GeoTiff => ext_l == "tif" || ext_l == "tiff",
            OutputFormat::Pdf => ext_l == "pdf",
        };
        if !valid_ext {
            return Err(format!("扩展名 .{ext} 与输出格式不匹配"));
        }
    }
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            if parent.exists() {
                if !parent.is_dir() {
                    return Err("父路径不是目录".to_string());
                }
                if let Ok(meta) = std::fs::metadata(parent) {
                    if meta.permissions().readonly() {
                        return Err("目标目录为只读".to_string());
                    }
                }
            }
        }
    }
    Ok(())
}

fn check_icon_paths(
    layer: &PrintLayerSpec,
    idx: usize,
    issues: &mut Vec<PrintValidationIssue>,
) {
    let mut check = |sym: &PrintSymbolSpec, field_path: String| {
        if let PrintSymbolSpec::Point {
            icon_path: Some(p),
            ..
        } = sym
        {
            let trimmed = p.trim();
            if !trimmed.is_empty() && !std::path::Path::new(trimmed).is_file() {
                issues.push(PrintValidationIssue {
                    code: "ERR_SOURCE_FILE_MISSING".to_string(),
                    severity: PrintIssueSeverity::Error,
                    message: format!(
                        "图层「{}」引用的文件不存在：{}，请重新选择或移除该图层。",
                        layer.name, p
                    ),
                    field: Some(field_path),
                });
            }
        }
    };
    check(
        &layer.style.default_symbol,
        format!("layers[{idx}].style.defaultSymbol.iconPath"),
    );
    for (r_idx, rule) in layer.style.rules.iter().enumerate() {
        check(
            &rule.symbol,
            format!("layers[{idx}].style.rules[{r_idx}].symbol.iconPath"),
        );
    }
}

fn quick_geojson_file_exceeds_lonlat(path: &std::path::Path) -> bool {
    let Ok(file) = std::fs::File::open(path) else {
        return false;
    };
    use std::io::{BufRead, BufReader};
    let reader = BufReader::new(file);
    for line in reader.lines().take(32).flatten() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
            if json_value_exceeds_lonlat(&val) {
                return true;
            }
        }
    }
    false
}

fn json_value_exceeds_lonlat(val: &Value) -> bool {
    if let Some(features) = val.get("features").and_then(|v| v.as_array()) {
        for f in features.iter().take(64) {
            if let Some(geom) = f.get("geometry") {
                if geom_exceeds_lonlat(geom) {
                    return true;
                }
            }
        }
        return false;
    }
    if let Some(geom) = val.get("geometry") {
        return geom_exceeds_lonlat(geom);
    }
    geom_exceeds_lonlat(val)
}

fn geom_exceeds_lonlat(geom: &Value) -> bool {
    if let Some(coords) = geom.get("coordinates") {
        return coords_exceed_lonlat(coords, 0);
    }
    if let Some(geoms) = geom.get("geometries").and_then(|v| v.as_array()) {
        return geoms.iter().take(8).any(geom_exceeds_lonlat);
    }
    false
}

fn coords_exceed_lonlat(val: &Value, depth: u8) -> bool {
    if depth > 6 {
        return false;
    }
    let Some(arr) = val.as_array() else {
        return false;
    };
    if arr.len() >= 2 {
        if let (Some(x), Some(y)) = (arr[0].as_f64(), arr[1].as_f64()) {
            return x.abs() > 180.0 || y.abs() > 90.0;
        }
    }
    arr.iter().take(16).any(|v| coords_exceed_lonlat(v, depth + 1))
}

#[cfg(windows)]
fn query_available_disk_bytes(output_path: &str) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    extern "system" {
        fn GetDiskFreeSpaceExW(
            lpDirectoryName: *const u16,
            lpFreeBytesAvailableToCaller: *mut u64,
            lpTotalNumberOfBytes: *mut u64,
            lpTotalNumberOfFreeBytes: *mut u64,
        ) -> i32;
    }

    let trimmed = output_path.trim();
    if trimmed.is_empty() {
        return None;
    }
    let path = std::path::Path::new(trimmed);
    let mut probe = path.parent().unwrap_or(path);
    while !probe.as_os_str().is_empty() && !probe.exists() {
        match probe.parent() {
            Some(p) if !p.as_os_str().is_empty() => probe = p,
            _ => break,
        }
    }
    let target = if probe.as_os_str().is_empty() || !probe.exists() {
        std::env::current_dir().ok()?
    } else {
        probe.to_path_buf()
    };

    let mut wide: Vec<u16> = target.as_os_str().encode_wide().collect();
    wide.push(0);
    let mut avail: u64 = 0;
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut avail as *mut u64,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if ok != 0 {
        Some(avail)
    } else {
        None
    }
}

#[cfg(not(windows))]
fn query_available_disk_bytes(_output_path: &str) -> Option<u64> {
    None
}

/// Validates `#RRGGBB` or `#RRGGBBAA` hex color strings.
pub fn parse_hex_color(raw: &str) -> Option<[u8; 4]> {
    let s = raw.trim();
    let hex = s.strip_prefix('#')?;
    if hex.len() != 6 && hex.len() != 8 {
        return None;
    }
    if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
    let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
    let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
    let a = if hex.len() == 8 {
        u8::from_str_radix(&hex[6..8], 16).ok()?
    } else {
        255
    };
    Some([r, g, b, a])
}

#[inline]
pub fn is_valid_hex_color(raw: &str) -> bool {
    parse_hex_color(raw).is_some()
}

/// Validates all color strings in `PrintJobSpec` (`output.backgroundColor`,
/// symbol colors, and label colors), returning `ERR_INVALID_COLOR` issues.
pub fn validate_spec_colors(spec: &PrintJobSpec) -> Vec<PrintValidationIssue> {
    let mut issues = Vec::new();
    let mut check_color = |value: &str, field: String| {
        if !is_valid_hex_color(value) {
            issues.push(PrintValidationIssue {
                code: "ERR_INVALID_COLOR".to_string(),
                severity: PrintIssueSeverity::Error,
                message: format!(
                    "颜色值 \"{value}\" 格式无效（{field}），须为 #RRGGBB 或 #RRGGBBAA。"
                ),
                field: Some(field),
            });
        }
    };

    check_color(
        &spec.output.background_color,
        "output.backgroundColor".to_string(),
    );

    for (idx, layer) in spec.layers.iter().enumerate() {
        check_symbol_colors(&layer.style.default_symbol, &format!("layers[{idx}].style.defaultSymbol"), &mut check_color);
        for (r_idx, rule) in layer.style.rules.iter().enumerate() {
            check_symbol_colors(
                &rule.symbol,
                &format!("layers[{idx}].style.rules[{r_idx}].symbol"),
                &mut check_color,
            );
        }
        check_color(&layer.label.color, format!("layers[{idx}].label.color"));
        check_color(
            &layer.label.halo_color,
            format!("layers[{idx}].label.haloColor"),
        );
    }

    issues
}

fn check_symbol_colors<F>(sym: &PrintSymbolSpec, prefix: &str, check: &mut F)
where
    F: FnMut(&str, String),
{
    match sym {
        PrintSymbolSpec::Point {
            color,
            stroke_color,
            ..
        } => {
            check(color, format!("{prefix}.color"));
            check(stroke_color, format!("{prefix}.strokeColor"));
        }
        PrintSymbolSpec::Line { color, .. } => {
            check(color, format!("{prefix}.color"));
        }
        PrintSymbolSpec::Polygon {
            fill_color,
            stroke_color,
            ..
        } => {
            check(fill_color, format!("{prefix}.fillColor"));
            check(stroke_color, format!("{prefix}.strokeColor"));
        }
    }
}

fn default_version() -> u32 {
    PRINT_JOB_SPEC_VERSION
}
fn default_width_mm() -> f64 {
    1000.0
}
fn default_height_mm() -> f64 {
    1000.0
}
fn default_dpi() -> u32 {
    254
}
fn default_margin_mm() -> f64 {
    12.0
}
fn default_jpeg_quality() -> u8 {
    90
}
fn default_background_color() -> String {
    "#ffffff".to_string()
}
fn default_max_zoom() -> u8 {
    19
}
fn default_one_f32() -> f32 {
    1.0
}
fn default_max_concurrency() -> usize {
    6
}
fn default_timeout_sec() -> u64 {
    15
}
fn default_retries() -> u32 {
    2
}
fn default_true() -> bool {
    true
}
fn default_point_size_mm() -> f32 {
    4.0
}
fn default_brand_blue() -> String {
    "#1677ff".to_string()
}
fn default_white() -> String {
    "#ffffff".to_string()
}
fn default_point_stroke_mm() -> f32 {
    0.4
}
fn default_line_width_mm() -> f32 {
    0.6
}
fn default_poly_fill_opacity() -> f32 {
    0.35
}
fn default_poly_stroke_blue() -> String {
    "#0958d9".to_string()
}
fn default_poly_stroke_mm() -> f32 {
    0.5
}
fn default_font_size_pt() -> f32 {
    10.0
}
fn default_label_color() -> String {
    "#1f2937".to_string()
}
fn default_halo_width_mm() -> f32 {
    0.5
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn basemap_enabled_fallback_matches_arbitration() {
        let mut bm = PrintBasemapSpec::default();
        assert!(!bm.is_enabled());

        bm.url_template = "https://tile.openstreetmap.org/{z}/{x}/{y}.png".to_string();
        assert!(bm.is_enabled());

        bm.enabled = Some(false);
        assert!(!bm.is_enabled());

        let json = r#"{"urlTemplate":"https://example.com/{z}/{x}/{y}.png"}"#;
        let parsed: PrintBasemapSpec = serde_json::from_str(json).expect("parse basemap");
        assert!(parsed.enabled.is_none());
        assert!(parsed.is_enabled());
    }

    #[test]
    fn empty_title_does_not_inject_default_or_reserve_space() {
        let spec = PrintJobSpec {
            version: 1,
            title: "   ".to_string(),
            subtitle: "".to_string(),
            extent: PrintExtentSpec::default(),
            page: PrintPageSpec::default(),
            output: PrintOutputSpec::default(),
            basemap: PrintBasemapSpec::default(),
            layers: Vec::new(),
            layout: PrintLayoutSpec::default(),
        };
        assert!(!spec.has_visible_title());
    }

    #[test]
    fn hex_color_validation_accepts_6_and_8_digits_only() {
        assert_eq!(parse_hex_color("#1677ff"), Some([0x16, 0x77, 0xff, 0xff]));
        assert_eq!(parse_hex_color("#1677ff80"), Some([0x16, 0x77, 0xff, 0x80]));
        assert!(parse_hex_color("#fff").is_none());
        assert!(parse_hex_color("1677ff").is_none());
        assert!(parse_hex_color("#1677fg").is_none());
    }
}
