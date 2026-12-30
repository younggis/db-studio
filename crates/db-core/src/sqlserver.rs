//! SQL Server async adapter powered by pure-Rust `tiberius` (TDS protocol, zero ODBC).

use std::time::Instant;

use serde_json::{Map, Number, Value};
use storage_core::ConnectionProfile;
use tiberius::{AuthMethod, Client, Config, EncryptionLevel, Row};
use tokio::net::TcpStream;
use tokio_util::compat::{Compat, TokioAsyncWriteCompatExt};

use crate::{ColumnInfo, DbError, QueryPreviewMeta, QueryResult, Result, TableInfo, PREVIEW_MAX_BYTES};

pub(crate) async fn connect_sqlserver(profile: &ConnectionProfile) -> Result<Client<Compat<TcpStream>>> {
    let host = profile.host.as_deref().unwrap_or("127.0.0.1");
    let port = profile.port.unwrap_or(1433);
    let user = profile.user.as_deref().unwrap_or("sa");
    let pass = profile.password.as_deref().unwrap_or("");
    let db = profile.database.as_deref().unwrap_or("master");

    let mut cfg = Config::new();
    cfg.host(host);
    cfg.port(port);
    cfg.database(db);
    cfg.authentication(AuthMethod::sql_server(user, pass));
    let encrypt = profile.encrypt.unwrap_or(false);
    let trust_cert = profile.trust_server_certificate.unwrap_or(true);
    if encrypt {
        cfg.encryption(EncryptionLevel::Required);
        if trust_cert {
            cfg.trust_cert();
        }
    } else {
        cfg.encryption(EncryptionLevel::NotSupported);
        if trust_cert {
            cfg.trust_cert();
        }
    }

    let tcp = TcpStream::connect(cfg.get_addr())
        .await
        .map_err(|e| DbError::Connection(format!("SQL Server TCP connect failed: {e}")))?;
    tcp.set_nodelay(true).ok();

    Client::connect(cfg, tcp.compat_write())
        .await
        .map_err(|e| DbError::Connection(format!("SQL Server TDS login failed: {e}")))
}

fn mssql_cell_to_json(row: &Row, idx: usize) -> Value {
    if let Ok(Some(v)) = row.try_get::<&str, _>(idx) {
        return Value::String(v.to_string());
    }
    if let Ok(Some(v)) = row.try_get::<i64, _>(idx) {
        return Value::from(v);
    }
    if let Ok(Some(v)) = row.try_get::<i32, _>(idx) {
        return Value::from(v);
    }
    if let Ok(Some(v)) = row.try_get::<i16, _>(idx) {
        return Value::from(v);
    }
    if let Ok(Some(v)) = row.try_get::<u8, _>(idx) {
        return Value::from(v);
    }
    if let Ok(Some(v)) = row.try_get::<f64, _>(idx) {
        return Number::from_f64(v).map(Value::Number).unwrap_or(Value::Null);
    }
    if let Ok(Some(v)) = row.try_get::<f32, _>(idx) {
        return Number::from_f64(v as f64).map(Value::Number).unwrap_or(Value::Null);
    }
    if let Ok(Some(v)) = row.try_get::<bool, _>(idx) {
        return Value::Bool(v);
    }
    if let Ok(Some(v)) = row.try_get::<tiberius::numeric::Numeric, _>(idx) {
        return Value::String(v.to_string());
    }
    if let Ok(Some(v)) = row.try_get::<chrono::NaiveDateTime, _>(idx) {
        return Value::String(v.format("%Y-%m-%d %H:%M:%S%.f").to_string());
    }
    if let Ok(Some(v)) = row.try_get::<chrono::NaiveDate, _>(idx) {
        return Value::String(v.format("%Y-%m-%d").to_string());
    }
    if let Ok(Some(v)) = row.try_get::<chrono::NaiveTime, _>(idx) {
        return Value::String(v.format("%H:%M:%S%.f").to_string());
    }
    if let Ok(Some(v)) = row.try_get::<chrono::DateTime<chrono::FixedOffset>, _>(idx) {
        return Value::String(v.format("%Y-%m-%d %H:%M:%S%.f %:z").to_string());
    }
    if let Ok(Some(v)) = row.try_get::<chrono::DateTime<chrono::Utc>, _>(idx) {
        return Value::String(v.format("%Y-%m-%d %H:%M:%S%.f +00:00").to_string());
    }
    if let Ok(Some(v)) = row.try_get::<tiberius::Uuid, _>(idx) {
        return Value::String(v.to_string());
    }
    if let Ok(Some(bytes)) = row.try_get::<&[u8], _>(idx) {
        if bytes.len() <= 16 * 1024 * 1024 {
            let mut h = String::with_capacity(2 + bytes.len() * 2);
            h.push_str("0x");
            for b in bytes {
                use std::fmt::Write;
                let _ = write!(&mut h, "{b:02x}");
            }
            return Value::String(h);
        }
        return Value::String(format!("<BLOB {} bytes>", bytes.len()));
    }
    Value::Null
}

