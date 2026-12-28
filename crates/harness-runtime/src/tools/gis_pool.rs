//! P4: Remaining 55 GIS Candidate Tools (completing all 60 GIS candidate tools
//! alongside the 5 tools in `gis_governance.rs`) for Spatial Harness V2.
//!
//! All implementations are pure-Rust, deterministic, and offline-capable with zero
//! external runtime DLL dependencies.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap, VecDeque};
use std::f64::consts::PI;
use std::fs;
use std::path::Path;

use harness_core::{
    Completeness, Effect, ErrorCode, HarnessError, Permission, PortSpec, ResourceKind, RetryPolicy,
    Risk, TaskMode, ToolKind, ToolName, ToolSpec,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::registry::{PreparedCall, StagedOutcome, StagedOutput, StepContext, ToolExecutor, ToolRegistry};
use crate::tools::gis_geom::{
    centroid_of_geom, dist, extract_all_coords, extract_linestrings, extract_polygon_rings,
    geometries_intersect, geometry_bbox, make_point_geom, polygon_area, polygon_difference,
    ring_area, BBox, GeoFeature, GeoFeatureCollection,
};
use crate::zip_util::{read_zip_bytes, write_zip_bytes, ZipEntry, ZipExtractLimits};

// ============================================================================
// Shared Helpers
// ============================================================================

#[allow(clippy::too_many_arguments)]
fn gis_spec(
    name: &str,
    title: &str,
    description: &str,
    keywords: &[&str],
    inputs: Vec<PortSpec>,
    outputs: Vec<PortSpec>,
    params_schema: Value,
    min_risk: Risk,
    effect: Effect,
    extra_permissions: &[Permission],
    extra_features: &[&str],
    retry: RetryPolicy,
) -> ToolSpec {
    let mut permissions: BTreeSet<Permission> = [Permission::WorkspaceRead, Permission::WorkspaceStage]
        .into_iter()
        .collect();
    for &p in extra_permissions {
        permissions.insert(p);
    }
    let mut features: BTreeSet<String> = ["gis".to_string()].into_iter().collect();
    for &f in extra_features {
        features.insert(f.to_string());
    }
    ToolSpec {
        name: ToolName::parse(name).unwrap(),
        tool_version: 1,
        kind: ToolKind::Data,
        title: title.into(),
        description: description.into(),
        keywords: keywords.iter().map(|s| (*s).to_string()).collect(),
        modes: [TaskMode::Spatial, TaskMode::Hybrid].into_iter().collect(),
        inputs,
        outputs,
        params_schema,
        min_risk,
        permissions,
        effect,
        features,
        retry,
    }
}

fn require_input<'a>(
    call: &'a PreparedCall,
    port: &str,
) -> Result<&'a crate::workspace::ResourceBinding, HarnessError> {
    call.input_bindings
        .get(port)
        .and_then(|v| v.first())
        .ok_or_else(|| HarnessError::new(ErrorCode::PortMissing, format!("Missing '{port}'")))
}

fn optional_input<'a>(
    call: &'a PreparedCall,
    port: &str,
) -> Option<&'a crate::workspace::ResourceBinding> {
    call.input_bindings.get(port).and_then(|v| v.first())
}

fn stage_json(ctx: &mut StepContext<'_>, filename: &str, val: &Value) -> Result<(), HarnessError> {
    let bytes = serde_json::to_vec_pretty(val).map_err(|e| {
        HarnessError::new(ErrorCode::InternalError, format!("Serialize JSON failed: {e}"))
    })?;
    ctx.write_staged_bytes(filename, &bytes)?;
    Ok(())
}

fn out_item(port: &str, kind: ResourceKind, filename: &str, metadata: Value) -> StagedOutput {
    StagedOutput {
        port: port.into(),
        kind,
        label: filename.into(),
        relative_path: filename.into(),
        completeness: Completeness::Full,
        metadata,
    }
}

fn polygon_perimeter(geom: &Value) -> f64 {
    let mut perim = 0.0;
    for ring in extract_polygon_rings(geom) {
        for w in ring.windows(2) {
            perim += dist(w[0], w[1]);
        }
    }
    perim
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    format!("{:x}", h.finalize())
}

fn parse_ring_coords(v: &Value) -> Vec<[f64; 2]> {
    v.as_array()
        .map(|pts| {
            pts.iter()
                .filter_map(|p| {
                    let a = p.as_array()?;
                    Some([a.first()?.as_f64()?, a.get(1)?.as_f64()?])
                })
                .collect()
        })
        .unwrap_or_default()
}

fn value_as_key_string(v: &Value) -> Option<String> {
    match v {
        Value::Null => None,
        Value::String(s) if s.is_empty() => None,
        Value::String(s) => Some(s.clone()),
        other => Some(other.to_string()),
    }
}

fn feature_key(f: &GeoFeature, key_field: &str) -> Option<String> {
    f.properties.get(key_field).and_then(value_as_key_string)
}

// ============================================================================
// Group 1: Quality & Repair (6 tools)
// ============================================================================

/// 1. `gis_fix_overlap`: trims overlapping polygon areas using `polygon_difference`.
pub struct GisFixOverlapTool;

