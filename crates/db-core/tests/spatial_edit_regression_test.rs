use std::fs;
use std::path::{Path, PathBuf};

use db_core::spatial_edit::{
    load_spatial_query, load_spatial_table, save_layer_as_new_table,
    validate_readonly_spatial_query, write_back_layer_diff, DeleteFeatureKey,
    SaveSpatialTableRequest, SpatialEditFeature, SpatialEditFieldDef, SpatialFieldType,
    WriteBackLayerDiffRequest,
};
use serde_json::{json, Map};
use storage_core::ConnectionProfile;

fn temp_test_dir(prefix: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "{prefix}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn rejects_writable_cte_and_nested_dml_in_readonly_query() {
    assert!(
        validate_readonly_spatial_query(
            "WITH deleted AS (DELETE FROM edit_points RETURNING *) SELECT * FROM deleted"
        )
        .is_err(),
        "writable CTE with DELETE inside parens must be rejected"
    );
    assert!(
        validate_readonly_spatial_query(
            "WITH upd AS (UPDATE edit_points SET name = 'x' RETURNING *) SELECT * FROM upd"
        )
        .is_err(),
        "writable CTE with UPDATE inside parens must be rejected"
    );
    assert!(
        validate_readonly_spatial_query("SELECT * FROM (DELETE FROM edit_points) t").is_err(),
        "nested DML inside parens must be rejected"
    );
}

#[test]
fn accepts_trailing_semicolon_plus_comment_in_readonly_query() {
    let line_comment = validate_readonly_spatial_query(
        "SELECT id, name, geom FROM edit_points; -- trailing comment",
    )
    .expect("trailing semicolon followed by line comment should be valid");
    assert_eq!(line_comment, "SELECT id, name, geom FROM edit_points");

    let block_comment = validate_readonly_spatial_query(
        "SELECT id, name, geom FROM edit_points; /* trailing block */",
    )
    .expect("trailing semicolon followed by block comment should be valid");
    assert_eq!(block_comment, "SELECT id, name, geom FROM edit_points");
}

