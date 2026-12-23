# 超大幅面高清地图配图与后台出图 — 架构与技术设计说明书

> **范围标注**：`[shared]` + `[web+rust]`  
> **版本**：v1.0（Phase 0 架构与契约冻结基线）  
> **关联需求**：[large-format-map-print-requirements.md](./large-format-map-print-requirements.md)  
> **关联规划**：[2026-12-23-large-format-map-print.md](../plans/2026-12-23-large-format-map-print.md)  
> **协作规范**：仓库根目录 `AGENTS.md`、[dual-edition-maintenance.md](../../dual-edition-maintenance.md)

---

## 1. 总体架构与双端边界

### 1.1 系统分层架构

本功能采用「**共享出图内核 `[shared]` + 双端轻量取景与表单 UI `[web]` / `[rust]`**」的架构模式：

```text
┌────────────────────────────────────┐   ┌──────────────────────────────────────────┐
│ [rust] crates/app-native           │   │ [web] apps/desktop (React + Ant Design 6)│
│ - print_layout.rs (模态/工作区面板) │   │ - MapPrintModal.tsx (轻量取景 + 配图表单)│
│ - 复用 wgpu/egui 轻量取景与交互框  │   │ - 严禁浏览器 Canvas/SVG 渲染大图         │
│ - 直接读写本地文件与 SQL 完整结果  │   │ - 通过 window.dbStudio.mapPrint 调用 IPC │
└─────────────────┬──────────────────┘   └────────────────────┬─────────────────────┘
                  │ 直接 Rust API 调用                         │ Tauri IPC + Event
                  │                                            ▼
                  │                              ┌──────────────────────────────────┐
                  │                              │ [web] src-tauri/print_commands.rs│
                  │                              │ - map_print_estimate / start       │
                  │                              │ - cancel / open_output           │
                  │                              │ - 事件 map-print://progress      │
                  │                              │ - 解析 bundled gdal/bin 路径     │
                  │                              └──────────────┬───────────────────┘
                  ▼                                             ▼
┌───────────────────────────────────────────────────────────────────────────────────┐
│ [shared] crates/map-export（新增独立 workspace crate）                             │
│ ┌──────────────┐ ┌──────────────┐ ┌──────────────┐ ┌──────────────┐ ┌───────────┐ │
│ │ spec.rs      │ │ crs.rs       │ │ tile.rs      │ │ font.rs      │ │ writer/   │ │
│ │ PrintJobSpec │ │ 4326/3857    │ │ XYZ 异步并发 │ │ 系统字体发现 │ │ png.rs    │ │
│ │ 参数校验     │ │ GCJ02/BD09   │ │ 退避重试     │ │ + 内置开源   │ │ jpeg.rs   │ │
│ │  resource   │ │ GDAL OSR/OCT │ │ 磁盘+LRU缓存 │ │ CJK 字体兜底 │ │ geotiff.rs│ │
│ │ estimate     │ │ 物理单位换算 │ │ 空白占位     │ │ .ttc 支持    │ │ pdf.rs    │ │
│ └──────┬───────┘ └──────┬───────┘ └──────┬───────┘ └──────┬───────┘ └─────┬─────┘ │
│        └────────────────┴────────┬───────┴────────────────┘               │       │
│                                  ▼                                        │       │
│                        ┌─────────────────────────┐                        │       │
│                        │ render/ & layout.rs     │────────────────────────┘       │
│                        │ 512px 条带光栅化管线     │                                │
│                        │ StrTree 空间裁剪         │                                │
│                        │ tiny-skia / resvg 符号   │                                │
│                        │ 中文 Halo + 矩形避让     │                                │
│                        │ 6 项整饰要素排版绘制     │                                │
│                        └─────────────────────────┘                                │
└──────────────────────────────────────┬────────────────────────────────────────────┘
                                       ▼
┌───────────────────────────────────────────────────────────────────────────────────┐
│ [shared] crates/gis-core（现有核心：最小扩展）                                     │
│ - china_crs (GCJ02 / BD09 / WGS84 互转)                                           │
│ - strtree (扁平 R-Tree 空间裁剪)                                                  │
│ - gdal_ffi (矢量读取、GeoTIFF GTiff 写入、OSR/OCT 任意 CRS 重投影)                │
│ - wkb (高速二进制几何解析)                                                        │
└───────────────────────────────────────────────────────────────────────────────────┘
```

### 1.2 双端关键差异化与安全红线

| 维度 | `web` 版（`apps/desktop` + `src-tauri`） | `rust` 版（`crates/app-native`） | 契约一致性 |
|---|---|---|---|
| **取景画布** | 轻量 `<svg>`/`<canvas>`（固定视口尺寸 ≤ 900×520 CSS px，最多显示当前视口 ≤ 24 张底图预览瓦片与简化采样矢量）；**严禁拼大图** | `egui`/`wgpu` 交互画布 + 锁定纵横比的可拖拽打印范围框 | 仅作范围取景与图层预览，不参与出图光栅化 |
| **SQL 完整数据源** | 当 SQL 结果未截断且 `<= 2,000` 要素且 `<= 4 MiB` 时可用 `inlineGeojson`；否则调用 `database:query:export-geojson-temp` 流式导出至临时 `.geojsonl` 走 `geojsonFile` | `<= 20,000` 要素且 `<= 32 MiB` 可用 `inlineGeojson`；超出或原结果已截断则由 `db-core` 流式写入临时 `.geojsonl` 走 `geojsonFile` | 后台 `map-export` 对完整数据渲染，不被预览采样截断 |
| **软告警阈值** | 单边 `> 15,000 px` 或总像素 `> 225,000,000` (`WARN_LARGE_PIXELS_WEB`) | 单边 `> 20,000 px` 或总像素 `> 400,000,000` (`WARN_LARGE_PIXELS_RUST`) | 两端硬上限统一 `30,000 × 30,000 px` 且总像素 `<= 900,000,000` |
| **底图复用** | 读取 `basemap-store.ts` (`db-studio:basemaps:v1`) | 读取 `storage-core::BasemapConfig` | 均映射为 `PrintBasemapSpec`（端内配置无 `headers` 字段，导入默认 `{}`；非 `EPSG:3857` 提示按标准 Web Mercator XYZ 拼接） |

---

## 2. 冻结数据契约（`PrintJobSpec` v1 与关联接口）

所有 JSON 序列化均采用 **`camelCase`** 命名策略，保证 Rust 与 TypeScript 零转换开销。

### 2.1 Rust 核心结构体（`crates/map-export/src/spec.rs`）

```rust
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

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrintExtentSpec {
    #[serde(default)]
    pub mode: ExtentMode,
    #[serde(default)]
    pub crs: ExtentCrs,
    // mode = "bbox" 必填
    pub min_x: Option<f64>,
    pub min_y: Option<f64>,
    pub max_x: Option<f64>,
    pub max_y: Option<f64>,
    // mode = "centerScale" 必填（centerLon/centerLat 为 WGS84 经纬度）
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
    /// 缺省时若 `url_template` 非空则自动视为 `true`，否则为 `false`（通过自定义反序列化或 `Option<bool>` + `effective_enabled()` 解析）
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

impl PrintBasemapSpec {
    #[inline]
    pub fn is_enabled(&self) -> bool {
        self.enabled.unwrap_or_else(|| !self.url_template.trim().is_empty())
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

#[derive(Debug, Clone, Serialize, Deserialize)]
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
    // categorized 规则使用 value（string | number | bool | null）
    pub value: Option<Value>,
    // graduated 规则使用 [min, max) 或闭区间 [min, max]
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
}
```