impl ToolExecutor for GisFixOverlapTool {
    fn spec(&self) -> ToolSpec {
        gis_spec(
            "gis_fix_overlap",
            "修复面重叠",
            "使用多边形差集裁剪相互重叠的面要素区域，输出无重叠图层与问题记录",
            &["重叠", "拓扑", "overlap", "repair"],
            vec![PortSpec::single("layer", ResourceKind::Vector)],
            vec![
                PortSpec::single("layer", ResourceKind::Vector),
                PortSpec::single("issues", ResourceKind::IssueSet),
            ],
            json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "minOverlapArea": { "type": "number", "minimum": 0 }
                }
            }),
            Risk::L2,
            Effect::StagedWrite,
            &[],
            &[],
            RetryPolicy::IdempotentOnly,
        )
    }

    fn execute(&self, call: PreparedCall, ctx: &mut StepContext<'_>) -> Result<StagedOutcome, HarnessError> {
        ctx.check_cancelled()?;
        let src = require_input(&call, "layer")?;
        let mut fc = GeoFeatureCollection::load_file(&src.path)?;
        let min_overlap = call
            .call
            .params
            .get("minOverlapArea")
            .and_then(Value::as_f64)
            .unwrap_or(1e-12);

        let mut issues = Vec::new();
        let mut kept: Vec<GeoFeature> = Vec::with_capacity(fc.features.len());

        for (idx, mut feat) in fc.features.drain(..).enumerate() {
            let mut dropped = false;
            for (prev_idx, prev) in kept.iter().enumerate() {
                let (Some(g_cur), Some(g_prev)) = (&feat.geometry, &prev.geometry) else {
                    continue;
                };
                if !geometries_intersect(g_cur, g_prev) {
                    continue;
                }
                let area_before = polygon_area(g_cur);
                if area_before <= 0.0 {
                    continue;
                }
                match polygon_difference(g_cur, g_prev) {
                    None => {
                        issues.push(json!({
                            "featureIndex": idx,
                            "trimmedByIndex": prev_idx,
                            "issueType": "overlap_removed_entirely",
                            "areaBefore": area_before,
                            "areaAfter": 0.0,
                        }));
                        dropped = true;
                        break;
                    }
                    Some(diff_geom) => {
                        let area_after = polygon_area(&diff_geom);
                        if area_before - area_after >= min_overlap {
                            issues.push(json!({
                                "featureIndex": idx,
                                "trimmedByIndex": prev_idx,
                                "issueType": "overlap_trimmed",
                                "areaBefore": area_before,
                                "areaAfter": area_after,
                            }));
                            feat.geometry = Some(diff_geom);
                        }
                    }
                }
            }
            if !dropped {
                kept.push(feat);
            }
        }

        let out_fc = GeoFeatureCollection::new(fc.crs, kept);
        ctx.write_staged_bytes("overlap_fixed.geojson", &out_fc.to_bytes()?)?;
        let issue_doc = json!({
            "ruleVersion": 1,
            "fixedOverlaps": issues.len(),
            "issues": issues,
        });
        stage_json(ctx, "overlap_issues.json", &issue_doc)?;

        Ok(StagedOutcome {
            outputs: vec![
                out_item(
                    "layer",
                    ResourceKind::Vector,
                    "overlap_fixed.geojson",
                    json!({ "featureCount": out_fc.features.len(), "fixedOverlaps": issue_doc["fixedOverlaps"] }),
                ),
                out_item(
                    "issues",
                    ResourceKind::IssueSet,
                    "overlap_issues.json",
                    json!({ "issueCount": issues.len() }),
                ),
            ],
            summary: format!("Fixed {} polygon overlap(s); {} features retained", issues.len(), out_fc.features.len()),
            warnings: vec![],
            diagnostics: issue_doc,
            verification_passed: None,
        })
    }
}

/// 2. `gis_fix_gaps`: snaps near-touching polygon vertices within tolerance to close small gaps.
pub struct GisFixGapsTool;

impl ToolExecutor for GisFixGapsTool {
    fn spec(&self) -> ToolSpec {
        gis_spec(
            "gis_fix_gaps",
            "修复面缝隙",
            "在容差内捕捉相邻多边形顶点以闭合微小缝隙，输出修复图层与问题记录",
            &["缝隙", "拓扑", "gaps", "repair"],
            vec![PortSpec::single("layer", ResourceKind::Vector)],
            vec![
                PortSpec::single("layer", ResourceKind::Vector),
                PortSpec::single("issues", ResourceKind::IssueSet),
            ],
            json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["tolerance"],
                "properties": {
                    "tolerance": { "type": "number", "minimum": 0 }
                }
            }),
            Risk::L2,
            Effect::StagedWrite,
            &[],
            &[],
            RetryPolicy::IdempotentOnly,
        )
    }

    fn execute(&self, call: PreparedCall, ctx: &mut StepContext<'_>) -> Result<StagedOutcome, HarnessError> {
        ctx.check_cancelled()?;
        let src = require_input(&call, "layer")?;
        let mut fc = GeoFeatureCollection::load_file(&src.path)?;
        let tol = call.call.params["tolerance"].as_f64().unwrap_or(0.0);

        let mut anchor_pts: Vec<[f64; 2]> = Vec::new();
        let mut closed_vertices = 0u64;
        let mut issues = Vec::new();

        for (idx, f) in fc.features.iter_mut().enumerate() {
            if let Some(g) = &mut f.geometry {
                if !anchor_pts.is_empty() {
                    snap_gap_coords(g, &anchor_pts, tol, idx, &mut closed_vertices, &mut issues);
                }
                anchor_pts.extend(extract_all_coords(g));
            }
        }

        ctx.write_staged_bytes("gaps_fixed.geojson", &fc.to_bytes()?)?;
        let issue_doc = json!({
            "ruleVersion": 1,
            "tolerance": tol,
            "closedVertices": closed_vertices,
            "issueCount": issues.len(),
            "issues": issues,
        });
        stage_json(ctx, "gap_issues.json", &issue_doc)?;

        Ok(StagedOutcome {
            outputs: vec![
                out_item(
                    "layer",
                    ResourceKind::Vector,
                    "gaps_fixed.geojson",
                    json!({ "featureCount": fc.features.len(), "closedVertices": closed_vertices }),
                ),
                out_item(
                    "issues",
                    ResourceKind::IssueSet,
                    "gap_issues.json",
                    json!({ "issueCount": issues.len() }),
                ),
            ],
            summary: format!("Closed {closed_vertices} gap vertex/vertices within tolerance {tol}"),
            warnings: vec![],
            diagnostics: issue_doc,
            verification_passed: None,
        })
    }
}

fn snap_gap_coords(
    v: &mut Value,
    anchors: &[[f64; 2]],
    tol: f64,
    feat_idx: usize,
    closed: &mut u64,
    issues: &mut Vec<Value>,
) {
    if let Some(obj) = v.as_object_mut() {
        if let Some(coords) = obj.get_mut("coordinates") {
            snap_gap_coords(coords, anchors, tol, feat_idx, closed, issues);
        }
        return;
    }
    if let Some(arr) = v.as_array_mut() {
        if arr.len() >= 2 && arr[0].is_number() && arr[1].is_number() {
            if let (Some(x), Some(y)) = (arr[0].as_f64(), arr[1].as_f64()) {
                let pt = [x, y];
                let mut best: Option<(f64, [f64; 2])> = None;
                for &ap in anchors {
                    let d = dist(pt, ap);
                    if d > 1e-12 && d <= tol {
                        if best.map(|(bd, _)| d < bd).unwrap_or(true) {
                            best = Some((d, ap));
                        }
                    }
                }
                if let Some((d, target)) = best {
                    arr[0] = json!(target[0]);
                    arr[1] = json!(target[1]);
                    *closed += 1;
                    issues.push(json!({
                        "featureIndex": feat_idx,
                        "issueType": "gap_vertex_snapped",
                        "from": pt,
                        "to": target,
                        "distance": d,
                    }));
                }
            }
            return;
        }
        for item in arr.iter_mut() {
            snap_gap_coords(item, anchors, tol, feat_idx, closed, issues);
        }
    }
}

/// 3. `gis_remove_slivers`: removes polygons with area < minArea or compactness < minCompactness.
pub struct GisRemoveSliversTool;

