use gis_agent::AgentSession;
use storage_core::AiModelSettings;

fn load_settings() -> AiModelSettings {
    let dir = std::env::var("APPDATA").unwrap_or_default();
    let path = std::path::Path::new(&dir).join("db-studio-next").join("ai-settings.json");
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

#[tokio::test]
#[ignore = "uses local model credentials, sends layer context and runs model-selected GIS tools"]
async fn live_model_plans_and_executes_real_shapefile() {
    let settings = load_settings();
    if settings.api_key.trim().is_empty() {
        eprintln!("skip: ai-settings.json has no api key");
        return;
    }
    let shp = r"F:\temp\city_0125.shp";
    if !std::path::Path::new(shp).exists() {
        eprintln!("skip: missing {shp}");
        return;
    }
    let mut session = AgentSession::new();
    let handle = session.register_file(shp, "city_0125.shp");
    let prompt = format!(
        "对图层 {} 执行检测几何检查，再对其做 500 米缓冲，最后计算几何长度/面积。只使用本地可执行工具：gis_check_geometry、gis_buffer、gis_calc_geometry。",
        handle.id
    );
    let steps = session
        .request_model_plan(&settings, &prompt)
        .await
        .expect("configured model must return a controlled GIS plan");
    eprintln!("model plan ({} steps):", steps.len());
    for s in &steps {
        eprintln!("  - {} [{}] args={:?}", s.tool_name, s.title, s.args);
    }
    assert!(!steps.is_empty());
    session.apply_model_plan(steps).expect("model plan applies");
    session.process_plan(true);
    for step in &session.plan {
        eprintln!(
            "executed {} => {:?} | {}",
            step.tool_name,
            step.status,
            step.summary.clone().unwrap_or_default()
        );
    }
    assert!(
        session.plan.iter().any(|s| s.status == gis_agent::PlanStepStatus::Completed),
        "at least one model-selected tool must execute locally: logs={:?}",
        session.logs
    );
}