### 2.2 校验、预估与进度契约（Rust 结构体）

```rust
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
```

### 2.3 TypeScript 对齐接口（`apps/desktop/src/map-print-types.ts`）

```ts
export type PrintJobSpecVersion = 1;
export type ExtentMode = "bbox" | "centerScale";
export type ExtentCrs = "EPSG:4326" | "EPSG:3857";
export type OutputFormat = "png" | "jpeg" | "geotiff" | "pdf";
export type GeoTiffCompression = "lzw" | "deflate" | "none";
export type ZoomMode = "auto" | "fixed";
export type StyleKind = "single" | "categorized" | "graduated";
export type GraduatedMethod = "equalInterval" | "quantile";
export type PointShape = "circle" | "square" | "diamond" | "triangle" | "star" | "cross";
export type LineCapStyle = "butt" | "round" | "square";
export type LineJoinStyle = "miter" | "round" | "bevel";
export type CornerPosition = "top-left" | "top-right" | "bottom-left" | "bottom-right";
export type ScaleBarPosition = "bottom-left" | "bottom-right";
export type NorthArrowPosition = "top-left" | "top-right";

export interface PrintExtentSpec {
  mode: ExtentMode;
  crs: ExtentCrs;
  minX?: number;
  minY?: number;
  maxX?: number;
  maxY?: number;
  centerLon?: number;
  centerLat?: number;
  scaleDenominator?: number;
}

export interface PrintPageSpec {
  widthMm: number;
  heightMm: number;
  dpi: number;
  marginMm: number;
}

export interface PrintOutputSpec {
  path: string;
  format: OutputFormat;
  jpegQuality: number;
  geotiffCompression: GeoTiffCompression;
  transparentBackground: boolean;
  backgroundColor: string;
}

export interface PrintBasemapSpec {
  enabled: boolean;
  urlTemplate: string;
  subdomains: string[];
  zoomMode: ZoomMode;
  fixedZoom: number | null;
  minZoom: number;
  maxZoom: number;
  opacity: number;
  headers: Record<string, string>;
  maxConcurrency: number;
  timeoutSec: number;
  retries: number;
  cacheDir: string | null;
}

export type PrintLayerSource =
  | {
      kind: "localFile";
      path: string;
      layerName?: string | null;
      sourceCrs?: string | null;
      encoding?: string | null;
      openOptions?: string[];
    }
  | {
      kind: "geojsonFile";
      path: string;
      sourceCrs?: string | null;
    }
  | {
      kind: "inlineGeojson";
      featureCollection: Record<string, unknown>;
      sourceCrs?: string | null;
    };

export type PrintSymbolSpec =
  | {
      type: "point";
      shape: PointShape;
      iconPath?: string | null;
      sizeMm: number;
      rotationDeg: number;
      color: string;
      strokeColor: string;
      strokeWidthMm: number;
    }
  | {
      type: "line";
      color: string;
      widthMm: number;
      dashArrayMm: number[];
      lineCap: LineCapStyle;
      lineJoin: LineJoinStyle;
    }
  | {
      type: "polygon";
      fillColor: string;
      fillOpacity: number;
      strokeColor: string;
      strokeWidthMm: number;
      dashArrayMm: number[];
    };

export interface PrintStyleRule {
  label: string;
  value?: string | number | boolean | null;
  min?: number | null;
  max?: number | null;
  inclusiveMax?: boolean;
  symbol: PrintSymbolSpec;
}

export interface PrintStyleSpec {
  kind: StyleKind;
  field?: string | null;
  classificationMethod?: GraduatedMethod | null;
  defaultSymbol: PrintSymbolSpec;
  rules: PrintStyleRule[];
}

export interface PrintLabelSpec {
  enabled: boolean;
  field: string;
  fontFamily?: string | null;
  fontSizePt: number;
  color: string;
  haloColor: string;
  haloWidthMm: number;
  offsetXMm: number;
  offsetYMm: number;
  allowOverlap: boolean;
}

export interface PrintLayerSpec {
  id: string;
  name: string;
  visible: boolean;
  opacity: number;
  source: PrintLayerSource;
  style: PrintStyleSpec;
  label: PrintLabelSpec;
}

export interface PrintLayoutSpec {
  showTitle: boolean;
  showLegend: boolean;
  legendPosition: CornerPosition;
  showScaleBar: boolean;
  scaleBarPosition: ScaleBarPosition;
  showNorthArrow: boolean;
  northArrowPosition: NorthArrowPosition;
  showBorder: boolean;
  showGraticule: boolean;
}

export interface PrintJobSpec {
  version: PrintJobSpecVersion;
  title: string;
  subtitle: string;
  extent: PrintExtentSpec;
  page: PrintPageSpec;
  output: PrintOutputSpec;
  basemap: PrintBasemapSpec;
  layers: PrintLayerSpec[];
  layout: PrintLayoutSpec;
}

export interface PrintValidationIssue {
  code: string;
  severity: "error" | "warning";
  message: string;
  field?: string | null;
}

export interface PrintEstimateResult {
  valid: boolean;
  widthPx: number;
  heightPx: number;
  mapWidthPx: number;
  mapHeightPx: number;
  fittedBbox4326: [number, number, number, number];
  fittedExtent3857: [number, number, number, number];
  resolvedZoom: number | null;
  idealZoom: number | null;
  tilesX: number;
  tilesY: number;
  tilesTotal: number;
  estimatedPeakMemoryMiB: number;
  estimatedFileSizeMinBytes: number;
  estimatedFileSizeMaxBytes: number;
  availableDiskBytes: number | null;
  issues: PrintValidationIssue[];
}

export type PrintJobStatus =
  | "queued"
  | "validating"
  | "fetchingTiles"
  | "loadingLayers"
  | "rendering"
  | "finalizing"
  | "completed"
  | "failed"
  | "cancelled";

export interface PrintJobProgressEvent {
  jobId: string;
  status: PrintJobStatus;
  stage: string;
  progress: number;
  tilesDone: number;
  tilesTotal: number;
  failedTiles: number;
  bandsDone: number;
  bandsTotal: number;
  message: string;
  outputPath?: string | null;
  outputBytes?: number | null;
  durationMs?: number | null;
  skippedGeometries: number;
  warnings: string[];
  error?: string | null;
}
```

### 2.4 `PrintJobSpec` v1 JSON Schema（核心结构校验基准）