#[tokio::test]
async fn multipolygon_with_holes_multipoint_multiline_and_nulls_roundtrip_gpkg_and_sqlite() {
    let dir = temp_test_dir("dbstudio-dbcore-reg-multi");

    let multi_poly = json!({
        "type": "MultiPolygon",
        "coordinates": [
            [
                [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0], [0.0, 0.0]],
                [[2.0, 2.0], [2.0, 8.0], [8.0, 8.0], [8.0, 2.0], [2.0, 2.0]]
            ],
            [
                [[20.0, 0.0], [25.0, 0.0], [25.0, 5.0], [20.0, 5.0], [20.0, 0.0]]
            ]
        ]
    });

    for ext in ["gpkg", "sqlite"] {
        let db_path = dir.join(format!("multi.{ext}"));
        let profile = ConnectionProfile::new_sqlite("test", db_path.display().to_string());

        let fields = vec![
            SpatialEditFieldDef {
                name: "label".into(),
                data_type: SpatialFieldType::String,
                nullable: true,
                default_value: None,
                width: None,
                primary_key: false,
                auto_generated: false,
            },
            SpatialEditFieldDef {
                name: "val".into(),
                data_type: SpatialFieldType::Real,
                nullable: true,
                default_value: None,
                width: None,
                primary_key: false,
                auto_generated: false,
            },
        ];

        save_layer_as_new_table(
            &profile,
            &SaveSpatialTableRequest {
                schema: "main".into(),
                table: "multi_polys".into(),
                geometry_column: "geom".into(),
                geometry_type: "MultiPolygon".into(),
                srid: 4326,
                spatial_type: None,
                create_spatial_index: false,
                overwrite: false,
                fields: fields.clone(),
                features: vec![
                    SpatialEditFeature {
                        client_id: "mp1".into(),
                        primary_key_values: None,
                        geometry: Some(multi_poly.clone()),
                        properties: serde_json::from_value(json!({"label": "with_hole", "val": 3.5})).unwrap(),
                    },
                    SpatialEditFeature {
                        client_id: "mp2".into(),
                        primary_key_values: None,
                        geometry: None,
                        properties: serde_json::from_value(json!({"label": null, "val": null})).unwrap(),
                    },
                ],
            },
        )
        .await
        .expect("save MultiPolygon table");

        let loaded = load_spatial_table(&profile, "main", "multi_polys", None, 100)
            .await
            .expect("load MultiPolygon table");
        assert_eq!(loaded.features.len(), 2);
        assert_eq!(loaded.features[0].geometry, Some(multi_poly.clone()));
        assert_eq!(loaded.features[1].geometry, None);
        assert_eq!(loaded.features[1].properties.get("label"), Some(&json!(null)));
        assert_eq!(loaded.features[1].properties.get("val"), Some(&json!(null)));

        // Write-back: replace NULL geometry with MultiPolygon
        write_back_layer_diff(
            &profile,
            &WriteBackLayerDiffRequest {
                schema: "main".into(),
                table: "multi_polys".into(),
                geometry_column: "geom".into(),
                srid: 4326,
                spatial_type: None,
                primary_keys: loaded.primary_keys.clone(),
                fields: loaded.fields.clone(),
                inserts: vec![],
                updates: vec![SpatialEditFeature {
                    client_id: loaded.features[1].client_id.clone(),
                    primary_key_values: loaded.features[1].primary_key_values.clone(),
                    geometry: Some(multi_poly.clone()),
                    properties: serde_json::from_value(json!({"label": "filled", "val": 1.25})).unwrap(),
                }],
                deletes: vec![],
            },
        )
        .await
        .expect("write_back MultiPolygon");

        let reloaded = load_spatial_table(&profile, "main", "multi_polys", None, 100)
            .await
            .expect("reload MultiPolygon");
        assert_eq!(reloaded.features[1].geometry, Some(multi_poly.clone()));
        assert_eq!(reloaded.features[1].properties.get("label"), Some(&json!("filled")));
    }

    let _ = fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn overwrite_plain_sqlite_table_without_spatial_metadata() {
    let dir = temp_test_dir("dbstudio-dbcore-reg-plain");
    let db_path = dir.join("plain.sqlite");
    {
        let conn = rusqlite::Connection::open(&db_path).expect("open sqlite");
        conn.execute(
            "CREATE TABLE plain_tbl (id INTEGER PRIMARY KEY, name TEXT, geom BLOB)",
            [],
        )
        .expect("create plain table");
    }
    let profile = ConnectionProfile::new_sqlite("plain", db_path.display().to_string());
    let saved = save_layer_as_new_table(
        &profile,
        &SaveSpatialTableRequest {
            schema: "main".into(),
            table: "plain_tbl".into(),
            geometry_column: "geom".into(),
            geometry_type: "Point".into(),
            srid: 4326,
            spatial_type: None,
            create_spatial_index: false,
            overwrite: true,
            fields: vec![SpatialEditFieldDef {
                name: "name".into(),
                data_type: SpatialFieldType::String,
                nullable: true,
                default_value: None,
                width: None,
                primary_key: false,
                auto_generated: false,
            }],
            features: vec![SpatialEditFeature {
                client_id: "p1".into(),
                primary_key_values: None,
                geometry: Some(json!({"type": "Point", "coordinates": [116.3, 39.9]})),
                properties: serde_json::from_value(json!({"name": "ok"})).unwrap(),
            }],
        },
    )
    .await
    .expect("overwrite plain sqlite table");
    assert_eq!(saved.inserted_rows, 1);

    let _ = fs::remove_dir_all(&dir);
}


fn repo_root_reg() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("repo root")
        .to_path_buf()
}

