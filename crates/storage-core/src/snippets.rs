//! SQL & Query DSL snippet library (P0-4) with built-in spatial/OLAP templates.

use serde::{Deserialize, Serialize};

use crate::DatabaseEngine;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SqlSnippet {
    pub id: String,
    pub title: String,
    pub trigger: String,
    pub engine_tags: Vec<String>,
    pub body: String,
    #[serde(default)]
    pub builtin: bool,
}

impl SqlSnippet {
    /// Returns true if this snippet applies to the given database engine.
    pub fn matches_engine(&self, engine: DatabaseEngine) -> bool {
        if self.engine_tags.is_empty() || self.engine_tags.iter().any(|t| t == "all") {
            return true;
        }
        let key = format!("{engine:?}").to_ascii_lowercase();
        self.engine_tags.iter().any(|t| t.eq_ignore_ascii_case(&key))
    }
}

/// Built-in high-value snippets across OLTP, PostGIS/KGIS, ClickHouse, ES, and MongoDB.
pub fn builtin_snippets() -> Vec<SqlSnippet> {
    vec![
        SqlSnippet {
            id: "builtin-pg-table-size".into(),
            title: "PostgreSQL 表大小排行".into(),
            trigger: "pgsize".into(),
            engine_tags: vec!["postgres".into(), "kingbase".into(), "opengauss".into()],
            body: "SELECT schemaname, tablename, pg_size_pretty(pg_total_relation_size(format('%I.%I', schemaname, tablename))) AS total_size\nFROM pg_tables\nWHERE schemaname NOT IN ('pg_catalog', 'information_schema')\nORDER BY pg_total_relation_size(format('%I.%I', schemaname, tablename)) DESC\nLIMIT 20;".into(),
            builtin: true,
        },
        SqlSnippet {
            id: "builtin-postgis-buffer".into(),
            title: "PostGIS 空间缓冲区查询".into(),
            trigger: "pgbuf".into(),
            engine_tags: vec!["postgres".into(), "kingbase".into(), "opengauss".into()],
            body: "SELECT id, ST_AsGeoJSON(ST_Buffer(geom::geography, ${1:500})::geometry) AS buf_geojson\nFROM ${2:public.table_name}\nLIMIT 100;".into(),
            builtin: true,
        },
        SqlSnippet {
            id: "builtin-ch-parts".into(),
            title: "ClickHouse 分区体积统计".into(),
            trigger: "chparts".into(),
            engine_tags: vec!["clickhouse".into()],
            body: "SELECT database, table, partition, sum(rows) AS rows, formatReadableSize(sum(bytes_on_disk)) AS disk_size\nFROM system.parts\nWHERE active = 1\nGROUP BY database, table, partition\nORDER BY sum(bytes_on_disk) DESC\nLIMIT 30;".into(),
            builtin: true,
        },
        SqlSnippet {
            id: "builtin-es-geo-bbox".into(),
            title: "Elasticsearch geo_bounding_box 检索".into(),
            trigger: "esbbox".into(),
            engine_tags: vec!["elasticsearch".into()],
            body: "{\n  \"index\": \"${1:your_index}\",\n  \"size\": 100,\n  \"query\": {\n    \"geo_bounding_box\": {\n      \"location\": {\n        \"top_left\": { \"lat\": 40.2, \"lon\": 116.0 },\n        \"bottom_right\": { \"lat\": 39.7, \"lon\": 116.8 }\n      }\n    }\n  }\n}".into(),
            builtin: true,
        },
        SqlSnippet {
            id: "builtin-mysql-process".into(),
            title: "MySQL 活跃慢查询列表".into(),
            trigger: "myproc".into(),
            engine_tags: vec!["mysql".into(), "mariadb".into(), "doris".into(), "starrocks".into(), "tidb".into()],
            body: "SELECT ID, USER, HOST, DB, COMMAND, TIME, STATE, INFO\nFROM information_schema.PROCESSLIST\nWHERE COMMAND <> 'Sleep'\nORDER BY TIME DESC\nLIMIT 50;".into(),
            builtin: true,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_builtin_snippets_by_engine() {
        let all = builtin_snippets();
        assert!(all.len() >= 5);
        assert!(all.iter().any(|s| s.matches_engine(DatabaseEngine::Postgres) && s.trigger == "pgbuf"));
        assert!(all.iter().any(|s| s.matches_engine(DatabaseEngine::Clickhouse) && s.trigger == "chparts"));
        assert!(all.iter().any(|s| s.matches_engine(DatabaseEngine::Elasticsearch) && s.trigger == "esbbox"));
        assert!(!all.iter().any(|s| s.matches_engine(DatabaseEngine::Sqlite) && s.trigger == "chparts"));
    }
}
