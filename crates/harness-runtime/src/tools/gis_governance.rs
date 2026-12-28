//! T12: Spatial Governance Tools (#19–#23):
//! - #19 `gis_snap_geometry` (explicit ground tolerance & max displacement -> new copy + issues)
//! - #20 `gis_fix_dangles` (single unambiguous target repair; multi-target reported in issues)
//! - #21 `gis_compare_layers` (primary-key pairing, duplicate/null keys flagged as ambiguity)
//! - #22 `gis_detect_changes` (added, deleted, geometry_changed, attribute_changed, both_changed)
//! - #23 `gis_repair_encoding` (new copy only; preserves uncertain/lossy values + issues)

use std::collections::{BTreeMap, BTreeSet};
use std::fs;

use harness_core::{
    Completeness, Effect, ErrorCode, HarnessError, Permission, PortSpec, ResourceKind, RetryPolicy,
    Risk, TaskMode, ToolKind, ToolName, ToolSpec,
};
use serde_json::{json, Value};

use crate::registry::{PreparedCall, StagedOutcome, StagedOutput, StepContext, ToolExecutor, ToolRegistry};
use crate::tools::gis_geom::{
    dist, extract_all_coords, extract_linestrings, GeoFeature, GeoFeatureCollection,
};

/// Tool #19: `gis_snap_geometry`
pub struct GisSnapGeometryTool;

impl ToolExecutor for GisSnapGeometryTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("gis_snap_geometry").unwrap(),
            tool_version: 1,
            kind: ToolKind::Data,
            title: "几何捕捉对齐".into(),
            description: "在明确地面容差与最大位移上限内将源图层顶点捕捉到参考图层，生成独立副本与问题集".into(),
            keywords: vec!["捕捉".into(), "对齐".into(), "snap".into()],
            modes: [TaskMode::Spatial, TaskMode::Hybrid].into_iter().collect(),
            inputs: vec![
                PortSpec::single("source", ResourceKind::Vector),
                PortSpec::single("reference", ResourceKind::Vector),
            ],
            outputs: vec![
                PortSpec::single("layer", ResourceKind::Vector),
                PortSpec::single("issues", ResourceKind::IssueSet),
            ],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["tolerance"],
                "properties": {
                    "tolerance": { "type": "number", "minimum": 0 },
                    "unit": { "type": "string", "enum": ["meter", "degree"] },
                    "maxDisplacement": { "type": "number", "minimum": 0 }
                }
            }),
            min_risk: Risk::L2,
            permissions: [Permission::WorkspaceRead, Permission::WorkspaceStage]
                .into_iter()
                .collect(),
            effect: Effect::StagedWrite,
            features: ["gis".to_string()].into_iter().collect(),
            retry: RetryPolicy::IdempotentOnly,
        }
    }

    fn execute(
        &self,
        call: PreparedCall,
        ctx: &mut StepContext<'_>,
    ) -> Result<StagedOutcome, HarnessError> {
        ctx.check_cancelled()?;
        let src_b = call
            .input_bindings
            .get("source")
            .and_then(|v| v.first())
            .ok_or_else(|| HarnessError::new(ErrorCode::PortMissing, "Missing 'source'"))?;
        let ref_b = call
            .input_bindings
            .get("reference")
            .and_then(|v| v.first())
            .ok_or_else(|| HarnessError::new(ErrorCode::PortMissing, "Missing 'reference'"))?;

        let mut src_fc = GeoFeatureCollection::load_file(&src_b.path)?;
        let ref_fc = GeoFeatureCollection::load_file(&ref_b.path)?;
        let tol = call.call.params["tolerance"].as_f64().unwrap_or(0.0);
        let max_disp = call
            .call
            .params
            .get("maxDisplacement")
            .and_then(Value::as_f64)
            .unwrap_or(tol);

        let mut ref_pts: Vec<[f64; 2]> = Vec::new();
        for rf in &ref_fc.features {
            if let Some(g) = &rf.geometry {
                ref_pts.extend(extract_all_coords(g));
            }
        }

        let mut snapped_vertices = 0u64;
        let mut max_observed_disp = 0.0f64;
        let mut issues = Vec::new();

        for (idx, f) in src_fc.features.iter_mut().enumerate() {
            let fid = f.id.clone().unwrap_or_else(|| json!(idx + 1));
            if let Some(g) = &mut f.geometry {
                snap_coords_value(
                    g,
                    &ref_pts,
                    tol,
                    max_disp,
                    &fid,
                    &mut snapped_vertices,
                    &mut max_observed_disp,
                    &mut issues,
                );
            }
        }

        ctx.write_staged_bytes("snapped.geojson", &src_fc.to_bytes()?)?;
        let issue_doc = json!({
            "ruleVersion": 1,
            "tolerance": tol,
            "maxDisplacement": max_disp,
            "maxObservedDisplacement": max_observed_disp,
            "snappedVertices": snapped_vertices,
            "issueCount": issues.len(),
            "issues": issues,
        });
        ctx.write_staged_bytes("snap_issues.json", &serde_json::to_vec_pretty(&issue_doc).unwrap())?;

        Ok(StagedOutcome {
            outputs: vec![
                StagedOutput {
                    port: "layer".into(),
                    kind: ResourceKind::Vector,
                    label: "snapped.geojson".into(),
                    relative_path: "snapped.geojson".into(),
                    completeness: Completeness::Full,
                    metadata: json!({
                        "featureCount": src_fc.features.len(),
                        "snappedVertices": snapped_vertices,
                        "maxObservedDisplacement": max_observed_disp,
                    }),
                },
                StagedOutput {
                    port: "issues".into(),
                    kind: ResourceKind::IssueSet,
                    label: "snap_issues.json".into(),
                    relative_path: "snap_issues.json".into(),
                    completeness: Completeness::Full,
                    metadata: json!({ "issueCount": issues.len() }),
                },
            ],
            summary: format!("Snapped {snapped_vertices} vertices (max displacement {max_observed_disp:.6}, {} issue(s))", issues.len()),
            warnings: vec![],
            diagnostics: issue_doc,
            verification_passed: None,
        })
    }
}