impl ToolExecutor for GisRemoveSliversTool {
    fn spec(&self) -> ToolSpec {
        gis_spec(
            "gis_remove_slivers",
            "移除碎面",
            "按最小面积与紧致度阈值过滤狭长碎面要素，输出清洗图层与问题记录",
            &["碎面", "清洗", "slivers", "compactness"],
            vec![PortSpec::single("layer", ResourceKind::Vector)],
            vec![
                PortSpec::single("layer", ResourceKind::Vector),
                PortSpec::single("issues", ResourceKind::IssueSet),
            ],
            json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "minArea": { "type": "number", "minimum": 0 },
                    "minCompactness": { "type": "number", "minimum": 0, "maximum": 1 }
                }
            }),
            Risk::L2,
            Effect::StagedWrite,
            &[],
            &[],
            RetryPolicy::IdempotentOnly,
        )
    }

    fn execute(&self, call: PreparedCall, ctx: &mut StepContext<'_>) -> Result<StagedOutcome, HarnessError> {
        ctx.check_cancelled()?;
        let src = require_input(&call, "layer")?;
        let fc = GeoFeatureCollection::load_file(&src.path)?;
        let min_area = call.call.params.get("minArea").and_then(Value::as_f64).unwrap_or(0.0);
        let min_compact = call
            .call
            .params
            .get("minCompactness")
            .and_then(Value::as_f64)
            .unwrap_or(0.0);

        let mut kept = Vec::new();
        let mut issues = Vec::new();

        for (idx, f) in fc.features.into_iter().enumerate() {
            let is_poly = f
                .geometry
                .as_ref()
                .and_then(|g| g.get("type"))
                .and_then(Value::as_str)
                .map(|t| matches!(t, "Polygon" | "MultiPolygon"))
                .unwrap_or(false);
            if is_poly {
                let g = f.geometry.as_ref().unwrap();
                let area = polygon_area(g);
                let perim = polygon_perimeter(g);
                let compactness = if perim > 1e-12 {
                    (4.0 * PI * area / (perim * perim)).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                if area < min_area || (min_compact > 0.0 && compactness < min_compact) {
                    issues.push(json!({
                        "featureIndex": idx,
                        "issueType": "sliver_removed",
                        "area": area,
                        "compactness": compactness,
                    }));
                    continue;
                }
            }
            kept.push(f);
        }

        let out_fc = GeoFeatureCollection::new(fc.crs, kept);
        ctx.write_staged_bytes("slivers_removed.geojson", &out_fc.to_bytes()?)?;
        let issue_doc = json!({
            "ruleVersion": 1,
            "removedCount": issues.len(),
            "issues": issues,
        });
        stage_json(ctx, "sliver_issues.json", &issue_doc)?;

        Ok(StagedOutcome {
            outputs: vec![
                out_item(
                    "layer",
                    ResourceKind::Vector,
                    "slivers_removed.geojson",
                    json!({ "featureCount": out_fc.features.len(), "removedCount": issues.len() }),
                ),
                out_item(
                    "issues",
                    ResourceKind::IssueSet,
                    "sliver_issues.json",
                    json!({ "issueCount": issues.len() }),
                ),
            ],
            summary: format!("Removed {} sliver polygon(s); {} features kept", issues.len(), out_fc.features.len()),
            warnings: vec![],
            diagnostics: issue_doc,
            verification_passed: None,
        })
    }
}

/// 4. `gis_remove_holes`: removes polygon interior rings with area < maxHoleArea,
/// strictly preserving real holes >= maxHoleArea.
pub struct GisRemoveHolesTool;

impl ToolExecutor for GisRemoveHolesTool {
    fn spec(&self) -> ToolSpec {
        gis_spec(
            "gis_remove_holes",
            "移除微小孔洞",
            "移除面积小于阈值的多边形内环孔洞，严格保留大于等于阈值的真实孔洞",
            &["孔洞", "内环", "holes", "repair"],
            vec![PortSpec::single("layer", ResourceKind::Vector)],
            vec![PortSpec::single("layer", ResourceKind::Vector)],
            json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["maxHoleArea"],
                "properties": {
                    "maxHoleArea": { "type": "number", "minimum": 0 }
                }
            }),
            Risk::L2,
            Effect::StagedWrite,
            &[],
            &[],
            RetryPolicy::IdempotentOnly,
        )
    }

    fn execute(&self, call: PreparedCall, ctx: &mut StepContext<'_>) -> Result<StagedOutcome, HarnessError> {
        ctx.check_cancelled()?;
        let src = require_input(&call, "layer")?;
        let mut fc = GeoFeatureCollection::load_file(&src.path)?;
        let max_hole_area = call.call.params["maxHoleArea"].as_f64().unwrap_or(0.0);

        let mut removed_holes = 0u64;
        let mut preserved_holes = 0u64;

        let mut filter_poly_rings = |rings: &mut Vec<Value>| {
            if rings.len() <= 1 {
                return;
            }
            let outer = rings[0].clone();
            let mut new_rings = vec![outer];
            for hole in rings.iter().skip(1) {
                let pts = parse_ring_coords(hole);
                let area = ring_area(&pts);
                if area < max_hole_area {
                    removed_holes += 1;
                } else {
                    preserved_holes += 1;
                    new_rings.push(hole.clone());
                }
            }
            *rings = new_rings;
        };

        for f in &mut fc.features {
            let Some(g) = &mut f.geometry else { continue };
            let gtype = g.get("type").and_then(Value::as_str).unwrap_or("").to_string();
            match gtype.as_str() {
                "Polygon" => {
                    if let Some(rings) = g.get_mut("coordinates").and_then(Value::as_array_mut) {
                        filter_poly_rings(rings);
                    }
                }
                "MultiPolygon" => {
                    if let Some(polys) = g.get_mut("coordinates").and_then(Value::as_array_mut) {
                        for poly in polys.iter_mut() {
                            if let Some(rings) = poly.as_array_mut() {
                                filter_poly_rings(rings);
                            }
                        }
                    }
                }
                _ => {}
            }
        }

        ctx.write_staged_bytes("holes_cleaned.geojson", &fc.to_bytes()?)?;
        let diag = json!({
            "maxHoleArea": max_hole_area,
            "removedHoles": removed_holes,
            "preservedHoles": preserved_holes,
        });

        Ok(StagedOutcome {
            outputs: vec![out_item(
                "layer",
                ResourceKind::Vector,
                "holes_cleaned.geojson",
                json!({
                    "featureCount": fc.features.len(),
                    "removedHoles": removed_holes,
                    "preservedHoles": preserved_holes,
                }),
            )],
            summary: format!("Removed {removed_holes} tiny hole(s), preserved {preserved_holes} real hole(s) >= {max_hole_area}"),
            warnings: vec![],
            diagnostics: diag,
            verification_passed: None,
        })
    }
}

/// 5. `gis_check_connectivity`: builds line endpoint graph and reports disconnected components.
pub struct GisCheckConnectivityTool;

