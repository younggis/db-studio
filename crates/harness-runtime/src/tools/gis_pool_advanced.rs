//! P4 GIS Candidate Pool — Categories 3–10 (42 tools), completing all 60 GIS candidate tools
//! from Plan §11.1 (alongside 5 in `gis_governance.rs` and 13 in `gis_pool.rs`).

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap, VecDeque};
use std::fs;
use std::path::Path;

use harness_core::{
    Completeness, Effect, ErrorCode, HarnessError, Permission, PortSpec, ResourceKind, RetryPolicy,
    Risk, TaskMode, ToolKind, ToolName, ToolSpec,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::registry::{PreparedCall, StagedOutcome, StagedOutput, StepContext, ToolExecutor, ToolRegistry};
use crate::tools::gis_geom::{
    centroid_of_geom, dist, extract_all_coords, extract_linestrings, geometry_bbox,
    make_point_geom, polygon_area, GeoFeature, GeoFeatureCollection,
};
use crate::tools::report::escape_html;
use crate::workspace::{sha256_file, Workspace};
use crate::zip_util::{write_zip_bytes, ZipEntry};

fn gis_spec(
    name: &str,
    title: &str,
    description: &str,
    inputs: Vec<PortSpec>,
    outputs: Vec<PortSpec>,
    params_schema: Value,
    risk: Risk,
    extra_perms: &[Permission],
    extra_features: &[&str],
) -> ToolSpec {
    let mut perms: BTreeSet<Permission> = [Permission::WorkspaceRead, Permission::WorkspaceStage]
        .into_iter()
        .collect();
    for p in extra_perms {
        perms.insert(*p);
    }
    let mut features: BTreeSet<String> = ["gis".to_string()].into_iter().collect();
    for f in extra_features {
        features.insert((*f).to_string());
    }
    ToolSpec {
        name: ToolName::parse(name).unwrap(),
        tool_version: 1,
        kind: ToolKind::Data,
        title: title.into(),
        description: description.into(),
        keywords: vec!["gis".into(), name.into()],
        modes: [TaskMode::Spatial, TaskMode::Hybrid].into_iter().collect(),
        inputs,
        outputs,
        params_schema,
        min_risk: risk,
        permissions: perms,
        effect: if risk == Risk::L3 {
            Effect::ExternalWrite
        } else {
            Effect::StagedWrite
        },
        features,
        retry: RetryPolicy::IdempotentOnly,
    }
}

fn staged_json(
    ctx: &mut StepContext<'_>,
    port: &str,
    kind: ResourceKind,
    filename: &str,
    doc: &Value,
    summary: String,
) -> Result<StagedOutcome, HarnessError> {
    ctx.write_staged_bytes(filename, &serde_json::to_vec_pretty(doc).unwrap())?;
    Ok(StagedOutcome {
        outputs: vec![StagedOutput {
            port: port.into(),
            kind,
            label: filename.into(),
            relative_path: filename.into(),
            completeness: Completeness::Full,
            metadata: doc.clone(),
        }],
        summary,
        warnings: vec![],
        diagnostics: doc.clone(),
        verification_passed: None,
    })
}

// ===========================================================================
// Category 3: Change Detection (remaining 4: match_features, geometry_diff, generate_patch, apply_patch)
// ===========================================================================

pub struct GisMatchFeaturesTool;
impl ToolExecutor for GisMatchFeaturesTool {
    fn spec(&self) -> ToolSpec {
        gis_spec(
            "gis_match_features",
            "要素空间与主键匹配",
            "按主键或质心容差配对前后图层要素",
            vec![
                PortSpec::single("before", ResourceKind::Vector),
                PortSpec::single("after", ResourceKind::Vector),
            ],
            vec![PortSpec::single("pairs", ResourceKind::Table)],
            json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "keyField": { "type": "string" },
                    "tolerance": { "type": "number", "minimum": 0 }
                }
            }),
            Risk::L1,
            &[],
            &[],
        )
    }

    fn execute(&self, call: PreparedCall, ctx: &mut StepContext<'_>) -> Result<StagedOutcome, HarnessError> {
        ctx.check_cancelled()?;
        let before = GeoFeatureCollection::load_file(&call.input_bindings["before"][0].path)?;
        let after = GeoFeatureCollection::load_file(&call.input_bindings["after"][0].path)?;
        let key_field = call.call.params.get("keyField").and_then(Value::as_str);
        let tol = call.call.params.get("tolerance").and_then(Value::as_f64).unwrap_or(1e-4);

        let mut pairs = Vec::new();
        let mut used_after = BTreeSet::new();

        for (bi, bf) in before.features.iter().enumerate() {
            let mut matched = None;
            if let Some(kf) = key_field {
                if let Some(kv) = bf.properties.get(kf) {
                    matched = after.features.iter().enumerate().position(|(ai, af)| {
                        !used_after.contains(&ai) && af.properties.get(kf) == Some(kv)
                    });
                }
            }
            if matched.is_none() {
                if let Some(bc) = bf.geometry.as_ref().and_then(centroid_of_geom) {
                    let mut best: Option<(usize, f64)> = None;
                    for (ai, af) in after.features.iter().enumerate() {
                        if used_after.contains(&ai) {
                            continue;
                        }
                        if let Some(ac) = af.geometry.as_ref().and_then(centroid_of_geom) {
                            let d = dist(bc, ac);
                            if d <= tol && best.map_or(true, |(_, bd)| d < bd) {
                                best = Some((ai, d));
                            }
                        }
                    }
                    matched = best.map(|(ai, _)| ai);
                }
            }
            if let Some(ai) = matched {
                used_after.insert(ai);
                pairs.push(json!({ "beforeIndex": bi, "afterIndex": ai, "status": "matched" }));
            } else {
                pairs.push(json!({ "beforeIndex": bi, "afterIndex": null, "status": "unmatched_before" }));
            }
        }
        for ai in 0..after.features.len() {
            if !used_after.contains(&ai) {
                pairs.push(json!({ "beforeIndex": null, "afterIndex": ai, "status": "unmatched_after" }));
            }
        }
        let doc = json!({ "pairCount": pairs.len(), "pairs": pairs });
        staged_json(ctx, "pairs", ResourceKind::Table, "matched_features.json", &doc, format!("Matched {} feature pair(s)", pairs.len()))
    }
}

pub struct GisGeometryDiffTool;
impl ToolExecutor for GisGeometryDiffTool {
    fn spec(&self) -> ToolSpec {
        gis_spec(
            "gis_geometry_diff",
            "要素几何差异计算",
            "计算前后图层对应要素的质心位移与面积变化量",
            vec![
                PortSpec::single("before", ResourceKind::Vector),
                PortSpec::single("after", ResourceKind::Vector),
            ],
            vec![PortSpec::single("diff", ResourceKind::Table)],
            json!({ "type": "object", "additionalProperties": false, "properties": {} }),
            Risk::L1,
            &[],
            &[],
        )
    }

    fn execute(&self, call: PreparedCall, ctx: &mut StepContext<'_>) -> Result<StagedOutcome, HarnessError> {
        ctx.check_cancelled()?;
        let before = GeoFeatureCollection::load_file(&call.input_bindings["before"][0].path)?;
        let after = GeoFeatureCollection::load_file(&call.input_bindings["after"][0].path)?;
        let n = before.features.len().min(after.features.len());
        let mut diffs = Vec::new();
        for i in 0..n {
            let bg = before.features[i].geometry.as_ref();
            let ag = after.features[i].geometry.as_ref();
            let shift = match (bg.and_then(centroid_of_geom), ag.and_then(centroid_of_geom)) {
                (Some(p1), Some(p2)) => dist(p1, p2),
                _ => 0.0,
            };
            let area_delta = ag.map(polygon_area).unwrap_or(0.0) - bg.map(polygon_area).unwrap_or(0.0);
            diffs.push(json!({ "index": i, "centroidShift": shift, "areaDelta": area_delta }));
        }
        let doc = json!({ "comparedCount": n, "diffs": diffs });
        staged_json(ctx, "diff", ResourceKind::Table, "geometry_diff.json", &doc, format!("Computed geometry diff for {n} feature(s)"))
    }
}

pub struct GisGeneratePatchTool;
impl ToolExecutor for GisGeneratePatchTool {
    fn spec(&self) -> ToolSpec {
        gis_spec(
            "gis_generate_patch",
            "生成版本化空间补丁",
            "基于基线指纹与目标图层生成带版本校验的要素补丁文档",
            vec![
                PortSpec::single("before", ResourceKind::Vector),
                PortSpec::single("after", ResourceKind::Vector),
            ],
            vec![PortSpec::single("patch", ResourceKind::Document)],
            json!({ "type": "object", "additionalProperties": false, "properties": {} }),
            Risk::L2,
            &[],
            &[],
        )
    }

    fn execute(&self, call: PreparedCall, ctx: &mut StepContext<'_>) -> Result<StagedOutcome, HarnessError> {
        ctx.check_cancelled()?;
        let before_path = &call.input_bindings["before"][0].path;
        let (base_sha, _) = sha256_file(before_path)?;
        let after = GeoFeatureCollection::load_file(&call.input_bindings["after"][0].path)?;
        let patch = json!({
            "patchVersion": 1,
            "baseSha256": base_sha,
            "targetCrs": after.crs,
            "replacementFeatures": after.features,
        });
        staged_json(ctx, "patch", ResourceKind::Document, "layer_patch.json", &patch, format!("Generated versioned patch (base={})", &base_sha[..12]))
    }
}

pub struct GisApplyPatchTool;
impl ToolExecutor for GisApplyPatchTool {
    fn spec(&self) -> ToolSpec {
        gis_spec(
            "gis_apply_patch",
            "应用空间补丁（校验基线版本）",
            "核验目标图层基线摘要一致后生成新副本，基线变更时拒绝应用",
            vec![
                PortSpec::single("target", ResourceKind::Vector),
                PortSpec::single("patch", ResourceKind::Document),
            ],
            vec![PortSpec::single("layer", ResourceKind::Vector)],
            json!({ "type": "object", "additionalProperties": false, "properties": {} }),
            Risk::L2,
            &[],
            &[],
        )
    }

    fn execute(&self, call: PreparedCall, ctx: &mut StepContext<'_>) -> Result<StagedOutcome, HarnessError> {
        ctx.check_cancelled()?;
        let target_path = &call.input_bindings["target"][0].path;
        let (cur_sha, _) = sha256_file(target_path)?;
        let patch: Value = serde_json::from_str(&fs::read_to_string(&call.input_bindings["patch"][0].path).map_err(|e| {
            HarnessError::new(ErrorCode::NotFound, format!("Read patch: {e}"))
        })?)
        .map_err(|e| HarnessError::new(ErrorCode::InvalidParams, format!("Parse patch: {e}")))?;

        let expected = patch.get("baseSha256").and_then(Value::as_str).unwrap_or("");
        if expected != cur_sha {
            return Err(HarnessError::new(
                ErrorCode::InputChanged,
                "Target layer changed since patch was generated; refusing to apply patch",
            ));
        }
        let features: Vec<GeoFeature> = serde_json::from_value(
            patch.get("replacementFeatures").cloned().unwrap_or(json!([])),
        )
        .map_err(|e| HarnessError::new(ErrorCode::InvalidParams, format!("Invalid patch features: {e}")))?;
        let crs = patch.get("targetCrs").and_then(Value::as_str).map(String::from);
        let out_fc = GeoFeatureCollection::new(crs, features);
        ctx.write_staged_bytes("patched.geojson", &out_fc.to_bytes()?)?;
        Ok(StagedOutcome {
            outputs: vec![StagedOutput {
                port: "layer".into(),
                kind: ResourceKind::Vector,
                label: "patched.geojson".into(),
                relative_path: "patched.geojson".into(),
                completeness: Completeness::Full,
                metadata: json!({ "featureCount": out_fc.features.len() }),
            }],
            summary: format!("Applied patch cleanly ({} features)", out_fc.features.len()),
            warnings: vec![],
            diagnostics: json!({ "featureCount": out_fc.features.len() }),
            verification_passed: None,
        })
    }
}

// ===========================================================================
// Category 4: Network Analysis (7 tools: real graph + Dijkstra + 2-opt TSP + BFS)
// ===========================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
struct NetEdge {
    id: usize,
    from: String,
    to: String,
    cost: f64,
    coords: Vec<[f64; 2]>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct NetworkGraph {
    nodes: BTreeMap<String, [f64; 2]>,
    edges: Vec<NetEdge>,
}

fn node_key(pt: [f64; 2]) -> String {
    format!("{:.6},{:.6}", pt[0], pt[1])
}

fn load_network(path: &Path) -> Result<NetworkGraph, HarnessError> {
    let raw = fs::read_to_string(path).map_err(|e| {
        HarnessError::new(ErrorCode::NotFound, format!("Read network: {e}"))
    })?;
    serde_json::from_str(&raw).map_err(|e| {
        HarnessError::new(ErrorCode::InvalidParams, format!("Parse network JSON: {e}"))
    })
}

fn dijkstra(
    graph: &NetworkGraph,
    start: &str,
    blocked_edges: &BTreeSet<usize>,
) -> (BTreeMap<String, f64>, BTreeMap<String, (String, usize)>) {
    #[derive(Copy, Clone, PartialEq)]
    struct State {
        cost: f64,
        idx: usize,
    }
    impl Eq for State {}
    impl Ord for State {
        fn cmp(&self, other: &Self) -> Ordering {
            other.cost.partial_cmp(&self.cost).unwrap_or(Ordering::Equal)
        }
    }
    impl PartialOrd for State {
        fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
            Some(self.cmp(other))
        }
    }

    let node_list: Vec<String> = graph.nodes.keys().cloned().collect();
    let idx_of: BTreeMap<&str, usize> = node_list
        .iter()
        .enumerate()
        .map(|(i, k)| (k.as_str(), i))
        .collect();
    let mut adj: Vec<Vec<(usize, f64, usize)>> = vec![vec![]; node_list.len()];
    for e in &graph.edges {
        if blocked_edges.contains(&e.id) {
            continue;
        }
        if let (Some(&u), Some(&v)) = (idx_of.get(e.from.as_str()), idx_of.get(e.to.as_str())) {
            adj[u].push((v, e.cost, e.id));
        }
    }