#[allow(clippy::too_many_arguments)]
fn snap_coords_value(
    v: &mut Value,
    ref_pts: &[[f64; 2]],
    tol: f64,
    max_disp: f64,
    fid: &Value,
    snapped: &mut u64,
    max_observed: &mut f64,
    issues: &mut Vec<Value>,
) {
    if let Some(obj) = v.as_object_mut() {
        if let Some(coords) = obj.get_mut("coordinates") {
            snap_coords_value(coords, ref_pts, tol, max_disp, fid, snapped, max_observed, issues);
        }
        return;
    }
    if let Some(arr) = v.as_array_mut() {
        if arr.len() >= 2 && arr[0].is_number() && arr[1].is_number() {
            if let (Some(x), Some(y)) = (arr[0].as_f64(), arr[1].as_f64()) {
                let pt = [x, y];
                let mut candidates: Vec<(f64, [f64; 2])> = ref_pts
                    .iter()
                    .filter_map(|rp| {
                        let d = dist(pt, *rp);
                        if d > 1e-12 && d <= tol {
                            Some((d, *rp))
                        } else {
                            None
                        }
                    })
                    .collect();
                candidates.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
                if let Some((best_d, best_pt)) = candidates.first().copied() {
                    // Check ambiguity: two distinct targets equidistant within 1e-9
                    let ambiguous = candidates.len() >= 2
                        && (candidates[1].0 - best_d).abs() < 1e-9
                        && dist(candidates[1].1, best_pt) > 1e-9;
                    if ambiguous {
                        issues.push(json!({
                            "sourceId": fid,
                            "issueType": "snap_ambiguous",
                            "location": pt,
                            "evidence": "Multiple equidistant snap targets found; skipped",
                        }));
                    } else if best_d > max_disp {
                        issues.push(json!({
                            "sourceId": fid,
                            "issueType": "snap_displacement_exceeded",
                            "location": pt,
                            "displacement": best_d,
                            "evidence": format!("Displacement {best_d} exceeds maxDisplacement {max_disp}"),
                        }));
                    } else {
                        arr[0] = json!(best_pt[0]);
                        arr[1] = json!(best_pt[1]);
                        *snapped += 1;
                        if best_d > *max_observed {
                            *max_observed = best_d;
                        }
                    }
                }
            }
            return;
        }
        for item in arr.iter_mut() {
            snap_coords_value(item, ref_pts, tol, max_disp, fid, snapped, max_observed, issues);
        }
    }
}

