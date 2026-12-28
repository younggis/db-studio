//! T09: Full-scan V2 GIS Tool Adapters:
//! - `gis_xy_to_points` (full-scan table -> points + rejected ports)
//! - `gis_spatial_join` (explicit left/inner + oneToMany/first + bbox spatial index)
//! - `gis_difference` (true geometry difference, never whole-feature drop)
//! - `gis_group_stats` (full-scan aggregation, no 50,000-row cap)
//! - `gis_topology_check` (per-rule duplicates, overlaps, dangles, invalid_geometry -> issueSet)

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{BufWriter, Write};

use harness_core::{
    Completeness, Effect, ErrorCode, HarnessError, Permission, PortSpec, ResourceKind, RetryPolicy,
    Risk, TaskMode, ToolKind, ToolName, ToolSpec,
};
use serde_json::{json, Value};

use crate::registry::{PreparedCall, StagedOutcome, StagedOutput, StepContext, ToolExecutor, ToolRegistry};
use crate::tools::gis_geom::{
    dist, extract_all_coords, extract_linestrings, geometries_intersect, geometry_bbox,
    make_point_geom, polygon_area, polygon_difference, BBox, GeoFeature, GeoFeatureCollection,
};
use crate::tools::table::csv_util::{stream_table_ndjson, TableRow};

pub struct GisXyToPointsTool;

impl ToolExecutor for GisXyToPointsTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("gis_xy_to_points").unwrap(),
            tool_version: 1,
            kind: ToolKind::Data,
            title: "表格坐标转点图层".into(),
            description: "全量读取表格 XY/经纬度字段生成点图层，越界或非法行输出至 rejected 端口".into(),
            keywords: vec!["xy".into(), "点".into(), "坐标".into(), "points".into()],
            modes: [TaskMode::Spatial, TaskMode::Hybrid].into_iter().collect(),
            inputs: vec![PortSpec::single("table", ResourceKind::Table)],
            outputs: vec![
                PortSpec::single("points", ResourceKind::Vector),
                PortSpec::single("rejected", ResourceKind::Table),
            ],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["xField", "yField", "crs"],
                "properties": {
                    "xField": { "type": "string" },
                    "yField": { "type": "string" },
                    "crs": { "type": "string" }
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
        let table = call
            .input_bindings
            .get("table")
            .and_then(|v| v.first())
            .ok_or_else(|| HarnessError::new(ErrorCode::PortMissing, "Missing 'table' input"))?;

        let x_field = call.call.params["xField"].as_str().unwrap_or("lon");
        let y_field = call.call.params["yField"].as_str().unwrap_or("lat");
        let crs = call.call.params["crs"].as_str().unwrap_or("EPSG:4326");
        let is_wgs84 = crs.eq_ignore_ascii_case("EPSG:4326") || crs.eq_ignore_ascii_case("WGS84");

        let mut features = Vec::new();
        let mut rejected_rows: Vec<TableRow> = Vec::new();
        let mut total_input = 0u64;

        let _cols = stream_table_ndjson(&table.path, &ctx.cancel, |row| {
            total_input += 1;
            let xv = row.values.get(x_field).and_then(value_as_f64);
            let yv = row.values.get(y_field).and_then(value_as_f64);

            let reject_reason: Option<&str> = match (xv, yv) {
                (None, _) | (_, None) => Some("missing_or_non_numeric_coordinate"),
                (Some(x), Some(y)) if !x.is_finite() || !y.is_finite() => {
                    Some("non_finite_coordinate")
                }
                (Some(x), Some(y)) if is_wgs84 && !((-180.0..=180.0).contains(&x) && (-90.0..=90.0).contains(&y)) => {
                    Some("wgs84_coordinate_out_of_bounds")
                }
                _ => None,
            };

            if let Some(reason) = reject_reason {
                let mut vals = row.values.clone();
                vals.insert("__rejectReason".into(), Value::String(reason.to_string()));
                vals.insert("__sourceRow".into(), json!(row.source_row));
                rejected_rows.push(TableRow {
                    source_row: row.source_row,
                    values: vals,
                });
            } else {
                let (x, y) = (xv.unwrap(), yv.unwrap());
                features.push(GeoFeature {
                    kind: "Feature".into(),
                    id: Some(json!(row.source_row)),
                    geometry: Some(make_point_geom(x, y)),
                    properties: row.values.clone(),
                });
            }
            Ok(())
        })?;

        let valid_count = features.len() as u64;
        let rejected_count = rejected_rows.len() as u64;

        let fc = GeoFeatureCollection::new(Some(crs.to_string()), features);
        let geo_bytes = fc.to_bytes()?;
        ctx.write_staged_bytes("points.geojson", &geo_bytes)?;

        // Write rejected rows as NDJSON table
        let rej_path = ctx.stage_path("rejected.ndjson")?;
        let mut w = BufWriter::new(File::create(&rej_path).map_err(|e| {
            HarnessError::new(ErrorCode::InternalError, format!("create rejected: {e}"))
        })?);
        writeln!(
            w,
            "{}",
            json!({ "__tableHeader": true, "columns": ["__sourceRow", "__rejectReason"], "sourceFormat": "rejected" })
        )
        .ok();
        for r in &rejected_rows {
            writeln!(w, "{}", serde_json::to_string(r).unwrap()).ok();
        }
        w.flush().ok();

        Ok(StagedOutcome {
            outputs: vec![
                StagedOutput {
                    port: "points".into(),
                    kind: ResourceKind::Vector,
                    label: "points.geojson".into(),
                    relative_path: "points.geojson".into(),
                    completeness: Completeness::Full,
                    metadata: json!({
                        "crs": crs,
                        "featureCount": valid_count,
                        "inputRows": total_input,
                        "rejectedRows": rejected_count,
                    }),
                },
                StagedOutput {
                    port: "rejected".into(),
                    kind: ResourceKind::Table,
                    label: "rejected.ndjson".into(),
                    relative_path: "rejected.ndjson".into(),
                    completeness: Completeness::Full,
                    metadata: json!({
                        "rowCount": rejected_count,
                        "inputRows": total_input,
                    }),
                },
            ],
            summary: format!(
                "Converted {} valid points ({} rejected out of {} input rows)",
                valid_count, rejected_count, total_input
            ),
            warnings: if rejected_count > 0 {
                vec![format!("{rejected_count} rows rejected due to invalid coordinates")]
            } else {
                vec![]
            },
            diagnostics: json!({
                "inputRows": total_input,
                "validPoints": valid_count,
                "rejectedRows": rejected_count,
            }),
            verification_passed: None,
        })
    }
}

