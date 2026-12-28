use std::fs;
use std::path::PathBuf;

use harness_core::{ErrorCode, ResourceKind};
use harness_runtime::{Grant, Workspace};
use uuid::Uuid;

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("harness-scope-{tag}-{}", Uuid::new_v4().simple()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn r2_rejects_traversal_outside_root_revoked_grant_and_cross_owner() {
    let root = temp_dir("basic");
    let outside = temp_dir("outside");
    let inside_file = root.join("ok.csv");
    let outside_file = outside.join("secret.csv");
    fs::write(&inside_file, "a,b\n1,2\n").unwrap();
    fs::write(&outside_file, "a,b\n9,9\n").unwrap();

    let grant = Grant {
        owner: "alice".into(),
        scope_id: "s1".into(),
        grant_version: 1,
        allowed_roots: vec![root.clone()],
        revoked: false,
    };

    // Valid bind inside root
    let (view, binding) = Workspace::bind(&grant, "res-1", &inside_file, ResourceKind::File).unwrap();
    assert_eq!(view.label, "ok.csv");
    // Public metadata must never leak absolute OS path
    let view_json = serde_json::to_string(&view).unwrap();
    assert!(!view_json.contains(&root.to_string_lossy().to_string()));

    // Outside root denied
    let err = Workspace::bind(&grant, "res-2", &outside_file, ResourceKind::File).unwrap_err();
    assert_eq!(err.code, ErrorCode::ScopeDenied);

    // Path traversal denied
    let traversal = root.join("..").join("secret.csv");
    let err_t = Workspace::bind(&grant, "res-3", &traversal, ResourceKind::File).unwrap_err();
    assert_eq!(err_t.code, ErrorCode::ScopeDenied);

    // Cross-owner open denied
    let bob_grant = Grant {
        owner: "bob".into(),
        ..grant.clone()
    };
    assert_eq!(
        Workspace::open(&binding, &bob_grant).unwrap_err().code,
        ErrorCode::ScopeDenied
    );

    // Revoked grant denied
    let revoked = Grant {
        revoked: true,
        ..grant.clone()
    };
    assert_eq!(
        Workspace::open(&binding, &revoked).unwrap_err().code,
        ErrorCode::ScopeDenied
    );

    // Renamed / replaced file with same name -> INPUT_CHANGED
    fs::write(&inside_file, "a,b\n1,999\n").unwrap();
    assert_eq!(
        Workspace::open(&binding, &grant).unwrap_err().code,
        ErrorCode::InputChanged
    );

    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_dir_all(&outside);
}

#[test]
fn composite_shp_and_tab_companions_are_verified_and_fingerprinted() {
    let root = temp_dir("composite");
    let grant = Grant {
        owner: "alice".into(),
        scope_id: "s1".into(),
        grant_version: 1,
        allowed_roots: vec![root.clone()],
        revoked: false,
    };

    // SHP missing .dbf -> IncompleteInput
    let shp = root.join("roads.shp");
    fs::write(&shp, b"shp-bytes").unwrap();
    fs::write(root.join("roads.shx"), b"shx-bytes").unwrap();
    assert_eq!(
        Workspace::bind(&grant, "r-shp", &shp, ResourceKind::Vector)
            .unwrap_err()
            .code,
        ErrorCode::IncompleteInput
    );

    // Adding .dbf succeeds
    fs::write(root.join("roads.dbf"), b"dbf-bytes").unwrap();
    let (_, shp_bind) = Workspace::bind(&grant, "r-shp", &shp, ResourceKind::Vector).unwrap();
    assert!(Workspace::open(&shp_bind, &grant).is_ok());

    // TAB companion change invalidates fingerprint
    let tab = root.join("g318.tab");
    fs::write(&tab, b"tab-header").unwrap();
    fs::write(root.join("g318.dat"), b"dat-v1").unwrap();
    fs::write(root.join("g318.map"), b"map-v1").unwrap();
    fs::write(root.join("g318.id"), b"id-v1").unwrap();
    let (_, tab_bind) = Workspace::bind(&grant, "r-tab", &tab, ResourceKind::Vector).unwrap();
    assert!(Workspace::open(&tab_bind, &grant).is_ok());

    // Mutate .dat companion -> INPUT_CHANGED
    fs::write(root.join("g318.dat"), b"dat-v2-modified").unwrap();
    assert_eq!(
        Workspace::open(&tab_bind, &grant).unwrap_err().code,
        ErrorCode::InputChanged
    );

    let _ = fs::remove_dir_all(&root);
}

#[cfg(windows)]
#[test]
fn windows_directory_junction_outside_root_is_rejected() {
    use std::process::Command;

    let root = temp_dir("junc-root");
    let outside = temp_dir("junc-outside");
    fs::write(outside.join("leak.csv"), "k,v\n1,secret\n").unwrap();

    let junction = root.join("linked_dir");
    let status = Command::new("cmd")
        .args([
            "/C",
            "mklink",
            "/J",
            &junction.to_string_lossy(),
            &outside.to_string_lossy(),
        ])
        .status()
        .expect("invoke mklink /J");
    assert!(status.success(), "mklink /J failed");

    let grant = Grant {
        owner: "alice".into(),
        scope_id: "s1".into(),
        grant_version: 1,
        allowed_roots: vec![root.clone()],
        revoked: false,
    };

    let err = Workspace::bind(
        &grant,
        "res-junc",
        &junction.join("leak.csv"),
        ResourceKind::File,
    )
    .unwrap_err();
    assert_eq!(err.code, ErrorCode::ScopeDenied);

    let _ = fs::remove_dir(&junction);
    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_dir_all(&outside);
}