/// Tool #20: `gis_fix_dangles`
pub struct GisFixDanglesTool;

impl ToolExecutor for GisFixDanglesTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("gis_fix_dangles").unwrap(),
            tool_version: 1,
            kind: ToolKind::Data,
            title: "修复线悬挂点".into(),
            description: "在容差内自动连接唯一明确目标的线悬挂端点，多目标歧义仅记录问题集不自动连线".into(),
            keywords: vec!["悬挂".into(), "修复".into(), "dangles".into()],
            modes: [TaskMode::Spatial, TaskMode::Hybrid].into_iter().collect(),
            inputs: vec![
                PortSpec::single("lines", ResourceKind::Vector),
                PortSpec::optional("issues", ResourceKind::IssueSet),
            ],
            outputs: vec![
                PortSpec::single("layer", ResourceKind::Vector),
                PortSpec::single("issues", ResourceKind::IssueSet),
            ],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["tolerance"],
                "properties": {
                    "tolerance": { "type": "number", "minimum": 0 }
                }
            }),
            min_risk: Risk::L2,
            permissions: [Permission::WorkspaceRead, Permission::WorkspaceStage]
                .into_iter()
                .collect(),
            effect: Effect::StagedWrite,
            features: ["gis".to_string()].into_iter().collect(),
            retry: RetryPolicy::IdempotentOnly,
        }
    }

    fn execute(
        &self,
        call: PreparedCall,
        ctx: &mut StepContext<'_>,
    ) -> Result<StagedOutcome, HarnessError> {
        ctx.check_cancelled()?;
        let lines_b = call
            .input_bindings
            .get("lines")
            .and_then(|v| v.first())
            .ok_or_else(|| HarnessError::new(ErrorCode::PortMissing, "Missing 'lines'"))?;

        let mut fc = GeoFeatureCollection::load_file(&lines_b.path)?;
        let tol = call.call.params["tolerance"].as_f64().unwrap_or(0.0);

        // Collect all endpoints of all lines
        let mut all_endpoints: Vec<(usize, [f64; 2])> = Vec::new();
        for (idx, f) in fc.features.iter().enumerate() {
            if let Some(g) = &f.geometry {
                for line in extract_linestrings(g) {
                    if line.len() >= 2 {
                        all_endpoints.push((idx, line[0]));
                        all_endpoints.push((idx, *line.last().unwrap()));
                    }
                }
            }
        }

        let mut fixed_count = 0u64;
        let mut issues = Vec::new();

        for (idx, f) in fc.features.iter_mut().enumerate() {
            let fid = f.id.clone().unwrap_or_else(|| json!(idx + 1));
            let Some(g) = &mut f.geometry else { continue };
            if g.get("type").and_then(Value::as_str) != Some("LineString") {
                continue;
            }
            let Some(coords) = g.get_mut("coordinates").and_then(Value::as_array_mut) else {
                continue;
            };
            if coords.len() < 2 {
                continue;
            }

            let end_indices = [0usize, coords.len() - 1];
            for end_idx in end_indices {
                let pt = match (
                    coords[end_idx].get(0).and_then(Value::as_f64),
                    coords[end_idx].get(1).and_then(Value::as_f64),
                ) {
                    (Some(x), Some(y)) => [x, y],
                    _ => continue,
                };

                // Already connected?
                let already_connected = all_endpoints
                    .iter()
                    .any(|(oi, op)| *oi != idx && dist(pt, *op) <= 1e-12);
                if already_connected {
                    continue;
                }

                // Candidate targets within tolerance
                let targets: Vec<[f64; 2]> = all_endpoints
                    .iter()
                    .filter_map(|(oi, op)| {
                        if *oi != idx {
                            let d = dist(pt, *op);
                            if d > 1e-12 && d <= tol {
                                return Some(*op);
                            }
                        }
                        None
                    })
                    .collect();

                if targets.len() == 1 {
                    coords[end_idx] = json!([targets[0][0], targets[0][1]]);
                    fixed_count += 1;
                } else if targets.len() > 1 {
                    issues.push(json!({
                        "sourceId": fid,
                        "issueType": "dangle_ambiguous_targets",
                        "location": pt,
                        "candidateCount": targets.len(),
                        "evidence": "Multiple valid snap targets within tolerance; not auto-connected",
                    }));
                }
            }
        }

        ctx.write_staged_bytes("dangles_fixed.geojson", &fc.to_bytes()?)?;
        let issue_doc = json!({
            "ruleVersion": 1,
            "fixedCount": fixed_count,
            "issueCount": issues.len(),
            "issues": issues,
        });
        ctx.write_staged_bytes("dangle_issues.json", &serde_json::to_vec_pretty(&issue_doc).unwrap())?;

        Ok(StagedOutcome {
            outputs: vec![
                StagedOutput {
                    port: "layer".into(),
                    kind: ResourceKind::Vector,
                    label: "dangles_fixed.geojson".into(),
                    relative_path: "dangles_fixed.geojson".into(),
                    completeness: Completeness::Full,
                    metadata: json!({
                        "featureCount": fc.features.len(),
                        "fixedCount": fixed_count,
                    }),
                },
                StagedOutput {
                    port: "issues".into(),
                    kind: ResourceKind::IssueSet,
                    label: "dangle_issues.json".into(),
                    relative_path: "dangle_issues.json".into(),
                    completeness: Completeness::Full,
                    metadata: json!({ "issueCount": issues.len() }),
                },
            ],
            summary: format!("Fixed {fixed_count} unambiguous dangle(s); {} ambiguous issue(s) reported", issues.len()),
            warnings: vec![],
            diagnostics: issue_doc,
            verification_passed: None,
        })
    }
}