```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "$id": "https://db-studio.local/schemas/print-job-spec-v1.json",
  "title": "PrintJobSpec",
  "type": "object",
  "required": ["version", "extent", "page", "output", "basemap", "layers", "layout"],
  "properties": {
    "version": { "const": 1 },
    "title": { "type": "string", "maxLength": 240 },
    "subtitle": { "type": "string", "maxLength": 240 },
    "extent": {
      "type": "object",
      "required": ["mode", "crs"],
      "properties": {
        "mode": { "enum": ["bbox", "centerScale"] },
        "crs": { "enum": ["EPSG:4326", "EPSG:3857"] },
        "minX": { "type": "number" },
        "minY": { "type": "number" },
        "maxX": { "type": "number" },
        "maxY": { "type": "number" },
        "centerLon": { "type": "number" },
        "centerLat": { "type": "number" },
        "scaleDenominator": { "type": "number", "exclusiveMinimum": 0 }
      }
    },
    "page": {
      "type": "object",
      "required": ["widthMm", "heightMm", "dpi", "marginMm"],
      "properties": {
        "widthMm": { "type": "number", "minimum": 10, "maximum": 5000 },
        "heightMm": { "type": "number", "minimum": 10, "maximum": 5000 },
        "dpi": { "type": "integer", "minimum": 72, "maximum": 1200 },
        "marginMm": { "type": "number", "minimum": 0, "maximum": 100 }
      }
    },
    "output": {
      "type": "object",
      "required": ["path", "format"],
      "properties": {
        "path": { "type": "string", "minLength": 1 },
        "format": { "enum": ["png", "jpeg", "geotiff", "pdf"] },
        "jpegQuality": { "type": "integer", "minimum": 1, "maximum": 100, "default": 90 },
        "geotiffCompression": { "enum": ["lzw", "deflate", "none"], "default": "lzw" },
        "transparentBackground": { "type": "boolean", "default": false },
        "backgroundColor": { "type": "string", "pattern": "^#[0-9A-Fa-f]{6}([0-9A-Fa-f]{2})?$" }
      }
    },
    "basemap": {
      "type": "object",
      "properties": {
        "enabled": { "type": "boolean" },
        "urlTemplate": { "type": "string" },
        "subdomains": { "type": "array", "items": { "type": "string" } },
        "zoomMode": { "enum": ["auto", "fixed"] },
        "fixedZoom": { "type": ["integer", "null"], "minimum": 0, "maximum": 22 },
        "minZoom": { "type": "integer", "minimum": 0, "maximum": 22 },
        "maxZoom": { "type": "integer", "minimum": 0, "maximum": 22 },
        "opacity": { "type": "number", "minimum": 0, "maximum": 1 },
        "headers": { "type": "object", "additionalProperties": { "type": "string" } },
        "maxConcurrency": { "type": "integer", "minimum": 1, "maximum": 16 },
        "timeoutSec": { "type": "integer", "minimum": 3, "maximum": 120 },
        "retries": { "type": "integer", "minimum": 0, "maximum": 5 },
        "cacheDir": { "type": ["string", "null"] }
      }
    },
    "layers": {
      "type": "array",
      "items": {
        "type": "object",
        "required": ["id", "name", "visible", "opacity", "source", "style", "label"],
        "properties": {
          "id": { "type": "string", "minLength": 1 },
          "name": { "type": "string" },
          "visible": { "type": "boolean" },
          "opacity": { "type": "number", "minimum": 0, "maximum": 1 },
          "source": {
            "type": "object",
            "required": ["kind"],
            "properties": {
              "kind": { "enum": ["localFile", "geojsonFile", "inlineGeojson"] }
            }
          },
          "style": {
            "type": "object",
            "required": ["kind", "defaultSymbol", "rules"]
          },
          "label": {
            "type": "object",
            "required": ["enabled", "field"]
          }
        }
      }
    },
    "layout": {
      "type": "object",
      "properties": {
        "showTitle": { "type": "boolean" },
        "showLegend": { "type": "boolean" },
        "legendPosition": { "enum": ["top-left", "top-right", "bottom-left", "bottom-right"] },
        "showScaleBar": { "type": "boolean" },
        "scaleBarPosition": { "enum": ["bottom-left", "bottom-right"] },
        "showNorthArrow": { "type": "boolean" },
        "northArrowPosition": { "enum": ["top-left", "top-right"] },
        "showBorder": { "type": "boolean" },
        "showGraticule": { "type": "boolean" }
      }
    }
  }
}
```

> **契约仲裁规则（权威口径）**：
> 1. `basemap.enabled`：UI 与保存模板显式输出 `boolean`；反序列化旧版或省略 `enabled` 的 JSON 时，若 `urlTemplate` 非空则默认视为 `true`（`is_enabled()`）。
> 2. 空 `title` + `subtitle`：引擎**不**自动填充「专题地图」，仅当 `layout.showTitle && (!title.trim().is_empty() || !subtitle.trim().is_empty())` 时预留 `14.0 mm` 标题区，确保双端 `mapRect` 与 `fittedExtent` 像素级一致。
> 3. 标注偏移字段名：权威字段名为 `offsetXMm` / `offsetYMm`（替代 PRD 表格简写 `offsetMm`）。
> 4. `mode = "centerScale"`：`centerLon`/`centerLat` 始终按 WGS84 经纬度（`[-180, 180] × [-90, 90]`）解释，`scaleDenominator > 0`，`crs` 字段仅在 `mode = "bbox"` 时参与区分 `EPSG:4326` / `EPSG:3857`（`centerScale` 模式下忽略 `crs` 或由 UI 归一化为 `"EPSG:4326"`）。
> 5. 颜色字符串校验：`output.backgroundColor`、所有符号颜色（`color`/`strokeColor`/`fillColor`）及标注颜色（`color`/`haloColor`）必须符合 `#RRGGBB` 或 `#RRGGBBAA` 格式，非法则触发校验错误 `ERR_INVALID_COLOR` 阻塞启动。

### 2.5 `crates/map-export` 公共 Rust API 签名

```rust
// crates/map-export/src/lib.rs

#[derive(Debug, Clone)]
pub struct ExportRuntimeOptions {
    pub platform: RuntimePlatform,
    pub gdal_bin: Option<String>,
    pub gdal_env: std::collections::BTreeMap<String, String>,
    pub default_tile_cache_dir: Option<std::path::PathBuf>,
    pub font_policy: PrintFontPolicy,
    /// 仅由调用方显式指定“单次任务消费后立即清理”的临时文件（例如一次性任务输入）；
    /// 配图弹窗会话级复用的 `sql_<uuid>.geojsonl` / `stage_<uuid>.geojson` 不在此列，由会话层调用 `map_print_cleanup_temp` 管理。
    pub cleanup_temp_geojson_files: Vec<std::path::PathBuf>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PrintFontPolicy {
    #[default]
    SystemThenEmbedded,
    EmbeddedOnly, // 供 TC-MP-06 验证内置开源中文字体兜底（也可通过 DBSTUDIO_MAP_FORCE_EMBEDDED_FONT=1 开启）
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LayerFieldSummary {
    pub name: String,
    pub is_numeric: bool,
    pub geometry_kind: String, // "point" | "line" | "polygon" | "mixed"
}

pub fn estimate_print_job(
    spec: &PrintJobSpec,
    opts: &ExportRuntimeOptions,
) -> PrintEstimateResult;

pub fn execute_print_job<F>(
    job_id: &str,
    spec: &PrintJobSpec,
    opts: &ExportRuntimeOptions,
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    on_progress: F,
) -> Result<PrintJobProgressEvent, MapExportError>
where
    F: FnMut(PrintJobProgressEvent) + Send;

pub fn inspect_layer_fields(
    source: &PrintLayerSource,
    gdal_bin: Option<&str>,
) -> Result<Vec<LayerFieldSummary>, MapExportError>;

pub fn classify_layer_rules(
    source: &PrintLayerSource,
    field: &str,
    kind: StyleKind,
    method: GraduatedMethod,
    class_count: usize,
    base_symbol: &PrintSymbolSpec,
    gdal_bin: Option<&str>,
) -> Result<Vec<PrintStyleRule>, MapExportError>;
```