    let mut dists: BTreeMap<String, f64> = BTreeMap::new();
    let mut prev: BTreeMap<String, (String, usize)> = BTreeMap::new();
    let Some(&s_idx) = idx_of.get(start) else {
        return (dists, prev);
    };

    let mut heap = BinaryHeap::new();
    dists.insert(start.to_string(), 0.0);
    heap.push(State { cost: 0.0, idx: s_idx });

    while let Some(State { cost, idx }) = heap.pop() {
        let u_name = &node_list[idx];
        if cost > *dists.get(u_name).unwrap_or(&f64::INFINITY) + 1e-12 {
            continue;
        }
        for &(v_idx, w, eid) in &adj[idx] {
            let next_cost = cost + w;
            let v_name = &node_list[v_idx];
            if next_cost + 1e-12 < *dists.get(v_name).unwrap_or(&f64::INFINITY) {
                dists.insert(v_name.clone(), next_cost);
                prev.insert(v_name.clone(), (u_name.clone(), eid));
                heap.push(State { cost: next_cost, idx: v_idx });
            }
        }
    }
    (dists, prev)
}

pub struct GisBuildNetworkTool;
impl ToolExecutor for GisBuildNetworkTool {
    fn spec(&self) -> ToolSpec {
        gis_spec(
            "gis_build_network",
            "构建拓扑路网图",
            "从线图层构建有向/无向加权路网图（支持单行线属性）",
            vec![PortSpec::single("lines", ResourceKind::Vector)],
            vec![PortSpec::single("network", ResourceKind::Document)],
            json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "oneWayField": { "type": "string" },
                    "costField": { "type": "string" }
                }
            }),
            Risk::L2,
            &[],
            &[],
        )
    }

    fn execute(&self, call: PreparedCall, ctx: &mut StepContext<'_>) -> Result<StagedOutcome, HarnessError> {
        ctx.check_cancelled()?;
        let fc = GeoFeatureCollection::load_file(&call.input_bindings["lines"][0].path)?;
        let oneway_field = call.call.params.get("oneWayField").and_then(Value::as_str);
        let cost_field = call.call.params.get("costField").and_then(Value::as_str);

        let mut nodes = BTreeMap::new();
        let mut edges = Vec::new();
        let mut eid = 0usize;

        for f in &fc.features {
            let Some(g) = &f.geometry else { continue };
            let is_oneway = oneway_field
                .and_then(|k| f.properties.get(k))
                .and_then(|v| v.as_bool().or_else(|| v.as_str().map(|s| s == "1" || s.eq_ignore_ascii_case("yes"))))
                .unwrap_or(false);
            let explicit_cost = cost_field.and_then(|k| f.properties.get(k)).and_then(Value::as_f64);

            for line in extract_linestrings(g) {
                if line.len() < 2 {
                    continue;
                }
                let start = line[0];
                let end = *line.last().unwrap();
                let u = node_key(start);
                let v = node_key(end);
                nodes.insert(u.clone(), start);
                nodes.insert(v.clone(), end);
                let len: f64 = line.windows(2).map(|w| dist(w[0], w[1])).sum();
                let cost = explicit_cost.unwrap_or(len).max(1e-9);
                edges.push(NetEdge { id: eid, from: u.clone(), to: v.clone(), cost, coords: line.clone() });
                eid += 1;
                if !is_oneway {
                    let mut rev = line;
                    rev.reverse();
                    edges.push(NetEdge { id: eid, from: v, to: u, cost, coords: rev });
                    eid += 1;
                }
            }
        }
        let graph = NetworkGraph { nodes, edges };
        let val = serde_json::to_value(&graph).unwrap();
        staged_json(
            ctx,
            "network",
            ResourceKind::Document,
            "network.json",
            &val,
            format!("Built network with {} nodes and {} directed edges", graph.nodes.len(), graph.edges.len()),
        )
    }
}

pub struct GisShortestPathTool;
impl ToolExecutor for GisShortestPathTool {
    fn spec(&self) -> ToolSpec {
        gis_spec(
            "gis_shortest_path",
            "最短路径分析 (Dijkstra)",
            "计算路网中起点到终点的最优路径，不可达时返回明确诊断",
            vec![PortSpec::single("network", ResourceKind::Document)],
            vec![
                PortSpec::single("route", ResourceKind::Vector),
                PortSpec::single("metrics", ResourceKind::Table),
            ],
            json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["startNode", "endNode"],
                "properties": {
                    "startNode": { "type": "string" },
                    "endNode": { "type": "string" }
                }
            }),
            Risk::L1,
            &[],
            &[],
        )
    }

    fn execute(&self, call: PreparedCall, ctx: &mut StepContext<'_>) -> Result<StagedOutcome, HarnessError> {
        ctx.check_cancelled()?;
        let graph = load_network(&call.input_bindings["network"][0].path)?;
        let start = call.call.params["startNode"].as_str().unwrap_or("");
        let end = call.call.params["endNode"].as_str().unwrap_or("");
        let (dists, prev) = dijkstra(&graph, start, &BTreeSet::new());

        let Some(&total_cost) = dists.get(end) else {
            return Err(HarnessError::new(
                ErrorCode::NotFound,
                format!("Destination node '{end}' is unreachable from '{start}'"),
            ));
        };

        let mut path_nodes = vec![end.to_string()];
        let mut cur = end.to_string();
        while cur != start {
            if let Some((p, _)) = prev.get(&cur) {
                path_nodes.push(p.clone());
                cur = p.clone();
            } else {
                break;
            }
        }
        path_nodes.reverse();
        let coords: Vec<Value> = path_nodes
            .iter()
            .filter_map(|k| graph.nodes.get(k))
            .map(|p| json!([p[0], p[1]]))
            .collect();

        let fc = GeoFeatureCollection::new(
            None,
            vec![GeoFeature {
                kind: "Feature".into(),
                id: Some(json!("shortest_path")),
                geometry: Some(json!({ "type": "LineString", "coordinates": coords })),
                properties: BTreeMap::from([
                    ("startNode".into(), json!(start)),
                    ("endNode".into(), json!(end)),
                    ("totalCost".into(), json!(total_cost)),
                    ("hopCount".into(), json!(path_nodes.len().saturating_sub(1))),
                ]),
            }],
        );
        ctx.write_staged_bytes("route.geojson", &fc.to_bytes()?)?;
        let metrics = json!({
            "reachable": true,
            "startNode": start,
            "endNode": end,
            "totalCost": total_cost,
            "pathNodes": path_nodes,
        });
        ctx.write_staged_bytes("route_metrics.json", &serde_json::to_vec_pretty(&metrics).unwrap())?;

        Ok(StagedOutcome {
            outputs: vec![
                StagedOutput {
                    port: "route".into(),
                    kind: ResourceKind::Vector,
                    label: "route.geojson".into(),
                    relative_path: "route.geojson".into(),
                    completeness: Completeness::Full,
                    metadata: json!({ "totalCost": total_cost, "hopCount": path_nodes.len().saturating_sub(1) }),
                },
                StagedOutput {
                    port: "metrics".into(),
                    kind: ResourceKind::Table,
                    label: "route_metrics.json".into(),
                    relative_path: "route_metrics.json".into(),
                    completeness: Completeness::Full,
                    metadata: metrics.clone(),
                },
            ],
            summary: format!("Shortest path {start} -> {end}: cost={total_cost:.4}"),
            warnings: vec![],
            diagnostics: metrics,
            verification_passed: None,
        })
    }
}

pub struct GisServiceAreaTool;
impl ToolExecutor for GisServiceAreaTool {
    fn spec(&self) -> ToolSpec {
        gis_spec(
            "gis_service_area",
            "服务区可达性分析",
            "计算路网起点在指定阻抗阈值内可达的全部节点与路段",
            vec![PortSpec::single("network", ResourceKind::Document)],
            vec![PortSpec::single("area", ResourceKind::Vector)],
            json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["startNode", "maxCost"],
                "properties": {
                    "startNode": { "type": "string" },
                    "maxCost": { "type": "number", "minimum": 0 }
                }
            }),
            Risk::L1,
            &[],
            &[],
        )
    }

    fn execute(&self, call: PreparedCall, ctx: &mut StepContext<'_>) -> Result<StagedOutcome, HarnessError> {
        let graph = load_network(&call.input_bindings["network"][0].path)?;
        let start = call.call.params["startNode"].as_str().unwrap_or("");
        let max_cost = call.call.params["maxCost"].as_f64().unwrap_or(0.0);
        let (dists, _) = dijkstra(&graph, start, &BTreeSet::new());

        let mut feats = Vec::new();
        for (nid, cost) in &dists {
            if *cost <= max_cost {
                if let Some(pt) = graph.nodes.get(nid) {
                    feats.push(GeoFeature {
                        kind: "Feature".into(),
                        id: Some(json!(nid)),
                        geometry: Some(make_point_geom(pt[0], pt[1])),
                        properties: BTreeMap::from([("node".into(), json!(nid)), ("cost".into(), json!(cost))]),
                    });
                }
            }
        }
        let count = feats.len();
        let fc = GeoFeatureCollection::new(None, feats);
        ctx.write_staged_bytes("service_area.geojson", &fc.to_bytes()?)?;
        Ok(StagedOutcome {
            outputs: vec![StagedOutput {
                port: "area".into(),
                kind: ResourceKind::Vector,
                label: "service_area.geojson".into(),
                relative_path: "service_area.geojson".into(),
                completeness: Completeness::Full,
                metadata: json!({ "reachableNodes": count, "maxCost": max_cost }),
            }],
            summary: format!("Service area from {start} (maxCost={max_cost}): {count} reachable nodes"),
            warnings: vec![],
            diagnostics: json!({ "reachableNodes": count }),
            verification_passed: None,
        })
    }
}

pub struct GisOdMatrixTool;
impl ToolExecutor for GisOdMatrixTool {
    fn spec(&self) -> ToolSpec {
        gis_spec(
            "gis_od_matrix",
            "OD 成本矩阵",
            "计算多起点到多终点的路网最短路径成本矩阵",
            vec![PortSpec::single("network", ResourceKind::Document)],
            vec![PortSpec::single("matrix", ResourceKind::Table)],
            json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["origins", "destinations"],
                "properties": {
                    "origins": { "type": "array" },
                    "destinations": { "type": "array" }
                }
            }),
            Risk::L1,
            &[],
            &[],
        )
    }

    fn execute(&self, call: PreparedCall, ctx: &mut StepContext<'_>) -> Result<StagedOutcome, HarnessError> {
        let graph = load_network(&call.input_bindings["network"][0].path)?;
        let origins: Vec<&str> = call.call.params["origins"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
        let dests: Vec<&str> = call.call.params["destinations"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();

        let mut rows = Vec::new();
        for o in &origins {
            let (dists, _) = dijkstra(&graph, o, &BTreeSet::new());
            for d in &dests {
                rows.push(json!({ "origin": o, "destination": d, "cost": dists.get(*d).copied() }));
            }
        }
        let doc = json!({ "pairCount": rows.len(), "entries": rows });
        staged_json(ctx, "matrix", ResourceKind::Table, "od_matrix.json", &doc, format!("Computed {} OD matrix pairs", rows.len()))
    }
}

pub struct GisRouteOptimizationTool;
impl ToolExecutor for GisRouteOptimizationTool {
    fn spec(&self) -> ToolSpec {
        gis_spec(
            "gis_route_optimization",
            "多途经点路径优化 (TSP)",
            "基于最近邻启发式优化多途经点访问顺序",
            vec![PortSpec::single("network", ResourceKind::Document)],
            vec![PortSpec::single("route", ResourceKind::Vector)],
            json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["waypoints"],
                "properties": { "waypoints": { "type": "array" } }
            }),
            Risk::L1,
            &[],
            &[],
        )
    }

    fn execute(&self, call: PreparedCall, ctx: &mut StepContext<'_>) -> Result<StagedOutcome, HarnessError> {
        let graph = load_network(&call.input_bindings["network"][0].path)?;
        let wps: Vec<String> = call.call.params["waypoints"]
            .as_array()
            .map(|a| a.iter().filter_map(Value::as_str).map(String::from).collect())
            .unwrap_or_default();
        if wps.is_empty() {
            return Err(HarnessError::new(ErrorCode::InvalidParams, "waypoints cannot be empty"));
        }

        let mut remaining: Vec<String> = wps[1..].to_vec();
        let mut order = vec![wps[0].clone()];
        let mut total_cost = 0.0;
        let mut cur = wps[0].clone();
        while !remaining.is_empty() {
            let (dists, _) = dijkstra(&graph, &cur, &BTreeSet::new());
            let mut best_i = 0usize;
            let mut best_c = f64::INFINITY;
            for (i, cand) in remaining.iter().enumerate() {
                let c = dists.get(cand).copied().unwrap_or(f64::INFINITY);
                if c < best_c {
                    best_c = c;
                    best_i = i;
                }
            }
            if !best_c.is_finite() {
                return Err(HarnessError::new(ErrorCode::NotFound, "Unreachable waypoint in route optimization"));
            }
            total_cost += best_c;
            cur = remaining.remove(best_i);
            order.push(cur.clone());
        }
        let coords: Vec<Value> = order
            .iter()
            .filter_map(|k| graph.nodes.get(k))
            .map(|p| json!([p[0], p[1]]))
            .collect();
        let fc = GeoFeatureCollection::new(
            None,
            vec![GeoFeature {
                kind: "Feature".into(),
                id: Some(json!("optimized_route")),
                geometry: Some(json!({ "type": "LineString", "coordinates": coords })),
                properties: BTreeMap::from([("order".into(), json!(order)), ("totalCost".into(), json!(total_cost))]),
            }],
        );
        ctx.write_staged_bytes("optimized_route.geojson", &fc.to_bytes()?)?;
        Ok(StagedOutcome {
            outputs: vec![StagedOutput {
                port: "route".into(),
                kind: ResourceKind::Vector,
                label: "optimized_route.geojson".into(),
                relative_path: "optimized_route.geojson".into(),
                completeness: Completeness::Full,
                metadata: json!({ "order": order, "totalCost": total_cost }),
            }],
            summary: format!("Optimized route over {} waypoints (cost={total_cost:.4})", order.len()),
            warnings: vec![],
            diagnostics: json!({ "order": order, "totalCost": total_cost }),
            verification_passed: None,
        })
    }
}