/// Tool #21: `gis_compare_layers`
pub struct GisCompareLayersTool;

impl ToolExecutor for GisCompareLayersTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("gis_compare_layers").unwrap(),
            tool_version: 1,
            kind: ToolKind::Data,
            title: "图层要素配对比较".into(),
            description: "按主键对前后两个图层进行确定性配对，重复键与空键单列为歧义问题集".into(),
            keywords: vec!["对比".into(), "配对".into(), "compare".into()],
            modes: [TaskMode::Spatial, TaskMode::Hybrid].into_iter().collect(),
            inputs: vec![
                PortSpec::single("before", ResourceKind::Vector),
                PortSpec::single("after", ResourceKind::Vector),
            ],
            outputs: vec![
                PortSpec::single("pairs", ResourceKind::Table),
                PortSpec::single("issues", ResourceKind::IssueSet),
            ],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["keyField"],
                "properties": {
                    "keyField": { "type": "string" }
                }
            }),
            min_risk: Risk::L2,
            permissions: [Permission::WorkspaceRead, Permission::WorkspaceStage]
                .into_iter()
                .collect(),
            effect: Effect::StagedWrite,
            features: ["gis".to_string()].into_iter().collect(),
            retry: RetryPolicy::IdempotentOnly,
        }
    }

    fn execute(
        &self,
        call: PreparedCall,
        ctx: &mut StepContext<'_>,
    ) -> Result<StagedOutcome, HarnessError> {
        ctx.check_cancelled()?;
        let before_b = call.input_bindings.get("before").and_then(|v| v.first()).unwrap();
        let after_b = call.input_bindings.get("after").and_then(|v| v.first()).unwrap();
        let key_field = call.call.params["keyField"].as_str().unwrap_or("id");

        let before_fc = GeoFeatureCollection::load_file(&before_b.path)?;
        let after_fc = GeoFeatureCollection::load_file(&after_b.path)?;

        let mut issues = Vec::new();
        let before_map = index_features_by_key(&before_fc.features, key_field, "before", &mut issues);
        let after_map = index_features_by_key(&after_fc.features, key_field, "after", &mut issues);

        let all_keys: BTreeSet<String> = before_map
            .keys()
            .chain(after_map.keys())
            .cloned()
            .collect();

        let mut pairs = Vec::new();
        for k in all_keys {
            let b_idx = before_map.get(&k).copied();
            let a_idx = after_map.get(&k).copied();
            let status = match (b_idx, a_idx) {
                (Some(_), Some(_)) => "matched",
                (Some(_), None) => "deleted",
                (None, Some(_)) => "added",
                (None, None) => unreachable!(),
            };
            pairs.push(json!({
                "key": k,
                "beforeIndex": b_idx,
                "afterIndex": a_idx,
                "status": status,
            }));
        }

        let pairs_doc = json!({ "keyField": key_field, "pairCount": pairs.len(), "pairs": pairs });
        ctx.write_staged_bytes("layer_pairs.json", &serde_json::to_vec_pretty(&pairs_doc).unwrap())?;
        let issues_doc = json!({ "ruleVersion": 1, "issueCount": issues.len(), "issues": issues });
        ctx.write_staged_bytes("compare_issues.json", &serde_json::to_vec_pretty(&issues_doc).unwrap())?;

        Ok(StagedOutcome {
            outputs: vec![
                StagedOutput {
                    port: "pairs".into(),
                    kind: ResourceKind::Table,
                    label: "layer_pairs.json".into(),
                    relative_path: "layer_pairs.json".into(),
                    completeness: Completeness::Full,
                    metadata: json!({ "pairCount": pairs.len(), "keyField": key_field }),
                },
                StagedOutput {
                    port: "issues".into(),
                    kind: ResourceKind::IssueSet,
                    label: "compare_issues.json".into(),
                    relative_path: "compare_issues.json".into(),
                    completeness: Completeness::Full,
                    metadata: json!({ "issueCount": issues.len() }),
                },
            ],
            summary: format!("Compared layers by '{key_field}': {} pairs, {} ambiguity issue(s)", pairs.len(), issues.len()),
            warnings: vec![],
            diagnostics: json!({ "pairCount": pairs.len(), "issueCount": issues.len() }),
            verification_passed: None,
        })
    }
}