pub async fn sqlserver_version(profile: &ConnectionProfile) -> Result<String> {
    let mut client = connect_sqlserver(profile).await?;
    let stream = client
        .simple_query("SELECT @@VERSION")
        .await
        .map_err(|e| DbError::Query(e.to_string()))?;
    let row = stream
        .into_row()
        .await
        .map_err(|e| DbError::Query(e.to_string()))?;
    let ver = row
        .and_then(|r| r.try_get::<&str, _>(0).ok().flatten().map(|s| s.to_string()))
        .unwrap_or_else(|| "SQL Server".into());
    Ok(ver.lines().next().unwrap_or(&ver).to_string())
}

pub async fn list_schemas(profile: &ConnectionProfile) -> Result<Vec<String>> {
    let mut client = connect_sqlserver(profile).await?;
    let stream = client
        .simple_query("SELECT name FROM sys.schemas ORDER BY name")
        .await
        .map_err(|e| DbError::Query(e.to_string()))?;
    let rows = stream
        .into_first_result()
        .await
        .map_err(|e| DbError::Query(e.to_string()))?;
    Ok(rows
        .into_iter()
        .filter_map(|r| r.try_get::<&str, _>(0).ok().flatten().map(|s| s.to_string()))
        .collect())
}

pub async fn list_tables(
    profile: &ConnectionProfile,
    schema: &str,
    limit: usize,
) -> Result<Vec<TableInfo>> {
    let mut client = connect_sqlserver(profile).await?;
    let sql = format!(
        "SELECT TOP ({limit}) TABLE_NAME, TABLE_TYPE FROM INFORMATION_SCHEMA.TABLES \
         WHERE TABLE_SCHEMA = @P1 ORDER BY TABLE_TYPE, TABLE_NAME"
    );
    let stream = client
        .query(sql, &[&schema])
        .await
        .map_err(|e| DbError::Query(e.to_string()))?;
    let rows = stream
        .into_first_result()
        .await
        .map_err(|e| DbError::Query(e.to_string()))?;
    Ok(rows
        .into_iter()
        .map(|r| {
            let name = r.try_get::<&str, _>(0).ok().flatten().unwrap_or("").to_string();
            let ttype = r.try_get::<&str, _>(1).ok().flatten().unwrap_or("");
            TableInfo {
                schema: schema.to_string(),
                name,
                table_type: if ttype.contains("VIEW") { "view".into() } else { "table".into() },
                estimated_rows: None,
                geometry_columns: Vec::new(),
                distribution: None,
                time_series_kind: None,
                stable_name: None,
            }
        })
        .collect())
}