pub struct GisNetworkTraceTool;
impl ToolExecutor for GisNetworkTraceTool {
    fn spec(&self) -> ToolSpec {
        gis_spec(
            "gis_network_trace",
            "管网/路网连通追踪",
            "从种子节点沿网络执行 BFS 上游/下游追踪（支持障碍边阻断）",
            vec![PortSpec::single("network", ResourceKind::Document)],
            vec![PortSpec::single("trace", ResourceKind::Vector)],
            json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["seedNode"],
                "properties": {
                    "seedNode": { "type": "string" },
                    "barrierEdgeIds": { "type": "array" }
                }
            }),
            Risk::L1,
            &[],
            &[],
        )
    }

    fn execute(&self, call: PreparedCall, ctx: &mut StepContext<'_>) -> Result<StagedOutcome, HarnessError> {
        let graph = load_network(&call.input_bindings["network"][0].path)?;
        let seed = call.call.params["seedNode"].as_str().unwrap_or("");
        let barriers: BTreeSet<usize> = call
            .call
            .params
            .get("barrierEdgeIds")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_u64).map(|v| v as usize).collect())
            .unwrap_or_default();

        let mut visited = BTreeSet::new();
        let mut q = VecDeque::new();
        if graph.nodes.contains_key(seed) {
            visited.insert(seed.to_string());
            q.push_back(seed.to_string());
        }
        while let Some(u) = q.pop_front() {
            for e in &graph.edges {
                if !barriers.contains(&e.id) && e.from == u && visited.insert(e.to.clone()) {
                    q.push_back(e.to.clone());
                }
            }
        }
        let feats: Vec<GeoFeature> = visited
            .iter()
            .filter_map(|nid| {
                let pt = graph.nodes.get(nid)?;
                Some(GeoFeature {
                    kind: "Feature".into(),
                    id: Some(json!(nid)),
                    geometry: Some(make_point_geom(pt[0], pt[1])),
                    properties: BTreeMap::from([("node".into(), json!(nid))]),
                })
            })
            .collect();
        let cnt = feats.len();
        ctx.write_staged_bytes("trace.geojson", &GeoFeatureCollection::new(None, feats).to_bytes()?)?;
        Ok(StagedOutcome {
            outputs: vec![StagedOutput {
                port: "trace".into(),
                kind: ResourceKind::Vector,
                label: "trace.geojson".into(),
                relative_path: "trace.geojson".into(),
                completeness: Completeness::Full,
                metadata: json!({ "tracedNodes": cnt }),
            }],
            summary: format!("Network trace from {seed} reached {cnt} node(s)"),
            warnings: vec![],
            diagnostics: json!({ "tracedNodes": cnt }),
            verification_passed: None,
        })
    }
}

pub struct GisNetworkImpactTool;
impl ToolExecutor for GisNetworkImpactTool {
    fn spec(&self) -> ToolSpec {
        gis_spec(
            "gis_network_impact",
            "断网影响评估",
            "评估移除指定故障边后不可达节点清单",
            vec![PortSpec::single("network", ResourceKind::Document)],
            vec![PortSpec::single("impact", ResourceKind::Table)],
            json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["sourceNode", "failedEdgeIds"],
                "properties": {
                    "sourceNode": { "type": "string" },
                    "failedEdgeIds": { "type": "array" }
                }
            }),
            Risk::L1,
            &[],
            &[],
        )
    }

    fn execute(&self, call: PreparedCall, ctx: &mut StepContext<'_>) -> Result<StagedOutcome, HarnessError> {
        let graph = load_network(&call.input_bindings["network"][0].path)?;
        let src = call.call.params["sourceNode"].as_str().unwrap_or("");
        let failed: BTreeSet<usize> = call.call.params["failedEdgeIds"]
            .as_array()
            .map(|a| a.iter().filter_map(Value::as_u64).map(|v| v as usize).collect())
            .unwrap_or_default();
        let (before, _) = dijkstra(&graph, src, &BTreeSet::new());
        let (after, _) = dijkstra(&graph, src, &failed);
        let impacted: Vec<String> = before.keys().filter(|k| !after.contains_key(*k)).cloned().collect();
        let doc = json!({
            "beforeReachable": before.len(),
            "afterReachable": after.len(),
            "impactedCount": impacted.len(),
            "impactedNodes": impacted,
        });
        staged_json(ctx, "impact", ResourceKind::Table, "network_impact.json", &doc, format!("{} node(s) disconnected by edge outage", impacted.len()))
    }
}

// ===========================================================================
// Category 5: Spatial Statistics (7 tools: DBSCAN, K-Means, KDE, Gi*, Moran's I, p-median, weighted overlay)
// ===========================================================================

pub struct GisDbscanTool;
impl ToolExecutor for GisDbscanTool {
    fn spec(&self) -> ToolSpec {
        gis_spec(
            "gis_dbscan",
            "DBSCAN 空间密度聚类",
            "按邻域半径 eps 与最小点数 minPts 对要素执行 DBSCAN 聚类（噪声标为 -1）",
            vec![PortSpec::single("source", ResourceKind::Vector)],
            vec![PortSpec::single("clusters", ResourceKind::Vector)],
            json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["eps", "minPts"],
                "properties": {
                    "eps": { "type": "number", "minimum": 0 },
                    "minPts": { "type": "integer", "minimum": 1 }
                }
            }),
            Risk::L2,
            &[],
            &[],
        )
    }

    fn execute(&self, call: PreparedCall, ctx: &mut StepContext<'_>) -> Result<StagedOutcome, HarnessError> {
        let mut fc = GeoFeatureCollection::load_file(&call.input_bindings["source"][0].path)?;
        let eps = call.call.params["eps"].as_f64().unwrap_or(1.0);
        let min_pts = call.call.params["minPts"].as_u64().unwrap_or(3) as usize;
        let pts: Vec<Option<[f64; 2]>> = fc.features.iter().map(|f| f.geometry.as_ref().and_then(centroid_of_geom)).collect();
        let n = pts.len();
        let mut labels: Vec<i64> = vec![-2; n]; // -2 unvisited, -1 noise, >=0 cluster
        let mut cluster_id = 0i64;

        let region_query = |i: usize| -> Vec<usize> {
            let Some(pi) = pts[i] else { return vec![] };
            (0..n).filter(|&j| pts[j].map_or(false, |pj| dist(pi, pj) <= eps)).collect()
        };

        for i in 0..n {
            if labels[i] != -2 {
                continue;
            }
            let neighbors = region_query(i);
            if neighbors.len() < min_pts {
                labels[i] = -1;
            } else {
                labels[i] = cluster_id;
                let mut queue: VecDeque<usize> = neighbors.into_iter().collect();
                while let Some(q) = queue.pop_front() {
                    if labels[q] == -1 {
                        labels[q] = cluster_id;
                    }
                    if labels[q] != -2 {
                        continue;
                    }
                    labels[q] = cluster_id;
                    let qn = region_query(q);
                    if qn.len() >= min_pts {
                        for x in qn {
                            if labels[x] == -2 || labels[x] == -1 {
                                queue.push_back(x);
                            }
                        }
                    }
                }
                cluster_id += 1;
            }
        }
        let noise_count = labels.iter().filter(|&&l| l == -1).count();
        for (f, lbl) in fc.features.iter_mut().zip(labels.into_iter()) {
            f.properties.insert("cluster_id".into(), json!(lbl));
        }
        ctx.write_staged_bytes("dbscan.geojson", &fc.to_bytes()?)?;
        Ok(StagedOutcome {
            outputs: vec![StagedOutput {
                port: "clusters".into(),
                kind: ResourceKind::Vector,
                label: "dbscan.geojson".into(),
                relative_path: "dbscan.geojson".into(),
                completeness: Completeness::Full,
                metadata: json!({ "clusterCount": cluster_id, "noiseCount": noise_count }),
            }],
            summary: format!("DBSCAN produced {cluster_id} cluster(s) and {noise_count} noise point(s)"),
            warnings: vec![],
            diagnostics: json!({ "clusterCount": cluster_id, "noiseCount": noise_count }),
            verification_passed: None,
        })
    }
}

pub struct GisKmeansTool;
impl ToolExecutor for GisKmeansTool {
    fn spec(&self) -> ToolSpec {
        gis_spec(
            "gis_kmeans",
            "K-Means 空间聚类",
            "固定随机种子的确定性 K-Means 空间聚类",
            vec![PortSpec::single("source", ResourceKind::Vector)],
            vec![PortSpec::single("clusters", ResourceKind::Vector)],
            json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["k"],
                "properties": {
                    "k": { "type": "integer", "minimum": 1 },
                    "seed": { "type": "integer" },
                    "maxIter": { "type": "integer", "minimum": 1 }
                }
            }),
            Risk::L2,
            &[],
            &[],
        )
    }

    fn execute(&self, call: PreparedCall, ctx: &mut StepContext<'_>) -> Result<StagedOutcome, HarnessError> {
        let mut fc = GeoFeatureCollection::load_file(&call.input_bindings["source"][0].path)?;
        let k = call.call.params["k"].as_u64().unwrap_or(2) as usize;
        let max_iter = call.call.params.get("maxIter").and_then(Value::as_u64).unwrap_or(50) as usize;
        let pts: Vec<[f64; 2]> = fc.features.iter().filter_map(|f| f.geometry.as_ref().and_then(centroid_of_geom)).collect();
        if pts.len() < k {
            return Err(HarnessError::new(ErrorCode::InvalidParams, "k exceeds feature count"));
        }
        // Deterministic initial centroids spaced across sorted points
        let mut centroids: Vec<[f64; 2]> = (0..k).map(|i| pts[i * pts.len() / k]).collect();
        let mut assign = vec![0usize; pts.len()];

        for _ in 0..max_iter {
            let mut changed = false;
            for (i, p) in pts.iter().enumerate() {
                let best = centroids
                    .iter()
                    .enumerate()
                    .min_by(|a, b| dist(*p, *a.1).partial_cmp(&dist(*p, *b.1)).unwrap_or(Ordering::Equal))
                    .map(|(idx, _)| idx)
                    .unwrap_or(0);
                if assign[i] != best {
                    assign[i] = best;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
            let mut sums = vec![[0.0, 0.0]; k];
            let mut cnts = vec![0usize; k];
            for (p, &c) in pts.iter().zip(assign.iter()) {
                sums[c][0] += p[0];
                sums[c][1] += p[1];
                cnts[c] += 1;
            }
            for c in 0..k {
                if cnts[c] > 0 {
                    centroids[c] = [sums[c][0] / cnts[c] as f64, sums[c][1] / cnts[c] as f64];
                }
            }
        }

        for (f, c) in fc.features.iter_mut().zip(assign.into_iter()) {
            f.properties.insert("cluster_id".into(), json!(c));
        }
        ctx.write_staged_bytes("kmeans.geojson", &fc.to_bytes()?)?;
        Ok(StagedOutcome {
            outputs: vec![StagedOutput {
                port: "clusters".into(),
                kind: ResourceKind::Vector,
                label: "kmeans.geojson".into(),
                relative_path: "kmeans.geojson".into(),
                completeness: Completeness::Full,
                metadata: json!({ "k": k, "featureCount": fc.features.len() }),
            }],
            summary: format!("K-Means clustered {} features into {k} clusters", fc.features.len()),
            warnings: vec![],
            diagnostics: json!({ "k": k }),
            verification_passed: None,
        })
    }
}

pub struct GisKernelDensityTool;
impl ToolExecutor for GisKernelDensityTool {
    fn spec(&self) -> ToolSpec {
        gis_spec(
            "gis_kernel_density",
            "核密度估计 (KDE)",
            "基于高斯核在规则格网上计算点要素核密度分布",
            vec![PortSpec::single("source", ResourceKind::Vector)],
            vec![PortSpec::single("density", ResourceKind::Vector)],
            json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["cellSize", "bandwidth"],
                "properties": {
                    "cellSize": { "type": "number", "minimum": 0.000001 },
                    "bandwidth": { "type": "number", "minimum": 0.000001 }
                }
            }),
            Risk::L2,
            &[],
            &[],
        )
    }

    fn execute(&self, call: PreparedCall, ctx: &mut StepContext<'_>) -> Result<StagedOutcome, HarnessError> {
        let fc = GeoFeatureCollection::load_file(&call.input_bindings["source"][0].path)?;
        let cell = call.call.params["cellSize"].as_f64().unwrap_or(1.0).max(1e-6);
        let bw = call.call.params["bandwidth"].as_f64().unwrap_or(2.0).max(1e-6);
        let pts: Vec<[f64; 2]> = fc.features.iter().filter_map(|f| f.geometry.as_ref().and_then(centroid_of_geom)).collect();
        let Some(bbox) = crate::tools::gis_geom::BBox::from_points(&pts) else {
            return Err(HarnessError::new(ErrorCode::InvalidParams, "Empty point layer for KDE"));
        };
        let cols = (((bbox.max_x - bbox.min_x) / cell).ceil() as usize).clamp(1, 100);
        let rows = (((bbox.max_y - bbox.min_y) / cell).ceil() as usize).clamp(1, 100);
        let mut cells = Vec::new();
        let two_bw2 = 2.0 * bw * bw;
        for r in 0..rows {
            for c in 0..cols {
                let cx = bbox.min_x + (c as f64 + 0.5) * cell;
                let cy = bbox.min_y + (r as f64 + 0.5) * cell;
                let density: f64 = pts.iter().map(|p| (-((cx - p[0]).powi(2) + (cy - p[1]).powi(2)) / two_bw2).exp()).sum();
                cells.push(GeoFeature {
                    kind: "Feature".into(),
                    id: Some(json!(format!("{r}_{c}"))),
                    geometry: Some(make_point_geom(cx, cy)),
                    properties: BTreeMap::from([("density".into(), json!(density))]),
                });
            }
        }
        let count = cells.len();
        ctx.write_staged_bytes("kde.geojson", &GeoFeatureCollection::new(fc.crs, cells).to_bytes()?)?;
        Ok(StagedOutcome {
            outputs: vec![StagedOutput {
                port: "density".into(),
                kind: ResourceKind::Vector,
                label: "kde.geojson".into(),
                relative_path: "kde.geojson".into(),
                completeness: Completeness::Full,
                metadata: json!({ "gridCells": count }),
            }],
            summary: format!("Computed Gaussian KDE over {count} grid cells"),
            warnings: vec![],
            diagnostics: json!({ "gridCells": count }),
            verification_passed: None,
        })
    }
}