/// Tool #22: `gis_detect_changes`
pub struct GisDetectChangesTool;

impl ToolExecutor for GisDetectChangesTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("gis_detect_changes").unwrap(),
            tool_version: 1,
            kind: ToolKind::Data,
            title: "空间变化检测".into(),
            description: "检测前后图层的新增、删除、几何位置变化与属性变化（允许同一要素同时发生两类修改）".into(),
            keywords: vec!["变化检测".into(), "变更".into(), "change".into()],
            modes: [TaskMode::Spatial, TaskMode::Hybrid].into_iter().collect(),
            inputs: vec![
                PortSpec::single("before", ResourceKind::Vector),
                PortSpec::single("after", ResourceKind::Vector),
            ],
            outputs: vec![
                PortSpec::single("changes", ResourceKind::Vector),
                PortSpec::single("details", ResourceKind::Table),
            ],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["keyField"],
                "properties": {
                    "keyField": { "type": "string" },
                    "geometryTolerance": { "type": "number", "minimum": 0 }
                }
            }),
            min_risk: Risk::L2,
            permissions: [Permission::WorkspaceRead, Permission::WorkspaceStage]
                .into_iter()
                .collect(),
            effect: Effect::StagedWrite,
            features: ["gis".to_string()].into_iter().collect(),
            retry: RetryPolicy::IdempotentOnly,
        }
    }

    fn execute(
        &self,
        call: PreparedCall,
        ctx: &mut StepContext<'_>,
    ) -> Result<StagedOutcome, HarnessError> {
        ctx.check_cancelled()?;
        let before_b = call.input_bindings.get("before").and_then(|v| v.first()).unwrap();
        let after_b = call.input_bindings.get("after").and_then(|v| v.first()).unwrap();
        let key_field = call.call.params["keyField"].as_str().unwrap_or("id");
        let geom_tol = call
            .call
            .params
            .get("geometryTolerance")
            .and_then(Value::as_f64)
            .unwrap_or(1e-6);

        let before_fc = GeoFeatureCollection::load_file(&before_b.path)?;
        let after_fc = GeoFeatureCollection::load_file(&after_b.path)?;
        if before_fc.crs != after_fc.crs {
            return Err(HarnessError::new(
                ErrorCode::InvalidParams,
                format!(
                    "CRS mismatch between before ({:?}) and after ({:?})",
                    before_fc.crs, after_fc.crs
                ),
            ));
        }

        let mut dummy_issues = Vec::new();
        let before_map = index_features_by_key(&before_fc.features, key_field, "before", &mut dummy_issues);
        let after_map = index_features_by_key(&after_fc.features, key_field, "after", &mut dummy_issues);
        let all_keys: BTreeSet<String> = before_map.keys().chain(after_map.keys()).cloned().collect();

        let mut change_features = Vec::new();
        let mut details = Vec::new();
        let (mut added, mut deleted, mut geom_changed, mut attr_changed, mut unchanged) = (0u64, 0u64, 0u64, 0u64, 0u64);

        for k in all_keys {
            match (before_map.get(&k), after_map.get(&k)) {
                (None, Some(&ai)) => {
                    added += 1;
                    let mut f = after_fc.features[ai].clone();
                    f.properties.insert("__changeType".into(), json!("added"));
                    change_features.push(f);
                    details.push(json!({ "key": k, "changeType": "added" }));
                }
                (Some(&bi), None) => {
                    deleted += 1;
                    let mut f = before_fc.features[bi].clone();
                    f.properties.insert("__changeType".into(), json!("deleted"));
                    change_features.push(f);
                    details.push(json!({ "key": k, "changeType": "deleted" }));
                }
                (Some(&bi), Some(&ai)) => {
                    let bf = &before_fc.features[bi];
                    let af = &after_fc.features[ai];
                    let g_diff = !geometries_within_tolerance(&bf.geometry, &af.geometry, geom_tol);
                    let a_diff = bf.properties != af.properties;
                    if g_diff {
                        geom_changed += 1;
                    }
                    if a_diff {
                        attr_changed += 1;
                    }
                    if !g_diff && !a_diff {
                        unchanged += 1;
                    } else {
                        let ctype = match (g_diff, a_diff) {
                            (true, true) => "geometry_and_attribute_changed",
                            (true, false) => "geometry_changed",
                            (false, true) => "attribute_changed",
                            _ => unreachable!(),
                        };
                        let mut f = af.clone();
                        f.properties.insert("__changeType".into(), json!(ctype));
                        change_features.push(f);
                        details.push(json!({
                            "key": k,
                            "changeType": ctype,
                            "geometryChanged": g_diff,
                            "attributeChanged": a_diff,
                        }));
                    }
                }
                (None, None) => {}
            }
        }

        let out_fc = GeoFeatureCollection::new(after_fc.crs.clone(), change_features);
        ctx.write_staged_bytes("changes.geojson", &out_fc.to_bytes()?)?;
        let summary_doc = json!({
            "added": added,
            "deleted": deleted,
            "geometryChanged": geom_changed,
            "attributeChanged": attr_changed,
            "unchanged": unchanged,
            "details": details,
        });
        ctx.write_staged_bytes("change_details.json", &serde_json::to_vec_pretty(&summary_doc).unwrap())?;

        Ok(StagedOutcome {
            outputs: vec![
                StagedOutput {
                    port: "changes".into(),
                    kind: ResourceKind::Vector,
                    label: "changes.geojson".into(),
                    relative_path: "changes.geojson".into(),
                    completeness: Completeness::Full,
                    metadata: json!({
                        "featureCount": out_fc.features.len(),
                        "added": added,
                        "deleted": deleted,
                        "geometryChanged": geom_changed,
                        "attributeChanged": attr_changed,
                    }),
                },
                StagedOutput {
                    port: "details".into(),
                    kind: ResourceKind::Table,
                    label: "change_details.json".into(),
                    relative_path: "change_details.json".into(),
                    completeness: Completeness::Full,
                    metadata: json!({
                        "added": added,
                        "deleted": deleted,
                        "geometryChanged": geom_changed,
                        "attributeChanged": attr_changed,
                        "unchanged": unchanged,
                    }),
                },
            ],
            summary: format!("Detected changes: +{added}, -{deleted}, geom={geom_changed}, attr={attr_changed}, unchanged={unchanged}"),
            warnings: vec![],
            diagnostics: summary_doc,
            verification_passed: None,
        })
    }
}