pub struct GisSpatialJoinTool;

impl ToolExecutor for GisSpatialJoinTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("gis_spatial_join").unwrap(),
            tool_version: 1,
            kind: ToolKind::Data,
            title: "空间连接（支持一对多与首匹配）".into(),
            description: "按空间谓词与显式基数连接目标与关联图层，使用包围盒空间索引筛选候选".into(),
            keywords: vec!["空间连接".into(), "spatial".into(), "join".into()],
            modes: [TaskMode::Spatial, TaskMode::Hybrid].into_iter().collect(),
            inputs: vec![
                PortSpec::single("target", ResourceKind::Vector),
                PortSpec::single("join", ResourceKind::Vector),
            ],
            outputs: vec![PortSpec::single("layer", ResourceKind::Vector)],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "joinType": { "type": "string", "enum": ["left", "inner"] },
                    "cardinality": { "type": "string", "enum": ["first", "oneToMany"] },
                    "predicate": { "type": "string", "enum": ["intersects", "contains", "within"] },
                    "joinPrefix": { "type": "string" },
                    "maxOutputFeatures": { "type": "integer", "minimum": 1 }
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
        let target_b = call
            .input_bindings
            .get("target")
            .and_then(|v| v.first())
            .ok_or_else(|| HarnessError::new(ErrorCode::PortMissing, "Missing 'target' vector"))?;
        let join_b = call
            .input_bindings
            .get("join")
            .and_then(|v| v.first())
            .ok_or_else(|| HarnessError::new(ErrorCode::PortMissing, "Missing 'join' vector"))?;

        let target_fc = GeoFeatureCollection::load_file(&target_b.path)?;
        let join_fc = GeoFeatureCollection::load_file(&join_b.path)?;

        let join_type = call
            .call
            .params
            .get("joinType")
            .and_then(Value::as_str)
            .unwrap_or("left");
        let cardinality = call
            .call
            .params
            .get("cardinality")
            .and_then(Value::as_str)
            .unwrap_or("first");
        let join_prefix = call
            .call
            .params
            .get("joinPrefix")
            .and_then(Value::as_str)
            .unwrap_or("join_");
        let max_out = call
            .call
            .params
            .get("maxOutputFeatures")
            .and_then(Value::as_u64)
            .unwrap_or(500_000) as usize;

        // Precompute join bboxes as spatial index candidates
        let join_indexed: Vec<(Option<BBox>, &GeoFeature)> = join_fc
            .features
            .iter()
            .map(|f| (f.geometry.as_ref().and_then(geometry_bbox), f))
            .collect();

        let mut out_features = Vec::new();
        let mut matched_targets = 0u64;
        let mut unmatched_targets = 0u64;

        for (idx, tf) in target_fc.features.iter().enumerate() {
            if idx % 256 == 0 {
                ctx.check_cancelled()?;
            }
            let tb = tf.geometry.as_ref().and_then(geometry_bbox);
            let mut matches: Vec<&GeoFeature> = Vec::new();
            if let (Some(tg), Some(tb_box)) = (&tf.geometry, tb) {
                for (jb_opt, jf) in &join_indexed {
                    let Some(jb) = jb_opt else { continue };
                    if !tb_box.intersects(jb) {
                        continue;
                    }
                    if let Some(jg) = &jf.geometry {
                        if geometries_intersect(tg, jg) {
                            matches.push(jf);
                            if cardinality == "first" {
                                break;
                            }
                        }
                    }
                }
            }

            if matches.is_empty() {
                unmatched_targets += 1;
                if join_type == "left" {
                    out_features.push(tf.clone());
                }
            } else {
                matched_targets += 1;
                for jf in matches {
                    if out_features.len() >= max_out {
                        return Err(HarnessError::new(
                            ErrorCode::BudgetExceeded,
                            format!("Spatial join output exceeded budget of {max_out} features"),
                        ));
                    }
                    let mut props = tf.properties.clone();
                    for (k, v) in &jf.properties {
                        let out_key = if props.contains_key(k) {
                            format!("{join_prefix}{k}")
                        } else {
                            k.clone()
                        };
                        props.insert(out_key, v.clone());
                    }
                    out_features.push(GeoFeature {
                        kind: "Feature".into(),
                        id: None,
                        geometry: tf.geometry.clone(),
                        properties: props,
                    });
                }
            }
        }

        let out_count = out_features.len() as u64;
        let out_fc = GeoFeatureCollection::new(target_fc.crs.clone(), out_features);
        let bytes = out_fc.to_bytes()?;
        ctx.write_staged_bytes("spatial_join.geojson", &bytes)?;

        Ok(StagedOutcome {
            outputs: vec![StagedOutput {
                port: "layer".into(),
                kind: ResourceKind::Vector,
                label: "spatial_join.geojson".into(),
                relative_path: "spatial_join.geojson".into(),
                completeness: Completeness::Full,
                metadata: json!({
                    "crs": out_fc.crs,
                    "featureCount": out_count,
                    "matchedTargets": matched_targets,
                    "unmatchedTargets": unmatched_targets,
                    "joinType": join_type,
                    "cardinality": cardinality,
                }),
            }],
            summary: format!(
                "Spatial join ({join_type}/{cardinality}) produced {out_count} features ({matched_targets} matched, {unmatched_targets} unmatched)"
            ),
            warnings: vec![],
            diagnostics: json!({
                "featureCount": out_count,
                "matchedTargets": matched_targets,
                "unmatchedTargets": unmatched_targets,
            }),
            verification_passed: None,
        })
    }
}

