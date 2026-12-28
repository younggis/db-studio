use std::fs;
use std::path::PathBuf;

use harness_runtime::tools::register_all_tools;
use harness_runtime::ToolRegistry;
use serde_json::json;

fn main() {
    let mut reg = ToolRegistry::new();
    register_all_tools(&mut reg).expect("register all v2 tools");

    let tools: Vec<_> = reg.catalog().all_specs().into_iter().cloned().collect();
    let out = json!({
        "catalogRevision": reg.catalog().revision(),
        "toolCount": tools.len(),
        "tools": tools,
    });

    let out_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("contracts")
        .join("harness")
        .join("v2");
    fs::create_dir_all(&out_dir).expect("create contracts dir");
    let out_path = out_dir.join("catalog.schema.json");
    fs::write(
        &out_path,
        serde_json::to_string_pretty(&out).expect("serialize") + "\n",
    )
    .expect("write catalog.schema.json");
    println!("Wrote {}", out_path.display());
}