/// Tool #23: `gis_repair_encoding`
pub struct GisRepairEncodingTool;

impl ToolExecutor for GisRepairEncodingTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("gis_repair_encoding").unwrap(),
            tool_version: 1,
            kind: ToolKind::Data,
            title: "编码修复（独立副本）".into(),
            description: "检测并修复文本/矢量文件编码，仅写入确定值到新副本，保留不确定/有损字节并输出诊断".into(),
            keywords: vec!["编码".into(), "乱码".into(), "encoding".into(), "repair".into()],
            modes: [TaskMode::Spatial, TaskMode::General, TaskMode::Hybrid]
                .into_iter()
                .collect(),
            inputs: vec![PortSpec::many(
                "source",
                [ResourceKind::Vector, ResourceKind::File],
                1,
                1,
            )],
            outputs: vec![
                PortSpec::single("repaired", ResourceKind::File),
                PortSpec::single("issues", ResourceKind::IssueSet),
            ],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "strategy": { "type": "string", "enum": ["utf8-bom-strip", "strict-validate"] }
                }
            }),
            min_risk: Risk::L2,
            permissions: [Permission::WorkspaceRead, Permission::WorkspaceStage]
                .into_iter()
                .collect(),
            effect: Effect::StagedWrite,
            features: BTreeSet::new(),
            retry: RetryPolicy::IdempotentOnly,
        }
    }

    fn execute(
        &self,
        call: PreparedCall,
        ctx: &mut StepContext<'_>,
    ) -> Result<StagedOutcome, HarnessError> {
        ctx.check_cancelled()?;
        let src = call.input_bindings.get("source").and_then(|v| v.first()).unwrap();
        let raw_bytes = fs::read(&src.path).map_err(|e| {
            HarnessError::new(ErrorCode::NotFound, format!("Read source failed: {e}"))
        })?;

        let mut issues = Vec::new();
        let mut repaired_bytes = raw_bytes.clone();
        let mut bom_stripped = false;

        if repaired_bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
            repaired_bytes = repaired_bytes[3..].to_vec();
            bom_stripped = true;
        }

        // Check for invalid UTF-8 or replacement character U+FFFD (physical damage guardrail).
        // Never overwrite uncertain/lossy bytes with guesses!
        match std::str::from_utf8(&repaired_bytes) {
            Ok(text) => {
                let fffd_count = text.chars().filter(|&c| c == '\u{FFFD}').count();
                if fffd_count > 0 {
                    issues.push(json!({
                        "issueType": "lossy_replacement_char",
                        "count": fffd_count,
                        "evidence": "Source already contains U+FFFD replacement characters; original values preserved",
                    }));
                }
            }
            Err(e) => {
                issues.push(json!({
                    "issueType": "invalid_utf8_sequence",
                    "validUpTo": e.valid_up_to(),
                    "evidence": "Non-UTF-8 byte sequence detected; preserved raw bytes in copy without guessing",
                }));
            }
        }

        let out_name = format!("repaired_{}", src.label.replace(['/', '\\'], "_"));
        ctx.write_staged_bytes(&out_name, &repaired_bytes)?;
        let issue_doc = json!({
            "ruleVersion": 1,
            "bomStripped": bom_stripped,
            "issueCount": issues.len(),
            "issues": issues,
        });
        ctx.write_staged_bytes("encoding_issues.json", &serde_json::to_vec_pretty(&issue_doc).unwrap())?;

        Ok(StagedOutcome {
            outputs: vec![
                StagedOutput {
                    port: "repaired".into(),
                    kind: ResourceKind::File,
                    label: out_name.clone(),
                    relative_path: out_name,
                    completeness: Completeness::Full,
                    metadata: json!({
                        "bomStripped": bom_stripped,
                        "sizeBytes": repaired_bytes.len(),
                        "issueCount": issues.len(),
                    }),
                },
                StagedOutput {
                    port: "issues".into(),
                    kind: ResourceKind::IssueSet,
                    label: "encoding_issues.json".into(),
                    relative_path: "encoding_issues.json".into(),
                    completeness: Completeness::Full,
                    metadata: json!({ "issueCount": issues.len() }),
                },
            ],
            summary: format!("Encoding repair copy created (bomStripped={bom_stripped}, {} issue(s))", issues.len()),
            warnings: vec![],
            diagnostics: issue_doc,
            verification_passed: None,
        })
    }
}

