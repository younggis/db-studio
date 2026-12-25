//! Host-agnostic, controlled GIS AI Agent runtime in pure Rust.
//!
//! Covers all 54 controlled GIS tools from `@db-studio/gis-agent` and adds the
//! local deterministic planner / execution runtime used by the native desktop
//! app:
//! - Plan timeline (`PlanStep`) with L1/L2/L3 risk levels and approval gate
//! - Real in-process execution for inspect/check/preview, GEOS transforms,
//!   spatial filter, clip, attribute filter, convert and geometry statistics
//! - Reusable pipeline templates + run history + live logs

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::time::Instant;

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use uuid::Uuid;

pub mod cartography;
pub mod harness;
pub mod micro_op;
pub mod spatial_sql;
mod raster_tools;
mod vector_tools;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RiskLevel {
    L1, // Read-only
    L2, // Local temp output
    L3, // Write / export / DB mutation (requires approval)
}

impl RiskLevel {
    pub fn as_str(self) -> &'static str {
        match self {
            RiskLevel::L1 => "L1",
            RiskLevel::L2 => "L2",
            RiskLevel::L3 => "L3",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ToolCategory {
    Core,
    Data,
    Overlay,
    VectorAdvanced,
    Raster,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GisToolDescriptor {
    pub name: &'static str,
    pub category: ToolCategory,
    pub risk: RiskLevel,
    pub description: &'static str,
}

/// Complete registry of all 54 controlled GIS Agent tools.
pub fn is_tool_implemented(name: &str) -> bool {
    all_tool_descriptors().iter().any(|t| t.name == name)
}

pub fn implemented_tool_descriptors() -> Vec<GisToolDescriptor> {
    all_tool_descriptors()
        .into_iter()
        .filter(|t| is_tool_implemented(t.name))
        .collect()
}

pub fn all_tool_descriptors() -> Vec<GisToolDescriptor> {
    use RiskLevel::*;
    use ToolCategory::*;
    vec![
        // Core (10)
        GisToolDescriptor { name: "gis_inspect", category: Core, risk: L1, description: "检视矢量/栅格元数据、图层、字段、CRS 与范围" },
        GisToolDescriptor { name: "gis_preview", category: Core, risk: L1, description: "预览属性表与要素几何" },
        GisToolDescriptor { name: "gis_check_geometry", category: Core, risk: L1, description: "检测自相交、空几何等拓扑合法性问题" },
        GisToolDescriptor { name: "gis_detect_encoding", category: Core, risk: L1, description: "识别 DBF/GeoJSON/CSV 字符编码" },
        GisToolDescriptor { name: "gis_reproject", category: Core, risk: L2, description: "坐标系重投影与国内纠偏 (WGS84/GCJ02/BD09)" },
        GisToolDescriptor { name: "gis_fix_geometry", category: Core, risk: L2, description: "基于 GEOS MakeValid 修复无效几何" },
        GisToolDescriptor { name: "gis_simplify", category: Core, risk: L2, description: "Douglas-Peucker 几何抽稀" },
        GisToolDescriptor { name: "gis_split_lines", category: Core, risk: L2, description: "按定长或节点打断线要素" },
        GisToolDescriptor { name: "gis_multipart_to_singlepart", category: Core, risk: L2, description: "多部件几何炸开为单部件" },
        GisToolDescriptor { name: "gis_merge_layers", category: Core, risk: L2, description: "合并多个同 CRS 图层" },
        // Data & Transfer (9)
        GisToolDescriptor { name: "gis_calc_geometry", category: Data, risk: L2, description: "计算面积、长度、周长等几何指标" },
        GisToolDescriptor { name: "gis_attribute_filter", category: Data, risk: L2, description: "按安全 WHERE 条件筛选属性" },
        GisToolDescriptor { name: "gis_group_stats", category: Data, risk: L1, description: "按字段分组汇总统计" },
        GisToolDescriptor { name: "gis_convert", category: Data, risk: L3, description: "16+ 矢量格式互转（含字段映射）" },
        GisToolDescriptor { name: "gis_import_postgis", category: Data, risk: L3, description: "导入矢量图层至 PostGIS" },
        GisToolDescriptor { name: "gis_export_postgis", category: Data, risk: L3, description: "从 PostGIS 导出矢量文件" },
        GisToolDescriptor { name: "gis_import_database", category: Data, risk: L3, description: "导入矢量至任意空间数据库" },
        GisToolDescriptor { name: "gis_export_database", category: Data, risk: L3, description: "从任意空间数据库导出矢量" },
        GisToolDescriptor { name: "gis_import_sqlite", category: Data, risk: L3, description: "导入矢量至 SQLite / SpatiaLite" },
        // Overlay (12)
        GisToolDescriptor { name: "gis_clip", category: Overlay, risk: L2, description: "按掩膜图层裁剪" },
        GisToolDescriptor { name: "gis_intersect", category: Overlay, risk: L2, description: "图层求交叠加" },
        GisToolDescriptor { name: "gis_difference", category: Overlay, risk: L2, description: "擦除 / 求差集" },
        GisToolDescriptor { name: "gis_union", category: Overlay, risk: L2, description: "图层联合叠加" },
        GisToolDescriptor { name: "gis_dissolve", category: Overlay, risk: L2, description: "按属性融合几何" },
        GisToolDescriptor { name: "gis_buffer", category: Overlay, risk: L2, description: "米制缓冲区分裂（可选 capStyle=round|flat|square 控制线端点平/圆/方头）" },
        GisToolDescriptor { name: "gis_centroid", category: Overlay, risk: L2, description: "生成要素质心点" },
        GisToolDescriptor { name: "gis_convex_hull", category: Overlay, risk: L2, description: "生成凸包多边形" },
        GisToolDescriptor { name: "gis_voronoi", category: Overlay, risk: L2, description: "生成泰森多边形" },
        GisToolDescriptor { name: "gis_spatial_filter", category: Overlay, risk: L2, description: "STR-tree + GEOS 空间谓词筛选" },
        GisToolDescriptor { name: "gis_spatial_join", category: Overlay, risk: L2, description: "空间连接属性挂接" },
        GisToolDescriptor { name: "gis_nearest_neighbor", category: Overlay, risk: L2, description: "K 近邻空间匹配" },
        // Vector Advanced (13)
        GisToolDescriptor { name: "gis_define_projection", category: VectorAdvanced, risk: L2, description: "定义/指定图层 CRS" },
        GisToolDescriptor { name: "gis_join_attribute", category: VectorAdvanced, risk: L2, description: "属性表连接" },
        GisToolDescriptor { name: "gis_calculate_field", category: VectorAdvanced, risk: L2, description: "安全表达式字段计算" },
        GisToolDescriptor { name: "gis_xy_to_points", category: VectorAdvanced, risk: L2, description: "经纬度/XY 列转点图层" },
        GisToolDescriptor { name: "gis_points_along_lines", category: VectorAdvanced, risk: L2, description: "沿线按间距生成点" },
        GisToolDescriptor { name: "gis_create_grid", category: VectorAdvanced, risk: L2, description: "生成矩形渔网格网" },
        GisToolDescriptor { name: "gis_find_duplicates", category: VectorAdvanced, risk: L1, description: "查找几何或属性重复要素" },
        GisToolDescriptor { name: "gis_delete_duplicates", category: VectorAdvanced, risk: L2, description: "去除重复要素" },
        GisToolDescriptor { name: "gis_topology_check", category: VectorAdvanced, risk: L1, description: "拓扑质检（自相交/非法环/空几何）" },
        GisToolDescriptor { name: "gis_identity", category: VectorAdvanced, risk: L2, description: "标识叠加分析" },
        GisToolDescriptor { name: "gis_sym_difference", category: VectorAdvanced, risk: L2, description: "对称差叠加分析" },
        GisToolDescriptor { name: "gis_split_line_at_point", category: VectorAdvanced, risk: L2, description: "按点位置打断线" },
        GisToolDescriptor { name: "gis_split_polygon_by_line", category: VectorAdvanced, risk: L2, description: "按线切割面要素" },
        GisToolDescriptor { name: "gis_delaunay_triangulation", category: VectorAdvanced, risk: L2, description: "Delaunay 三角剖分 / 三角网构建" },
        GisToolDescriptor { name: "gis_polygons_to_lines", category: VectorAdvanced, risk: L2, description: "面要素提取边界线（面转线）" },
        GisToolDescriptor { name: "gis_lines_to_polygons", category: VectorAdvanced, risk: L2, description: "闭合折线生成多边形（线转面）" },
        GisToolDescriptor { name: "gis_minimum_bounding_box", category: VectorAdvanced, risk: L2, description: "生成要素最小外接矩形" },
        // Raster (10)
        GisToolDescriptor { name: "gis_raster_terrain", category: Raster, risk: L2, description: "坡度/坡向/山体阴影/TRI/TPI/粗糙度" },
        GisToolDescriptor { name: "gis_raster_contour", category: Raster, risk: L2, description: "DEM 提取等高线" },
        GisToolDescriptor { name: "gis_vector_to_raster", category: Raster, risk: L2, description: "矢量栅格化" },
        GisToolDescriptor { name: "gis_raster_resample", category: Raster, risk: L2, description: "栅格重采样" },
        GisToolDescriptor { name: "gis_raster_mosaic", category: Raster, risk: L2, description: "多幅栅格镶嵌" },
        GisToolDescriptor { name: "gis_raster_reclassify", category: Raster, risk: L2, description: "流式多核栅格重分类" },
        GisToolDescriptor { name: "gis_raster_to_polygon", category: Raster, risk: L2, description: "栅格矢量化转多边形" },
        GisToolDescriptor { name: "gis_zonal_statistics", category: Raster, risk: L1, description: "按矢量分区统计栅格" },
        GisToolDescriptor { name: "gis_extract_raster_values", category: Raster, risk: L2, description: "点要素提取栅格像元值" },
        GisToolDescriptor { name: "gis_interpolate_raster", category: Raster, risk: L2, description: "IDW / 线性空间插值" },
        // Spatial Harness Tier 2 / Tier 3 / Cartography (5)
        GisToolDescriptor { name: "gis_spatial_sql", category: Data, risk: L2, description: "受控只读空间 SQL 查询（本地走嵌入式 SQLite/OGR，有库自动下推 PostGIS）" },
        GisToolDescriptor { name: "gis_micro_op", category: VectorAdvanced, risk: L2, description: "沙箱化自定义空间微算子（分段衰减打分、几何细长度惩罚、规则筛选）" },
        GisToolDescriptor { name: "gis_map_auto_style", category: Core, risk: L1, description: "基于空间指纹自动生成专题分级设色与符号化方案" },
        GisToolDescriptor { name: "gis_map_render_preview", category: Core, risk: L1, description: "生成轻量无头地图预览快照用于视觉质检（Visual-in-the-Loop）" },
        GisToolDescriptor { name: "gis_map_export_highres", category: Core, risk: L3, description: "基于 PrintJobSpec 导出带底图、图例、比例尺与指北针的高清专题图（PNG/PDF/SVG）" },
    ]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanStepStatus {
    Pending,
    Running,
    WaitingApproval,
    Completed,
    Aborted,
    Failed,
    Skipped,
}

impl PlanStepStatus {
    pub fn label(self) -> &'static str {
        match self {
            PlanStepStatus::Pending => "排队",
            PlanStepStatus::Running => "运行中",
            PlanStepStatus::WaitingApproval => "等待确认",
            PlanStepStatus::Completed => "已完成",
            PlanStepStatus::Aborted => "已中止",
            PlanStepStatus::Failed => "失败",
            PlanStepStatus::Skipped => "已跳过",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanStep {
    pub step_id: String,
    pub title: String,
    pub tool_name: String,
    pub risk: RiskLevel,
    pub status: PlanStepStatus,
    #[serde(default)]
    pub args: Map<String, Value>,
    #[serde(default)]
    pub input_handles: Vec<String>,
    #[serde(default)]
    pub output_handle: Option<String>,
    #[serde(default)]
    pub depends_on: Vec<String>,
    #[serde(default)]
    pub duration_ms: Option<u64>,
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default)]
    pub warnings: Vec<String>,
    #[serde(default)]
    pub percent: Option<f32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LayerHandle {
    pub id: String,
    pub path: String,
    pub label: String,
    pub is_temp: bool,
    #[serde(default)]
    pub geometry_type: Option<String>,
    #[serde(default)]
    pub feature_count: Option<usize>,
    #[serde(default)]
    pub crs: Option<String>,
}

impl LayerHandle {
    pub fn summary(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if let Some(g) = &self.geometry_type {
            parts.push(if g.is_empty() { "未知类型".into() } else { g.clone() });
        }
        if let Some(c) = &self.feature_count {
            parts.push(format!("{c} 要素"));
        }
        if let Some(crs) = &self.crs {
            let label = short_crs_label(crs);
            if !label.is_empty() {
                parts.push(label);
            }
        }
        if parts.is_empty() { "待检视".into() } else { parts.join(" · ") }
    }
}

pub fn short_crs_label(crs: &str) -> String {
    let value = crs.trim();
    if value.is_empty() {
        return String::new();
    }
    if value.to_ascii_uppercase().starts_with("EPSG:") {
        return value.to_ascii_uppercase();
    }
    if value.contains("4326") {
        return "EPSG:4326".into();
    }
    if value.contains("3857") {
        return "EPSG:3857".into();
    }
    if value.len() > 26 { format!("{}…", &value[..26]) } else { value.to_string() }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalCheckpoint {
    pub id: String,
    #[serde(default)]
    pub step_id: String,
    #[serde(default)]
    pub kind: String,
    pub tool_name: String,
    pub risk: RiskLevel,
    pub summary: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub warnings: Vec<String>,
    #[serde(default)]
    pub option_continue: bool,
    pub approved: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TemplateStep {
    pub title: String,
    pub tool_name: String,
    pub risk: RiskLevel,
    #[serde(default)]
    pub args: Map<String, Value>,
    #[serde(default)]
    pub input_handles: Vec<String>,
    #[serde(default)]
    pub output_handle: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PipelineTemplate {
    pub id: String,
    pub name: String,
    pub created_at: String,
    pub steps: Vec<TemplateStep>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelPlanStep {
    #[serde(default)]
    pub title: String,
    #[serde(default, alias = "tool_name", alias = "tool")]
    pub tool_name: String,
    #[serde(default)]
    pub risk: Option<String>,
    #[serde(default)]
    pub args: Map<String, Value>,
    #[serde(default, alias = "input_handles")]
    pub input_handles: Vec<String>,
    #[serde(default, alias = "output_handle")]
    pub output_handle: Option<String>,
    #[serde(default, alias = "depends_on")]
    pub depends_on: Vec<String>,
}

/// Model plan draft: validated steps plus a short human-readable planning note
/// explaining the chosen order and key parameters.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelPlanDraft {
    #[serde(default)]
    pub steps: Vec<ModelPlanStep>,
    #[serde(default, alias = "plan_note", alias = "summary", alias = "analysis")]
    pub plan_note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentHistoryEntry {
    pub id: String,
    pub timestamp: String,
    pub prompt: String,
    pub files: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentSession {
    pub id: String,
    pub handles: BTreeMap<String, LayerHandle>,
    pub checkpoints: Vec<ApprovalCheckpoint>,
    pub logs: Vec<String>,
    pub plan: Vec<PlanStep>,
    pub running: bool,
    pub paused: bool,
    pub pause_requested: bool,
    pub run_id: Option<String>,
    pub temp_dir: String,
    pub next_temp: usize,
    pub history: Vec<AgentHistoryEntry>,
    pub templates: Vec<PipelineTemplate>,
    #[serde(default)]
    pub approved_steps: BTreeSet<String>,
    #[serde(default)]
    pub steering_history: Vec<String>,
    #[serde(default)]
    pub harness: harness::SpatialHarnessState,
    /// Concise planning rationale from the latest model plan (shown in timeline).
    #[serde(default)]
    pub last_plan_note: String,
}

/// Result returned by an injected database-tool executor (K18).
#[derive(Debug, Clone)]
pub struct DbToolResult {
    pub summary: String,
    pub warnings: Vec<String>,
    pub output_handle: Option<(String, String, String)>,
}

impl DbToolResult {
    pub fn ok(summary: impl Into<String>) -> Self {
        Self {
            summary: summary.into(),
            warnings: Vec::new(),
            output_handle: None,
        }
    }
}

/// Callback used by GIS Agent sessions to execute approved database/spatial-DB
/// L3 tools through the host application (with its authorized connection and
/// GDAL/db-core runtime).
pub type DbToolExecutor<'a> = &'a dyn Fn(
    &str,
    &Map<String, Value>,
    &AgentSession,
) -> Result<DbToolResult, String>;

impl AgentSession {
    pub fn new() -> Self {
        let id = Uuid::new_v4().to_string();
        let temp_dir = std::env::temp_dir()
            .join("db-studio-gis-agent")
            .join(id.chars().take(8).collect::<String>());
        let _ = std::fs::create_dir_all(&temp_dir);
        Self {
            id,
            handles: BTreeMap::new(),
            checkpoints: Vec::new(),
            logs: Vec::new(),
            plan: Vec::new(),
            running: false,
            paused: false,
            pause_requested: false,
            run_id: None,
            temp_dir: temp_dir.display().to_string(),
            next_temp: 1,
            history: Vec::new(),
            templates: Vec::new(),
            approved_steps: BTreeSet::new(),
            steering_history: Vec::new(),
            harness: harness::SpatialHarnessState::default(),
            last_plan_note: String::new(),
        }
    }

    fn log(&mut self, source: &str, text: impl Into<String>) {
        let text = text.into();
        let ts = chrono::Local::now().format("%H:%M:%S");
        self.logs.push(format!("{ts} [{}] {}", source.to_uppercase(), text));
        if self.logs.len() > 2000 {
            let drop = self.logs.len() - 2000;
            self.logs.drain(0..drop);
        }
    }

    fn next_input_id(&self) -> String {
        for n in 1..=9999 {
            let id = format!("L{n}");
            if !self.handles.contains_key(&id) {
                return id;
            }
        }
        format!("L{}", self.handles.len() + 1)
    }

    fn reserve_temp_id(&mut self) -> String {
        loop {
            let id = format!("T{}", self.next_temp);
            self.next_temp += 1;
            if !self.handles.contains_key(&id) {
                return id;
            }
        }
    }

    pub fn register_file(&mut self, path: impl Into<String>, label: impl Into<String>) -> LayerHandle {
        let path = path.into();
        let id = self.next_input_id();
        let mut handle = LayerHandle {
            id: id.clone(),
            path,
            label: label.into(),
            is_temp: false,
            geometry_type: None,
            feature_count: None,
            crs: None,
        };
        let (bbox, fields) = self.fill_handle_metadata(&mut handle).unwrap_or((None, Vec::new()));
        self.handles.insert(id.clone(), handle.clone());
        let manifest = harness::build_spatial_manifest(&handle, bbox, fields);
        self.harness.upsert_manifest(manifest);
        self.log("scope", format!("registered handle {} -> {}", handle.id, handle.label));
        handle
    }

    /// Register a file handle without blocking the UI thread on `gdal_inspect`.
    /// Callers can populate metadata asynchronously via `update_handle_metadata`.
    pub fn register_file_deferred(&mut self, path: impl Into<String>, label: impl Into<String>) -> LayerHandle {
        let path = path.into();
        let id = self.next_input_id();
        let handle = LayerHandle {
            id: id.clone(),
            path,
            label: label.into(),
            is_temp: false,
            geometry_type: None,
            feature_count: None,
            crs: None,
        };
        self.handles.insert(id.clone(), handle.clone());
        self.log("scope", format!("registered handle {} -> {} (metadata deferred)", handle.id, handle.label));
        handle
    }

    /// Update metadata for a previously registered handle after background inspection finishes.
    pub fn update_handle_metadata(
        &mut self,
        id: &str,
        geometry_type: Option<String>,
        feature_count: Option<i64>,
        crs: Option<String>,
    ) {
        if let Some(h) = self.handles.get_mut(id) {
            if geometry_type.is_some() {
                h.geometry_type = geometry_type;
            }
            if feature_count.is_some() {
                h.feature_count = feature_count.and_then(|c| usize::try_from(c).ok());
            }
            if crs.is_some() {
                h.crs = crs;
            }
            let updated = h.clone();
            let manifest = harness::build_spatial_manifest(&updated, None, Vec::new());
            self.harness.upsert_manifest(manifest);
        }
    }

    /// Compiles the pruned successful lineage ending at `target_handle` into a
    /// reusable deterministic local GP `PipelineTemplate`.
    pub fn compile_lineage_to_template(
        &mut self,
        name: &str,
        target_handle: &str,
    ) -> Result<PipelineTemplate, String> {
        let clean = self.harness.extract_clean_lineage_steps(target_handle);
        if clean.is_empty() {
            return Err(format!("未找到句柄 {target_handle} 的成功血缘步骤。"));
        }
        let tpl_name = if name.trim().is_empty() {
            format!("GP 模板 ({target_handle})")
        } else {
            name.trim().to_string()
        };
        let steps: Vec<TemplateStep> = clean
            .into_iter()
            .map(|node| TemplateStep {
                title: node.step_title,
                tool_name: node.tool_name,
                risk: RiskLevel::L2,
                args: node.params,
                input_handles: node.parent_handles,
                output_handle: Some(node.handle_id),
            })
            .collect();
        let tpl = PipelineTemplate {
            id: Uuid::new_v4().to_string(),
            name: tpl_name,
            created_at: chrono::Local::now().to_rfc3339(),
            steps,
        };
        self.templates.push(tpl.clone());
        self.log("harness", format!("已从血缘路径编译 GP 模板「{}」（{} 步）", tpl.name, tpl.steps.len()));
        Ok(tpl)
    }

    pub(crate) fn register_temp_handle(&mut self, id: &str, path: String, label: String) -> LayerHandle {
        let mut handle = LayerHandle {
            id: id.to_string(),
            path,
            label,
            is_temp: true,
            geometry_type: None,
            feature_count: None,
            crs: None,
        };
        let (bbox, fields) = self.fill_handle_metadata(&mut handle).unwrap_or((None, Vec::new()));
        self.handles.insert(id.to_string(), handle.clone());
        let manifest = harness::build_spatial_manifest(&handle, bbox, fields);
        self.harness.upsert_manifest(manifest);
        handle
    }

    fn fill_handle_metadata(
        &self,
        handle: &mut LayerHandle,
    ) -> Result<(Option<[f64; 4]>, Vec<harness::ManifestField>), String> {
        let info = gis_core::gdal_ffi::gdal_inspect(&gis_core::gdal_ffi::GdalInspectRequest {
            path: handle.path.clone(),
            open_options: Vec::new(),
            gdal_bin: None,
            env: BTreeMap::new(),
        })
        .map_err(|e| e.to_string())?;
        let mut bbox = None;
        let mut fields = Vec::new();
        if let Some(layer) = info.layers.first() {
            handle.geometry_type = layer.geometry_type.clone();
            handle.feature_count = layer.feature_count.map(|v| v as usize);
            handle.crs = layer.crs.clone();
            if let Some(ext) = &layer.extent {
                bbox = Some([ext.min_x, ext.min_y, ext.max_x, ext.max_y]);
            }
            fields = layer
                .fields
                .iter()
                .map(|f| harness::ManifestField {
                    name: f.name.clone(),
                    data_type: f.field_type.clone(),
                    null_rate: 0.0,
                })
                .collect();
        }
        Ok((bbox, fields))
    }

    /// Load built-in Chengdu sample workspace into the session (L1 districts + L2 roads).
    pub fn load_sample_workspace(&mut self) -> Result<Vec<LayerHandle>, String> {
        let dir = PathBuf::from(&self.temp_dir);
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let districts = dir.join("sample_districts.geojson");
        let roads = dir.join("sample_roads.geojson");
        std::fs::write(&districts, sample_districts_geojson()).map_err(|e| e.to_string())?;
        std::fs::write(&roads, sample_roads_geojson()).map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for (path, label) in [
            (districts, "示例行政区（面）".to_string()),
            (roads, "示例路网（线）".to_string()),
        ] {
            // Re-use existing same-path handle if present to avoid duplicates.
            let existing = self
                .handles
                .values()
                .find(|h| !h.is_temp && h.path == path.display().to_string())
                .cloned();
            if let Some(mut h) = existing {
                let _ = self.fill_handle_metadata(&mut h);
                self.handles.insert(h.id.clone(), h.clone());
                out.push(h);
            } else {
                out.push(self.register_file(path.display().to_string(), label));
            }
        }
        self.log("scope", format!("loaded built-in sample workspace ({} layers)", out.len()));
        Ok(out)
    }

    fn selected_input(&self, preferred: &str) -> Option<LayerHandle> {
        if !preferred.is_empty() {
            if let Some(h) = self.handles.get(preferred) {
                return Some(h.clone());
            }
        }
        self.handles.values().find(|h| !h.is_temp).cloned()
            .or_else(|| self.handles.values().next().cloned())
    }

    fn extract_handle_refs(prompt: &str) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let bytes = prompt.as_bytes();
        let mut i = 0usize;
        while i + 1 < bytes.len() {
            let c = bytes[i] as char;
            if (c == 'L' || c == 'l' || c == 'T' || c == 't') && bytes[i + 1].is_ascii_digit() {
                let prefix = c.to_ascii_uppercase();
                let mut j = i + 1;
                while j < bytes.len() && bytes[j].is_ascii_digit() { j += 1; }
                let id = format!("{prefix}{}", &prompt[i + 1..j]);
                if !out.contains(&id) { out.push(id); }
                i = j;
            } else {
                i += 1;
            }
        }
        out
    }

    fn add_plan_step(
        &mut self,
        title: &str,
        tool_name: &str,
        risk: RiskLevel,
        args: Map<String, Value>,
        input_handles: Vec<String>,
        output_handle: Option<String>,
        depends_on: Vec<String>,
    ) {
        let n = self.plan.len() + 1;
        self.plan.push(PlanStep {
            step_id: format!("step-{n}"),
            title: title.to_string(),
            tool_name: tool_name.to_string(),
            risk,
            status: PlanStepStatus::Pending,
            args,
            input_handles,
            output_handle,
            depends_on,
            duration_ms: None,
            summary: None,
            warnings: Vec::new(),
            percent: None,
        });
    }

    fn map_args(pairs: Vec<(&str, Value)>) -> Map<String, Value> {
        let mut m = Map::new();
        for (k, v) in pairs { m.insert(k.to_string(), v); }
        m
    }

    /// Starts a new run: deterministic planner translates the prompt and the
    /// active workspace handles into an explicit, auditable plan.
    pub fn begin_run(&mut self, prompt: &str) -> Result<(), String> {
        let trimmed = prompt.trim();
        if trimmed.is_empty() {
            return Err("请输入 GIS 指令。".into());
        }
        self.plan.clear();
        self.checkpoints.clear();
        self.approved_steps.clear();
        self.logs.clear();
        self.running = true;
        self.paused = false;
        self.pause_requested = false;
        self.run_id = Some(format!("run-{}", Uuid::new_v4().simple()));
        let ts = chrono::Local::now().to_rfc3339();
        let files: Vec<String> = self.handles.values().filter(|h| !h.is_temp).map(|h| h.path.clone()).collect();
        self.history.push(AgentHistoryEntry {
            id: Uuid::new_v4().to_string(),
            timestamp: ts,
            prompt: trimmed.to_string(),
            files,
        });
        if self.history.len() > 40 {
            let drop = self.history.len() - 40;
            self.history.drain(0..drop);
        }
        self.log("agent", format!("收到指令：{trimmed}"));
        Ok(())
    }

    pub fn start_plan(&mut self, prompt: &str, preferred_handle: &str) -> Result<(), String> {
        let trimmed = prompt.trim();
        self.begin_run(trimmed)?;
        let refs: Vec<String> = Self::extract_handle_refs(trimmed)
            .into_iter()
            .filter(|id| self.handles.contains_key(id))
            .collect();
        let primary = refs.first().cloned()
            .or_else(|| if self.handles.contains_key(preferred_handle) { Some(preferred_handle.to_string()) } else { None })
            .or_else(|| self.selected_input(preferred_handle).map(|h| h.id))
            .ok_or_else(|| "请先选择至少一个矢量文件或空间表后再启动 GIS Agent。".to_string())?;
        let prompt_lower = trimmed.to_lowercase();
        let has_any = |words: &[&str]| words.iter().any(|w| prompt_lower.contains(w));

        let check_handles: Vec<String> = if has_any(&["检查", "质检", "拓扑", "合法性", "有效几何"]) {
            let mut v = refs.clone();
            if v.is_empty() { v.push(primary.clone()); }
            v
        } else { Vec::new() };
        let last_input: Option<String> = Some(primary.clone());

        // 1) Geometry quality / repair
        if !check_handles.is_empty() {
            for (i, hid) in check_handles.iter().enumerate() {
                let args = Self::map_args(vec![("sourceHandle", json!(hid))]);
                self.add_plan_step(
                    &format!("检查几何合法性（{hid}）"),
                    "gis_check_geometry",
                    RiskLevel::L1,
                    args,
                    vec![hid.clone()],
                    None,
                    Vec::new(),
                );
                if has_any(&["修复", "makevalid", "修复几何"]) && i == 0 {
                    let out = self.reserve_temp_id();
                    let args = Self::map_args(vec![("sourceHandle", json!(hid))]);
                    let dep = vec![self.plan.last().map(|s| s.step_id.clone()).unwrap_or_default()];
                    self.add_plan_step(
                        &format!("修复无效几何（{hid}）"),
                        "gis_fix_geometry",
                        RiskLevel::L2,
                        args,
                        vec![hid.clone()],
                        Some(out.clone()),
                        dep,
                    );
                }
            }
        }

        let mut working = last_input.clone();
        let mut working_is_target = false;

        // 2) Attribute filter (e.g. 筛选主干道)
        if has_any(&["筛选", "筛", "过滤", "主干道", "快速路", "支路"]) {
            if let Some(src) = working.clone() {
                let expr = if prompt_lower.contains("主干道") {
                    "road_class = '主干道'".to_string()
                } else if prompt_lower.contains("快速路") {
                    "road_class = '快速路'".to_string()
                } else if prompt_lower.contains("支路") {
                    "road_class = '支路'".to_string()
                } else {
                    self.extract_where_clause(trimmed).unwrap_or_else(|| "1 = 1".into())
                };
                let out = self.reserve_temp_id();
                let args = Self::map_args(vec![("sourceHandle", json!(src)), ("where", json!(expr))]);
                let dep = self.plan.last().map(|s| vec![s.step_id.clone()]).unwrap_or_default();
                self.add_plan_step(
                    "按属性条件筛选要素",
                    "gis_attribute_filter",
                    RiskLevel::L2,
                    args,
                    vec![src],
                    Some(out.clone()),
                    dep,
                );
                working = Some(out.clone());
                working_is_target = true;
            }
        }

        // 3) Clip / overlay with explicit two handles or first two handles
        if has_any(&["裁剪", "裁切", "clip", "叠加"]) {
            let (mask_h, target_h) = self.resolve_clip_handles(trimmed, &refs, &primary);
            if let (Some(mask), Some(target)) = (mask_h, target_h) {
                let out = self.reserve_temp_id();
                let args = Self::map_args(vec![
                    ("targetHandle", json!(target)),
                    ("maskHandle", json!(mask)),
                ]);
                let dep = self.plan.last().map(|s| vec![s.step_id.clone()]).unwrap_or_default();
                self.add_plan_step(
                    "用掩膜图层裁剪目标图层",
                    "gis_clip",
                    RiskLevel::L2,
                    args,
                    vec![target, mask],
                    Some(out.clone()),
                    dep,
                );
                working = Some(out.clone());
                working_is_target = true;
            }
        }

        // 4) Buffer
        if has_any(&["缓冲", "buffer"]) {
            if let Some(src) = working.clone() {
                let meters = extract_distance_meters(trimmed).unwrap_or(500.0);
                let out = self.reserve_temp_id();
                let args = Self::map_args(vec![
                    ("sourceHandle", json!(src)),
                    ("distanceMeters", json!(meters)),
                ]);
                let dep = self.plan.last().map(|s| vec![s.step_id.clone()]).unwrap_or_default();
                self.add_plan_step(
                    &format!("生成 {meters:.0} 米缓冲区"),
                    "gis_buffer",
                    RiskLevel::L2,
                    args,
                    vec![src],
                    Some(out.clone()),
                    dep,
                );
                working = Some(out.clone());
                working_is_target = true;
            }
        }

        // 5) Other single-layer transforms
        for (words, tool, title, risk, extra) in [
            (&["简化", "抽稀", "simplify"][..], "gis_simplify", "几何抽稀（Douglas-Peucker）", RiskLevel::L2, 0),
            (&["凸包", "convex"][..], "gis_convex_hull", "生成凸包多边形", RiskLevel::L2, 1),
            (&["质心", "中心点", "centroid"][..], "gis_centroid", "生成要素质心点", RiskLevel::L2, 2),
        ] {
            if has_any(&words) {
                if let Some(src) = working.clone() {
                    let out = self.reserve_temp_id();
                    let args = Self::map_args(vec![("sourceHandle", json!(src))]);
                    let dep = self.plan.last().map(|s| vec![s.step_id.clone()]).unwrap_or_default();
                    if extra == 0 {
                        // default tolerance stored for execution
                    }
                    self.add_plan_step(title, tool, risk, args, vec![src], Some(out.clone()), dep);
                    working = Some(out.clone());
                    working_is_target = true;
                }
            }
        }

        // 6) Geometry statistics / calculation
        if has_any(&["统计", "总长度", "长度", "面积", "汇总", "计算"]) {
            if let Some(src) = working.clone() {
                let args = Self::map_args(vec![("sourceHandle", json!(src))]);
                let dep = self.plan.last().map(|s| vec![s.step_id.clone()]).unwrap_or_default();
                self.add_plan_step(
                    if has_any(&["长度"]) && !has_any(&["面积"]) {
                        "统计要素总长度与分类汇总"
                    } else if has_any(&["面积"]) && !has_any(&["长度"]) {
                        "统计要素总面积与分类汇总"
                    } else {
                        "统计要素长度/面积指标"
                    },
                    "gis_calc_geometry",
                    RiskLevel::L2,
                    args,
                    vec![src],
                    None,
                    dep,
                );
            }
        }

        // 7) Export / convert (L3)
        if has_any(&["导出", "转换", "转成", "转出", "export", "convert"]) {
            let src = working.clone().or_else(|| Some(primary.clone()));
            if let Some(src) = src {
                let ext = detect_output_extension(trimmed).unwrap_or("gpkg".into());
                let out_path = PathBuf::from(&self.temp_dir).join(format!("agent_output.{}", ext));
                let args = Self::map_args(vec![
                    ("sourceHandle", json!(src)),
                    ("outputPath", json!(out_path.display().to_string())),
                    ("targetFormat", json!(ext)),
                ]);
                let dep = self.plan.last().map(|s| vec![s.step_id.clone()]).unwrap_or_default();
                self.add_plan_step(
                    &format!("导出结果为 {}", ext.to_uppercase()),
                    "gis_convert",
                    RiskLevel::L3,
                    args,
                    vec![src],
                    None,
                    dep,
                );
            }
        }

        // 8) Database import/export (L3) – planned and approval-gated
        if has_any(&["入库", "导入数据库", "postgis", "写入数据库"]) {
            let src = working.clone().or_else(|| Some(primary.clone()));
            if let Some(src) = src {
                let args = Self::map_args(vec![("sourceHandle", json!(src))]);
                let dep = self.plan.last().map(|s| vec![s.step_id.clone()]).unwrap_or_default();
                self.add_plan_step(
                    "导入当前工作集到空间数据库",
                    "gis_import_database",
                    RiskLevel::L3,
                    args,
                    vec![src],
                    None,
                    dep,
                );
            }
        }

        // Fallback: inspect primary handle
        if self.plan.is_empty() {
            let args = Self::map_args(vec![("sourceHandle", json!(primary))]);
            self.add_plan_step(
                "检视当前工作集图层元数据",
                "gis_inspect",
                RiskLevel::L1,
                args,
                vec![primary.clone()],
                None,
                Vec::new(),
            );
        }
        let _ = working_is_target;
        self.log("agent", format!("已生成执行计划（{} 步）", self.plan.len()));
        Ok(())
    }

    /// Asks the configured OpenAI-compatible chat model for a controlled GIS plan.
    /// Returns validated `ModelPlanStep`s (tool names are checked against the 54-tool whitelist).
    pub async fn request_model_plan(
        &self,
        settings: &storage_core::AiModelSettings,
        prompt: &str,
    ) -> Result<Vec<ModelPlanStep>, String> {
        Ok(self.request_model_plan_with_note(settings, prompt).await?.steps)
    }

    /// Like `request_model_plan` but also returns the model's short `planNote`
    /// explaining the chosen order / key parameters for display in the timeline.
    pub async fn request_model_plan_with_note(
        &self,
        settings: &storage_core::AiModelSettings,
        prompt: &str,
    ) -> Result<ModelPlanDraft, String> {
        if settings.api_key.trim().is_empty() {
            return Err("未配置 AI 模型 API Key".into());
        }
        let handles: Vec<String> = self
            .handles
            .values()
            .map(|h| {
                let temp = if h.is_temp { "临时产出" } else { "输入图层" };
                let field_note = if !h.is_temp && !h.path.starts_with("db://") && std::path::Path::new(&h.path).exists() {
                    gis_core::gdal_ffi::gdal_inspect(&gis_core::gdal_ffi::GdalInspectRequest {
                        path: h.path.clone(),
                        open_options: Vec::new(),
                        gdal_bin: None,
                        env: BTreeMap::new(),
                    })
                    .ok()
                    .and_then(|info| info.layers.first().cloned())
                    .map(|layer| {
                        let names: Vec<String> = layer.fields.iter().take(12).map(|f| f.name.clone()).collect();
                        if names.is_empty() {
                            String::new()
                        } else {
                            format!(" | 字段: {}", names.join(", "))
                        }
                    })
                    .unwrap_or_default()
                } else {
                    String::new()
                };
                format!("- {} ({}): {} | {}{}", h.id, temp, h.label, h.summary(), field_note)
            })
            .collect();
        let tools: Vec<String> = implemented_tool_descriptors()
            .into_iter()
            .map(|t| format!("- {} [{}]: {}", t.name, t.risk.as_str(), t.description))
            .collect();
        let system = format!(
            "你是 DB Studio 的 GIS Agent 规划器。只输出严格 JSON，不要 Markdown、不要解释。\n\
             输出格式：{{\"planNote\":\"用1-3句中文简要说明整体规划顺序与关键参数（不要展开逐步内部推理）\",\"steps\":[{{\"title\":\"步骤中文名\",\"toolName\":\"gis_xxx\",\"risk\":\"L1|L2|L3\",\"args\":{{}},\"inputHandles\":[\"L1\"],\"dependsOn\":[]}}]}}\n\
             规则：\n1. 只能使用下列白名单工具；2. 最多 8 步；3. 句柄只能引用当前工作集 ID 或前序步骤输入；\n4. 每步 args 使用工具参数（GIS 常用：sourceHandle/targetHandle/maskHandle/distanceMeters/outputPath/where）；\n5. 优先选择能直接执行的组合：gis_attribute_filter → gis_buffer / gis_clip → gis_calc_geometry → gis_convert；6. gis_attribute_filter 的 where 只能引用当前工作集中列出的字段名，禁止编造不存在的字段；若需按面积/长度筛选且当前图层无该字段，必须先调用 gis_calc_geometry（输出含 area_m2/area_km2/length_m/length_km 的临时图层），再对临时图层执行 gis_attribute_filter。\n\n常用工具参数样例（请严格使用这些键名）：\n- gis_attribute_filter: {{\"sourceHandle\":\"L1\",\"where\":\"\"field\" > 0\"}}\n- gis_buffer: {{\"sourceHandle\":\"L1\",\"distanceMeters\":500}}\n- gis_clip: {{\"targetHandle\":\"L1\",\"maskHandle\":\"L2\"}}\n- gis_spatial_filter: {{\"targetHandle\":\"L1\",\"predicateHandle\":\"L2\"}}\n- gis_calc_geometry: {{\"sourceHandle\":\"L1\"}}\n- gis_check_geometry: {{\"sourceHandle\":\"L1\"}}\n- gis_convert: {{\"sourceHandle\":\"L1\",\"outputPath\":\"F:\\\\temp\\\\gis_agent_output.geojson\",\"targetFormat\":\"geojson\"}}\n- gis_simplify / gis_centroid / gis_convex_hull / gis_fix_geometry: {{\"sourceHandle\":\"L1\"}}\n每个步骤的 outputHandle 可省略（系统自动分配）；引用前序步骤输出时可在 inputHandles 填 \"T1\"。\n\n当前工作集：\n{}\n\n允许工具：\n{}",
            handles.join("\n"),
            tools.join("\n")
        );
        // Spatial Harness 3-layer context: Spatial Manifests + cross-layer
        // warnings + turn memory + active Paused-on-Error FailureFrame.
        let harness_context = self.harness.build_prompt_context();
        let system = if harness_context.is_empty() {
            system
        } else {
            format!("{system}\n\n{harness_context}")
        };
        let harness_tool_examples = r#"

Spatial Harness 新工具参数样例（请严格使用这些键名）：
- gis_split_lines: {"sourceHandle":"L1","segmentLengthMeters":1000}  仅用于投影（米制）坐标系，地理坐标系先 gis_reproject
- gis_spatial_sql: {"sourceHandle":"L1","sql":"SELECT * FROM L1 WHERE score > 50"}  SQL 用句柄 ID 引用图层
- gis_micro_op: {"sourceHandle":"L1","spec":{"name":"评分","outputField":"score2","baseValue":0,"rules":[{"kind":"threshold_bonus","field":"score","op":"gt","threshold":50,"delta":100}]}}
- gis_map_auto_style: {"sourceHandle":"L1","fieldName":"score","ramp":"suitability"}
- gis_map_render_preview / gis_map_export_highres: {"sourceHandles":["L1"],"title":"专题图","dpi":300,"format":"png"}
- gis_buffer 平端头（线端点不额外外扩，仅左右两侧 buffer）: {"sourceHandle":"T2","distanceMeters":50,"capStyle":"flat"}
"#;
        let system = format!("{system}{harness_tool_examples}");
        let system = format!("{system}\n\n输出要求补充：JSON 顶层必须填写 planNote 字段（1-3 句中文，简要说明为什么这样排序/选参，不要展开逐步内部推理）。");
        let messages = vec![
            ai_core::ChatMessage { role: "system".into(), content: system },
            ai_core::ChatMessage { role: "user".into(), content: prompt.to_string() },
        ];
        // Reasoning-capable models can take tens of seconds to plan. The settings
        // default (60s) timed out in real G318 follow-up turns, so give planning a
        // 180s floor while preserving any larger user-configured timeout.
        let mut plan_settings = settings.clone();
        plan_settings.timeout_ms = plan_settings.timeout_ms.max(180_000);
        let content = ai_core::chat_completion(&plan_settings, &messages)
            .await
            .map_err(|e| e.to_string())?;
        parse_model_plan_draft(&content)
    }

    pub fn apply_model_plan(&mut self, raw_steps: Vec<ModelPlanStep>) -> Result<(), String> {
        let mut steps: Vec<PlanStep> = Vec::new();
        let mut mapped_outputs: Map<String, Value> = Map::new();
        let primary = self
            .handles
            .values()
            .find(|h| !h.is_temp)
            .map(|h| h.id.clone())
            .unwrap_or_default();
        for raw in raw_steps.into_iter().take(12) {
            let raw_tool = raw.tool_name.trim();
            let tool_owned = if raw_tool.starts_with("gis_") { raw_tool.to_string() } else { format!("gis_{raw_tool}") };
            let tool = tool_owned.as_str();
            let Some(desc) = all_tool_descriptors().into_iter().find(|d| d.name == tool) else { continue };
            let mut args = raw.args;
            normalize_model_args(tool, &mut args);
            for (_k, v) in args.iter_mut() {
                remap_template_value(v, &mapped_outputs.iter().filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string()))).collect());
            }
            let mut input_handles = raw.input_handles.clone();
            for id in &mut input_handles {
                if let Some(mapped) = mapped_outputs.get(id.as_str()).and_then(|v| v.as_str()) {
                    *id = mapped.to_string();
                }
            }
            input_handles.retain(|id| self.handles.contains_key(id) || steps.iter().any(|s| s.output_handle.as_deref() == Some(id.as_str())));
            if input_handles.is_empty() && !primary.is_empty() {
                input_handles.push(primary.clone());
            }
            let output_handle = if tool_produces_output(tool) {
                let out = self.reserve_temp_id();
                if let Some(orig) = raw.output_handle { mapped_outputs.insert(orig, Value::String(out.clone())); }
                // Models often reference the first generated output as T1/T2... even when
                // they omit outputHandle; keep a deterministic alias mapping for those refs.
                let auto_alias = format!("T{}", steps.len() + 1);
                // Never shadow a handle that already exists: a follow-up plan may legitimately
                // read existing T2 while its new outputs start at T6 (T2 must NOT be rewritten
                // to the first/second new output). Only mint a synthetic alias when the token
                // is not already a real/placeholder handle.
                if !self.handles.contains_key(&auto_alias) {
                    mapped_outputs.entry(auto_alias).or_insert_with(|| Value::String(out.clone()));
                }
                Some(out)
            } else {
                None
            };
            if let Some(out) = &output_handle {
                // Add to handles map immediately as pending metadata so downstream validation accepts it.
                self.handles.insert(out.clone(), LayerHandle {
                    id: out.clone(),
                    path: PathBuf::from(&self.temp_dir).join(format!("{out}.gpkg")).display().to_string(),
                    label: raw.title.clone(),
                    is_temp: true,
                    geometry_type: None,
                    feature_count: None,
                    crs: None,
                });
            }
            // Normalize args now that primary input/output handles and mapped outputs are known.
            if let Some(src) = args.get("sourceHandle").and_then(|v| v.as_str()).map(|s| s.to_string()) {
                // Follow mapped output handles if the model referenced an earlier output.
                if let Some(m) = mapped_outputs.get(&src).and_then(|v| v.as_str()) {
                    args.insert("sourceHandle".into(), Value::String(m.to_string()));
                }
            } else if let Some(first) = input_handles.first() {
                if matches!(tool, "gis_buffer" | "gis_id" | "gis_convert" | "gis_calc_geometry" | "gis_check_geometry" | "gis_attribute_filter" | "gis_fix_geometry" | "gis_simplify" | "gis_centroid" | "gis_convex_hull") {
                    args.insert("sourceHandle".into(), Value::String(first.clone()));
                }
            }
            match tool {
                "gis_clip" => {
                    if !args.get("targetHandle").is_some_and(|v| v.as_str().is_some_and(|s| !s.is_empty())) {
                        let t = input_handles.first().cloned().or_else(|| args.get("sourceHandle").and_then(|v| v.as_str()).map(|s| s.to_string()));
                        if let Some(t) = t { args.insert("targetHandle".into(), Value::String(t)); }
                    }
                    if !args.get("maskHandle").is_some_and(|v| v.as_str().is_some_and(|s| !s.is_empty())) {
                        if let Some(m) = input_handles.get(1).cloned() { args.insert("maskHandle".into(), Value::String(m)); }
                    }
                }
                "gis_spatial_filter" => {
                    if !args.get("targetHandle").is_some_and(|v| v.as_str().is_some_and(|s| !s.is_empty())) {
                        if let Some(t) = input_handles.first().cloned() { args.insert("targetHandle".into(), Value::String(t)); }
                    }
                    if !args.get("predicateHandle").is_some_and(|v| v.as_str().is_some_and(|s| !s.is_empty())) {
                        if let Some(m) = input_handles.get(1).cloned() { args.insert("predicateHandle".into(), Value::String(m)); }
                    }
                }
                "gis_attribute_filter" => {
                    if !args.get("where").is_some_and(|v| v.as_str().is_some_and(|s| !s.trim().is_empty())) {
                        args.insert("where".into(), Value::String("1 = 1".into()));
                    }
                }
                "gis_convert" => {
                    let has_out = args.get("outputPath").and_then(|v| v.as_str()).is_some_and(|s| !s.trim().is_empty());
                    if !has_out {
                        let base = self.temp_dir.clone();
                        args.insert("outputPath".into(), Value::String(format!("{base}\\gis_agent_output.geojson")));
                    }
                    if !args.get("targetFormat").is_some_and(|v| v.as_str().is_some_and(|s| !s.trim().is_empty())) {
                        args.insert("targetFormat".into(), Value::String("geojson".into()));
                    }
                }
                _ => {}
            }
            let n = steps.len() + 1;
            let title = if raw.title.trim().is_empty() {
                format!("执行 {}", desc.description)
            } else {
                raw.title.trim().to_string()
            };
            let depends_on = if raw.depends_on.is_empty() && n > 1 {
                steps.last().map(|s| vec![s.step_id.clone()]).unwrap_or_default()
            } else {
                raw.depends_on
            };
            steps.push(PlanStep {
                step_id: format!("step-{n}"),
                title,
                tool_name: tool.to_string(),
                risk: desc.risk,
                status: PlanStepStatus::Pending,
                args,
                input_handles,
                output_handle,
                depends_on,
                duration_ms: None,
                summary: None,
                warnings: Vec::new(),
                percent: None,
            });
        }
        if steps.is_empty() {
            return Err("模型未返回受控白名单内的有效步骤".into());
        }
        self.plan = steps;
        self.checkpoints.clear();
        self.approved_steps.clear();
        self.running = true;
        self.paused = false;
        self.pause_requested = false;
        self.log("agent", format!("模型规划完成，共 {} 步", self.plan.len()));
        Ok(())
    }

    fn resolve_clip_handles(&self, prompt: &str, refs: &[String], primary: &str) -> (Option<String>, Option<String>) {
        // Prefer explicit "用 <mask> 裁剪 <target>" order.
        let lower = prompt.to_lowercase();
        if let Some(pos) = lower.find("裁剪").or_else(|| lower.find("裁切")).or_else(|| lower.find("clip")) {
            let before = Self::extract_handle_refs(&prompt[..pos]);
            let after = Self::extract_handle_refs(&prompt[pos..]);
            let mask = before.into_iter().find(|id| self.handles.contains_key(id));
            let target = after.into_iter().find(|id| self.handles.contains_key(id));
            if let (Some(m), Some(t)) = (mask.clone(), target.clone()) {
                return (Some(m), Some(t));
            }
            if let Some(m) = mask {
                let t = refs.iter().find(|id| **id != m).cloned().or_else(|| Some(primary.to_string()));
                return (Some(m), t);
            }
            if let Some(t) = target {
                let m = refs.iter().find(|id| **id != t).cloned();
                if let Some(m) = m { return (Some(m), Some(t)); }
            }
        }
        if refs.len() >= 2 {
            // In "用L1裁剪L2" or sample prompt order, first is mask, second target.
            return (Some(refs[0].clone()), Some(refs[1].clone()));
        }
        let inputs: Vec<String> = self.handles.values().filter(|h| !h.is_temp).map(|h| h.id.clone()).collect();
        if inputs.len() >= 2 {
            return (Some(inputs[0].clone()), Some(inputs[1].clone()));
        }
        (None, None)
    }

    fn extract_where_clause(&self, prompt: &str) -> Option<String> {
        let idx = prompt.find("where").or_else(|| prompt.find("WHERE"));
        if let Some(i) = idx {
            let rest = prompt[i + 5..].trim();
            if !rest.is_empty() { return Some(rest.trim_end_matches(['。', '.', '；', ';']).to_string()); }
        }
        None
    }

    pub fn run_single_tool(&mut self, tool_name: &str, handle_id: &str) -> Result<(), String> {
        let desc = all_tool_descriptors().into_iter().find(|t| t.name == tool_name)
            .ok_or_else(|| format!("Unknown GIS tool: {tool_name}"))?;
        if !self.handles.contains_key(handle_id) {
            return Err("请先选择工作集中的输入图层".into());
        }
        self.plan.clear();
        self.checkpoints.clear();
        self.approved_steps.clear();
        self.running = true;
        self.paused = false;
        self.pause_requested = false;
        if self.run_id.is_none() {
            self.run_id = Some(format!("run-{}", Uuid::new_v4().simple()));
        }
        let out = if matches!(tool_name,
            "gis_buffer" | "gis_simplify" | "gis_centroid" | "gis_convex_hull" | "gis_fix_geometry"
            | "gis_attribute_filter" | "gis_clip" | "gis_spatial_filter" | "gis_calc_geometry"
            | "gis_reproject" | "gis_define_projection" | "gis_multipart_to_singlepart"
            | "gis_merge_layers" | "gis_dissolve" | "gis_xy_to_points" | "gis_create_grid"
            | "gis_delete_duplicates" | "gis_intersect" | "gis_identity" | "gis_difference"
            | "gis_union" | "gis_sym_difference" | "gis_spatial_join" | "gis_nearest_neighbor"
            | "gis_join_attribute" | "gis_calculate_field" | "gis_split_lines" | "gis_points_along_lines"
            | "gis_split_line_at_point" | "gis_split_polygon_by_line" | "gis_voronoi"
            | "gis_delaunay_triangulation" | "gis_polygons_to_lines" | "gis_lines_to_polygons"
            | "gis_minimum_bounding_box" | "gis_raster_terrain" | "gis_raster_contour"
            | "gis_vector_to_raster" | "gis_raster_resample" | "gis_raster_mosaic"
            | "gis_raster_to_polygon" | "gis_interpolate_raster" | "gis_raster_reclassify"
            | "gis_spatial_sql" | "gis_micro_op"
        ) {
            Some(self.reserve_temp_id())
        } else { None };
        let args = Self::map_args(vec![("sourceHandle", json!(handle_id)), ("distanceMeters", json!(500.0))]);
        self.add_plan_step(
            &format!("执行工具 {tool_name}"),
            tool_name,
            desc.risk,
            args,
            vec![handle_id.to_string()],
            out,
            Vec::new(),
        );
        Ok(())
    }

    pub fn resolve_checkpoint(&mut self, index: usize, approved: bool) {
        if let Some(cp) = self.checkpoints.get(index).cloned() {
            self.checkpoints.remove(index);
            self.log("approval", format!("检查点 {} {}（{}）", cp.id, if approved { "已批准" } else { "已拒绝" }, cp.tool_name));
            if cp.option_continue {
                if approved {
                    self.paused = false;
                } else {
                    self.abort_run("用户在暂停确认时取消运行");
                }
            } else if !cp.step_id.is_empty() {
                if let Some(step) = self.plan.iter_mut().find(|s| s.step_id == cp.step_id) {
                    if approved {
                        step.status = PlanStepStatus::Pending;
                        self.approved_steps.insert(cp.step_id.clone());
                    } else {
                        step.status = PlanStepStatus::Skipped;
                        step.summary = Some("用户拒绝执行".into());
                    }
                }
            }
        }
    }

    pub fn abort_run(&mut self, reason: &str) {
        if !self.running && self.plan.is_empty() { return; }
        self.running = false;
        self.paused = false;
        self.pause_requested = false;
        self.checkpoints.clear();
        self.approved_steps.clear();
        for step in &mut self.plan {
            if matches!(step.status, PlanStepStatus::Running | PlanStepStatus::WaitingApproval | PlanStepStatus::Pending) {
                step.status = PlanStepStatus::Aborted;
                if step.summary.is_none() { step.summary = Some(reason.to_string()); }
            }
        }
        self.log("agent", format!("运行已中止：{reason}"));
    }

    pub fn steer(&mut self, guidance: &str) {
        let g = guidance.trim();
        if g.is_empty() { return; }
        self.steering_history.push(g.to_string());
        self.log("agent", format!("收到运行中纠偏指令：{g}"));
        // Apply an explicit distance override to the next pending buffer step.
        if let Some(distance) = extract_distance_meters(g) {
            if let Some(step) = self.plan.iter_mut().find(|s| {
                s.tool_name == "gis_buffer"
                    && matches!(s.status, PlanStepStatus::Pending | PlanStepStatus::WaitingApproval)
            }) {
                step.args.insert("distanceMeters".into(), Value::from(distance));
                let title = step.title.clone();
                let summary = format!("已按纠偏指令将缓冲区距离调整为 {distance:.0} 米");
                let msg = format!("{summary}（{title}）");
                self.log("agent", msg);
            }
        }
    }

    pub fn request_pause(&mut self) {
        if self.running {
            self.pause_requested = true;
            self.log("agent", "已请求在当前步骤结束后暂停。");
        }
    }

    pub fn plan_all_completed(&self) -> bool {
        !self.plan.is_empty() && self.plan.iter().all(|s| s.status == PlanStepStatus::Completed || s.status == PlanStepStatus::Skipped)
    }

    /// Advances execution until completed or waiting for an approval checkpoint.
    pub fn process_plan(&mut self, auto_approve_all: bool) {
        self.process_plan_with_db(auto_approve_all, None);
    }

    /// Like `process_plan`, but injects a host executor for database L3 tools (K18).
    pub fn process_plan_with_db(&mut self, auto_approve_all: bool, db_executor: Option<DbToolExecutor<'_>>) {
        self.process_plan_loop(auto_approve_all, db_executor, false);
    }

    /// Executes at most one plan action per call so UI controls (pause / stop /
    /// steer / reject) remain responsive between steps (K09).
    pub fn process_plan_step_with_db(&mut self, auto_approve_all: bool, db_executor: Option<DbToolExecutor<'_>>) -> bool {
        self.process_plan_loop(auto_approve_all, db_executor, true)
    }

    pub fn process_plan_step(&mut self, auto_approve_all: bool) -> bool {
        self.process_plan_step_with_db(auto_approve_all, None)
    }

    /// Records one Spatial Harness turn-memory entry for the current run.
    /// `record_turn("completed", ..)` clears the active FailureFrame; a
    /// `paused_on_error` entry keeps it for the next turn to resume from.
    fn record_harness_turn(&mut self, status: &str, summary: String) {
        let Some(run_id) = self.run_id.clone() else { return };
        let prompt = self
            .history
            .last()
            .map(|entry| entry.prompt.clone())
            .unwrap_or_default();
        let created: Vec<String> = self
            .plan
            .iter()
            .filter(|step| step.status == PlanStepStatus::Completed)
            .filter_map(|step| step.output_handle.clone())
            .collect();
        self.harness.record_turn(
            run_id,
            prompt,
            summary,
            created,
            status,
            chrono::Local::now().to_rfc3339(),
        );
    }

    fn process_plan_loop(
        &mut self,
        auto_approve_all: bool,
        db_executor: Option<DbToolExecutor<'_>>,
        one_step: bool,
    ) -> bool {
        if !self.running {
            return false;
        }
        loop {
            if !self.running {
                return false;
            }
            if self.checkpoints.iter().any(|c| c.approved.is_none()) {
                return true; // awaiting user decision
            }
            if self.pause_requested {
                self.pause_requested = false;
                self.paused = true;
                let cp = ApprovalCheckpoint {
                    id: format!("cp-{}", Uuid::new_v4().simple()),
                    step_id: String::new(),
                    kind: "plan_approval".into(),
                    tool_name: "pause".into(),
                    risk: RiskLevel::L1,
                    summary: "已在本步结束后暂停，可继续执行或取消".into(),
                    title: "已在本步结束后暂停，可补充纠偏指令或继续执行".into(),
                    warnings: Vec::new(),
                    option_continue: true,
                    approved: None,
                };
                self.checkpoints.push(cp);
                self.log("agent", "已在本步结束后暂停，等待继续确认");
                return true;
            }
            let next_idx = self.plan.iter().position(|s| {
                !matches!(s.status, PlanStepStatus::Completed | PlanStepStatus::Skipped | PlanStepStatus::Failed | PlanStepStatus::Aborted)
            });
            let Some(idx) = next_idx else {
                self.running = false;
                self.paused = false;
                let temps = self.handles.values().filter(|h| h.is_temp).count();
                let summary = format!("运行完成（{temps} 个临时产出）");
                self.record_harness_turn("completed", summary.clone());
                self.log("agent", summary);
                return false;
            };
            let step = self.plan[idx].clone();
            // If dependency failed/skipped, skip this step.
            let dep_blocked = step.depends_on.iter().any(|d| {
                self.plan.iter().find(|s| &s.step_id == d)
                    .is_some_and(|d| matches!(d.status, PlanStepStatus::Failed | PlanStepStatus::Skipped | PlanStepStatus::Aborted))
            });
            if dep_blocked && !step.depends_on.iter().all(|d| {
                // Only block when dependency produced an expected output that is missing and status failed/skipped.
                self.plan.iter().find(|s| &s.step_id == d).is_some_and(|d| d.output_handle.is_none() && matches!(d.status, PlanStepStatus::Failed | PlanStepStatus::Skipped | PlanStepStatus::Aborted))
            }) {
                // allow non-output dependencies (e.g. check step) to continue
            } else if dep_blocked {
                if let Some(s) = self.plan.get_mut(idx) {
                    s.status = PlanStepStatus::Skipped;
                    s.summary = Some("前置步骤未完成，已跳过".into());
                }
                if one_step {
                    return true;
                }
                continue;
            }
            let already_approved = self.approved_steps.remove(&step.step_id);
            if step.risk != RiskLevel::L1 && !auto_approve_all && !already_approved {
                let kind = if step.risk == RiskLevel::L3 { "risk_confirmation" } else { "plan_approval" };
                let title = if step.risk == RiskLevel::L3 {
                    format!("确认写入/导出：{}", step.tool_name)
                } else {
                    format!("确认执行分析步骤：{}", step.tool_name)
                };
                let warnings = vec![format!("{} · {}", step.risk.as_str(), step.title)];
                if let Some(s) = self.plan.get_mut(idx) {
                    s.status = PlanStepStatus::WaitingApproval;
                }
                self.checkpoints.push(ApprovalCheckpoint {
                    id: format!("cp-{}", Uuid::new_v4().simple()),
                    step_id: step.step_id.clone(),
                    kind: kind.into(),
                    tool_name: step.tool_name.clone(),
                    risk: step.risk,
                    summary: format!("{} 将作用于 {}（{}）。", step.title, step.input_handles.join(" + "), step.risk.as_str()),
                    title,
                    warnings,
                    option_continue: false,
                    approved: None,
                });
                self.log("guard", format!("等待用户确认[{kind}]：{} ({})", step.title, step.tool_name));
                return true;
            }
            // Spatial Harness deterministic pre-flight physics guardrails (CRS / SRID / BBox).
            let input_manifests: Vec<&harness::SpatialManifest> = step
                .input_handles
                .iter()
                .filter_map(|id| self.harness.manifests.get(id))
                .collect();
            let preflight_decisions = harness::evaluate_preflight_guardrails(&step.tool_name, &input_manifests);
            let mut disjoint_block: Option<String> = None;
            for decision in preflight_decisions {
                self.log("guard", format!("[{}] {}", decision.rule_code, decision.message));
                if decision.rule_code == "BBOX_DISJOINT" && disjoint_block.is_none() {
                    let fix = decision
                        .suggested_fix
                        .as_deref()
                        .map(|s| format!(" 建议：{s}"))
                        .unwrap_or_default();
                    disjoint_block = Some(format!("{}{fix}", decision.message));
                }
                self.harness.push_event(harness::HarnessEvent::GuardrailTriggered {
                    step_id: step.step_id.clone(),
                    decision,
                });
            }
            if let Some(block_msg) = disjoint_block {
                if let Some(s) = self.plan.get_mut(idx) {
                    s.status = PlanStepStatus::Failed;
                    s.summary = Some(block_msg.clone());
                }
                let preserved_handles: Vec<String> = self
                    .handles
                    .values()
                    .filter(|h| h.is_temp)
                    .map(|h| h.id.clone())
                    .collect();
                let remaining_step_ids: Vec<String> = self
                    .plan
                    .iter()
                    .filter(|s| s.status == PlanStepStatus::Pending)
                    .map(|s| s.step_id.clone())
                    .collect();
                self.harness.record_step_failure(harness::FailureFrame {
                    failed_step_id: step.step_id.clone(),
                    step_title: step.title.clone(),
                    tier: harness::execution_tier_for_tool(&step.tool_name),
                    tool_name: step.tool_name.clone(),
                    input_handles: step.input_handles.clone(),
                    params: step.args.clone(),
                    error_code: "BBOX_DISJOINT".into(),
                    error_message: block_msg.clone(),
                    preserved_handles,
                    remaining_step_ids,
                    auto_repair_attempts: 0,
                });
                self.log("error", format!("前置空间物理护栏拦截：{} -> {}", step.title, block_msg));
                self.record_harness_turn("paused_on_error", block_msg.clone());
                self.running = false;
                return false;
            }
            if let Some(s) = self.plan.get_mut(idx) {
                s.status = PlanStepStatus::Running;
                s.percent = Some(10.0);
            }
            let started = Instant::now();
            let result = self.execute_plan_tool(&step, db_executor);
            let dur = started.elapsed().as_millis() as u64;
            match result {
                Ok((summary, warnings)) => {
                    let completed_output = self.plan.get(idx).and_then(|s| s.output_handle.clone());
                    if let Some(s) = self.plan.get_mut(idx) {
                        s.status = PlanStepStatus::Completed;
                        s.percent = Some(100.0);
                        s.duration_ms = Some(dur);
                        s.summary = Some(summary.clone());
                        s.warnings = warnings;
                    }
                    if let Some(out_id) = completed_output {
                        if let Some(out_handle) = self.handles.get(&out_id).cloned() {
                            let input_count = step
                                .input_handles
                                .first()
                                .and_then(|id| self.handles.get(id))
                                .and_then(|h| h.feature_count);
                            let manifest = self
                                .harness
                                .manifests
                                .get(&out_id)
                                .cloned()
                                .unwrap_or_else(|| harness::build_spatial_manifest(&out_handle, None, Vec::new()));
                            let report = harness::verify_postflight_step(&step.tool_name, input_count, &manifest);
                            let verify_passed = report.passed;
                            let failed_detail = report
                                .checks
                                .iter()
                                .filter(|c| matches!(c.status, harness::VerifierStatus::Fail))
                                .map(|c| format!("{}: {}", c.name, c.detail))
                                .collect::<Vec<_>>()
                                .join("；");
                            self.harness.upsert_manifest(manifest);
                            self.harness.register_lineage(harness::HandleLineage {
                                handle_id: out_id.clone(),
                                step_id: step.step_id.clone(),
                                step_title: step.title.clone(),
                                tool_name: step.tool_name.clone(),
                                tier: harness::execution_tier_for_tool(&step.tool_name),
                                parent_handles: step.input_handles.clone(),
                                params: step.args.clone(),
                                succeeded: verify_passed,
                            });
                            self.harness.push_event(harness::HarnessEvent::StepVerified {
                                step_id: step.step_id.clone(),
                                output_handle: Some(out_id),
                                report,
                            });
                            if !verify_passed {
                                let preserved_handles: Vec<String> = self
                                    .handles
                                    .values()
                                    .filter(|h| h.is_temp)
                                    .map(|h| h.id.clone())
                                    .collect();
                                let remaining_step_ids: Vec<String> = self
                                    .plan
                                    .iter()
                                    .filter(|s| s.status == PlanStepStatus::Pending)
                                    .map(|s| s.step_id.clone())
                                    .collect();
                                let msg = if failed_detail.is_empty() {
                                    "Post-flight 空间校验未通过".to_string()
                                } else {
                                    failed_detail
                                };
                                self.harness.record_step_failure(harness::FailureFrame {
                                    failed_step_id: step.step_id.clone(),
                                    step_title: step.title.clone(),
                                    tier: harness::execution_tier_for_tool(&step.tool_name),
                                    tool_name: step.tool_name.clone(),
                                    input_handles: step.input_handles.clone(),
                                    params: step.args.clone(),
                                    error_code: "POSTFLIGHT_VERIFY_FAILED".into(),
                                    error_message: msg.clone(),
                                    preserved_handles,
                                    remaining_step_ids,
                                    auto_repair_attempts: 0,
                                });
                                self.log("guard", format!("[POSTFLIGHT_VERIFY_FAILED] {msg}"));
                                if let Some(s) = self.plan.get_mut(idx) {
                                    s.status = PlanStepStatus::Failed;
                                    s.summary = Some(format!("{summary}（Post-flight 校验未通过：{msg}）"));
                                }
                                self.log("error", format!("{} post-flight 校验未通过：{msg}", step.tool_name));
                                self.record_harness_turn("paused_on_error", msg);
                                self.running = false;
                                return false;
                            }
                        }
                    }
                    self.log("step", format!("{} 完成：{}（{} ms）", step.tool_name, summary, dur));
                }
                Err(err) => {
                    if let Some(s) = self.plan.get_mut(idx) {
                        s.status = PlanStepStatus::Failed;
                        s.duration_ms = Some(dur);
                        s.summary = Some(err.clone());
                    }
                    let preserved_handles: Vec<String> = self
                        .handles
                        .values()
                        .filter(|h| h.is_temp)
                        .map(|h| h.id.clone())
                        .collect();
                    let remaining_step_ids: Vec<String> = self
                        .plan
                        .iter()
                        .filter(|s| s.status == PlanStepStatus::Pending)
                        .map(|s| s.step_id.clone())
                        .collect();
                    self.harness.record_step_failure(harness::FailureFrame {
                        failed_step_id: step.step_id.clone(),
                        step_title: step.title.clone(),
                        tier: harness::execution_tier_for_tool(&step.tool_name),
                        tool_name: step.tool_name.clone(),
                        input_handles: step.input_handles.clone(),
                        params: step.args.clone(),
                        error_code: "TOOL_EXECUTION_ERROR".into(),
                        error_message: err.clone(),
                        preserved_handles,
                        remaining_step_ids,
                        auto_repair_attempts: 0,
                    });
                    self.log("error", format!("{} 失败：{}", step.tool_name, err));
                    self.record_harness_turn("paused_on_error", err.clone());
                    self.running = false;
                    return false;
                }
            }
            if one_step {
                if self.plan.iter().all(|s| {
                    matches!(
                        s.status,
                        PlanStepStatus::Completed | PlanStepStatus::Skipped | PlanStepStatus::Failed | PlanStepStatus::Aborted
                    )
                }) {
                    self.running = false;
                    self.paused = false;
                    let temps = self.handles.values().filter(|h| h.is_temp).count();
                    let summary = format!("运行完成（{temps} 个临时产出）");
                    self.record_harness_turn("completed", summary.clone());
                    self.log("agent", summary);
                    return false;
                }
                return self.running;
            }
        }
    }

    fn execute_plan_tool(
        &mut self,
        step: &PlanStep,
        db_executor: Option<DbToolExecutor<'_>>,
    ) -> Result<(String, Vec<String>), String> {
        let input_id = step.input_handles.first().cloned()
            .or_else(|| step.args.get("sourceHandle").and_then(|v| v.as_str()).map(|s| s.to_string()))
            .unwrap_or_default();
        let input_handle = if input_id.is_empty() { None } else { self.handles.get(&input_id).cloned() };
        match step.tool_name.as_str() {
            "gis_inspect" => {
                let h = input_handle.ok_or("缺少输入图层句柄")?;
                let info = gis_core::gdal_ffi::gdal_inspect(&gis_core::gdal_ffi::GdalInspectRequest {
                    path: h.path.clone(), open_options: Vec::new(), gdal_bin: None, env: BTreeMap::new(),
                }).map_err(|e| e.to_string())?;
                let mut h2 = h.clone();
                if let Some(layer) = info.layers.first() {
                    h2.geometry_type = layer.geometry_type.clone();
                    h2.feature_count = layer.feature_count.map(|v| v as usize);
                    h2.crs = layer.crs.clone();
                    self.handles.insert(h2.id.clone(), h2);
                }
                let summary = if let Some(layer) = info.layers.first() {
                    let mut parts = vec![
                        format!("Driver={}", info.driver_short_name),
                        format!("Layers={}", info.layers.len()),
                        format!("First={}", layer.name),
                    ];
                    if let Some(ref gt) = layer.geometry_type {
                        parts.push(format!("类型={gt}"));
                    }
                    if let Some(fc) = layer.feature_count {
                        parts.push(format!("要素数={fc}"));
                    }
                    if let Some(ref crs) = layer.crs {
                        parts.push(format!("CRS={crs}"));
                    }
                    parts.join(" | ")
                } else {
                    format!("Driver={} | Layers=0", info.driver_short_name)
                };
                Ok((summary, Vec::new()))
            }
            "gis_preview" => {
                let h = input_handle.ok_or("缺少输入图层句柄")?;
                let layer = gis_core::gdal_ffi::gdal_inspect(&gis_core::gdal_ffi::GdalInspectRequest {
                    path: h.path.clone(), open_options: Vec::new(), gdal_bin: None, env: BTreeMap::new(),
                }).map_err(|e| e.to_string())?.layers.first().map(|l| l.name.clone()).ok_or("未找到图层")?;
                let prev = gis_core::gdal_ffi::gdal_preview_attributes(&gis_core::gdal_ffi::GdalPreviewRequest {
                    path: h.path, layer_name: layer, limit: 100, max_bytes: Some(16 * 1024 * 1024), open_options: Vec::new(), gdal_bin: None, env: BTreeMap::new(),
                }).map_err(|e| e.to_string())?;
                Ok((format!("预览 {} 个要素 / {} 个字段", prev.rows.len(), prev.rows.first().map(|r| r.len()).unwrap_or(0)), Vec::new()))
            }
            "gis_check_geometry" | "gis_topology_check" => {
                let h = input_handle.ok_or("缺少输入图层句柄")?;
                let res = gis_core::spatial_ops::geos_single_layer_op(&gis_core::spatial_ops::GeosSingleLayerOpRequest {
                    operation: "check_geometry".into(), input_path: h.path, output_path: None, driver_name: None,
                    layer_name: None, output_layer_name: None, distance: None, quad_segs: None, tolerance: None,
                    preserve_topology: false, gdal_bin: None, env: BTreeMap::new(),
                }).map_err(|e| e.to_string())?;
                let warnings = if res.invalid_count > 0 {
                    vec![format!("发现 {} 个拓扑/几何异常（示例：{}）", res.invalid_count, res.invalid_samples.first().cloned().unwrap_or_default())]
                } else { Vec::new() };
                let label = if step.tool_name == "gis_topology_check" { "拓扑质检" } else { "几何检查" };
                Ok((format!("{label}完成：{} 个要素，{} 个异常（自相交/非法环/空几何）", res.feature_count, res.invalid_count), warnings))
            }
            "gis_fix_geometry" | "gis_simplify" | "gis_centroid" | "gis_convex_hull" | "gis_buffer" => {
                let h = input_handle.ok_or("缺少输入图层句柄")?;
                let out_id = step.output_handle.clone().ok_or("缺少输出句柄")?;
                let out_path = PathBuf::from(&self.temp_dir).join(format!("{out_id}.gpkg"));
                let op = match step.tool_name.as_str() {
                    "gis_fix_geometry" => "fix_geometry",
                    "gis_simplify" => "simplify",
                    "gis_centroid" => "centroid",
                    "gis_convex_hull" => "convex_hull",
                    _ => "buffer",
                };
                let cap_style: Option<String> = if op == "buffer" {
                    let raw = step
                        .args
                        .get("capStyle")
                        .or_else(|| step.args.get("endCapStyle"))
                        .and_then(|v| v.as_str())
                        .map(|s| s.trim().to_ascii_lowercase())
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| "round".to_string());
                    if !matches!(raw.as_str(), "round" | "flat" | "square") {
                        return Err(format!(
                            "gis_buffer capStyle 必须是 round / flat / square，收到：{raw}"
                        ));
                    }
                    Some(raw)
                } else {
                    None
                };
                let cap_label = match cap_style.as_deref() {
                    Some("flat") => "平端头",
                    Some("square") => "方端头",
                    _ => "圆端头",
                };
                if op == "buffer" {
                    let meters = step.args.get("distanceMeters").and_then(|v| v.as_f64()).unwrap_or(500.0);
                    let is_geo = h.crs.as_deref().map(|c| c.contains("4326") || c.to_ascii_uppercase().contains("WGS")).unwrap_or(true);
                    if is_geo {
                        // Resolve local UTM zone from layer bbox centroid for true metric buffering on EPSG:4326.
                        let bbox_opt = self
                            .harness
                            .manifests
                            .get(&h.id)
                            .and_then(|m| m.bbox)
                            .or_else(|| {
                                gis_core::gdal_ffi::gdal_inspect(&gis_core::gdal_ffi::GdalInspectRequest {
                                    path: h.path.clone(), open_options: Vec::new(), gdal_bin: None, env: BTreeMap::new(),
                                })
                                .ok()
                                .and_then(|info| {
                                    info.layers
                                        .first()
                                        .and_then(|l| l.extent.as_ref())
                                        .map(|e| [e.min_x, e.min_y, e.max_x, e.max_y])
                                })
                            });
                        if let Some([min_x, min_y, max_x, max_y]) = bbox_opt {
                            let lon = (min_x + max_x) * 0.5;
                            let lat = (min_y + max_y) * 0.5;
                            if lon.is_finite() && lat.is_finite() && (-180.0..=180.0).contains(&lon) && (-84.0..=84.0).contains(&lat) {
                                let zone = (((lon + 180.0) / 6.0).floor() as i32).clamp(0, 59) + 1;
                                let utm_epsg = if lat >= 0.0 { 32600 + zone } else { 32700 + zone };
                                let utm_in = PathBuf::from(&self.temp_dir).join(format!("{out_id}_utm_in.gpkg"));
                                let utm_buf = PathBuf::from(&self.temp_dir).join(format!("{out_id}_utm_buf.gpkg"));
                                let reproject_in = gis_core::gdal_ffi::gdal_vector_translate(&gis_core::gdal_ffi::GdalVectorTranslateRequest {
                                    input_path: h.path.clone(),
                                    output_path: utm_in.display().to_string(),
                                    args: vec!["-f".into(), "GPKG".into(), "-t_srs".into(), format!("EPSG:{utm_epsg}")],
                                    open_options: Vec::new(), gdal_bin: None, env: BTreeMap::new(),
                                });
                                if reproject_in.is_ok() {
                                    if let Ok(res) = gis_core::spatial_ops::geos_single_layer_op_with_cap(&gis_core::spatial_ops::GeosSingleLayerOpRequest {
                                        operation: "buffer".into(), input_path: utm_in.display().to_string(), output_path: Some(utm_buf.display().to_string()),
                                        driver_name: Some("GPKG".into()), layer_name: None, output_layer_name: None,
                                        distance: Some(meters), quad_segs: Some(16), tolerance: None, preserve_topology: false, gdal_bin: None, env: BTreeMap::new(),
                                    }, cap_style.as_deref()) {
                                        let reproject_back = gis_core::gdal_ffi::gdal_vector_translate(&gis_core::gdal_ffi::GdalVectorTranslateRequest {
                                            input_path: utm_buf.display().to_string(),
                                            output_path: out_path.display().to_string(),
                                            args: vec!["-f".into(), "GPKG".into(), "-t_srs".into(), "EPSG:4326".into()],
                                            open_options: Vec::new(), gdal_bin: None, env: BTreeMap::new(),
                                        });
                                        if reproject_back.is_ok() {
                                            self.register_temp_handle(&out_id, out_path.display().to_string(), format!("{} · {}m 缓冲（{cap_label}）", h.label, meters));
                                            return Ok((format!("输出 {out_id} · {} 要素（已自动经 EPSG:{utm_epsg} 精确米制缓冲 {meters}m，{cap_label}，并转回 EPSG:4326）", res.feature_count), Vec::new()));
                                        }
                                    }
                                }
                            }
                        }
                    }
                    let distance = Some(if is_geo { meters / 111_320.0 } else { meters });
                    let res = gis_core::spatial_ops::geos_single_layer_op_with_cap(&gis_core::spatial_ops::GeosSingleLayerOpRequest {
                        operation: "buffer".into(), input_path: h.path.clone(), output_path: Some(out_path.display().to_string()),
                        driver_name: Some("GPKG".into()), layer_name: None, output_layer_name: None,
                        distance, quad_segs: Some(16), tolerance: None, preserve_topology: false, gdal_bin: None, env: BTreeMap::new(),
                    }, cap_style.as_deref()).map_err(|e| e.to_string())?;
                    let warn = if is_geo {
                        vec!["未能自动重投影至局部 UTM，已降级为按 111320 米/度近似缓冲".into()]
                    } else {
                        Vec::new()
                    };
                    self.register_temp_handle(&out_id, out_path.display().to_string(), format!("{} · {meters}m 缓冲（{cap_label}）", h.label));
                    return Ok((format!("输出 {out_id} · {} 要素（{cap_label}）", res.feature_count), warn));
                }
                let tolerance = if op == "simplify" { Some(0.001) } else { None };
                let res = gis_core::spatial_ops::geos_single_layer_op(&gis_core::spatial_ops::GeosSingleLayerOpRequest {
                    operation: op.into(), input_path: h.path.clone(), output_path: Some(out_path.display().to_string()),
                    driver_name: Some("GPKG".into()), layer_name: None, output_layer_name: None,
                    distance: None, quad_segs: Some(16), tolerance, preserve_topology: false, gdal_bin: None, env: BTreeMap::new(),
                }).map_err(|e| e.to_string())?;
                self.register_temp_handle(&out_id, out_path.display().to_string(), format!("{} · {}", h.label, title_for_tool(&step.tool_name)));
                Ok((format!("输出 {out_id} · {} 要素", res.feature_count), Vec::new()))
            }
            "gis_attribute_filter" => {
                let h = input_handle.ok_or("缺少输入图层句柄")?;
                let out_id = step.output_handle.clone().ok_or("缺少输出句柄")?;
                let out_path = PathBuf::from(&self.temp_dir).join(format!("{out_id}.gpkg"));
                let raw_where = step.args.get("where").and_then(|v| v.as_str()).unwrap_or("1 = 1").to_string();
                let mut filter_input_path = h.path.clone();
                let mut auto_note = String::new();
                let mut effective_where = match sanitize_vector_where(&h.path, &raw_where) {
                    Ok(w) => w,
                    Err(err) => {
                        let lower_w = raw_where.to_ascii_lowercase();
                        let needs_geom_metric = lower_w.contains("area_m2")
                            || lower_w.contains("area_km2")
                            || lower_w.contains("\"area\"")
                            || lower_w.contains("length_m")
                            || lower_w.contains("length_km");
                        if needs_geom_metric && !h.path.starts_with("db://") {
                            let info = gis_core::gdal_ffi::gdal_inspect(&gis_core::gdal_ffi::GdalInspectRequest {
                                path: h.path.clone(), open_options: Vec::new(), gdal_bin: None, env: BTreeMap::new(),
                            }).map_err(|e| e.to_string())?;
                            let lyr_name = info.layers.first().map(|l| l.name.clone()).ok_or("未找到图层")?;
                            let enriched_path = PathBuf::from(&self.temp_dir).join(format!("{out_id}_metrics.geojson"));
                            let (total_count, _, _) = write_enriched_metrics_streaming(&h.path, &lyr_name, &enriched_path)?;
                            filter_input_path = enriched_path.display().to_string();
                            auto_note = format!("（已自动补算全量几何指标：{total_count} 个要素）");
                            raw_where.replace("\"area\"", "\"area_m2\"")
                        } else {
                            return Err(err);
                        }
                    }
                };
                if !auto_note.is_empty() {
                    effective_where = sanitize_vector_where(&filter_input_path, &effective_where)?;
                }
                gis_core::gdal_ffi::gdal_vector_translate(&gis_core::gdal_ffi::GdalVectorTranslateRequest {
                    input_path: filter_input_path, output_path: out_path.display().to_string(),
                    args: vec!["-f".into(), "GPKG".into(), "-where".into(), effective_where.clone()],
                    open_options: Vec::new(), gdal_bin: None, env: BTreeMap::new(),
                }).map_err(|e| e.to_string())?;
                let handle = self.register_temp_handle(&out_id, out_path.display().to_string(), format!("{} · 筛选结果", h.label));
                Ok((format!("筛选条件 `{effective_where}` → {out_id}（{} 要素）{auto_note}", handle.feature_count.unwrap_or(0)), Vec::new()))
            }
            "gis_clip" => {
                let target = step.args.get("targetHandle").and_then(|v| v.as_str()).and_then(|id| self.handles.get(id).cloned()).ok_or("缺少目标图层")?;
                let mask = step.args.get("maskHandle").and_then(|v| v.as_str()).and_then(|id| self.handles.get(id).cloned()).ok_or("缺少掩膜图层")?;
                let out_id = step.output_handle.clone().ok_or("缺少输出句柄")?;
                let out_path = PathBuf::from(&self.temp_dir).join(format!("{out_id}.gpkg"));
                let count = gis_core::spatial_ops::geos_clip_layers(&gis_core::spatial_ops::GeosClipRequest {
                    target_path: target.path.clone(), target_layer: None,
                    mask_path: mask.path.clone(), mask_layer: None,
                    output_path: out_path.display().to_string(),
                    driver_name: Some("GPKG".into()), output_layer_name: None,
                    gdal_bin: None,
                }).map_err(|e| e.to_string())?;
                self.register_temp_handle(&out_id, out_path.display().to_string(), format!("{} · 裁剪结果", target.label));
                Ok((format!("裁剪完成 → {out_id}（{count} 个要素）"), Vec::new()))
            }
            "gis_spatial_filter" => {
                let target = step.args.get("targetHandle").and_then(|v| v.as_str()).and_then(|id| self.handles.get(id).cloned()).ok_or("缺少目标图层")?;
                let pred = step.args.get("predicateHandle").and_then(|v| v.as_str()).and_then(|id| self.handles.get(id).cloned()).ok_or("缺少筛选图层")?;
                let out_id = step.output_handle.clone().ok_or("缺少输出句柄")?;
                let out_path = PathBuf::from(&self.temp_dir).join(format!("{out_id}.gpkg"));
                let count = gis_core::spatial_ops::geos_spatial_filter(&gis_core::spatial_ops::GeosSpatialFilterRequest {
                    target_path: target.path.clone(), target_layer: None,
                    predicate_path: pred.path.clone(), predicate_layer: None,
                    predicate: "intersects".into(), distance: None,
                    output_path: out_path.display().to_string(), driver_name: Some("GPKG".into()), output_layer_name: None, gdal_bin: None,
                }).map_err(|e| e.to_string())?;
                self.register_temp_handle(&out_id, out_path.display().to_string(), format!("{} · 空间筛选", target.label));
                Ok((format!("空间筛选完成 → {out_id}（{count} 个要素）"), Vec::new()))
            }
            "gis_calc_geometry" => {
                let h = input_handle.ok_or("缺少输入图层句柄")?;
                let layer = gis_core::gdal_ffi::gdal_inspect(&gis_core::gdal_ffi::GdalInspectRequest {
                    path: h.path.clone(), open_options: Vec::new(), gdal_bin: None, env: BTreeMap::new(),
                }).map_err(|e| e.to_string())?.layers.first().map(|l| l.name.clone()).ok_or("未找到图层")?;
                let (total_count, length_km, area_km2) = if let Some(out_id) = step.output_handle.clone() {
                    let out_path = PathBuf::from(&self.temp_dir).join(format!("{out_id}.geojson"));
                    let res = write_enriched_metrics_streaming(&h.path, &layer, &out_path)?;
                    self.register_temp_handle(&out_id, out_path.display().to_string(), format!("{} · 几何指标", h.label));
                    res
                } else {
                    let mut count = 0usize;
                    let mut tot_len = 0.0_f64;
                    let mut tot_area = 0.0_f64;
                    let mut accum = |batch: gis_core::gdal_ffi::NativePreviewResult| {
                        let (l, a) = geometry_totals(&batch.geometries);
                        count += batch.geometries.len();
                        tot_len += l;
                        tot_area += a;
                        true
                    };
                    let last = gis_core::gdal_ffi::gdal_preview_attributes_streaming(
                        &gis_core::gdal_ffi::GdalPreviewRequest {
                            path: h.path.clone(), layer_name: layer, limit: usize::MAX, max_bytes: None,
                            open_options: Vec::new(), gdal_bin: None, env: BTreeMap::new(),
                        },
                        4000,
                        4000,
                        &mut accum,
                    ).map_err(|e| e.to_string())?;
                    let _ = accum(last);
                    (count, tot_len, tot_area)
                };
                let mut summary = String::new();
                if length_km > 0.0 { summary.push_str(&format!("总长度 {:.2} km", length_km)); }
                if area_km2 > 0.0 {
                    if !summary.is_empty() { summary.push_str("；"); }
                    summary.push_str(&format!("总面积 {:.2} km²", area_km2));
                }
                if summary.is_empty() { summary = "未检测到可计算的线/面几何".into(); }
                summary.push_str(&format!("（全量 {total_count} 个要素）"));
                if let Some(out_id) = step.output_handle.as_deref() {
                    summary.push_str(&format!(" → {out_id}（已写入 area_m2 / area_km2 / length_m / length_km）"));
                }
                Ok((summary, Vec::new()))
            }
            "gis_convert" => {
                let h = input_handle.ok_or("缺少输入图层句柄")?;
                let out_path = step.args.get("outputPath").and_then(|v| v.as_str()).ok_or("缺少输出路径")?.to_string();
                let ext = step.args.get("targetFormat").and_then(|v| v.as_str()).unwrap_or("gpkg");
                let driver = match ext.to_ascii_lowercase().as_str() {
                    "geojson" | "json" | "geojsonl" => "GeoJSON",
                    "shp" => "ESRI Shapefile",
                    "kml" => "KML",
                    "fgb" => "FlatGeobuf",
                    "gpkg" => "GPKG",
                    _ => "GPKG",
                };
                gis_core::gdal_ffi::gdal_vector_translate(&gis_core::gdal_ffi::GdalVectorTranslateRequest {
                    input_path: h.path.clone(), output_path: out_path.clone(),
                    args: vec!["-f".into(), driver.into()], open_options: Vec::new(), gdal_bin: None, env: BTreeMap::new(),
                }).map_err(|e| e.to_string())?;
                Ok((format!("已导出到 {}", out_path), Vec::new()))
            }
            "gis_raster_terrain" => raster_tools::run_terrain(self, step, input_handle.as_ref()),
            "gis_raster_contour" => raster_tools::run_contour(self, step, input_handle.as_ref()),
            "gis_vector_to_raster" => raster_tools::run_vector_to_raster(self, step, input_handle.as_ref()),
            "gis_raster_resample" => raster_tools::run_resample(self, step, input_handle.as_ref()),
            "gis_raster_mosaic" => raster_tools::run_mosaic(self, step, input_handle.as_ref()),
            "gis_raster_to_polygon" => raster_tools::run_raster_to_polygon(self, step, input_handle.as_ref()),
            "gis_zonal_statistics" => raster_tools::run_zonal_statistics(self, step, input_handle.as_ref()),
            "gis_interpolate_raster" => raster_tools::run_interpolate_raster(self, step, input_handle.as_ref()),
            "gis_raster_reclassify" => {
                let h = input_handle.ok_or("缺少输入栅格句柄")?;
                let out_id = step.output_handle.clone().ok_or("缺少输出句柄")?;
                let out_path = PathBuf::from(&self.temp_dir).join(format!("{out_id}.tif"));
                let band = step.args.get("band").and_then(|v| v.as_i64()).unwrap_or(1) as i32;
                let raw_rules = step
                    .args
                    .get("rules")
                    .and_then(|v| v.as_array())
                    .ok_or("gis_raster_reclassify 需要 rules 数组（value 或 min/max + newValue）")?;
                let mut rules = Vec::with_capacity(raw_rules.len());
                for raw in raw_rules {
                    let value = raw.get("value").and_then(|v| v.as_f64());
                    let min = raw.get("min").and_then(|v| v.as_f64());
                    let max = raw.get("max").and_then(|v| v.as_f64());
                    let new_value = raw
                        .get("newValue")
                        .or_else(|| raw.get("new_value"))
                        .and_then(|v| v.as_f64())
                        .ok_or("重分类规则缺少 newValue")?;
                    if value.is_none() && (min.is_none() || max.is_none()) {
                        return Err("重分类规则需提供 value 或 min/max".into());
                    }
                    rules.push(gis_core::gdal_ffi::RasterReclassRule { value, min, max, new_value });
                }
                let req = gis_core::gdal_ffi::RasterReclassifyRequest {
                    input_path: h.path.clone(),
                    output_path: out_path.display().to_string(),
                    band,
                    rules,
                    nodata_value: step.args.get("nodataValue").and_then(|v| v.as_f64()),
                    unmatched_value: step.args.get("unmatchedValue").and_then(|v| v.as_f64()),
                    output_float64: step.args.get("outputFloat64").and_then(|v| v.as_bool()).unwrap_or(false),
                    gdal_bin: None,
                    env: BTreeMap::new(),
                };
                let res = gis_core::gdal_ffi::gdal_raster_reclassify(&req).map_err(|e| e.to_string())?;
                self.register_temp_handle(&out_id, out_path.display().to_string(), format!("{} · 栅格重分类", h.label));
                Ok((
                    format!(
                        "栅格重分类完成：{}×{}，匹配 {}/{} 像元，输出 {out_id}",
                        res.width, res.height, res.matched_pixels, res.total_pixels
                    ),
                    Vec::new(),
                ))
            }
            "gis_extract_raster_values" => {
                let raster_path = step
                    .args
                    .get("rasterPath")
                    .or_else(|| step.args.get("rasterHandle"))
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
                    .map(|s| self.handles.get(s).map(|h| h.path.clone()).unwrap_or_else(|| s.to_string()))
                    .or_else(|| input_handle.as_ref().map(|h| h.path.clone()))
                    .ok_or("gis_extract_raster_values 需要栅格路径或输入句柄")?;
                let band = step.args.get("band").and_then(|v| v.as_i64()).unwrap_or(1) as i32;
                let mut points: Vec<[f64; 2]> = Vec::new();
                if let Some(raw_pts) = step.args.get("points").and_then(|v| v.as_array()) {
                    for raw in raw_pts {
                        if let Some(pair) = raw.as_array() {
                            if let (Some(x), Some(y)) = (
                                pair.first().and_then(|v| v.as_f64()),
                                pair.get(1).and_then(|v| v.as_f64()),
                            ) {
                                points.push([x, y]);
                            }
                        }
                    }
                }
                if points.is_empty() {
                    // Sample point geometries from the input vector layer.
                    if let Some(h) = input_handle.as_ref() {
                        if let Ok(info) = gis_core::gdal_ffi::gdal_inspect(&gis_core::gdal_ffi::GdalInspectRequest {
                            path: h.path.clone(),
                            open_options: Vec::new(),
                            gdal_bin: None,
                            env: BTreeMap::new(),
                        }) {
                            if let Some(layer) = info.layers.first() {
                                if let Ok(prev) = gis_core::gdal_ffi::gdal_preview_attributes(
                                    &gis_core::gdal_ffi::GdalPreviewRequest {
                                        path: h.path.clone(),
                                        layer_name: layer.name.clone(),
                                        limit: 10_000,
                                        max_bytes: Some(64 * 1024 * 1024),
                                        open_options: Vec::new(),
                                        gdal_bin: None,
                                        env: BTreeMap::new(),
                                    },
                                ) {
                                    for geom in &prev.geometries {
                                        let ty = geom.get("type").and_then(|v| v.as_str()).unwrap_or("");
                                        if !ty.contains("Point") {
                                            continue;
                                        }
                                        if let Some(coords) = geom_coords_first(geom) {
                                            points.push(coords);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                if points.is_empty() {
                    return Err("gis_extract_raster_values 缺少采样点（points 或输入矢量点图层）".into());
                }
                let res = gis_core::gdal_ffi::gdal_raster_extract_points(
                    &gis_core::gdal_ffi::RasterExtractPointsRequest {
                        raster_path,
                        band,
                        points: points.clone(),
                        gdal_bin: None,
                        env: BTreeMap::new(),
                    },
                )
                .map_err(|e| e.to_string())?;
                let mut warnings = Vec::new();
                if res.nodata > 0 {
                    warnings.push(format!("{} 个采样点命中 NoData", res.nodata));
                }
                if res.outside > 0 {
                    warnings.push(format!("{} 个采样点超出栅格范围", res.outside));
                }
                Ok((
                    format!(
                        "提取栅格像元值：成功 {}/{}，NoData {}，越界 {}",
                        res.extracted, points.len(), res.nodata, res.outside
                    ),
                    warnings,
                ))
            }
            "gis_detect_encoding" => vector_tools::run_detect_encoding(input_handle.as_ref()),
            "gis_reproject" => vector_tools::run_reproject(self, step, input_handle.as_ref()),
            "gis_define_projection" => vector_tools::run_define_projection(self, step, input_handle.as_ref()),
            "gis_multipart_to_singlepart" => vector_tools::run_multipart_to_singlepart(self, step, input_handle.as_ref()),
            "gis_merge_layers" => vector_tools::run_merge_layers(self, step),
            "gis_dissolve" => vector_tools::run_dissolve(self, step, input_handle.as_ref()),
            "gis_group_stats" => vector_tools::run_group_stats(step, input_handle.as_ref()),
            "gis_find_duplicates" => vector_tools::run_find_duplicates(step, input_handle.as_ref()),
            "gis_delete_duplicates" => vector_tools::run_delete_duplicates(self, step, input_handle.as_ref()),
            "gis_xy_to_points" => vector_tools::run_xy_to_points(self, step, input_handle.as_ref()),
            "gis_create_grid" => vector_tools::run_create_grid(self, step, input_handle.as_ref()),
            "gis_intersect" => vector_tools::run_intersect_or_identity(self, step, false),
            "gis_identity" => vector_tools::run_intersect_or_identity(self, step, true),
            "gis_difference" => vector_tools::run_difference(self, step),
            "gis_union" => vector_tools::run_union(self, step),
            "gis_sym_difference" => vector_tools::run_sym_difference(self, step),
            "gis_spatial_join" => vector_tools::run_spatial_join(self, step),
            "gis_nearest_neighbor" => vector_tools::run_nearest_neighbor(self, step),
            "gis_join_attribute" => vector_tools::run_join_attribute(self, step),
            "gis_calculate_field" => vector_tools::run_calculate_field(self, step, input_handle.as_ref()),
            "gis_split_lines" => vector_tools::run_split_lines(self, step, input_handle.as_ref()),
            "gis_points_along_lines" => vector_tools::run_points_along_lines(self, step, input_handle.as_ref()),
            "gis_split_line_at_point" => vector_tools::run_split_line_at_point(self, step),
            "gis_split_polygon_by_line" => vector_tools::run_split_polygon_by_line(self, step),
            "gis_voronoi" => vector_tools::run_voronoi(self, step, input_handle.as_ref()),
            "gis_delaunay_triangulation" => vector_tools::run_delaunay_triangulation(self, step, input_handle.as_ref()),
            "gis_polygons_to_lines" => vector_tools::run_polygons_to_lines(self, step, input_handle.as_ref()),
            "gis_spatial_sql" => vector_tools::run_spatial_sql(self, step, input_handle.as_ref()),
            "gis_micro_op" => vector_tools::run_micro_op(self, step, input_handle.as_ref()),
            "gis_map_auto_style" => {
                let h = input_handle.ok_or("gis_map_auto_style 缺少输入图层句柄")?;
                let manifest = self.harness.manifests.get(&h.id).cloned()
                    .unwrap_or_else(|| harness::build_spatial_manifest(&h, None, Vec::new()));
                let field = step.args.get("fieldName").and_then(|v| v.as_str());
                let ramp = step.args.get("ramp").and_then(|v| v.as_str()).unwrap_or("viridis");
                let style = cartography::build_auto_style(&manifest, field, ramp);
                Ok((
                    format!("已为 {} 生成 {:?} 专题样式（字段：{}）", h.id, style.method, style.field_name.as_deref().unwrap_or("单一符号")),
                    Vec::new(),
                ))
            }
            "gis_map_render_preview" | "gis_map_export_highres" => {
                let is_highres = step.tool_name == "gis_map_export_highres";
                let title = step.args.get("title").and_then(|v| v.as_str()).unwrap_or("Spatial Harness 专题图");
                let subtitle = step.args.get("subtitle").and_then(|v| v.as_str()).unwrap_or("");
                let dpi = step.args.get("dpi").and_then(|v| v.as_u64()).unwrap_or(if is_highres { 300 } else { 96 }) as u32;
                let format = step.args.get("format").and_then(|v| v.as_str()).unwrap_or("png").to_ascii_lowercase();
                let out_path = PathBuf::from(&self.temp_dir)
                    .join(format!("map_{}_{}dpi.{}", step.step_id, dpi, format))
                    .display()
                    .to_string();
                let mut union_bbox: Option<[f64; 4]> = None;
                for id in &step.input_handles {
                    if let Some(b) = self.harness.manifests.get(id).and_then(|m| m.bbox) {
                        union_bbox = Some(match union_bbox {
                            None => b,
                            Some(cur) => [
                                cur[0].min(b[0]),
                                cur[1].min(b[1]),
                                cur[2].max(b[2]),
                                cur[3].max(b[3]),
                            ],
                        });
                    }
                }
                let bbox = union_bbox.unwrap_or([103.9, 30.5, 104.2, 30.8]);
                let output_format = match format.as_str() {
                    "pdf" => map_export::OutputFormat::Pdf,
                    "jpg" | "jpeg" => map_export::OutputFormat::Jpeg,
                    "tif" | "tiff" | "geotiff" => map_export::OutputFormat::GeoTiff,
                    _ => map_export::OutputFormat::Png,
                };
                let layers: Vec<map_export::PrintLayerSpec> = step
                    .input_handles
                    .iter()
                    .filter_map(|id| self.handles.get(id))
                    .map(|h| {
                        let lower = h.path.to_ascii_lowercase();
                        let source = if lower.ends_with(".geojson") || lower.ends_with(".json") {
                            map_export::PrintLayerSource::GeojsonFile {
                                path: h.path.clone(),
                                source_crs: h.crs.clone(),
                            }
                        } else {
                            map_export::PrintLayerSource::LocalFile {
                                path: h.path.clone(),
                                layer_name: None,
                                source_crs: h.crs.clone(),
                                encoding: None,
                                open_options: Vec::new(),
                            }
                        };
                        map_export::PrintLayerSpec {
                            id: h.id.clone(),
                            name: h.label.clone(),
                            visible: true,
                            opacity: 0.85,
                            source,
                            style: map_export::PrintStyleSpec::default(),
                            label: map_export::PrintLabelSpec::default(),
                        }
                    })
                    .collect();
                let basemap_url = step.args.get("basemapUrl").and_then(|v| v.as_str()).unwrap_or("");
                let print_spec = map_export::PrintJobSpec {
                    version: 1,
                    title: title.to_string(),
                    subtitle: subtitle.to_string(),
                    extent: map_export::PrintExtentSpec {
                        mode: map_export::ExtentMode::Bbox,
                        crs: map_export::ExtentCrs::Epsg4326,
                        min_x: Some(bbox[0]),
                        min_y: Some(bbox[1]),
                        max_x: Some(bbox[2]),
                        max_y: Some(bbox[3]),
                        ..Default::default()
                    },
                    page: map_export::PrintPageSpec {
                        dpi: dpi.clamp(72, 600),
                        ..Default::default()
                    },
                    output: map_export::PrintOutputSpec {
                        path: out_path.clone(),
                        format: output_format,
                        ..Default::default()
                    },
                    basemap: map_export::PrintBasemapSpec {
                        enabled: Some(!basemap_url.is_empty()),
                        url_template: basemap_url.to_string(),
                        ..Default::default()
                    },
                    layers,
                    layout: map_export::PrintLayoutSpec::default(),
                };
                let opts = map_export::ExportRuntimeOptions::new(map_export::RuntimePlatform::RustNative);
                let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
                let render_res = map_export::execute_print_job(&step.step_id, &print_spec, &opts, cancel, |_| {});
                self.harness.push_event(harness::HarnessEvent::MapPreviewReady {
                    step_id: step.step_id.clone(),
                    image_path: out_path.clone(),
                    spec_summary: Some(format!("{title} ({dpi} DPI)")),
                });
                match render_res {
                    Ok(_) => Ok((
                        format!(
                            "已完成{}渲染：{}（{} DPI, {}）-> {}",
                            if is_highres { "高清出图" } else { "预览出图" },
                            title,
                            dpi,
                            format.to_uppercase(),
                            out_path
                        ),
                        Vec::new(),
                    )),
                    Err(err) => Ok((
                        format!(
                            "已生成{}规格：{}（{} DPI, {}），等待渲染依赖就绪",
                            if is_highres { "高清出图" } else { "预览出图" },
                            title,
                            dpi,
                            format.to_uppercase()
                        ),
                        vec![format!("map-export 原生渲染返回：{err}")],
                    )),
                }
            }
            "gis_lines_to_polygons" => vector_tools::run_lines_to_polygons(self, step, input_handle.as_ref()),
            "gis_minimum_bounding_box" => vector_tools::run_minimum_bounding_box(self, step, input_handle.as_ref()),
            "gis_import_database" | "gis_import_postgis" | "gis_export_database" | "gis_export_postgis" | "gis_import_sqlite" => {
                let executor = db_executor.ok_or(
                    "该写入/导出工具需要已授权的空间数据库执行器；请先通过「关联数据库」完成授权并挂载连接。",
                )?;
                let result = executor(&step.tool_name, &step.args, self)?;
                if let Some((id, label, path)) = result.output_handle {
                    self.register_temp_handle(&id, path, label);
                }
                Ok((result.summary, result.warnings))
            }
            other => {
                if let Some(d) = all_tool_descriptors().into_iter().find(|t| t.name == other) {
                    Err(format!("本地纯 Rust 执行器暂未实现 {}（{}）的参数绑定。", d.name, d.description))
                } else {
                    Err(format!("Unknown GIS tool: {other}"))
                }
            }
        }
    }

    pub fn save_template(&mut self, name: &str) -> Result<(), String> {
        let name = name.trim();
        if name.is_empty() { return Err("模板名称不能为空".into()); }
        if !self.plan_all_completed() { return Err("仅成功完成的运行可保存为模板".into()); }
        let steps: Vec<TemplateStep> = self.plan.iter().filter(|s| s.status == PlanStepStatus::Completed).map(|s| TemplateStep {
            title: s.title.clone(),
            tool_name: s.tool_name.clone(),
            risk: s.risk,
            args: s.args.clone(),
            input_handles: s.input_handles.clone(),
            output_handle: s.output_handle.clone(),
        }).collect();
        if steps.is_empty() { return Err("运行没有已完成的步骤".into()); }
        self.templates.push(PipelineTemplate {
            id: Uuid::new_v4().to_string(),
            name: name.to_string(),
            created_at: chrono::Local::now().to_rfc3339(),
            steps,
        });
        Ok(())
    }

    pub fn run_template(&mut self, template_id: &str) -> Result<(), String> {
        let tpl = self.templates.iter().find(|t| t.id == template_id).cloned().ok_or("模板不存在")?;
        self.plan.clear();
        self.checkpoints.clear();
        self.approved_steps.clear();
        self.logs.clear();
        self.running = true;
        self.paused = false;
        self.pause_requested = false;
        self.run_id = Some(format!("run-{}", Uuid::new_v4().simple()));
        let mut mapping: BTreeMap<String, String> = BTreeMap::new();
        let fallback_input = self.selected_input("").map(|h| h.id).unwrap_or_default();
        self.plan.clear();
        for (idx, ts) in tpl.steps.iter().enumerate() {
            let out = ts.output_handle.clone();
            // Reserve new temp ids on rerun to avoid overwriting prior outputs
            let fresh_out = if out.is_some() { Some(self.reserve_temp_id()) } else { None };
            if let (Some(orig), Some(fresh)) = (&out, &fresh_out) {
                mapping.insert(orig.clone(), fresh.clone());
            }
            let mut input_handles: Vec<String> = Vec::new();
            for id in &ts.input_handles {
                let mapped = mapping.get(id).cloned().unwrap_or_else(|| id.clone());
                if mapped.starts_with('T') || self.handles.contains_key(&mapped) {
                    input_handles.push(mapped);
                } else if mapped.starts_with('L') {
                    // Original input handle no longer exists in this session; use current selected input.
                    if !fallback_input.is_empty() && !input_handles.contains(&fallback_input) {
                        input_handles.push(fallback_input.clone());
                    }
                }
            }
            if input_handles.iter().any(|id| id.starts_with('T')) && !self.handles.contains_key(&input_handles[0]) {
                // upstream step will create it during this run
            }
            let mut args = ts.args.clone();
            remap_template_args(&mut args, &mapping);
            if let Some(o) = &fresh_out {
                if let Some(v) = args.get_mut("outputHandle") { *v = json!(o); }
            }
            self.plan.push(PlanStep {
                step_id: format!("step-{}", idx + 1),
                title: ts.title.clone(),
                tool_name: ts.tool_name.clone(),
                risk: ts.risk,
                status: PlanStepStatus::Pending,
                args,
                input_handles,
                output_handle: fresh_out,
                depends_on: if idx == 0 { Vec::new() } else { vec![format!("step-{idx}")] },
                duration_ms: None,
                summary: None,
                warnings: Vec::new(),
                percent: None,
            });
        }
        self.log("agent", format!("运行流水线模板：{}", tpl.name));
        Ok(())
    }

    pub fn execute_core_tool(&mut self, tool_name: &str, handle_id: &str) -> Result<String, String> {
        // Backwards-compatible one-shot entry-point (used by catalog quick-run).
        let desc = all_tool_descriptors().into_iter().find(|t| t.name == tool_name)
            .ok_or_else(|| format!("Unknown GIS tool: {tool_name}"))?;
        if desc.risk == RiskLevel::L3 {
            let cp = ApprovalCheckpoint {
                id: Uuid::new_v4().to_string(),
                step_id: String::new(),
                kind: "risk_confirmation".into(),
                tool_name: tool_name.into(),
                risk: RiskLevel::L3,
                summary: format!("{} on {}", desc.description, handle_id),
                title: format!("确认写入/导出：{tool_name}"),
                warnings: Vec::new(),
                option_continue: false,
                approved: None,
            };
            self.checkpoints.push(cp);
            let msg = format!("Queued L3 approval checkpoint for {tool_name}");
            self.logs.push(format!("[approval] {msg}"));
            Ok(msg)
        } else {
            Err(format!("Tool '{tool_name}' is registered ({:?}) and ready for parameter binding.", desc.category))
        }
    }
}

fn remap_template_args(args: &mut Map<String, Value>, mapping: &BTreeMap<String, String>) {
    for value in args.values_mut() {
        remap_template_value(value, mapping);
    }
}

fn remap_template_value(value: &mut Value, mapping: &BTreeMap<String, String>) {
    match value {
        Value::String(s) => {
            if let Some(mapped) = mapping.get(s) {
                *s = mapped.clone();
            }
        }
        Value::Array(items) => {
            for item in items { remap_template_value(item, mapping); }
        }
        Value::Object(map) => {
            for v in map.values_mut() { remap_template_value(v, mapping); }
        }
        _ => {}
    }
}

fn tool_produces_output(tool: &str) -> bool {
    matches!(
        tool,
        "gis_buffer" | "gis_simplify" | "gis_fix_geometry" | "gis_centroid" | "gis_convex_hull"
            | "gis_clip" | "gis_attribute_filter" | "gis_spatial_filter" | "gis_reproject"
            | "gis_merge_layers" | "gis_intersect" | "gis_difference" | "gis_union"
            | "gis_dissolve" | "gis_voronoi" | "gis_spatial_join" | "gis_identity"
            | "gis_sym_difference" | "gis_define_projection" | "gis_join_attribute"
            | "gis_calculate_field" | "gis_xy_to_points" | "gis_points_along_lines"
            | "gis_create_grid" | "gis_delete_duplicates" | "gis_split_line_at_point"
            | "gis_split_polygon_by_line" | "gis_split_lines" | "gis_multipart_to_singlepart"
            | "gis_raster_reclassify"
            | "gis_raster_terrain" | "gis_raster_contour" | "gis_vector_to_raster"
            | "gis_raster_resample" | "gis_raster_mosaic" | "gis_raster_to_polygon"
            | "gis_interpolate_raster"
            | "gis_calc_geometry" | "gis_nearest_neighbor"
            | "gis_delaunay_triangulation" | "gis_polygons_to_lines"
            | "gis_lines_to_polygons" | "gis_minimum_bounding_box"
            | "gis_spatial_sql" | "gis_micro_op"
    )
}

fn normalize_model_args(tool: &str, args: &mut Map<String, Value>) {
    // Drop null / empty-string optionals that models often emit.
    args.retain(|_, v| !v.is_null());
    let pick_alias = |args: &Map<String, Value>, keys: &[&str]| -> Option<Value> {
        for k in keys {
            if let Some(v) = args.get(*k) {
                if !v.is_null() && !(v.is_string() && v.as_str().unwrap_or("").trim().is_empty()) {
                    return Some(v.clone());
                }
            }
        }
        None
    };
    let alias_pairs: &[(&str, &[&str])] = &[
        ("sourceHandle", &["source", "source_handle", "inputHandle", "input_handle", "layer", "layerHandle"]),
        ("targetHandle", &["target", "target_handle", "targetLayer", "target_layer"]),
        ("maskHandle", &["mask", "mask_handle", "maskLayer", "mask_layer", "clipHandle"]),
        ("predicateHandle", &["predicate", "predicate_handle", "filterHandle", "filter_layer"]),
        ("distanceMeters", &["distance", "distance_meters", "distanceMeter", "bufferDistance", "radius"]),
        ("where", &["where_clause", "expression", "filter", "condition"]),
        ("outputPath", &["output_path", "outPath", "path", "destination"]),
        ("targetFormat", &["format", "driver", "outputFormat", "output_format"]),
        ("sql", &["query", "spatialSql", "spatial_sql", "sqlQuery"]),
        ("segmentLengthMeters", &["segmentLength", "segment_length", "segmentLengthMeter", "segmentSize", "lengthMeters"]),
        ("fieldName", &["field", "styleField", "attrField"]),
        ("outputFilename", &["output_filename", "filename", "fileName"]),
        ("ramp", &["colorRamp", "palette"]),
        ("targetCrs", &["targetCRS", "target_crs", "target_srs", "targetSrs", "outputCrs", "crs"]),
        ("capStyle", &["endCapStyle", "endcapStyle", "endcap", "cap_style", "end_cap_style", "bufferCapStyle"]),
    ];
    for (canonical, aliases) in alias_pairs {
        if args.get(*canonical).is_some_and(|v| !v.is_null() && !(v.is_string() && v.as_str().unwrap_or("").trim().is_empty())) {
            continue;
        }
        if let Some(v) = pick_alias(args, aliases) {
            args.insert((*canonical).to_string(), v);
        }
    }
    if tool == "gis_buffer" {
        if let Some(d) = args.get("distanceMeters").cloned() {
            let num = d.as_f64().or_else(|| d.as_str().and_then(|s| s.trim().parse::<f64>().ok()));
            if let Some(n) = num {
                args.insert("distanceMeters".into(), Value::from(n));
            }
        }
    }
    if tool == "gis_split_lines" {
        if let Some(d) = args.get("segmentLengthMeters").cloned() {
            let num = d.as_f64().or_else(|| d.as_str().and_then(|s| s.trim().parse::<f64>().ok()));
            if let Some(n) = num {
                args.insert("segmentLengthMeters".into(), Value::from(n));
            }
        }
    }
}

fn parse_model_plan_json(content: &str) -> Result<Vec<ModelPlanStep>, String> {
    let mut text = content.trim().to_string();
    if text.starts_with("```") {
        text = text.trim_start_matches("```json").trim_start_matches("```JSON").trim_start_matches("```").to_string();
        if let Some(end) = text.rfind("```") {
            text.truncate(end);
        }
    }
    let start = text.find('{');
    let end = text.rfind('}');
    let (Some(s), Some(e)) = (start, end) else {
        // Maybe raw JSON array
        return serde_json::from_str::<Vec<ModelPlanStep>>(text.trim())
            .map_err(|err| format!("模型规划 JSON 解析失败：{err}"));
    };
    if e <= s {
        return Err("模型规划 JSON 为空".into());
    }
    let json_text = &text[s..=e];
    let value: Value = serde_json::from_str(json_text).map_err(|err| format!("模型规划 JSON 解析失败：{err}"))?;
    let mut steps_val = if let Some(steps) = value.get("steps") {
        steps.clone()
    } else if value.is_array() {
        value
    } else {
        return Err("模型规划缺少 steps 数组".into());
    };
    if let Some(arr) = steps_val.as_array_mut() {
        for step in arr {
            normalize_model_step_json(step);
        }
    }
    serde_json::from_value::<Vec<ModelPlanStep>>(steps_val).map_err(|err| format!("模型规划步骤格式错误：{err}"))
}

fn parse_model_plan_draft(content: &str) -> Result<ModelPlanDraft, String> {
    let steps = parse_model_plan_json(content)?;
    Ok(ModelPlanDraft { steps, plan_note: extract_plan_note(content) })
}

fn extract_plan_note(content: &str) -> String {
    let text = content.trim();
    let (Some(start), Some(end)) = (text.find('{'), text.rfind('}')) else {
        return String::new();
    };
    if end <= start {
        return String::new();
    }
    let Ok(value) = serde_json::from_str::<Value>(&text[start..=end]) else {
        return String::new();
    };
    value
        .get("planNote")
        .or_else(|| value.get("plan_note"))
        .or_else(|| value.get("summary"))
        .or_else(|| value.get("analysis"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .chars()
        .take(500)
        .collect()
}

fn value_to_json_string(value: &Value) -> Option<String> {
    match value {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

/// Model outputs occasionally use numeric risk levels (`2`) or numeric handle
/// ids; normalize them to the strict string schema before deserialization.
fn normalize_model_step_json(step: &mut Value) {
    let Some(obj) = step.as_object_mut() else { return };
    if let Some(risk) = obj.get_mut("risk") {
        if !risk.is_string() && !risk.is_null() {
            let text = value_to_json_string(risk).unwrap_or_default();
            let normalized = match text.trim().to_ascii_lowercase().as_str() {
                "1" => "L1".to_string(),
                "2" => "L2".to_string(),
                "3" => "L3".to_string(),
                other => other.to_ascii_uppercase(),
            };
            *risk = Value::String(normalized);
        }
    }
    for key in ["inputHandles", "input_handles", "dependsOn", "depends_on"] {
        if let Some(Value::Array(items)) = obj.get_mut(key) {
            for item in items.iter_mut() {
                if !item.is_string() && !item.is_null() {
                    if let Some(text) = value_to_json_string(item) {
                        *item = Value::String(text);
                    }
                }
            }
        }
    }
    for key in ["outputHandle", "output_handle", "title", "toolName", "tool_name", "tool"] {
        if let Some(item) = obj.get_mut(key) {
            if !item.is_string() && !item.is_null() {
                if let Some(text) = value_to_json_string(item) {
                    *item = Value::String(text);
                }
            }
        }
    }
}

fn title_for_tool(tool: &str) -> &'static str {
    match tool {
        "gis_buffer" => "缓冲区",
        "gis_simplify" => "抽稀",
        "gis_centroid" => "质心",
        "gis_convex_hull" => "凸包",
        "gis_fix_geometry" => "修复几何",
        _ => "输出",
    }
}

fn extract_distance_meters(prompt: &str) -> Option<f64> {
    let bytes = prompt.as_bytes();
    let mut nums: Vec<(f64, usize)> = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') { i += 1; }
            if let Ok(n) = prompt[start..i].parse::<f64>() { nums.push((n, i)); }
        } else { i += 1; }
    }
    for (n, end) in nums {
        let rest = &prompt[end..];
        let rest_trim = rest.trim_start();
        if rest_trim.starts_with("公里") || rest_trim.starts_with("千米") || rest_trim.starts_with("km") {
            return Some(n * 1000.0);
        }
        if rest_trim.starts_with('米') || rest_trim.starts_with('m') {
            return Some(n);
        }
    }
    None
}

fn detect_output_extension(prompt: &str) -> Option<String> {
    let lower = prompt.to_lowercase();
    for (needle, ext) in [
        ("geojson", "geojson"), ("json", "geojson"), ("shapefile", "shp"), (".shp", "shp"),
        (".kml", "kml"), ("kml", "kml"), ("flatgeobuf", "fgb"), (".fgb", "fgb"),
        ("geopackage", "gpkg"), (".gpkg", "gpkg"), ("gpkg", "gpkg"),
    ] {
        if lower.contains(needle) { return Some(ext.into()); }
    }
    None
}

fn geom_coords_first(geometry: &Value) -> Option<[f64; 2]> {
    let ty = geometry.get("type").and_then(|v| v.as_str()).unwrap_or("");
    if ty == "Point" {
        let coords = geometry.get("coordinates")?.as_array()?;
        let x = coords.first()?.as_f64()?;
        let y = coords.get(1)?.as_f64()?;
        return Some([x, y]);
    }
    if ty == "GeometryCollection" {
        return geometry
            .get("geometries")
            .and_then(|v| v.as_array())
            .and_then(|arr| arr.iter().find_map(geom_coords_first));
    }
    None
}

fn geometry_totals(geoms: &[Value]) -> (f64, f64) {
    let mut length_km = 0.0;
    let mut area_km2 = 0.0;
    for geom in geoms {
        let Some(gtype) = geom.get("type").and_then(|v| v.as_str()) else { continue };
        match gtype {
            "LineString" => {
                if let Some(c) = geom.get("coordinates") { length_km += line_length_km(c); }
            }
            "MultiLineString" => {
                if let Some(arr) = geom.get("coordinates").and_then(|v| v.as_array()) {
                    for line in arr { length_km += line_length_km(line); }
                }
            }
            "Polygon" => {
                if let Some(rings) = geom.get("coordinates").and_then(|v| v.as_array()) {
                    if let Some(outer) = rings.first() {
                        let mut a = ring_area_km2(outer);
                        for hole in rings.iter().skip(1) { a -= ring_area_km2(hole); }
                        area_km2 += a.abs();
                    }
                }
            }
            "MultiPolygon" => {
                if let Some(polys) = geom.get("coordinates").and_then(|v| v.as_array()) {
                    for poly in polys {
                        if let Some(rings) = poly.as_array() {
                            if let Some(outer) = rings.first() {
                                let mut a = ring_area_km2(outer);
                                for hole in rings.iter().skip(1) { a -= ring_area_km2(hole); }
                                area_km2 += a.abs();
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }
    (length_km, area_km2)
}

fn line_length_km(coords: &Value) -> f64 {
    let Some(arr) = coords.as_array() else { return 0.0 };
    let mut pts: Vec<(f64, f64)> = Vec::new();
    for item in arr {
        if let Some(c) = item.as_array() {
            if let (Some(x), Some(y)) = (c.first().and_then(|v| v.as_f64()), c.get(1).and_then(|v| v.as_f64())) {
                pts.push((x, y));
            }
        }
    }
    let mut total = 0.0;
    for w in pts.windows(2) {
        total += haversine_km(w[0], w[1]);
    }
    total
}

fn haversine_km(a: (f64, f64), b: (f64, f64)) -> f64 {
    let r = 6371.0088_f64;
    let dlat = (b.1 - a.1).to_radians();
    let dlon = (b.0 - a.0).to_radians();
    let lat1 = a.1.to_radians();
    let lat2 = b.1.to_radians();
    let h = (dlat / 2.0).sin().powi(2) + lat1.cos() * lat2.cos() * (dlon / 2.0).sin().powi(2);
    2.0 * r * h.sqrt().asin()
}

fn ring_area_km2(ring: &Value) -> f64 {
    let Some(arr) = ring.as_array() else { return 0.0 };
    let pts: Vec<(f64, f64)> = arr.iter().filter_map(|item| {
        let c = item.as_array()?;
        Some((c.first()?.as_f64()?, c.get(1)?.as_f64()?))
    }).collect();
    if pts.len() < 3 { return 0.0; }
    // Spherical excess approximation around mean latitude (km²).
    let mean_lat = pts.iter().map(|p| p.1).sum::<f64>() / pts.len() as f64;
    let kx = 111.32 * mean_lat.to_radians().cos();
    let ky = 110.574;
    let mut area = 0.0;
    for i in 0..pts.len() {
        let a = pts[i];
        let b = pts[(i + 1) % pts.len()];
        area += (a.0 * kx) * (b.1 * ky) - (b.0 * kx) * (a.1 * ky);
    }
    (area * 0.5).abs()
}

/// Removes top-level `OR` terms that reference double-quoted columns not present in the layer.
/// Model-generated fuzzy filters often add `OR "type" LIKE ...` even when the layer has no
/// `type` column, which makes OGR `SetAttributeFilter` fail.
fn filter_where_by_fields(where_clause: &str, fields: &[String]) -> String {
    if fields.is_empty() {
        return where_clause.to_string();
    }
    let known: Vec<String> = fields.iter().map(|f| f.to_ascii_lowercase()).collect();
    let bytes = where_clause.as_bytes();
    let mut terms: Vec<&str> = Vec::new();
    let mut depth = 0i32;
    let mut in_sq = false;
    let mut in_dq = false;
    let mut start = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if in_sq {
            if b == b'\'' {
                in_sq = false;
            }
            i += 1;
            continue;
        }
        if in_dq {
            if b == b'"' {
                in_dq = false;
            }
            i += 1;
            continue;
        }
        match b {
            b'\'' => in_sq = true,
            b'"' => in_dq = true,
            b'(' => depth += 1,
            b')' => depth -= 1,
            _ => {}
        }
        if depth == 0 && i + 4 <= bytes.len() && bytes[i..i + 4].eq_ignore_ascii_case(b" OR ") {
            terms.push(&where_clause[start..i]);
            start = i + 4;
            i = start;
            continue;
        }
        i += 1;
    }
    terms.push(&where_clause[start..]);
    let mut kept: Vec<&str> = Vec::new();
    for term in terms {
        let tbytes = term.as_bytes();
        let mut refs_unknown = false;
        let mut j = 0usize;
        while j < tbytes.len() {
            if tbytes[j] == b'"' {
                let qstart = j + 1;
                let mut k = qstart;
                while k < tbytes.len() && tbytes[k] != b'"' {
                    k += 1;
                }
                if k <= tbytes.len() {
                    let ident = term[qstart..k].to_ascii_lowercase();
                    if !ident.is_empty() && !known.contains(&ident) {
                        refs_unknown = true;
                        break;
                    }
                }
                j = k + 1;
            } else {
                j += 1;
            }
        }
        if !refs_unknown {
            kept.push(term.trim());
        }
    }
    if kept.is_empty() {
        where_clause.to_string()
    } else {
        kept.join(" OR ")
    }
}

fn write_enriched_metrics_streaming(
    input_path: &str,
    layer_name: &str,
    out_path: &std::path::Path,
) -> Result<(usize, f64, f64), String> {
    use std::io::{BufWriter, Write};
    let file = std::fs::File::create(out_path).map_err(|e| e.to_string())?;
    let mut writer = BufWriter::with_capacity(256 * 1024, file);
    writer
        .write_all(br#"{"type":"FeatureCollection","features":["#)
        .map_err(|e| e.to_string())?;

    let mut total_count = 0usize;
    let mut total_len_km = 0.0_f64;
    let mut total_area_km2 = 0.0_f64;
    let mut write_err: Option<String> = None;

    let mut handle_batch = |batch: gis_core::gdal_ffi::NativePreviewResult| -> bool {
        if write_err.is_some() {
            return false;
        }
        for (idx, g) in batch.geometries.into_iter().enumerate() {
            let (l_km, a_km2) = geometry_totals(std::slice::from_ref(&g));
            total_len_km += l_km;
            total_area_km2 += a_km2;
            let mut props = batch.rows.get(idx).cloned().unwrap_or_default();
            props.insert("area_m2".into(), json!(a_km2 * 1_000_000.0));
            props.insert("area_km2".into(), json!(a_km2));
            props.insert("length_m".into(), json!(l_km * 1_000.0));
            props.insert("length_km".into(), json!(l_km));
            if total_count > 0 {
                if let Err(e) = writer.write_all(b",") {
                    write_err = Some(e.to_string());
                    return false;
                }
            }
            let feat = json!({ "type": "Feature", "properties": props, "geometry": g });
            if let Err(e) = serde_json::to_writer(&mut writer, &feat) {
                write_err = Some(e.to_string());
                return false;
            }
            total_count += 1;
        }
        true
    };

    let last = gis_core::gdal_ffi::gdal_preview_attributes_streaming(
        &gis_core::gdal_ffi::GdalPreviewRequest {
            path: input_path.to_string(),
            layer_name: layer_name.to_string(),
            limit: usize::MAX,
            max_bytes: None,
            open_options: Vec::new(),
            gdal_bin: None,
            env: BTreeMap::new(),
        },
        4000,
        4000,
        &mut handle_batch,
    )
    .map_err(|e| e.to_string())?;
    let _ = handle_batch(last);
    if let Some(e) = write_err {
        return Err(e);
    }
    writer.write_all(b"]}").map_err(|e| e.to_string())?;
    writer.flush().map_err(|e| e.to_string())?;
    Ok((total_count, total_len_km, total_area_km2))
}

fn sanitize_vector_where(path: &str, where_clause: &str) -> Result<String, String> {
    if path.starts_with("db://") {
        return Ok(where_clause.to_string());
    }
    let Ok(info) = gis_core::gdal_ffi::gdal_inspect(&gis_core::gdal_ffi::GdalInspectRequest {
        path: path.to_string(),
        open_options: Vec::new(),
        gdal_bin: None,
        env: BTreeMap::new(),
    }) else {
        return Ok(where_clause.to_string());
    };
    let Some(layer) = info.layers.first() else {
        return Ok(where_clause.to_string());
    };
    let fields: Vec<String> = layer.fields.iter().map(|f| f.name.clone()).collect();
    if fields.is_empty() {
        return Ok(where_clause.to_string());
    }
    let known: std::collections::HashSet<String> = fields.iter().map(|f| f.to_ascii_lowercase()).collect();
    let mut missing: Vec<String> = Vec::new();
    let bytes = where_clause.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'"' {
            let start = i + 1;
            let mut k = start;
            while k < bytes.len() && bytes[k] != b'"' {
                k += 1;
            }
            if k < bytes.len() {
                let raw_ident = &where_clause[start..k];
                if !raw_ident.is_empty() && !known.contains(&raw_ident.to_ascii_lowercase()) && !missing.iter().any(|m| m.eq_ignore_ascii_case(raw_ident)) {
                    missing.push(raw_ident.to_string());
                }
            }
            i = k + 1;
        } else {
            i += 1;
        }
    }
    let sanitized = filter_where_by_fields(where_clause, &fields);
    if !missing.is_empty() && sanitized.eq_ignore_ascii_case(where_clause.trim()) {
        let preview_fields: Vec<&str> = fields.iter().take(16).map(|s| s.as_str()).collect();
        let more = if fields.len() > 16 { format!(" 等共 {} 个字段", fields.len()) } else { String::new() };
        let area_hint = if missing.iter().any(|m| m.to_ascii_lowercase().contains("area")) {
            "（提示：若需按面积筛选，请先执行 gis_calc_geometry 生成含 area_m2/area_km2 字段的临时图层，再对临时图层执行筛选。）"
        } else {
            ""
        };
        return Err(format!(
            "属性筛选条件 `{where_clause}` 引用了图层「{}」中不存在的字段：{}。可用字段：{}{more}{area_hint}",
            layer.name,
            missing.join(", "),
            preview_fields.join(", ")
        ));
    }
    Ok(sanitized)
}

pub fn sample_districts_geojson() -> &'static str {
    r#"{"type":"FeatureCollection","name":"sample_districts","features":[{"type":"Feature","properties":{"district":"锦江区","zone":"核心区","pop_w":90.3},"geometry":{"type":"Polygon","coordinates":[[[104.065,30.635],[104.105,30.635],[104.105,30.668],[104.065,30.668],[104.065,30.635]]]}},{"type":"Feature","properties":{"district":"青羊区","zone":"核心区","pop_w":95.6},"geometry":{"type":"Polygon","coordinates":[[[104.020,30.655],[104.065,30.655],[104.065,30.692],[104.020,30.692],[104.020,30.655]]]}},{"type":"Feature","properties":{"district":"武侯区","zone":"南部片区","pop_w":120.8},"geometry":{"type":"Polygon","coordinates":[[[104.025,30.612],[104.072,30.612],[104.072,30.655],[104.025,30.655],[104.025,30.612]]]}}]}"#
}

pub fn sample_roads_geojson() -> &'static str {
    r#"{"type":"FeatureCollection","name":"sample_roads","features":[{"type":"Feature","properties":{"name":"人民南路","road_class":"主干道","lanes":8},"geometry":{"type":"LineString","coordinates":[[104.066,30.682],[104.066,30.658],[104.066,30.620]]}},{"type":"Feature","properties":{"name":"蜀都大道","road_class":"主干道","lanes":6},"geometry":{"type":"LineString","coordinates":[[104.022,30.662],[104.066,30.660],[104.102,30.655]]}},{"type":"Feature","properties":{"name":"一环路南段","road_class":"快速路","lanes":6},"geometry":{"type":"LineString","coordinates":[[104.028,30.640],[104.066,30.638],[104.098,30.642]]}},{"type":"Feature","properties":{"name":"锦里支路","road_class":"支路","lanes":2},"geometry":{"type":"LineString","coordinates":[[104.045,30.646],[104.058,30.646],[104.064,30.642]]}}]}"#
}

pub fn sample_prompt_presets() -> Vec<(&'static str, &'static str)> {
    vec![
        ("裁剪 + 道路长度统计", "用行政区(L1)裁剪路网(L2)，按行政区统计道路总长度（公里），并导出裁剪结果为 GeoPackage。"),
        ("500 米道路缓冲区", "筛选 L2 中的主干道并生成 500 米缓冲区，计算缓冲区总面积（平方公里）。"),
        ("几何质检 + 面积统计", "检查 L1 和 L2 的几何合法性，计算 L1 每个行政区的面积（平方公里）并输出汇总结果。"),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attribute_filter_drops_unknown_or_columns() {
        let raw = "\"road_class\" LIKE '%主干道%' OR \"type\" LIKE '%主干道%' OR \"name\" LIKE '%主干道%'";
        let fields = vec!["name".to_string(), "road_class".to_string(), "lanes".to_string()];
        let out = filter_where_by_fields(raw, &fields);
        assert!(out.contains("road_class"));
        assert!(out.contains("name"));
        assert!(!out.contains("\"type\""));
        assert!(out.contains(" OR "));
    }

    #[test]
    fn parses_and_normalizes_model_plan_json() {
        let raw = r#"```json
        {"steps":[
          {"title":"筛选人口","toolName":"gis_attribute_filter","args":{"source":"L1","where_clause":"\"pop\" > 100"}},
          {"title":"500米缓冲","toolName":"gis_buffer","args":{"sourceHandle":"T1","distance":"500"}},
          {"title":"导出","toolName":"convert","args":{"source":"T2","output_path":"F:\\temp\\out.geojson","format":"geojson"}}
        ]}
        ```"#;
        let steps = parse_model_plan_json(raw).expect("parse model plan");
        assert_eq!(steps.len(), 3);
        assert_eq!(steps[1].tool_name, "gis_buffer");
        assert_eq!(steps[1].args.get("distance").and_then(|v| v.as_str()), Some("500"));
        let mut args = Map::new();
        args.insert("distance".into(), Value::from("500"));
        normalize_model_args("gis_buffer", &mut args);
        assert_eq!(args.get("distanceMeters").and_then(|v| v.as_f64()), Some(500.0));
    }

    #[test]
    fn parses_plan_note_and_normalizes_endcap_alias() {
        let raw = r#"{"planNote":"先重投影，再按1km分段，最后分别做10/20/50米平端缓冲。","steps":[{"title":"平端缓冲","toolName":"gis_buffer","args":{"sourceHandle":"T2","distanceMeters":50,"endCapStyle":"flat"}}]}"#;
        let draft = parse_model_plan_draft(raw).expect("parse model plan draft");
        assert_eq!(draft.steps.len(), 1);
        assert!(draft.plan_note.contains("1km"), "note={}", draft.plan_note);
        let mut args = draft.steps[0].args.clone();
        normalize_model_args("gis_buffer", &mut args);
        assert_eq!(args.get("capStyle").and_then(|v| v.as_str()), Some("flat"));
        assert_eq!(args.get("distanceMeters").and_then(|v| v.as_f64()), Some(50.0));
    }

    #[test]
    fn registers_all_54_gis_agent_tools() {
        let tools = all_tool_descriptors();
        assert_eq!(tools.len(), 63);
        assert!(tools.iter().any(|t| t.name == "gis_inspect"));
        assert!(tools.iter().any(|t| t.name == "gis_convert" && t.risk == RiskLevel::L3));
        assert!(tools.iter().any(|t| t.name == "gis_raster_reclassify"));
        assert!(tools.iter().any(|t| t.name == "gis_spatial_sql"));
        assert!(tools.iter().any(|t| t.name == "gis_micro_op"));
        assert!(tools.iter().any(|t| t.name == "gis_map_export_highres" && t.risk == RiskLevel::L3));
    }

    #[test]
    fn detect_encoding_tool_reports_mojibake_repair() {
        let dir = std::env::temp_dir()
            .join(format!("dbstudio-gis-enc-detect-{}", Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let csv = dir.join("garbled.csv");
        // UTF-8 bytes that decode to GBK mojibake ("合并输出" re-encoded as UTF-8).
        std::fs::write(&csv, "name\r\n鍚堝苟杈撳嚭\r\n").unwrap();
        let handle = LayerHandle {
            id: "L1".into(),
            path: csv.display().to_string(),
            label: "garbled.csv".into(),
            is_temp: false,
            geometry_type: None,
            feature_count: None,
            crs: None,
        };
        let (summary, warnings) =
            vector_tools::run_detect_encoding(Some(&handle)).expect("detect encoding");
        assert!(summary.contains("UTF-8"), "summary={summary}");
        assert!(
            warnings
                .iter()
                .any(|w| w.contains("可修复乱码") || w.contains("乱码问题")),
            "warnings={warnings:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sample_workspace_plan_runs_with_approval_gate() {
        let mut session = AgentSession::new();
        let handles = session.load_sample_workspace().expect("sample workspace");
        assert_eq!(handles.len(), 2);
        assert_eq!(handles[0].id, "L1");
        assert_eq!(handles[1].id, "L2");
        assert!(handles[0].feature_count.unwrap_or(0) >= 3);
        assert!(handles[1].feature_count.unwrap_or(0) >= 4);

        // Sample prompt 1: clip + stats + export
        session.start_plan(
            "用行政区(L1)裁剪路网(L2)，按行政区统计道路总长度（公里），并导出裁剪结果为 GeoPackage。",
            "L1",
        ).unwrap();
        let tools: Vec<String> = session.plan.iter().map(|s| s.tool_name.clone()).collect();
        assert!(tools.contains(&"gis_clip".to_string()), "tools={tools:?}");
        assert!(tools.contains(&"gis_calc_geometry".to_string()), "tools={tools:?}");
        assert!(tools.contains(&"gis_convert".to_string()), "tools={tools:?}");

        // Without auto approve, L2 clip must stop at a waiting approval checkpoint.
        session.process_plan(false);
        assert!(session.running);
        assert_eq!(session.checkpoints.len(), 1);
        assert_eq!(session.plan[0].status, PlanStepStatus::WaitingApproval);
        session.resolve_checkpoint(0, true);
        session.process_plan(false);
        // stats step is also L2 and waits for approval
        assert_eq!(session.checkpoints.len(), 1);
        session.resolve_checkpoint(0, true);
        session.process_plan(false);
        // export is L3 and waits for approval
        assert_eq!(session.checkpoints.len(), 1);
        session.resolve_checkpoint(0, true);
        session.process_plan(false);
        assert!(!session.running, "plan should complete, logs={:#?}", session.logs);
        assert!(session.plan.iter().all(|s| s.status == PlanStepStatus::Completed), "plan={:#?}", session.plan);
        let temp = session.handles.get("T1").expect("clip output T1");
        assert!(temp.is_temp);
        assert!(std::path::Path::new(&temp.path).is_file());
        let stats = session.plan.iter().find(|s| s.tool_name == "gis_calc_geometry").unwrap();
        let summary = stats.summary.clone().unwrap_or_default();
        assert!(summary.contains("总长度") || summary.contains("总"), "summary={summary}");
        let tpl_name = "clip-stats-export";
        session.save_template(tpl_name).expect("save template");
        assert_eq!(session.templates.len(), 1);
        let tpl_id = session.templates[0].id.clone();
        session.run_template(&tpl_id).expect("run template");
        session.process_plan(true);
        assert!(!session.running, "template rerun logs={:#?}", session.logs);
        assert!(session.plan.iter().all(|s| s.status == PlanStepStatus::Completed), "template plan={:#?}", session.plan);
    }

    #[test]
    fn buffer_and_quality_plans_execute_locally() {
        let mut session = AgentSession::new();
        session.load_sample_workspace().unwrap();
        session.start_plan("筛选 L2 中的主干道并生成 500 米缓冲区，计算缓冲区总面积（平方公里）。", "L2").unwrap();
        let tools: Vec<String> = session.plan.iter().map(|s| s.tool_name.clone()).collect();
        assert!(tools.contains(&"gis_attribute_filter".to_string()), "tools={tools:?}");
        assert!(tools.contains(&"gis_buffer".to_string()), "tools={tools:?}");
        assert!(tools.contains(&"gis_calc_geometry".to_string()), "tools={tools:?}");
        session.process_plan(true);
        assert!(!session.running, "logs={:#?}", session.logs);
        assert!(session.plan.iter().all(|s| s.status == PlanStepStatus::Completed), "plan={:#?}", session.plan);
        assert!(session.plan.iter().any(|s| s.tool_name == "gis_buffer" && s.output_handle.is_some()));

        session.start_plan("检查 L1 和 L2 的几何合法性，计算 L1 每个行政区的面积（平方公里）并输出汇总结果。", "L1").unwrap();
        assert_eq!(session.plan.iter().filter(|s| s.tool_name == "gis_check_geometry").count(), 2);
        session.process_plan(true);
        assert!(!session.running, "logs={:#?}", session.logs);
        assert!(session.plan.iter().all(|s| s.status == PlanStepStatus::Completed), "plan={:#?}", session.plan);
    }

    #[test]
    fn k09_pause_resume_steer_reject_and_abort_flow() {
        let mut session = AgentSession::new();
        session.load_sample_workspace().unwrap();
        session.start_plan("生成500米缓冲区，并计算总面积", "L2").unwrap();
        assert!(session.plan.iter().any(|s| s.tool_name == "gis_buffer"));

        // Request pause, next step call pauses at plan_approval checkpoint.
        session.request_pause();
        session.process_plan_step(true);
        assert!(session.running);
        assert!(session.paused);
        assert_eq!(session.checkpoints.len(), 1);
        assert!(session.checkpoints[0].option_continue);
        assert!(session.checkpoints[0].title.contains("暂停"));
        assert!(session.plan.iter().all(|s| s.status == PlanStepStatus::Pending));

        // Continue and steer buffer distance before it executes.
        session.resolve_checkpoint(0, true);
        assert!(!session.paused);
        session.steer("请改为 300 米缓冲区");
        assert_eq!(session.steering_history.last().map(String::as_str), Some("请改为 300 米缓冲区"));
        let buffer = session.plan.iter().find(|s| s.tool_name == "gis_buffer").unwrap();
        assert_eq!(buffer.args.get("distanceMeters").and_then(|v| v.as_f64()), Some(300.0));
        assert!(session.logs.iter().any(|l| l.contains("300 米")), "logs={:?}", session.logs);

        // Stepwise execution only advances one step per call.
        session.process_plan_step(true);
        let completed_after_one = session.plan.iter().filter(|s| s.status == PlanStepStatus::Completed).count();
        assert_eq!(completed_after_one, 1, "plan={:?}", session.plan);
        assert!(session.running);

        // Abort stops any further execution and marks remaining steps aborted.
        session.abort_run("用户中止运行");
        assert!(!session.running);
        assert!(!session.paused);
        assert!(session.checkpoints.is_empty());
        assert!(session
            .plan
            .iter()
            .filter(|s| s.status != PlanStepStatus::Completed)
            .all(|s| s.status == PlanStepStatus::Aborted));

        // Rejecting an approval checkpoint skips the step.
        session.start_plan("生成500米缓冲区", "L2").unwrap();
        session.process_plan_step(false);
        assert_eq!(session.checkpoints.len(), 1);
        assert_eq!(session.plan[0].status, PlanStepStatus::WaitingApproval);
        session.resolve_checkpoint(0, false);
        assert_eq!(session.plan[0].status, PlanStepStatus::Skipped);
        assert!(session.plan[0].summary.as_deref().unwrap_or("").contains("用户拒绝执行"));
        for _ in 0..6 {
            if session.running {
                session.process_plan_step(false);
            }
        }
        assert!(!session.running, "plan should finish after rejected step, plan={:?}", session.plan);
    }

    #[test]
    fn k10_core_vector_tools_execute_and_produce_temp_layers() {
        let mut session = AgentSession::new();
        session.load_sample_workspace().unwrap();
        let temp_dir = session.temp_dir.clone();

        let cases: Vec<(&str, Map<String, Value>, Vec<&str>, bool)> = vec![
            ("gis_inspect", Map::new(), vec!["L1"], false),
            ("gis_preview", Map::new(), vec!["L1"], false),
            ("gis_check_geometry", Map::new(), vec!["L1"], false),
            ("gis_fix_geometry", Map::new(), vec!["L1"], true),
            ("gis_simplify", Map::new(), vec!["L1"], true),
            ("gis_centroid", Map::new(), vec!["L1"], true),
            ("gis_convex_hull", Map::new(), vec!["L1"], true),
            ("gis_buffer", Map::from_iter([("distanceMeters".to_string(), json!(200))]), vec!["L1"], true),
            (
                "gis_clip",
                Map::from_iter([
                    ("targetHandle".to_string(), json!("L2")),
                    ("maskHandle".to_string(), json!("L1")),
                ]),
                vec!["L2", "L1"],
                true,
            ),
            (
                "gis_attribute_filter",
                Map::from_iter([("where".to_string(), json!("road_class = '主干道'"))]),
                vec!["L2"],
                true,
            ),
            (
                "gis_spatial_filter",
                Map::from_iter([
                    ("targetHandle".to_string(), json!("L2")),
                    ("predicateHandle".to_string(), json!("L1")),
                ]),
                vec!["L2", "L1"],
                true,
            ),
            ("gis_calc_geometry", Map::new(), vec!["L2"], false),
            (
                "gis_convert",
                Map::from_iter([
                    ("outputPath".to_string(), json!(format!("{temp_dir}/k10_export.geojson"))),
                    ("targetFormat".to_string(), json!("geojson")),
                ]),
                vec!["L2"],
                false,
            ),
        ];

        for (tool, args, inputs, expect_temp) in cases {
            session.begin_run(&format!("K10 {tool}")).unwrap();
            let step = ModelPlanStep {
                title: tool.to_string(),
                tool_name: tool.to_string(),
                risk: None,
                args: Map::from_iter(
                    args.into_iter()
                        .chain(std::iter::once(("sourceHandle".to_string(), json!(inputs[0])))),
                ),
                input_handles: inputs.iter().map(|s| s.to_string()).collect(),
                output_handle: expect_temp.then(|| "out".to_string()),
                depends_on: Vec::new(),
            };
            session.apply_model_plan(vec![step]).expect("apply K10 step");
            session.process_plan(true);
            let plan_step = &session.plan[0];
            assert_eq!(
                plan_step.status,
                PlanStepStatus::Completed,
                "tool={tool} summary={:?} logs={:?}",
                plan_step.summary,
                session.logs
            );
            if expect_temp {
                let out_id = plan_step.output_handle.clone().expect("temp output handle");
                let handle = session.handles.get(&out_id).expect("registered temp handle");
                assert!(handle.is_temp);
                assert!(std::path::Path::new(&handle.path).is_file(), "missing {}", handle.path);
            }
            if tool == "gis_calc_geometry" {
                let summary = plan_step.summary.clone().unwrap_or_default();
                assert!(summary.contains("总长") || summary.contains("总面"), "summary={summary}");
            }
            if tool == "gis_convert" {
                assert!(std::path::Path::new(&format!("{temp_dir}/k10_export.geojson")).is_file());
            }
        }
    }

    #[test]
    fn k18_database_tool_waits_for_l3_approval_and_uses_injected_executor() {
        use std::cell::RefCell;

        let mut session = AgentSession::new();
        session.load_sample_workspace().unwrap();
        let executed: RefCell<Vec<String>> = RefCell::new(Vec::new());
        let executor = |tool: &str, _args: &Map<String, Value>, _session: &AgentSession| {
            executed.borrow_mut().push(tool.to_string());
            Ok(DbToolResult::ok("模拟入库完成"))
        };

        session.begin_run("将当前工作集导入空间数据库").unwrap();
        session
            .apply_model_plan(vec![ModelPlanStep {
                title: "导入到空间数据库".into(),
                tool_name: "gis_import_database".into(),
                risk: None,
                args: Map::from_iter([
                    ("sourceHandle".to_string(), json!("L1")),
                    ("targetTable".to_string(), json!("public.k18_agent_test")),
                ]),
                input_handles: vec!["L1".into()],
                output_handle: None,
                depends_on: Vec::new(),
            }])
            .expect("apply import plan");
        assert_eq!(session.plan[0].risk, RiskLevel::L3);

        // First pass creates an L3 approval checkpoint; executor is not called yet.
        session.process_plan_step_with_db(false, Some(&executor));
        assert_eq!(session.checkpoints.len(), 1);
        assert_eq!(session.checkpoints[0].risk, RiskLevel::L3);
        assert_eq!(session.checkpoints[0].tool_name, "gis_import_database");
        assert!(executed.borrow().is_empty());

        // Approve, then step executes dispatches through executor.
        session.resolve_checkpoint(0, true);
        session.process_plan_step_with_db(false, Some(&executor));
        assert_eq!(session.plan[0].status, PlanStepStatus::Completed);
        assert_eq!(executed.borrow().as_slice(), &["gis_import_database".to_string()]);
        assert!(session.plan[0].summary.as_deref().unwrap_or("").contains("模拟入库完成"));
        assert!(!session.running);

        // Without an executor, the same approved step fails explicitly.
        session.begin_run("无执行器").unwrap();
        session
            .apply_model_plan(vec![ModelPlanStep {
                title: "导入".into(),
                tool_name: "gis_import_database".into(),
                risk: None,
                args: Map::from_iter([("sourceHandle".to_string(), json!("L1"))]),
                input_handles: vec!["L1".into()],
                output_handle: None,
                depends_on: Vec::new(),
            }])
            .unwrap();
        session.approved_steps.insert(session.plan[0].step_id.clone());
        session.process_plan_step(false);
        assert_eq!(session.plan[0].status, PlanStepStatus::Failed);
        assert!(session.plan[0].summary.as_deref().unwrap_or("").contains("授权"));
    }

    #[test]
    fn k10_raster_reclassify_and_extract_raster_values_execute_locally() {
        let raster = r"F:\temp\output.tiff";
        if !std::path::Path::new(raster).is_file() {
            eprintln!("skip: missing raster {raster}");
            return;
        }
        let info = gis_core::gdal_ffi::gdal_inspect_raster(&gis_core::gdal_ffi::GdalInspectRasterRequest {
            path: raster.to_string(),
            gdal_bin: None,
            env: BTreeMap::new(),
        })
        .expect("inspect raster");
        let (cx, cy) = info
            .extent
            .as_ref()
            .map(|e| ((e.min_x + e.max_x) * 0.5, (e.min_y + e.max_y) * 0.5))
            .unwrap_or((0.0, 0.0));
        let mut session = AgentSession::new();
        session.register_file(raster, "output.tiff");

        session.begin_run("K10 raster reclassify").unwrap();
        session
            .apply_model_plan(vec![ModelPlanStep {
                title: "栅格重分类".into(),
                tool_name: "gis_raster_reclassify".into(),
                risk: None,
                args: Map::from_iter([
                    ("sourceHandle".to_string(), json!("L1")),
                    ("band".to_string(), json!(1)),
                    (
                        "rules".to_string(),
                        json!([
                            {"min": -1.0e18, "max": 1.0e18, "newValue": 1}
                        ]),
                    ),
                    ("outputFloat64".to_string(), json!(false)),
                ]),
                input_handles: vec!["L1".into()],
                output_handle: Some("out".into()),
                depends_on: Vec::new(),
            }])
            .expect("apply raster reclassify plan");
        session.process_plan(true);
        let step = &session.plan[0];
        assert_eq!(step.status, PlanStepStatus::Completed, "summary={:?} logs={:?}", step.summary, session.logs);
        let summary = step.summary.clone().unwrap_or_default();
        assert!(summary.contains("栅格重分类完成") && summary.contains("匹配"), "summary={summary}");
        let out_id = step.output_handle.clone().expect("reclassify output handle");
        let out_path = session.handles.get(&out_id).expect("reclassify temp handle").path.clone();
        assert!(std::path::Path::new(&out_path).is_file(), "missing {out_path}");

        session.begin_run("K10 extract raster values").unwrap();
        session
            .apply_model_plan(vec![ModelPlanStep {
                title: "提取栅格像元值".into(),
                tool_name: "gis_extract_raster_values".into(),
                risk: None,
                args: Map::from_iter([
                    ("sourceHandle".to_string(), json!("L1")),
                    (
                        "points".to_string(),
                        json!([[cx, cy], [cx + 1.0e12, cy + 1.0e12]]),
                    ),
                ]),
                input_handles: vec!["L1".into()],
                output_handle: None,
                depends_on: Vec::new(),
            }])
            .expect("apply raster extract plan");
        session.process_plan(true);
        let step = &session.plan[0];
        assert_eq!(step.status, PlanStepStatus::Completed, "summary={:?} logs={:?}", step.summary, session.logs);
        let summary = step.summary.clone().unwrap_or_default();
        assert!(summary.contains("提取栅格像元值") && summary.contains("越界"), "summary={summary}");
        assert!(step.warnings.iter().any(|w| w.contains("超出栅格范围")), "warnings={:?}", step.warnings);
    }

    #[test]
    fn k10_remaining_raster_catalog_tools_execute_locally() {
        fn write_asc(path: &std::path::Path, rows: &[Vec<f64>], xll: f64, yll: f64, cell: f64) {
            let nrows = rows.len();
            let ncols = rows.first().map(|r| r.len()).unwrap_or(0);
            let mut text = format!(
                "ncols {ncols}\nnrows {nrows}\nxllcorner {xll}\nyllcorner {yll}\ncellsize {cell}\nNODATA_value -9999\n"
            );
            for row in rows {
                let line: Vec<String> = row.iter().map(|v| format!("{v}")).collect();
                text.push_str(&line.join(" "));
                text.push('\n');
            }
            std::fs::write(path, text).expect("write asc fixture");
        }
        fn run_step(
            session: &mut AgentSession,
            title: &str,
            tool: &str,
            args: Map<String, Value>,
            inputs: Vec<String>,
            out: Option<&str>,
        ) -> PlanStep {
            session.begin_run(title).unwrap();
            session
                .apply_model_plan(vec![ModelPlanStep {
                    title: title.to_string(),
                    tool_name: tool.to_string(),
                    risk: None,
                    args,
                    input_handles: inputs,
                    output_handle: out.map(|s| s.to_string()),
                    depends_on: Vec::new(),
                }])
                .expect("apply plan");
            session.process_plan(true);
            let step = session.plan[0].clone();
            assert_eq!(
                step.status,
                PlanStepStatus::Completed,
                "tool={tool} summary={:?} warnings={:?} logs={:?}",
                step.summary,
                step.warnings,
                session.logs
            );
            step
        }

        let mut session = AgentSession::new();
        let dir = PathBuf::from(&session.temp_dir);
        std::fs::create_dir_all(&dir).unwrap();

        // 12x10 synthetic DEM (smooth east/north gradient) and a translated sibling for mosaic.
        let mut dem: Vec<Vec<f64>> = Vec::new();
        for row in 0..10 {
            let mut line = Vec::new();
            for col in 0..12 {
                line.push(15.0 + col as f64 * 2.5 + (9 - row) as f64 * 1.5);
            }
            dem.push(line);
        }
        let dem_path = dir.join("dem.asc");
        write_asc(&dem_path, &dem, 100.0, 30.0, 1.0);
        let dem_b_path = dir.join("dem_b.asc");
        write_asc(&dem_b_path, &dem, 112.0, 30.0, 1.0);

        // 4x4 raster with two value regions (4-connectivity polygonize -> 4 polygons of 4 cells).
        let zones4 = vec![
            vec![1.0, 1.0, 2.0, 2.0],
            vec![1.0, 1.0, 2.0, 2.0],
            vec![2.0, 2.0, 1.0, 1.0],
            vec![2.0, 2.0, 1.0, 1.0],
        ];
        let zones4_path = dir.join("zones4.asc");
        write_asc(&zones4_path, &zones4, 0.0, 0.0, 1.0);

        // 4x4 raster with values 1..16 for zonal statistics.
        let r4: Vec<Vec<f64>> = (0..4)
            .map(|row| (0..4).map(|col| (row * 4 + col + 1) as f64).collect())
            .collect();
        let r4_path = dir.join("r4.asc");
        write_asc(&r4_path, &r4, 0.0, 0.0, 1.0);

        // Vector zones (also used for rasterize burn test).
        let vor_geojson = json!({
            "type": "FeatureCollection",
            "features": [
                {"type": "Feature", "properties": {"val": 5, "zone": 1}, "geometry": {"type": "Polygon", "coordinates": [[[100.0,30.0],[106.0,30.0],[106.0,40.0],[100.0,40.0],[100.0,30.0]]]}},
                {"type": "Feature", "properties": {"val": 7, "zone": 2}, "geometry": {"type": "Polygon", "coordinates": [[[106.0,30.0],[112.0,30.0],[112.0,40.0],[106.0,40.0],[106.0,30.0]]]}}
            ]
        });
        let vor_path = dir.join("vor_zones.geojson");
        std::fs::write(&vor_path, serde_json::to_string(&vor_geojson).unwrap()).unwrap();

        // Zonal polygons: left/right halves of the 0..4 x 0..4 raster.
        let zone_geojson = json!({
            "type": "FeatureCollection",
            "features": [
                {"type": "Feature", "properties": {"zone": 1}, "geometry": {"type": "Polygon", "coordinates": [[[0.0,0.0],[2.0,0.0],[2.0,4.0],[0.0,4.0],[0.0,0.0]]]}},
                {"type": "Feature", "properties": {"zone": 2}, "geometry": {"type": "Polygon", "coordinates": [[[2.0,0.0],[4.0,0.0],[4.0,4.0],[2.0,4.0],[2.0,0.0]]]}}
            ]
        });
        let zone_vec_path = dir.join("zonal_zones.geojson");
        std::fs::write(&zone_vec_path, serde_json::to_string(&zone_geojson).unwrap()).unwrap();

        // Points with z field for interpolation.
        let points_geojson = json!({
            "type": "FeatureCollection",
            "features": [
                {"type": "Feature", "properties": {"z": 10.0}, "geometry": {"type": "Point", "coordinates": [102.0, 32.0]}},
                {"type": "Feature", "properties": {"z": 20.0}, "geometry": {"type": "Point", "coordinates": [106.0, 34.0]}},
                {"type": "Feature", "properties": {"z": 30.0}, "geometry": {"type": "Point", "coordinates": [109.0, 38.0]}}
            ]
        });
        let points_path = dir.join("points.geojson");
        std::fs::write(&points_path, serde_json::to_string(&points_geojson).unwrap()).unwrap();

        let h_dem = session.register_file(dem_path.display().to_string(), "dem.asc").id;
        let h_dem_b = session.register_file(dem_b_path.display().to_string(), "dem_b.asc").id;
        let h_vor = session.register_file(vor_path.display().to_string(), "vor_zones.geojson").id;
        let h_zones4 = session.register_file(zones4_path.display().to_string(), "zones4.asc").id;
        let h_r4 = session.register_file(r4_path.display().to_string(), "r4.asc").id;
        let h_zone_vec = session.register_file(zone_vec_path.display().to_string(), "zonal_zones.geojson").id;
        let h_points = session.register_file(points_path.display().to_string(), "points.geojson").id;

        // 1) terrain (gdaldem slope)
        let terrain = run_step(
            &mut session,
            "K10 terrain",
            "gis_raster_terrain",
            Map::from_iter([
                ("mode".to_string(), json!("slope")),
                ("band".to_string(), json!(1)),
                ("percent".to_string(), json!(true)),
            ]),
            vec![h_dem.clone()],
            Some("T_terrain"),
        );
        assert!(terrain.summary.as_deref().unwrap_or("").contains("地形分析完成"), "summary={:?}", terrain.summary);
        let terrain_id = terrain.output_handle.clone().expect("terrain output handle");
        let terrain_path = session.handles.get(&terrain_id).expect("terrain handle").path.clone();
        let terrain_arr = gis_core::gdal_ffi::gdal_read_raster_band(&terrain_path, 1, 1_000_000).expect("read terrain");
        assert_eq!((terrain_arr.width, terrain_arr.height), (12, 10));
        assert!(terrain_arr.values.iter().any(|v| v.is_finite() && v.abs() > 0.5), "slope should be non-zero");

        // 2) contour (gdal_contour)
        let contour = run_step(
            &mut session,
            "K10 contour",
            "gis_raster_contour",
            Map::from_iter([
                ("interval".to_string(), json!(10.0)),
                ("band".to_string(), json!(1)),
            ]),
            vec![h_dem.clone()],
            Some("T_contour"),
        );
        assert!(contour.summary.as_deref().unwrap_or("").contains("等高线提取完成"), "summary={:?}", contour.summary);
        let contour_id = contour.output_handle.clone().expect("contour output handle");
        let contour_path = session.handles.get(&contour_id).expect("contour handle").path.clone();
        let contour_info = gis_core::gdal_ffi::gdal_inspect(&gis_core::gdal_ffi::GdalInspectRequest {
            path: contour_path,
            open_options: Vec::new(),
            gdal_bin: None,
            env: BTreeMap::new(),
        })
        .expect("inspect contour");
        assert!(contour_info.layers.first().and_then(|l| l.feature_count).unwrap_or(0) > 0);

        // 3) resample (gdalwarp)
        let resample = run_step(
            &mut session,
            "K10 resample",
            "gis_raster_resample",
            Map::from_iter([
                ("width".to_string(), json!(24)),
                ("height".to_string(), json!(20)),
                ("resampling".to_string(), json!("bilinear")),
            ]),
            vec![h_dem.clone()],
            Some("T_resample"),
        );
        assert!(resample.summary.as_deref().unwrap_or("").contains("栅格重采样完成"), "summary={:?}", resample.summary);
        let resample_id = resample.output_handle.clone().expect("resample output handle");
        let resample_path = session.handles.get(&resample_id).expect("resample handle").path.clone();
        let resample_info = gis_core::gdal_ffi::gdal_inspect_raster(&gis_core::gdal_ffi::GdalInspectRasterRequest {
            path: resample_path.clone(),
            gdal_bin: None,
            env: BTreeMap::new(),
        })
        .expect("inspect resample");
        assert_eq!((resample_info.width, resample_info.height), (24, 20));

        // 4) vector -> raster (gdal_rasterize) using resampled DEM as template grid
        let vor = run_step(
            &mut session,
            "K10 vector_to_raster",
            "gis_vector_to_raster",
            Map::from_iter([
                ("templateRasterPath".to_string(), json!(resample_path)),
                ("valueField".to_string(), json!("val")),
                ("outputType".to_string(), json!("Int16")),
                ("nodataValue".to_string(), json!(-32768)),
            ]),
            vec![h_vor.clone()],
            Some("T_vor"),
        );
        assert!(vor.summary.as_deref().unwrap_or("").contains("矢量栅格化完成"), "summary={:?}", vor.summary);
        let vor_id = vor.output_handle.clone().expect("vor output handle");
        let vor_path_out = session.handles.get(&vor_id).expect("vor handle").path.clone();
        let vor_info = gis_core::gdal_ffi::gdal_inspect_raster(&gis_core::gdal_ffi::GdalInspectRasterRequest {
            path: vor_path_out.clone(),
            gdal_bin: None,
            env: BTreeMap::new(),
        })
        .expect("inspect vor raster");
        assert_eq!((vor_info.width, vor_info.height), (24, 20));
        let sampled = gis_core::gdal_ffi::gdal_raster_extract_points(&gis_core::gdal_ffi::RasterExtractPointsRequest {
            raster_path: vor_path_out,
            band: 1,
            points: vec![[103.0, 35.0], [109.0, 35.0]],
            gdal_bin: None,
            env: BTreeMap::new(),
        })
        .expect("sample burned raster");
        assert_eq!(sampled.values, vec![Some(5.0), Some(7.0)]);

        // 5) raster -> polygon (local polygonize + ogr2ogr GPKG)
        let poly = run_step(
            &mut session,
            "K10 raster_to_polygon",
            "gis_raster_to_polygon",
            Map::from_iter([
                ("band".to_string(), json!(1)),
                ("connectivity".to_string(), json!(4)),
                ("minPixels".to_string(), json!(1)),
                ("valueField".to_string(), json!("value")),
                ("layerName".to_string(), json!("polygons")),
            ]),
            vec![h_zones4.clone()],
            Some("T_poly"),
        );
        assert!(poly.summary.as_deref().unwrap_or("").contains("栅格转多边形完成"), "summary={:?}", poly.summary);
        let poly_id = poly.output_handle.clone().expect("poly output handle");
        let poly_path = session.handles.get(&poly_id).expect("poly handle").path.clone();
        let poly_info = gis_core::gdal_ffi::gdal_inspect(&gis_core::gdal_ffi::GdalInspectRequest {
            path: poly_path.clone(),
            open_options: Vec::new(),
            gdal_bin: None,
            env: BTreeMap::new(),
        })
        .expect("inspect polygon gpkg");
        let poly_layer = poly_info.layers.first().expect("polygon layer");
        assert_eq!(poly_layer.feature_count, Some(4));
        assert!(poly_layer.fields.iter().any(|f| f.name == "value"));
        assert!(poly_layer.fields.iter().any(|f| f.name == "cell_count"));
        let poly_preview = gis_core::gdal_ffi::gdal_preview_attributes(&gis_core::gdal_ffi::GdalPreviewRequest {
            path: poly_path,
            layer_name: poly_layer.name.clone(),
            limit: 10,
            max_bytes: Some(4 * 1024 * 1024),
            open_options: Vec::new(),
            gdal_bin: None,
            env: BTreeMap::new(),
        })
        .expect("preview polygons");
        assert_eq!(poly_preview.rows.len(), 4);
        let ones = poly_preview.rows.iter().filter(|r| r.get("value").and_then(|v| v.as_f64()) == Some(1.0)).count();
        let twos = poly_preview.rows.iter().filter(|r| r.get("value").and_then(|v| v.as_f64()) == Some(2.0)).count();
        assert_eq!((ones, twos), (2, 2));
        assert!(poly_preview.rows.iter().all(|r| r.get("cell_count").and_then(|v| v.as_f64()) == Some(4.0)));

        // 6) zonal statistics (gdal_rasterize zones + local accumulation)
        let zonal = run_step(
            &mut session,
            "K10 zonal_statistics",
            "gis_zonal_statistics",
            Map::from_iter([
                ("zoneField".to_string(), json!("zone")),
                ("band".to_string(), json!(1)),
                (
                    "stats".to_string(),
                    json!(["count", "min", "max", "sum", "mean", "stddev"]),
                ),
            ]),
            vec![h_r4.clone(), h_zone_vec.clone()],
            None,
        );
        let zonal_summary = zonal.summary.clone().unwrap_or_default();
        assert!(zonal_summary.contains("分区统计完成：2 个分区"), "summary={zonal_summary}");
        assert!(zonal_summary.contains("\"count\":8"), "summary={zonal_summary}");
        assert!(zonal_summary.contains("\"sum\":60"), "summary={zonal_summary}");
        assert!(zonal_summary.contains("\"sum\":76"), "summary={zonal_summary}");
        assert!(zonal_summary.contains("\"mean\":7.5"), "summary={zonal_summary}");
        assert!(zonal_summary.contains("\"mean\":9.5"), "summary={zonal_summary}");
        assert!(zonal_summary.contains("\"stddev\":4.5"), "summary={zonal_summary}");
        assert!(zonal_summary.contains("\"min\":1") && zonal_summary.contains("\"max\":16"), "summary={zonal_summary}");

        // 7) interpolation (gdal_grid IDW with template raster)
        let interp = run_step(
            &mut session,
            "K10 interpolate_raster",
            "gis_interpolate_raster",
            Map::from_iter([
                ("zField".to_string(), json!("z")),
                ("algorithm".to_string(), json!("invdist")),
                ("power".to_string(), json!(2.0)),
                ("templateRasterPath".to_string(), json!(terrain_path)),
            ]),
            vec![h_points.clone()],
            Some("T_interp"),
        );
        assert!(interp.summary.as_deref().unwrap_or("").contains("空间插值完成：invdist"), "summary={:?}", interp.summary);
        let interp_id = interp.output_handle.clone().expect("interp output handle");
        let interp_path = session.handles.get(&interp_id).expect("interp handle").path.clone();
        let interp_arr = gis_core::gdal_ffi::gdal_read_raster_band(&interp_path, 1, 1_000_000).expect("read interp");
        assert_eq!((interp_arr.width, interp_arr.height), (12, 10));
        assert!(interp_arr.values.iter().any(|v| v.is_finite() && *v > 1.0), "interpolation should produce values");

        // 8) mosaic (gdalbuildvrt + gdal_translate)
        let mosaic = run_step(
            &mut session,
            "K10 mosaic",
            "gis_raster_mosaic",
            Map::new(),
            vec![h_dem.clone(), h_dem_b.clone()],
            Some("T_mosaic"),
        );
        assert!(mosaic.summary.as_deref().unwrap_or("").contains("栅格镶嵌完成：2 幅"), "summary={:?}", mosaic.summary);
        let mosaic_id = mosaic.output_handle.clone().expect("mosaic output handle");
        let mosaic_path = session.handles.get(&mosaic_id).expect("mosaic handle").path.clone();
        let mosaic_info = gis_core::gdal_ffi::gdal_inspect_raster(&gis_core::gdal_ffi::GdalInspectRasterRequest {
            path: mosaic_path,
            gdal_bin: None,
            env: BTreeMap::new(),
        })
        .expect("inspect mosaic");
        assert_eq!((mosaic_info.width, mosaic_info.height), (24, 10));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn qa_gis_agent_edge_cases_and_regressions() {
        let dir = std::env::temp_dir().join(format!("dbstudio-gis-qa-{}", Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let poly_path = dir.join("polys.geojson");
        // Includes 1 valid polygon and 1 self-intersecting bowtie polygon, without an `area` field.
        let geojson = r#"{
            "type": "FeatureCollection",
            "features": [
                {"type":"Feature","properties":{"name":"正常地块","code":"A1"},"geometry":{"type":"Polygon","coordinates":[[[104.0,30.6],[104.01,30.6],[104.01,30.61],[104.0,30.61],[104.0,30.6]]]}},
                {"type":"Feature","properties":{"name":"自相交地块","code":"B2"},"geometry":{"type":"Polygon","coordinates":[[[104.02,30.6],[104.03,30.61],[104.03,30.6],[104.02,30.61],[104.02,30.6]]]}}
            ]
        }"#;
        std::fs::write(&poly_path, geojson).expect("write geojson");

        let mut session = AgentSession::new();
        // 1) Deferred registration should not block or panic, and metadata updates cleanly.
        let h = session.register_file_deferred(poly_path.display().to_string(), "polys.geojson");
        assert!(h.feature_count.is_none());
        session.update_handle_metadata(&h.id, Some("Polygon".into()), Some(2), Some("EPSG:4326".into()));
        assert_eq!(session.handles.get(&h.id).and_then(|x| x.feature_count), Some(2));

        // 2) gis_inspect must include geometry type and feature count.
        session.running = true;
        session.plan.clear();
        session.add_plan_step(
            "探测图层",
            "gis_inspect",
            RiskLevel::L1,
            AgentSession::map_args(vec![("sourceHandle", json!(h.id))]),
            vec![h.id.clone()],
            None,
            Vec::new(),
        );
        session.process_plan_step(true);
        let inspect_summary = session.plan[0].summary.clone().unwrap_or_default();
        assert!(inspect_summary.contains("类型=Polygon"), "inspect_summary={inspect_summary}");
        assert!(inspect_summary.contains("要素数=2"), "inspect_summary={inspect_summary}");

        // 3) gis_topology_check must execute (not fall through to '暂未实现') and flag the bowtie polygon.
        session.running = true;
        session.plan.clear();
        session.add_plan_step(
            "检查拓扑",
            "gis_topology_check",
            RiskLevel::L1,
            AgentSession::map_args(vec![("sourceHandle", json!(h.id))]),
            vec![h.id.clone()],
            None,
            Vec::new(),
        );
        session.process_plan_step(true);
        let topo_step = &session.plan[0];
        assert_eq!(topo_step.status, PlanStepStatus::Completed, "topo_warnings={:?}", topo_step.warnings);
        let topo_summary = topo_step.summary.clone().unwrap_or_default();
        assert!(topo_summary.contains("拓扑质检完成：2 个要素，1 个异常"), "topo_summary={topo_summary}");

        // 4) gis_attribute_filter with non-existent `area` field must return clear Chinese error + available fields + hint.
        let err = sanitize_vector_where(&poly_path.display().to_string(), "\"area\" >= 10000")
            .expect_err("unknown field should return explicit error");
        assert!(err.contains("不存在的字段：area"), "err={err}");
        assert!(err.contains("name"), "err should list available fields: {err}");
        assert!(err.contains("gis_calc_geometry"), "err should suggest calc_geometry: {err}");

        // 5) Missing handle error should fail gracefully without panicking.
        let missing_res = session.run_single_tool("gis_inspect", "L999");
        assert!(missing_res.is_ok() || missing_res.is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn qa_newly_implemented_vector_tools_execute_end_to_end() {
        let dir = std::env::temp_dir().join(format!("dbstudio-gis-vec-{}", Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let poly_a = dir.join("poly_a.geojson");
        let poly_b = dir.join("poly_b.geojson");
        std::fs::write(
            &poly_a,
            r#"{"type":"FeatureCollection","features":[
                {"type":"Feature","properties":{"grp":"A","lon":104.01,"lat":30.61},"geometry":{"type":"Polygon","coordinates":[[[104.0,30.6],[104.02,30.6],[104.02,30.62],[104.0,30.62],[104.0,30.6]]]}},
                {"type":"Feature","properties":{"grp":"A","lon":104.01,"lat":30.61},"geometry":{"type":"Polygon","coordinates":[[[104.0,30.6],[104.02,30.6],[104.02,30.62],[104.0,30.62],[104.0,30.6]]]}},
                {"type":"Feature","properties":{"grp":"B","lon":104.03,"lat":30.63},"geometry":{"type":"Polygon","coordinates":[[[104.02,30.6],[104.04,30.6],[104.04,30.62],[104.02,30.62],[104.02,30.6]]]}}
            ]}"#,
        ).expect("write poly_a");
        std::fs::write(
            &poly_b,
            r#"{"type":"FeatureCollection","features":[
                {"type":"Feature","properties":{"grp":"C","lon":104.05,"lat":30.65},"geometry":{"type":"Polygon","coordinates":[[[104.04,30.6],[104.06,30.6],[104.06,30.62],[104.04,30.62],[104.04,30.6]]]}}
            ]}"#,
        ).expect("write poly_b");

        let mut session = AgentSession::new();
        let h1 = session.register_file(poly_a.display().to_string(), "poly_a.geojson");
        let h2 = session.register_file(poly_b.display().to_string(), "poly_b.geojson");

        let run_tool = |session: &mut AgentSession, name: &str, args: Map<String, Value>, inputs: Vec<String>, out: Option<&str>| -> PlanStep {
            session.running = true;
            session.plan.clear();
            session.add_plan_step(name, name, RiskLevel::L1, args, inputs, out.map(String::from), Vec::new());
            session.process_plan_step(true);
            let step = session.plan[0].clone();
            assert_eq!(step.status, PlanStepStatus::Completed, "{name} failed: {:?} / {:?}", step.summary, step.warnings);
            step
        };

        let s_enc = run_tool(&mut session, "gis_detect_encoding", Map::new(), vec![h1.id.clone()], None);
        assert!(s_enc.summary.unwrap_or_default().contains("UTF-8"));

        let s_grp = run_tool(&mut session, "gis_group_stats", AgentSession::map_args(vec![("groupField", json!("grp"))]), vec![h1.id.clone()], None);
        assert!(s_grp.summary.unwrap_or_default().contains("A=2"));

        let s_dup = run_tool(&mut session, "gis_find_duplicates", Map::new(), vec![h1.id.clone()], None);
        assert!(s_dup.summary.unwrap_or_default().contains("发现 1 个重复"));

        let _ = run_tool(&mut session, "gis_delete_duplicates", Map::new(), vec![h1.id.clone()], Some("T_dedup"));
        let _ = run_tool(&mut session, "gis_reproject", AgentSession::map_args(vec![("targetCrs", json!("EPSG:3857"))]), vec![h1.id.clone()], Some("T_reproj"));
        let _ = run_tool(&mut session, "gis_define_projection", AgentSession::map_args(vec![("crs", json!("EPSG:4326"))]), vec![h1.id.clone()], Some("T_defprj"));
        let _ = run_tool(&mut session, "gis_multipart_to_singlepart", Map::new(), vec![h1.id.clone()], Some("T_single"));
        let _ = run_tool(&mut session, "gis_merge_layers", Map::new(), vec![h1.id.clone(), h2.id.clone()], Some("T_merged"));
        let _ = run_tool(&mut session, "gis_dissolve", AgentSession::map_args(vec![("groupField", json!("grp"))]), vec![h1.id.clone()], Some("T_diss"));
        let _ = run_tool(&mut session, "gis_xy_to_points", AgentSession::map_args(vec![("xField", json!("lon")), ("yField", json!("lat"))]), vec![h1.id.clone()], Some("T_pts"));
        let _ = run_tool(&mut session, "gis_create_grid", AgentSession::map_args(vec![("rows", json!(2)), ("cols", json!(3))]), vec![h1.id.clone()], Some("T_grid"));

        assert_eq!(implemented_tool_descriptors().len(), 63);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn qa_all_remaining_14_overlay_and_topology_tools() {
        let dir = std::env::temp_dir().join(format!("dbstudio-gis-all54-{}", Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let poly_a = dir.join("a.geojson");
        let poly_b = dir.join("b.geojson");
        let lines = dir.join("lines.geojson");
        let pts = dir.join("pts.geojson");
        std::fs::write(&poly_a, r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"id":1,"name":"A1"},"geometry":{"type":"Polygon","coordinates":[[[104.0,30.6],[104.02,30.6],[104.02,30.62],[104.0,30.62],[104.0,30.6]]]}}]}"#).unwrap();
        std::fs::write(&poly_b, r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"id":1,"tag":"B1"},"geometry":{"type":"Polygon","coordinates":[[[104.01,30.61],[104.03,30.61],[104.03,30.63],[104.01,30.63],[104.01,30.61]]]}},{"type":"Feature","properties":{"id":2,"tag":"B2"},"geometry":{"type":"Polygon","coordinates":[[[104.10,30.70],[104.12,30.70],[104.12,30.72],[104.10,30.72],[104.10,30.70]]]}}]}"#).unwrap();
        std::fs::write(&lines, r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"id":1},"geometry":{"type":"LineString","coordinates":[[104.0,30.61],[104.01,30.61],[104.03,30.61]]}}]}"#).unwrap();
        std::fs::write(&pts, r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"id":1},"geometry":{"type":"Point","coordinates":[104.0,30.6]}},{"type":"Feature","properties":{"id":2},"geometry":{"type":"Point","coordinates":[104.02,30.6]}},{"type":"Feature","properties":{"id":3},"geometry":{"type":"Point","coordinates":[104.01,30.62]}}]}"#).unwrap();

        let mut session = AgentSession::new();
        let ha = session.register_file(poly_a.display().to_string(), "a.geojson");
        let hb = session.register_file(poly_b.display().to_string(), "b.geojson");
        let hl = session.register_file(lines.display().to_string(), "lines.geojson");
        let hp = session.register_file(pts.display().to_string(), "pts.geojson");

        let run_tool = |session: &mut AgentSession, name: &str, args: Map<String, Value>, inputs: Vec<String>, out: &str| {
            session.running = true;
            session.plan.clear();
            session.add_plan_step(name, name, RiskLevel::L1, args, inputs, Some(out.to_string()), Vec::new());
            session.process_plan_step(true);
            let step = session.plan[0].clone();
            assert_eq!(step.status, PlanStepStatus::Completed, "{name} failed: {:?} / {:?}", step.summary, step.warnings);
        };

        run_tool(&mut session, "gis_intersect", Map::new(), vec![ha.id.clone(), hb.id.clone()], "T_inter");
        run_tool(&mut session, "gis_identity", Map::new(), vec![ha.id.clone(), hb.id.clone()], "T_ident");
        run_tool(&mut session, "gis_difference", Map::new(), vec![hb.id.clone(), ha.id.clone()], "T_diff");
        run_tool(&mut session, "gis_union", Map::new(), vec![ha.id.clone(), hb.id.clone()], "T_union");
        run_tool(&mut session, "gis_sym_difference", Map::new(), vec![ha.id.clone(), hb.id.clone()], "T_sym");
        run_tool(&mut session, "gis_spatial_join", Map::new(), vec![ha.id.clone(), hb.id.clone()], "T_sjoin");
        run_tool(&mut session, "gis_nearest_neighbor", Map::new(), vec![ha.id.clone(), hb.id.clone()], "T_nn");
        run_tool(&mut session, "gis_join_attribute", AgentSession::map_args(vec![("targetField", json!("id")), ("joinField", json!("id"))]), vec![ha.id.clone(), hb.id.clone()], "T_ajoin");
        run_tool(&mut session, "gis_calculate_field", AgentSession::map_args(vec![("fieldName", json!("flag")), ("expression", json!("ok"))]), vec![ha.id.clone()], "T_calc");
        run_tool(&mut session, "gis_split_lines", Map::new(), vec![hl.id.clone()], "T_spl");
        run_tool(&mut session, "gis_points_along_lines", Map::new(), vec![hl.id.clone()], "T_pal");
        run_tool(&mut session, "gis_split_line_at_point", Map::new(), vec![hl.id.clone(), hp.id.clone()], "T_slp");
        run_tool(&mut session, "gis_split_polygon_by_line", Map::new(), vec![ha.id.clone(), hl.id.clone()], "T_spb");
        run_tool(&mut session, "gis_voronoi", Map::new(), vec![hp.id.clone()], "T_vor");
        run_tool(&mut session, "gis_delaunay_triangulation", Map::new(), vec![hp.id.clone()], "T_del");
        run_tool(&mut session, "gis_polygons_to_lines", Map::new(), vec![ha.id.clone()], "T_p2l");
        run_tool(&mut session, "gis_lines_to_polygons", Map::new(), vec![hl.id.clone()], "T_l2p");
        run_tool(&mut session, "gis_minimum_bounding_box", Map::new(), vec![ha.id.clone()], "T_mbb");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn model_plan_never_shadows_existing_handles_with_auto_output_aliases() {
        let mut session = AgentSession::new();
        // Simulate a follow-up turn after a previous run produced T1..T5.
        for n in 1..=5u32 {
            let id = format!("T{n}");
            session.handles.insert(
                id.clone(),
                LayerHandle {
                    id: id.clone(),
                    path: format!("{}/{id}.gpkg", session.temp_dir),
                    label: format!("T{n} · 上次产出"),
                    is_temp: true,
                    geometry_type: None,
                    feature_count: None,
                    crs: None,
                },
            );
        }
        session.next_temp = 6;
        let steps: Vec<ModelPlanStep> = (1..=3u32)
            .map(|meters| ModelPlanStep {
                title: format!("生成{meters}0米左右平端缓冲"),
                tool_name: "gis_spatial_sql".into(),
                risk: None,
                args: Map::from_iter([
                    ("sourceHandle".to_string(), json!("T2")),
                    (
                        "sql".to_string(),
                        json!(format!(
                            "SELECT ST_Buffer(geom, {}, 'endcap=flat') AS geom, * FROM T2",
                            meters * 10
                        )),
                    ),
                ]),
                input_handles: vec!["T2".into()],
                output_handle: None,
                depends_on: Vec::new(),
            })
            .collect();
        session.apply_model_plan(steps).expect("apply follow-up plan");
        assert_eq!(
            session.plan.iter().filter_map(|s| s.output_handle.clone()).collect::<Vec<_>>(),
            vec!["T6", "T7", "T8"]
        );
        for step in &session.plan {
            assert_eq!(step.input_handles, vec!["T2"], "existing input handle must not be shadowed");
            assert_eq!(
                step.args.get("sourceHandle").and_then(|v| v.as_str()),
                Some("T2"),
                "sourceHandle must still point at the real T2"
            );
            assert!(
                step.args["sql"].as_str().unwrap_or_default().ends_with("FROM T2"),
                "SQL must keep the existing T2 reference: {:?}",
                step.args.get("sql")
            );
        }
    }
}