---

## 3. Tauri IPC 协议与 Web 桥接（`[web]`）

仓库现有 WebView 桥接通过 `src-tauri/tauri-bridge.js` + `window.dbStudio` + `tauri.conf.json (withGlobalTauri: true)` 工作，**不依赖 `@tauri-apps/api` npm 包**。新增 IPC 命令严格沿用该机制：

### 3.1 `src-tauri/src/print_commands.rs` 命令签名

| Tauri Command | 参数 | 返回值 | 行为说明 |
|---|---|---|---|
| `map_print_estimate` | `spec: PrintJobSpec` | `Result<PrintEstimateResult, String>` | `spawn_blocking` 调用 `map_export::estimate_print_job(&spec, RuntimePlatform::Web)` |
| `map_print_start` | `app: AppHandle, state: State<MapPrintManager>, spec: PrintJobSpec` | `Result<MapPrintStartResult, String>` (`{ jobId }`) | 先校验 `estimate.valid`（若无效直接返回首个错误文案）；生成 `jobId = Uuid::new_v4()`，注册 `Arc<AtomicBool>` 取消令牌，在后台线程执行 `execute_print_job` 并通过 `app.emit("map-print://progress", &event)` 推送进度（含节流：同阶段间隔 `>= 80ms` 或进度变化 `>= 1%`，终态立即发送） |
| `map_print_cancel` | `state: State<MapPrintManager>, job_id: String` | `Result<bool, String>` | 置位 `AtomicBool` 触发立即中止（返回 `true` 若任务仍在运行） |
| `map_print_open_output` | `path: String, reveal_in_folder: Option<bool>` | `Result<(), String>` | 校验路径存在后：Windows `explorer.exe /select,<path>`（`reveal_in_folder=true`）或 `cmd /C start "" <path>`（默认打开文件）；macOS `open -R` / `open`；Linux `xdg-open`（父目录或文件） |
| `map_print_pick_output_path` | `app: AppHandle, format: OutputFormat, default_name: Option<String>` | `Result<Option<String>, String>` | 复用 `tauri_plugin_dialog` 打开系统保存对话框，自动按 `format` 过滤扩展名 |
| `map_print_pick_icon` | `app: AppHandle` | `Result<Option<String>, String>` | 过滤 `png` / `svg` 选择自定义图标路径 |
| `map_print_load_template` | `app: AppHandle` | `Result<Option<String>, String>` | 选择 `.mapprint.json` / `.json` 并返回文件内容 |
| `map_print_save_template` | `app: AppHandle, content: String, default_name: Option<String>` | `Result<Option<String>, String>` | 保存 `.mapprint.json` 模板文件 |
| `map_print_classify_layer` | `app: AppHandle, source: PrintLayerSource, field: String, kind: StyleKind, method: GraduatedMethod, class_count: usize, base_symbol: PrintSymbolSpec` | `Result<Vec<PrintStyleRule>, String>` | 调用 `map_export::classify_layer_rules` 为分类/分级渲染生成图例与符号规则 |
| `map_print_inspect_fields` | `app: AppHandle, source: PrintLayerSource` | `Result<Vec<LayerFieldSummary>, String>` | 读取属性字段与几何主类型 |
| `map_print_stage_temp_geojson` | `content: String` | `Result<String, String>` | 将轻量内联或中等 GeoJSON 落盘至 `<tmpdir>/dbstudio-map-print/stage_<uuid>.geojson`，供配图会话复用 |
| `map_print_cleanup_temp` | `paths: Vec<String>` | `Result<u32, String>` | 安全清理指定路径（严格限定在 `<tmpdir>/dbstudio-map-print/` 目录内）；同时 `MapPrintManager` 启动时自动清扫超过 24 小时 TTL 的孤儿临时文件 |

### 3.2 `src-tauri/tauri-bridge.js` 与 `contracts.d.ts` 桥接

```js
// src-tauri/tauri-bridge.js:
// 1) 在 window.dbStudio.database (namespace({...})) 新增：
//    exportQueryGeoJsonTemp: "database:query:export-geojson-temp"
//
// 2) 新增 window.dbStudio.mapPrint：
mapPrint: {
  estimate: function (spec) {
    return tauriInvoke("map_print_estimate", { spec: spec });
  },
  start: function (spec) {
    return tauriInvoke("map_print_start", { spec: spec });
  },
  cancel: function (jobId) {
    return tauriInvoke("map_print_cancel", { jobId: jobId });
  },
  openOutput: function (path, revealInFolder) {
    return tauriInvoke("map_print_open_output", { path: path, revealInFolder: Boolean(revealInFolder) });
  },
  pickOutputPath: function (format, defaultName) {
    return tauriInvoke("map_print_pick_output_path", { format: format, defaultName: defaultName || null });
  },
  pickIcon: function () {
    return tauriInvoke("map_print_pick_icon", {});
  },
  loadTemplate: function () {
    return tauriInvoke("map_print_load_template", {});
  },
  saveTemplate: function (content, defaultName) {
    return tauriInvoke("map_print_save_template", { content: content, defaultName: defaultName || null });
  },
  inspectFields: function (source) {
    return tauriInvoke("map_print_inspect_fields", { source: source });
  },
  classifyLayer: function (source, field, kind, method, classCount, baseSymbol) {
    return tauriInvoke("map_print_classify_layer", {
      source: source,
      field: field,
      kind: kind,
      method: method,
      classCount: classCount,
      baseSymbol: baseSymbol,
    });
  },
  stageTempGeojson: function (content) {
    return tauriInvoke("map_print_stage_temp_geojson", { content: content });
  },
  cleanupTemp: function (paths) {
    return tauriInvoke("map_print_cleanup_temp", { paths: paths || [] });
  },
  onProgress: function (listener) {
    return subscribe("map-print://progress", listener);
  },
}
```

### 3.3 SQL 全量导出桥接与临时文件生命周期（满足 TC-MP-14）

- 在 `packages/shared/src/ipc-contracts.ts` 与 `apps/tauri-sidecar/src/host/desktop-services.ts` 新增通道 `database:query:export-geojson-temp`：
  - 参数：`[connectionId, sql, parameters, geometryColumn, operationId]`（`SqlWorkbenchPage.tsx` 需将当前结果对应的 `connectionId`、`executedSql`、`executedParameters` 传给 `SpatialResultPanel.tsx`，避免用户预览后编辑 SQL 文本框导致导出错位）。
  - Sidecar 通过 `core.queryStream(sql, parameters)` 流式读取数据库完整结果集，参考 `packages/core/src/query-ndjson.ts` 的 `QueryStreamCell` 解码方式，兼容处理 **PostGIS EWKB Hex、MySQL 4 字节 SRID+WKB、`Buffer`/`Uint8Array` WKB、WKT/EWKT、GeoJSON 对象/字符串以及 Oracle LOB 流**，按行写出到 `os.tmpdir()/dbstudio-map-print/sql_<uuid>.geojsonl`（每行一个 GeoJSON Feature），返回 `{ path, rowCount, skippedRows }`。
  - 前端 `SpatialResultPanel`（点击「高清出图」）仅在用户选择「导出完整 SQL 结果用于出图」时触发 `window.dbStudio.database.exportQueryGeoJsonTemp(...)`，随后将返回的 `path` 以 `kind: "geojsonFile"` 传入 `MapPrintModal`，全过程不在前端内存中拼接大 JSON 或创建大图 Canvas。
