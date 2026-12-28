use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use gis_agent::host::requires_database;
use gis_agent::{all_tool_descriptors, tool_produces_output, RiskLevel, ToolCategory};
use serde::Deserialize;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct V1Snapshot {
    expected_count: usize,
    known_differences: Vec<KnownDifference>,
    tools: Vec<V1ToolEntry>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct KnownDifference {
    tool: String,
    kind: String,
    rust: String,
    ts: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct V1ToolEntry {
    name: String,
    category: String,
    rust_risk: String,
    produces_output: bool,
    requires_database: bool,
}

fn load_v1_snapshot() -> V1Snapshot {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let path = manifest_dir
        .join("..")
        .join("..")
        .join("tests")
        .join("spatial-harness-eval")
        .join("fixtures")
        .join("v1")
        .join("gis-tools.json");
    let raw = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("failed to read V1 snapshot {}: {e}", path.display()));
    serde_json::from_str(&raw).expect("valid V1 snapshot json")
}

fn risk_str(risk: RiskLevel) -> &'static str {
    match risk {
        RiskLevel::L1 => "L1",
        RiskLevel::L2 => "L2",
        RiskLevel::L3 => "L3",
    }
}

fn category_str(category: ToolCategory) -> &'static str {
    match category {
        ToolCategory::Core => "Core",
        ToolCategory::Data => "Data",
        ToolCategory::Overlay => "Overlay",
        ToolCategory::VectorAdvanced => "VectorAdvanced",
        ToolCategory::Raster => "Raster",
    }
}

#[test]
fn rust_v1_catalog_has_exact_63_unique_tools_matching_snapshot() {
    let snapshot = load_v1_snapshot();
    let descriptors = all_tool_descriptors();

    assert_eq!(snapshot.expected_count, 63);
    assert_eq!(descriptors.len(), 63);

    let actual_names: BTreeSet<String> = descriptors.iter().map(|d| d.name.to_string()).collect();
    let expected_names: BTreeSet<String> = snapshot.tools.iter().map(|t| t.name.clone()).collect();
    assert_eq!(actual_names.len(), 63, "duplicate names in Rust V1 registry");

    let missing: Vec<_> = expected_names.difference(&actual_names).cloned().collect();
    let extra: Vec<_> = actual_names.difference(&expected_names).cloned().collect();
    assert!(
        missing.is_empty() && extra.is_empty(),
        "V1 catalog drift: missing={missing:?}, extra={extra:?}"
    );
}

#[test]
fn rust_v1_catalog_metadata_and_known_differences_match_snapshot() {
    let snapshot = load_v1_snapshot();
    let descriptors = all_tool_descriptors();
    let by_name: BTreeMap<_, _> = descriptors.iter().map(|d| (d.name, d)).collect();

    for entry in &snapshot.tools {
        let desc = by_name
            .get(entry.name.as_str())
            .unwrap_or_else(|| panic!("missing descriptor {}", entry.name));
        assert_eq!(
            risk_str(desc.risk),
            entry.rust_risk,
            "risk mismatch for {}",
            entry.name
        );
        assert_eq!(
            category_str(desc.category),
            entry.category,
            "category mismatch for {}",
            entry.name
        );
        assert_eq!(
            tool_produces_output(entry.name.as_str()),
            entry.produces_output,
            "produces_output mismatch for {}",
            entry.name
        );
        assert_eq!(
            requires_database(entry.name.as_str()),
            entry.requires_database,
            "requires_database mismatch for {}",
            entry.name
        );
    }

    let dup_diff = snapshot
        .known_differences
        .iter()
        .find(|d| d.tool == "gis_find_duplicates" && d.kind == "risk_level")
        .expect("gis_find_duplicates known risk diff documented");
    assert_eq!(dup_diff.rust, "L1");
    assert_eq!(dup_diff.ts, "L2");
}
