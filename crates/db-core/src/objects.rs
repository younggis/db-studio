//! Extended database object management (P1-2):
//! Materialized views, sequences, triggers, procedures, and functions.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use storage_core::{ConnectionProfile, DatabaseEngine};

use crate::{execute_query, DbError, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DbObjectKind {
    MaterializedView,
    Sequence,
    Trigger,
    Procedure,
    Function,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DbObjectSummary {
    pub schema: String,
    pub name: String,
    pub kind: DbObjectKind,
}

/// Checks if the given engine supports the requested extended object kind.
pub fn is_object_supported(engine: DatabaseEngine, kind: DbObjectKind) -> bool {
    let f = engine.commercial_capabilities().supported_objects;
    match kind {
        DbObjectKind::MaterializedView => f.materialized_views,
        DbObjectKind::Sequence => f.sequences,
        DbObjectKind::Trigger => f.triggers,
        DbObjectKind::Procedure => f.procedures,
        DbObjectKind::Function => f.functions,
    }
}

/// Lists extended database objects for a schema (gated by `SupportedObjectFlags`).
pub async fn list_objects(
    profile: &ConnectionProfile,
    schema: &str,
    kind: DbObjectKind,
) -> Result<Vec<DbObjectSummary>> {
    if !is_object_supported(profile.engine, kind) {
        return Err(DbError::Unsupported(format!(
            "{} 不支持 {:?} 对象",
            profile.engine.display_name(),
            kind
        )));
    }
    let esc = schema.replace('\'', "''");
    let sql = match (profile.engine, kind) {
        (DatabaseEngine::Postgres | DatabaseEngine::Kingbase | DatabaseEngine::Opengauss | DatabaseEngine::Greenplum, DbObjectKind::MaterializedView) => {
            format!("SELECT matviewname AS name FROM pg_matviews WHERE schemaname = '{esc}' ORDER BY matviewname")
        }
        (DatabaseEngine::Postgres | DatabaseEngine::Kingbase | DatabaseEngine::Opengauss | DatabaseEngine::Greenplum, DbObjectKind::Sequence) => {
            format!("SELECT sequence_name AS name FROM information_schema.sequences WHERE sequence_schema = '{esc}' ORDER BY sequence_name")
        }
        (DatabaseEngine::Postgres | DatabaseEngine::Kingbase | DatabaseEngine::Opengauss | DatabaseEngine::Greenplum, DbObjectKind::Trigger) => {
            format!("SELECT DISTINCT trigger_name AS name FROM information_schema.triggers WHERE trigger_schema = '{esc}' ORDER BY trigger_name")
        }
        (DatabaseEngine::Postgres | DatabaseEngine::Kingbase | DatabaseEngine::Opengauss | DatabaseEngine::Greenplum, DbObjectKind::Function | DbObjectKind::Procedure) => {
            let rtype = if kind == DbObjectKind::Procedure { "PROCEDURE" } else { "FUNCTION" };
            format!("SELECT routine_name AS name FROM information_schema.routines WHERE routine_schema = '{esc}' AND routine_type = '{rtype}' ORDER BY routine_name")
        }
        (DatabaseEngine::Mysql | DatabaseEngine::Mariadb | DatabaseEngine::Tidb | DatabaseEngine::Oceanbase, DbObjectKind::Trigger) => {
            format!("SELECT TRIGGER_NAME AS name FROM information_schema.TRIGGERS WHERE TRIGGER_SCHEMA = '{esc}' ORDER BY TRIGGER_NAME")
        }
        (DatabaseEngine::Mysql | DatabaseEngine::Mariadb | DatabaseEngine::Tidb | DatabaseEngine::Oceanbase, DbObjectKind::Function | DbObjectKind::Procedure) => {
            let rtype = if kind == DbObjectKind::Procedure { "PROCEDURE" } else { "FUNCTION" };
            format!("SELECT ROUTINE_NAME AS name FROM information_schema.ROUTINES WHERE ROUTINE_SCHEMA = '{esc}' AND ROUTINE_TYPE = '{rtype}' ORDER BY ROUTINE_NAME")
        }
        (DatabaseEngine::Sqlite, DbObjectKind::Trigger) => {
            "SELECT name FROM sqlite_master WHERE type = 'trigger' ORDER BY name".into()
        }
        (DatabaseEngine::Clickhouse, DbObjectKind::MaterializedView) => {
            format!("SELECT name FROM system.tables WHERE database = '{esc}' AND engine = 'MaterializedView' ORDER BY name")
        }
        other => {
            return Err(DbError::Unsupported(format!(
                "{} 暂未接入 {:?} 列表查询",
                other.0.display_name(),
                other.1
            )));
        }
    };
    let res = execute_query(profile, &sql, 500).await?;
    Ok(res
        .rows
        .into_iter()
        .filter_map(|r| r.get("name").and_then(Value::as_str).map(|n| DbObjectSummary {
            schema: schema.to_string(),
            name: n.to_string(),
            kind,
        }))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gates_object_kinds_by_engine() {
        assert!(is_object_supported(DatabaseEngine::Postgres, DbObjectKind::MaterializedView));
        assert!(is_object_supported(DatabaseEngine::Postgres, DbObjectKind::Sequence));
        assert!(!is_object_supported(DatabaseEngine::Mysql, DbObjectKind::Sequence));
        assert!(!is_object_supported(DatabaseEngine::Sqlite, DbObjectKind::Function));
        assert!(is_object_supported(DatabaseEngine::Sqlite, DbObjectKind::Trigger));
        assert!(is_object_supported(DatabaseEngine::Clickhouse, DbObjectKind::MaterializedView));
    }
}