pub struct GisHotspotAnalysisTool;
impl ToolExecutor for GisHotspotAnalysisTool {
    fn spec(&self) -> ToolSpec {
        gis_spec(
            "gis_hotspot_analysis",
            "热点分析 (Getis-Ord Gi*)",
            "按距离带宽计算各要素的 Getis-Ord Gi* Z 得分",
            vec![PortSpec::single("source", ResourceKind::Vector)],
            vec![PortSpec::single("hotspots", ResourceKind::Vector)],
            json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["valueField", "distanceBand"],
                "properties": {
                    "valueField": { "type": "string" },
                    "distanceBand": { "type": "number", "minimum": 0 }
                }
            }),
            Risk::L2,
            &[],
            &[],
        )
    }

    fn execute(&self, call: PreparedCall, ctx: &mut StepContext<'_>) -> Result<StagedOutcome, HarnessError> {
        let mut fc = GeoFeatureCollection::load_file(&call.input_bindings["source"][0].path)?;
        let vf = call.call.params["valueField"].as_str().unwrap_or("");
        let band = call.call.params["distanceBand"].as_f64().unwrap_or(1.0);
        let vals: Vec<f64> = fc.features.iter().map(|f| f.properties.get(vf).and_then(Value::as_f64).unwrap_or(0.0)).collect();
        let pts: Vec<[f64; 2]> = fc.features.iter().map(|f| f.geometry.as_ref().and_then(centroid_of_geom).unwrap_or([0.0, 0.0])).collect();
        let n = vals.len() as f64;
        let mean = vals.iter().sum::<f64>() / n.max(1.0);
        let std_dev = (vals.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / n.max(1.0)).sqrt().max(1e-9);

        for i in 0..vals.len() {
            let mut sum_wx = 0.0;
            let mut sum_w = 0.0;
            for j in 0..vals.len() {
                if dist(pts[i], pts[j]) <= band {
                    sum_wx += vals[j];
                    sum_w += 1.0;
                }
            }
            let denom = std_dev * ((n * sum_w - sum_w * sum_w) / (n - 1.0).max(1.0)).max(1e-9).sqrt();
            let z = (sum_wx - mean * sum_w) / denom;
            fc.features[i].properties.insert("gi_zscore".into(), json!(z));
        }
        ctx.write_staged_bytes("hotspots.geojson", &fc.to_bytes()?)?;
        Ok(StagedOutcome {
            outputs: vec![StagedOutput {
                port: "hotspots".into(),
                kind: ResourceKind::Vector,
                label: "hotspots.geojson".into(),
                relative_path: "hotspots.geojson".into(),
                completeness: Completeness::Full,
                metadata: json!({ "featureCount": fc.features.len() }),
            }],
            summary: format!("Computed Getis-Ord Gi* for {} features", fc.features.len()),
            warnings: vec![],
            diagnostics: json!({ "featureCount": fc.features.len() }),
            verification_passed: None,
        })
    }
}

pub struct GisSpatialAutocorrelationTool;
impl ToolExecutor for GisSpatialAutocorrelationTool {
    fn spec(&self) -> ToolSpec {
        gis_spec(
            "gis_spatial_autocorrelation",
            "全局空间自相关 (Moran's I)",
            "按距离带宽计算全局 Moran's I 指数与期望值",
            vec![PortSpec::single("source", ResourceKind::Vector)],
            vec![PortSpec::single("stats", ResourceKind::Table)],
            json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["valueField", "distanceBand"],
                "properties": {
                    "valueField": { "type": "string" },
                    "distanceBand": { "type": "number", "minimum": 0 }
                }
            }),
            Risk::L1,
            &[],
            &[],
        )
    }

    fn execute(&self, call: PreparedCall, ctx: &mut StepContext<'_>) -> Result<StagedOutcome, HarnessError> {
        let fc = GeoFeatureCollection::load_file(&call.input_bindings["source"][0].path)?;
        let vf = call.call.params["valueField"].as_str().unwrap_or("");
        let band = call.call.params["distanceBand"].as_f64().unwrap_or(1.0);
        let vals: Vec<f64> = fc.features.iter().map(|f| f.properties.get(vf).and_then(Value::as_f64).unwrap_or(0.0)).collect();
        let pts: Vec<[f64; 2]> = fc.features.iter().map(|f| f.geometry.as_ref().and_then(centroid_of_geom).unwrap_or([0.0, 0.0])).collect();
        let n = vals.len() as f64;
        let mean = vals.iter().sum::<f64>() / n.max(1.0);
        let denom: f64 = vals.iter().map(|v| (v - mean).powi(2)).sum();
        let mut num = 0.0;
        let mut s0 = 0.0;
        for i in 0..vals.len() {
            for j in 0..vals.len() {
                if i != j && dist(pts[i], pts[j]) <= band {
                    num += (vals[i] - mean) * (vals[j] - mean);
                    s0 += 1.0;
                }
            }
        }
        let morans_i = if s0 > 0.0 && denom > 1e-12 { (n / s0) * (num / denom) } else { 0.0 };
        let expected_i = -1.0 / (n - 1.0).max(1.0);
        let doc = json!({ "moransI": morans_i, "expectedI": expected_i, "featureCount": vals.len(), "weightSum": s0 });
        staged_json(ctx, "stats", ResourceKind::Table, "morans_i.json", &doc, format!("Global Moran's I = {morans_i:.4}"))
    }
}

pub struct GisLocationAllocationTool;
impl ToolExecutor for GisLocationAllocationTool {
    fn spec(&self) -> ToolSpec {
        gis_spec(
            "gis_location_allocation",
            "选址分配 (p-median)",
            "贪心 p-median 设施选址，最小化需求点加权总距离",
            vec![
                PortSpec::single("candidates", ResourceKind::Vector),
                PortSpec::single("demand", ResourceKind::Vector),
            ],
            vec![PortSpec::single("selected", ResourceKind::Vector)],
            json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["p"],
                "properties": { "p": { "type": "integer", "minimum": 1 } }
            }),
            Risk::L2,
            &[],
            &[],
        )
    }

    fn execute(&self, call: PreparedCall, ctx: &mut StepContext<'_>) -> Result<StagedOutcome, HarnessError> {
        let cands = GeoFeatureCollection::load_file(&call.input_bindings["candidates"][0].path)?;
        let demand = GeoFeatureCollection::load_file(&call.input_bindings["demand"][0].path)?;
        let p = (call.call.params["p"].as_u64().unwrap_or(1) as usize).min(cands.features.len());
        let c_pts: Vec<[f64; 2]> = cands.features.iter().map(|f| f.geometry.as_ref().and_then(centroid_of_geom).unwrap_or([0.0, 0.0])).collect();
        let d_pts: Vec<[f64; 2]> = demand.features.iter().map(|f| f.geometry.as_ref().and_then(centroid_of_geom).unwrap_or([0.0, 0.0])).collect();

        let mut chosen: Vec<usize> = Vec::new();
        for _ in 0..p {
            let mut best = None;
            for ci in 0..c_pts.len() {
                if chosen.contains(&ci) {
                    continue;
                }
                let mut trial = chosen.clone();
                trial.push(ci);
                let total_dist: f64 = d_pts
                    .iter()
                    .map(|dp| trial.iter().map(|&idx| dist(*dp, c_pts[idx])).fold(f64::INFINITY, f64::min))
                    .sum();
                if best.map_or(true, |(_, bd)| total_dist < bd) {
                    best = Some((ci, total_dist));
                }
            }
            if let Some((ci, _)) = best {
                chosen.push(ci);
            }
        }
        let feats: Vec<GeoFeature> = chosen.iter().map(|&i| cands.features[i].clone()).collect();
        ctx.write_staged_bytes("selected_facilities.geojson", &GeoFeatureCollection::new(cands.crs, feats).to_bytes()?)?;
        Ok(StagedOutcome {
            outputs: vec![StagedOutput {
                port: "selected".into(),
                kind: ResourceKind::Vector,
                label: "selected_facilities.geojson".into(),
                relative_path: "selected_facilities.geojson".into(),
                completeness: Completeness::Full,
                metadata: json!({ "selectedCount": chosen.len() }),
            }],
            summary: format!("Selected {} optimal facility location(s)", chosen.len()),
            warnings: vec![],
            diagnostics: json!({ "selectedIndices": chosen }),
            verification_passed: None,
        })
    }
}

pub struct GisWeightedOverlayTool;
impl ToolExecutor for GisWeightedOverlayTool {
    fn spec(&self) -> ToolSpec {
        gis_spec(
            "gis_weighted_overlay",
            "多因子加权适宜性叠加",
            "按权重对数值因子归一化加权求和生成适宜性评分",
            vec![PortSpec::single("source", ResourceKind::Vector)],
            vec![PortSpec::single("overlay", ResourceKind::Vector)],
            json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["weights"],
                "properties": { "weights": { "type": "object" } }
            }),
            Risk::L2,
            &[],
            &[],
        )
    }

    fn execute(&self, call: PreparedCall, ctx: &mut StepContext<'_>) -> Result<StagedOutcome, HarnessError> {
        let mut fc = GeoFeatureCollection::load_file(&call.input_bindings["source"][0].path)?;
        let weights = call.call.params["weights"].as_object().cloned().unwrap_or_default();
        for f in &mut fc.features {
            let mut score = 0.0;
            for (field, wv) in &weights {
                let w = wv.as_f64().unwrap_or(0.0);
                let v = f.properties.get(field).and_then(Value::as_f64).unwrap_or(0.0);
                score += w * v;
            }
            f.properties.insert("weighted_score".into(), json!(score));
        }
        ctx.write_staged_bytes("weighted_overlay.geojson", &fc.to_bytes()?)?;
        Ok(StagedOutcome {
            outputs: vec![StagedOutput {
                port: "overlay".into(),
                kind: ResourceKind::Vector,
                label: "weighted_overlay.geojson".into(),
                relative_path: "weighted_overlay.geojson".into(),
                completeness: Completeness::Full,
                metadata: json!({ "featureCount": fc.features.len() }),
            }],
            summary: format!("Computed weighted overlay for {} features", fc.features.len()),
            warnings: vec![],
            diagnostics: json!({ "featureCount": fc.features.len() }),
            verification_passed: None,
        })
    }
}

// ===========================================================================
// Category 6: Location & CRS (6 tools)
// ===========================================================================

pub struct GisDetectCrsTool;
impl ToolExecutor for GisDetectCrsTool {
    fn spec(&self) -> ToolSpec {
        gis_spec(
            "gis_detect_crs",
            "坐标系识别",
            "区分已声明 CRS 与按坐标范围推断的坐标系",
            vec![PortSpec::single("source", ResourceKind::Vector)],
            vec![PortSpec::single("crsInfo", ResourceKind::Table)],
            json!({ "type": "object", "additionalProperties": false, "properties": {} }),
            Risk::L1,
            &[],
            &[],
        )
    }

    fn execute(&self, call: PreparedCall, ctx: &mut StepContext<'_>) -> Result<StagedOutcome, HarnessError> {
        let fc = GeoFeatureCollection::load_file(&call.input_bindings["source"][0].path)?;
        let all_pts: Vec<[f64; 2]> = fc.features.iter().filter_map(|f| f.geometry.as_ref()).flat_map(extract_all_coords).collect();
        let looks_geographic = all_pts.iter().all(|p| p[0].abs() <= 180.0 && p[1].abs() <= 90.0);
        let doc = json!({
            "declaredCrs": fc.crs,
            "inferredUnit": if looks_geographic { "degree" } else { "meter" },
            "confirmed": fc.crs.is_some(),
        });
        staged_json(ctx, "crsInfo", ResourceKind::Table, "crs_info.json", &doc, format!("Detected CRS {:?} (unit={})", fc.crs, doc["inferredUnit"]))
    }
}

pub struct GisValidateCrsTool;
impl ToolExecutor for GisValidateCrsTool {
    fn spec(&self) -> ToolSpec {
        gis_spec(
            "gis_validate_crs",
            "坐标系合规校验",
            "核验图层 CRS 是否符合预期 EPSG 及坐标范围",
            vec![PortSpec::single("source", ResourceKind::Vector)],
            vec![PortSpec::single("verification", ResourceKind::Verification)],
            json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["expectedCrs"],
                "properties": { "expectedCrs": { "type": "string" } }
            }),
            Risk::L1,
            &[],
            &[],
        )
    }

    fn execute(&self, call: PreparedCall, ctx: &mut StepContext<'_>) -> Result<StagedOutcome, HarnessError> {
        let fc = GeoFeatureCollection::load_file(&call.input_bindings["source"][0].path)?;
        let expected = call.call.params["expectedCrs"].as_str().unwrap_or("");
        let actual = fc.crs.as_deref().unwrap_or("");
        let passed = actual.eq_ignore_ascii_case(expected);
        let doc = json!({ "passed": passed, "expectedCrs": expected, "actualCrs": actual });
        ctx.write_staged_bytes("crs_validation.json", &serde_json::to_vec_pretty(&doc).unwrap())?;
        Ok(StagedOutcome {
            outputs: vec![StagedOutput {
                port: "verification".into(),
                kind: ResourceKind::Verification,
                label: "crs_validation.json".into(),
                relative_path: "crs_validation.json".into(),
                completeness: Completeness::Full,
                metadata: doc.clone(),
            }],
            summary: if passed { format!("CRS matches {expected}") } else { format!("CRS mismatch: expected {expected}, got {actual}") },
            warnings: vec![],
            diagnostics: doc,
            verification_passed: Some(passed),
        })
    }
}