- **两级临时文件生命周期（兼顾连续导出与无残留）**：
  1. **出图输出临时文件（任务级）**：`crates/map-export` 永远先写入 `<outputPath>.tmp.<jobId>`，完成刷盘后再原子替换；任务取消/失败时 `crates/map-export` 100% 删除 `<outputPath>.tmp.<jobId>`（及 caller 显式放入 `cleanup_temp_geojson_files` 的文件）。
  2. **配图会话临时 GeoJSONL（会话级）**：`sql_<uuid>.geojsonl` 与 `stage_<uuid>.geojson` 在同一次配图弹窗连续导出多种格式（如 PNG → PDF）期间保持有效；在弹窗关闭、对应图层被移除、或重新生成覆盖时，由 UI 调用 `map_print_cleanup_temp(paths)`（Rust 原生版直接 `std::fs::remove_file`）清理；同时 `MapPrintManager` / Sidecar 初始化时清扫 `<tmpdir>/dbstudio-map-print/` 中超过 **24 小时 TTL** 的孤儿文件，彻底杜绝残留。

---

## 4. 分块 / 条带（Band）渲染管线与内存控制（`≤ 256 MiB`）

### 4.1 整体流水线阶段

```text
[1] Validate & Estimate
      └─ 校验参数、算 fittedExtent3857、反算 z、算 tilesTotal
[2] Prefetch / Cache XYZ Tiles (仅 basemap.enabled=true)
      └─ Tokio Semaphore(maxConcurrency) 异步下载到 cacheDir 磁盘缓存
      └─ 429/5xx/超时指数退避重试 (retries)；401/403/404 不无意义重试
      └─ 失败瓦片记 failedTiles，不中断任务
[3] Load Vector Layers & Build Spatial Index
      └─ 读取 localFile (GDAL/GeoJSON) / geojsonFile (流式按行) / inlineGeojson
      └─ 重投影至 EPSG:3857，构建每图层的 gis_core::strtree::StrTree
      └─ 解析并缓存每图层自定义 PNG/SVG 图标（按 target sizePx 光栅化一次）
[4] Pre-Compute Label Placement Plan (全画布统一避让状态)
      └─ 仅提取启用的标注锚点、文本包围盒 (px) 与碰撞检测矩形 (含 Halo)
      └─ 按图层顺序 + 要素顺序执行全局 R-Tree/网格碰撞避让，得到每个条带命中的已确认标注列表
      └─ 仅保存轻量 PlacedLabel { xPx, yPx, text, styleIndex }（几千条标注仅占 < 4 MiB），保证跨条带文字永不重叠也永不被裁断！
[5] Banded Rasterization & Streaming Write (y = 0..heightPx, step = 512)
      └─ 分配单个复用条带画布 tiny_skia::Pixmap (widthPx × bandRows × 4 B ≈ 20 MiB @ 10k)
      ├─ Step 5a: 填充画布背景色 / 透明背景
      ├─ Step 5b: 从 LRU 瓦片缓存(≤ 256 张)读取与当前条带 [yStart, yEnd) 相交的瓦片，双线性缩放合成至 mapRect 裁剪区
      ├─ Step 5c: 扩展查询窗口 [yStart - padPx, yEnd + padPx] 查询各图层 StrTree，
      │           其中 padPx = ceil(maxSymbolRadiusPx + maxLineWidthPx/2 + maxHaloPx + 4)，
      │           将坐标平移 (-0, -yStart) 后在条带 Pixmap 上光栅化点/线/面（自动处理跨条带完整衔接！）
      ├─ Step 5d: 绘制 y 包围盒与 [yStart, yEnd) 相交的 PlacedLabel（Glyph 位图直接合成至条带）
      ├─ Step 5e: 绘制落入当前条带的整饰要素（图廓、经纬网、标题栏、图例、比例尺、指北针）
      └─ Step 5f: 将当前条带 RGBA/RGB 数据立即写入流式格式编码器 (write_band)
[6] Finalize & Atomic Commit
      └─ 关闭编码器、flush 并 sync_all 临时文件 `<output>.tmp.<jobId>`
      └─ 原子重命名替换 `<output>`；清理 caller 显式指定的一次性临时文件（会话级 `.geojsonl` 由弹窗会话层管理）
```

### 4.2 跨条带一致性与像素色彩语义（避免接缝、裁断与暗边）

1. **矢量符号跨条带**：查询当前条带 `StrTree` 时，将地理查询窗口在 Y 方向上下各扩展 `padWorld = (maxRadiusPx + maxStrokeHalfPx + 4.0) * metersPerPx`。`tiny-skia::Pixmap` 坐标原点设为 `(0, -yStart)` 并启用 `ClipRect` 裁剪至有效地图区与当前条带 `[0, bandRows)`，因此跨条带边界的圆点、SVG 图标、粗线线帽和面边界在上下条带边缘像素级严丝合缝。
2. **`tiny_skia::Pixmap` 预乘 Alpha 与背景合成**：
   - `tiny_skia::Pixmap` 内部存储**预乘 Alpha**（`[R*a, G*a, B*a, A]`）。
   - **透明背景导出**（`output.transparentBackground == true` 且格式支持 Alpha，即 `PNG` / `GeoTIFF`）：在条带写入 `png` 或 `GDAL`/`tiff` 前，必须执行 **`unpremultiply_rgba`** 还原直通 RGBA（若 `a == 0` 置 `[0, 0, 0, 0]`，否则 `c = round(c * 255 / a)`），防止半透明抗锯齿边缘发暗。
   - **非透明背景导出**（`JPEG`、`PDF`、或 `transparentBackground == false` 的 `PNG`/`GeoTIFF`）：条带 `Pixmap` 起始即以不透明 `backgroundColor`（`a = 255`）填充底板再合成底图/矢量/标注/整饰，确保全画布 `a == 255` 无预乘偏差。
3. **标注跨条带（Phase 4 预排布 + Step 5d 光栅化）**：若逐条带做避让会导致跨条带文字上半部分在 Band `k` 放置而下半部分在 Band `k+1` 被避让丢弃！通过阶段 `[4]` 在进入条带循环前**一次性完成全图轻量碰撞避让**（只存储坐标和字符串引用，不存位图），阶段 `[5d]` 只要文字包围盒与当前条带 `[yStart, yEnd)` 相交即渲染对应行像素，彻底杜绝跨条带文字被腰斩或上下半截错位。
4. **瓦片 LRU 滑动缓存**：磁盘缓存（`cacheDir`）保存原始下载字节（PNG/JPEG），内存中仅保留 `LruCache<TileKey, Arc<RgbaImage>>` 容量上限 **`256` 张**（`256 × 256 × 256 × 4 B = 64 MiB` 硬封顶）。条带从上到下扫描，每条带最多需要 `ceil(tilesX) × 2` 张解码瓦片，命中率接近 100%。

