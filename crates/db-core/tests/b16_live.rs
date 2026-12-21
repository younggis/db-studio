use std::collections::BTreeMap;
use std::process::Command;

use chrono::Utc;
use db_core::DbError;
use storage_core::{ConnectionProfile, DatabaseEngine, SshTunnelConfig, TlsMode};
use uuid::Uuid;

fn env_map() -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for path in ["docker/.env", "../docker/.env", "../../docker/.env"] {
        if let Ok(content) = std::fs::read_to_string(path) {
            for line in content.lines() {
                let t = line.trim();
                if t.is_empty() || t.starts_with('#') {
                    continue;
                }
                if let Some((k, v)) = t.split_once('=') {
                    map.insert(k.trim().to_string(), v.trim().to_string());
                }
            }
            break;
        }
    }
    map
}

fn profile(
    engine: DatabaseEngine,
    host: &str,
    port: u16,
    db: &str,
    user: &str,
    password: &str,
    tls_mode: TlsMode,
) -> ConnectionProfile {
    let now = Utc::now();
    ConnectionProfile {
        id: Uuid::new_v4().to_string(),
        name: "b16-test".into(),
        engine,
        host: Some(host.into()),
        port: Some(port),
        database: Some(db.into()),
        user: Some(user.into()),
        password: Some(password.into()),
        path: None,
        uri: None,
        encrypt: None,
        trust_server_certificate: None,
        ssl: tls_mode != TlsMode::Disable,
        tls_mode,
        tls_ca_pem: None,
        tls_client_cert_pem: None,
        tls_client_key_pem: None,
        tls_client_key_passphrase: None,
        read_only: false,
        ssh: None,
        service_name: None,
        created_at: now,
        updated_at: now,
    }
}

#[tokio::test]
async fn live_mysql_require_and_verify_ca_tls() {
    let env = env_map();
    let port = env.get("MYSQL_PORT").and_then(|v| v.parse().ok()).unwrap_or(23306);
    let db = env.get("MYSQL_DATABASE").cloned().unwrap_or_else(|| "dbstudio_test".into());
    let user = env.get("MYSQL_USER").cloned().unwrap_or_else(|| "dbstudio".into());
    let pass = env.get("MYSQL_PASSWORD").cloned().unwrap_or_default();

    let require = profile(DatabaseEngine::Mysql, "127.0.0.1", port, &db, &user, &pass, TlsMode::Require);
    let r = db_core::test_connection(&require)
        .await
        .expect("MySQL TLS require should connect");
    assert!(r.ok, "require result: {:?}", r);

    let ca = Command::new("docker")
        .args(["exec", "db-studio-mysql-test", "cat", "/var/lib/mysql/ca.pem"])
        .output()
        .expect("fetch mysql CA");
    assert!(ca.status.success(), "docker cat ca failed: {}", String::from_utf8_lossy(&ca.stderr));
    let ca_pem = String::from_utf8_lossy(&ca.stdout).to_string();
    assert!(ca_pem.contains("BEGIN CERTIFICATE"));

    let mut verify_ca = profile(
        DatabaseEngine::Mysql,
        "127.0.0.1",
        port,
        &db,
        &user,
        &pass,
        TlsMode::VerifyCa,
    );
    verify_ca.tls_ca_pem = Some(ca_pem);
    let r = db_core::test_connection(&verify_ca)
        .await
        .expect("MySQL VerifyCa with container CA should connect (hostname validation skipped)");
    assert!(r.ok, "verify-ca result: {:?}", r);
}