impl ToolExecutor for GisCheckConnectivityTool {
    fn spec(&self) -> ToolSpec {
        gis_spec(
            "gis_check_connectivity",
            "线网连通性检查",
            "构建线要素端点拓扑图，检测并报告孤立或断开的连通分量",
            &["连通性", "拓扑", "connectivity", "check"],
            vec![PortSpec::single("lines", ResourceKind::Vector)],
            vec![PortSpec::single("issues", ResourceKind::IssueSet)],
            json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "tolerance": { "type": "number", "minimum": 0 }
                }
            }),
            Risk::L1,
            Effect::StagedWrite,
            &[],
            &[],
            RetryPolicy::IdempotentOnly,
        )
    }

    fn execute(&self, call: PreparedCall, ctx: &mut StepContext<'_>) -> Result<StagedOutcome, HarnessError> {
        ctx.check_cancelled()?;
        let src = require_input(&call, "lines")?;
        let fc = GeoFeatureCollection::load_file(&src.path)?;
        let tol = call.call.params.get("tolerance").and_then(Value::as_f64).unwrap_or(1e-6);

        let mut nodes: Vec<[f64; 2]> = Vec::new();
        let mut adj: Vec<Vec<usize>> = Vec::new();
        let mut find_or_add = |pt: [f64; 2], nodes: &mut Vec<[f64; 2]>, adj: &mut Vec<Vec<usize>>| -> usize {
            for (i, &np) in nodes.iter().enumerate() {
                if dist(pt, np) <= tol {
                    return i;
                }
            }
            let id = nodes.len();
            nodes.push(pt);
            adj.push(Vec::new());
            id
        };

        let mut edge_count = 0usize;
        for f in &fc.features {
            let Some(g) = &f.geometry else { continue };
            for line in extract_linestrings(g) {
                if line.len() >= 2 {
                    let u = find_or_add(line[0], &mut nodes, &mut adj);
                    let v = find_or_add(*line.last().unwrap(), &mut nodes, &mut adj);
                    adj[u].push(v);
                    adj[v].push(u);
                    edge_count += 1;
                }
            }
        }

        let mut visited = vec![false; nodes.len()];
        let mut components: Vec<Vec<usize>> = Vec::new();
        for start in 0..nodes.len() {
            if visited[start] {
                continue;
            }
            let mut comp = Vec::new();
            let mut q = VecDeque::new();
            visited[start] = true;
            q.push_back(start);
            while let Some(u) = q.pop_front() {
                comp.push(u);
                for &nxt in &adj[u] {
                    if !visited[nxt] {
                        visited[nxt] = true;
                        q.push_back(nxt);
                    }
                }
            }
            components.push(comp);
        }

        let mut issues = Vec::new();
        if components.len() > 1 {
            for (ci, comp) in components.iter().enumerate() {
                issues.push(json!({
                    "issueType": "disconnected_component",
                    "componentIndex": ci,
                    "nodeCount": comp.len(),
                    "sampleNode": nodes[comp[0]],
                }));
            }
        }

        let doc = json!({
            "ruleVersion": 1,
            "nodeCount": nodes.len(),
            "edgeCount": edge_count,
            "componentCount": components.len(),
            "connected": components.len() <= 1,
            "issueCount": issues.len(),
            "issues": issues,
        });
        stage_json(ctx, "connectivity_issues.json", &doc)?;

        Ok(StagedOutcome {
            outputs: vec![out_item(
                "issues",
                ResourceKind::IssueSet,
                "connectivity_issues.json",
                json!({
                    "componentCount": components.len(),
                    "connected": components.len() <= 1,
                    "issueCount": issues.len(),
                }),
            )],
            summary: format!("Connectivity check: {} component(s), {} issue(s)", components.len(), issues.len()),
            warnings: vec![],
            diagnostics: doc,
            verification_passed: Some(components.len() <= 1),
        })
    }
}

/// 6. `gis_check_coverage`: checks polygon coverage gaps/overlaps against extent.
pub struct GisCheckCoverageTool;

impl ToolExecutor for GisCheckCoverageTool {
    fn spec(&self) -> ToolSpec {
        gis_spec(
            "gis_check_coverage",
            "面覆盖完整性检查",
            "检查多边形图层在指定范围内的重叠与覆盖缺口，输出问题报告",
            &["覆盖", "缺口", "重叠", "coverage"],
            vec![PortSpec::single("layer", ResourceKind::Vector)],
            vec![PortSpec::single("issues", ResourceKind::IssueSet)],
            json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "extent": { "type": "array", "minItems": 4, "maxItems": 4 },
                    "minGapArea": { "type": "number", "minimum": 0 }
                }
            }),
            Risk::L1,
            Effect::StagedWrite,
            &[],
            &[],
            RetryPolicy::IdempotentOnly,
        )
    }

    fn execute(&self, call: PreparedCall, ctx: &mut StepContext<'_>) -> Result<StagedOutcome, HarnessError> {
        ctx.check_cancelled()?;
        let src = require_input(&call, "layer")?;
        let fc = GeoFeatureCollection::load_file(&src.path)?;
        let min_gap = call.call.params.get("minGapArea").and_then(Value::as_f64).unwrap_or(1e-9);

        let extent = if let Some(arr) = call.call.params.get("extent").and_then(Value::as_array) {
            if arr.len() == 4 {
                Some(BBox {
                    min_x: arr[0].as_f64().unwrap_or(0.0),
                    min_y: arr[1].as_f64().unwrap_or(0.0),
                    max_x: arr[2].as_f64().unwrap_or(0.0),
                    max_y: arr[3].as_f64().unwrap_or(0.0),
                })
            } else {
                None
            }
        } else {
            let mut all_pts = Vec::new();
            for f in &fc.features {
                if let Some(g) = &f.geometry {
                    all_pts.extend(extract_all_coords(g));
                }
            }
            BBox::from_points(&all_pts)
        };

        let mut issues = Vec::new();
        let mut total_poly_area = 0.0f64;
        let mut overlap_area_est = 0.0f64;

        for (i, fi) in fc.features.iter().enumerate() {
            let Some(gi) = &fi.geometry else { continue };
            let ai = polygon_area(gi);
            total_poly_area += ai;
            let Some(bi) = geometry_bbox(gi) else { continue };
            for (j, fj) in fc.features.iter().enumerate().skip(i + 1) {
                let Some(gj) = &fj.geometry else { continue };
                let Some(bj) = geometry_bbox(gj) else { continue };
                if bi.intersects(&bj) && geometries_intersect(gi, gj) {
                    let ix = (bi.max_x.min(bj.max_x) - bi.min_x.max(bj.min_x)).max(0.0);
                    let iy = (bi.max_y.min(bj.max_y) - bi.min_y.max(bj.min_y)).max(0.0);
                    let ov = ix * iy;
                    if ov > min_gap {
                        overlap_area_est += ov;
                        issues.push(json!({
                            "issueType": "coverage_overlap",
                            "featureA": i,
                            "featureB": j,
                            "estimatedOverlapArea": ov,
                        }));
                    }
                }
            }
        }

        let extent_area = extent
            .map(|e| (e.max_x - e.min_x).max(0.0) * (e.max_y - e.min_y).max(0.0))
            .unwrap_or(0.0);
        let net_covered = (total_poly_area - overlap_area_est).max(0.0);
        let gap_area = (extent_area - net_covered).max(0.0);
        if gap_area > min_gap {
            issues.push(json!({
                "issueType": "coverage_gap",
                "extentArea": extent_area,
                "coveredArea": net_covered,
                "gapArea": gap_area,
            }));
        }

        let doc = json!({
            "ruleVersion": 1,
            "extentArea": extent_area,
            "coveredArea": net_covered,
            "overlapArea": overlap_area_est,
            "gapArea": gap_area,
            "issueCount": issues.len(),
            "issues": issues,
        });
        stage_json(ctx, "coverage_issues.json", &doc)?;

        Ok(StagedOutcome {
            outputs: vec![out_item(
                "issues",
                ResourceKind::IssueSet,
                "coverage_issues.json",
                json!({ "issueCount": issues.len(), "gapArea": gap_area }),
            )],
            summary: format!("Coverage check: gap={gap_area:.4}, overlap={overlap_area_est:.4}, {} issue(s)", issues.len()),
            warnings: vec![],
            diagnostics: doc,
            verification_passed: Some(issues.is_empty()),
        })
    }
}

