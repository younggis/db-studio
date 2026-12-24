//! User / Role & GRANT / REVOKE matrix DDL builder (P1-4).

use serde::{Deserialize, Serialize};
use storage_core::{DatabaseEngine, RbacSupportLevel};

use crate::query_builder::quote_ident;
use crate::{DbError, Result};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrincipalSummary {
    pub name: String,
    pub is_role: bool,
    pub can_login: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivilegeDiff {
    pub principal: String,
    pub schema: String,
    pub table: String,
    pub grants: Vec<String>,
    pub revokes: Vec<String>,
}

/// Generates reviewable `GRANT` / `REVOKE` SQL preview statements for a `PrivilegeDiff`.
/// Refuses non-RBAC or read-only RBAC engines.
pub fn build_grant_revoke_sql(engine: DatabaseEngine, diff: &PrivilegeDiff) -> Result<String> {
    if engine.commercial_capabilities().rbac_level != RbacSupportLevel::FullSqlRbac {
        return Err(DbError::Unsupported(format!(
            "{} 仅支持只读权限审阅或无内置 SQL RBAC",
            engine.display_name()
        )));
    }
    let target = if diff.schema.trim().is_empty() {
        quote_ident(engine, &diff.table)
    } else {
        format!("{}.{}", quote_ident(engine, &diff.schema), quote_ident(engine, &diff.table))
    };
    let principal = match engine {
        DatabaseEngine::Mysql | DatabaseEngine::Mariadb | DatabaseEngine::Tidb | DatabaseEngine::Oceanbase => {
            if diff.principal.contains('@') {
                diff.principal.clone()
            } else {
                format!("'{}'@'%'", diff.principal.replace('\'', "''"))
            }
        }
        _ => quote_ident(engine, &diff.principal),
    };

    let mut lines = Vec::new();
    if !diff.grants.is_empty() {
        let privs = diff.grants.join(", ");
        lines.push(format!("GRANT {privs} ON {target} TO {principal};"));
    }
    if !diff.revokes.is_empty() {
        let privs = diff.revokes.join(", ");
        lines.push(format!("REVOKE {privs} ON {target} FROM {principal};"));
    }
    Ok(lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_pg_and_mysql_grant_revoke_preview() {
        let diff = PrivilegeDiff {
            principal: "analyst".into(),
            schema: "public".into(),
            table: "roads".into(),
            grants: vec!["SELECT".into()],
            revokes: vec!["DELETE".into()],
        };
        let pg = build_grant_revoke_sql(DatabaseEngine::Postgres, &diff).unwrap();
        assert_eq!(
            pg,
            "GRANT SELECT ON \"public\".\"roads\" TO \"analyst\";\nREVOKE DELETE ON \"public\".\"roads\" FROM \"analyst\";"
        );
        let my = build_grant_revoke_sql(DatabaseEngine::Mysql, &diff).unwrap();
        assert!(my.contains("`public`.`roads`"));
        assert!(my.contains("'analyst'@'%'"));

        assert!(build_grant_revoke_sql(DatabaseEngine::Sqlite, &diff).is_err());
        assert!(build_grant_revoke_sql(DatabaseEngine::Clickhouse, &diff).is_err());
    }
}
