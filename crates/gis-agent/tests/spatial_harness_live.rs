//! Execution-level acceptance tests for the Spatial Harness add-ons:
//! Tier 2 `gis_spatial_sql` (handle-id → layer-name mapping),
//! Tier 3 `gis_micro_op` (materialized scoring + filtering), and
//! cartography `gis_map_auto_style` / `gis_map_render_preview` /
//! `gis_map_export_highres` (real map-export render).

use gis_agent::{AgentSession, LayerHandle, ModelPlanStep, PlanStepStatus};
use serde_json::{json, Map, Value};
use uuid::Uuid;

fn temp_dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("dbstudio-{name}-{}", Uuid::new_v4().simple()));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn write_parcels(dir: &std::path::Path) -> std::path::PathBuf {
    let path = dir.join("parcels.geojson");
    // 2x2 grid square, a 4:1 elongated strip, a donut with a hole, two disjoint parts
    // and a two-segment multiline. Scores drive the micro-op threshold rule.
    let fc = json!({
        "type": "FeatureCollection",
        "features": [
            {"type":"Feature","properties":{"id":1,"name":"A","score":90,"kind":"residential"},
             "geometry":{"type":"Polygon","coordinates":[[[104.0,30.6],[104.2,30.6],[104.2,30.8],[104.0,30.8],[104.0,30.6]]]}},
            {"type":"Feature","properties":{"id":2,"name":"B","score":55,"kind":"commercial"},
             "geometry":{"type":"Polygon","coordinates":[[[104.4,30.6],[104.8,30.6],[104.8,30.7],[104.4,30.7],[104.4,30.6]]]}},
            {"type":"Feature","properties":{"id":3,"name":"C","score":20,"kind":"residential"},
             "geometry":{"type":"Polygon","coordinates":[[[105.0,30.6],[105.1,30.6],[105.1,30.62],[105.0,30.62],[105.0,30.6]]]}},
            {"type":"Feature","properties":{"id":4,"name":"D","score":75,"kind":"commercial"},
             "geometry":{"type":"Polygon","coordinates":[
                [[105.6,30.6],[106.0,30.6],[106.0,30.8],[105.6,30.8],[105.6,30.6]],
                [[105.7,30.65],[105.9,30.65],[105.9,30.75],[105.7,30.75],[105.7,30.65]]
             ]}}
        ]
    });
    std::fs::write(&path, fc.to_string()).expect("write parcels geojson");
    path
}

fn run_one(session: &mut AgentSession, tool: &str, args: Map<String, Value>, inputs: Vec<String>) {
    session.begin_run("spatial harness live test").unwrap();
    session
        .apply_model_plan(vec![ModelPlanStep {
            title: format!("{tool} 实测"),
            tool_name: tool.into(),
            risk: None,
            args,
            input_handles: inputs,
            output_handle: None,
            depends_on: Vec::new(),
        }])
        .expect("apply model plan");
    session.process_plan(true);
}

