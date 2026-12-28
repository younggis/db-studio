use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use serde_json::{json, Value};
use uuid::Uuid;

fn bin_path() -> &'static str {
    env!("CARGO_BIN_EXE_spatial-harness")
}

fn fixture_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("tests")
        .join("spatial-harness-eval")
        .join("fixtures")
        .join("v2")
}

fn run_v2(
    v2_root: &PathBuf,
    allowed_root: &PathBuf,
    args: &[&str],
    stdin_json: Option<&Value>,
) -> (i32, Value) {
    let mut cmd = Command::new(bin_path());
    cmd.arg("v2")
        .args(args)
        .arg("--json")
        .env("SPATIAL_HARNESS_V2_ROOT", v2_root)
        .env("SPATIAL_HARNESS_V2_ALLOWED_ROOTS", allowed_root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = cmd.spawn().expect("spawn spatial-harness v2");
    if let Some(payload) = stdin_json {
        let s = serde_json::to_string(payload).unwrap();
        child.stdin.as_mut().unwrap().write_all(s.as_bytes()).unwrap();
    }
    let out = child.wait_with_output().expect("wait spatial-harness v2");
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let val: Value = serde_json::from_str(stdout.trim())
        .unwrap_or_else(|e| panic!("invalid JSON stdout: {e}\nstdout={stdout}\nstderr={}", String::from_utf8_lossy(&out.stderr)));
    (out.status.code().unwrap_or(-1), val)
}

#[test]
fn t06_cli_v2_runs_offline_stations_workflow_without_gis_layers() {
    let base = std::env::temp_dir().join(format!("sh-cli-v2-{}", Uuid::new_v4().simple()));
    let v2_root = base.join("state");
    let ws_root = base.join("ws");
    fs::create_dir_all(&v2_root).unwrap();
    fs::create_dir_all(&ws_root).unwrap();

    let csv_dst = ws_root.join("stations.csv");
    fs::copy(fixture_dir().join("stations.csv"), &csv_dst).unwrap();

    // 1. v2 doctor
    let (code, doc) = run_v2(&v2_root, &ws_root, &["doctor"], None);
    assert_eq!(code, 0);
    assert_eq!(doc["protocolVersion"], 2);

    // 2. v2 bind
    let (code, bound) = run_v2(
        &v2_root,
        &ws_root,
        &["bind", "--file", &csv_dst.to_string_lossy()],
        None,
    );
    assert_eq!(code, 0);
    let res_id = bound["resource"]["id"].as_str().unwrap().to_string();

    // 3. v2 prepare
    let draft: Value = serde_json::from_str(
        &fs::read_to_string(fixture_dir().join("stations.plan.json")).unwrap(),
    )
    .unwrap();
    let (code, mut snap) = run_v2(
        &v2_root,
        &ws_root,
        &["prepare"],
        Some(&json!({ "draft": draft, "bindings": { "stations": res_id } })),
    );
    assert_eq!(code, 0);
    let run_id = snap["runId"].as_str().unwrap().to_string();
    assert_eq!(snap["status"], "prepared");

    // 4. Start + drive approvals until succeeded
    let (code, cmd_res) = run_v2(
        &v2_root,
        &ws_root,
        &["command", "--advance"],
        Some(&json!({
            "protocolVersion": 2,
            "runId": run_id,
            "expectedRevision": snap["revision"],
            "commandId": "cmd-start",
            "command": { "type": "start" }
        })),
    );
    assert_eq!(code, 0);
    snap = cmd_res["snapshot"].clone();

    let mut idx = 0;
    while snap["status"] == "awaitingApproval" {
        idx += 1;
        let cp_id = snap["pendingCheckpoint"]["id"].as_str().unwrap().to_string();
        let (c, r) = run_v2(
            &v2_root,
            &ws_root,
            &["command", "--advance"],
            Some(&json!({
                "protocolVersion": 2,
                "runId": run_id,
                "expectedRevision": snap["revision"],
                "commandId": format!("cmd-app-{idx}"),
                "command": { "type": "approve", "checkpointId": cp_id }
            })),
        );
        assert_eq!(c, 0);
        snap = r["snapshot"].clone();
    }
    assert_eq!(snap["status"], "succeeded");

    // 5. v2 events & artifact
    let (code, evs) = run_v2(&v2_root, &ws_root, &["events", &run_id, "--after-seq", "0"], None);
    assert_eq!(code, 0);
    assert!(!evs["events"].as_array().unwrap().is_empty());

    let archive = snap["resources"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["kind"] == "archive")
        .unwrap();
    let art_id = archive["id"].as_str().unwrap();
    let out_zip = ws_root.join("downloaded.zip");
    let (code, art_info) = run_v2(
        &v2_root,
        &ws_root,
        &["artifact", &run_id, art_id, "--output", &out_zip.to_string_lossy()],
        None,
    );
    assert_eq!(code, 0);
    assert!(art_info["sizeBytes"].as_u64().unwrap() > 100);
    assert!(out_zip.exists());

    // 6. Reject unknown protocol version
    let (bad_code, bad_res) = run_v2(
        &v2_root,
        &ws_root,
        &["prepare"],
        Some(&json!({
            "draft": { "protocolVersion": 99, "mode": "general", "steps": [] },
            "bindings": {}
        })),
    );
    assert_eq!(bad_code, 2);
    assert_eq!(bad_res["error"]["code"], "PROTOCOL_UNSUPPORTED");

    let _ = fs::remove_dir_all(&base);
}