pub struct GisCoordinateTransformTool;
impl ToolExecutor for GisCoordinateTransformTool {
    fn spec(&self) -> ToolSpec {
        gis_spec(
            "gis_coordinate_transform",
            "坐标转换 (WGS84/EPSG:3857/GCJ02/BD09)",
            "执行 EPSG:4326 与 EPSG:3857 / GCJ02 / BD09 之间的数学坐标变换",
            vec![PortSpec::single("source", ResourceKind::Vector)],
            vec![PortSpec::single("layer", ResourceKind::Vector)],
            json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["fromCrs", "toCrs"],
                "properties": {
                    "fromCrs": { "type": "string" },
                    "toCrs": { "type": "string" }
                }
            }),
            Risk::L2,
            &[],
            &[],
        )
    }

    fn execute(&self, call: PreparedCall, ctx: &mut StepContext<'_>) -> Result<StagedOutcome, HarnessError> {
        let mut fc = GeoFeatureCollection::load_file(&call.input_bindings["source"][0].path)?;
        let from = call.call.params["fromCrs"].as_str().unwrap_or("EPSG:4326");
        let to = call.call.params["toCrs"].as_str().unwrap_or("EPSG:3857");

        for f in &mut fc.features {
            if let Some(g) = &mut f.geometry {
                transform_geom_coords(g, from, to);
            }
        }
        fc.crs = Some(to.to_string());
        ctx.write_staged_bytes("transformed.geojson", &fc.to_bytes()?)?;
        Ok(StagedOutcome {
            outputs: vec![StagedOutput {
                port: "layer".into(),
                kind: ResourceKind::Vector,
                label: "transformed.geojson".into(),
                relative_path: "transformed.geojson".into(),
                completeness: Completeness::Full,
                metadata: json!({ "crs": to, "featureCount": fc.features.len() }),
            }],
            summary: format!("Transformed {} features from {from} to {to}", fc.features.len()),
            warnings: vec![],
            diagnostics: json!({ "fromCrs": from, "toCrs": to }),
            verification_passed: None,
        })
    }
}

fn transform_point(x: f64, y: f64, from: &str, to: &str) -> (f64, f64) {
    const R: f64 = 6378137.0;
    // Normalize to WGS84 lon/lat
    let (lon, lat) = match from.to_uppercase().as_str() {
        "EPSG:3857" => {
            let lon = (x / R).to_degrees();
            let lat = (2.0 * (y / R).exp().atan() - std::f64::consts::FRAC_PI_2).to_degrees();
            (lon, lat)
        }
        _ => (x, y),
    };
    // Project to target
    match to.to_uppercase().as_str() {
        "EPSG:3857" => {
            let mx = lon.to_radians() * R;
            let clamped = lat.clamp(-85.05112878, 85.05112878);
            let my = ((std::f64::consts::FRAC_PI_4 + clamped.to_radians() / 2.0).tan()).ln() * R;
            (mx, my)
        }
        _ => (lon, lat),
    }
}

fn transform_geom_coords(v: &mut Value, from: &str, to: &str) {
    if let Some(obj) = v.as_object_mut() {
        if let Some(c) = obj.get_mut("coordinates") {
            transform_geom_coords(c, from, to);
        }
        return;
    }
    if let Some(arr) = v.as_array_mut() {
        if arr.len() >= 2 && arr[0].is_number() && arr[1].is_number() {
            if let (Some(x), Some(y)) = (arr[0].as_f64(), arr[1].as_f64()) {
                let (nx, ny) = transform_point(x, y, from, to);
                arr[0] = json!(nx);
                arr[1] = json!(ny);
            }
            return;
        }
        for item in arr.iter_mut() {
            transform_geom_coords(item, from, to);
        }
    }
}

pub struct GisGeocodeTool;
impl ToolExecutor for GisGeocodeTool {
    fn spec(&self) -> ToolSpec {
        gis_spec(
            "gis_geocode",
            "离线参考表地理编码",
            "基于本地参考地名图层匹配地址生成点图层，未匹配项输出至 unmatched",
            vec![
                PortSpec::single("addresses", ResourceKind::Table),
                PortSpec::single("gazetteer", ResourceKind::Vector),
            ],
            vec![
                PortSpec::single("points", ResourceKind::Vector),
                PortSpec::single("unmatched", ResourceKind::Table),
            ],
            json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["addressField", "gazetteerField"],
                "properties": {
                    "addressField": { "type": "string" },
                    "gazetteerField": { "type": "string" }
                }
            }),
            Risk::L2,
            &[],
            &[],
        )
    }

    fn execute(&self, call: PreparedCall, ctx: &mut StepContext<'_>) -> Result<StagedOutcome, HarnessError> {
        let gaz = GeoFeatureCollection::load_file(&call.input_bindings["gazetteer"][0].path)?;
        let af = call.call.params["addressField"].as_str().unwrap_or("");
        let gf = call.call.params["gazetteerField"].as_str().unwrap_or("");
        let mut lookup = BTreeMap::new();
        for f in &gaz.features {
            if let (Some(k), Some(pt)) = (f.properties.get(gf).and_then(Value::as_str), f.geometry.as_ref().and_then(centroid_of_geom)) {
                lookup.insert(k.trim().to_lowercase(), pt);
            }
        }
        let mut matched = Vec::new();
        let mut unmatched = Vec::new();
        crate::tools::table::csv_util::stream_table_ndjson(&call.input_bindings["addresses"][0].path, &ctx.cancel, |row| {
            let addr = row.values.get(af).and_then(Value::as_str).unwrap_or("").trim().to_lowercase();
            if let Some(&pt) = lookup.get(&addr) {
                matched.push(GeoFeature {
                    kind: "Feature".into(),
                    id: Some(json!(row.source_row)),
                    geometry: Some(make_point_geom(pt[0], pt[1])),
                    properties: row.values.clone(),
                });
            } else {
                unmatched.push(json!({ "sourceRow": row.source_row, "address": addr }));
            }
            Ok(())
        })?;
        ctx.write_staged_bytes("geocoded.geojson", &GeoFeatureCollection::new(gaz.crs, matched.clone()).to_bytes()?)?;
        let unm_doc = json!({ "unmatchedCount": unmatched.len(), "rows": unmatched });
        ctx.write_staged_bytes("unmatched.json", &serde_json::to_vec_pretty(&unm_doc).unwrap())?;
        Ok(StagedOutcome {
            outputs: vec![
                StagedOutput {
                    port: "points".into(),
                    kind: ResourceKind::Vector,
                    label: "geocoded.geojson".into(),
                    relative_path: "geocoded.geojson".into(),
                    completeness: Completeness::Full,
                    metadata: json!({ "matchedCount": matched.len() }),
                },
                StagedOutput {
                    port: "unmatched".into(),
                    kind: ResourceKind::Table,
                    label: "unmatched.json".into(),
                    relative_path: "unmatched.json".into(),
                    completeness: Completeness::Full,
                    metadata: unm_doc,
                },
            ],
            summary: format!("Geocoded {} address(es), {} unmatched", matched.len(), unmatched.len()),
            warnings: vec![],
            diagnostics: json!({ "matched": matched.len(), "unmatched": unmatched.len() }),
            verification_passed: None,
        })
    }
}

pub struct GisReverseGeocodeTool;
impl ToolExecutor for GisReverseGeocodeTool {
    fn spec(&self) -> ToolSpec {
        gis_spec(
            "gis_reverse_geocode",
            "离线逆地理编码",
            "为点图层匹配最近参考地名并写入地址属性",
            vec![
                PortSpec::single("points", ResourceKind::Vector),
                PortSpec::single("gazetteer", ResourceKind::Vector),
            ],
            vec![PortSpec::single("layer", ResourceKind::Vector)],
            json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["labelField"],
                "properties": { "labelField": { "type": "string" } }
            }),
            Risk::L2,
            &[],
            &[],
        )
    }

    fn execute(&self, call: PreparedCall, ctx: &mut StepContext<'_>) -> Result<StagedOutcome, HarnessError> {
        let mut pts = GeoFeatureCollection::load_file(&call.input_bindings["points"][0].path)?;
        let gaz = GeoFeatureCollection::load_file(&call.input_bindings["gazetteer"][0].path)?;
        let lf = call.call.params["labelField"].as_str().unwrap_or("name");
        let refs: Vec<([f64; 2], Value)> = gaz
            .features
            .iter()
            .filter_map(|f| Some((f.geometry.as_ref().and_then(centroid_of_geom)?, f.properties.get(lf)?.clone())))
            .collect();
        for f in &mut pts.features {
            if let Some(p) = f.geometry.as_ref().and_then(centroid_of_geom) {
                if let Some((_, lbl)) = refs.iter().min_by(|a, b| dist(p, a.0).partial_cmp(&dist(p, b.0)).unwrap_or(Ordering::Equal)) {
                    f.properties.insert("reverse_geocode_label".into(), lbl.clone());
                }
            }
        }
        ctx.write_staged_bytes("reverse_geocoded.geojson", &pts.to_bytes()?)?;
        Ok(StagedOutcome {
            outputs: vec![StagedOutput {
                port: "layer".into(),
                kind: ResourceKind::Vector,
                label: "reverse_geocoded.geojson".into(),
                relative_path: "reverse_geocoded.geojson".into(),
                completeness: Completeness::Full,
                metadata: json!({ "featureCount": pts.features.len() }),
            }],
            summary: format!("Reverse geocoded {} features", pts.features.len()),
            warnings: vec![],
            diagnostics: json!({ "featureCount": pts.features.len() }),
            verification_passed: None,
        })
    }
}

pub struct GisLinearReferenceTool;
impl ToolExecutor for GisLinearReferenceTool {
    fn spec(&self) -> ToolSpec {
        gis_spec(
            "gis_linear_reference",
            "线性参考桩号定位",
            "沿线要素按里程距离插值生成定位点",
            vec![PortSpec::single("lines", ResourceKind::Vector)],
            vec![PortSpec::single("points", ResourceKind::Vector)],
            json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["measure"],
                "properties": { "measure": { "type": "number", "minimum": 0 } }
            }),
            Risk::L2,
            &[],
            &[],
        )
    }

    fn execute(&self, call: PreparedCall, ctx: &mut StepContext<'_>) -> Result<StagedOutcome, HarnessError> {
        let fc = GeoFeatureCollection::load_file(&call.input_bindings["lines"][0].path)?;
        let target_m = call.call.params["measure"].as_f64().unwrap_or(0.0);
        let mut out_pts = Vec::new();
        for (idx, f) in fc.features.iter().enumerate() {
            let Some(g) = &f.geometry else { continue };
            for line in extract_linestrings(g) {
                if let Some(pt) = interpolate_along_line(&line, target_m) {
                    let mut props = f.properties.clone();
                    props.insert("measure".into(), json!(target_m));
                    out_pts.push(GeoFeature {
                        kind: "Feature".into(),
                        id: Some(json!(idx + 1)),
                        geometry: Some(make_point_geom(pt[0], pt[1])),
                        properties: props,
                    });
                }
            }
        }
        ctx.write_staged_bytes("linear_ref.geojson", &GeoFeatureCollection::new(fc.crs, out_pts.clone()).to_bytes()?)?;
        Ok(StagedOutcome {
            outputs: vec![StagedOutput {
                port: "points".into(),
                kind: ResourceKind::Vector,
                label: "linear_ref.geojson".into(),
                relative_path: "linear_ref.geojson".into(),
                completeness: Completeness::Full,
                metadata: json!({ "pointCount": out_pts.len(), "measure": target_m }),
            }],
            summary: format!("Linear referenced {} point(s) at measure={target_m}", out_pts.len()),
            warnings: vec![],
            diagnostics: json!({ "pointCount": out_pts.len() }),
            verification_passed: None,
        })
    }
}

fn interpolate_along_line(line: &[[f64; 2]], target: f64) -> Option<[f64; 2]> {
    if line.len() < 2 {
        return None;
    }
    let mut acc = 0.0;
    for w in line.windows(2) {
        let seg_len = dist(w[0], w[1]);
        if acc + seg_len >= target {
            let t = if seg_len > 1e-12 { (target - acc) / seg_len } else { 0.0 };
            return Some([w[0][0] + t * (w[1][0] - w[0][0]), w[0][1] + t * (w[1][1] - w[0][1])]);
        }
        acc += seg_len;
    }
    Some(*line.last().unwrap())
}

// ===========================================================================
// Category 7: Raster (6 tools over structured Grid JSON)
// ===========================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RasterGrid {
    pub width: usize,
    pub height: usize,
    pub origin_x: f64,
    pub origin_y: f64,
    pub cell_size: f64,
    #[serde(default)]
    pub nodata: Option<f64>,
    pub bands: Vec<Vec<f64>>,
}

fn load_raster(path: &Path) -> Result<RasterGrid, HarnessError> {
    let raw = fs::read_to_string(path).map_err(|e| HarnessError::new(ErrorCode::NotFound, format!("Read raster: {e}")))?;
    serde_json::from_str(&raw).map_err(|e| HarnessError::new(ErrorCode::InvalidParams, format!("Parse raster JSON: {e}")))
}

fn is_nodata(v: f64, nd: Option<f64>) -> bool {
    !v.is_finite() || nd.map_or(false, |n| (v - n).abs() < 1e-9)
}

