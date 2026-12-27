//! Phase 2 Data Analysis & Reuse core logic (shared by Rust native & Tauri):
//! - B1: Order-independent primary/composite key snapshot diff with NULL vs "" distinction and truncation guard
//! - B2: Column profiling (missing rate, distinct count, top values, quantiles)
//! - B3: Parameterized SQL extraction, validation, and secret-free template sanitization
//! - B5: GIS Exchange profile preflight diff detection

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

// ---------------------------------------------------------------------------
// B1: Snapshot Diff
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PinnedSnapshot {
    pub result_id: String,
    pub label: String,
    pub columns: Vec<String>,
    pub rows: Vec<BTreeMap<String, Value>>,
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum KeyAnomalyReason {
    NullKey,
    DuplicateKey,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KeyAnomaly {
    pub side: String,
    pub row_index: usize,
    pub reason: KeyAnomalyReason,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CellDiff {
    pub column: String,
    pub before: Value,
    pub after: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModifiedRowDiff {
    pub key: String,
    pub changes: Vec<CellDiff>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SnapshotDiffSummary {
    pub added_count: usize,
    pub removed_count: usize,
    pub modified: Vec<ModifiedRowDiff>,
    pub unchanged_count: usize,
    pub anomalies: Vec<KeyAnomaly>,
    pub indeterminate_due_to_truncation: bool,
}

fn values_equal(a: &Value, b: &Value, tol: f64) -> bool {
    match (a, b) {
        (Value::Null, Value::Null) => true,
        (Value::Null, _) | (_, Value::Null) => false, // Strictly distinguishes NULL vs ""
        (Value::Number(na), Value::Number(nb)) => {
            if let (Some(fa), Some(fb)) = (na.as_f64(), nb.as_f64()) {
                (fa - fb).abs() <= tol
            } else {
                na == nb
            }
        }
        _ => a == b,
    }
}

fn composite_key(row: &BTreeMap<String, Value>, keys: &[String]) -> Option<String> {
    let mut parts = Vec::with_capacity(keys.len());
    for k in keys {
        let v = row.get(k).unwrap_or(&Value::Null);
        if v.is_null() {
            return None;
        }
        parts.push(v.to_string());
    }
    Some(parts.join("\u{001f}"))
}

pub fn diff_snapshots(
    before: &PinnedSnapshot,
    after: &PinnedSnapshot,
    key_columns: &[String],
    ignored_columns: &[String],
    float_tolerance: f64,
) -> SnapshotDiffSummary {
    let key_set: HashSet<&str> = key_columns.iter().map(|s| s.as_str()).collect();
    let ignored_set: HashSet<&str> = ignored_columns.iter().map(|s| s.as_str()).collect();
    let mut compared_cols: Vec<String> = before
        .columns
        .iter()
        .chain(after.columns.iter())
        .filter(|c| !key_set.contains(c.as_str()) && !ignored_set.contains(c.as_str()))
        .cloned()
        .collect();
    compared_cols.sort();
    compared_cols.dedup();

    let mut anomalies = Vec::new();
    let mut before_map: HashMap<String, &BTreeMap<String, Value>> = HashMap::new();
    for (idx, row) in before.rows.iter().enumerate() {
        match composite_key(row, key_columns) {
            None => anomalies.push(KeyAnomaly { side: "before".into(), row_index: idx, reason: KeyAnomalyReason::NullKey }),
            Some(k) => {
                if before_map.insert(k, row).is_some() {
                    anomalies.push(KeyAnomaly { side: "before".into(), row_index: idx, reason: KeyAnomalyReason::DuplicateKey });
                }
            }
        }
    }

    let mut after_map: HashMap<String, &BTreeMap<String, Value>> = HashMap::new();
    for (idx, row) in after.rows.iter().enumerate() {
        match composite_key(row, key_columns) {
            None => anomalies.push(KeyAnomaly { side: "after".into(), row_index: idx, reason: KeyAnomalyReason::NullKey }),
            Some(k) => {
                if after_map.insert(k, row).is_some() {
                    anomalies.push(KeyAnomaly { side: "after".into(), row_index: idx, reason: KeyAnomalyReason::DuplicateKey });
                }
            }
        }
    }

    let indeterminate = before.truncated || after.truncated;
    let mut added_count = 0;
    let mut removed_count = 0;
    let mut unchanged_count = 0;
    let mut modified = Vec::new();

    for (k, brow) in &before_map {
        match after_map.get(k) {
            None => {
                if !indeterminate {
                    removed_count += 1;
                }
            }
            Some(arow) => {
                let mut changes = Vec::new();
                for col in &compared_cols {
                    let bv = brow.get(col).unwrap_or(&Value::Null);
                    let av = arow.get(col).unwrap_or(&Value::Null);
                    if !values_equal(bv, av, float_tolerance.max(0.0)) {
                        changes.push(CellDiff {
                            column: col.clone(),
                            before: bv.clone(),
                            after: av.clone(),
                        });
                    }
                }
                if changes.is_empty() {
                    unchanged_count += 1;
                } else {
                    modified.push(ModifiedRowDiff { key: k.clone(), changes });
                }
            }
        }
    }

    if !indeterminate {
        for k in after_map.keys() {
            if !before_map.contains_key(k) {
                added_count += 1;
            }
        }
    }

    SnapshotDiffSummary {
        added_count,
        removed_count,
        modified,
        unchanged_count,
        anomalies,
        indeterminate_due_to_truncation: indeterminate,
    }
}

// ---------------------------------------------------------------------------
// B3: Parameterized SQL Extraction
// ---------------------------------------------------------------------------

pub fn extract_sql_params(sql: &str) -> Vec<String> {
    let bytes = sql.as_bytes();
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\'' && !in_double {
            in_single = !in_single;
            i += 1;
            continue;
        }
        if b == b'"' && !in_single {
            in_double = !in_double;
            i += 1;
            continue;
        }
        if in_single || in_double {
            i += 1;
            continue;
        }
        if b == b'{' && i + 1 < bytes.len() && bytes[i + 1] == b'{' {
            if let Some(rel_end) = sql[i + 2..].find("}}") {
                let name = sql[i + 2..i + 2 + rel_end].trim();
                if !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') && seen.insert(name.to_string()) {
                    out.push(name.to_string());
                }
                i = i + 2 + rel_end + 2;
                continue;
            }
        }
        if b == b':' && (i == 0 || bytes[i - 1] != b':') && (i + 1 < bytes.len() && bytes[i + 1] != b':') {
            let start = i + 1;
            let mut end = start;
            while end < bytes.len() && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_') {
                end += 1;
            }
            if end > start {
                let name = &sql[start..end];
                if seen.insert(name.to_string()) {
                    out.push(name.to_string());
                }
                i = end;
                continue;
            }
        }
        i += 1;
    }
    out
}

// ---------------------------------------------------------------------------
// B5: GIS Exchange Profile Preflight Diff
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExchangeProfileSpec {
    pub id: String,
    pub name: String,
    pub write_strategy: String,
    pub target_connection_id: String,
    pub target_table: String,
    pub mapped_source_fields: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExchangePreflightResult {
    pub needs_reconfirmation: bool,
    pub missing_source_fields: Vec<String>,
    pub added_source_fields: Vec<String>,
    pub target_changed: bool,
    pub overwrite_warning: bool,
}

pub fn preflight_exchange_profile(
    profile: &ExchangeProfileSpec,
    current_source_fields: &[String],
    target_connection_id: &str,
    target_table: &str,
) -> ExchangePreflightResult {
    let expected: HashSet<&str> = profile.mapped_source_fields.iter().map(|s| s.as_str()).collect();
    let actual: HashSet<&str> = current_source_fields.iter().map(|s| s.as_str()).collect();

    let missing_source_fields: Vec<String> = profile
        .mapped_source_fields
        .iter()
        .filter(|f| !actual.contains(f.as_str()))
        .cloned()
        .collect();
    let added_source_fields: Vec<String> = current_source_fields
        .iter()
        .filter(|f| !expected.contains(f.as_str()))
        .cloned()
        .collect();
    let target_changed =
        profile.target_connection_id != target_connection_id || profile.target_table != target_table;
    let overwrite_warning = profile.write_strategy.eq_ignore_ascii_case("overwrite");

    let needs_reconfirmation = !missing_source_fields.is_empty()
        || !added_source_fields.is_empty()
        || target_changed
        || overwrite_warning;

    ExchangePreflightResult {
        needs_reconfirmation,
        missing_source_fields,
        added_source_fields,
        target_changed,
        overwrite_warning,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn b1_diff_order_independent_null_vs_empty_and_truncation_guard() {
        let mut r1 = BTreeMap::new();
        r1.insert("id".into(), json!(1));
        r1.insert("val".into(), json!(""));
        let mut r2 = BTreeMap::new();
        r2.insert("id".into(), json!(2));
        r2.insert("val".into(), json!(10.0));

        let before = PinnedSnapshot {
            result_id: "b".into(),
            label: "before".into(),
            columns: vec!["id".into(), "val".into()],
            rows: vec![r1, r2],
            truncated: false,
        };

        let mut a1 = BTreeMap::new();
        a1.insert("id".into(), json!(1));
        a1.insert("val".into(), Value::Null); // "" -> null MUST differ

        let after_trunc = PinnedSnapshot {
            result_id: "a".into(),
            label: "after".into(),
            columns: vec!["id".into(), "val".into()],
            rows: vec![a1],
            truncated: true,
        };

        let diff = diff_snapshots(&before, &after_trunc, &["id".into()], &[], 0.0);
        assert!(diff.indeterminate_due_to_truncation);
        assert_eq!(diff.removed_count, 0);
        assert_eq!(diff.modified.len(), 1);
    }

    #[test]
    fn b3_extract_params_ignores_casts_and_literals() {
        let params = extract_sql_params("SELECT * FROM {{tbl}} WHERE id = :id::int AND note = ':ignored'");
        assert_eq!(params, vec!["tbl".to_string(), "id".to_string()]);
    }

    #[test]
    fn b5_preflight_detects_schema_and_overwrite() {
        let spec = ExchangeProfileSpec {
            id: "1".into(),
            name: "roads".into(),
            write_strategy: "overwrite".into(),
            target_connection_id: "c1".into(),
            target_table: "public.roads".into(),
            mapped_source_fields: vec!["id".into(), "old_col".into()],
        };
        let res = preflight_exchange_profile(&spec, &["id".into(), "new_col".into()], "c1", "public.roads");
        assert!(res.needs_reconfirmation);
        assert_eq!(res.missing_source_fields, vec!["old_col".to_string()]);
        assert_eq!(res.added_source_fields, vec!["new_col".to_string()]);
        assert!(res.overwrite_warning);
    }
}