// ============================================================================
// Group 2: Cleaning & Encoding (7 tools)
// ============================================================================

/// 7. `gis_profile_attributes`: profiles all vector feature properties.
pub struct GisProfileAttributesTool;

impl ToolExecutor for GisProfileAttributesTool {
    fn spec(&self) -> ToolSpec {
        gis_spec(
            "gis_profile_attributes",
            "属性表质量画像",
            "统计矢量图层各属性字段的缺失数、类型推断、数值极值与去重基数",
            &["属性", "画像", "profile", "attributes"],
            vec![PortSpec::single("layer", ResourceKind::Vector)],
            vec![PortSpec::single("profile", ResourceKind::Table)],
            json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "fields": { "type": "array" }
                }
            }),
            Risk::L1,
            Effect::StagedWrite,
            &[],
            &[],
            RetryPolicy::IdempotentOnly,
        )
    }

    fn execute(&self, call: PreparedCall, ctx: &mut StepContext<'_>) -> Result<StagedOutcome, HarnessError> {
        ctx.check_cancelled()?;
        let src = require_input(&call, "layer")?;
        let fc = GeoFeatureCollection::load_file(&src.path)?;
        let filter_fields: Option<BTreeSet<String>> = call
            .call
            .params
            .get("fields")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).map(String::from).collect());

        let mut all_fields: BTreeSet<String> = BTreeSet::new();
        for f in &fc.features {
            for k in f.properties.keys() {
                if filter_fields.as_ref().map(|s| s.contains(k)).unwrap_or(true) {
                    all_fields.insert(k.clone());
                }
            }
        }

        let mut fields_report = BTreeMap::new();
        for field in all_fields {
            let mut missing = 0u64;
            let mut non_null = 0u64;
            let mut min_num: Option<f64> = None;
            let mut max_num: Option<f64> = None;
            let mut types: BTreeSet<&str> = BTreeSet::new();
            let mut distinct: BTreeSet<String> = BTreeSet::new();

            for f in &fc.features {
                match f.properties.get(&field) {
                    None | Some(Value::Null) => missing += 1,
                    Some(v) => {
                        non_null += 1;
                        distinct.insert(v.to_string());
                        match v {
                            Value::Number(n) => {
                                types.insert("number");
                                if let Some(x) = n.as_f64() {
                                    min_num = Some(min_num.map(|m| m.min(x)).unwrap_or(x));
                                    max_num = Some(max_num.map(|m| m.max(x)).unwrap_or(x));
                                }
                            }
                            Value::String(_) => {
                                types.insert("string");
                            }
                            Value::Bool(_) => {
                                types.insert("boolean");
                            }
                            _ => {
                                types.insert("object");
                            }
                        }
                    }
                }
            }
            let inferred_type = if types.is_empty() {
                "null"
            } else if types.len() == 1 {
                *types.iter().next().unwrap()
            } else {
                "mixed"
            };
            fields_report.insert(
                field.clone(),
                json!({
                    "field": field,
                    "missing": missing,
                    "nonNull": non_null,
                    "inferredType": inferred_type,
                    "minNumber": min_num,
                    "maxNumber": max_num,
                    "distinctCount": distinct.len(),
                }),
            );
        }

        let report = json!({
            "featureCount": fc.features.len(),
            "fieldCount": fields_report.len(),
            "fields": fields_report,
        });
        stage_json(ctx, "attribute_profile.json", &report)?;

        Ok(StagedOutcome {
            outputs: vec![out_item(
                "profile",
                ResourceKind::Table,
                "attribute_profile.json",
                json!({ "featureCount": fc.features.len(), "fieldCount": report["fieldCount"] }),
            )],
            summary: format!("Profiled {} attribute field(s) across {} features", report["fieldCount"], fc.features.len()),
            warnings: vec![],
            diagnostics: report,
            verification_passed: None,
        })
    }
}

/// 8. `gis_standardize_fields`: renames/lowercases/trims property field names.
pub struct GisStandardizeFieldsTool;

impl ToolExecutor for GisStandardizeFieldsTool {
    fn spec(&self) -> ToolSpec {
        gis_spec(
            "gis_standardize_fields",
            "字段名标准化",
            "对矢量属性字段名执行去空格、转小写、下划线替换及指定重命名",
            &["字段", "标准化", "standardize", "fields"],
            vec![PortSpec::single("layer", ResourceKind::Vector)],
            vec![PortSpec::single("layer", ResourceKind::Vector)],
            json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "lowercase": { "type": "boolean" },
                    "trim": { "type": "boolean" },
                    "renameMap": { "type": "object" }
                }
            }),
            Risk::L2,
            Effect::StagedWrite,
            &[],
            &[],
            RetryPolicy::IdempotentOnly,
        )
    }

    fn execute(&self, call: PreparedCall, ctx: &mut StepContext<'_>) -> Result<StagedOutcome, HarnessError> {
        ctx.check_cancelled()?;
        let src = require_input(&call, "layer")?;
        let mut fc = GeoFeatureCollection::load_file(&src.path)?;
        let lowercase = call.call.params.get("lowercase").and_then(Value::as_bool).unwrap_or(true);
        let trim = call.call.params.get("trim").and_then(Value::as_bool).unwrap_or(true);
        let rename_map: BTreeMap<String, String> = call
            .call
            .params
            .get("renameMap")
            .and_then(Value::as_object)
            .map(|m| {
                m.iter()
                    .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string())))
                    .collect()
            })
            .unwrap_or_default();

        for f in &mut fc.features {
            let mut next = BTreeMap::new();
            for (k, v) in std::mem::take(&mut f.properties) {
                let mut nk = rename_map.get(&k).cloned().unwrap_or(k);
                if trim {
                    nk = nk.trim().to_string();
                }
                nk = nk.split_whitespace().collect::<Vec<_>>().join("_");
                if lowercase {
                    nk = nk.to_lowercase();
                }
                next.insert(nk, v);
            }
            f.properties = next;
        }

        ctx.write_staged_bytes("standardized.geojson", &fc.to_bytes()?)?;
        Ok(StagedOutcome {
            outputs: vec![out_item(
                "layer",
                ResourceKind::Vector,
                "standardized.geojson",
                json!({ "featureCount": fc.features.len() }),
            )],
            summary: format!("Standardized field names for {} features", fc.features.len()),
            warnings: vec![],
            diagnostics: json!({ "featureCount": fc.features.len(), "lowercase": lowercase, "trim": trim }),
            verification_passed: None,
        })
    }
}