### 4.3 四种输出格式流式写入方案（零整图内存缓冲）

| 格式 | 写入方案 | 峰值编码缓冲 | 关键参数与规范 |
|---|---|---|---|
| **PNG** | `png` (`0.18`) `Encoder` + `StreamWriter` | `< 1 MiB` | `ColorType::Rgba`（透明背景时需先执行 `unpremultiply_rgba`）或 `Rgb`（非透明时减 25% 体积），`Compression::Fast`（或默认 `Balanced`），逐条带 `write_all` 写入 IDAT |
| **JPEG** | **自研纯 Rust 流式 Baseline JPEG 编码器**（`writer/jpeg.rs`） | `< 2 MiB` | 512px 条带恰好是 16px MCU 高度的整数倍！逐 16 行做 RGBA→YCbCr (4:2:0) + 8×8 FDCT + Annex K 量化表（按 `jpegQuality` 1..100 缩放）+ Huffman 写入，不分配全图 286 MiB RGB buffer |
| **GeoTIFF** | **主路径**：`crates/gis-core` GDAL FFI (`GTiff`)<br>**兜底路径**：纯 Rust `tiff` (`0.11`) 条带写入 + GeoKeys | `< 16 MiB`（GDAL Cache 上限 `64 MiB`） | **主路径**：`CPLSetThreadLocalConfigOption("GDAL_CACHEMAX", "64")` 严控 GDAL 块缓存上限（防止默认 5% 物理内存膨胀至 GB 级）；`GDALCreate("GTiff", ..., 3 或 4 bands, GDT_BYTE, ["TILED=YES", "BLOCKXSIZE=512", "BLOCKYSIZE=512", "COMPRESS=LZW|DEFLATE|NONE", "BIGTIFF=IF_SAFER", "ALPHA=YES"])`，写入 `GDALSetGeoTransform([fitMinMx, metersPerPx, 0.0, fitMaxMy, 0.0, -metersPerPx])` 与 `EPSG:3857` WKT，按 512px 条带调用 `GDALRasterIO(GF_WRITE)`（使用 `nPixelSpace = 4, nLineSpace = width * 4` 步长或解交错单波段平面缓冲，若写 Alpha 先 `unpremultiply_rgba`），**每写完一个条带立即调用 `GDALFlushCache(dst_ds)` 刷盘释放块缓存**。<br>**兜底路径**（仅当系统缺失 `gdal312.dll` 时触发）：用 `tiff` crate 分 strip 写入（`> 3.5 GiB` 启用 `TiffEncoder::new_big`），写入 GeoTIFF 标准 Tag `33550 (ModelPixelScaleTag)`、`33922 (ModelTiepointTag)`、`34735 (GeoKeyDirectoryTag: Projected=1, RasterPixelIsArea=1, ProjectedCRS=3857)`。 |
| **PDF** | **自研纯 Rust 流式 PDF 1.7 封装器**（`writer/pdf.rs`） | `< 4 MiB` | `MediaBox = [0, 0, widthMm * 72 / 25.4, heightMm * 72 / 25.4]`（1000mm = `2834.6457 pt`）。每个 512px 条带在内存中编码为一个 JPEG (`/Filter /DCTDecode`, `jpegQuality`) 或 Flate RGB 图像流立即写入 PDF `/ImK` XObject 并释放缓冲；写完所有条带后生成 Page Content Stream 用 `cm` 变换矩阵精确无缝拼接：`q <pageW> 0 0 <bandH_pt> 0 <yBottom_pt> cm /ImK Do Q`，最后写出 `xref` 与 `trailer`。 |

### 4.4 内存峰值验证（`10,000 × 10,000`）

- 复用条带 `Pixmap` (`10000 × 512 × 4`): `19.5 MiB`
- 单条带临时缩放/编码工作区: `≤ 19.5 MiB`
- 瓦片解码 LRU（封顶 256 张）: `≤ 64.0 MiB`（典型 40 列仅 `~21.5 MiB`）
- 矢量坐标 + `StrTree` + `PlacedLabel` + 字体字形缓存: `~24–64 MiB`
- **合计峰值**：典型 `~133 MiB`，最坏情况 `≤ 191 MiB`，远低于 **`≤ 256 MiB`** 红线。

---

## 5. `EPSG:3857` 对齐、物理单位换算与 CRS 重投影

### 5.1 核心数学公式（与 PRD 第 6 节逐字对齐）

- 常量：`HALF_WORLD = 20037508.342789244`，`WORLD_SIZE = 40075016.68557849`，`MAX_LAT = 85.0511287798066`，`TILE_SIZE = 256.0`。
- 物理单位换算：
  - `mm_to_px(mm, dpi) = (mm / 25.4) * (dpi as f64)`（画布总像素四舍五入 `round()`）
  - `pt_to_px(pt, dpi) = (pt / 72.0) * (dpi as f64)`
  - `line_width_px = (width_mm / 25.4 * dpi).max(0.5)`
- 有效绘图区：
  - `margin_px = round(mm_to_px(page.margin_mm, page.dpi))`
  - `title_reserve_px = if layout.show_title && (!title.trim().is_empty() || !subtitle.trim().is_empty()) { round(mm_to_px(14.0, page.dpi)) } else { 0 }`
  - `map_rect = { x: margin_px, y: margin_px + title_reserve_px, w: width_px - 2*margin_px, h: height_px - 2*margin_px - title_reserve_px }`
- `centerScale` 转 `EPSG:3857` 范围：
  - 中心点 `(center_lon, center_lat.clamp(-MAX_LAT, MAX_LAT))` 投影为 `(cx, cy)`；
  - 地面物理宽/高米数：`ground_w = (page.width_mm / 1000.0) * scale_denominator`，`ground_h = (page.height_mm / 1000.0) * scale_denominator`；
  - 在 Web Mercator 中当地比例因子为 `1.0 / cos(center_lat.to_radians())`，故 Mercator 半跨度：
    `half_mx = (ground_w * 0.5) / cos_lat`，`half_my = (ground_h * 0.5) / cos_lat`；
  - 得到输入 `bbox` 再执行 `contain` 等比拟合。
- `contain` 等比拟合（1:1 不拉伸）：
  - `meters_per_px = max((max_mx - min_mx) / map_w_px, (max_my - min_my) / map_h_px)`
  - 以 `(cx, cy)` 为中心按 `map_w_px × meters_per_px` 与 `map_h_px × meters_per_px` 展开 `fitted_extent_3857 = [fit_min_mx, fit_min_my, fit_max_mx, fit_max_my]`。
- 自动层级 `z`：
  - `ideal_z = log2(WORLD_SIZE / (TILE_SIZE * meters_per_px))`
  - `z_auto = clamp(ceil(ideal_z - 0.25) as u8, basemap.min_zoom, basemap.max_zoom)`

### 5.2 多源矢量 CRS 重投影策略

1. **快速纯 Rust 路径（零外部 DLL 依赖）**：
   - 识别为 `EPSG:4326` / `WGS84` / `EPSG:4490` / `CGCS2000` → 直接调用 `lon_lat_to_mercator(lon, lat)`；
   - 识别为 `EPSG:3857` / `900913` / `3785` → 原样使用；
   - 识别为 `GCJ02` / `BD09` → 先经 `gis_core::china_crs::transform_china_coordinate(..., WGS84)` 纠偏，再转 `EPSG:3857`。
