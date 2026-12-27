//! Phase 3 GIS Spatial Data Governance core logic (shared by Rust native & Tauri):
//! - C1: Stable feature UID (`result_id::source_row_index`) & bbox multi-select
//! - C2: PostGIS Map-to-SQL draft generator with unknown-SRID safety block
//! - C3: Spatial QA checks (null-geometry, anomalous-srid, required-fields, duplicate-feature)
//! - C4: Immutable repair preview & optimistic concurrency commit classification
//! - C5: Spatial pipeline template datasource & edition re-validation

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const SPATIAL_QA_RULE_VERSION: &str = "1.0.0";

// ---------------------------------------------------------------------------
// C1: Stable Feature Identity
// ---------------------------------------------------------------------------

pub fn feature_uid(result_id: &str, source_row_index: usize) -> String {
    format!("{result_id}::{source_row_index}")
}

// ---------------------------------------------------------------------------
// C2: Map-to-SQL Draft Generator (PostGIS)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SpatialPredicate {
    Contains,
    Intersects,
    DWithin,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MapToSqlDraft {
    pub sql: String,
    pub srid: i32,
    pub distance_unit: String,
    pub auto_execute: bool,
}

pub fn generate_postgis_bbox_draft(
    schema: &str,
    table: &str,
    geom_column: &str,
    srid: Option<i32>,
    predicate: SpatialPredicate,
    bbox: [f64; 4],
    limit: usize,
) -> std::result::Result<MapToSqlDraft, String> {
    let srid = match srid {
        Some(s) if s > 0 => s,
        _ => {
            return Err("目标几何列坐标系 (SRID) 未知，已阻止生成有歧义的空间查询条件".into());
        }
    };
    let q = |s: &str| format!("\"{}\"", s.replace('"', "\"\""));
    let tbl = format!("{}.{}", q(if schema.is_empty() { "public" } else { schema }), q(table));
    let geom = q(if geom_column.is_empty() { "geom" } else { geom_column });
    let env = format!("ST_MakeEnvelope({}, {}, {}, {}, {})", bbox[0], bbox[1], bbox[2], bbox[3], srid);
    let (where_clause, unit) = match predicate {
        SpatialPredicate::Contains => (format!("ST_Contains({env}, {geom})"), "坐标系单位".to_string()),
        SpatialPredicate::Intersects => (format!("ST_Intersects({geom}, {env})"), "坐标系单位".to_string()),
        SpatialPredicate::DWithin => {
            if srid == 4326 {
                (format!("ST_DWithin({geom}::geography, {env}::geography, 100)"), "米 (geography)".to_string())
            } else {
                (format!("ST_DWithin({geom}, {env}, 100)"), "米 (投影坐标系)".to_string())
            }
        }
    };
    let clamped_limit = limit.clamp(1, 10_000);
    let sql = format!(
        "-- 地图空间查询草稿（请确认后手动执行）\nSELECT *\nFROM {tbl}\nWHERE {where_clause}\nLIMIT {clamped_limit};"
    );
    Ok(MapToSqlDraft {
        sql,
        srid,
        distance_unit: unit,
        auto_execute: false,
    })
}