pub async fn list_columns(
    profile: &ConnectionProfile,
    schema: &str,
    table: &str,
) -> Result<Vec<ColumnInfo>> {
    let mut client = connect_sqlserver(profile).await?;
    let pk_stream = client
        .query(
            "SELECT c.name \
             FROM sys.indexes i \
             INNER JOIN sys.index_columns ic ON i.object_id = ic.object_id AND i.index_id = ic.index_id \
             INNER JOIN sys.columns c ON ic.object_id = c.object_id AND ic.column_id = c.column_id \
             INNER JOIN sys.tables t ON i.object_id = t.object_id \
             INNER JOIN sys.schemas s ON t.schema_id = s.schema_id \
             WHERE i.is_primary_key = 1 AND s.name = @P1 AND t.name = @P2",
            &[&schema, &table],
        )
        .await
        .map_err(|e| DbError::Query(e.to_string()))?;
    let pk_rows = pk_stream
        .into_first_result()
        .await
        .map_err(|e| DbError::Query(e.to_string()))?;
    let pk_cols: std::collections::HashSet<String> = pk_rows
        .into_iter()
        .filter_map(|r| r.try_get::<&str, _>(0).ok().flatten().map(|s| s.to_string()))
        .collect();

    let stream = client
        .query(
            "SELECT COLUMN_NAME, DATA_TYPE, IS_NULLABLE, COLUMN_DEFAULT \
             FROM INFORMATION_SCHEMA.COLUMNS \
             WHERE TABLE_SCHEMA = @P1 AND TABLE_NAME = @P2 ORDER BY ORDINAL_POSITION",
            &[&schema, &table],
        )
        .await
        .map_err(|e| DbError::Query(e.to_string()))?;
    let rows = stream
        .into_first_result()
        .await
        .map_err(|e| DbError::Query(e.to_string()))?;
    Ok(rows
        .into_iter()
        .map(|r| {
            let name = r.try_get::<&str, _>(0).ok().flatten().unwrap_or("").to_string();
            let primary_key = pk_cols.contains(&name);
            ColumnInfo {
                name,
                data_type: r.try_get::<&str, _>(1).ok().flatten().unwrap_or("").to_string(),
                nullable: r.try_get::<&str, _>(2).ok().flatten().unwrap_or("YES") == "YES",
                primary_key,
                default_value: r.try_get::<&str, _>(3).ok().flatten().map(|s| s.to_string()),
            }
        })
        .collect())
}

pub async fn execute_query(
    profile: &ConnectionProfile,
    sql: &str,
    max_rows: usize,
) -> Result<QueryResult> {
    execute_query_inner(profile, sql, max_rows, PREVIEW_MAX_BYTES).await
}

pub async fn execute_query_full(
    profile: &ConnectionProfile,
    sql: &str,
) -> Result<QueryResult> {
    execute_query_inner(profile, sql, usize::MAX / 4, usize::MAX / 4).await
}

async fn execute_query_inner(
    profile: &ConnectionProfile,
    sql: &str,
    max_rows: usize,
    max_bytes: usize,
) -> Result<QueryResult> {
    let started = Instant::now();
    let trimmed = sql.trim();
    if trimmed.is_empty() {
        return Err(DbError::Query("SQL statement is empty".into()));
    }
    let mut client = connect_sqlserver(profile).await?;
    let stream = client
        .simple_query(trimmed)
        .await
        .map_err(|e| DbError::Query(e.to_string()))?;
    let rows = stream
        .into_first_result()
        .await
        .map_err(|e| DbError::Query(e.to_string()))?;

    let columns: Vec<String> = crate::unique_columns(
        rows.first()
            .map(|r| r.columns().iter().map(|c| c.name().to_string()).collect())
            .unwrap_or_default(),
    );

    let mut out_rows = Vec::with_capacity(rows.len().min(max_rows));
    let mut total_bytes = 0usize;
    let mut omitted_rows = 0usize;
    for row in &rows {
        if out_rows.len() >= max_rows || total_bytes >= max_bytes {
            omitted_rows += 1;
            continue;
        }
        let mut obj = Map::with_capacity(columns.len());
        for (i, col) in columns.iter().enumerate() {
            let val = mssql_cell_to_json(row, i);
            total_bytes += val.to_string().len() + col.len() + 3;
            obj.insert(col.clone(), val);
        }
        out_rows.push(obj);
    }

    Ok(QueryResult {
        vector_columns: Vec::new(),
        columns,
        row_count: out_rows.len() + omitted_rows,
        rows: out_rows,
        duration_ms: started.elapsed().as_millis() as u64,
        command: trimmed
            .split_whitespace()
            .next()
            .unwrap_or("QUERY")
            .to_ascii_uppercase(),
        preview: if omitted_rows > 0 {
            Some(QueryPreviewMeta {
                has_more: true,
                omitted_rows,
                omitted_cells: 0,
            total_bytes,
            })
        } else {
            None
        },
        graph: None,
    })
}

#[cfg(test)]
mod spatial_live_tests {
    use super::*;
    use storage_core::DatabaseEngine;

