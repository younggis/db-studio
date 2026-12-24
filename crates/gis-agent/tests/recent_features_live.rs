//! Regression coverage for the 2026-12-22 GIS AI reliability fixes:
//! - full-dataset geometry metrics streaming beyond the old 50k preview cap
//! - auto-computed geometry metrics when `gis_attribute_filter` references `area`
//! - complete 58-tool registry

use std::fmt::Write as _;
use std::io::{BufWriter, Write as _};

use gis_agent::{all_tool_descriptors, AgentSession, ModelPlanStep, PlanStepStatus};
use serde_json::{json, Map};
use uuid::Uuid;

fn temp_dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("dbstudio-{name}-{}", Uuid::new_v4().simple()));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn tool_registry_has_all_63_unique_tools() {
    let tools = all_tool_descriptors();
    assert_eq!(tools.len(), 63, "tool registry length");
    let unique: std::collections::BTreeSet<&str> = tools.iter().map(|t| t.name).collect();
    assert_eq!(unique.len(), 63, "tool names must be unique");
    for required in [
        "gis_inspect",
        "gis_attribute_filter",
        "gis_delaunay_triangulation",
        "gis_polygons_to_lines",
        "gis_lines_to_polygons",
        "gis_minimum_bounding_box",
        "gis_import_database",
        "gis_export_database",
        "gis_spatial_sql",
        "gis_micro_op",
        "gis_map_auto_style",
        "gis_map_render_preview",
        "gis_map_export_highres",
    ] {
        assert!(unique.contains(required), "missing tool {required}");
    }
}

