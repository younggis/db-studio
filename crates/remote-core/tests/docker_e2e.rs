//! End-to-end integration tests against the local Docker Linux SSH/SFTP & FTP harness
//! (`docker/remote-test-compose.yml`).
//!
//! Run with:
//! `cargo test --manifest-path crates/Cargo.toml -p remote-core --test docker_e2e -- --ignored --nocapture`

use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use remote_core::{
    RemoteError, RemoteSessionManager, SshOutputChunk, TransferProgress,
};
use storage_core::remote::{RemoteAuthMode, RemoteHostProfile, RemoteProtocol};
use tokio::sync::mpsc;

fn make_ssh_profile(known_fp: Option<String>) -> RemoteHostProfile {
    let now = Utc::now();
    RemoteHostProfile {
        id: "docker-ssh".into(),
        name: "Docker OpenSSH".into(),
        group: None,
        protocol: RemoteProtocol::Ssh,
        host: "127.0.0.1".into(),
        port: 2222,
        username: "dbstudio".into(),
        auth_mode: RemoteAuthMode::Password,
        password: Some("dbstudio_test_pw".into()),
        private_key_path: None,
        private_key_pem: None,
        passphrase: None,
        initial_remote_dir: None,
        ftp_passive: true,
        ftp_encoding: None,
        keepalive_secs: 30,
        environment: None,
        known_host_fingerprint: known_fp,
        linked_db_connection_id: None,
        created_at: now,
        updated_at: now,
    }
}

fn make_ftp_profile() -> RemoteHostProfile {
    let now = Utc::now();
    RemoteHostProfile {
        id: "docker-ftp".into(),
        name: "Docker FTP".into(),
        group: None,
        protocol: RemoteProtocol::Ftp,
        host: "127.0.0.1".into(),
        port: 2121,
        username: "dbstudio".into(),
        auth_mode: RemoteAuthMode::Password,
        password: Some("dbstudio_test_pw".into()),
        private_key_path: None,
        private_key_pem: None,
        passphrase: None,
        initial_remote_dir: None,
        ftp_passive: true,
        ftp_encoding: None,
        keepalive_secs: 0,
        environment: None,
        known_host_fingerprint: None,
        linked_db_connection_id: None,
        created_at: now,
        updated_at: now,
    }
}

