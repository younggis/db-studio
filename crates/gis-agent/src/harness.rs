//! Spatial Harness core protocol, perception, guardrails, verifier,
//! multi-turn 3-layer memory, failure-frame continuation, and clean lineage
//! extraction.
//!
//! Aligned 1-to-1 with `packages/gis-agent/src/harness.ts` per
//! `docs/spatial-harness-architecture-and-spec.md`.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::{short_crs_label, LayerHandle, RiskLevel};

/// Execution tier in the 3-tier execution ladder + cartography engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ExecutionTier {
    #[serde(rename = "T1_NATIVE")]
    T1Native,
    #[serde(rename = "T2_SPATIAL_SQL")]
    T2SpatialSql,
    #[serde(rename = "T3_MICRO_OP")]
    T3MicroOp,
    #[serde(rename = "MAP_EXPORT")]
    MapExport,
}

impl ExecutionTier {
    pub fn as_str(self) -> &'static str {
        match self {
            ExecutionTier::T1Native => "T1_NATIVE",
            ExecutionTier::T2SpatialSql => "T2_SPATIAL_SQL",
            ExecutionTier::T3MicroOp => "T3_MICRO_OP",
            ExecutionTier::MapExport => "MAP_EXPORT",
        }
    }
}

/// Maps a tool name to its execution tier (mirrors the TypeScript `executionTierForTool`).
pub fn execution_tier_for_tool(tool_name: &str) -> ExecutionTier {
    match tool_name {
        "gis_spatial_sql" => ExecutionTier::T2SpatialSql,
        "gis_micro_op" => ExecutionTier::T3MicroOp,
        "gis_map_auto_style" | "gis_map_render_preview" | "gis_map_export_highres" => {
            ExecutionTier::MapExport
        }
        _ => ExecutionTier::T1Native,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ManifestCrs {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub epsg: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    pub unit: String, // "degree" | "meter" | "unknown"
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ManifestEncoding {
    pub detected: String,
    pub suspicious: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ManifestField {
    pub name: String,
    pub data_type: String,
    #[serde(default)]
    pub null_rate: f64,
}

/// Compact spatial fingerprint for a mounted or intermediate dataset handle.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SpatialManifest {
    pub handle_id: String,
    pub display_name: String,
    pub source_kind: String, // "vector_file" | "raster_file" | "postgis_table" | "temp_layer"
    pub crs: ManifestCrs,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bbox: Option<[f64; 4]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub geometry_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub feature_count: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub invalid_geometry_count: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub null_geometry_count: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub encoding: Option<ManifestEncoding>,
    #[serde(default)]
    pub fields: Vec<ManifestField>,
    #[serde(default)]
    pub cross_layer_warnings: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GuardrailAction {
    Allow,
    Warn,
    RequireApproval,
    BlockWithHint,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct GuardrailDecision {
    pub action: GuardrailAction,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub approval_level: Option<RiskLevel>,
    pub rule_code: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suggested_fix: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VerifierStatus {
    Pass,
    Warn,
    Fail,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct VerifierCheck {
    pub name: String,
    pub status: VerifierStatus,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct VerifierReport {
    pub passed: bool,
    pub checks: Vec<VerifierCheck>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preview_image_path: Option<String>,
}

/// Captured failure snapshot enabling `Paused-on-Error` continuation without
/// losing prior intermediate handles.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FailureFrame {
    pub failed_step_id: String,
    pub step_title: String,
    pub tier: ExecutionTier,
    pub tool_name: String,
    pub input_handles: Vec<String>,
    #[serde(default)]
    pub params: Map<String, Value>,
    pub error_code: String,
    pub error_message: String,
    pub preserved_handles: Vec<String>,
    #[serde(default)]
    pub remaining_step_ids: Vec<String>,
    #[serde(default)]
    pub auto_repair_attempts: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TurnMemoryEntry {
    pub turn_id: String,
    pub user_prompt: String,
    pub summary: String,
    #[serde(default)]
    pub created_handles: Vec<String>,
    pub status: String, // "completed" | "paused_on_error" | "aborted"
    pub timestamp: String,
}

/// Directed lineage record linking an output handle to the exact step and
/// parent handles that produced it (used for GP template compilation pruning).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct HandleLineage {
    pub handle_id: String,
    pub step_id: String,
    pub step_title: String,
    pub tool_name: String,
    pub tier: ExecutionTier,
    #[serde(default)]
    pub parent_handles: Vec<String>,
    #[serde(default)]
    pub params: Map<String, Value>,
    pub succeeded: bool,
}

/// Unified streaming event contract aligned with TypeScript `HarnessEvent`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HarnessEvent {
    ManifestReady {
        manifest: SpatialManifest,
    },
    StepStarted {
        #[serde(rename = "stepId")]
        step_id: String,
        tier: ExecutionTier,
        title: String,
        #[serde(rename = "inputHandles")]
        input_handles: Vec<String>,
    },
    GuardrailTriggered {
        #[serde(rename = "stepId")]
        step_id: String,
        decision: GuardrailDecision,
    },
    StepVerified {
        #[serde(rename = "stepId")]
        step_id: String,
        #[serde(rename = "outputHandle", skip_serializing_if = "Option::is_none")]
        output_handle: Option<String>,
        report: VerifierReport,
    },
    PausedOnError {
        frame: FailureFrame,
    },
    MapPreviewReady {
        #[serde(rename = "stepId")]
        step_id: String,
        #[serde(rename = "imagePath")]
        image_path: String,
        #[serde(rename = "specSummary", skip_serializing_if = "Option::is_none")]
        spec_summary: Option<String>,
    },
    TurnCompleted {
        #[serde(rename = "turnId")]
        turn_id: String,
        summary: String,
        #[serde(rename = "activeHandles")]
        active_handles: Vec<String>,
    },
}

/// Session-scoped 3-layer Spatial Harness memory & event log.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpatialHarnessState {
    #[serde(default)]
    pub manifests: BTreeMap<String, SpatialManifest>,
    #[serde(default)]
    pub turn_memory: Vec<TurnMemoryEntry>,
    #[serde(default)]
    pub handle_lineage: BTreeMap<String, HandleLineage>,
    #[serde(default)]
    pub failure_frame: Option<FailureFrame>,
    #[serde(default)]
    pub events: Vec<HarnessEvent>,
}

const MAX_TURN_MEMORY: usize = 12;
const MAX_HARNESS_EVENTS: usize = 500;

impl SpatialHarnessState {
    pub fn push_event(&mut self, event: HarnessEvent) {
        self.events.push(event);
        if self.events.len() > MAX_HARNESS_EVENTS {
            let drain = self.events.len() - MAX_HARNESS_EVENTS;
            self.events.drain(0..drain);
        }
    }

    pub fn upsert_manifest(&mut self, manifest: SpatialManifest) {
        self.manifests.insert(manifest.handle_id.clone(), manifest.clone());
        self.refresh_cross_layer_warnings();
        if let Some(updated) = self.manifests.get(&manifest.handle_id).cloned() {
            self.push_event(HarnessEvent::ManifestReady { manifest: updated });
        }
    }

    pub fn refresh_cross_layer_warnings(&mut self) {
        let list: Vec<SpatialManifest> = self.manifests.values().cloned().collect();
        let warnings_by_handle = compute_cross_layer_warnings_map(&list);
        for (handle_id, manifest) in self.manifests.iter_mut() {
            manifest.cross_layer_warnings = warnings_by_handle
                .get(handle_id)
                .cloned()
                .unwrap_or_default();
        }
    }

    pub fn register_lineage(&mut self, lineage: HandleLineage) {
        self.handle_lineage.insert(lineage.handle_id.clone(), lineage);
    }

    pub fn record_step_failure(&mut self, frame: FailureFrame) {
        self.failure_frame = Some(frame.clone());
        self.push_event(HarnessEvent::PausedOnError { frame });
    }

    pub fn clear_failure_frame(&mut self) {
        self.failure_frame = None;
    }

    pub fn record_turn(
        &mut self,
        turn_id: impl Into<String>,
        user_prompt: impl Into<String>,
        summary: impl Into<String>,
        created_handles: Vec<String>,
        status: impl Into<String>,
        timestamp: impl Into<String>,
    ) {
        let turn_id = turn_id.into();
        let summary = summary.into();
        let status = status.into();
        if status == "completed" {
            self.failure_frame = None;
        }
        self.turn_memory.push(TurnMemoryEntry {
            turn_id: turn_id.clone(),
            user_prompt: user_prompt.into(),
            summary: summary.clone(),
            created_handles,
            status: status.clone(),
            timestamp: timestamp.into(),
        });
        if self.turn_memory.len() > MAX_TURN_MEMORY {
            let drain = self.turn_memory.len() - MAX_TURN_MEMORY;
            self.turn_memory.drain(0..drain);
        }
        if status == "completed" {
            let active_handles = self.manifests.keys().cloned().collect();
            self.push_event(HarnessEvent::TurnCompleted {
                turn_id,
                summary,
                active_handles,
            });
        }
    }

    /// Backtracks `handle_lineage` from `target_handle` in topological order,
    /// pruning failed or abandoned trial branches for clean GP compilation.
    pub fn extract_clean_lineage_steps(&self, target_handle: &str) -> Vec<HandleLineage> {
        let mut visited = BTreeSet::new();
        let mut ordered = Vec::new();
        self.visit_lineage(target_handle, &mut visited, &mut ordered);
        ordered
    }

    fn visit_lineage(
        &self,
        handle_id: &str,
        visited: &mut BTreeSet<String>,
        ordered: &mut Vec<HandleLineage>,
    ) {
        if !visited.insert(handle_id.to_string()) {
            return;
        }
        if let Some(node) = self.handle_lineage.get(handle_id) {
            if !node.succeeded {
                return;
            }
            for parent in &node.parent_handles {
                self.visit_lineage(parent, visited, ordered);
            }
            ordered.push(node.clone());
        }
    }

    /// Formats the 3-layer Spatial Harness context (Turn Memory + Spatial
    /// Manifests + active FailureFrame) for injection into the LLM system prompt.
    pub fn build_prompt_context(&self) -> String {
        let mut lines: Vec<String> = Vec::new();
        if !self.manifests.is_empty() {
            lines.push("【Spatial Manifest 空间指纹】".into());
            let mut global_warnings = BTreeSet::new();
            for m in self.manifests.values() {
                let crs = m
                    .crs
                    .code
                    .as_deref()
                    .unwrap_or("UNKNOWN_CRS");
                let geom = m.geometry_type.as_deref().unwrap_or("Unknown");
                let count = m
                    .feature_count
                    .map(|c| format!("{c} 要素"))
                    .unwrap_or_else(|| "未知要素数".into());
                let bbox_str = m
                    .bbox
                    .map(|b| format!("BBox=[{:.4},{:.4},{:.4},{:.4}]", b[0], b[1], b[2], b[3]))
                    .unwrap_or_else(|| "BBox=未知".into());
                lines.push(format!(
                    "- {} ({}, {}): {}, {}, CRS={} ({}), {}",
                    m.handle_id, m.display_name, m.source_kind, geom, count, crs, m.crs.unit, bbox_str
                ));
                for w in &m.cross_layer_warnings {
                    global_warnings.insert(w.clone());
                }
            }
            if !global_warnings.is_empty() {
                lines.push("【跨图层空间冲突预警】".into());
                for w in global_warnings {
                    lines.push(format!("- WARNING: {w}"));
                }
            }
        }
        if !self.turn_memory.is_empty() {
            lines.push("【多轮会话记忆（近期轮次摘要）】".into());
            for entry in self.turn_memory.iter().rev().take(6).rev() {
                let outputs = if entry.created_handles.is_empty() {
                    "无新句柄".into()
                } else {
                    entry.created_handles.join(", ")
                };
                lines.push(format!(
                    "- [{}] 用户: \"{}\" -> {} (状态: {}, 产出: {})",
                    entry.turn_id,
                    truncate_chars(&entry.user_prompt, 80),
                    truncate_chars(&entry.summary, 120),
                    entry.status,
                    outputs
                ));
            }
        }
        if let Some(frame) = &self.failure_frame {
            lines.push("【Paused-on-Error 失败现场快照（请优先从断点续跑，不要重复已成功步骤）】".into());
            lines.push(format!(
                "- 失败步骤: {} ({}, 层级={})",
                frame.step_title,
                frame.tool_name,
                frame.tier.as_str()
            ));
            lines.push(format!(
                "- 错误信息 [{}]: {}",
                frame.error_code, frame.error_message
            ));
            lines.push(format!(
                "- 已保留的前序中间句柄（可直接复用）: {}",
                if frame.preserved_handles.is_empty() {
                    "无".into()
                } else {
                    frame.preserved_handles.join(", ")
                }
            ));
        }
        lines.join("\n")
    }
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for (idx, ch) in text.chars().enumerate() {
        if idx >= max_chars {
            out.push('…');
            break;
        }
        out.push(ch);
    }
    out
}

pub fn parse_epsg(crs: Option<&str>) -> Option<u32> {
    let raw = crs?.trim().to_ascii_uppercase();
    if let Some(rest) = raw.strip_prefix("EPSG:") {
        return rest.trim().parse::<u32>().ok();
    }
    if raw.contains("4326") {
        return Some(4326);
    }
    if raw.contains("3857") {
        return Some(3857);
    }
    None
}

pub fn infer_crs_unit(crs: Option<&str>) -> String {
    let Some(raw) = crs else {
        return "unknown".into();
    };
    let upper = raw.trim().to_ascii_uppercase();
    if upper.is_empty() {
        return "unknown".into();
    }
    if let Some(epsg) = parse_epsg(Some(&upper)) {
        // Common geographic CRS codes (WGS84, CGCS2000 geographic, NAD83, etc.)
        if matches!(epsg, 4326 | 4490 | 4269 | 4258 | 4610) {
            return "degree".into();
        }
        // Common projected CRS codes (Web Mercator, UTM zones, CGCS2000 Gauss-Kruger)
        if epsg == 3857 || (32601..=32760).contains(&epsg) || (4502..=4554).contains(&epsg) {
            return "meter".into();
        }
    }
    if upper.contains("DEGREE") || upper.contains("GEOGCS") || upper.contains("WGS 84") {
        return "degree".into();
    }
    if upper.contains("METRE") || upper.contains("METER") || upper.contains("PROJCS") || upper.contains("UTM") {
        return "meter".into();
    }
    "unknown".into()
}

pub fn build_spatial_manifest(
    handle: &LayerHandle,
    bbox: Option<[f64; 4]>,
    fields: Vec<ManifestField>,
) -> SpatialManifest {
    let code = handle
        .crs
        .as_deref()
        .map(short_crs_label)
        .filter(|s| !s.is_empty());
    let epsg = parse_epsg(handle.crs.as_deref());
    let unit = infer_crs_unit(handle.crs.as_deref());
    let source_kind = if handle.is_temp {
        "temp_layer".to_string()
    } else if handle.path.to_ascii_lowercase().ends_with(".tif")
        || handle.path.to_ascii_lowercase().ends_with(".tiff")
        || handle.path.to_ascii_lowercase().ends_with(".img")
    {
        "raster_file".to_string()
    } else {
        "vector_file".to_string()
    };
    SpatialManifest {
        handle_id: handle.id.clone(),
        display_name: handle.label.clone(),
        source_kind,
        crs: ManifestCrs { epsg, code, unit },
        bbox,
        geometry_type: handle.geometry_type.clone(),
        feature_count: handle.feature_count,
        invalid_geometry_count: None,
        null_geometry_count: None,
        encoding: None,
        fields,
        cross_layer_warnings: Vec::new(),
    }
}

pub fn bboxes_overlap(a: [f64; 4], b: [f64; 4]) -> bool {
    a[0] <= b[2] && a[2] >= b[0] && a[1] <= b[3] && a[3] >= b[1]
}

pub fn compute_cross_layer_warnings_map(
    manifests: &[SpatialManifest],
) -> BTreeMap<String, Vec<String>> {
    let mut map: BTreeMap<String, Vec<String>> = BTreeMap::new();
    // Only compare original input layers (e.g. L1, L2...); derived temp layers (T1, T2...)
    // are intentionally reprojected intermediates and are already checked per-step when used.
    let inputs: Vec<&SpatialManifest> = manifests
        .iter()
        .filter(|m| !m.handle_id.starts_with('T'))
        .collect();

    // Group input layers by CRS to emit a single deduplicated summary instead of N*M pairs.
    let mut by_crs: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for m in &inputs {
        let crs = m.crs.code.as_deref().unwrap_or("").trim();
        if !crs.is_empty() {
            by_crs.entry(crs).or_default().push(m.handle_id.as_str());
        }
    }
    if by_crs.len() > 1 {
        let groups: Vec<String> = by_crs
            .iter()
            .map(|(crs, ids)| format!("{} ({})", ids.join("、"), crs))
            .collect();
        let msg = format!(
            "输入图层坐标系不一致：{}，叠加分析前需先重投影对齐",
            groups.join(" 与 ")
        );
        for ids in by_crs.values() {
            for id in ids {
                map.entry((*id).to_string()).or_default().push(msg.clone());
            }
        }
    }

    for i in 0..inputs.len() {
        for j in (i + 1)..inputs.len() {
            let a = inputs[i];
            let b = inputs[j];
            let crs_a = a.crs.code.as_deref().unwrap_or("").trim();
            let crs_b = b.crs.code.as_deref().unwrap_or("").trim();
            if !crs_a.is_empty() && !crs_b.is_empty() && crs_a != crs_b {
                continue;
            }
            if let (Some(ba), Some(bb)) = (a.bbox, b.bbox) {
                if !bboxes_overlap(ba, bb) {
                    let msg = format!(
                        "{} 与 {} 空间范围（BBox）不相交，直接裁剪/求交将返回空结果",
                        a.handle_id, b.handle_id
                    );
                    map.entry(a.handle_id.clone()).or_default().push(msg.clone());
                    map.entry(b.handle_id.clone()).or_default().push(msg);
                }
            }
        }
    }
    map
}

const METRIC_TOOLS: &[&str] = &[
    "gis_buffer",
    "gis_calc_geometry",
    "gis_split_lines",
    "gis_points_along_lines",
    "gis_create_grid",
    "gis_nearest_neighbor",
    "gis_simplify",
];

const OVERLAY_TOOLS: &[&str] = &[
    "gis_clip",
    "gis_intersect",
    "gis_difference",
    "gis_spatial_join",
    "gis_spatial_filter",
    "gis_identity",
];

/// Pre-flight deterministic spatial physics guardrails.
pub fn evaluate_preflight_guardrails(
    tool_name: &str,
    input_manifests: &[&SpatialManifest],
) -> Vec<GuardrailDecision> {
    let mut decisions = Vec::new();

    if METRIC_TOOLS.contains(&tool_name) {
        for m in input_manifests {
            if m.crs.unit == "degree" {
                let crs_label = m.crs.code.as_deref().unwrap_or("EPSG:4326");
                decisions.push(GuardrailDecision {
                    action: GuardrailAction::BlockWithHint,
                    approval_level: None,
                    rule_code: "CRS_METRIC_ON_4326".into(),
                    message: format!(
                        "工具 `{}` 需要米制投影坐标系，但输入图层 {} 当前为地理坐标系 {}（单位：度），直接执行将导致严重空间尺度错误。",
                        tool_name, m.handle_id, crs_label
                    ),
                    suggested_fix: Some(format!(
                        "先对 {} 执行 gis_reproject 转换至当地投影坐标系（如 CGCS2000 3度带或 UTM），再执行 {}。",
                        m.handle_id, tool_name
                    )),
                });
            }
        }
    }

    if OVERLAY_TOOLS.contains(&tool_name) && input_manifests.len() >= 2 {
        let a = input_manifests[0];
        let b = input_manifests[1];
        let crs_a = a.crs.code.as_deref().unwrap_or("");
        let crs_b = b.crs.code.as_deref().unwrap_or("");
        if !crs_a.is_empty() && !crs_b.is_empty() && crs_a != crs_b {
            decisions.push(GuardrailDecision {
                action: GuardrailAction::BlockWithHint,
                approval_level: None,
                rule_code: "SRID_MISMATCH".into(),
                message: format!(
                    "叠加工具 `{}` 的两个输入图层坐标系不一致：{}={}，{}={}。",
                    tool_name, a.handle_id, crs_a, b.handle_id, crs_b
                ),
                suggested_fix: Some(format!(
                    "先使用 gis_reproject 将 {} 统一转换至 {}。",
                    b.handle_id, crs_a
                )),
            });
        } else if let (Some(ba), Some(bb)) = (a.bbox, b.bbox) {
            if !bboxes_overlap(ba, bb) {
                decisions.push(GuardrailDecision {
                    action: GuardrailAction::BlockWithHint,
                    approval_level: None,
                    rule_code: "BBOX_DISJOINT".into(),
                    message: format!(
                        "输入图层 {} 与 {} 的空间范围（BBox）完全不相交，执行 `{}` 必然产生空结果。",
                        a.handle_id, b.handle_id, tool_name
                    ),
                    suggested_fix: Some(
                        "请检查是否选错图层，或存在 WGS84/GCJ02/投影坐标定义错误（可使用 gis_define_projection 或 gis_reproject 修复）。".into(),
                    ),
                });
            }
        }
    }

    decisions
}

/// Post-flight deterministic spatial verifier.
pub fn verify_postflight_step(
    tool_name: &str,
    input_feature_count: Option<usize>,
    output_manifest: &SpatialManifest,
) -> VerifierReport {
    let mut checks = Vec::new();
    let mut passed = true;

    // 1. Feature count anomaly check (vector outputs only; rasters have no
    // feature count and may report 0 as a placeholder).
    let is_raster_output = output_manifest.source_kind == "raster_file"
        || output_manifest
            .geometry_type
            .as_deref()
            .is_some_and(|kind| kind.eq_ignore_ascii_case("raster"));
    if let Some(out_count) = output_manifest.feature_count.filter(|_| !is_raster_output) {
        if out_count == 0 {
            passed = false;
            checks.push(VerifierCheck {
                name: "feature_count".into(),
                status: VerifierStatus::Fail,
                detail: format!("`{}` 产出 0 个要素，请检查空间范围、坐标系或过滤条件。", tool_name),
            });
        } else if let Some(in_count) = input_feature_count {
            if in_count > 0 && out_count > in_count.saturating_mul(100) {
                checks.push(VerifierCheck {
                    name: "feature_count".into(),
                    status: VerifierStatus::Warn,
                    detail: format!(
                        "产出要素数（{}）较输入（{}）暴涨超过 100 倍，可能存在多对多空间连接膨胀。",
                        out_count, in_count
                    ),
                });
            } else {
                checks.push(VerifierCheck {
                    name: "feature_count".into(),
                    status: VerifierStatus::Pass,
                    detail: format!("产出 {} 个要素。", out_count),
                });
            }
        } else {
            checks.push(VerifierCheck {
                name: "feature_count".into(),
                status: VerifierStatus::Pass,
                detail: format!("产出 {} 个要素。", out_count),
            });
        }
    }

    // 2. CRS preservation check
    if output_manifest.crs.code.is_none() {
        checks.push(VerifierCheck {
            name: "crs_preserved".into(),
            status: VerifierStatus::Warn,
            detail: "产出图层缺少坐标系定义（CRS 为空）。".into(),
        });
    } else {
        checks.push(VerifierCheck {
            name: "crs_preserved".into(),
            status: VerifierStatus::Pass,
            detail: format!(
                "坐标系保留完好：{} ({})。",
                output_manifest.crs.code.as_deref().unwrap_or("UNKNOWN"),
                output_manifest.crs.unit
            ),
        });
    }

    // 3. Geometry validity check (when populated)
    if let Some(invalid) = output_manifest.invalid_geometry_count {
        if invalid > 0 {
            passed = false;
            checks.push(VerifierCheck {
                name: "geometry_valid".into(),
                status: VerifierStatus::Fail,
                detail: format!("检测到 {} 个无效几何，建议执行 gis_fix_geometry 修复。", invalid),
            });
        } else {
            checks.push(VerifierCheck {
                name: "geometry_valid".into(),
                status: VerifierStatus::Pass,
                detail: "全部几何拓扑有效。".into(),
            });
        }
    }

    VerifierReport {
        passed,
        checks,
        preview_image_path: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_handle(id: &str, crs: &str, count: usize, is_temp: bool) -> LayerHandle {
        LayerHandle {
            id: id.into(),
            path: format!("/tmp/{id}.gpkg"),
            label: format!("{id}.gpkg"),
            is_temp,
            geometry_type: Some("Polygon".into()),
            feature_count: Some(count),
            crs: Some(crs.into()),
        }
    }

    #[test]
    fn blocks_metric_buffer_on_epsg_4326() {
        let h = sample_handle("L1", "EPSG:4326", 120, false);
        let m = build_spatial_manifest(&h, Some([116.0, 39.0, 117.0, 40.0]), vec![]);
        let decisions = evaluate_preflight_guardrails("gis_buffer", &[&m]);
        assert_eq!(decisions.len(), 1);
        assert_eq!(decisions[0].action, GuardrailAction::BlockWithHint);
        assert_eq!(decisions[0].rule_code, "CRS_METRIC_ON_4326");
    }

    #[test]
    fn detects_disjoint_bbox_before_clip() {
        let h1 = sample_handle("L1", "EPSG:3857", 50, false);
        let h2 = sample_handle("L2", "EPSG:3857", 10, false);
        let m1 = build_spatial_manifest(&h1, Some([0.0, 0.0, 100.0, 100.0]), vec![]);
        let m2 = build_spatial_manifest(&h2, Some([500.0, 500.0, 600.0, 600.0]), vec![]);
        let decisions = evaluate_preflight_guardrails("gis_clip", &[&m1, &m2]);
        assert_eq!(decisions.len(), 1);
        assert_eq!(decisions[0].rule_code, "BBOX_DISJOINT");
    }

    #[test]
    fn postflight_verifier_flags_zero_output() {
        let out = sample_handle("T1", "EPSG:4547", 0, true);
        let m = build_spatial_manifest(&out, None, vec![]);
        let report = verify_postflight_step("gis_intersect", Some(100), &m);
        assert!(!report.passed);
        assert!(report
            .checks
            .iter()
            .any(|c| c.name == "feature_count" && c.status == VerifierStatus::Fail));
    }

    #[test]
    fn postflight_ignores_feature_count_placeholder_for_raster_output() {
        let h = sample_handle("T1", "EPSG:4547", 0, true);
        let mut m = build_spatial_manifest(&h, None, vec![]);
        m.geometry_type = Some("Raster".into());
        m.feature_count = Some(0);
        let report = verify_postflight_step("gis_raster_terrain", None, &m);
        assert!(report.passed);
        assert!(!report.checks.iter().any(|c| c.name == "feature_count"));
    }

    #[test]
    fn prunes_failed_branch_when_extracting_clean_lineage() {
        let mut state = SpatialHarnessState::default();
        state.register_lineage(HandleLineage {
            handle_id: "T1".into(),
            step_id: "s1".into(),
            step_title: "重投影".into(),
            tool_name: "gis_reproject".into(),
            tier: ExecutionTier::T1Native,
            parent_handles: vec!["L1".into()],
            params: Map::new(),
            succeeded: true,
        });
        // Failed trial branch T2_bad
        state.register_lineage(HandleLineage {
            handle_id: "T2_bad".into(),
            step_id: "s2_bad".into(),
            step_title: "失败裁剪".into(),
            tool_name: "gis_clip".into(),
            tier: ExecutionTier::T1Native,
            parent_handles: vec!["T1".into()],
            params: Map::new(),
            succeeded: false,
        });
        // Successful retry T2_ok -> T3
        state.register_lineage(HandleLineage {
            handle_id: "T2_ok".into(),
            step_id: "s2_ok".into(),
            step_title: "修复几何".into(),
            tool_name: "gis_fix_geometry".into(),
            tier: ExecutionTier::T1Native,
            parent_handles: vec!["T1".into()],
            params: Map::new(),
            succeeded: true,
        });
        state.register_lineage(HandleLineage {
            handle_id: "T3".into(),
            step_id: "s3".into(),
            step_title: "裁剪".into(),
            tool_name: "gis_clip".into(),
            tier: ExecutionTier::T1Native,
            parent_handles: vec!["T2_ok".into(), "L2".into()],
            params: Map::new(),
            succeeded: true,
        });

        let clean = state.extract_clean_lineage_steps("T3");
        let ids: Vec<&str> = clean.iter().map(|n| n.handle_id.as_str()).collect();
        assert_eq!(ids, vec!["T1", "T2_ok", "T3"]);
    }

    #[test]
    fn failure_frame_persists_in_prompt_context_until_completed() {
        let mut state = SpatialHarnessState::default();
        let h1 = sample_handle("T1", "EPSG:4547", 80, true);
        state.upsert_manifest(build_spatial_manifest(&h1, Some([0.0, 0.0, 10.0, 10.0]), vec![]));
        state.record_step_failure(FailureFrame {
            failed_step_id: "step-3".into(),
            step_title: "裁剪图层".into(),
            tier: ExecutionTier::T1Native,
            tool_name: "gis_clip".into(),
            input_handles: vec!["T1".into(), "L2".into()],
            params: Map::new(),
            error_code: "TOPOLOGY_ERROR".into(),
            error_message: "Self-intersection detected".into(),
            preserved_handles: vec!["T1".into()],
            remaining_step_ids: vec!["step-4".into()],
            auto_repair_attempts: 1,
        });
        let prompt = state.build_prompt_context();
        assert!(prompt.contains("Paused-on-Error"));
        assert!(prompt.contains("T1"));
        assert!(prompt.contains("Self-intersection detected"));

        state.record_turn(
            "turn-2",
            "先修复几何再裁剪",
            "已修复并完成裁剪",
            vec!["T2".into()],
            "completed",
            "2026-12-24T12:00:00Z",
        );
        assert!(state.failure_frame.is_none());
        let after = state.build_prompt_context();
        assert!(after.contains("多轮会话记忆"));
        assert!(!after.contains("Paused-on-Error"));
    }
}