pub struct GisDifferenceTool;

impl ToolExecutor for GisDifferenceTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("gis_difference").unwrap(),
            tool_version: 1,
            kind: ToolKind::Data,
            title: "几何差集（真实几何裁切）".into(),
            description: "从源图层几何中减去擦除图层重叠部分，保留真实剩余几何而非整要素剔除".into(),
            keywords: vec!["差集".into(), "擦除".into(), "difference".into()],
            modes: [TaskMode::Spatial, TaskMode::Hybrid].into_iter().collect(),
            inputs: vec![
                PortSpec::single("source", ResourceKind::Vector),
                PortSpec::single("erase", ResourceKind::Vector),
            ],
            outputs: vec![PortSpec::single("layer", ResourceKind::Vector)],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {}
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
            .ok_or_else(|| HarnessError::new(ErrorCode::PortMissing, "Missing 'source' vector"))?;
        let erase_b = call
            .input_bindings
            .get("erase")
            .and_then(|v| v.first())
            .ok_or_else(|| HarnessError::new(ErrorCode::PortMissing, "Missing 'erase' vector"))?;

        let src_fc = GeoFeatureCollection::load_file(&src_b.path)?;
        let erase_fc = GeoFeatureCollection::load_file(&erase_b.path)?;

        let mut out_features = Vec::new();
        let mut total_area = 0.0;

        for sf in &src_fc.features {
            ctx.check_cancelled()?;
            let mut cur_geom = sf.geometry.clone();
            for ef in &erase_fc.features {
                if let (Some(g), Some(eg)) = (&cur_geom, &ef.geometry) {
                    cur_geom = polygon_difference(g, eg);
                }
            }
            if let Some(g) = cur_geom {
                total_area += polygon_area(&g);
                out_features.push(GeoFeature {
                    kind: "Feature".into(),
                    id: sf.id.clone(),
                    geometry: Some(g),
                    properties: sf.properties.clone(),
                });
            }
        }

        let count = out_features.len();
        let out_fc = GeoFeatureCollection::new(src_fc.crs.clone(), out_features);
        ctx.write_staged_bytes("difference.geojson", &out_fc.to_bytes()?)?;

        Ok(StagedOutcome {
            outputs: vec![StagedOutput {
                port: "layer".into(),
                kind: ResourceKind::Vector,
                label: "difference.geojson".into(),
                relative_path: "difference.geojson".into(),
                completeness: Completeness::Full,
                metadata: json!({
                    "crs": out_fc.crs,
                    "featureCount": count,
                    "totalArea": total_area,
                }),
            }],
            summary: format!("Computed true geometry difference: {count} features, area={total_area:.4}"),
            warnings: vec![],
            diagnostics: json!({ "featureCount": count, "totalArea": total_area }),
            verification_passed: None,
        })
    }
}

