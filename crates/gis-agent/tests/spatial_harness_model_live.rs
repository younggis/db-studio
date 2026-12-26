//! Optional live acceptance: real LLM planning + real GDAL execution.
//!
//! Reads the local `db-studio-next/ai-settings.json` (or `OPENAI_*` env vars)
//! and skips when no credentials or sample data are available.

use gis_agent::{AgentSession, PlanStepStatus};
use std::path::Path;

fn load_settings() -> storage_core::AiModelSettings {
    let dir = std::env::var("APPDATA").unwrap_or_default();
    let path = Path::new(&dir).join("db-studio-next").join("ai-settings.json");
    let mut settings: storage_core::AiModelSettings = std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    if let Ok(key) = std::env::var("OPENAI_API_KEY") {
        if !key.trim().is_empty() {
            settings.api_key = key;
        }
    }
    if let Ok(url) = std::env::var("OPENAI_BASE_URL") {
        if !url.trim().is_empty() {
            settings.base_url = url;
        }
    }
    if let Ok(model) = std::env::var("OPENAI_MODEL") {
        if !model.trim().is_empty() {
            settings.model = model;
        }
    }
    settings
}

#[tokio::test]
#[ignore = "uses local model credentials, sends layer context and runs model-selected GIS tools"]
async fn live_model_plans_g318_one_km_split_and_three_buffers() {
    let settings = load_settings();
    if settings.api_key.trim().is_empty() {
        eprintln!("skip: no model api key configured");
        return;
    }
    let data = r"F:\temp\G318-雅江-理塘段\甘孜318国道.tab";
    if !Path::new(data).exists() {
        eprintln!("skip: missing {data}");
        return;
    }

    let mut session = AgentSession::new();
    let handle = session.register_file(data, "甘孜318国道.tab");
    assert_eq!(handle.id, "L1");
    let prompt = format!(
        "请对图层 {}（甘孜318国道，118 条线）完成任务：先重投影到米制投影坐标系（如 EPSG:3857 或合适的 CGCS2000 带），再按 1000 米定长分段，然后基于分段结果分别生成缓冲 10 米、20 米、50 米的三个独立缓冲图层（每份都要保留为独立临时产出）。请全部使用受控 GIS 工具规划并执行。",
        handle.id
    );

    let steps = session
        .request_model_plan(&settings, &prompt)
        .await
        .expect("model must return controlled GIS plan");
    eprintln!("model plan ({} steps):", steps.len());
    for step in &steps {
        eprintln!("  - {} | {} | args={:?}", step.tool_name, step.title, step.args);
    }
    session.apply_model_plan(steps).expect("apply model plan");
    session.process_plan(true);
    eprintln!("=== execution result ===");
    for step in &session.plan {
        eprintln!(
            "{} => {:?} | {} | {:?}",
            step.tool_name,
            step.status,
            step.summary.clone().unwrap_or_default(),
            step.warnings
        );
    }
    if !session.running && session.plan.iter().any(|s| s.status == PlanStepStatus::Failed) {
        eprintln!("logs:\n{}", session.logs.join("\n"));
    }

    let completed = session.plan.iter().filter(|s| s.status == PlanStepStatus::Completed).count();
    assert!(completed >= 4, "at least reprojection/split/three buffers should complete; plan={:#?}", session.plan);
    let split = session.plan.iter().find(|s| s.tool_name == "gis_split_lines").expect("model must plan gis_split_lines");
    assert_eq!(split.status, PlanStepStatus::Completed, "split failed: {:?}", split.summary);
    let split_features = split
        .output_handle
        .as_ref()
        .and_then(|id| session.handles.get(id))
        .and_then(|h| h.feature_count)
        .unwrap_or(0);
    assert!(split_features > 118, "1 km split must create more features than the 118 source roads, got {split_features}");

    let buffers: Vec<_> = session
        .plan
        .iter()
        .filter(|s| s.tool_name == "gis_buffer" && s.status == PlanStepStatus::Completed)
        .collect();
    assert!(buffers.len() >= 3, "must complete three buffer layers, got {buffers:?}");
    for buffer in &buffers {
        let handle = buffer.output_handle.as_ref().and_then(|id| session.handles.get(id)).expect("buffer output handle");
        assert!(handle.feature_count.unwrap_or(0) > 0, "buffer {} is empty", handle.id);
        assert!(Path::new(&handle.path).is_file(), "buffer output file missing: {}", handle.path);
    }
}
