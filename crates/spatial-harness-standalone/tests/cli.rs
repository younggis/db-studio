use serde_json::{json, Value};
use std::{
    fs,
    path::PathBuf,
    process::Command,
    sync::atomic::{AtomicUsize, Ordering},
};

struct Workspace(PathBuf);
impl Workspace {
    fn create() -> Self {
        static NUMBER: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "db-harness-test-{}-{}",
            std::process::id(),
            NUMBER.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("input.geojson"),json!({
            "type":"FeatureCollection","features":[{"type":"Feature","properties":{"id":1},"geometry":{"type":"Point","coordinates":[104.1,30.6]}}]
        }).to_string()).unwrap();
        Self(dir)
    }

    fn invoke(&self, args: &[&str], code: i32) -> Value {
        let out = Command::new(env!("CARGO_BIN_EXE_spatial-harness"))
            .current_dir(&self.0)
            .env("GIS_AGENT_DATA_DIR", &self.0)
            .env_remove("GIS_AGENT_API_KEY")
            .env_remove("OPENAI_API_KEY")
            .args(args)
            .arg("--json")
            .output()
            .unwrap();
        assert_eq!(
            out.status.code(),
            Some(code),
            "{} {}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).unwrap()
    }
}
impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn offline_tools_and_rules_do_not_need_model_credentials() {
    let w = Workspace::create();
    let info = w.invoke(&["--info"], 0);
    assert_eq!(
        info["implementedTools"],
        w.invoke(&["--list-tools"], 0).as_array().unwrap().len()
    );
    assert_eq!(w.invoke(&["doctor"], 0)["modelConfigured"], false);
    assert_eq!(
        w.invoke(
            &["run", "--input", "input.geojson", "--prompt", "inspect"],
            2
        )["message"],
        "MODEL_NOT_CONFIGURED"
    );
    let report = w.invoke(
        &["run", "--input", "input.geojson", "--rules", "inspect"],
        0,
    );
    assert_eq!(report["steps"][0]["toolName"], "gis_inspect");
    let wait = w.invoke(
        &["run", "--input", "input.geojson", "--tool", "gis_buffer"],
        3,
    );
    assert_eq!(wait["checkpoints"][0]["risk"], "L2");
    let completed = w.invoke(
        &[
            "run",
            "--input",
            "input.geojson",
            "--tool",
            "gis_buffer",
            "--approve-temp",
            "--args",
            r#"{"distanceMeters":100}"#,
        ],
        0,
    );
    let output = PathBuf::from(completed["outputs"][0]["path"].as_str().unwrap());
    assert!(output.is_file());
    assert_eq!(completed["outputs"][0]["featureCount"], 1);
    fs::remove_file(&output).unwrap();
    let _ = fs::remove_dir(output.parent().unwrap());
}

#[test]
fn template_cannot_downgrade_export_to_read_only() {
    let w = Workspace::create();
    fs::write(w.0.join("task.json"),json!({"id":"one","name":"export","createdAt":"test","steps":[
        {"title":"export","toolName":"gis_convert","risk":"L1","inputHandles":["L1"],"args":{"outputPath":"never.gpkg"}}
    ]}).to_string()).unwrap();
    let wait = w.invoke(
        &[
            "run",
            "--input",
            "input.geojson",
            "--template",
            "task.json",
            "--approve-temp",
        ],
        3,
    );
    assert_eq!(wait["checkpoints"][0]["risk"], "L3");
    assert!(!w.0.join("never.gpkg").exists());
}

#[test]
fn unsupported_database_step_stops_before_first_approval() {
    let w = Workspace::create();
    let info = w.invoke(&["doctor"], 0);
    assert_eq!(info["unavailableTools"].as_array().unwrap().len(), 5);
    fs::write(w.0.join("task.json"),json!({"id":"two","name":"mixed","createdAt":"test","steps":[
        {"title":"buffer","toolName":"gis_buffer","risk":"L2","inputHandles":["L1"],"args":{},"outputHandle":"T1"},
        {"title":"import","toolName":"gis_import_database","risk":"L3","inputHandles":["T1"],"args":{}}
    ]}).to_string()).unwrap();
    let result = w.invoke(
        &["run", "--input", "input.geojson", "--template", "task.json"],
        2,
    );
    assert!(result["message"]
        .as_str()
        .unwrap()
        .contains("gis_import_database"));
}