/// 9. `gis_map_schema`: reversible field mapping + drops unmapped or keeps per param.
pub struct GisMapSchemaTool;

impl ToolExecutor for GisMapSchemaTool {
    fn spec(&self) -> ToolSpec {
        gis_spec(
            "gis_map_schema",
            "模式字段映射",
            "按可逆映射表转换矢量图层属性模式，可配置保留或丢弃未映射字段",
            &["模式", "映射", "schema", "mapping"],
            vec![PortSpec::single("layer", ResourceKind::Vector)],
            vec![
                PortSpec::single("layer", ResourceKind::Vector),
                PortSpec::single("mapping", ResourceKind::Document),
            ],
            json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["fieldMap"],
                "properties": {
                    "fieldMap": { "type": "object" },
                    "dropUnmapped": { "type": "boolean" }
                }
            }),
            Risk::L2,
            Effect::StagedWrite,
            &[],
            &[],
            RetryPolicy::IdempotentOnly,
        )
    }

    fn execute(&self, call: PreparedCall, ctx: &mut StepContext<'_>) -> Result<StagedOutcome, HarnessError> {
        ctx.check_cancelled()?;
        let src = require_input(&call, "layer")?;
        let mut fc = GeoFeatureCollection::load_file(&src.path)?;
        let drop_unmapped = call.call.params.get("dropUnmapped").and_then(Value::as_bool).unwrap_or(false);
        let field_map: BTreeMap<String, String> = call.call.params["fieldMap"]
            .as_object()
            .ok_or_else(|| HarnessError::new(ErrorCode::InvalidParams, "'fieldMap' must be an object"))?
            .iter()
            .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string())))
            .collect();

        let mut reverse_map: BTreeMap<String, String> = BTreeMap::new();
        for (src_k, dst_k) in &field_map {
            reverse_map.insert(dst_k.clone(), src_k.clone());
        }

        for f in &mut fc.features {
            let mut next = BTreeMap::new();
            for (k, v) in std::mem::take(&mut f.properties) {
                if let Some(nk) = field_map.get(&k) {
                    next.insert(nk.clone(), v);
                } else if !drop_unmapped {
                    next.insert(k, v);
                }
            }
            f.properties = next;
        }

        ctx.write_staged_bytes("mapped_schema.geojson", &fc.to_bytes()?)?;
        let mapping_doc = json!({
            "version": 1,
            "dropUnmapped": drop_unmapped,
            "forward": field_map,
            "reverse": reverse_map,
        });
        stage_json(ctx, "schema_mapping.json", &mapping_doc)?;

        Ok(StagedOutcome {
            outputs: vec![
                out_item(
                    "layer",
                    ResourceKind::Vector,
                    "mapped_schema.geojson",
                    json!({ "featureCount": fc.features.len(), "mappedFields": field_map.len() }),
                ),
                out_item(
                    "mapping",
                    ResourceKind::Document,
                    "schema_mapping.json",
                    json!({ "mappedFields": field_map.len(), "reversible": true }),
                ),
            ],
            summary: format!("Mapped {} schema field(s) across {} features", field_map.len(), fc.features.len()),
            warnings: vec![],
            diagnostics: mapping_doc,
            verification_passed: None,
        })
    }
}

/// 10. `gis_validate_attributes`: validates required/range/enum attribute rules.
pub struct GisValidateAttributesTool;

impl ToolExecutor for GisValidateAttributesTool {
    fn spec(&self) -> ToolSpec {
        gis_spec(
            "gis_validate_attributes",
            "属性规则校验",
            "校验矢量属性是否满足必填、数值范围与枚举值约束，输出违规问题集",
            &["校验", "属性", "validate", "rules"],
            vec![PortSpec::single("layer", ResourceKind::Vector)],
            vec![PortSpec::single("issues", ResourceKind::IssueSet)],
            json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["rules"],
                "properties": {
                    "rules": { "type": "array" }
                }
            }),
            Risk::L1,
            Effect::StagedWrite,
            &[],
            &[],
            RetryPolicy::IdempotentOnly,
        )
    }

    fn execute(&self, call: PreparedCall, ctx: &mut StepContext<'_>) -> Result<StagedOutcome, HarnessError> {
        ctx.check_cancelled()?;
        let src = require_input(&call, "layer")?;
        let fc = GeoFeatureCollection::load_file(&src.path)?;
        let rules = call.call.params["rules"]
            .as_array()
            .ok_or_else(|| HarnessError::new(ErrorCode::InvalidParams, "'rules' must be an array"))?;

        let mut issues = Vec::new();
        for (idx, f) in fc.features.iter().enumerate() {
            for rule in rules {
                let Some(field) = rule.get("field").and_then(Value::as_str) else { continue };
                let val = f.properties.get(field);
                let is_missing = matches!(val, None | Some(Value::Null))
                    || matches!(val, Some(Value::String(s)) if s.is_empty());
                if rule.get("required").and_then(Value::as_bool).unwrap_or(false) && is_missing {
                    issues.push(json!({
                        "featureIndex": idx,
                        "field": field,
                        "issueType": "required_missing",
                    }));
                    continue;
                }
                let Some(v) = val else { continue };
                if v.is_null() {
                    continue;
                }
                if let Some(min_v) = rule.get("min").and_then(Value::as_f64) {
                    if let Some(n) = v.as_f64() {
                        if n < min_v {
                            issues.push(json!({
                                "featureIndex": idx,
                                "field": field,
                                "issueType": "below_min",
                                "value": n,
                                "min": min_v,
                            }));
                        }
                    }
                }
                if let Some(max_v) = rule.get("max").and_then(Value::as_f64) {
                    if let Some(n) = v.as_f64() {
                        if n > max_v {
                            issues.push(json!({
                                "featureIndex": idx,
                                "field": field,
                                "issueType": "above_max",
                                "value": n,
                                "max": max_v,
                            }));
                        }
                    }
                }
                if let Some(allowed) = rule.get("allowedValues").and_then(Value::as_array) {
                    if !allowed.iter().any(|a| a == v) {
                        issues.push(json!({
                            "featureIndex": idx,
                            "field": field,
                            "issueType": "enum_violation",
                            "value": v,
                        }));
                    }
                }
            }
        }

        let doc = json!({
            "ruleVersion": 1,
            "ruleCount": rules.len(),
            "issueCount": issues.len(),
            "issues": issues,
        });
        stage_json(ctx, "attribute_validation_issues.json", &doc)?;

        Ok(StagedOutcome {
            outputs: vec![out_item(
                "issues",
                ResourceKind::IssueSet,
                "attribute_validation_issues.json",
                json!({ "issueCount": issues.len() }),
            )],
            summary: format!("Validated {} rule(s): {} violation(s)", rules.len(), issues.len()),
            warnings: vec![],
            diagnostics: doc,
            verification_passed: Some(issues.is_empty()),
        })
    }
}