2. **通用投影路径（UTM / 高斯-克吕格 / Albers 等任意源 CRS）**：
   - 在 `crates/gis-core/src/gdal_ffi.rs` 最小扩展 OSR/PROJ C API 符号：`OSRNewSpatialReference`、`OSRDestroySpatialReference`、`OSRImportFromEPSG`、`OSRImportFromUserInput`、`OSRSetAxisMappingStrategy`（固定 `OAMS_TRADITIONAL_GIS_ORDER = 0`，防止 GDAL 3 轴序翻转）、`OCTNewCoordinateTransformation`、`OCTDestroyCoordinateTransformation`、`OCTTransform`。
   - 对全图层坐标点数组批量调用 `OCTTransform` 直接重投影为 `EPSG:3857`。
3. **无 CRS 定义兜底**：按 `EPSG:4326` 解析；若原始包络超出 `[-180, 180] × [-90, 90]`，在 `estimate` 发出 `WARN_MISSING_SOURCE_CRS`。

---

## 6. 中文字体加载与内置开源中文字体兜底策略

### 6.1 多级字体解析与回退链

```text
[字形查找链 resolve_glyph(ch)]
  1. 若 PrintFontPolicy::EmbeddedOnly 或 env DBSTUDIO_MAP_FORCE_EMBEDDED_FONT=1：
       └─ 跳过系统字体，直接使用内置开源中文字体
  2. 用户指定字体（label.fontFamily 非空）→ fontdb 查询对应 Family（按 FaceInfo 加载，支持 .ttc）
  3. 系统默认 CJK 字体探测（Windows / macOS / Linux）：
       - Windows: msyh.ttc (index 0) → simhei.ttf → simsun.ttc (index 0) → NotoSansSC-VF.ttf
       - macOS:   PingFang.ttc → STHeiti Light.ttc → Arial Unicode.ttf
       - Linux:   NotoSansCJK-Regular.ttc → NotoSansSC-Regular.otf → wqy-zenhei.ttc → wqy-microhei.ttc
  4. 逐字符（per-glyph）兜底：若主字体 glyph_id(ch) == 0 (.notdef)，自动回退至内置开源中文字体！
```

### 6.2 内置开源中文字体资产方案（确保离线构建与 TC-MP-06）

- **许可证与来源**：采用 **SIL Open Font License 1.1** 开源字体 `Noto Sans SC`（基于构建机已核验的 `C:\Windows\Fonts\NotoSansSC-VF.ttf`，SIL OFL 1.1），**严禁**嵌入微软专有字体（`msyh.ttc`/`simhei.ttf`/`simsun.ttc`）。
- **离线生成与存储路径（Phase 1a/2）**：
  1. 使用 Python `fontTools`（`fontTools.varLib.instancer` 将 `wght=400` 实例化为静态字体 + `fontTools.subset` 裁剪为 ASCII `U+0020..007E` + CJK 标点与全角 `U+3000..303F, U+FF00..FFEF` + CJK 统一表意文字 `U+4E00..U+9FFF`），再用 `zlib` Level-9 压缩输出至 `crates/map-export/assets/fonts/NotoSansSC-Fallback.ttf.zlib`（预计 `~3–6 MiB`），同目录保存 `crates/map-export/assets/fonts/LICENSE-OFL.txt`；
  2. 编译期通过 `include_bytes!("../assets/fonts/NotoSansSC-Fallback.ttf.zlib")` 内嵌进 `map-export`，实现 **100% 离线编译与单元测试自包含**（不依赖宿主系统 `C:\Windows\Fonts` 或 `/usr/share/fonts`，也不依赖运行时网络下载）；
  3. 运行期使用 `OnceLock<Arc<FontVec>>` **惰性解压**：仅当命中系统字体缺失、缺字或 `EmbeddedOnly` 测试模式时才解压，常规桌面环境零内存额外开销；
  4. 同时支持环境变量 `DBSTUDIO_FONT_FALLBACK_PATH` 覆盖外置 `.ttf/.ttc` 路径，方便 CI/QA 定制测试。
- **Halo 与光晕渲染**：使用 `ab_glyph` 光栅化字形覆盖率（coverage alpha），先在 `(offset_dx, offset_dy)` 半径 `halo_width_px`（步长与圆形核卷积扩张）绘制 `halo_color`（若 `halo_width_mm > 0`），再在前景叠加 `label.color`，保证深色底图与密集路网下文字边缘锐利清晰。

---

## 7. Crate 依赖选型与 Windows Server 2012 R2 兼容性

### 7.1 `crates/map-export/Cargo.toml` 依赖清单

| Crate | 版本 | 来源状态 | Win Server 2012 R2 (`check:win2012`) 兼容性说明 |
|---|---|---|---|
| `gis-core` | `path = "../gis-core"` | 复用 | 已通过 `check:win2012` 门禁 |
| `serde` / `serde_json` | `1.0` | 复用 `Cargo.lock` | 纯 Rust |
| `thiserror` | `2` | 复用 `Cargo.lock` | 纯 Rust |
| `uuid` | `1` (`v4`) | 复用 `Cargo.lock` | 纯 Rust（使用 `getrandom` -> `BCryptGenRandom` / `RtlGenRandom`） |
| `tokio` | `1` (`rt-multi-thread`, `sync`, `time`) | 复用 `Cargo.lock` | 已在 `app-native` / 生态验证 |
| `reqwest` | `0.12` (`default-features = false, features = ["rustls-tls"]`) | 复用 `Cargo.lock` | 禁用 `native-tls`，纯 `rustls` 无 WinHTTP 新 API 依赖 |
| `image` | `0.25` (`default-features = false, features = ["png", "jpeg"]`) | 复用 `Cargo.lock` | 纯 Rust 解码瓦片与 PNG 图标 |
| `png` | `0.18` | 复用 `Cargo.lock` | 纯 Rust 流式 IDAT 编码 |
| `tiff` | `0.11` | 复用 `Cargo.lock` | 纯 Rust GeoTIFF 兜底 |
| `flate2` | `1.1` | 复用 `Cargo.lock` | 纯 Rust `miniz_oxide` 后端，用于 PDF Flate 与内置字体解压 |
| `ab_glyph` / `ttf-parser` | `0.2` / `0.25` | 复用 `Cargo.lock` | 纯 Rust 字形光栅化与 `.ttc` 解析 |
| `tiny-skia` | `0.11` | **新增** | 100% 纯 Rust 2D 矢量光栅化，无任何系统/Win32 API 导入 |
| `resvg` | `0.45` (`default-features = false, features = ["raster-images", "text"]`) | **新增** | 100% 纯 Rust SVG 图标解析与光栅化（复用 `tiny-skia 0.11`，支持含内嵌位图与文字的 SVG 图标） |
| `fontdb` | `0.23`（或直接复用 `resvg::usvg::fontdb`） | **新增** | 与 `resvg 0.45` / `usvg 0.45` 锁定同主版本避免锁文件双版本分裂；Windows 仅用标准注册表/Fonts 目录，无 Win10 DirectWrite |