#[test]
fn durable_steps_survive_restart_and_only_one_approval_wins() {
    let w = Workspace::create();
    fs::write(w.0.join("task.json"),json!({"id":"two","name":"mixed","createdAt":"test","steps":[
        {"title":"inspect","toolName":"gis_inspect","risk":"L1","inputHandles":["L1"],"args":{}},
        {"title":"buffer","toolName":"gis_buffer","risk":"L2","inputHandles":["L1"],"args":{"distanceMeters":500},"outputHandle":"T1"}
    ]}).to_string()).unwrap();
    let saved = w.invoke(
        &[
            "prepare",
            "--input",
            "input.geojson",
            "--template",
            "task.json",
        ],
        0,
    );
    let id = saved["runId"].as_str().unwrap();
    assert_eq!(saved["status"], "paused");
    assert_eq!(w.invoke(&["jobs"], 0)["jobs"][0]["runId"], id);
    let first = w.invoke(&["resume", id, "1", "--step"], 0);
    assert_eq!(first["steps"][0]["status"], "completed");
    assert_eq!(first["status"], "paused");
    w.invoke(&["resume", id, "1"], 2);
    let wait = w.invoke(&["resume", id, &first["revision"].to_string()], 3);
    let rev = wait["revision"].to_string();
    let cp = wait["checkpoints"][0]["id"].as_str().unwrap();
    w.invoke(&["resume", id, &rev, "--approve", "wrong"], 2);
    let mut children: Vec<_> = (0..2)
        .map(|_| {
            Command::new(env!("CARGO_BIN_EXE_spatial-harness"))
                .current_dir(&w.0)
                .env("GIS_AGENT_DATA_DIR", &w.0)
                .args(["resume", id, &rev, "--approve", cp, "--json"])
                .stdout(std::process::Stdio::null())
                .spawn()
                .unwrap()
        })
        .collect();
    let mut codes: Vec<_> = children
        .iter_mut()
        .map(|p| p.wait().unwrap().code().unwrap())
        .collect();
    codes.sort();
    assert_eq!(codes, [0, 2]);
    let result = w.invoke(&["status", id], 0);
    assert_eq!(result["status"], "completed");
    assert_eq!(result["outputs"][0]["featureCount"], 1);
    assert!(PathBuf::from(result["outputs"][0]["path"].as_str().unwrap()).is_file());
    w.invoke(&["resume", id, &rev, "--approve", cp], 2);
}

#[test]
fn interrupted_worker_cannot_be_replayed() {
    let w = Workspace::create();
    let saved = w.invoke(
        &[
            "prepare",
            "--input",
            "input.geojson",
            "--tool",
            "gis_inspect",
        ],
        0,
    );
    let id = saved["runId"].as_str().unwrap();
    let db = rusqlite::Connection::open(w.0.join("jobs/runs.sqlite3")).unwrap();
    db.execute("UPDATE jobs_v1 SET state='running' WHERE id=?1", [id])
        .unwrap();
    assert_eq!(w.invoke(&["status", id], 0)["status"], "interrupted");
    w.invoke(&["resume", id, "1"], 2);
    w.invoke(&["cancel", id, "999"], 2);
    assert_eq!(w.invoke(&["cancel", id], 0)["status"], "aborted");
    w.invoke(&["resume", id, "2"], 2);
}

#[test]
fn durable_l3_still_requires_terminal_and_cancel_invalidates_checkpoint() {
    let w = Workspace::create();
    let saved = w.invoke(
        &[
            "prepare",
            "--input",
            "input.geojson",
            "--tool",
            "gis_convert",
            "--args",
            r#"{"outputPath":"never.geojson"}"#,
        ],
        0,
    );
    let id = saved["runId"].as_str().unwrap();
    let wait = w.invoke(&["resume", id, "1"], 3);
    let rev = wait["revision"].to_string();
    let cp = wait["checkpoints"][0]["id"].as_str().unwrap();
    w.invoke(&["resume", id, &rev, "--approve", cp], 2);
    w.invoke(&["cancel", id, "999"], 2);
    assert_eq!(w.invoke(&["cancel", id], 0)["status"], "aborted");
    w.invoke(&["resume", id, &rev, "--approve", cp], 2);
    assert!(!w.0.join("never.geojson").exists());
}

#[test]
fn concurrent_control_requests_prioritize_cancel() {
    let w = Workspace::create();
    let saved = w.invoke(
        &[
            "prepare",
            "--input",
            "input.geojson",
            "--tool",
            "gis_inspect",
        ],
        0,
    );
    let id = saved["runId"].as_str().unwrap();
    let db = rusqlite::Connection::open(w.0.join("jobs/runs.sqlite3")).unwrap();
    let snapshot: String = db
        .query_row("SELECT snapshot FROM jobs_v1 WHERE id=?1", [id], |r| {
            r.get(0)
        })
        .unwrap();
    let session: Value = serde_json::from_str(&snapshot).unwrap();
    let worker = rusqlite::Connection::open(
        PathBuf::from(session["tempDir"].as_str().unwrap()).join("worker.sqlite3"),
    )
    .unwrap();
    worker.execute_batch("BEGIN IMMEDIATE").unwrap();
    db.execute("UPDATE jobs_v1 SET state='running' WHERE id=?1", [id])
        .unwrap();
    assert_eq!(w.invoke(&["pause", id], 0)["requested"], "pause");
    assert_eq!(w.invoke(&["cancel", id], 0)["requested"], "cancel");
    assert_eq!(w.invoke(&["pause", id], 0)["requested"], "cancel");
    drop(worker);
    assert_eq!(w.invoke(&["jobs"], 0)["jobs"][0]["status"], "interrupted");
}