fn index_features_by_key(
    features: &[GeoFeature],
    key_field: &str,
    side: &str,
    issues: &mut Vec<Value>,
) -> BTreeMap<String, usize> {
    let mut counts: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (idx, f) in features.iter().enumerate() {
        let key_opt = f.properties.get(key_field).and_then(|v| match v {
            Value::Null => None,
            Value::String(s) if s.is_empty() => None,
            Value::String(s) => Some(s.clone()),
            other => Some(other.to_string()),
        });
        match key_opt {
            None => {
                issues.push(json!({
                    "side": side,
                    "featureIndex": idx,
                    "issueType": "null_key",
                    "evidence": format!("Missing key field '{key_field}'"),
                }));
            }
            Some(k) => counts.entry(k).or_default().push(idx),
        }
    }
    let mut unique = BTreeMap::new();
    for (k, idxs) in counts {
        if idxs.len() > 1 {
            issues.push(json!({
                "side": side,
                "key": k,
                "indices": idxs,
                "issueType": "duplicate_key",
                "evidence": format!("Duplicate key '{k}' on {side} side"),
            }));
        } else {
            unique.insert(k, idxs[0]);
        }
    }
    unique
}

fn geometries_within_tolerance(a: &Option<Value>, b: &Option<Value>, tol: f64) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(ga), Some(gb)) => {
            if ga.get("type") != gb.get("type") {
                return false;
            }
            let pa = extract_all_coords(ga);
            let pb = extract_all_coords(gb);
            if pa.len() != pb.len() {
                return false;
            }
            pa.iter().zip(pb.iter()).all(|(p1, p2)| dist(*p1, *p2) <= tol)
        }
        _ => false,
    }
}

pub fn register_gis_governance_tools(registry: &mut ToolRegistry) -> Result<(), HarnessError> {
    registry.register(GisSnapGeometryTool)?;
    registry.register(GisFixDanglesTool)?;
    registry.register(GisCompareLayersTool)?;
    registry.register(GisDetectChangesTool)?;
    registry.register(GisRepairEncodingTool)?;
    Ok(())
}