pub struct GisGroupStatsTool;

impl ToolExecutor for GisGroupStatsTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("gis_group_stats").unwrap(),
            tool_version: 1,
            kind: ToolKind::Data,
            title: "全量分组统计".into(),
            description: "全量扫描图层或表格按字段分组统计计数与数值汇总，不受预览行数限制".into(),
            keywords: vec!["分组".into(), "统计".into(), "group".into(), "stats".into()],
            modes: [TaskMode::Spatial, TaskMode::General, TaskMode::Hybrid]
                .into_iter()
                .collect(),
            inputs: vec![PortSpec::many(
                "source",
                [ResourceKind::Vector, ResourceKind::Table],
                1,
                1,
            )],
            outputs: vec![PortSpec::single("stats", ResourceKind::Table)],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["groupField"],
                "properties": {
                    "groupField": { "type": "string" },
                    "valueField": { "type": "string" }
                }
            }),
            min_risk: Risk::L1,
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
        let src = call
            .input_bindings
            .get("source")
            .and_then(|v| v.first())
            .ok_or_else(|| HarnessError::new(ErrorCode::PortMissing, "Missing 'source' input"))?;

        let group_field = call.call.params["groupField"].as_str().unwrap_or("");
        let value_field = call.call.params.get("valueField").and_then(Value::as_str);

        #[derive(Default)]
        struct GroupAcc {
            count: u64,
            sum: f64,
            min: Option<f64>,
            max: Option<f64>,
        }
        let mut groups: BTreeMap<String, GroupAcc> = BTreeMap::new();
        let mut total = 0u64;

        let mut accumulate = |props: &BTreeMap<String, Value>| {
            total += 1;
            let key = props
                .get(group_field)
                .map(|v| match v {
                    Value::Null => "<NULL>".to_string(),
                    Value::String(s) if s.is_empty() => "<EMPTY>".to_string(),
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                })
                .unwrap_or_else(|| "<NULL>".to_string());
            let acc = groups.entry(key).or_default();
            acc.count += 1;
            if let Some(vf) = value_field {
                if let Some(n) = props.get(vf).and_then(value_as_f64) {
                    acc.sum += n;
                    acc.min = Some(acc.min.map_or(n, |m| m.min(n)));
                    acc.max = Some(acc.max.map_or(n, |m| m.max(n)));
                }
            }
        };

        if src.kind == ResourceKind::Table {
            stream_table_ndjson(&src.path, &ctx.cancel, |row| {
                accumulate(&row.values);
                Ok(())
            })?;
        } else {
            let fc = GeoFeatureCollection::load_file(&src.path)?;
            for f in &fc.features {
                accumulate(&f.properties);
            }
        }

        let out_path = ctx.stage_path("group_stats.ndjson")?;
        let mut w = BufWriter::new(File::create(&out_path).map_err(|e| {
            HarnessError::new(ErrorCode::InternalError, format!("create stats: {e}"))
        })?);
        writeln!(
            w,
            "{}",
            json!({ "__tableHeader": true, "columns": [group_field, "count", "sum", "min", "max"], "sourceFormat": "group_stats" })
        )
        .ok();
        for (idx, (k, acc)) in groups.iter().enumerate() {
            let mut values = BTreeMap::new();
            values.insert(group_field.to_string(), Value::String(k.clone()));
            values.insert("count".into(), json!(acc.count));
            values.insert("sum".into(), json!(acc.sum));
            values.insert("min".into(), json!(acc.min));
            values.insert("max".into(), json!(acc.max));
            let row = TableRow {
                source_row: (idx + 1) as u64,
                values,
            };
            writeln!(w, "{}", serde_json::to_string(&row).unwrap()).ok();
        }
        w.flush().ok();

        Ok(StagedOutcome {
            outputs: vec![StagedOutput {
                port: "stats".into(),
                kind: ResourceKind::Table,
                label: "group_stats.ndjson".into(),
                relative_path: "group_stats.ndjson".into(),
                completeness: Completeness::Full,
                metadata: json!({
                    "totalRows": total,
                    "groupCount": groups.len(),
                    "groupField": group_field,
                }),
            }],
            summary: format!("Grouped {} rows into {} groups by '{}'", total, groups.len(), group_field),
            warnings: vec![],
            diagnostics: json!({ "totalRows": total, "groupCount": groups.len() }),
            verification_passed: None,
        })
    }
}