#[test]
fn changed_input_does_not_consume_approval() {
    let w = Workspace::create();
    let saved = w.invoke(
        &[
            "prepare",
            "--input",
            "input.geojson",
            "--tool",
            "gis_buffer",
        ],
        0,
    );
    let id = saved["runId"].as_str().unwrap();
    let wait = w.invoke(&["resume", id, "1"], 3);
    let rev = wait["revision"].to_string();
    let cp = wait["checkpoints"][0]["id"].as_str().unwrap();
    let path = w.0.join("input.geojson");
    let data = fs::read_to_string(&path).unwrap();
    fs::write(&path, data.replace("104.1", "104.2")).unwrap();
    let error = w.invoke(&["resume", id, &rev, "--approve", cp], 2);
    assert!(error["message"]
        .as_str()
        .unwrap()
        .contains("输入文件已变化"));
    assert_eq!(w.invoke(&["status", id], 3)["revision"], wait["revision"]);
    fs::write(path, data).unwrap();
    assert_eq!(
        w.invoke(&["resume", id, &rev, "--approve", cp], 0)["status"],
        "completed"
    );
}

#[test]
fn preview_is_bounded_and_forget_keeps_user_files() {
    let w = Workspace::create();
    let input = w.0.join("input.geojson");
    let mut fc: Value = serde_json::from_slice(&fs::read(&input).unwrap()).unwrap();
    fc["features"] = json!(vec![fc["features"][0].clone(); 15]);
    fs::write(&input, fc.to_string()).unwrap();
    let saved = w.invoke(
        &[
            "prepare",
            "--input",
            "input.geojson",
            "--tool",
            "gis_calc_geometry",
        ],
        0,
    );
    let id = saved["runId"].as_str().unwrap();
    w.invoke(&["forget", id, "1"], 2);
    let wait = w.invoke(&["resume", id, "1"], 3);
    let result = w.invoke(
        &[
            "resume",
            id,
            &wait["revision"].to_string(),
            "--approve",
            wait["checkpoints"][0]["id"].as_str().unwrap(),
        ],
        0,
    );
    let path = PathBuf::from(result["outputs"][0]["path"].as_str().unwrap());
    let preview = w.invoke(&["preview", id], 0);
    assert_eq!(preview["rows"].as_array().unwrap().len(), 10);
    assert_eq!(preview["truncated"], true);
    assert_eq!(preview["featureCount"], 15);
    assert!(preview.get("geometries").is_none());
    let map = w.invoke(&["preview", id, "T1"], 0);
    assert_eq!(map["geometries"][0]["type"], "Point");
    assert_eq!(map["geometries"].as_array().unwrap().len(), 10);
    w.invoke(&["preview", id, "L1"], 2);
    w.invoke(&["forget", id, "1"], 2);
    w.invoke(&["forget", id, &result["revision"].to_string()], 0);
    assert!(path.exists() && input.exists());
    assert_eq!(w.invoke(&["jobs"], 0)["jobs"], json!([]));
}

#[test]
fn overlay_template_cannot_fall_back_to_the_first_input() {
    let dir = Workspace::create();
    fs::write(dir.0.join("pair.json"),json!({
        "name":"Web","id":"pair","createdAt":"2026-01-01T00:00:00Z","steps":[
            {"title":"clip","toolName":"gis_clip","risk":"L2","inputHandles":["L1","L2"],
             "args":{"overlayVersion":1,"sourceHandle":"L1","maskHandle":"L2"},"outputHandle":"T1"}]
    }).to_string()).unwrap();
    let error = dir.invoke(
        &[
            "prepare",
            "--input",
            "input.geojson",
            "--template",
            "pair.json",
        ],
        2,
    );
    assert!(error.to_string().contains("缺少双图层模板输入"));
}

#[test]
fn two_file_cli_uses_the_web_overlay_protocol() {
    let dir = Workspace::create();
    fs::write(dir.0.join("mask.geojson"),json!({
        "type":"FeatureCollection","features":[{"type":"Feature","properties":{},
        "geometry":{"type":"Polygon","coordinates":[[[103,30],[105,30],[105,31],[103,31],[103,30]]]}}]
    }).to_string()).unwrap();
    let result = dir.invoke(
        &[
            "run",
            "--input",
            "input.geojson",
            "--input",
            "mask.geojson",
            "--tool",
            "gis_clip",
            "--approve-temp",
        ],
        0,
    );
    assert_eq!(result["outputs"][0]["featureCount"], 1);
}
