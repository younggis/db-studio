use serde::Deserialize;
use storage_core::{DatabaseEngine, RowCountMode};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Contract {
    engine: String,
    name: String,
    port: u16,
    row_count_mode: String,
    enabled: Vec<String>,
}

// The same fixture is checked against the TypeScript capability matrix in Vitest.
#[test]
fn engine_contract_matches_desktop() {
    let fixture = include_str!("../../../tests/fixtures/engine-contract.json");
    let contracts: Vec<Contract> = serde_json::from_str(fixture).unwrap();
    assert!(!contracts.is_empty());
    for mut contract in contracts {
        let engine: DatabaseEngine =
            serde_json::from_value(contract.engine.clone().into()).unwrap();
        assert_eq!(serde_json::to_value(engine).unwrap(), contract.engine);
        assert_eq!(
            DatabaseEngine::ALL.iter().filter(|&&e| e == engine).count(),
            1
        );
        assert_eq!(engine.display_name(), contract.name);
        assert_eq!(engine.default_port(), Some(contract.port));
        let caps = engine.capabilities();
        let mode = match caps.row_count_mode {
            RowCountMode::ExactDrain => "exact-drain",
            RowCountMode::HasMoreOnly => "has-more-only",
        };
        assert_eq!(mode, contract.row_count_mode);
        let fields = serde_json::to_value(caps).unwrap();
        let mut active: Vec<_> = fields
            .as_object()
            .unwrap()
            .iter()
            .filter(|(_, value)| value.as_bool() == Some(true))
            .map(|(key, _)| key.strip_prefix("supports_").unwrap().to_owned())
            .collect();
        active.sort();
        contract.enabled.sort();
        assert_eq!(active, contract.enabled, "{engine:?}");
    }
}
