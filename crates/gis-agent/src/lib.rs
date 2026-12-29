//! Host-agnostic, controlled GIS AI Agent runtime in pure Rust.
//!
//! Covers the controlled GIS tools from `@db-studio/gis-agent` and adds the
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

mod approval;
mod session;
mod execution;
mod planning;
mod registry;
mod templates;
pub mod host;
pub use registry::*;
pub use planning::PlanningRequest;
pub mod cartography;
pub mod harness;
pub mod react_loop;
pub mod tool_schemas;
pub mod micro_op;
pub mod spatial_sql;
pub mod whitebox;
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
    #[serde(default)]
    pub iteration: usize,
    #[serde(default)]
    pub thought: Option<String>,
    #[serde(default)]
    pub recovered: bool,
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
    /// Active closed-loop ReAct runtime state (reason -> act -> observe -> self-correct).
    #[serde(default)]
    pub react: react_loop::ReactState,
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
            iteration: 0,
            thought: None,
            recovered: false,
        });
    }

    fn map_args(pairs: Vec<(&str, Value)>) -> Map<String, Value> {
        let mut m = Map::new();
        for (k, v) in pairs { m.insert(k.to_string(), v); }
        m
    }

    /// Start a manual run using the registered risk and output policy.
    pub fn run_single_tool(&mut self, tool_name: &str, handle_id: &str) -> Result<(), String> {
        let desc = tool_descriptor(tool_name)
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
        self.run_id = Some(format!("run-{}", Uuid::new_v4().simple()));
        self.last_plan_note.clear();
        let out = if tool_produces_output(tool_name) {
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

    pub fn execute_core_tool(&mut self, tool_name: &str, handle_id: &str) -> Result<String, String> {
        // Backwards-compatible one-shot entry-point (used by catalog quick-run).
        let desc = tool_descriptor(tool_name)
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
        if batch.rows.len() != batch.geometries.len() {
            write_err = Some("几何与属性数量不一致，已停止写入".into());
            return false;
        }
        for (g, mut props) in batch.geometries.into_iter().zip(batch.rows) {
            let (l_km, a_km2) = geometry_totals(std::slice::from_ref(&g));
            total_len_km += l_km;
            total_area_km2 += a_km2;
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
            let feat = Value::Object(Map::from_iter([
                ("type".into(), Value::String("Feature".into())),
                ("properties".into(), Value::Object(props)),
                ("geometry".into(), g),
            ]));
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
        assert_eq!(tools.len(), 65);
        assert!(tools.iter().any(|t| t.name == "gis_inspect"));
        assert!(tools.iter().any(|t| t.name == "gis_convert" && t.risk == RiskLevel::L3));
        assert!(tools.iter().any(|t| t.name == "gis_raster_reclassify"));
        assert!(tools.iter().any(|t| t.name == "gis_spatial_sql"));
        assert!(tools.iter().any(|t| t.name == "gis_micro_op"));
        assert!(tools.iter().any(|t| t.name == "gis_map_export_highres" && t.risk == RiskLevel::L3));
        assert!(tools.iter().any(|t| t.name == "gis_whitebox_search" && t.risk == RiskLevel::L1));
        assert!(tools.iter().any(|t| t.name == "gis_whitebox_run" && t.risk == RiskLevel::L2));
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

        assert_eq!(implemented_tool_descriptors().len(), 65);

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

    #[test]
    fn rule_planner_difference_ring_does_not_misfire_buffer() {
        let mut session = AgentSession::new();
        session.handles.insert(
            "L1".into(),
            LayerHandle {
                id: "L1".into(),
                label: "中华人民共和国.geojson".into(),
                path: "china.geojson".into(),
                is_temp: false,
                geometry_type: Some("MultiPolygon".into()),
                feature_count: Some(1),
                crs: Some("EPSG:4326".into()),
            },
        );
        session.handles.insert(
            "T1".into(),
            LayerHandle {
                id: "T1".into(),
                label: "中华人民共和国.geojson · 100000m 缓冲（圆端头）".into(),
                path: "T1.gpkg".into(),
                is_temp: true,
                geometry_type: Some("Polygon".into()),
                feature_count: Some(1),
                crs: Some("EPSG:4326".into()),
            },
        );

        session
            .start_plan("将缓冲后的面减去原始的图层，得到环状，不是缓冲500米", "L1")
            .unwrap();
        assert_eq!(session.plan.len(), 1, "plan={:?}", session.plan);
        assert_eq!(session.plan[0].tool_name, "gis_difference");
        assert_eq!(
            session.plan[0].args.get("sourceHandle").and_then(|v| v.as_str()),
            Some("T1")
        );
        assert_eq!(
            session.plan[0].args.get("maskHandle").and_then(|v| v.as_str()),
            Some("L1")
        );

        session
            .start_plan("将缓冲后的面减去原始的面得到一个环状", "L1")
            .unwrap();
        assert_eq!(session.plan.len(), 1);
        assert_eq!(session.plan[0].tool_name, "gis_difference");

        session
            .start_plan("将多面拆分成多个独立的面", "L1")
            .unwrap();
        assert_eq!(session.plan.len(), 1);
        assert_eq!(session.plan[0].tool_name, "gis_multipart_to_singlepart");

        session
            .start_plan("将多面拆分成多个独立的面，然后去除面积小于10平方公里的", "L1")
            .unwrap();
        assert_eq!(session.plan.len(), 2, "plan={:?}", session.plan);
        assert_eq!(session.plan[0].tool_name, "gis_multipart_to_singlepart");
        assert_eq!(session.plan[1].tool_name, "gis_spatial_sql");
        assert!(
            session.plan[1]
                .args
                .get("sql")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .contains("10000000"),
            "sql={:?}",
            session.plan[1].args.get("sql")
        );

        session.start_plan("计算 T1 和 L1 的对称差", "L1").unwrap();
        assert_eq!(session.plan[0].tool_name, "gis_sym_difference");

        session.start_plan("计算 T1 和 L1 的交集", "L1").unwrap();
        assert_eq!(session.plan[0].tool_name, "gis_intersect");

        session.start_plan("融合 L1 要素", "L1").unwrap();
        assert_eq!(session.plan[0].tool_name, "gis_dissolve");
    }

    #[test]
    fn real_geometry_difference_sym_diff_and_union_produce_rings_and_cuts() {
        if gis_core::gdal_ffi::gdal(None).is_err() {
            // Skip only if GDAL DLL is absent in this environment.
            return;
        }
        let mut session = AgentSession::new();
        let dir = PathBuf::from(&session.temp_dir);
        let outer_path = dir.join("outer.geojson");
        let inner_path = dir.join("inner.geojson");
        let shifted_path = dir.join("shifted.geojson");

        // Outer: [0,0]..[4,4], Inner: [1,1]..[3,3], Shifted: [2,0]..[6,4]
        std::fs::write(
            &outer_path,
            r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"id":1},"geometry":{"type":"Polygon","coordinates":[[[0,0],[4,0],[4,4],[0,4],[0,0]]]}}]}"#,
        )
        .unwrap();
        std::fs::write(
            &inner_path,
            r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"id":2},"geometry":{"type":"Polygon","coordinates":[[[1,1],[3,1],[3,3],[1,3],[1,1]]]}}]}"#,
        )
        .unwrap();
        std::fs::write(
            &shifted_path,
            r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"id":3},"geometry":{"type":"Polygon","coordinates":[[[2,0],[6,0],[6,4],[2,4],[2,0]]]}}]}"#,
        )
        .unwrap();

        let h_outer = session.register_file(outer_path.display().to_string(), "outer.geojson");
        let h_inner = session.register_file(inner_path.display().to_string(), "inner.geojson");
        let h_shift = session.register_file(shifted_path.display().to_string(), "shifted.geojson");

        // 1) Difference: outer - inner MUST produce a ring polygon (1 outer ring + 1 inner hole = 2 rings!)
        let step_diff = PlanStep {
            step_id: "s-diff".into(),
            title: "ring".into(),
            tool_name: "gis_difference".into(),
            risk: RiskLevel::L2,
            status: PlanStepStatus::Pending,
            args: AgentSession::map_args(vec![
                ("sourceHandle", json!(h_outer.id)),
                ("maskHandle", json!(h_inner.id)),
            ]),
            input_handles: vec![h_outer.id.clone(), h_inner.id.clone()],
            output_handle: Some("T_ring".into()),
            depends_on: Vec::new(),
            duration_ms: None,
            summary: None,
            warnings: Vec::new(),
            percent: None,
            iteration: 0,
            thought: None,
            recovered: false,
        };
        let (summary, warnings) = vector_tools::run_difference(&mut session, &step_diff).expect("run_difference");
        assert!(warnings.is_empty(), "should not fall back: {warnings:?}");
        assert!(summary.contains("产出 1 要素"), "summary={summary}");
        let ring_handle = session.handles.get("T_ring").expect("T_ring handle");
        let ring_json: Value = serde_json::from_str(&std::fs::read_to_string(&ring_handle.path).unwrap()).unwrap();
        let rings = ring_json["features"][0]["geometry"]["coordinates"].as_array().unwrap();
        assert_eq!(rings.len(), 2, "outer minus inner MUST have 2 rings (outer + hole), got: {ring_json}");

        // 2) Sym difference: outer ⊕ shifted MUST produce 2 cut pieces (not 0!)
        let step_sym = PlanStep {
            step_id: "s-sym".into(),
            title: "sym".into(),
            tool_name: "gis_sym_difference".into(),
            risk: RiskLevel::L2,
            status: PlanStepStatus::Pending,
            args: AgentSession::map_args(vec![
                ("leftHandle", json!(h_outer.id)),
                ("rightHandle", json!(h_shift.id)),
            ]),
            input_handles: vec![h_outer.id.clone(), h_shift.id.clone()],
            output_handle: Some("T_sym".into()),
            depends_on: Vec::new(),
            duration_ms: None,
            summary: None,
            warnings: Vec::new(),
            percent: None,
            iteration: 0,
            thought: None,
            recovered: false,
        };
        let (_, sym_warnings) = vector_tools::run_sym_difference(&mut session, &step_sym).expect("run_sym_difference");
        assert!(sym_warnings.is_empty(), "sym_diff should use GEOS: {sym_warnings:?}");
        let sym_handle = session.handles.get("T_sym").expect("T_sym handle");
        let sym_json: Value = serde_json::from_str(&std::fs::read_to_string(&sym_handle.path).unwrap()).unwrap();
        assert_eq!(sym_json["features"].as_array().unwrap().len(), 2, "sym_diff should produce 2 non-overlapping pieces");

        // 3) Union: outer ∪ shifted MUST produce 3 non-overlapping geometric regions (A∩B, A\B, B\A)
        let step_union = PlanStep {
            step_id: "s-union".into(),
            title: "union".into(),
            tool_name: "gis_union".into(),
            risk: RiskLevel::L2,
            status: PlanStepStatus::Pending,
            args: AgentSession::map_args(vec![
                ("leftHandle", json!(h_outer.id)),
                ("rightHandle", json!(h_shift.id)),
            ]),
            input_handles: vec![h_outer.id.clone(), h_shift.id.clone()],
            output_handle: Some("T_union".into()),
            depends_on: Vec::new(),
            duration_ms: None,
            summary: None,
            warnings: Vec::new(),
            percent: None,
            iteration: 0,
            thought: None,
            recovered: false,
        };
        let (_, union_warnings) = vector_tools::run_union(&mut session, &step_union).expect("run_union");
        assert!(union_warnings.is_empty(), "union should use GEOS: {union_warnings:?}");
        let union_handle = session.handles.get("T_union").expect("T_union handle");
        let union_json: Value = serde_json::from_str(&std::fs::read_to_string(&union_handle.path).unwrap()).unwrap();
        assert_eq!(union_json["features"].as_array().unwrap().len(), 3, "union should produce 3 regions (overlap + 2 remainders)");
    }

    #[test]
    fn real_dujiangyan_tab_area_filter_500_sqm() {
        let tab_path = std::path::Path::new(r"F:\tmp\都江堰\t_gis_building_dujiangyan.tab");
        if !tab_path.exists() || gis_core::gdal_ffi::gdal(None).is_err() {
            return;
        }
        let mut session = AgentSession::new();
        let h = session.register_file(tab_path.display().to_string(), "t_gis_building_dujiangyan.tab");
        assert_eq!(h.feature_count, Some(40479));
        session
            .start_plan("只保留面积大于500平的楼宇，得到一个新图层", &h.id)
            .unwrap();
        assert_eq!(session.plan.len(), 1, "plan={:?}", session.plan);
        assert_eq!(session.plan[0].tool_name, "gis_spatial_sql");
        let step = session.plan[0].clone();
        let (summary, warnings) =
            vector_tools::run_spatial_sql(&mut session, &step, Some(&h)).expect("run_spatial_sql on TAB");
        eprintln!("DUJIANGYAN RESULT: {summary} | warnings={warnings:?}");
        let out_id = step.output_handle.unwrap();
        let out_h = session.handles.get(&out_id).expect("temp output layer");
        let kept = out_h.feature_count.unwrap_or(0);
        assert!(kept > 0 && kept < 40479, "expected subset of buildings > 500m², got kept={kept}");
    }

    #[test]
    fn real_dujiangyan_road_tab_split_1km_and_flat_buffers() {
        let tab_path = std::path::Path::new(r"F:\tmp\都江堰\t_gis_road_dujiangyan.tab");
        if !tab_path.exists() || gis_core::gdal_ffi::gdal(None).is_err() {
            return;
        }
        let mut session = AgentSession::new();
        let h = session.register_file(tab_path.display().to_string(), "t_gis_road_dujiangyan.tab");
        eprintln!("REGISTERED ROAD: id={} crs={:?} count={:?} geom={:?}", h.id, h.crs, h.feature_count, h.geometry_type);
        let steps = parse_model_plan_json(&format!(
            r#"{{"steps":[
                {{"title":"按1公里分段","toolName":"gis_split_lines","args":{{"sourceHandle":"{}","segmentLengthMeters":1000}},"outputHandle":"T1"}},
                {{"title":"平端头10米缓冲","toolName":"gis_buffer","args":{{"sourceHandle":"T1","distanceMeters":10,"endCapStyle":"flat"}},"outputHandle":"T2"}}
            ]}}"#,
            h.id
        ))
        .unwrap();
        session.begin_run("道路按1公里分段并平端头10米缓冲").unwrap();
        session.apply_model_plan(steps).unwrap();
        session.process_plan(true);
        eprintln!("ROAD LOGS: {:#?}", session.logs);
        eprintln!("ROAD PLAN: {:#?}", session.plan);
        assert_eq!(session.plan[0].status, PlanStepStatus::Completed, "split step failed: {:?}", session.plan[0]);
        assert_eq!(session.plan[1].status, PlanStepStatus::Completed, "buffer step failed: {:?}", session.plan[1]);
        assert!(
            session.plan[1].warnings.is_empty(),
            "gis_buffer should use exact UTM metric reprojection with zero fallback warnings, got: {:?}",
            session.plan[1].warnings
        );
    }

    #[test]
    fn model_plan_normalizes_variant_depends_on_and_executes_both_steps() {
        let mut session = AgentSession::new();
        let dir = PathBuf::from(&session.temp_dir);
        let poly_path = dir.join("buildings.geojson");
        // Two buildings in Dujiangyan area (~103.56, 30.95): one ~100m², one ~2500m²
        std::fs::write(
            &poly_path,
            r#"{"type":"FeatureCollection","features":[
                {"type":"Feature","properties":{"name":"small"},"geometry":{"type":"Polygon","coordinates":[[[103.5600,30.9500],[103.5601,30.9500],[103.5601,30.9501],[103.5600,30.9501],[103.5600,30.9500]]]}},
                {"type":"Feature","properties":{"name":"large"},"geometry":{"type":"Polygon","coordinates":[[[103.5610,30.9500],[103.5616,30.9500],[103.5616,30.9505],[103.5610,30.9505],[103.5610,30.9500]]]}}
            ]}"#,
        )
        .unwrap();
        let h = session.register_file(poly_path.display().to_string(), "buildings.geojson");
        // Simulate LLM emitting non-canonical dependsOn ("step_1") like qwen3.6-flash did
        let steps = parse_model_plan_json(&format!(
            r#"{{"steps":[
                {{"title":"计算面积","toolName":"gis_calc_geometry","args":{{"sourceHandle":"{}"}},"outputHandle":"T1"}},
                {{"title":"过滤面积大于500","toolName":"gis_attribute_filter","args":{{"sourceHandle":"T1","where":"area_m2 > 500"}},"dependsOn":["step_1"],"outputHandle":"T2"}}
            ]}}"#,
            h.id
        ))
        .unwrap();
        session.begin_run("只保留面积大于500平的楼宇").unwrap();
        session.apply_model_plan(steps).unwrap();
        assert_eq!(session.plan[1].depends_on, vec!["step-1"]);
        session.process_plan(true);
        assert_eq!(session.plan[0].status, PlanStepStatus::Completed, "step 1: {:?}", session.plan[0]);
        assert_eq!(session.plan[1].status, PlanStepStatus::Completed, "step 2: {:?}", session.plan[1]);
        // Auto-CRS log must appear instead of scary CRS_METRIC_ON_4326 guard warning
        assert!(
            session.logs.iter().any(|l| l.contains("[AUTO-CRS]")),
            "expected [AUTO-CRS] log, got {:?}",
            session.logs
        );
        assert!(
            !session.logs.iter().any(|l| l.contains("[CRS_METRIC_ON_4326]")),
            "must not emit alarming CRS_METRIC_ON_4326 guard warning, got {:?}",
            session.logs
        );
        if gis_core::gdal_ffi::gdal(None).is_ok() {
            let t2 = session.handles.get("T2").expect("T2 filtered output");
            assert_eq!(t2.feature_count, Some(1), "only the >500m² building should remain");
        }
    }
}