/// 11. `gis_normalize_address`: normalizes Chinese/English address strings.
pub struct GisNormalizeAddressTool;

fn normalize_address_str(raw: &str) -> String {
    let mut half = String::with_capacity(raw.len());
    for ch in raw.chars() {
        let code = ch as u32;
        if code == 0x3000 {
            half.push(' ');
        } else if (0xFF01..=0xFF5E).contains(&code) {
            if let Some(c) = char::from_u32(code - 0xFEE0) {
                half.push(c);
            }
        } else {
            half.push(ch);
        }
    }
    let collapsed = half.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out = collapsed
        .replace(" St.", " Street")
        .replace(" Rd.", " Road")
        .replace(" Ave.", " Avenue")
        .replace(" Blvd.", " Boulevard");
    // Standardize common Chinese municipality / province shorthand
    for (short, full) in [
        ("北京 ", "北京市"),
        ("上海 ", "上海市"),
        ("天津 ", "天津市"),
        ("重庆 ", "重庆市"),
        ("广东省 ", "广东省"),
        ("浙江省 ", "浙江省"),
        ("江苏省 ", "江苏省"),
    ] {
        if out.starts_with(short) {
            out = format!("{full}{}", &out[short.len()..]);
        }
    }
    out.trim().to_string()
}

impl ToolExecutor for GisNormalizeAddressTool {
    fn spec(&self) -> ToolSpec {
        gis_spec(
            "gis_normalize_address",
            "地址标准化",
            "标准化中英文地址字符串（全角转半角、空白规整、省市及街道简称规范化）",
            &["地址", "标准化", "address", "normalize"],
            vec![PortSpec::single("layer", ResourceKind::Vector)],
            vec![PortSpec::single("layer", ResourceKind::Vector)],
            json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["field"],
                "properties": {
                    "field": { "type": "string" },
                    "outputField": { "type": "string" }
                }
            }),
            Risk::L2,
            Effect::StagedWrite,
            &[],
            &[],
            RetryPolicy::IdempotentOnly,
        )
    }

    fn execute(&self, call: PreparedCall, ctx: &mut StepContext<'_>) -> Result<StagedOutcome, HarnessError> {
        ctx.check_cancelled()?;
        let src = require_input(&call, "layer")?;
        let mut fc = GeoFeatureCollection::load_file(&src.path)?;
        let field = call.call.params["field"].as_str().unwrap_or("address");
        let out_field = call
            .call
            .params
            .get("outputField")
            .and_then(Value::as_str)
            .unwrap_or(field);

        let mut normalized_count = 0u64;
        for f in &mut fc.features {
            if let Some(s) = f.properties.get(field).and_then(Value::as_str).map(String::from) {
                let norm = normalize_address_str(&s);
                f.properties.insert(out_field.to_string(), json!(norm));
                normalized_count += 1;
            }
        }

        ctx.write_staged_bytes("normalized_addresses.geojson", &fc.to_bytes()?)?;
        Ok(StagedOutcome {
            outputs: vec![out_item(
                "layer",
                ResourceKind::Vector,
                "normalized_addresses.geojson",
                json!({ "featureCount": fc.features.len(), "normalizedCount": normalized_count }),
            )],
            summary: format!("Normalized {normalized_count} address value(s) in field '{field}'"),
            warnings: vec![],
            diagnostics: json!({ "normalizedCount": normalized_count }),
            verification_passed: None,
        })
    }
}

/// 12. `gis_fuzzy_match`: Levenshtein/Jaccard fuzzy string matching between two layers/fields.
pub struct GisFuzzyMatchTool;

fn levenshtein_similarity(a: &str, b: &str) -> f64 {
    let ca: Vec<char> = a.to_lowercase().chars().collect();
    let cb: Vec<char> = b.to_lowercase().chars().collect();
    let max_len = ca.len().max(cb.len());
    if max_len == 0 {
        return 1.0;
    }
    let mut prev: Vec<usize> = (0..=cb.len()).collect();
    let mut curr = vec![0usize; cb.len() + 1];
    for (i, &ac) in ca.iter().enumerate() {
        curr[0] = i + 1;
        for (j, &bc) in cb.iter().enumerate() {
            let cost = usize::from(ac != bc);
            curr[j + 1] = (prev[j + 1] + 1).min(curr[j] + 1).min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    1.0 - (prev[cb.len()] as f64 / max_len as f64)
}

fn jaccard_bigram_similarity(a: &str, b: &str) -> f64 {
    let bigrams = |s: &str| -> BTreeSet<(char, char)> {
        let chars: Vec<char> = s.to_lowercase().chars().collect();
        if chars.len() < 2 {
            return chars.into_iter().map(|c| (c, '\0')).collect();
        }
        chars.windows(2).map(|w| (w[0], w[1])).collect()
    };
    let sa = bigrams(a);
    let sb = bigrams(b);
    let union = sa.union(&sb).count();
    if union == 0 {
        return 1.0;
    }
    sa.intersection(&sb).count() as f64 / union as f64
}

impl ToolExecutor for GisFuzzyMatchTool {
    fn spec(&self) -> ToolSpec {
        gis_spec(
            "gis_fuzzy_match",
            "属性模糊匹配",
            "基于 Levenshtein 或 Jaccard 相似度对两个图层的指定文本字段进行模糊匹配",
            &["模糊匹配", "相似度", "fuzzy", "levenshtein", "jaccard"],
            vec![
                PortSpec::single("left", ResourceKind::Vector),
                PortSpec::single("right", ResourceKind::Vector),
            ],
            vec![PortSpec::single("matches", ResourceKind::Table)],
            json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["leftField", "rightField"],
                "properties": {
                    "leftField": { "type": "string" },
                    "rightField": { "type": "string" },
                    "threshold": { "type": "number", "minimum": 0, "maximum": 1 },
                    "method": { "type": "string", "enum": ["levenshtein", "jaccard"] }
                }
            }),
            Risk::L1,
            Effect::StagedWrite,
            &[],
            &[],
            RetryPolicy::IdempotentOnly,
        )
    }

    fn execute(&self, call: PreparedCall, ctx: &mut StepContext<'_>) -> Result<StagedOutcome, HarnessError> {
        ctx.check_cancelled()?;
        let left_b = require_input(&call, "left")?;
        let right_b = require_input(&call, "right")?;
        let left_fc = GeoFeatureCollection::load_file(&left_b.path)?;
        let right_fc = GeoFeatureCollection::load_file(&right_b.path)?;
        let lf = call.call.params["leftField"].as_str().unwrap_or("name");
        let rf = call.call.params["rightField"].as_str().unwrap_or("name");
        let threshold = call.call.params.get("threshold").and_then(Value::as_f64).unwrap_or(0.7);
        let method = call.call.params.get("method").and_then(Value::as_str).unwrap_or("levenshtein");

        let mut matches = Vec::new();
        for (li, lfeat) in left_fc.features.iter().enumerate() {
            let Some(lv) = lfeat.properties.get(lf).and_then(Value::as_str) else { continue };
            for (ri, rfeat) in right_fc.features.iter().enumerate() {
                let Some(rv) = rfeat.properties.get(rf).and_then(Value::as_str) else { continue };
                let score = if method == "jaccard" {
                    jaccard_bigram_similarity(lv, rv)
                } else {
                    levenshtein_similarity(lv, rv)
                };
                if score >= threshold {
                    matches.push(json!({
                        "leftIndex": li,
                        "rightIndex": ri,
                        "leftValue": lv,
                        "rightValue": rv,
                        "score": score,
                    }));
                }
            }
        }

        let doc = json!({
            "method": method,
            "threshold": threshold,
            "matchCount": matches.len(),
            "matches": matches,
        });
        stage_json(ctx, "fuzzy_matches.json", &doc)?;

        Ok(StagedOutcome {
            outputs: vec![out_item(
                "matches",
                ResourceKind::Table,
                "fuzzy_matches.json",
                json!({ "matchCount": matches.len(), "method": method }),
            )],
            summary: format!("Found {} fuzzy match(es) via {method} (threshold >= {threshold})", matches.len()),
            warnings: vec![],
            diagnostics: doc,
            verification_passed: None,
        })
    }
}