#[test]
fn full_dataset_metrics_stream_beyond_50k_features() {
    let dir = temp_dir("metrics-stream");
    let points_path = dir.join("points_60000.geojson");
    {
        let file = std::fs::File::create(&points_path).expect("create geojson");
        let mut w = BufWriter::new(file);
        w.write_all(br#"{"type":"FeatureCollection","features":["#).unwrap();
        let mut line = String::new();
        for i in 0..60_000u32 {
            if i > 0 {
                w.write_all(b",").unwrap();
            }
            let lon = 104.0 + f64::from(i % 300) * 0.0001;
            let lat = 30.6 + f64::from(i / 300) * 0.0001;
            line.clear();
            let _ = write!(
                line,
                r#"{{"type":"Feature","properties":{{"id":{i}}},"geometry":{{"type":"Point","coordinates":[{lon:.6},{lat:.6}]}}}}"#
            );
            w.write_all(line.as_bytes()).unwrap();
        }
        w.write_all(b"]}").unwrap();
        w.flush().unwrap();
    }

    let mut session = AgentSession::new();
    let handle = session.register_file(points_path.display().to_string(), "points_60000.geojson");
    session.begin_run("计算 60000 个点的几何指标").unwrap();
    session
        .apply_model_plan(vec![ModelPlanStep {
            title: "全量计算几何".into(),
            tool_name: "gis_calc_geometry".into(),
            risk: None,
            args: Map::from_iter([("sourceHandle".to_string(), json!(handle.id))]),
            input_handles: vec![handle.id.clone()],
            output_handle: None,
            depends_on: Vec::new(),
        }])
        .expect("apply metrics plan");
    session.process_plan(true);
    let step = &session.plan[0];
    assert_eq!(step.status, PlanStepStatus::Completed, "summary={:?} logs={:?}", step.summary, session.logs);
    let summary = step.summary.clone().unwrap_or_default();
    assert!(summary.contains("60000"), "full dataset count must not be capped at 50k: {summary}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn attribute_filter_auto_computes_area_metrics() {
    let dir = temp_dir("auto-area");
    let polys_path = dir.join("polys.geojson");
    let geojson = r#"{"type":"FeatureCollection","features":[
        {"type":"Feature","properties":{"name":"small"},"geometry":{"type":"Polygon","coordinates":[[[104.0,30.6],[104.01,30.6],[104.01,30.61],[104.0,30.61],[104.0,30.6]]]}},
        {"type":"Feature","properties":{"name":"large"},"geometry":{"type":"Polygon","coordinates":[[[104.02,30.6],[104.07,30.6],[104.07,30.65],[104.02,30.65],[104.02,30.6]]]}}
    ]}"#;
    std::fs::write(&polys_path, geojson).unwrap();

    let mut session = AgentSession::new();
    let handle = session.register_file(polys_path.display().to_string(), "polys.geojson");
    session.begin_run("筛选面积大于 5 平方公里的地块").unwrap();
    session
        .apply_model_plan(vec![ModelPlanStep {
            title: "按面积筛选".into(),
            tool_name: "gis_attribute_filter".into(),
            risk: None,
            args: Map::from_iter([
                ("sourceHandle".to_string(), json!(handle.id)),
                ("where".to_string(), json!("\"area\" > 5000000")),
            ]),
            input_handles: vec![handle.id.clone()],
            output_handle: Some("T_area".into()),
            depends_on: Vec::new(),
        }])
        .expect("apply filter plan");
    session.process_plan(true);
    let step = &session.plan[0];
    assert_eq!(step.status, PlanStepStatus::Completed, "summary={:?} logs={:?}", step.summary, session.logs);
    let summary = step.summary.clone().unwrap_or_default();
    assert!(summary.contains("自动补算"), "must note auto-computed metrics: {summary}");
    let out_id = step.output_handle.clone().expect("output handle");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn manual_catalog_run_reserves_outputs_for_new_vector_tools() {
    let dir = temp_dir("manual-new-tools");
    let points_path = dir.join("points.geojson");
    let polygons_path = dir.join("polygons.geojson");
    let lines_path = dir.join("lines.geojson");
    std::fs::write(&points_path, r#"{"type":"FeatureCollection","features":[
        {"type":"Feature","properties":{"id":1},"geometry":{"type":"Point","coordinates":[104.0,30.6]}},
        {"type":"Feature","properties":{"id":2},"geometry":{"type":"Point","coordinates":[104.02,30.6]}},
        {"type":"Feature","properties":{"id":3},"geometry":{"type":"Point","coordinates":[104.01,30.62]}}
    ]}"#).unwrap();
    std::fs::write(&polygons_path, r#"{"type":"FeatureCollection","features":[
        {"type":"Feature","properties":{"id":1},"geometry":{"type":"Polygon","coordinates":[[[104.0,30.6],[104.02,30.6],[104.02,30.62],[104.0,30.62],[104.0,30.6]]]}}
    ]}"#).unwrap();
    std::fs::write(&lines_path, r#"{"type":"FeatureCollection","features":[
        {"type":"Feature","properties":{"id":1},"geometry":{"type":"LineString","coordinates":[[104.0,30.6],[104.02,30.6],[104.02,30.62],[104.0,30.6]]}}
    ]}"#).unwrap();

    let mut session = AgentSession::new();
    let points = session.register_file(points_path.display().to_string(), "points.geojson");
    let polygons = session.register_file(polygons_path.display().to_string(), "polygons.geojson");
    let lines = session.register_file(lines_path.display().to_string(), "lines.geojson");
    for (tool, handle) in [
        ("gis_delaunay_triangulation", &points),
        ("gis_polygons_to_lines", &polygons),
        ("gis_lines_to_polygons", &lines),
        ("gis_minimum_bounding_box", &polygons),
    ] {
        session.run_single_tool(tool, &handle.id).expect("run_single_tool");
        assert!(session.plan[0].output_handle.is_some(), "{tool} must reserve a temp output handle");
        session.process_plan_step(true);
        let step = &session.plan[0];
        assert_eq!(step.status, PlanStepStatus::Completed, "{tool} failed: {:?} / {:?}", step.summary, step.warnings);
    }
    let _ = std::fs::remove_dir_all(&dir);
}
