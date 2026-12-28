use std::fs;
use std::path::PathBuf;

use harness_core::PROTOCOL_VERSION_V2;
use serde_json::json;

fn main() {
    let out_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("contracts")
        .join("harness")
        .join("v2");
    fs::create_dir_all(&out_dir).expect("create contracts/harness/v2");

    let schema = json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "title": "SpatialHarnessProtocolV2",
        "protocolVersion": PROTOCOL_VERSION_V2,
        "enums": {
            "ErrorCode": [
                "PROTOCOL_UNSUPPORTED",
                "TOOL_UNAVAILABLE",
                "PORT_MISSING",
                "TYPE_MISMATCH",
                "PLAN_LIMIT",
                "SCOPE_DENIED",
                "PERMISSION_DENIED",
                "INPUT_CHANGED",
                "STALE_REVISION",
                "CHECKPOINT_STALE",
                "BUDGET_EXCEEDED",
                "INCOMPLETE_INPUT",
                "VERIFY_FAILED",
                "EFFECT_UNKNOWN",
                "INVALID_PARAMS",
                "DUPLICATE_STEP",
                "CYCLE_DETECTED",
                "DANGLING_REF",
                "INVALID_TRANSITION",
                "COMMAND_CONFLICT",
                "NOT_FOUND",
                "INTERNAL_ERROR"
            ],
            "ResourceKind": [
                "file",
                "directory",
                "table",
                "queryResult",
                "vector",
                "raster",
                "connection",
                "document",
                "image",
                "map",
                "report",
                "archive",
                "issueSet",
                "verification"
            ],
            "Completeness": ["full", "sample", "partial", "unknown"],
            "TaskMode": ["spatial", "general", "hybrid"],
            "Risk": ["L1", "L2", "L3"],
            "Permission": [
                "workspace.read",
                "workspace.stage",
                "export.write",
                "db.read",
                "db.write",
                "network.egress",
                "process.execute",
                "browser.control"
            ],
            "Effect": ["read", "stagedWrite", "externalWrite"],
            "RetryPolicy": ["never", "idempotentOnly", "manualReview"],
            "ToolKind": ["query", "data", "orchestration"],
            "ToolAvailability": ["registered", "available", "eligible"],
            "RunStatus": [
                "prepared",
                "running",
                "awaitingApproval",
                "paused",
                "interrupted",
                "failed",
                "cancelled",
                "succeeded"
            ],
            "StepStatus": [
                "pending",
                "running",
                "awaitingApproval",
                "succeeded",
                "failed",
                "skipped",
                "cancelled",
                "interrupted"
            ],
            "EventType": [
                "runPrepared",
                "stepStarted",
                "progress",
                "approvalRequested",
                "artifactCommitted",
                "verificationCompleted",
                "runStateChanged"
            ]
        }
    });

    let schema_path = out_dir.join("protocol.schema.json");
    let serialized = serde_json::to_string_pretty(&schema).expect("serialize schema") + "\n";
    fs::write(&schema_path, serialized).expect("write protocol.schema.json");
    println!("Wrote {}", schema_path.display());
}