pub struct GisTopologyCheckTool;

impl ToolExecutor for GisTopologyCheckTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("gis_topology_check").unwrap(),
            tool_version: 1,
            kind: ToolKind::Data,
            title: "拓扑规则质检".into(),
            description: "按规则检查重复几何、面重叠、线悬挂与空几何，输出可定位的问题集".into(),
            keywords: vec!["拓扑".into(), "悬挂".into(), "重叠".into(), "重复".into(), "topology".into()],
            modes: [TaskMode::Spatial, TaskMode::Hybrid].into_iter().collect(),
            inputs: vec![PortSpec::single("source", ResourceKind::Vector)],
            outputs: vec![PortSpec::single("issues", ResourceKind::IssueSet)],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "rules": { "type": "array" },
                    "tolerance": { "type": "number", "minimum": 0 }
                }
            }),
            min_risk: Risk::L1,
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
        let src = call
            .input_bindings
            .get("source")
            .and_then(|v| v.first())
            .ok_or_else(|| HarnessError::new(ErrorCode::PortMissing, "Missing 'source' vector"))?;
        let fc = GeoFeatureCollection::load_file(&src.path)?;
        let tol = call
            .call
            .params
            .get("tolerance")
            .and_then(Value::as_f64)
            .unwrap_or(1e-6);
        let rules: BTreeSet<String> = call
            .call
            .params
            .get("rules")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(String::from)
                    .collect()
            })
            .unwrap_or_else(|| {
                ["invalid_geometry", "duplicates", "overlaps", "dangles"]
                    .into_iter()
                    .map(String::from)
                    .collect()
            });

        let mut issues: Vec<Value> = Vec::new();
        let mut seen_geom: BTreeMap<String, usize> = BTreeMap::new();

        // 1. Invalid/empty geometry & duplicates
        for (idx, f) in fc.features.iter().enumerate() {
            let fid = f
                .id
                .clone()
                .unwrap_or_else(|| json!(idx + 1));
            if rules.contains("invalid_geometry") {
                match &f.geometry {
                    None => issues.push(json!({
                        "sourceId": fid,
                        "issueType": "empty_geometry",
                        "ruleVersion": 1,
                        "evidence": "Geometry is null",
                    })),
                    Some(g) if extract_all_coords(g).is_empty() => issues.push(json!({
                        "sourceId": fid,
                        "issueType": "empty_geometry",
                        "ruleVersion": 1,
                        "evidence": "Geometry contains zero coordinates",
                    })),
                    _ => {}
                }
            }
            if rules.contains("duplicates") {
                if let Some(g) = &f.geometry {
                    let sig = serde_json::to_string(g).unwrap_or_default();
                    if let Some(first_idx) = seen_geom.get(&sig) {
                        issues.push(json!({
                            "sourceId": fid,
                            "issueType": "duplicate_geometry",
                            "ruleVersion": 1,
                            "evidence": format!("Matches feature index {}", first_idx + 1),
                        }));
                    } else {
                        seen_geom.insert(sig, idx);
                    }
                }
            }
        }

        // 2. Polygon overlaps
        if rules.contains("overlaps") {
            let bboxes: Vec<Option<BBox>> = fc
                .features
                .iter()
                .map(|f| f.geometry.as_ref().and_then(geometry_bbox))
                .collect();
            for i in 0..fc.features.len() {
                let (Some(gi), Some(bi)) = (&fc.features[i].geometry, bboxes[i]) else {
                    continue;
                };
                if gi.get("type").and_then(Value::as_str) != Some("Polygon") {
                    continue;
                }
                for j in (i + 1)..fc.features.len() {
                    let (Some(gj), Some(bj)) = (&fc.features[j].geometry, bboxes[j]) else {
                        continue;
                    };
                    if gj.get("type").and_then(Value::as_str) != Some("Polygon") || !bi.intersects(&bj) {
                        continue;
                    }
                    if geometries_intersect(gi, gj) {
                        issues.push(json!({
                            "sourceId": fc.features[i].id.clone().unwrap_or_else(|| json!(i + 1)),
                            "otherSourceId": fc.features[j].id.clone().unwrap_or_else(|| json!(j + 1)),
                            "issueType": "polygon_overlap",
                            "ruleVersion": 1,
                            "evidence": "Polygons intersect",
                        }));
                    }
                }
            }
        }

        // 3. Line dangles (endpoints not touching any other line endpoint within tolerance)
        if rules.contains("dangles") {
            let mut endpoints: Vec<(usize, Value, [f64; 2], &'static str)> = Vec::new();
            for (idx, f) in fc.features.iter().enumerate() {
                let Some(g) = &f.geometry else { continue };
                let fid = f.id.clone().unwrap_or_else(|| json!(idx + 1));
                for line in extract_linestrings(g) {
                    if line.len() >= 2 {
                        endpoints.push((idx, fid.clone(), line[0], "start"));
                        endpoints.push((idx, fid.clone(), *line.last().unwrap(), "end"));
                    }
                }
            }
            for (i, (feat_i, fid, pt, end_kind)) in endpoints.iter().enumerate() {
                let connected = endpoints
                    .iter()
                    .enumerate()
                    .any(|(j, (feat_j, _, other_pt, _))| {
                        i != j && feat_i != feat_j && dist(*pt, *other_pt) <= tol
                    });
                if !connected {
                    issues.push(json!({
                        "sourceId": fid,
                        "issueType": "line_dangle",
                        "ruleVersion": 1,
                        "location": pt,
                        "end": end_kind,
                        "evidence": format!("Endpoint {end_kind} is unconnected within tolerance {tol}"),
                    }));
                }
            }
        }

        let report = json!({
            "ruleVersion": 1,
            "rules": rules,
            "tolerance": tol,
            "issueCount": issues.len(),
            "issues": issues,
        });
        ctx.write_staged_bytes("topology_issues.json", &serde_json::to_vec_pretty(&report).unwrap())?;

        Ok(StagedOutcome {
            outputs: vec![StagedOutput {
                port: "issues".into(),
                kind: ResourceKind::IssueSet,
                label: "topology_issues.json".into(),
                relative_path: "topology_issues.json".into(),
                completeness: Completeness::Full,
                metadata: json!({
                    "issueCount": issues.len(),
                    "ruleVersion": 1,
                }),
            }],
            summary: format!("Topology check completed with {} issue(s)", issues.len()),
            warnings: vec![],
            diagnostics: json!({ "issueCount": issues.len() }),
            verification_passed: None,
        })
    }
}

fn value_as_f64(v: &Value) -> Option<f64> {
    v.as_f64()
        .or_else(|| v.as_i64().map(|i| i as f64))
        .or_else(|| v.as_str().and_then(|s| s.trim().parse::<f64>().ok()))
}

pub fn register_gis_v2_tools(registry: &mut ToolRegistry) -> Result<(), HarnessError> {
    registry.register(GisXyToPointsTool)?;
    registry.register(GisSpatialJoinTool)?;
    registry.register(GisDifferenceTool)?;
    registry.register(GisGroupStatsTool)?;
    registry.register(GisTopologyCheckTool)?;
    Ok(())
}