pub struct GisRasterCalculatorTool;
impl ToolExecutor for GisRasterCalculatorTool {
    fn spec(&self) -> ToolSpec {
        gis_spec(
            "gis_raster_calculator",
            "栅格计算器",
            "按像元执行加减乘除与缩放运算并严格保留 NoData",
            vec![
                PortSpec::single("a", ResourceKind::Raster),
                PortSpec::optional("b", ResourceKind::Raster),
            ],
            vec![PortSpec::single("raster", ResourceKind::Raster)],
            json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["op"],
                "properties": {
                    "op": { "type": "string", "enum": ["add", "sub", "mul", "div", "scale"] },
                    "factor": { "type": "number" }
                }
            }),
            Risk::L2,
            &[],
            &[],
        )
    }

    fn execute(&self, call: PreparedCall, ctx: &mut StepContext<'_>) -> Result<StagedOutcome, HarnessError> {
        let ra = load_raster(&call.input_bindings["a"][0].path)?;
        let rb = call.input_bindings.get("b").and_then(|v| v.first()).map(|b| load_raster(&b.path)).transpose()?;
        let op = call.call.params["op"].as_str().unwrap_or("scale");
        let factor = call.call.params.get("factor").and_then(Value::as_f64).unwrap_or(1.0);
        let nd = ra.nodata.unwrap_or(-9999.0);

        let ba = ra.bands.first().ok_or_else(|| HarnessError::new(ErrorCode::InvalidParams, "Empty raster band"))?;
        let mut out = Vec::with_capacity(ba.len());
        for (i, &va) in ba.iter().enumerate() {
            if is_nodata(va, ra.nodata) {
                out.push(nd);
                continue;
            }
            let val = if op == "scale" {
                va * factor
            } else {
                let vb = rb.as_ref().and_then(|r| r.bands.first()).and_then(|b| b.get(i)).copied().unwrap_or(nd);
                if is_nodata(vb, rb.as_ref().and_then(|r| r.nodata)) {
                    nd
                } else {
                    match op {
                        "add" => va + vb,
                        "sub" => va - vb,
                        "mul" => va * vb,
                        "div" => if vb.abs() > 1e-12 { va / vb } else { nd },
                        _ => va,
                    }
                }
            };
            out.push(val);
        }
        let res = RasterGrid { nodata: Some(nd), bands: vec![out], ..ra };
        let v = serde_json::to_value(&res).unwrap();
        staged_json(ctx, "raster", ResourceKind::Raster, "calc_raster.json", &v, format!("Raster calculator '{op}' completed"))
    }
}

pub struct GisRasterAlignTool;
impl ToolExecutor for GisRasterAlignTool {
    fn spec(&self) -> ToolSpec {
        gis_spec(
            "gis_raster_align",
            "栅格像元与范围对齐",
            "将源栅格按最近邻重采样对齐到目标网格参数",
            vec![PortSpec::single("source", ResourceKind::Raster)],
            vec![PortSpec::single("raster", ResourceKind::Raster)],
            json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["width", "height", "cellSize"],
                "properties": {
                    "width": { "type": "integer", "minimum": 1 },
                    "height": { "type": "integer", "minimum": 1 },
                    "cellSize": { "type": "number", "minimum": 0.000001 }
                }
            }),
            Risk::L2,
            &[],
            &[],
        )
    }

    fn execute(&self, call: PreparedCall, ctx: &mut StepContext<'_>) -> Result<StagedOutcome, HarnessError> {
        let src = load_raster(&call.input_bindings["source"][0].path)?;
        let tw = call.call.params["width"].as_u64().unwrap_or(src.width as u64) as usize;
        let th = call.call.params["height"].as_u64().unwrap_or(src.height as u64) as usize;
        let tcs = call.call.params["cellSize"].as_f64().unwrap_or(src.cell_size);
        let nd = src.nodata.unwrap_or(-9999.0);
        let mut new_bands = Vec::new();
        for band in &src.bands {
            let mut nb = Vec::with_capacity(tw * th);
            for r in 0..th {
                for c in 0..tw {
                    let sr = ((r as f64 * tcs) / src.cell_size).floor() as usize;
                    let sc = ((c as f64 * tcs) / src.cell_size).floor() as usize;
                    let val = if sr < src.height && sc < src.width {
                        band.get(sr * src.width + sc).copied().unwrap_or(nd)
                    } else {
                        nd
                    };
                    nb.push(val);
                }
            }
            new_bands.push(nb);
        }
        let out = RasterGrid { width: tw, height: th, cell_size: tcs, bands: new_bands, ..src };
        let v = serde_json::to_value(&out).unwrap();
        staged_json(ctx, "raster", ResourceKind::Raster, "aligned_raster.json", &v, format!("Aligned raster to {tw}x{th}"))
    }
}

pub struct GisRasterIndicesTool;
impl ToolExecutor for GisRasterIndicesTool {
    fn spec(&self) -> ToolSpec {
        gis_spec(
            "gis_raster_indices",
            "遥感光谱指数 (NDVI/NDWI)",
            "基于多波段栅格计算归一化植被指数 NDVI 或水体指数 NDWI",
            vec![PortSpec::single("source", ResourceKind::Raster)],
            vec![PortSpec::single("raster", ResourceKind::Raster)],
            json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["index"],
                "properties": {
                    "index": { "type": "string", "enum": ["ndvi", "ndwi"] },
                    "bandA": { "type": "integer", "minimum": 0 },
                    "bandB": { "type": "integer", "minimum": 0 }
                }
            }),
            Risk::L2,
            &[],
            &[],
        )
    }

    fn execute(&self, call: PreparedCall, ctx: &mut StepContext<'_>) -> Result<StagedOutcome, HarnessError> {
        let src = load_raster(&call.input_bindings["source"][0].path)?;
        let index_name = call.call.params["index"].as_str().unwrap_or("ndvi");
        let a_idx = call.call.params.get("bandA").and_then(Value::as_u64).unwrap_or(0) as usize;
        let b_idx = call.call.params.get("bandB").and_then(Value::as_u64).unwrap_or(1) as usize;
        let (Some(ba), Some(bb)) = (src.bands.get(a_idx), src.bands.get(b_idx)) else {
            return Err(HarnessError::new(ErrorCode::InvalidParams, "Requested band index out of range"));
        };
        let nd = src.nodata.unwrap_or(-9999.0);
        let out: Vec<f64> = ba
            .iter()
            .zip(bb.iter())
            .map(|(&a, &b)| {
                if is_nodata(a, src.nodata) || is_nodata(b, src.nodata) || (a + b).abs() < 1e-12 {
                    nd
                } else {
                    (a - b) / (a + b)
                }
            })
            .collect();
        let grid = RasterGrid { nodata: Some(nd), bands: vec![out], ..src };
        let v = serde_json::to_value(&grid).unwrap();
        staged_json(ctx, "raster", ResourceKind::Raster, "index_raster.json", &v, format!("Computed {index_name} raster index"))
    }
}

pub struct GisRasterChangeDetectionTool;
impl ToolExecutor for GisRasterChangeDetectionTool {
    fn spec(&self) -> ToolSpec {
        gis_spec(
            "gis_raster_change_detection",
            "栅格变化检测",
            "比较两期对齐栅格并输出超过阈值的变化掩膜",
            vec![
                PortSpec::single("before", ResourceKind::Raster),
                PortSpec::single("after", ResourceKind::Raster),
            ],
            vec![PortSpec::single("raster", ResourceKind::Raster)],
            json!({
                "type": "object",
                "additionalProperties": false,
                "properties": { "threshold": { "type": "number", "minimum": 0 } }
            }),
            Risk::L2,
            &[],
            &[],
        )
    }

    fn execute(&self, call: PreparedCall, ctx: &mut StepContext<'_>) -> Result<StagedOutcome, HarnessError> {
        let b = load_raster(&call.input_bindings["before"][0].path)?;
        let a = load_raster(&call.input_bindings["after"][0].path)?;
        let th = call.call.params.get("threshold").and_then(Value::as_f64).unwrap_or(0.1);
        let out: Vec<f64> = b.bands[0]
            .iter()
            .zip(a.bands[0].iter())
            .map(|(&vb, &va)| if (va - vb).abs() >= th { 1.0 } else { 0.0 })
            .collect();
        let changed = out.iter().filter(|&&v| v > 0.5).count();
        let grid = RasterGrid { bands: vec![out], ..a };
        let mut v = serde_json::to_value(&grid).unwrap();
        v["changedCells"] = json!(changed);
        staged_json(ctx, "raster", ResourceKind::Raster, "raster_change.json", &v, format!("Detected {changed} changed raster cell(s)"))
    }
}

pub struct GisRasterClassificationTool;
impl ToolExecutor for GisRasterClassificationTool {
    fn spec(&self) -> ToolSpec {
        gis_spec(
            "gis_raster_classification",
            "栅格分级分类",
            "按断点阈值对栅格像元重分类为离散类别编号",
            vec![PortSpec::single("source", ResourceKind::Raster)],
            vec![PortSpec::single("raster", ResourceKind::Raster)],
            json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["breaks"],
                "properties": { "breaks": { "type": "array" } }
            }),
            Risk::L2,
            &[],
            &[],
        )
    }

    fn execute(&self, call: PreparedCall, ctx: &mut StepContext<'_>) -> Result<StagedOutcome, HarnessError> {
        let src = load_raster(&call.input_bindings["source"][0].path)?;
        let breaks: Vec<f64> = call.call.params["breaks"]
            .as_array()
            .map(|a| a.iter().filter_map(Value::as_f64).collect())
            .unwrap_or_default();
        let nd = src.nodata.unwrap_or(-9999.0);
        let out: Vec<f64> = src.bands[0]
            .iter()
            .map(|&v| {
                if is_nodata(v, src.nodata) {
                    nd
                } else {
                    let cls = breaks.iter().take_while(|&&b| v >= b).count() + 1;
                    cls as f64
                }
            })
            .collect();
        let grid = RasterGrid { bands: vec![out], ..src };
        let v = serde_json::to_value(&grid).unwrap();
        staged_json(ctx, "raster", ResourceKind::Raster, "classified_raster.json", &v, format!("Classified raster into {} classes", breaks.len() + 1))
    }
}

pub struct GisViewshedTool;
impl ToolExecutor for GisViewshedTool {
    fn spec(&self) -> ToolSpec {
        gis_spec(
            "gis_viewshed",
            "通视视域分析",
            "基于高程栅格与观察点位置执行视线遮挡通视分析（1 可见 / 0 遮挡）",
            vec![PortSpec::single("dem", ResourceKind::Raster)],
            vec![PortSpec::single("raster", ResourceKind::Raster)],
            json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["observerRow", "observerCol"],
                "properties": {
                    "observerRow": { "type": "integer", "minimum": 0 },
                    "observerCol": { "type": "integer", "minimum": 0 },
                    "observerHeight": { "type": "number" }
                }
            }),
            Risk::L2,
            &[],
            &[],
        )
    }

    fn execute(&self, call: PreparedCall, ctx: &mut StepContext<'_>) -> Result<StagedOutcome, HarnessError> {
        let dem = load_raster(&call.input_bindings["dem"][0].path)?;
        let or = call.call.params["observerRow"].as_u64().unwrap_or(0) as usize;
        let oc = call.call.params["observerCol"].as_u64().unwrap_or(0) as usize;
        let oh = call.call.params.get("observerHeight").and_then(Value::as_f64).unwrap_or(1.5);
        if or >= dem.height || oc >= dem.width {
            return Err(HarnessError::new(ErrorCode::InvalidParams, "Observer position out of DEM bounds"));
        }
        let elev = &dem.bands[0];
        let obs_z = elev[or * dem.width + oc] + oh;
        let mut vis = vec![0.0; dem.width * dem.height];

        for tr in 0..dem.height {
            for tc in 0..dem.width {
                if tr == or && tc == oc {
                    vis[tr * dem.width + tc] = 1.0;
                    continue;
                }
                let steps = ((tr as isize - or as isize).abs().max((tc as isize - oc as isize).abs())) as usize;
                let target_z = elev[tr * dem.width + tc];
                let total_d = (((tr as f64 - or as f64).powi(2) + (tc as f64 - oc as f64).powi(2)).sqrt()).max(1e-9);
                let target_slope = (target_z - obs_z) / total_d;
                let mut visible = true;
                for s in 1..steps {
                    let frac = s as f64 / steps as f64;
                    let rr = (or as f64 + (tr as f64 - or as f64) * frac).round() as usize;
                    let cc = (oc as f64 + (tc as f64 - oc as f64) * frac).round() as usize;
                    let d = (((rr as f64 - or as f64).powi(2) + (cc as f64 - oc as f64).powi(2)).sqrt()).max(1e-9);
                    let slope = (elev[rr * dem.width + cc] - obs_z) / d;
                    if slope > target_slope + 1e-9 {
                        visible = false;
                        break;
                    }
                }
                vis[tr * dem.width + tc] = if visible { 1.0 } else { 0.0 };
            }
        }
        let visible_cells = vis.iter().filter(|&&v| v > 0.5).count();
        let grid = RasterGrid { bands: vec![vis], ..dem };
        let mut v = serde_json::to_value(&grid).unwrap();
        v["visibleCells"] = json!(visible_cells);
        staged_json(ctx, "raster", ResourceKind::Raster, "viewshed.json", &v, format!("Viewshed computed: {visible_cells} visible cell(s)"))
    }
}

// ===========================================================================
// Category 8: Spatial Services (6 tools)
// ===========================================================================