    fn make_profile(engine: DatabaseEngine, port: u16, db: &str, user: &str, pass: &str) -> ConnectionProfile {
        let mut p = ConnectionProfile::new_sqlite("live-test", "");
        p.engine = engine;
        p.path = None;
        p.host = Some("127.0.0.1".into());
        p.port = Some(port);
        p.database = Some(db.into());
        p.user = Some(user.into());
        p.password = Some(pass.into());
        p.trust_server_certificate = Some(true);
        p
    }

    #[tokio::test]
    #[ignore]
    async fn live_spatial_select_matrix() {
        // 1. SQL Server 2022 CLR geometry + geography + NULL geometry
        if let Ok(pass) = std::env::var("TEST_MSSQL_PASS") {
            let p = make_profile(DatabaseEngine::Sqlserver, 21433, "master", "sa", &pass);
            let res = execute_query(
                &p,
                "SELECT \
                   geometry::STGeomFromText('POLYGON ((105 30, 105.1 30, 105.1 30.1, 105 30.1, 105 30))', 4326) AS Shape, \
                   geography::STGeomFromText('POINT (105.05 30.05)', 4326) AS Geog, \
                   CAST(NULL AS geometry) AS NullShape, \
                   N'内江核心区' AS Name",
                10,
            )
            .await
            .expect("SQL Server spatial SELECT failed");
            assert_eq!(res.rows.len(), 1);
            let shape = res.rows[0]["Shape"].as_str().expect("Shape should be hex string");
            assert!(shape.starts_with("0xe6100000"), "unexpected Shape hex: {shape}");
            let geog = res.rows[0]["Geog"].as_str().expect("Geog should be hex string");
            assert!(geog.starts_with("0xe6100000"), "unexpected Geog hex: {geog}");
            assert!(res.rows[0]["NullShape"].is_null());
            assert_eq!(res.rows[0]["Name"].as_str(), Some("内江核心区"));
            println!("[PASS] SQL Server 2022 geometry/geography: Shape={}... Geog={}", &shape[..24], geog);
        }

        // 2. PostGIS 16 geometry + geography + NULL + bytea
        if let Ok(pass) = std::env::var("TEST_PG_PASS") {
            let p = make_profile(DatabaseEngine::Postgres, 25432, "dbstudio_test", "dbstudio", &pass);
            let res = crate::postgres::execute_query(
                &p,
                "SELECT ST_SetSRID(ST_GeomFromText('POLYGON((105 30, 105.1 30, 105.1 30.1, 105 30.1, 105 30))'), 4326) AS geom, \
                        ST_SetSRID(ST_MakePoint(105.05, 30.05), 4326)::geography AS geog, \
                        NULL::geometry AS null_geom, \
                        E'\\\\xDEADBEEF'::bytea AS raw_bin",
                10,
            )
            .await
            .expect("PostGIS spatial SELECT failed");
            assert_eq!(res.rows.len(), 1);
            let g = res.rows[0]["geom"].as_str().unwrap_or("");
            let geog = res.rows[0]["geog"].as_str().unwrap_or("");
            assert!(!g.is_empty(), "PostGIS geom empty");
            assert!(!geog.is_empty(), "PostGIS geog empty");
            assert!(res.rows[0]["null_geom"].is_null());
            println!("[PASS] PostGIS 16 geometry/geography/bytea: geom={}... geog={}... raw_bin={}", &g[..24.min(g.len())], &geog[..24.min(geog.len())], res.rows[0]["raw_bin"]);
        }

        // 3. MySQL 8.4 GEOMETRY
        if let Ok(pass) = std::env::var("TEST_MYSQL_PASS") {
            let p = make_profile(DatabaseEngine::Mysql, 23306, "dbstudio_test", "dbstudio", &pass);
            let res = crate::mysql::execute_query(
                &p,
                "SELECT ST_GeomFromText('POLYGON((30 105, 30 105.1, 30.1 105.1, 30.1 105, 30 105))', 4326) AS shape, NULL AS null_shape",
                10,
            )
            .await
            .expect("MySQL spatial SELECT failed");
            assert_eq!(res.rows.len(), 1);
            let sh = res.rows[0]["shape"].as_str().unwrap_or("");
            assert!(sh.starts_with("0x"), "MySQL shape should be 0x hex, got {sh}");
            println!("[PASS] MySQL 8.4 GEOMETRY: shape={}...", &sh[..28.min(sh.len())]);
        }

        // 4. MariaDB 11.4 GEOMETRY
        if let Ok(pass) = std::env::var("TEST_MARIADB_PASS") {
            let p = make_profile(DatabaseEngine::Mariadb, 23307, "dbstudio_test", "dbstudio", &pass);
            let res = crate::mysql::execute_query(
                &p,
                "SELECT ST_GeomFromText('POLYGON((105 30, 105.1 30, 105.1 30.1, 105 30.1, 105 30))') AS shape",
                10,
            )
            .await
            .expect("MariaDB spatial SELECT failed");
            assert_eq!(res.rows.len(), 1);
            let sh = res.rows[0]["shape"].as_str().unwrap_or("");
            assert!(sh.starts_with("0x"), "MariaDB shape should be 0x hex, got {sh}");
            println!("[PASS] MariaDB 11.4 GEOMETRY: shape={}...", &sh[..28.min(sh.len())]);
        }

        // 5. Oracle 26ai SDO_GEOMETRY (raw object + WKT)
        if let Ok(pass) = std::env::var("TEST_ORACLE_PASS") {
            let mut p = make_profile(DatabaseEngine::Oracle, 21521, "FREEPDB1", "SYSTEM", &pass);
            p.service_name = Some("FREEPDB1".into());
            match crate::oracle::execute_query(&p, "SELECT 1 AS ok_val, '中文' AS zh FROM DUAL", 10).await {
                Ok(r) => println!("[PASS] Oracle 26ai basic SELECT: {:?}", r.rows[0]),
                Err(e) => println!("[FINDING] Oracle 26ai basic SELECT error: {e}"),
            }
            let res = crate::oracle::execute_query(
                &p,
                "SELECT 1 AS id, SDO_GEOMETRY(2001, 4326, SDO_POINT_TYPE(105.05, 30.05, NULL), NULL, NULL) AS shape FROM DUAL \
                 UNION ALL \
                 SELECT 2 AS id, SDO_GEOMETRY(2003, 4326, NULL, SDO_ELEM_INFO_ARRAY(1, 1003, 1), SDO_ORDINATE_ARRAY(105, 30, 105.1, 30, 105.1, 30.1, 105, 30.1, 105, 30)) AS shape FROM DUAL \
                 UNION ALL \
                 SELECT 3 AS id, CAST(NULL AS MDSYS.SDO_GEOMETRY) AS shape FROM DUAL \
                 UNION ALL \
                 SELECT 4 AS id, SDO_GEOMETRY(1, 4326, SDO_POINT_TYPE(104.06, 30.67, NULL), NULL, NULL) AS shape FROM DUAL \
                 UNION ALL \
                 SELECT 5 AS id, SDO_GEOMETRY(2003, 4326, NULL, SDO_ELEM_INFO_ARRAY(1, 1003, 3), SDO_ORDINATE_ARRAY(105, 30, 106, 31)) AS shape FROM DUAL \
                 UNION ALL \
                 SELECT 6 AS id, SDO_GEOMETRY(3001, 4326, SDO_POINT_TYPE(105.5, 30.5, 500), NULL, NULL) AS shape FROM DUAL",
                10,
            )
            .await
            .expect("Oracle 26ai SDO_GEOMETRY SELECT failed");
            assert_eq!(res.rows.len(), 6);
            assert_eq!(res.rows[0]["SHAPE"].as_str(), Some("POINT (105.05 30.05)"));
            assert_eq!(
                res.rows[1]["SHAPE"].as_str(),
                Some("POLYGON ((105 30, 105.1 30, 105.1 30.1, 105 30.1, 105 30))")
            );
            assert!(res.rows[2]["SHAPE"].is_null());
            assert_eq!(res.rows[3]["SHAPE"].as_str(), Some("POINT (104.06 30.67)"));
            assert_eq!(
                res.rows[4]["SHAPE"].as_str(),
                Some("POLYGON ((105 30, 106 30, 106 31, 105 31, 105 30))")
            );
            assert_eq!(res.rows[5]["SHAPE"].as_str(), Some("POINT (105.5 30.5)"));
            for r in &res.rows {
                println!("[PASS] Oracle 26ai SDO_GEOMETRY row id={}: shape={}", r["ID"], r["SHAPE"]);
            }

            // Oracle 11g/12c/19c/23ai/26ai mixed types: DATE, TIMESTAMP, BINARY_FLOAT/DOUBLE, RAW, CLOB, BLOB, >252B chunked VARCHAR2
            let mixed = crate::oracle::execute_query(
                &p,
                "SELECT SYSDATE AS dt, SYSTIMESTAMP AS ts, \
                        CAST(1.5 AS BINARY_FLOAT) AS bf, CAST(2.25 AS BINARY_DOUBLE) AS bd, \
                        HEXTORAW('DEADBEEF') AS raw_col, \
                        TO_CLOB('你好OracleCLOB中文测试') AS clob_col, \
                        TO_BLOB(HEXTORAW('01010000003333333333435A40CDCCCCCCCC0C3E40')) AS blob_col, \
                        RPAD('A', 600, 'B') AS long_vc \
                 FROM DUAL",
                10,
            )
            .await
            .expect("Oracle mixed types SELECT failed");
            assert_eq!(mixed.rows.len(), 1);
            let m = &mixed.rows[0];
            assert_eq!(m["RAW_COL"].as_str(), Some("0xdeadbeef"));
            assert_eq!(m["CLOB_COL"].as_str(), Some("你好OracleCLOB中文测试"));
            assert_eq!(
                m["BLOB_COL"].as_str(),
                Some("0x01010000003333333333435a40cdcccccccc0c3e40")
            );
            assert_eq!(m["LONG_VC"].as_str().map(|s| s.len()), Some(600));
            println!(
                "[PASS] Oracle mixed types: dt={}, ts={}, bf={}, bd={}, raw={}, clob={}, blob={}, vc_len={}",
                m["DT"], m["TS"], m["BF"], m["BD"], m["RAW_COL"], m["CLOB_COL"], m["BLOB_COL"],
                m["LONG_VC"].as_str().map(|s| s.len()).unwrap_or(0)
            );

            // Oracle 11g-compatible list_tables (ROWNUM) + LONG column (ALL_TAB_COLUMNS.DATA_DEFAULT)
            let tables = crate::oracle::list_tables(&p, "SYSTEM", 5)
                .await
                .expect("Oracle 11g-compat list_tables failed");
            println!("[PASS] Oracle 11g-compat list_tables: {} tables", tables.len());
            let long_res = crate::oracle::execute_query(
                &p,
                "SELECT view_name, text FROM all_views WHERE ROWNUM <= 2",
                5,
            )
            .await
            .expect("Oracle LONG column (ALL_VIEWS.TEXT) SELECT failed");
            assert!(!long_res.rows.is_empty(), "ALL_VIEWS should have rows");
            println!(
                "[PASS] Oracle LONG column (ALL_VIEWS.TEXT): {} rows, first_view={}",
                long_res.rows.len(),
                long_res.rows[0]["VIEW_NAME"]
            );
            let rid_res = crate::oracle::execute_query(
                &p,
                "SELECT ROWID AS rid, dummy FROM DUAL",
                5,
            )
            .await
            .expect("Oracle ROWID SELECT failed");
            assert_eq!(rid_res.rows.len(), 1);
            println!("[PASS] Oracle ROWID: {:?}", rid_res.rows[0]);
        }

        // 6. Dameng DM8 (local dmdpi.dll)
        if let Ok(pass) = std::env::var("TEST_DM8_PASS") {
            let mut p = make_profile(DatabaseEngine::Dm8, 5236, "DAMENG", "SYSDBA", &pass);
            p.service_name = Some("DMSERVER".into());
            match crate::dm8::execute_query(&p, "SELECT 1 AS ok_val, '中文' AS zh FROM DUAL", 10).await {
                Ok(res) => println!("[PASS] Dameng DM8 basic SELECT: {:?}", res.rows[0]),
                Err(e) => println!("[FINDING] Dameng DM8 error: {e}"),
            }
        }

        // 7. SQLite in-memory BLOB WKB
        {
            let res = crate::sqlite::execute_query(
                ":memory:",
                "SELECT X'01010000003333333333435A40CDCCCCCCCC0C3E40' AS geom, 'ok' AS name",
                10,
            )
            .expect("SQLite BLOB SELECT failed");
            println!("[PASS] SQLite BLOB/WKB: geom={}", res.rows[0]["geom"]);
        }

        // 8. ClickHouse 24.8 Geo Point/Polygon
        if let Ok(pass) = std::env::var("TEST_CH_PASS") {
            let p = make_profile(DatabaseEngine::Clickhouse, 28123, "default", "default", &pass);
            match crate::clickhouse::execute_query(
                &p,
                "SELECT (105.05, 30.05)::Point AS pt, [[(105,30),(105.1,30),(105.1,30.1),(105,30)]]::Polygon AS poly",
                10,
            )
            .await
            {
                Ok(res) => println!("[PASS] ClickHouse 24.8 Point/Polygon: {:?}", res.rows[0]),
                Err(e) => println!("[FINDING] ClickHouse Point/Polygon error: {e}"),
            }
        }

        // 9. Trino
        {
            let p = make_profile(DatabaseEngine::Trino, 28080, "tiny", "trino", "");
            match crate::trino::execute_query(&p, "SELECT 1 AS id, 'ok' AS status", 10).await {
                Ok(res) => println!("[PASS] Trino SELECT: {:?}", res.rows[0]),
                Err(e) => println!("[FINDING] Trino error: {e}"),
            }
        }

        // 10. Elasticsearch
        {
            let p = make_profile(DatabaseEngine::Elasticsearch, 29200, "", "", "");
            match crate::elasticsearch::list_tables(&p, 10).await {
                Ok(tables) => println!("[PASS] Elasticsearch list_tables: {} indices", tables.len()),
                Err(e) => println!("[FINDING] Elasticsearch error: {e}"),
            }
        }

        // 11. Neo4j spatial Point
        if let Ok(pass) = std::env::var("TEST_NEO4J_PASS") {
            let p = make_profile(DatabaseEngine::Neo4j, 27687, "neo4j", "neo4j", &pass);
            match crate::execute_query(&p, "RETURN point({longitude: 105.05, latitude: 30.05}) AS pt", 10).await {
                Ok(res) => println!("[PASS] Neo4j spatial point(): {:?}", res.rows[0]),
                Err(e) => println!("[FINDING] Neo4j spatial point() error: {e}"),
            }
        }

        // 12. TDengine
        {
            let p = make_profile(DatabaseEngine::Tdengine, 26041, "", "root", "taosdata");
            match crate::tdengine::execute_query(&p, "SELECT SERVER_VERSION()", 10).await {
                Ok(res) => println!("[PASS] TDengine: {:?}", res.rows[0]),
                Err(e) => println!("[FINDING] TDengine error: {e}"),
            }
        }

        // 13. Redis
        if let Ok(pass) = std::env::var("TEST_REDIS_PASS") {
            let p = make_profile(DatabaseEngine::Redis, 26379, "0", "", &pass);
            match crate::execute_query(&p, "PING", 10).await {
                Ok(res) => println!("[PASS] Redis PING: {:?}", res.rows),
                Err(e) => println!("[FINDING] Redis error: {e}"),
            }
        }

        // 14. MongoDB
        if let Ok(pass) = std::env::var("TEST_MONGO_PASS") {
            let mut p = make_profile(DatabaseEngine::Mongodb, 27018, "dbstudio_test", "dbstudio", &pass);
            p.uri = Some(format!("mongodb://dbstudio:{pass}@127.0.0.1:27018/dbstudio_test?authSource=admin"));
            match crate::mongodb::list_collections(&p, "dbstudio_test", 10).await {
                Ok(cols) => println!("[PASS] MongoDB list_collections: {} collections", cols.len()),
                Err(e) => println!("[FINDING] MongoDB error: {e}"),
            }
        }

        // 15. Qdrant & Milvus
        {
            let pq = make_profile(DatabaseEngine::Qdrant, 26333, "", "", "");
            match crate::collections::list_tables(&pq, 10).await {
                Ok(t) => println!("[PASS] Qdrant list_tables: {} collections", t.len()),
                Err(e) => println!("[FINDING] Qdrant error: {e}"),
            }
            let pm = make_profile(DatabaseEngine::Milvus, 19530, "default", "", "");
            match crate::collections::list_tables(&pm, 10).await {
                Ok(t) => println!("[PASS] Milvus list_tables: {} collections", t.len()),
                Err(e) => println!("[FINDING] Milvus error: {e}"),
            }
        }
    }
}
