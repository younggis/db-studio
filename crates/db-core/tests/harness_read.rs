use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use db_core::harness_read::{
    sqlite_describe_table, sqlite_preview_query, sqlite_stream_query, validate_identifier,
    HarnessFilterClause, HarnessOrderClause, HarnessStructuredQuery,
};
use rusqlite::Connection;
use serde_json::json;
use uuid::Uuid;

fn create_test_db(tag: &str) -> (PathBuf, PathBuf) {
    let dir = std::env::temp_dir().join(format!("db-core-harness-{tag}-{}", Uuid::new_v4().simple()));
    fs::create_dir_all(&dir).unwrap();
    let db_path = dir.join("test.sqlite");
    let conn = Connection::open(&db_path).unwrap();
    conn.execute_batch(
        r#"
        CREATE TABLE stations (
            id INTEGER PRIMARY KEY,
            code TEXT NOT NULL,
            city TEXT,
            elevation REAL NOT NULL
        );
        CREATE TABLE secret_tokens (
            id INTEGER PRIMARY KEY,
            token TEXT NOT NULL
        );
        INSERT INTO secret_tokens (id, token) VALUES (1, 'super-secret-token');
        "#,
    )
    .unwrap();
    (dir, db_path)
}

#[test]
fn describe_table_returns_columns_and_primary_key() {
    let (dir, db_path) = create_test_db("describe");
    let allowed = BTreeSet::from(["stations".to_string()]);

    let desc = sqlite_describe_table(&db_path, None, "stations", &allowed).unwrap();
    assert_eq!(desc.table, "stations");
    assert_eq!(desc.columns.len(), 4);
    assert_eq!(desc.columns[0].name, "id");
    assert!(desc.columns[0].is_primary_key);
    assert_eq!(desc.columns[1].name, "code");
    assert!(!desc.columns[1].nullable);
    assert_eq!(desc.columns[2].name, "city");
    assert!(desc.columns[2].nullable);
    assert_eq!(desc.columns[3].name, "elevation");
    assert!(!desc.columns[3].nullable);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn preview_truncation_vs_full_stream_count() {
    let (dir, db_path) = create_test_db("preview-vs-stream");
    {
        let conn = Connection::open(&db_path).unwrap();
        for i in 1..=50 {
            conn.execute(
                "INSERT INTO stations (id, code, city, elevation) VALUES (?1, ?2, ?3, ?4)",
                rusqlite::params![i, format!("ST-{i:03}"), if i % 5 == 0 { None } else { Some("Hangzhou") }, 10.5 + i as f64],
            )
            .unwrap();
        }
    }

    let allowed = BTreeSet::from(["stations".to_string()]);
    let query = HarnessStructuredQuery {
        schema: None,
        table: "stations".into(),
        columns: vec!["id".into(), "code".into(), "elevation".into()],
        filters: vec![],
        order_by: vec![HarnessOrderClause {
            column: "id".into(),
            desc: false,
        }],
        limit: None,
    };

    let cancel = Arc::new(AtomicBool::new(false));
    let preview = sqlite_preview_query(&db_path, &query, &allowed, 10, cancel.clone()).unwrap();
    assert_eq!(preview.columns, vec!["id", "code", "elevation"]);
    assert_eq!(preview.rows.len(), 10);
    assert!(preview.truncated);
    assert_eq!(preview.total_known, Some(50));
    assert!(preview.snapshot_consistent);

    let mut streamed_rows = 0usize;
    let mut batch_count = 0usize;
    let total = sqlite_stream_query(&db_path, &query, &allowed, 7, cancel, |cols, rows| {
        assert_eq!(cols, &["id", "code", "elevation"]);
        streamed_rows += rows.len();
        batch_count += 1;
        Ok(())
    })
    .unwrap();

    assert_eq!(total, 50);
    assert_eq!(streamed_rows, 50);
    assert!(batch_count >= 8);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn parameterized_filters_and_sql_injection_rejected() {
    let (dir, db_path) = create_test_db("filters");
    {
        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch(
            r#"
            INSERT INTO stations (id, code, city, elevation) VALUES
                (1, '001', 'Hangzhou', 100.0),
                (2, '002', NULL, 250.5),
                (3, '003', 'Ningbo', 50.0),
                (4, '004', 'Hangzhou', 300.0);
            "#,
        )
        .unwrap();
    }

    let allowed = BTreeSet::from(["stations".to_string()]);
    let cancel = Arc::new(AtomicBool::new(false));

    // Parameterized filter: city = 'Hangzhou' AND elevation >= 200
    let query = HarnessStructuredQuery {
        schema: None,
        table: "stations".into(),
        columns: vec!["id".into(), "code".into()],
        filters: vec![
            HarnessFilterClause {
                column: "city".into(),
                op: "eq".into(),
                value: Some(json!("Hangzhou")),
            },
            HarnessFilterClause {
                column: "elevation".into(),
                op: "gte".into(),
                value: Some(json!(200.0)),
            },
        ],
        order_by: vec![HarnessOrderClause {
            column: "id".into(),
            desc: true,
        }],
        limit: None,
    };
    let batch = sqlite_preview_query(&db_path, &query, &allowed, 100, cancel.clone()).unwrap();
    assert!(!batch.truncated);
    assert_eq!(batch.total_known, Some(1));
    assert_eq!(batch.rows, vec![vec![json!(4), json!("004")]]);

    // isNull filter
    let null_query = HarnessStructuredQuery {
        schema: None,
        table: "stations".into(),
        columns: vec!["id".into()],
        filters: vec![HarnessFilterClause {
            column: "city".into(),
            op: "isNull".into(),
            value: None,
        }],
        order_by: vec![],
        limit: None,
    };
    let null_batch = sqlite_preview_query(&db_path, &null_query, &allowed, 100, cancel.clone()).unwrap();
    assert_eq!(null_batch.rows, vec![vec![json!(2)]]);

    // SQL injection payload in filter value is bound safely as parameter
    let inj_val_query = HarnessStructuredQuery {
        schema: None,
        table: "stations".into(),
        columns: vec!["id".into()],
        filters: vec![HarnessFilterClause {
            column: "city".into(),
            op: "eq".into(),
            value: Some(json!("Hangzhou' OR '1'='1")),
        }],
        order_by: vec![],
        limit: None,
    };
    let inj_batch = sqlite_preview_query(&db_path, &inj_val_query, &allowed, 100, cancel.clone()).unwrap();
    assert!(inj_batch.rows.is_empty());

    // SQL injection in identifier is rejected
    assert!(validate_identifier("stations; DROP TABLE stations").is_err());
    assert!(validate_identifier("123bad").is_err());
    assert!(validate_identifier("").is_err());
    assert!(validate_identifier("valid_col_1").is_ok());

    let bad_col_query = HarnessStructuredQuery {
        schema: None,
        table: "stations".into(),
        columns: vec!["id; DROP TABLE stations".into()],
        filters: vec![],
        order_by: vec![],
        limit: None,
    };
    assert!(sqlite_preview_query(&db_path, &bad_col_query, &allowed, 10, cancel).is_err());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn unauthorized_table_rejected() {
    let (dir, db_path) = create_test_db("unauth");
    let allowed = BTreeSet::from(["stations".to_string()]);
    let cancel = Arc::new(AtomicBool::new(false));

    let desc_err = sqlite_describe_table(&db_path, None, "secret_tokens", &allowed).unwrap_err();
    assert!(desc_err.to_string().to_lowercase().contains("unauthorized"));

    let query = HarnessStructuredQuery {
        schema: None,
        table: "secret_tokens".into(),
        columns: vec![],
        filters: vec![],
        order_by: vec![],
        limit: None,
    };
    assert!(sqlite_preview_query(&db_path, &query, &allowed, 10, cancel.clone()).is_err());
    assert!(sqlite_stream_query(&db_path, &query, &allowed, 10, cancel, |_, _| Ok(())).is_err());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn read_only_enforcement_does_not_create_missing_db() {
    let dir = std::env::temp_dir().join(format!("db-core-ro-{}", Uuid::new_v4().simple()));
    fs::create_dir_all(&dir).unwrap();
    let nonexistent = dir.join("must_not_be_created.sqlite");
    let allowed = BTreeSet::from(["stations".to_string()]);

    let err = sqlite_describe_table(&nonexistent, None, "stations", &allowed);
    assert!(err.is_err());
    assert!(
        !nonexistent.exists(),
        "SQLITE_OPEN_READ_ONLY must never create a database file"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn cancellation_stops_stream_mid_way() {
    let (dir, db_path) = create_test_db("cancel");
    {
        let conn = Connection::open(&db_path).unwrap();
        let tx = conn.unchecked_transaction().unwrap();
        for i in 1..=500 {
            tx.execute(
                "INSERT INTO stations (id, code, city, elevation) VALUES (?1, ?2, 'Hangzhou', 10.0)",
                rusqlite::params![i, format!("ST-{i:04}")],
            )
            .unwrap();
        }
        tx.commit().unwrap();
    }

    let allowed = BTreeSet::from(["stations".to_string()]);
    let query = HarnessStructuredQuery {
        schema: None,
        table: "stations".into(),
        columns: vec!["id".into()],
        filters: vec![],
        order_by: vec![],
        limit: None,
    };

    let cancel = Arc::new(AtomicBool::new(false));
    let cancel_trigger = cancel.clone();
    let mut batches_seen = 0usize;
    let mut rows_seen = 0usize;

    let res = sqlite_stream_query(&db_path, &query, &allowed, 10, cancel, |_cols, rows| {
        batches_seen += 1;
        rows_seen += rows.len();
        if batches_seen == 3 {
            cancel_trigger.store(true, Ordering::SeqCst);
        }
        Ok(())
    });

    assert!(res.is_err());
    assert!(res.unwrap_err().to_string().to_lowercase().contains("cancel"));
    assert_eq!(batches_seen, 3);
    assert_eq!(rows_seen, 30);

    let _ = fs::remove_dir_all(&dir);
}