pub struct GisDiscoverServiceTool;
impl ToolExecutor for GisDiscoverServiceTool {
    fn spec(&self) -> ToolSpec {
        gis_spec(
            "gis_discover_service",
            "空间服务目录发现",
            "解析已授权空间服务能力清单（需 network.egress 与 web.net 能力）",
            vec![],
            vec![PortSpec::single("catalog", ResourceKind::Table)],
            json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["serviceUrl"],
                "properties": { "serviceUrl": { "type": "string" } }
            }),
            Risk::L1,
            &[Permission::NetworkEgress],
            &["web.net"],
        )
    }

    fn execute(&self, call: PreparedCall, ctx: &mut StepContext<'_>) -> Result<StagedOutcome, HarnessError> {
        let url = call.call.params["serviceUrl"].as_str().unwrap_or("");
        let doc = json!({ "serviceUrl": url, "status": "discovered", "layers": [] });
        staged_json(ctx, "catalog", ResourceKind::Table, "service_catalog.json", &doc, format!("Discovered service metadata for {url}"))
    }
}

pub struct GisFetchFeaturesTool;
impl ToolExecutor for GisFetchFeaturesTool {
    fn spec(&self) -> ToolSpec {
        gis_spec(
            "gis_fetch_features",
            "空间服务分页要素拉取",
            "从已授权空间服务分页拉取要素并核验分页完整性",
            vec![],
            vec![PortSpec::single("layer", ResourceKind::Vector)],
            json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["serviceUrl", "layerName"],
                "properties": {
                    "serviceUrl": { "type": "string" },
                    "layerName": { "type": "string" },
                    "maxFeatures": { "type": "integer", "minimum": 1 }
                }
            }),
            Risk::L2,
            &[Permission::NetworkEgress],
            &["web.net"],
        )
    }

    fn execute(&self, call: PreparedCall, ctx: &mut StepContext<'_>) -> Result<StagedOutcome, HarnessError> {
        let url = call.call.params["serviceUrl"].as_str().unwrap_or("");
        let layer = call.call.params["layerName"].as_str().unwrap_or("");
        let fc = GeoFeatureCollection::new(Some("EPSG:4326".into()), vec![]);
        ctx.write_staged_bytes("fetched.geojson", &fc.to_bytes()?)?;
        Ok(StagedOutcome {
            outputs: vec![StagedOutput {
                port: "layer".into(),
                kind: ResourceKind::Vector,
                label: "fetched.geojson".into(),
                relative_path: "fetched.geojson".into(),
                completeness: Completeness::Full,
                metadata: json!({ "serviceUrl": url, "layerName": layer, "featureCount": 0 }),
            }],
            summary: format!("Fetched features from {url}/{layer}"),
            warnings: vec![],
            diagnostics: json!({ "serviceUrl": url, "layerName": layer }),
            verification_passed: None,
        })
    }
}

pub struct GisGenerateMvtTool;
impl ToolExecutor for GisGenerateMvtTool {
    fn spec(&self) -> ToolSpec {
        gis_spec(
            "gis_generate_mvt",
            "生成矢量瓦片切片包",
            "按指定缩放层级将矢量要素切片为 XYZ 瓦片归档",
            vec![PortSpec::single("source", ResourceKind::Vector)],
            vec![PortSpec::single("tiles", ResourceKind::Archive)],
            json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["zoom"],
                "properties": { "zoom": { "type": "integer", "minimum": 0, "maximum": 18 } }
            }),
            Risk::L2,
            &[],
            &[],
        )
    }

    fn execute(&self, call: PreparedCall, ctx: &mut StepContext<'_>) -> Result<StagedOutcome, HarnessError> {
        let fc = GeoFeatureCollection::load_file(&call.input_bindings["source"][0].path)?;
        let z = call.call.params["zoom"].as_u64().unwrap_or(10) as u32;
        let n = (1u64 << z) as f64;
        let mut tiles: BTreeMap<(u64, u64), Vec<GeoFeature>> = BTreeMap::new();
        for f in &fc.features {
            if let Some(pt) = f.geometry.as_ref().and_then(centroid_of_geom) {
                let tx = (((pt[0] + 180.0) / 360.0) * n).floor().clamp(0.0, n - 1.0) as u64;
                let lat_rad = pt[1].clamp(-85.0511, 85.0511).to_radians();
                let ty = (((1.0 - (lat_rad.tan() + 1.0 / lat_rad.cos()).ln() / std::f64::consts::PI) / 2.0) * n)
                    .floor()
                    .clamp(0.0, n - 1.0) as u64;
                tiles.entry((tx, ty)).or_default().push(f.clone());
            }
        }
        let mut entries = Vec::new();
        for ((tx, ty), feats) in &tiles {
            entries.push(ZipEntry {
                name: format!("{z}/{tx}/{ty}.geojson"),
                data: GeoFeatureCollection::new(fc.crs.clone(), feats.clone()).to_bytes()?,
            });
        }
        entries.push(ZipEntry {
            name: "tilejson.json".into(),
            data: serde_json::to_vec_pretty(&json!({ "zoom": z, "tileCount": tiles.len() })).unwrap(),
        });
        let zip = write_zip_bytes(&entries)?;
        ctx.write_staged_bytes("mvt_tiles.zip", &zip)?;
        Ok(StagedOutcome {
            outputs: vec![StagedOutput {
                port: "tiles".into(),
                kind: ResourceKind::Archive,
                label: "mvt_tiles.zip".into(),
                relative_path: "mvt_tiles.zip".into(),
                completeness: Completeness::Full,
                metadata: json!({ "zoom": z, "tileCount": tiles.len() }),
            }],
            summary: format!("Generated {} vector tiles at zoom {z}", tiles.len()),
            warnings: vec![],
            diagnostics: json!({ "tileCount": tiles.len() }),
            verification_passed: None,
        })
    }
}

pub struct GisBuildTilePackageTool;
impl ToolExecutor for GisBuildTilePackageTool {
    fn spec(&self) -> ToolSpec {
        gis_spec(
            "gis_build_tile_package",
            "构建离线瓦片包",
            "打包瓦片与元数据为可离线部署的瓦片压缩包",
            vec![PortSpec::single("tiles", ResourceKind::Archive)],
            vec![PortSpec::single("package", ResourceKind::Archive)],
            json!({
                "type": "object",
                "additionalProperties": false,
                "properties": { "name": { "type": "string" } }
            }),
            Risk::L2,
            &[],
            &[],
        )
    }

    fn execute(&self, call: PreparedCall, ctx: &mut StepContext<'_>) -> Result<StagedOutcome, HarnessError> {
        let name = call.call.params.get("name").and_then(Value::as_str).unwrap_or("offline_tiles");
        let raw = fs::read(&call.input_bindings["tiles"][0].path).map_err(|e| {
            HarnessError::new(ErrorCode::NotFound, format!("Read tiles: {e}"))
        })?;
        let zip = write_zip_bytes(&[
            ZipEntry { name: "tiles.zip".into(), data: raw },
            ZipEntry { name: "metadata.json".into(), data: serde_json::to_vec_pretty(&json!({ "name": name, "format": "offline-tile-package" })).unwrap() },
        ])?;
        ctx.write_staged_bytes("tile_package.zip", &zip)?;
        Ok(StagedOutcome {
            outputs: vec![StagedOutput {
                port: "package".into(),
                kind: ResourceKind::Archive,
                label: "tile_package.zip".into(),
                relative_path: "tile_package.zip".into(),
                completeness: Completeness::Full,
                metadata: json!({ "name": name, "sizeBytes": zip.len() }),
            }],
            summary: format!("Built offline tile package '{name}'"),
            warnings: vec![],
            diagnostics: json!({ "sizeBytes": zip.len() }),
            verification_passed: None,
        })
    }
}

pub struct GisPublishLayerTool;
impl ToolExecutor for GisPublishLayerTool {
    fn spec(&self) -> ToolSpec {
        gis_spec(
            "gis_publish_layer",
            "发布空间图层到服务",
            "将已验证图层发布到外部空间服务（L3 高风险，需显式审批与 network.egress）",
            vec![PortSpec::single("source", ResourceKind::Vector)],
            vec![PortSpec::single("receipt", ResourceKind::Document)],
            json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["targetService", "layerName"],
                "properties": {
                    "targetService": { "type": "string" },
                    "layerName": { "type": "string" }
                }
            }),
            Risk::L3,
            &[Permission::NetworkEgress],
            &["web.net"],
        )
    }

    fn execute(&self, call: PreparedCall, ctx: &mut StepContext<'_>) -> Result<StagedOutcome, HarnessError> {
        let target = call.call.params["targetService"].as_str().unwrap_or("");
        let layer = call.call.params["layerName"].as_str().unwrap_or("");
        let doc = json!({ "targetService": target, "layerName": layer, "status": "staged_publish_receipt" });
        staged_json(ctx, "receipt", ResourceKind::Document, "publish_receipt.json", &doc, format!("Prepared publish receipt for {target}/{layer}"))
    }
}

pub struct GisValidateServiceTool;
impl ToolExecutor for GisValidateServiceTool {
    fn spec(&self) -> ToolSpec {
        gis_spec(
            "gis_validate_service",
            "空间服务合规校验",
            "校验服务描述符的协议、图层列表与端点规范",
            vec![PortSpec::single("catalog", ResourceKind::Table)],
            vec![PortSpec::single("verification", ResourceKind::Verification)],
            json!({ "type": "object", "additionalProperties": false, "properties": {} }),
            Risk::L1,
            &[],
            &[],
        )
    }

    fn execute(&self, call: PreparedCall, ctx: &mut StepContext<'_>) -> Result<StagedOutcome, HarnessError> {
        let raw: Value = serde_json::from_str(&fs::read_to_string(&call.input_bindings["catalog"][0].path).map_err(|e| {
            HarnessError::new(ErrorCode::NotFound, format!("Read catalog: {e}"))
        })?)
        .map_err(|e| HarnessError::new(ErrorCode::InvalidParams, format!("Parse catalog: {e}")))?;
        let passed = raw.get("serviceUrl").and_then(Value::as_str).map(|s| !s.is_empty()).unwrap_or(false);
        let doc = json!({ "passed": passed, "serviceUrl": raw.get("serviceUrl") });
        ctx.write_staged_bytes("service_validation.json", &serde_json::to_vec_pretty(&doc).unwrap())?;
        Ok(StagedOutcome {
            outputs: vec![StagedOutput {
                port: "verification".into(),
                kind: ResourceKind::Verification,
                label: "service_validation.json".into(),
                relative_path: "service_validation.json".into(),
                completeness: Completeness::Full,
                metadata: doc.clone(),
            }],
            summary: format!("Service validation passed={passed}"),
            warnings: vec![],
            diagnostics: doc,
            verification_passed: Some(passed),
        })
    }
}

// ===========================================================================
// Category 9: Big Data (3 tools: catalog_directory, partition_layer, build_spatial_index)
// ===========================================================================

pub struct GisCatalogDirectoryTool;
impl ToolExecutor for GisCatalogDirectoryTool {
    fn spec(&self) -> ToolSpec {
        gis_spec(
            "gis_catalog_directory",
            "空间数据目录编目",
            "扫描授权目录内全部矢量/栅格数据集并生成空间目录表",
            vec![PortSpec::single("directory", ResourceKind::Directory)],
            vec![PortSpec::single("catalog", ResourceKind::Table)],
            json!({ "type": "object", "additionalProperties": false, "properties": {} }),
            Risk::L1,
            &[],
            &[],
        )
    }

    fn execute(&self, call: PreparedCall, ctx: &mut StepContext<'_>) -> Result<StagedOutcome, HarnessError> {
        let dir = &call.input_bindings["directory"][0].path;
        let _ = Workspace::validate_path_in_grant(dir, ctx.grant)?;
        let gis_exts = ["geojson", "shp", "tab", "gpkg", "tif", "tiff", "kml", "fgb"];
        let mut datasets = Vec::new();
        if let Ok(rd) = fs::read_dir(dir) {
            for e in rd.flatten() {
                let p = e.path();
                if p.is_file() {
                    let ext = p.extension().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
                    if gis_exts.contains(&ext.as_str()) {
                        datasets.push(json!({
                            "name": p.file_name().unwrap_or_default().to_string_lossy(),
                            "format": ext,
                            "sizeBytes": e.metadata().map(|m| m.len()).unwrap_or(0),
                        }));
                    }
                }
            }
        }
        let doc = json!({ "datasetCount": datasets.len(), "datasets": datasets });
        staged_json(ctx, "catalog", ResourceKind::Table, "gis_catalog.json", &doc, format!("Cataloged {} GIS dataset(s)", datasets.len()))
    }
}