#[tokio::test]
#[ignore = "requires local Docker containers from docker/remote-test-compose.yml"]
async fn e2e_ssh_tofu_pty_and_reused_sftp() {
    let mgr = Arc::new(RemoteSessionManager::new());

    // 1. First connection without expected or accepted fingerprint must trigger TOFU HOST_KEY_UNKNOWN.
    let unknown_profile = make_ssh_profile(None);
    let err = mgr
        .test_host(&unknown_profile, None)
        .await
        .expect_err("expected HOST_KEY_UNKNOWN on first connect");
    assert_eq!(err.code(), "HOST_KEY_UNKNOWN", "unexpected error: {err}");
    let fp = match err {
        RemoteError::HostKeyMismatch { actual, expected, .. } => {
            assert!(expected.is_none());
            assert!(actual.starts_with("SHA256:"));
            println!("[TOFU] got host fingerprint: {actual}");
            actual
        }
        other => panic!("unexpected error variant: {other}"),
    };

    // 2. Test connection with mismatched fingerprint must fail with HOST_KEY_MISMATCH.
    let bad_profile = make_ssh_profile(Some("SHA256:0000000000000000000000000000000000000000000".into()));
    let mismatch_err = mgr
        .test_host(&bad_profile, None)
        .await
        .expect_err("expected HOST_KEY_MISMATCH");
    assert_eq!(mismatch_err.code(), "HOST_KEY_MISMATCH");

    // 3. Test connection with trusted fingerprint succeeds.
    let trusted_profile = make_ssh_profile(Some(fp.clone()));
    let test_res = mgr.test_host(&trusted_profile, None).await.expect("SSH test failed");
    assert!(test_res.ok);
    println!("[SSH test] {}", test_res.message);

    // 4. Open interactive PTY session, run `uname -a`, resize, verify output.
    let (out_tx, mut out_rx) = mpsc::channel::<SshOutputChunk>(64);
    let (ssh_sid, seen_fp) = mgr
        .open_ssh(&trusted_profile, 100, 30, None, out_tx)
        .await
        .expect("open_ssh failed");
    assert_eq!(seen_fp, fp);

    mgr.ssh_resize(&ssh_sid, 120, 40).await.expect("ssh_resize failed");
    mgr.ssh_write(&ssh_sid, b"echo DBSTUDIO_SSH_OK && uname -a\r".to_vec())
        .await
        .expect("ssh_write failed");

    let mut collected = Vec::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(6);
    while tokio::time::Instant::now() < deadline {
        match tokio::time::timeout(Duration::from_millis(400), out_rx.recv()).await {
            Ok(Some(chunk)) => {
                collected.extend_from_slice(&chunk.data);
                if String::from_utf8_lossy(&collected).contains("DBSTUDIO_SSH_OK")
                    && String::from_utf8_lossy(&collected).contains("Linux")
                {
                    break;
                }
            }
            _ => continue,
        }
    }
    let output = String::from_utf8_lossy(&collected);
    println!("[SSH PTY output]\n{output}");
    assert!(output.contains("DBSTUDIO_SSH_OK"), "missing marker in PTY output");
    assert!(output.contains("Linux"), "missing Linux in uname output");

    // 5. Reuse the same SSH handle to open SFTP (zero extra handshake).
    let (fs_sid, initial_dir) = mgr
        .open_sftp_from_ssh(&ssh_sid)
        .await
        .expect("open_sftp_from_ssh failed");
    println!("[SFTP reused] initial_dir={initial_dir}");

    let test_dir = format!("{}/dbstudio_e2e_sftp", initial_dir.trim_end_matches('/'));
    let _ = mgr.fs_remove(&fs_sid, &test_dir, true).await;
    mgr.fs_mkdir(&fs_sid, &test_dir).await.expect("sftp mkdir failed");

    let f1 = format!("{test_dir}/hello.txt");
    let f2 = format!("{test_dir}/renamed.txt");
    mgr.fs_write_text(&fs_sid, &f1, "hello from db-studio sftp 中文测试")
        .await
        .expect("sftp write_text failed");
    let read_back = mgr.fs_read_text(&fs_sid, &f1, 1024 * 1024).await.expect("sftp read_text failed");
    assert_eq!(read_back, "hello from db-studio sftp 中文测试");

    // FileTooLarge check
    let too_large = mgr.fs_read_text(&fs_sid, &f1, 5).await.expect_err("expected FileTooLarge");
    assert_eq!(too_large.code(), "FILE_TOO_LARGE");

    mgr.fs_chmod(&fs_sid, &f1, 0o640).await.expect("sftp chmod failed");
    mgr.fs_rename(&fs_sid, &f1, &f2).await.expect("sftp rename failed");

    let entries = mgr.fs_list(&fs_sid, &test_dir).await.expect("sftp list failed");
    assert!(entries.iter().any(|e| e.name == "renamed.txt"));

    // Upload & download round-trip
    let tmp_src = std::env::temp_dir().join("dbstudio_sftp_upload.bin");
    let tmp_dst = std::env::temp_dir().join("dbstudio_sftp_download.bin");
    let payload: Vec<u8> = (0..256_000).map(|i| (i % 251) as u8).collect();
    tokio::fs::write(&tmp_src, &payload).await.unwrap();
    let remote_bin = format!("{test_dir}/roundtrip.bin");

    let (ptx, mut prx) = mpsc::unbounded_channel::<TransferProgress>();
    let ptx_up = ptx.clone();
    mgr.start_upload(
        fs_sid.clone(),
        tmp_src.to_string_lossy().into_owned(),
        remote_bin.clone(),
        Arc::new(move |p| { let _ = ptx_up.send(p); }),
    )
    .await
    .expect("start_upload failed");
    while let Some(p) = prx.recv().await {
        if p.status == "done" { break; }
        if p.status == "error" || p.status == "cancelled" { panic!("upload failed: {p:?}"); }
    }

    let ptx_dl = ptx.clone();
    mgr.start_download(
        fs_sid.clone(),
        remote_bin.clone(),
        tmp_dst.to_string_lossy().into_owned(),
        Arc::new(move |p| { let _ = ptx_dl.send(p); }),
    )
    .await
    .expect("start_download failed");
    while let Some(p) = prx.recv().await {
        if p.status == "done" { break; }
        if p.status == "error" || p.status == "cancelled" { panic!("download failed: {p:?}"); }
    }

    let downloaded = tokio::fs::read(&tmp_dst).await.unwrap();
    assert_eq!(downloaded, payload, "SFTP roundtrip binary mismatch");
    println!("[SFTP roundtrip] {} bytes matched 100%", payload.len());

    // Cleanup
    mgr.fs_remove(&fs_sid, &test_dir, true).await.expect("sftp recursive remove failed");
    let _ = tokio::fs::remove_file(&tmp_src).await;
    let _ = tokio::fs::remove_file(&tmp_dst).await;
    mgr.close_all().await;
}

#[tokio::test]
#[ignore = "requires local Docker containers from docker/remote-test-compose.yml"]
async fn e2e_ftp_crud_and_transfer() {
    let mgr = Arc::new(RemoteSessionManager::new());
    let ftp_profile = make_ftp_profile();

    let test_res = mgr.test_host(&ftp_profile, None).await.expect("FTP test failed");
    assert!(test_res.ok);
    println!("[FTP test] {}", test_res.message);

    let (fs_sid, initial_dir, _) = mgr.open_fs(&ftp_profile, None).await.expect("FTP open_fs failed");
    println!("[FTP open] initial_dir={initial_dir}");

    let test_dir = format!("{}/dbstudio_e2e_ftp", initial_dir.trim_end_matches('/'));
    let _ = mgr.fs_remove(&fs_sid, &test_dir, true).await;
    mgr.fs_mkdir(&fs_sid, &test_dir).await.expect("ftp mkdir failed");

    let f1 = format!("{test_dir}/note.txt");
    let f2 = format!("{test_dir}/note_renamed.txt");
    mgr.fs_write_text(&fs_sid, &f1, "hello from db-studio ftp")
        .await
        .expect("ftp write_text failed");
    let text = mgr.fs_read_text(&fs_sid, &f1, 1024 * 1024).await.expect("ftp read_text failed");
    assert_eq!(text, "hello from db-studio ftp");

    mgr.fs_rename(&fs_sid, &f1, &f2).await.expect("ftp rename failed");
    let entries = mgr.fs_list(&fs_sid, &test_dir).await.expect("ftp list failed");
    assert!(entries.iter().any(|e| e.name == "note_renamed.txt"));

    mgr.fs_remove(&fs_sid, &test_dir, true).await.expect("ftp recursive remove failed");
    println!("[FTP CRUD] all assertions passed");
    mgr.close_all().await;
}