/// 13. `gis_fill_missing_values`: fills null attributes with constant/mean/median, records filled count.
pub struct GisFillMissingValuesTool;

impl ToolExecutor for GisFillMissingValuesTool {
    fn spec(&self) -> ToolSpec {
        gis_spec(
            "gis_fill_missing_values",
            "缺失属性填充",
            "使用常量、均值或中位数填充指定字段中的空值，记录填充明细",
            &["缺失", "填充", "impute", "missing"],
            vec![PortSpec::single("layer", ResourceKind::Vector)],
            vec![
                PortSpec::single("layer", ResourceKind::Vector),
                PortSpec::single("issues", ResourceKind::IssueSet),
            ],
            json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["field", "strategy"],
                "properties": {
                    "field": { "type": "string" },
                    "strategy": { "type": "string", "enum": ["constant", "mean", "median"] },
                    "constantValue": {}
                }
            }),
            Risk::L2,
            Effect::StagedWrite,
            &[],
            &[],
            RetryPolicy::IdempotentOnly,
        )
    }

    fn execute(&self, call: PreparedCall, ctx: &mut StepContext<'_>) -> Result<StagedOutcome, HarnessError> {
        ctx.check_cancelled()?;
        let src = require_input(&call, "layer")?;
        let mut fc = GeoFeatureCollection::load_file(&src.path)?;
        let field = call.call.params["field"].as_str().unwrap_or("");
        let strategy = call.call.params["strategy"].as_str().unwrap_or("constant");

        let fill_val = match strategy {
            "constant" => call.call.params.get("constantValue").cloned().unwrap_or(Value::Null),
            "mean" | "median" => {
                let mut nums: Vec<f64> = fc
                    .features
                    .iter()
                    .filter_map(|f| f.properties.get(field).and_then(Value::as_f64))
                    .collect();
                if nums.is_empty() {
                    return Err(HarnessError::new(
                        ErrorCode::InvalidParams,
                        format!("No numeric values in field '{field}' to compute {strategy}"),
                    ));
                }
                if strategy == "mean" {
                    let mean = nums.iter().sum::<f64>() / nums.len() as f64;
                    json!(mean)
                } else {
                    nums.sort_by(|a, b| a.partial_cmp(b).unwrap_or(Ordering::Equal));
                    let mid = nums.len() / 2;
                    let med = if nums.len() % 2 == 1 {
                        nums[mid]
                    } else {
                        0.5 * (nums[mid - 1] + nums[mid])
                    };
                    json!(med)
                }
            }
            other => {
                return Err(HarnessError::new(
                    ErrorCode::InvalidParams,
                    format!("Unsupported fill strategy '{other}'"),
                ));
            }
        };

        let mut issues = Vec::new();
        for (idx, f) in fc.features.iter_mut().enumerate() {
            let is_missing = matches!(f.properties.get(field), None | Some(Value::Null));
            if is_missing {
                f.properties.insert(field.to_string(), fill_val.clone());
                issues.push(json!({
                    "featureIndex": idx,
                    "field": field,
                    "issueType": "missing_value_filled",
                    "filledWith": fill_val,
                }));
            }
        }

        ctx.write_staged_bytes("filled_values.geojson", &fc.to_bytes()?)?;
        let issue_doc = json!({
            "ruleVersion": 1,
            "field": field,
            "strategy": strategy,
            "filledCount": issues.len(),
            "issues": issues,
        });
        stage_json(ctx, "fill_issues.json", &issue_doc)?;

        Ok(StagedOutcome {
            outputs: vec![
                out_item(
                    "layer",
                    ResourceKind::Vector,
                    "filled_values.geojson",
                    json!({ "featureCount": fc.features.len(), "filledCount": issues.len() }),
                ),
                out_item(
                    "issues",
                    ResourceKind::IssueSet,
                    "fill_issues.json",
                    json!({ "filledCount": issues.len(), "issueCount": issues.len() }),
                ),
            ],
            summary: format!("Filled {} missing value(s) in '{field}' using {strategy}", issues.len()),
            warnings: vec![],
            diagnostics: issue_doc,
            verification_passed: None,
        })
    }
}

pub fn register_gis_pool_base_tools(registry: &mut ToolRegistry) -> Result<(), HarnessError> {
    // Cat 1 (remaining 6)
    registry.register(GisFixOverlapTool)?;
    registry.register(GisFixGapsTool)?;
    registry.register(GisRemoveSliversTool)?;
    registry.register(GisRemoveHolesTool)?;
    registry.register(GisCheckConnectivityTool)?;
    registry.register(GisCheckCoverageTool)?;
    // Cat 2 (remaining 7)
    registry.register(GisProfileAttributesTool)?;
    registry.register(GisStandardizeFieldsTool)?;
    registry.register(GisMapSchemaTool)?;
    registry.register(GisValidateAttributesTool)?;
    registry.register(GisNormalizeAddressTool)?;
    registry.register(GisFuzzyMatchTool)?;
    registry.register(GisFillMissingValuesTool)?;
    Ok(())
}