#[tokio::test]
async fn rejects_incomplete_client_cert_and_malformed_ca() {
    let env = env_map();
    let my_port = env.get("MYSQL_PORT").and_then(|v| v.parse().ok()).unwrap_or(23306);
    let db = env.get("MYSQL_DATABASE").cloned().unwrap_or_else(|| "dbstudio_test".into());
    let user = env.get("MYSQL_USER").cloned().unwrap_or_else(|| "dbstudio".into());
    let pass = env.get("MYSQL_PASSWORD").cloned().unwrap_or_default();

    let mut mysql_half = profile(DatabaseEngine::Mysql, "127.0.0.1", my_port, &db, &user, &pass, TlsMode::VerifyFull);
    mysql_half.tls_client_cert_pem = Some("-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----".into());
    let err = db_core::test_connection(&mysql_half).await.expect_err("half client cert must fail");
    assert!(err.to_string().contains("同时填写"), "unexpected err: {err}");

    let mut pg_bad_ca = profile(
        DatabaseEngine::Postgres,
        "127.0.0.1",
        env.get("DBSTUDIO_POSTGIS_PORT").and_then(|v| v.parse().ok()).unwrap_or(25432),
        env.get("DBSTUDIO_PG_DATABASE").map(|s| s.as_str()).unwrap_or("dbstudio_test"),
        env.get("DBSTUDIO_PG_USER").map(|s| s.as_str()).unwrap_or("dbstudio"),
        env.get("DBSTUDIO_PG_PASSWORD").map(|s| s.as_str()).unwrap_or(""),
        TlsMode::VerifyFull,
    );
    pg_bad_ca.tls_ca_pem = Some("not a pem certificate".into());
    let err = db_core::test_connection(&pg_bad_ca).await.expect_err("bad CA must fail");
    assert!(matches!(err, DbError::Connection(_)), "expected connection error, got {err:?}");
    assert!(err.to_string().contains("CA"), "unexpected err: {err}");
}

#[tokio::test]
async fn ssh_invalid_fingerprint_rejected_before_connecting() {
    let mut p = profile(DatabaseEngine::Postgres, "127.0.0.1", 5432, "postgres", "postgres", "", TlsMode::Disable);
    p.ssh = Some(SshTunnelConfig {
        enabled: true,
        host: "127.0.0.1".into(),
        port: 22,
        username: "root".into(),
        password: None,
        private_key_path: None,
        private_key: None,
        host_fingerprint: Some("not-a-fingerprint".into()),
        passphrase: None,
    });
    let err = db_core::ssh_tunnel::open_if_configured(&p)
        .await
        .err()
        .expect("invalid fingerprint must be rejected");
    assert!(err.to_string().contains("SHA256") || err.to_string().contains("MD5"), "unexpected err: {err}");
}

#[test]
fn security_fields_roundtrip_in_profile_json() {
    let mut p = profile(DatabaseEngine::Postgres, "127.0.0.1", 5432, "postgres", "postgres", "", TlsMode::VerifyFull);
    p.tls_ca_pem = Some("-----BEGIN CERTIFICATE-----ca-----END CERTIFICATE-----".into());
    p.tls_client_cert_pem = Some("-----BEGIN CERTIFICATE-----cert-----END CERTIFICATE-----".into());
    p.tls_client_key_pem = Some("-----BEGIN PRIVATE KEY-----key-----END PRIVATE KEY-----".into());
    p.tls_client_key_passphrase = Some("secret".into());
    p.ssh = Some(SshTunnelConfig {
        enabled: true,
        host: "bastion.example.com".into(),
        port: 2222,
        username: "deploy".into(),
        password: None,
        private_key_path: None,
        private_key: Some("-----BEGIN OPENSSH PRIVATE KEY-----\nabc\n-----END OPENSSH PRIVATE KEY-----".into()),
        host_fingerprint: Some("SHA256:abc123".into()),
        passphrase: Some("pp".into()),
    });
    let json = serde_json::to_string(&p).unwrap();
    let back: ConnectionProfile = serde_json::from_str(&json).unwrap();
    assert_eq!(back.tls_ca_pem, p.tls_ca_pem);
    assert_eq!(back.tls_client_cert_pem, p.tls_client_cert_pem);
    assert_eq!(back.tls_client_key_pem, p.tls_client_key_pem);
    assert_eq!(back.tls_client_key_passphrase, p.tls_client_key_passphrase);
    let ssh = back.ssh.expect("ssh roundtrip");
    assert_eq!(ssh.private_key, p.ssh.as_ref().unwrap().private_key);
    assert_eq!(ssh.host_fingerprint, p.ssh.as_ref().unwrap().host_fingerprint);
}