#[test]
fn spatial_sql_accepts_handle_ids_and_materializes_gpkg() {
    let dir = temp_dir("spatial-sql");
    let path = write_parcels(&dir);
    let mut session = AgentSession::new();
    let handle = session.register_file(path.display().to_string(), "parcels.geojson");
    assert_eq!(handle.id, "L1");

    run_one(
        &mut session,
        "gis_spatial_sql",
        Map::from_iter([
            ("sourceHandle".to_string(), json!("L1")),
            (
                "sql".to_string(),
                json!("SELECT id, name, score FROM L1 WHERE score > 50 ORDER BY score DESC"),
            ),
            ("outputLabel".to_string(), json!("高地块")),
        ]),
        vec!["L1".into()],
    );
    let step = &session.plan[0];
    assert_eq!(step.status, PlanStepStatus::Completed, "summary={:?} logs={:#?}", step.summary, session.logs);
    let out_id = step.output_handle.clone().expect("spatial sql output handle");
    let out = session.handles.get(&out_id).expect("temp output handle");
    assert_eq!(out.feature_count, Some(3), "sql must filter 3 of 4 features");
    assert!(out.path.to_ascii_lowercase().ends_with(".gpkg"), "output must be GPKG: {}", out.path);
    assert!(std::path::Path::new(&out.path).is_file());
    assert!(step.summary.as_deref().unwrap_or_default().contains('3'));

    // Chain a second query on the materialized T* handle by handle id.
    run_one(
        &mut session,
        "gis_spatial_sql",
        Map::from_iter([
            ("sourceHandle".to_string(), json!(out_id)),
            ("sql".to_string(), json!("SELECT * FROM T1 WHERE score >= 75")),
        ]),
        vec![out_id.clone()],
    );
    let second = &session.plan[0];
    assert_eq!(second.status, PlanStepStatus::Completed, "summary={:?} logs={:#?}", second.summary, session.logs);
    let out2 = second.output_handle.clone().expect("second sql output");
    assert_eq!(
        session.handles.get(&out2).and_then(|h| h.feature_count),
        Some(2),
        "chained SQL from temp handle must filter 2 features"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn micro_op_materializes_scores_and_filters_features() {
    let dir = temp_dir("micro-op");
    let path = write_parcels(&dir);
    let mut session = AgentSession::new();
    session.register_file(path.display().to_string(), "parcels.geojson");

    let spec = json!({
        "name": "阈值打分",
        "outputField": "suitability",
        "baseValue": 0,
        "rules": [
            { "kind": "threshold_bonus", "field": "score", "op": "gt", "threshold": 60, "delta": 100 }
        ],
        "clampMin": 0,
        "clampMax": 100,
        "keepMinValue": 90
    });
    run_one(
        &mut session,
        "gis_micro_op",
        Map::from_iter([
            ("sourceHandle".to_string(), json!("L1")),
            ("spec".to_string(), spec),
        ]),
        vec!["L1".into()],
    );
    let step = &session.plan[0];
    assert_eq!(step.status, PlanStepStatus::Completed, "summary={:?} logs={:#?}", step.summary, session.logs);
    let out_id = step.output_handle.clone().expect("micro op output handle");
    let out = session.handles.get(&out_id).expect("micro op temp handle");
    assert_eq!(out.feature_count, Some(2), "only features with score>60 must be kept");
    let text = std::fs::read_to_string(&out.path).expect("read micro op output");
    let fc: Value = serde_json::from_str(&text).expect("parse micro op geojson");
    let features = fc["features"].as_array().expect("features array");
    assert_eq!(features.len(), 2);
    for feature in features {
        assert_eq!(feature["properties"]["suitability"].as_f64(), Some(100.0));
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cartography_builds_style_and_renders_real_map_files() {
    let dir = temp_dir("cartography");
    let path = write_parcels(&dir);
    let mut session = AgentSession::new();
    session.register_file(path.display().to_string(), "parcels.geojson");

    // gis_map_auto_style returns a style spec (no output handle)
    run_one(
        &mut session,
        "gis_map_auto_style",
        Map::from_iter([
            ("sourceHandle".to_string(), json!("L1")),
            ("fieldName".to_string(), json!("score")),
            ("ramp".to_string(), json!("suitability")),
        ]),
        vec!["L1".into()],
    );
    let style_step = &session.plan[0];
    assert_eq!(style_step.status, PlanStepStatus::Completed, "summary={:?} logs={:#?}", style_step.summary, session.logs);

    // gis_map_render_preview should produce a real PNG snapshot.
    run_one(
        &mut session,
        "gis_map_render_preview",
        Map::from_iter([
            ("sourceHandles".to_string(), json!(["L1"])),
            ("title".to_string(), json!("probe preview")),
        ]),
        vec!["L1".into()],
    );
    let preview_step = &session.plan[0];
    eprintln!("preview warnings: {:?}", preview_step.warnings);
    assert_eq!(preview_step.status, PlanStepStatus::Completed, "summary={:?} logs={:#?}", preview_step.summary, session.logs);
    let preview_summary = preview_step.summary.clone().unwrap_or_default();
    assert!(preview_summary.contains("已完成") || preview_summary.contains("规格"), "summary={preview_summary}");
    assert!(
        session.harness.events.iter().any(|e| matches!(e, gis_agent::harness::HarnessEvent::MapPreviewReady { .. })),
        "map preview event must be emitted"
    );

    // gis_map_export_highres (L3) auto-approved -> publication export
    run_one(
        &mut session,
        "gis_map_export_highres",
        Map::from_iter([
            ("sourceHandles".to_string(), json!(["L1"])),
            ("title".to_string(), json!("probe highres")),
            ("dpi".to_string(), json!(150)),
            ("format".to_string(), json!("png")),
        ]),
        vec!["L1".into()],
    );
    let hi_step = &session.plan[0];
    eprintln!("highres warnings: {:?}", hi_step.warnings);
    assert_eq!(hi_step.status, PlanStepStatus::Completed, "summary={:?} logs={:#?}", hi_step.summary, session.logs);
    let summary = hi_step.summary.clone().unwrap_or_default();
    assert!(summary.contains("已完成高清出图渲染"), "summary={summary}");
    let out_path = summary.rsplit("-> ").next().unwrap_or("").trim();
    assert!(std::path::Path::new(out_path).is_file(), "rendered map missing at {out_path}; summary={summary}");
    let bytes = std::fs::read(out_path).expect("read rendered png");
    assert!(bytes.len() > 1024, "rendered png unexpectedly small: {} bytes", bytes.len());
    assert_eq!(&bytes[..4], b"\x89PNG", "output must be a PNG");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn harness_turn_memory_failure_frame_and_prompt_context_roundtrip() {
    let dir = temp_dir("harness-turns");
    let path = write_parcels(&dir);
    let mut session = AgentSession::new();
    session.register_file(path.display().to_string(), "parcels.geojson");

    // Turn 1: an invalid micro-op fails after approval and records a tier-aware FailureFrame.
    session.begin_run("给地块打分").unwrap();
    session
        .apply_model_plan(vec![ModelPlanStep {
            title: "缺规则微算子".into(),
            tool_name: "gis_micro_op".into(),
            risk: None,
            args: Map::from_iter([
                ("sourceHandle".to_string(), json!("L1")),
                (
                    "spec".to_string(),
                    json!({"name":"缺规则","outputField":"score2","baseValue":0,"rules":[]}),
                ),
            ]),
            input_handles: vec!["L1".into()],
            output_handle: None,
            depends_on: Vec::new(),
        }])
        .unwrap();
    session.process_plan(true);
    assert_eq!(session.plan[0].status, PlanStepStatus::Failed, "summary={:?}", session.plan[0].summary);
    let frame = session
        .harness
        .failure_frame
        .clone()
        .expect("FailureFrame must persist after a failed turn");
    assert_eq!(frame.tool_name, "gis_micro_op");
    assert_eq!(frame.tier, gis_agent::harness::ExecutionTier::T3MicroOp);
    assert_eq!(frame.error_code, "TOOL_EXECUTION_ERROR");
    let paused_prompt = session.harness.build_prompt_context();
    assert!(paused_prompt.contains("Paused-on-Error"), "prompt={paused_prompt}");
    assert!(paused_prompt.contains("FailureFrame") || paused_prompt.contains("缺规则"), "prompt={paused_prompt}");
    assert_eq!(
        session.harness.turn_memory.last().map(|entry| entry.status.as_str()),
        Some("paused_on_error")
    );

    // Turn 2: a clean Spatial SQL run records a completed turn and clears the frame.
    session.begin_run("用 SQL 查询高分地块").unwrap();
    session
        .apply_model_plan(vec![ModelPlanStep {
            title: "SQL 查询".into(),
            tool_name: "gis_spatial_sql".into(),
            risk: None,
            args: Map::from_iter([
                ("sourceHandle".to_string(), json!("L1")),
                ("sql".to_string(), json!("SELECT * FROM L1 WHERE score > 50")),
            ]),
            input_handles: vec!["L1".into()],
            output_handle: None,
            depends_on: Vec::new(),
        }])
        .unwrap();
    session.process_plan(true);
    assert_eq!(session.plan[0].status, PlanStepStatus::Completed, "summary={:?}", session.plan[0].summary);
    assert!(session.harness.failure_frame.is_none(), "clean turn must clear the failure frame");
    let turns = &session.harness.turn_memory;
    assert!(turns.len() >= 2, "turn memory must accumulate");
    assert_eq!(turns.last().map(|entry| entry.status.as_str()), Some("completed"));
    let clean_prompt = session.harness.build_prompt_context();
    assert!(clean_prompt.contains("多轮会话记忆"), "prompt={clean_prompt}");
    assert!(!clean_prompt.contains("Paused-on-Error"), "prompt={clean_prompt}");

    // The verified output handle carries tier-aware lineage.
    let out_id = session.plan[0].output_handle.clone().expect("sql output handle");
    let lineage = session.harness.handle_lineage.get(&out_id).expect("lineage for output");
    assert_eq!(lineage.tier, gis_agent::harness::ExecutionTier::T2SpatialSql);
    assert!(lineage.succeeded);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn split_lines_by_length_auto_crs_and_splits_one_km_segments() {
    let dir = temp_dir("split-len");
    let geo = dir.join("line.geojson");
    std::fs::write(
        &geo,
        r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"name":"road"},"geometry":{"type":"LineString","coordinates":[[104.0,30.6],[104.02,30.6]]}}]}"#,
    )
    .unwrap();

    // Geographic (degree) input is auto-projected by Smart Auto-CRS to a metric
    // UTM zone before metric length splitting (no manual reprojection required).
    let mut geographic = AgentSession::new();
    let gh = geographic.register_file(geo.display().to_string(), "line.geojson");
    run_one(
        &mut geographic,
        "gis_split_lines",
        Map::from_iter([
            ("sourceHandle".to_string(), json!(gh.id)),
            ("segmentLengthMeters".to_string(), json!(1000)),
        ]),
        vec![gh.id.clone()],
    );
    let auto = &geographic.plan[0];
    assert_eq!(auto.status, PlanStepStatus::Completed, "summary={:?} logs={:#?}", auto.summary, geographic.logs);
    let auto_out = auto.output_handle.clone().expect("auto-CRS split output handle");
    // Auto-CRS uses a local UTM zone (~1917 m for this line), producing 2 x 1 km pieces.
    assert_eq!(geographic.handles.get(&auto_out).and_then(|h| h.feature_count), Some(2));

    // Project to Web Mercator and split the ~2226 m line into 1 km pieces.
    let projected = dir.join("line3857.gpkg");
    gis_core::gdal_ffi::gdal_run_utility(
        "ogr2ogr",
        &[
            "-f".to_string(),
            "GPKG".to_string(),
            projected.display().to_string(),
            geo.display().to_string(),
            "-t_srs".to_string(),
            "EPSG:3857".to_string(),
        ],
    )
    .expect("project fixture");
    let mut session = AgentSession::new();
    let handle = session.register_file(projected.display().to_string(), "line3857.gpkg");
    run_one(
        &mut session,
        "gis_split_lines",
        Map::from_iter([
            ("sourceHandle".to_string(), json!(handle.id)),
            ("segmentLengthMeters".to_string(), json!(1000)),
        ]),
        vec![handle.id.clone()],
    );
    let step = &session.plan[0];
    assert_eq!(step.status, PlanStepStatus::Completed, "summary={:?} logs={:#?}", step.summary, session.logs);
    let out_id = step.output_handle.clone().expect("split output handle");
    let out = session.handles.get(&out_id).expect("split temp handle");
    assert_eq!(out.feature_count, Some(3), "2226 m line split at 1 km must produce 3 pieces");

    // Convert to GeoJSON and verify every piece is <= 1 km and total length is preserved.
    let check = dir.join("split-check.geojson");
    gis_core::gdal_ffi::gdal_run_utility(
        "ogr2ogr",
        &[
            "-f".to_string(),
            "GeoJSON".to_string(),
            check.display().to_string(),
            out.path.clone(),
        ],
    )
    .expect("convert split output");
    let fc: Value = serde_json::from_str(&std::fs::read_to_string(&check).unwrap()).unwrap();
    let mut total = 0.0;
    for feature in fc["features"].as_array().expect("features") {
        let coords = feature["geometry"]["coordinates"].as_array().expect("coords");
        let mut len = 0.0;
        for pair in coords.windows(2) {
            let (x1, y1) = (pair[0][0].as_f64().unwrap(), pair[0][1].as_f64().unwrap());
            let (x2, y2) = (pair[1][0].as_f64().unwrap(), pair[1][1].as_f64().unwrap());
            len += ((x2 - x1).powi(2) + (y2 - y1).powi(2)).sqrt();
        }
        assert!(len <= 1000.001, "segment exceeds 1 km: {len}");
        total += len;
    }
    assert!((total - 2226.39).abs() < 1.0, "total split length must be preserved: {total}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn postflight_zero_output_marks_failed_and_keeps_failure_frame() {
    let dir = temp_dir("postflight");
    let path = write_parcels(&dir);
    let mut session = AgentSession::new();
    session.register_file(path.display().to_string(), "parcels.geojson");
    run_one(
        &mut session,
        "gis_micro_op",
        Map::from_iter([
            ("sourceHandle".to_string(), json!("L1")),
            (
                "spec".to_string(),
                json!({
                    "name": "零产出",
                    "outputField": "score2",
                    "baseValue": 0,
                    "rules": [{"kind": "threshold_bonus", "field": "score", "op": "gt", "threshold": 0, "delta": 0}],
                    "keepMinValue": 999
                }),
            ),
        ]),
        vec!["L1".into()],
    );
    let step = &session.plan[0];
    assert_eq!(step.status, PlanStepStatus::Failed, "summary={:?}", step.summary);
    assert!(
        step.summary.clone().unwrap_or_default().contains("Post-flight 校验未通过"),
        "summary={:?}",
        step.summary
    );
    let out_id = step.output_handle.clone().expect("failed output still has reserved handle");
    let frame = session
        .harness
        .failure_frame
        .clone()
        .expect("post-flight failure frame must persist");
    assert_eq!(frame.error_code, "POSTFLIGHT_VERIFY_FAILED");
    assert_eq!(frame.tier, gis_agent::harness::ExecutionTier::T3MicroOp);
    assert!(frame.preserved_handles.contains(&out_id));
    assert_eq!(
        session.harness.handle_lineage.get(&out_id).map(|node| node.succeeded),
        Some(false)
    );
    assert_eq!(
        session.harness.turn_memory.last().map(|entry| entry.status.as_str()),
        Some("paused_on_error")
    );
    assert!(!session.running, "post-flight failure must stop the run");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn geographic_buffer_uses_local_utm_metric_roundtrip() {
    let dir = temp_dir("utm-buffer");
    let path = write_parcels(&dir);
    let mut session = AgentSession::new();
    session.register_file(path.display().to_string(), "parcels.geojson");
    run_one(
        &mut session,
        "gis_buffer",
        Map::from_iter([
            ("sourceHandle".to_string(), json!("L1")),
            ("distanceMeters".to_string(), json!(100)),
        ]),
        vec!["L1".into()],
    );
    let step = &session.plan[0];
    assert_eq!(step.status, PlanStepStatus::Completed, "summary={:?} logs={:#?}", step.summary, session.logs);
    let summary = step.summary.clone().unwrap_or_default();
    assert!(summary.contains("精确米制缓冲"), "summary={summary}");
    assert!(summary.contains("EPSG:326"), "summary={summary}");
    let out_id = step.output_handle.clone().expect("buffer output handle");
    let out = session.handles.get(&out_id).expect("buffer output handle registered");
    assert_eq!(out.feature_count, Some(4), "buffer must keep all 4 parcels");
    assert!(std::path::Path::new(&out.path).is_file());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn followup_plan_keeps_existing_t2_and_sql_rewrites_the_real_layer_name() {
    let dir = temp_dir("alias-followup");
    let parcels = write_parcels(&dir);
    let t2 = dir.join("T2.gpkg");
    // Mimic the SQL-materialized T2 which has the ogr2ogr default layer name "SELECT".
    gis_core::gdal_ffi::gdal_run_utility(
        "ogr2ogr",
        &[
            "-f".to_string(),
            "GPKG".to_string(),
            t2.display().to_string(),
            parcels.display().to_string(),
            "-nln".to_string(),
            "SELECT".to_string(),
        ],
    )
    .expect("create T2 fixture");

    let mut session = AgentSession::new();
    session.next_temp = 6;
    for n in 1..=5u32 {
        let id = format!("T{n}");
        session.handles.insert(
            id.clone(),
            LayerHandle {
                id: id.clone(),
                path: if n == 2 { t2.display().to_string() } else { parcels.display().to_string() },
                label: format!("T{n} · previous output"),
                is_temp: true,
                geometry_type: None,
                feature_count: None,
                crs: None,
            },
        );
    }
    session.begin_run("缓冲时，不需要端点缓冲，只是左右两边缓冲就行了").unwrap();
    let steps: Vec<ModelPlanStep> = [10u32, 20, 50]
        .into_iter()
        .map(|meters| ModelPlanStep {
            title: format!("生成{meters}米左右平端缓冲"),
            tool_name: "gis_spatial_sql".into(),
            risk: None,
            args: Map::from_iter([
                ("sourceHandle".to_string(), json!("T2")),
                (
                    "sql".to_string(),
                    json!(format!(
                        "SELECT ST_Buffer(geom, {meters}, 'endcap=flat') AS geom, * FROM T2"
                    )),
                ),
            ]),
            input_handles: vec!["T2".into()],
            output_handle: None,
            depends_on: Vec::new(),
        })
        .collect();
    session.apply_model_plan(steps).expect("apply follow-up plan");
    assert!(
        session.plan.iter().all(|s| s.input_handles == vec!["T2".to_string()]),
        "existing T2 input must not be shadowed by auto aliases: {:?}",
        session
            .plan
            .iter()
            .map(|s| format!("{:?} {:?}", s.input_handles, s.args.get("sourceHandle")))
            .collect::<Vec<_>>()
    );
    assert_eq!(
        session.plan.iter().filter_map(|s| s.output_handle.clone()).collect::<Vec<_>>(),
        vec!["T6", "T7", "T8"]
    );
    session.process_plan(true);
    for step in &session.plan {
        assert_eq!(
            step.status,
            PlanStepStatus::Completed,
            "{} failed: {:?} logs={:#?}",
            step.tool_name,
            step.summary,
            session.logs
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

fn extent_of(path: &str) -> [f64; 4] {
    let info = gis_core::gdal_ffi::gdal_inspect(&gis_core::gdal_ffi::GdalInspectRequest {
        path: path.to_string(),
        open_options: Vec::new(),
        gdal_bin: None,
        env: Default::default(),
    })
    .expect("inspect extent");
    let e = info.layers[0].extent.as_ref().expect("layer extent");
    [e.min_x, e.min_y, e.max_x, e.max_y]
}

#[test]
fn gis_buffer_flat_cap_does_not_extend_line_endpoints() {
    let dir = temp_dir("flat-cap");
    let geo = dir.join("line.geojson");
    std::fs::write(
        &geo,
        r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"name":"road"},"geometry":{"type":"LineString","coordinates":[[104.0,30.6],[104.02,30.6]]}}]}"#,
    )
    .unwrap();
    let projected = dir.join("line_utm.gpkg");
    gis_core::gdal_ffi::gdal_run_utility(
        "ogr2ogr",
        &[
            "-f".to_string(), "GPKG".to_string(), projected.display().to_string(),
            geo.display().to_string(), "-t_srs".to_string(), "EPSG:32647".to_string(),
        ],
    )
    .expect("project line");
    let original = extent_of(&projected.display().to_string());

    let mut session = AgentSession::new();
    session.register_file(projected.display().to_string(), "line_utm.gpkg");
    // round buffer (baseline): cap extends ~50 m past both endpoints.
    run_one(
        &mut session,
        "gis_buffer",
        Map::from_iter([
            ("sourceHandle".to_string(), json!("L1")),
            ("distanceMeters".to_string(), json!(50)),
            ("capStyle".to_string(), json!("round")),
        ]),
        vec!["L1".into()],
    );
    assert_eq!(session.plan[0].status, PlanStepStatus::Completed, "{:?}", session.plan[0].summary);
    let round_handle = session.handles.get("T1").expect("round buffer T1").path.clone();
    let round = extent_of(&round_handle);
    let round_left = original[0] - round[0];
    let round_right = round[2] - original[2];
    assert!(round_left > 40.0 && round_right > 40.0, "round cap must extend endpoints: {round:?} vs {original:?}");

    // flat buffer through the model alias `endCapStyle`
    run_one(
        &mut session,
        "gis_buffer",
        Map::from_iter([
            ("sourceHandle".to_string(), json!("L1")),
            ("distanceMeters".to_string(), json!(50)),
            ("endCapStyle".to_string(), json!("flat")),
        ]),
        vec!["L1".into()],
    );
    let flat_step = &session.plan[0];
    assert_eq!(flat_step.status, PlanStepStatus::Completed, "summary={:?} logs={:?}", flat_step.summary, session.logs);
    let flat_summary = flat_step.summary.clone().unwrap_or_default();
    assert!(flat_summary.contains("平端头"), "summary={flat_summary}");
    let flat_handle = session.handles.get("T2").expect("flat buffer T2").path.clone();
    let flat = extent_of(&flat_handle);
    let flat_left = original[0] - flat[0];
    let flat_right = flat[2] - original[2];
    assert!(flat_left < 5.0 && flat_right < 5.0, "flat cap must not extend endpoints: {flat:?} vs {original:?}");
    assert!(round_left - flat_left > 30.0 && round_right - flat_right > 30.0);
    // Sideways (north/south) the flat-cap buffer still expands by ~50 m.
    assert!(original[1] - flat[1] > 45.0 && flat[3] - original[3] > 45.0, "flat side expansion missing: {flat:?} vs {original:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn preview_rejects_oversized_geometry_before_emitting_any_unpaired_attributes() {
    use gis_core::gdal_ffi::{gdal_preview_attributes, GdalPreviewRequest};
    let dir = temp_dir("preview-limit");
    let path = write_parcels(&dir);
    let mut req = GdalPreviewRequest {
        path: path.display().to_string(), layer_name: String::new(), limit: 4,
        max_bytes: Some(80), open_options: vec![], gdal_bin: None, env: Default::default(),
    };
    let small = gdal_preview_attributes(&req).unwrap();
    assert!(small.truncated_by_bytes);
    assert!(small.rows.is_empty() && small.geometries.is_empty());
    req.max_bytes = Some(1_000_000);
    let full = gdal_preview_attributes(&req).unwrap();
    assert!(!full.truncated_by_bytes);
    assert_eq!(full.rows.len(), 4);
    assert_eq!(full.rows.len(), full.geometries.len());
    std::fs::remove_file(path).unwrap();
    std::fs::remove_dir(dir).unwrap();
}