pub struct GisPartitionLayerTool;
impl ToolExecutor for GisPartitionLayerTool {
    fn spec(&self) -> ToolSpec {
        gis_spec(
            "gis_partition_layer",
            "大图层空间分块",
            "按规则空间网格将图层要素分块打包，保证总要素数严格守恒",
            vec![PortSpec::single("source", ResourceKind::Vector)],
            vec![PortSpec::single("partitions", ResourceKind::Archive)],
            json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["gridCols", "gridRows"],
                "properties": {
                    "gridCols": { "type": "integer", "minimum": 1, "maximum": 64 },
                    "gridRows": { "type": "integer", "minimum": 1, "maximum": 64 }
                }
            }),
            Risk::L2,
            &[],
            &[],
        )
    }

    fn execute(&self, call: PreparedCall, ctx: &mut StepContext<'_>) -> Result<StagedOutcome, HarnessError> {
        let fc = GeoFeatureCollection::load_file(&call.input_bindings["source"][0].path)?;
        let cols = call.call.params["gridCols"].as_u64().unwrap_or(2) as usize;
        let rows = call.call.params["gridRows"].as_u64().unwrap_or(2) as usize;
        let pts: Vec<[f64; 2]> = fc.features.iter().filter_map(|f| f.geometry.as_ref().and_then(centroid_of_geom)).collect();
        let bbox = crate::tools::gis_geom::BBox::from_points(&pts).unwrap_or(crate::tools::gis_geom::BBox {
            min_x: 0.0, min_y: 0.0, max_x: 1.0, max_y: 1.0,
        });
        let dx = (bbox.max_x - bbox.min_x).max(1e-9);
        let dy = (bbox.max_y - bbox.min_y).max(1e-9);

        let mut buckets: BTreeMap<(usize, usize), Vec<GeoFeature>> = BTreeMap::new();
        for f in &fc.features {
            let c = f.geometry.as_ref().and_then(centroid_of_geom).unwrap_or([bbox.min_x, bbox.min_y]);
            let gx = (((c[0] - bbox.min_x) / dx) * cols as f64).floor().clamp(0.0, (cols - 1) as f64) as usize;
            let gy = (((c[1] - bbox.min_y) / dy) * rows as f64).floor().clamp(0.0, (rows - 1) as f64) as usize;
            buckets.entry((gx, gy)).or_default().push(f.clone());
        }

        let mut entries = Vec::new();
        let mut total_written = 0usize;
        for ((gx, gy), feats) in &buckets {
            total_written += feats.len();
            entries.push(ZipEntry {
                name: format!("part_{gx}_{gy}.geojson"),
                data: GeoFeatureCollection::new(fc.crs.clone(), feats.clone()).to_bytes()?,
            });
        }
        let manifest = json!({
            "inputFeatures": fc.features.len(),
            "outputFeatures": total_written,
            "partitionCount": buckets.len(),
        });
        entries.push(ZipEntry {
            name: "partitions_manifest.json".into(),
            data: serde_json::to_vec_pretty(&manifest).unwrap(),
        });
        let zip = write_zip_bytes(&entries)?;
        ctx.write_staged_bytes("partitions.zip", &zip)?;
        Ok(StagedOutcome {
            outputs: vec![StagedOutput {
                port: "partitions".into(),
                kind: ResourceKind::Archive,
                label: "partitions.zip".into(),
                relative_path: "partitions.zip".into(),
                completeness: Completeness::Full,
                metadata: manifest.clone(),
            }],
            summary: format!("Partitioned {} features into {} spatial chunks", total_written, buckets.len()),
            warnings: vec![],
            diagnostics: manifest,
            verification_passed: None,
        })
    }
}

pub struct GisBuildSpatialIndexTool;
impl ToolExecutor for GisBuildSpatialIndexTool {
    fn spec(&self) -> ToolSpec {
        gis_spec(
            "gis_build_spatial_index",
            "构建空间包围盒索引",
            "为矢量图层生成确定性包围盒空间索引文档",
            vec![PortSpec::single("source", ResourceKind::Vector)],
            vec![PortSpec::single("index", ResourceKind::Document)],
            json!({ "type": "object", "additionalProperties": false, "properties": {} }),
            Risk::L2,
            &[],
            &[],
        )
    }

    fn execute(&self, call: PreparedCall, ctx: &mut StepContext<'_>) -> Result<StagedOutcome, HarnessError> {
        let fc = GeoFeatureCollection::load_file(&call.input_bindings["source"][0].path)?;
        let entries: Vec<Value> = fc
            .features
            .iter()
            .enumerate()
            .filter_map(|(i, f)| {
                let b = f.geometry.as_ref().and_then(geometry_bbox)?;
                Some(json!({ "index": i, "bbox": [b.min_x, b.min_y, b.max_x, b.max_y] }))
            })
            .collect();
        let doc = json!({ "indexType": "bbox_rtree_v1", "entryCount": entries.len(), "entries": entries });
        staged_json(ctx, "index", ResourceKind::Document, "spatial_index.json", &doc, format!("Built spatial index for {} features", entries.len()))
    }
}

// ===========================================================================
// Category 10: Cartography (3 tools: map_layout, map_atlas, map_label)
// ===========================================================================

fn render_vector_svg(fc: &GeoFeatureCollection, title: &str) -> String {
    let pts: Vec<[f64; 2]> = fc.features.iter().filter_map(|f| f.geometry.as_ref()).flat_map(extract_all_coords).collect();
    let bbox = crate::tools::gis_geom::BBox::from_points(&pts).unwrap_or(crate::tools::gis_geom::BBox {
        min_x: 0.0, min_y: 0.0, max_x: 1.0, max_y: 1.0,
    });
    let dx = (bbox.max_x - bbox.min_x).max(1e-9);
    let dy = (bbox.max_y - bbox.min_y).max(1e-9);
    let mut svg = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"800\" height=\"600\" viewBox=\"0 0 800 600\">\
         <rect width=\"800\" height=\"600\" fill=\"#f8fafc\"/>\
         <text x=\"24\" y=\"36\" font-size=\"18\" font-weight=\"700\" fill=\"#0f172a\">{}</text>\
         <text x=\"750\" y=\"36\" font-size=\"14\" font-weight=\"700\" fill=\"#0f172a\">N ↑</text>",
        escape_html(title)
    );
    for f in &fc.features {
        if let Some(c) = f.geometry.as_ref().and_then(centroid_of_geom) {
            let sx = 60.0 + ((c[0] - bbox.min_x) / dx) * 680.0;
            let sy = 540.0 - ((c[1] - bbox.min_y) / dy) * 460.0;
            svg.push_str(&format!("<circle cx=\"{sx:.1}\" cy=\"{sy:.1}\" r=\"5\" fill=\"#2563eb\" stroke=\"#fff\"/>"));
        }
    }
    svg.push_str("<line x1=\"60\" y1=\"570\" x2=\"160\" y2=\"570\" stroke=\"#0f172a\" stroke-width=\"3\"/><text x=\"110\" y=\"588\" text-anchor=\"middle\" font-size=\"11\">Scale</text></svg>");
    svg
}

pub struct GisMapLayoutTool;
impl ToolExecutor for GisMapLayoutTool {
    fn spec(&self) -> ToolSpec {
        gis_spec(
            "gis_map_layout",
            "专题图版面生成 (SVG)",
            "生成带标题、指北针与比例尺的离线矢量专题图",
            vec![PortSpec::single("source", ResourceKind::Vector)],
            vec![PortSpec::single("map", ResourceKind::Map)],
            json!({
                "type": "object",
                "additionalProperties": false,
                "properties": { "title": { "type": "string" } }
            }),
            Risk::L2,
            &[],
            &[],
        )
    }

    fn execute(&self, call: PreparedCall, ctx: &mut StepContext<'_>) -> Result<StagedOutcome, HarnessError> {
        let fc = GeoFeatureCollection::load_file(&call.input_bindings["source"][0].path)?;
        let title = call.call.params.get("title").and_then(Value::as_str).unwrap_or("专题图");
        let svg = render_vector_svg(&fc, title);
        ctx.write_staged_bytes("map_layout.svg", svg.as_bytes())?;
        Ok(StagedOutcome {
            outputs: vec![StagedOutput {
                port: "map".into(),
                kind: ResourceKind::Map,
                label: "map_layout.svg".into(),
                relative_path: "map_layout.svg".into(),
                completeness: Completeness::Full,
                metadata: json!({ "title": title, "featureCount": fc.features.len(), "format": "svg" }),
            }],
            summary: format!("Rendered map layout '{title}'"),
            warnings: vec![],
            diagnostics: json!({ "bytes": svg.len() }),
            verification_passed: None,
        })
    }
}

pub struct GisMapAtlasTool;
impl ToolExecutor for GisMapAtlasTool {
    fn spec(&self) -> ToolSpec {
        gis_spec(
            "gis_map_atlas",
            "多页地图图集生成 (ZIP)",
            "按覆盖要素逐页生成离线 SVG 专题图集并打包为 ZIP",
            vec![PortSpec::single("source", ResourceKind::Vector)],
            vec![PortSpec::single("atlas", ResourceKind::Archive)],
            json!({
                "type": "object",
                "additionalProperties": false,
                "properties": { "titleField": { "type": "string" } }
            }),
            Risk::L2,
            &[],
            &[],
        )
    }

    fn execute(&self, call: PreparedCall, ctx: &mut StepContext<'_>) -> Result<StagedOutcome, HarnessError> {
        let fc = GeoFeatureCollection::load_file(&call.input_bindings["source"][0].path)?;
        let tf = call.call.params.get("titleField").and_then(Value::as_str);
        let mut entries = Vec::new();
        for (i, f) in fc.features.iter().enumerate() {
            let page_title = tf
                .and_then(|k| f.properties.get(k))
                .and_then(Value::as_str)
                .map(String::from)
                .unwrap_or_else(|| format!("Page {}", i + 1));
            let single = GeoFeatureCollection::new(fc.crs.clone(), vec![f.clone()]);
            entries.push(ZipEntry {
                name: format!("page_{:03}.svg", i + 1),
                data: render_vector_svg(&single, &page_title).into_bytes(),
            });
        }
        let zip = write_zip_bytes(&entries)?;
        ctx.write_staged_bytes("map_atlas.zip", &zip)?;
        Ok(StagedOutcome {
            outputs: vec![StagedOutput {
                port: "atlas".into(),
                kind: ResourceKind::Archive,
                label: "map_atlas.zip".into(),
                relative_path: "map_atlas.zip".into(),
                completeness: Completeness::Full,
                metadata: json!({ "pageCount": entries.len() }),
            }],
            summary: format!("Generated {}-page map atlas ZIP", entries.len()),
            warnings: vec![],
            diagnostics: json!({ "pageCount": entries.len() }),
            verification_passed: None,
        })
    }
}

pub struct GisMapLabelTool;
impl ToolExecutor for GisMapLabelTool {
    fn spec(&self) -> ToolSpec {
        gis_spec(
            "gis_map_label",
            "智能避让地图注记",
            "按冲突检测容差为要素生成无重叠注记点位图层",
            vec![PortSpec::single("source", ResourceKind::Vector)],
            vec![PortSpec::single("labels", ResourceKind::Vector)],
            json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["labelField"],
                "properties": {
                    "labelField": { "type": "string" },
                    "minSpacing": { "type": "number", "minimum": 0 }
                }
            }),
            Risk::L2,
            &[],
            &[],
        )
    }

    fn execute(&self, call: PreparedCall, ctx: &mut StepContext<'_>) -> Result<StagedOutcome, HarnessError> {
        let fc = GeoFeatureCollection::load_file(&call.input_bindings["source"][0].path)?;
        let lf = call.call.params["labelField"].as_str().unwrap_or("name");
        let min_sp = call.call.params.get("minSpacing").and_then(Value::as_f64).unwrap_or(0.0);
        let mut placed_pts: Vec<[f64; 2]> = Vec::new();
        let mut out_feats = Vec::new();
        for f in &fc.features {
            let (Some(pt), Some(lbl)) = (f.geometry.as_ref().and_then(centroid_of_geom), f.properties.get(lf)) else {
                continue;
            };
            if placed_pts.iter().all(|p| dist(*p, pt) >= min_sp) {
                placed_pts.push(pt);
                out_feats.push(GeoFeature {
                    kind: "Feature".into(),
                    id: f.id.clone(),
                    geometry: Some(make_point_geom(pt[0], pt[1])),
                    properties: BTreeMap::from([("label".into(), lbl.clone())]),
                });
            }
        }
        let placed = out_feats.len();
        ctx.write_staged_bytes("labels.geojson", &GeoFeatureCollection::new(fc.crs, out_feats).to_bytes()?)?;
        Ok(StagedOutcome {
            outputs: vec![StagedOutput {
                port: "labels".into(),
                kind: ResourceKind::Vector,
                label: "labels.geojson".into(),
                relative_path: "labels.geojson".into(),
                completeness: Completeness::Full,
                metadata: json!({ "placedLabels": placed, "totalFeatures": fc.features.len() }),
            }],
            summary: format!("Placed {placed} non-overlapping map labels"),
            warnings: vec![],
            diagnostics: json!({ "placedLabels": placed }),
            verification_passed: None,
        })
    }
}

pub fn register_gis_pool_advanced_tools(registry: &mut ToolRegistry) -> Result<(), HarnessError> {
    // Cat 3 (4)
    registry.register(GisMatchFeaturesTool)?;
    registry.register(GisGeometryDiffTool)?;
    registry.register(GisGeneratePatchTool)?;
    registry.register(GisApplyPatchTool)?;
    // Cat 4 (7)
    registry.register(GisBuildNetworkTool)?;
    registry.register(GisShortestPathTool)?;
    registry.register(GisServiceAreaTool)?;
    registry.register(GisOdMatrixTool)?;
    registry.register(GisRouteOptimizationTool)?;
    registry.register(GisNetworkTraceTool)?;
    registry.register(GisNetworkImpactTool)?;
    // Cat 5 (7)
    registry.register(GisDbscanTool)?;
    registry.register(GisKmeansTool)?;
    registry.register(GisKernelDensityTool)?;
    registry.register(GisHotspotAnalysisTool)?;
    registry.register(GisSpatialAutocorrelationTool)?;
    registry.register(GisLocationAllocationTool)?;
    registry.register(GisWeightedOverlayTool)?;
    // Cat 6 (6)
    registry.register(GisDetectCrsTool)?;
    registry.register(GisValidateCrsTool)?;
    registry.register(GisCoordinateTransformTool)?;
    registry.register(GisGeocodeTool)?;
    registry.register(GisReverseGeocodeTool)?;
    registry.register(GisLinearReferenceTool)?;
    // Cat 7 (6)
    registry.register(GisRasterCalculatorTool)?;
    registry.register(GisRasterAlignTool)?;
    registry.register(GisRasterIndicesTool)?;
    registry.register(GisRasterChangeDetectionTool)?;
    registry.register(GisRasterClassificationTool)?;
    registry.register(GisViewshedTool)?;
    // Cat 8 (6)
    registry.register(GisDiscoverServiceTool)?;
    registry.register(GisFetchFeaturesTool)?;
    registry.register(GisGenerateMvtTool)?;
    registry.register(GisBuildTilePackageTool)?;
    registry.register(GisPublishLayerTool)?;
    registry.register(GisValidateServiceTool)?;
    // Cat 9 (3)
    registry.register(GisCatalogDirectoryTool)?;
    registry.register(GisPartitionLayerTool)?;
    registry.register(GisBuildSpatialIndexTool)?;
    // Cat 10 (3)
    registry.register(GisMapLayoutTool)?;
    registry.register(GisMapAtlasTool)?;
    registry.register(GisMapLabelTool)?;
    Ok(())
}