#[tokio::test]
async fn save_layer_as_new_table_preserves_composite_primary_keys() {
    let dir = temp_test_dir("dbstudio-dbcore-reg-comppk");
    let db_path = dir.join("comp.sqlite");
    let profile = ConnectionProfile::new_sqlite("comp", db_path.display().to_string());

    let fields = vec![
        SpatialEditFieldDef {
            name: "region_code".into(),
            data_type: SpatialFieldType::String,
            nullable: false,
            default_value: None,
            width: Some(32),
            primary_key: true,
            auto_generated: false,
        },
        SpatialEditFieldDef {
            name: "item_id".into(),
            data_type: SpatialFieldType::Integer,
            nullable: false,
            default_value: None,
            width: None,
            primary_key: true,
            auto_generated: false,
        },
        SpatialEditFieldDef {
            name: "label".into(),
            data_type: SpatialFieldType::String,
            nullable: true,
            default_value: None,
            width: None,
            primary_key: false,
            auto_generated: false,
        },
    ];
    let mut pk_vals = Map::new();
    pk_vals.insert("region_code".into(), json!("R1"));
    pk_vals.insert("item_id".into(), json!(1));

    save_layer_as_new_table(
        &profile,
        &SaveSpatialTableRequest {
            schema: "main".into(),
            table: "saved_composite".into(),
            geometry_column: "geom".into(),
            geometry_type: "Point".into(),
            srid: 4326,
            spatial_type: None,
            create_spatial_index: false,
            overwrite: false,
            fields,
            features: vec![SpatialEditFeature {
                client_id: "c1".into(),
                primary_key_values: Some(pk_vals),
                geometry: Some(json!({ "type": "Point", "coordinates": [116.3, 39.9] })),
                properties: serde_json::from_value(json!({
                    "region_code": "R1",
                    "item_id": 1,
                    "label": "a"
                }))
                .unwrap(),
            }],
        },
    )
    .await
    .expect("save composite-pk table");

    let reloaded = load_spatial_table(&profile, "main", "saved_composite", None, 100)
        .await
        .expect("reload composite-pk table");
    assert_eq!(
        reloaded.primary_keys,
        vec!["region_code".to_string(), "item_id".to_string()],
        "composite primary keys must be preserved by save_layer_as_new_table"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn load_spatial_query_respects_explicit_geometry_column_when_zero_rows() {
    let dir = temp_test_dir("dbstudio-dbcore-reg-zeroq");
    let db_path = dir.join("sample_spatial.sqlite");
    fs::copy(
        repo_root_reg()
            .join("tests")
            .join("fixtures")
            .join("gis-edit")
            .join("sample_spatial.sqlite"),
        &db_path,
    )
    .expect("copy fixture sqlite");
    let profile = ConnectionProfile::new_sqlite("test", db_path.display().to_string());

    let loaded = load_spatial_query(
        &profile,
        "SELECT id, name, geom AS my_shape FROM edit_points WHERE 1 = 0",
        Some("my_shape"),
        100,
    )
    .await
    .expect("explicit geometry_column should work even when query returns 0 rows");
    assert_eq!(loaded.geometry_column, "my_shape");
    assert!(loaded.features.is_empty());

    let _ = fs::remove_dir_all(&dir);
}


#[tokio::test]
async fn save_layer_as_new_table_composite_pk_then_write_back_insert_update_delete() {
    let dir = temp_test_dir("dbstudio-dbcore-reg-compwb");
    let db_path = dir.join("comp_wb.sqlite");
    let profile = ConnectionProfile::new_sqlite("comp_wb", db_path.display().to_string());

    let fields = vec![
        SpatialEditFieldDef {
            name: "region_code".into(),
            data_type: SpatialFieldType::String,
            nullable: false,
            default_value: None,
            width: Some(32),
            primary_key: true,
            auto_generated: false,
        },
        SpatialEditFieldDef {
            name: "item_id".into(),
            data_type: SpatialFieldType::Integer,
            nullable: false,
            default_value: None,
            width: None,
            primary_key: true,
            auto_generated: false,
        },
        SpatialEditFieldDef {
            name: "label".into(),
            data_type: SpatialFieldType::String,
            nullable: true,
            default_value: None,
            width: None,
            primary_key: false,
            auto_generated: false,
        },
    ];

    let mk_pk = |rc: &str, id: i64| -> Map<String, serde_json::Value> {
        let mut m = Map::new();
        m.insert("region_code".into(), json!(rc));
        m.insert("item_id".into(), json!(id));
        m
    };

    save_layer_as_new_table(
        &profile,
        &SaveSpatialTableRequest {
            schema: "main".into(),
            table: "comp_wb_tbl".into(),
            geometry_column: "geom".into(),
            geometry_type: "Point".into(),
            srid: 4326,
            spatial_type: None,
            create_spatial_index: false,
            overwrite: false,
            fields: fields.clone(),
            features: vec![
                SpatialEditFeature {
                    client_id: "c1".into(),
                    primary_key_values: Some(mk_pk("N", 1)),
                    geometry: Some(json!({ "type": "Point", "coordinates": [116.3, 39.9] })),
                    properties: serde_json::from_value(json!({
                        "region_code": "N",
                        "item_id": 1,
                        "label": "one"
                    }))
                    .unwrap(),
                },
                SpatialEditFeature {
                    client_id: "c2".into(),
                    primary_key_values: Some(mk_pk("N", 2)),
                    geometry: Some(json!({ "type": "Point", "coordinates": [116.4, 39.9] })),
                    properties: serde_json::from_value(json!({
                        "region_code": "N",
                        "item_id": 2,
                        "label": "two"
                    }))
                    .unwrap(),
                },
            ],
        },
    )
    .await
    .expect("save composite-pk table");

    let loaded = load_spatial_table(&profile, "main", "comp_wb_tbl", None, 100)
        .await
        .expect("reload composite-pk table");
    assert_eq!(loaded.primary_keys, vec!["region_code", "item_id"]);

    let wb = write_back_layer_diff(
        &profile,
        &WriteBackLayerDiffRequest {
            schema: "main".into(),
            table: "comp_wb_tbl".into(),
            geometry_column: "geom".into(),
            srid: 4326,
            spatial_type: None,
            primary_keys: loaded.primary_keys.clone(),
            fields: loaded.fields.clone(),
            inserts: vec![SpatialEditFeature {
                client_id: "c3".into(),
                primary_key_values: Some(mk_pk("S", 3)),
                geometry: Some(json!({ "type": "Point", "coordinates": [116.5, 40.0] })),
                properties: serde_json::from_value(json!({
                    "region_code": "S",
                    "item_id": 3,
                    "label": "three"
                }))
                .unwrap(),
            }],
            updates: vec![SpatialEditFeature {
                client_id: "c1".into(),
                primary_key_values: Some(mk_pk("N", 1)),
                geometry: Some(json!({ "type": "Point", "coordinates": [116.35, 39.95] })),
                properties: serde_json::from_value(json!({
                    "region_code": "N",
                    "item_id": 1,
                    "label": "one_updated"
                }))
                .unwrap(),
            }],
            deletes: vec![DeleteFeatureKey {
                primary_key_values: mk_pk("N", 2),
            }],
        },
    )
    .await
    .expect("write_back on saved composite-pk table must succeed");
    assert_eq!(wb.inserted, 1);
    assert_eq!(wb.updated, 1);
    assert_eq!(wb.deleted, 1);

    let after = load_spatial_table(&profile, "main", "comp_wb_tbl", None, 100)
        .await
        .expect("reload after write_back");
    assert_eq!(after.features.len(), 2);
    assert!(after
        .features
        .iter()
        .any(|f| f.properties.get("label") == Some(&json!("one_updated"))));
    assert!(after
        .features
        .iter()
        .any(|f| f.properties.get("label") == Some(&json!("three"))));
    assert!(!after
        .features
        .iter()
        .any(|f| f.properties.get("label") == Some(&json!("two"))));

    let _ = fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn load_spatial_query_respects_explicit_geometry_column_when_all_null_rows() {
    let dir = temp_test_dir("dbstudio-dbcore-reg-allnull");
    let db_path = dir.join("all_null.sqlite");
    {
        let conn = rusqlite::Connection::open(&db_path).expect("open sqlite");
        conn.execute(
            "CREATE TABLE null_geoms (id INTEGER PRIMARY KEY, name TEXT, my_shape BLOB)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO null_geoms (id, name, my_shape) VALUES (1, 'a', NULL), (2, 'b', NULL)",
            [],
        )
        .unwrap();
    }
    let profile = ConnectionProfile::new_sqlite("nulls", db_path.display().to_string());

    let loaded = load_spatial_query(
        &profile,
        "SELECT id, name, my_shape FROM null_geoms ORDER BY id",
        Some("my_shape"),
        100,
    )
    .await
    .expect("explicit geometry_column should work when all rows have NULL geometry");
    assert_eq!(loaded.geometry_column, "my_shape");
    assert_eq!(loaded.features.len(), 2);
    assert!(loaded.features.iter().all(|f| f.geometry.is_none()));

    let _ = fs::remove_dir_all(&dir);
}
