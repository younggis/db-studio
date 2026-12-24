use std::fs;
use std::path::{Path, PathBuf};

use db_core::spatial_edit::{
    load_spatial_query, load_spatial_table, save_layer_as_new_table, write_back_layer_diff,
    DeleteFeatureKey, SaveSpatialTableRequest, SpatialEditFeature, SpatialEditFieldDef,
    SpatialFieldType, WriteBackLayerDiffRequest,
};
use serde_json::{json, Map};
use storage_core::ConnectionProfile;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("repo root")
        .to_path_buf()
}

fn fixture_sqlite_path() -> PathBuf {
    repo_root()
        .join("tests")
        .join("fixtures")
        .join("gis-edit")
        .join("sample_spatial.sqlite")
}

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

fn copy_fixture_db(prefix: &str) -> (PathBuf, PathBuf, ConnectionProfile) {
    let dir = temp_test_dir(prefix);
    let db_path = dir.join("sample_spatial.sqlite");
    fs::copy(fixture_sqlite_path(), &db_path).expect("copy sample_spatial.sqlite");
    let profile = ConnectionProfile::new_sqlite("test-spatial", db_path.display().to_string());
    (dir, db_path, profile)
}

#[tokio::test]
async fn ac2_ac4_load_table_and_query_from_spatial_sqlite() {
    let (dir, _db_path, profile) = copy_fixture_db("dbstudio-dbcore-load");

    // 1. Load Point, LineString, Polygon tables
    let pts = load_spatial_table(&profile, "main", "edit_points", None, 1000)
        .await
        .expect("load edit_points");
    assert_eq!(pts.source_kind, "database_table");
    assert_eq!(pts.geometry_column, "geom");
    assert_eq!(pts.srid, 4326);
    assert_eq!(pts.primary_keys, vec!["id"]);
    assert_eq!(pts.features.len(), 4);
    assert_eq!(pts.features[0].properties.get("name"), Some(&json!("观测点A")));
    assert_eq!(pts.features[0].geometry.as_ref().unwrap()["type"], json!("Point"));

    let lines = load_spatial_table(&profile, "main", "edit_lines", None, 1000)
        .await
        .expect("load edit_lines");
    assert_eq!(lines.features.len(), 3);
    assert_eq!(lines.features[0].geometry.as_ref().unwrap()["type"], json!("LineString"));

    let polys = load_spatial_table(&profile, "main", "edit_polygons", None, 1000)
        .await
        .expect("load edit_polygons");
    assert_eq!(polys.features.len(), 2);
    assert_eq!(polys.features[0].geometry.as_ref().unwrap()["type"], json!("Polygon"));

    // 2. Load composite-PK table
    let comp = load_spatial_table(&profile, "main", "edit_composite_items", None, 1000)
        .await
        .expect("load edit_composite_items");
    assert_eq!(comp.primary_keys, vec!["region_code", "item_id"]);
    assert_eq!(comp.features.len(), 3);

    // 3. Load read-only query + limit truncation
    let q = load_spatial_query(
        &profile,
        "SELECT id, name, score, geom FROM edit_points WHERE level >= 1 ORDER BY id;",
        None,
        2,
    )
    .await
    .expect("load_spatial_query");
    assert_eq!(q.source_kind, "database_query");
    assert_eq!(q.features.len(), 2);
    assert!(q.truncated);
    assert!(q.omitted_rows >= 1);

    // 4. Reject non-read-only queries
    assert!(load_spatial_query(&profile, "DELETE FROM edit_points", None, 100)
        .await
        .is_err());
    assert!(load_spatial_query(&profile, "SELECT * FROM edit_points; DROP TABLE edit_points", None, 100)
        .await
        .is_err());

    let _ = fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn ac2_save_as_new_table_leaves_source_untouched() {
    let (dir, _db_path, profile) = copy_fixture_db("dbstudio-dbcore-save-new");

    let original_before = load_spatial_table(&profile, "main", "edit_polygons", None, 1000)
        .await
        .expect("load source before");

    let new_features = vec![
        SpatialEditFeature {
            client_id: "new_1".into(),
            primary_key_values: None,
            geometry: Some(json!({
                "type": "Polygon",
                "coordinates": [[[116.31, 39.91], [116.34, 39.91], [116.34, 39.94], [116.31, 39.94], [116.31, 39.91]]]
            })),
            properties: serde_json::from_value(json!({
                "name": "另存新地块1",
                "parcel_no": 2001,
                "area_ha": 15.25,
                "approved": true
            }))
            .unwrap(),
        },
        SpatialEditFeature {
            client_id: "new_2".into(),
            primary_key_values: None,
            geometry: Some(json!({
                "type": "Polygon",
                "coordinates": [[[116.35, 39.91], [116.39, 39.91], [116.39, 39.93], [116.35, 39.93], [116.35, 39.91]]]
            })),
            properties: serde_json::from_value(json!({
                "name": "另存新地块2",
                "parcel_no": 2002,
                "area_ha": 8.5,
                "approved": false
            }))
            .unwrap(),
        },
    ];

    let req = SaveSpatialTableRequest {
        schema: "main".into(),
        table: "saved_polygons_copy".into(),
        geometry_column: "geom".into(),
        geometry_type: "Polygon".into(),
        srid: 4326,
        spatial_type: None,
        create_spatial_index: false,
        overwrite: false,
        fields: vec![
            SpatialEditFieldDef {
                name: "name".into(),
                data_type: SpatialFieldType::String,
                nullable: false,
                default_value: None,
                width: Some(64),
                primary_key: false,
                auto_generated: false,
            },
            SpatialEditFieldDef {
                name: "parcel_no".into(),
                data_type: SpatialFieldType::Integer,
                nullable: false,
                default_value: None,
                width: None,
                primary_key: false,
                auto_generated: false,
            },
            SpatialEditFieldDef {
                name: "area_ha".into(),
                data_type: SpatialFieldType::Real,
                nullable: true,
                default_value: None,
                width: None,
                primary_key: false,
                auto_generated: false,
            },
            SpatialEditFieldDef {
                name: "approved".into(),
                data_type: SpatialFieldType::Boolean,
                nullable: false,
                default_value: None,
                width: None,
                primary_key: false,
                auto_generated: false,
            },
        ],
        features: new_features,
    };

    let saved = save_layer_as_new_table(&profile, &req)
        .await
        .expect("save_layer_as_new_table");
    assert_eq!(saved.inserted_rows, 2);
    assert_eq!(saved.table, "saved_polygons_copy");
    assert_eq!(saved.srid, 4326);

    // Overwrite=false must fail when table already exists
    assert!(save_layer_as_new_table(&profile, &req).await.is_err());

    // Reload saved table
    let reloaded = load_spatial_table(&profile, "main", "saved_polygons_copy", None, 1000)
        .await
        .expect("reload saved table");
    assert_eq!(reloaded.features.len(), 2);
    assert_eq!(
        reloaded.features[0].properties.get("name"),
        Some(&json!("另存新地块1"))
    );
    assert_eq!(
        reloaded.features[0].geometry.as_ref().unwrap()["type"],
        json!("Polygon")
    );

    // Original source table must be 100% untouched
    let original_after = load_spatial_table(&profile, "main", "edit_polygons", None, 1000)
        .await
        .expect("load source after");
    assert_eq!(original_after.features.len(), original_before.features.len());
    for (a, b) in original_before.features.iter().zip(original_after.features.iter()) {
        assert_eq!(a.primary_key_values, b.primary_key_values);
        assert_eq!(a.geometry, b.geometry);
        assert_eq!(a.properties, b.properties);
    }

    let _ = fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn ac2_ac4_write_back_auto_pk_composite_pk_and_atomic_rollback() {
    let (dir, _db_path, profile) = copy_fixture_db("dbstudio-dbcore-writeback");

    // Part A: Auto-increment PK write-back on edit_points (insert + update + delete)
    let pts = load_spatial_table(&profile, "main", "edit_points", None, 1000)
        .await
        .expect("load edit_points");
    assert_eq!(pts.features.len(), 4);

    let pk_first = pts.features[0].primary_key_values.clone().unwrap();
    let pk_last = pts.features[3].primary_key_values.clone().unwrap();

    let mut updated_props = pts.features[0].properties.clone();
    updated_props.insert("name".into(), json!("观测点A_已更新"));
    updated_props.insert("score".into(), json!(99.5));

    let wb_pts = write_back_layer_diff(
        &profile,
        &WriteBackLayerDiffRequest {
            schema: "main".into(),
            table: "edit_points".into(),
            geometry_column: "geom".into(),
            srid: 4326,
            spatial_type: None,
            primary_keys: pts.primary_keys.clone(),
            fields: pts.fields.clone(),
            inserts: vec![SpatialEditFeature {
                client_id: "ins_pt_1".into(),
                primary_key_values: None,
                geometry: Some(json!({ "type": "Point", "coordinates": [116.395, 39.945] })),
                properties: serde_json::from_value(json!({
                    "name": "新增点E",
                    "code": "PT-05",
                    "level": 4,
                    "score": 81.0,
                    "active": 1
                }))
                .unwrap(),
            }],
            updates: vec![SpatialEditFeature {
                client_id: pts.features[0].client_id.clone(),
                primary_key_values: Some(pk_first.clone()),
                geometry: Some(json!({ "type": "Point", "coordinates": [116.322, 39.942] })),
                properties: updated_props,
            }],
            deletes: vec![DeleteFeatureKey {
                primary_key_values: pk_last.clone(),
            }],
        },
    )
    .await
    .expect("write_back edit_points");

    assert_eq!(wb_pts.inserted, 1);
    assert_eq!(wb_pts.updated, 1);
    assert_eq!(wb_pts.deleted, 1);
    assert_eq!(wb_pts.refreshed_primary_keys.len(), 1);
    assert_eq!(
        wb_pts.refreshed_primary_keys[0]
            .primary_key_values
            .get("id"),
        Some(&json!(5))
    );

    let pts_after = load_spatial_table(&profile, "main", "edit_points", None, 1000)
        .await
        .expect("reload edit_points");
    assert_eq!(pts_after.features.len(), 4);
    assert_eq!(
        pts_after.features[0].properties.get("name"),
        Some(&json!("观测点A_已更新"))
    );
    assert_eq!(
        pts_after.features[0].geometry.as_ref().unwrap()["coordinates"],
        json!([116.322, 39.942])
    );
    assert!(pts_after
        .features
        .iter()
        .any(|f| f.primary_key_values.as_ref().and_then(|m| m.get("id")) == Some(&json!(5))));
    assert!(!pts_after
        .features
        .iter()
        .any(|f| f.primary_key_values == Some(pk_last.clone())));

    // Part B: Composite PK write-back on edit_composite_items
    let comp = load_spatial_table(&profile, "main", "edit_composite_items", None, 1000)
        .await
        .expect("load composite");
    assert_eq!(comp.primary_keys, vec!["region_code", "item_id"]);
    assert_eq!(comp.features.len(), 3);

    // Missing non-auto composite PK must fail validation before touching DB
    let mut missing_pk_props = Map::new();
    missing_pk_props.insert("region_code".into(), json!("BJ-SOUTH"));
    missing_pk_props.insert("label".into(), json!("缺主键"));
    missing_pk_props.insert("weight".into(), json!(1.0));
    missing_pk_props.insert("verified".into(), json!(1));
    assert!(write_back_layer_diff(
        &profile,
        &WriteBackLayerDiffRequest {
            schema: "main".into(),
            table: "edit_composite_items".into(),
            geometry_column: "geom".into(),
            srid: 4326,
            spatial_type: None,
            primary_keys: comp.primary_keys.clone(),
            fields: comp.fields.clone(),
            inserts: vec![SpatialEditFeature {
                client_id: "bad_comp".into(),
                primary_key_values: None,
                geometry: Some(json!({ "type": "Point", "coordinates": [116.35, 39.92] })),
                properties: missing_pk_props,
            }],
            updates: vec![],
            deletes: vec![],
        },
    )
    .await
    .is_err());

    let mut comp_pk_ins = Map::new();
    comp_pk_ins.insert("region_code".into(), json!("BJ-SOUTH"));
    comp_pk_ins.insert("item_id".into(), json!(102));

    let mut comp_pk_upd = Map::new();
    comp_pk_upd.insert("region_code".into(), json!("BJ-NORTH"));
    comp_pk_upd.insert("item_id".into(), json!(101));

    let mut comp_pk_del = Map::new();
    comp_pk_del.insert("region_code".into(), json!("BJ-NORTH"));
    comp_pk_del.insert("item_id".into(), json!(102));

    let wb_comp = write_back_layer_diff(
        &profile,
        &WriteBackLayerDiffRequest {
            schema: "main".into(),
            table: "edit_composite_items".into(),
            geometry_column: "geom".into(),
            srid: 4326,
            spatial_type: None,
            primary_keys: comp.primary_keys.clone(),
            fields: comp.fields.clone(),
            inserts: vec![SpatialEditFeature {
                client_id: "comp_ins".into(),
                primary_key_values: Some(comp_pk_ins),
                geometry: Some(json!({ "type": "Point", "coordinates": [116.355, 39.915] })),
                properties: serde_json::from_value(json!({
                    "region_code": "BJ-SOUTH",
                    "item_id": 102,
                    "label": "南部二号点",
                    "weight": 4.5,
                    "verified": 1
                }))
                .unwrap(),
            }],
            updates: vec![SpatialEditFeature {
                client_id: "comp_upd".into(),
                primary_key_values: Some(comp_pk_upd),
                geometry: Some(json!({ "type": "Point", "coordinates": [116.326, 39.943] })),
                properties: serde_json::from_value(json!({
                    "region_code": "BJ-NORTH",
                    "item_id": 101,
                    "label": "北部一号点_更新",
                    "weight": 9.25,
                    "verified": 1
                }))
                .unwrap(),
            }],
            deletes: vec![DeleteFeatureKey {
                primary_key_values: comp_pk_del,
            }],
        },
    )
    .await
    .expect("write_back composite");

    assert_eq!(wb_comp.inserted, 1);
    assert_eq!(wb_comp.updated, 1);
    assert_eq!(wb_comp.deleted, 1);

    let comp_after = load_spatial_table(&profile, "main", "edit_composite_items", None, 1000)
        .await
        .expect("reload composite");
    assert_eq!(comp_after.features.len(), 3);
    let north_101 = comp_after
        .features
        .iter()
        .find(|f| {
            f.primary_key_values.as_ref().and_then(|m| m.get("region_code")) == Some(&json!("BJ-NORTH"))
                && f.primary_key_values.as_ref().and_then(|m| m.get("item_id")) == Some(&json!(101))
        })
        .expect("BJ-NORTH 101");
    assert_eq!(north_101.properties.get("label"), Some(&json!("北部一号点_更新")));
    let south_101 = comp_after
        .features
        .iter()
        .find(|f| {
            f.primary_key_values.as_ref().and_then(|m| m.get("region_code")) == Some(&json!("BJ-SOUTH"))
                && f.primary_key_values.as_ref().and_then(|m| m.get("item_id")) == Some(&json!(101))
        })
        .expect("BJ-SOUTH 101 untouched");
    assert_eq!(south_101.properties.get("label"), Some(&json!("南部一号点")));

    // Part C: Atomic rollback when update targets missing PK in same transaction as valid insert
    let mut bad_pk = Map::new();
    bad_pk.insert("region_code".into(), json!("NO-SUCH"));
    bad_pk.insert("item_id".into(), json!(999));
    let mut rollback_pk = Map::new();
    rollback_pk.insert("region_code".into(), json!("BJ-SOUTH"));
    rollback_pk.insert("item_id".into(), json!(103));
    assert!(write_back_layer_diff(
        &profile,
        &WriteBackLayerDiffRequest {
            schema: "main".into(),
            table: "edit_composite_items".into(),
            geometry_column: "geom".into(),
            srid: 4326,
            spatial_type: None,
            primary_keys: comp.primary_keys.clone(),
            fields: comp.fields.clone(),
            inserts: vec![SpatialEditFeature {
                client_id: "rollback_ins".into(),
                primary_key_values: Some(rollback_pk),
                geometry: Some(json!({ "type": "Point", "coordinates": [116.36, 39.92] })),
                properties: serde_json::from_value(json!({
                    "region_code": "BJ-SOUTH",
                    "item_id": 103,
                    "label": "应回滚",
                    "weight": 1.0,
                    "verified": 0
                }))
                .unwrap(),
            }],
            updates: vec![SpatialEditFeature {
                client_id: "missing_upd".into(),
                primary_key_values: Some(bad_pk),
                geometry: Some(json!({ "type": "Point", "coordinates": [116.36, 39.92] })),
                properties: serde_json::from_value(json!({
                    "region_code": "NO-SUCH",
                    "item_id": 999,
                    "label": "不存在",
                    "weight": 1.0,
                    "verified": 0
                }))
                .unwrap(),
            }],
            deletes: vec![],
        },
    )
    .await
    .is_err());

    let comp_final = load_spatial_table(&profile, "main", "edit_composite_items", None, 1000)
        .await
        .expect("reload after rollback");
    assert_eq!(comp_final.features.len(), 3);
    assert!(!comp_final.features.iter().any(|f| {
        f.primary_key_values.as_ref().and_then(|m| m.get("item_id")) == Some(&json!(103))
    }));

    let _ = fs::remove_dir_all(&dir);
}