> **构建红线**：
> - `crates/Cargo.toml` 新增 `"map-export"` 到 `members`；
> - **严禁**修改 `crates/Cargo.toml` 与 `src-tauri/Cargo.toml` 中的 `lto = false` 与 `strip = "none"`。
> - Phase 2/3 必须运行 `pnpm run check:win2012` 校验 `src-tauri` 产物导入表不包含 Win10+ API。

---

## 8. 双端 UI 架构与交互状态设计

### 8.1 统一面板布局（左右分栏架构）

```text
┌──────────────────────────────────────────────────────────────────────────────┐
│ 高清地图配图与后台出图           [加载模板] [保存模板]          [预估 & 出图] │
├───────────────────────────┬──────────────────────────────────────────────────┤
│ 左侧配置区（滚动 Tabs）   │ 右侧实时取景画布与任务状态区                     │
│                           │                                                  │
│ [Tab 1: 范围与纸张]       │ ┌──────────────────────────────────────────────┐ │
│ - 范围模式: BBox/中心比例 │ │        轻量取景画布（非大图！）              │ │
│ - 缩放至图层 / 全部图层   │ │  ┌───────────────────────┐                   │ │
│ - 纸张预设 + 横纵向互换   │ │  │   打印范围框 (锁定比例)│  实线: 用户范围  │ │
│ - 宽/高(mm) ↔ 像素(px)    │ │  │   [底图预览 + 采样矢量]│  虚线: 扩展覆盖  │ │
│ - DPI (72~1200) + 页边距  │ │  └───────────────────────┘                   │ │
│                           │ └──────────────────────────────────────────────┘ │
│ [Tab 2: 底图与图层]       │                                                  │
│ - 启用底图 + 端内配置导入 │ ┌──────────────────────────────────────────────┐ │
│ - URL / 子域 / Header / Z │ │ 后台出图预估摘要（防抖 300ms 自动刷新）      │ │
│ - 图层列表(顶层在上,可调序│ │ 输出: 10,000 × 10,000 px │ 缩放 z=17        │ │
│   显隐/透明度/样式/标注)  │ │ 瓦片: 1,600 张 │ 峰值内存: ~133 MiB          │ │
│                           │ │ 预计体积: 60 ~ 240 MiB │ 磁盘可用: 82.4 GiB  │ │
│ [Tab 3: 整饰与输出]       │ │ [⚠ 告警列表 / ❌ 阻塞错误列表]               │ │
│ - 标题 / 副标题           │ └──────────────────────────────────────────────┘ │
│ - 图例/比例尺/指北针位置  │                                                  │
│ - 图廓边框 / 经纬网开关   │ ┌──────────────────────────────────────────────┐ │
│ - 格式(PNG/JPG/TIF/PDF)   │ │ 任务进度：渲染条带 12/20 (68%)   [取消出图]  │ │
│ - 路径选择 + 压缩/质量    │ │ 完成后：[打开文件]  [打开所在目录]           │ │
└───────────────────────────┴──────────────────────────────────────────────────┘
```

### 8.2 Rust 原生版实现（`crates/app-native/src/print_layout.rs`）

- **挂载点**：
  1. 顶部工具栏（`main.rs` 「地图配置」旁）新增「高清出图」按钮，打开独立全尺寸 `antd_modal_frame` 或工作区级视图；
  2. `RightDrawer::SpatialPreview` 工具栏新增「高清出图」按钮，自动带入当前结果几何列、底图与渲染方式；若 `preview_omitted > 0`，弹出引导选择「导出完整 SQL 结果用于出图（流式写临时 `.geojsonl`）」或「仅使用当前预览样本」；
  3. `WorkspaceMode::GisExchange` 预览区新增「高清出图」按钮，自动带入当前选中本地矢量文件路径。
- **取景框**：在独立 `MapCanvasState` 中绘制最多 48 张预览瓦片与 `spatial_preview.rs` 预算内的采样矢量，并叠加一个可拖拽/锁定 `widthMm : heightMm` 比例的打印范围矩形框。
- **异步执行**：通过 `std::thread::spawn` + `tokio` runtime 调用 `map_export::execute_print_job`，通过现有 `mpsc::Sender<BgEvent>` 回传 `PrintJobProgressEvent` 并调用 `ctx.request_repaint()`。

### 8.3 Web 版实现（`apps/desktop/src/MapPrintModal.tsx`）

- **挂载点**：
  1. `Phase3Launcher.tsx` 顶部工具栏「地图配置」旁新增「高清出图」`WbToolButton`，同时监听 `db-studio:open-map-print` 自定义事件；
  2. `SpatialResultPanel.tsx` 工具栏新增「高清出图」按钮（通过 `SqlWorkbenchPage.tsx` 传入 `connectionId` 以便必要时执行 `database:query:export-geojson-temp`）；
  3. `GisExchangePage.tsx` 预览区标题栏新增「高清出图」按钮，携带当前本地文件路径/图层名/CRS 触发 `db-studio:open-map-print`。
- **严禁大图渲染保证**：
  - `MapPrintModal.tsx` 的右侧取景预览使用固定尺寸 `<svg>`（如 `520 × 360` viewBox）仅渲染取景网格、用户 `bbox` 实线框与 `fittedBbox4326` 虚线框，以及最多 `200` 个轻量采样预览点/折线，**绝不创建任何随 `widthPx × heightPx` 放大的 `<canvas>` 或 `<svg>`**！
  - 大 SQL 结果通过 `database:query:export-geojson-temp` 由 Node sidecar 直接流式落盘 `.geojsonl`，前端仅持有临时文件路径字符串。

---

## 9. 验收用例与测试架构映射

| 验收项 | 覆盖模块 | 自动化测试策略 |
|---|---|---|
| **TC-MP-01 ~ 03** (`10k×10k` 4 格式、GeoTIFF CRS、PDF 1:1) | `crates/map-export` | 集成测试起本地 `TcpListener` Mock XYZ 服务 + 多图层矢量，验证输出宽高、TIFF GeoKeys/GDAL GeoTransform、PDF `/MediaBox` (`< 0.5 pt`) 与 RSS 峰值 |
| **TC-MP-05 ~ 06** (中文 Halo、避让、无系统字体兜底) | `crates/map-export/src/font.rs` & `render/label.rs` | 开启 `PrintFontPolicy::EmbeddedOnly` 渲染中文点名，校验像素非空且避让前后绘制文本数减少 |
| **TC-MP-07 ~ 09** (分类/分级样式、PNG/SVG 图标、6 整饰) | `crates/map-export/src/render/` & `layout.rs` | 构造带 `category` 与数值字段的矢量集 + PNG/SVG 图标夹具，校验渲染色值与图例/比例尺/指北针区域像素 |
| **TC-MP-11 ~ 13** (404/超时占位、校验阻断、取消与临时文件清理) | `crates/map-export/src/tile.rs` & `job.rs` | Mock 服务返回 20% 404 + 延迟超时；中途置位 `AtomicBool`，断言耗时 `< 1s` 返回 `Cancelled` 且无 `.tmp.<jobId>` 残留 |
| **TC-MP-14 ~ 15** (Web 禁 Canvas 大图、SQL 全量、双端兼容构建) | `apps/desktop` & `src-tauri` | `apps/desktop/src/map-print.test.ts` 测试 `PrintJobSpec` 联动与阈值转换；运行全套 `cargo test/check` + `pnpm typecheck/build/test` + `check:win2012` |