// ---------------------------------------------------------------------------
// C3: Spatial QA & C4: Repair Commit Classification
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QaFeatureInput {
    pub result_id: String,
    pub source_row_index: usize,
    pub geometry_wkt: Option<String>,
    pub srid: Option<i32>,
    pub properties: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QaIssueRecord {
    pub rule_id: String,
    pub rule_version: String,
    pub feature_uid: String,
    pub source_row_index: usize,
    pub message: String,
}

pub fn run_spatial_qa(
    features: &[QaFeatureInput],
    expected_srid: Option<i32>,
    required_fields: &[String],
) -> Vec<QaIssueRecord> {
    let mut issues = Vec::new();
    let mut seen_geom: HashMap<&str, usize> = HashMap::new();

    for f in features {
        let uid = feature_uid(&f.result_id, f.source_row_index);
        match f.geometry_wkt.as_deref().map(str::trim) {
            None | Some("") => {
                issues.push(QaIssueRecord {
                    rule_id: "null-geometry".into(),
                    rule_version: SPATIAL_QA_RULE_VERSION.into(),
                    feature_uid: uid.clone(),
                    source_row_index: f.source_row_index,
                    message: "几何为空".into(),
                });
            }
            Some(wkt) => {
                if let Some(prev_row) = seen_geom.insert(wkt, f.source_row_index) {
                    issues.push(QaIssueRecord {
                        rule_id: "duplicate-feature".into(),
                        rule_version: SPATIAL_QA_RULE_VERSION.into(),
                        feature_uid: uid.clone(),
                        source_row_index: f.source_row_index,
                        message: format!("与第 {} 行存在重复几何", prev_row + 1),
                    });
                }
            }
        }
        if let Some(exp) = expected_srid {
            if f.srid != Some(exp) {
                issues.push(QaIssueRecord {
                    rule_id: "anomalous-srid".into(),
                    rule_version: SPATIAL_QA_RULE_VERSION.into(),
                    feature_uid: uid.clone(),
                    source_row_index: f.source_row_index,
                    message: format!("SRID 异常：当前 {:?}，期望 {exp}", f.srid),
                });
            }
        }
        for field in required_fields {
            let missing = match f.properties.get(field) {
                None | Some(Value::Null) => true,
                Some(Value::String(s)) => s.trim().is_empty(),
                _ => false,
            };
            if missing {
                issues.push(QaIssueRecord {
                    rule_id: "required-fields".into(),
                    rule_version: SPATIAL_QA_RULE_VERSION.into(),
                    feature_uid: uid.clone(),
                    source_row_index: f.source_row_index,
                    message: format!("必填字段 \"{field}\" 为空"),
                });
            }
        }
    }
    issues
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RepairCommitStatus {
    Committed,
    RolledBack,
    Partial,
    NotExecuted,
}

pub fn classify_repair_commit(
    stale_count: usize,
    failed_count: usize,
    rolled_back: bool,
) -> RepairCommitStatus {
    if stale_count > 0 {
        RepairCommitStatus::NotExecuted
    } else if failed_count == 0 {
        RepairCommitStatus::Committed
    } else if rolled_back {
        RepairCommitStatus::RolledBack
    } else {
        RepairCommitStatus::Partial
    }
}

// ---------------------------------------------------------------------------
// C5: Spatial Pipeline Template Re-validation
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpatialTemplateRevalidation {
    pub valid: bool,
    pub missing_fields: Vec<String>,
    pub crs_mismatch: bool,
}

pub fn revalidate_template_datasource(
    required_fields: &[String],
    expected_srid: Option<i32>,
    actual_fields: &[String],
    actual_srid: Option<i32>,
) -> SpatialTemplateRevalidation {
    let actual_set: HashSet<&str> = actual_fields.iter().map(|s| s.as_str()).collect();
    let missing_fields: Vec<String> = required_fields
        .iter()
        .filter(|f| !actual_set.contains(f.as_str()))
        .cloned()
        .collect();
    let crs_mismatch = match (expected_srid, actual_srid) {
        (Some(e), Some(a)) => e != a,
        _ => false,
    };
    SpatialTemplateRevalidation {
        valid: missing_fields.is_empty() && !crs_mismatch,
        missing_fields,
        crs_mismatch,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn c2_blocks_unknown_srid_and_generates_draft() {
        assert!(generate_postgis_bbox_draft("public", "roads", "geom", None, SpatialPredicate::Intersects, [0.0, 0.0, 1.0, 1.0], 100).is_err());
        let draft = generate_postgis_bbox_draft("public", "roads", "geom", Some(4326), SpatialPredicate::Contains, [116.0, 39.0, 117.0, 40.0], 100).unwrap();
        assert!(!draft.auto_execute);
        assert!(draft.sql.contains("ST_Contains"));
    }

    #[test]
    fn c3_c4_c5_spatial_qa_commit_and_template_validation() {
        let mut p1 = BTreeMap::new();
        p1.insert("road_id".into(), json!("R1"));
        let f1 = QaFeatureInput { result_id: "r1".into(), source_row_index: 0, geometry_wkt: Some("POINT(1 2)".into()), srid: Some(3857), properties: p1 };
        let f2 = QaFeatureInput { result_id: "r1".into(), source_row_index: 1, geometry_wkt: None, srid: Some(4326), properties: BTreeMap::new() };
        let issues = run_spatial_qa(&[f1, f2], Some(4326), &["road_id".into()]);
        assert_eq!(issues.len(), 3); // anomalous-srid + null-geometry + required-fields
        assert_eq!(classify_repair_commit(1, 0, false), RepairCommitStatus::NotExecuted);
        assert_eq!(classify_repair_commit(0, 2, true), RepairCommitStatus::RolledBack);

        let rev = revalidate_template_datasource(&["road_id".into()], Some(4326), &["id".into()], Some(3857));
        assert!(!rev.valid);
        assert!(rev.crs_mismatch);
    }
}
