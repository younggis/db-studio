//! MySQL / MariaDB async adapter powered by `mysql_async`.

use std::sync::Arc;
use std::time::Instant;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::client::verify_server_cert_signed_by_trust_anchor;
use rustls::crypto::{verify_tls12_signature, verify_tls13_signature, WebPkiSupportedAlgorithms};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, RootCertStore, SignatureScheme};
use mysql_async::prelude::*;
use mysql_async::{ClientIdentity, Conn, OptsBuilder, Pool, SslOpts, Value as MyVal};
use serde_json::{Map, Number, Value};
use storage_core::ConnectionProfile;

use crate::{ColumnInfo, DbError, QueryPreviewMeta, QueryResult, Result, TableInfo, PREVIEW_MAX_BYTES};

#[derive(Debug)]
struct MysqlCaOnlyVerifier {
    roots: Arc<RootCertStore>,
    supported: WebPkiSupportedAlgorithms,
}

impl ServerCertVerifier for MysqlCaOnlyVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        now: UnixTime,
    ) -> std::result::Result<ServerCertVerified, rustls::Error> {
        let parsed = rustls::server::ParsedCertificate::try_from(end_entity)?;
        verify_server_cert_signed_by_trust_anchor(&parsed, &self.roots, intermediates, now, self.supported.all)?;
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(message, cert, dss, &self.supported)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(message, cert, dss, &self.supported)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.supported.supported_schemes()
    }
}

/// mysql_async 0.34's rustls adapter fails to recognize rustls 0.23's NotValidForName
/// error text when skip-domain-validation is requested. For VerifyCa we therefore do an
/// explicit CA-only TLS preflight with rustls, then let mysql_async encrypt the session.
async fn verify_mysql_ca_preflight(profile: &ConnectionProfile, host: &str, port: u16) -> Result<()> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let provider = rustls::crypto::ring::default_provider();
    let mut roots = RootCertStore::empty();
    if let Some(ca) = profile.tls_ca_pem.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let mut count = 0usize;
        for cert in rustls_pemfile::certs(&mut ca.as_bytes()) {
            let cert = cert.map_err(|e| DbError::Connection(format!("解析 MySQL CA 证书失败：{e}")))?;
            roots
                .add(cert)
                .map_err(|e| DbError::Connection(format!("加载 MySQL CA 证书失败：{e}")))?;
            count += 1;
        }
        if count == 0 {
            return Err(DbError::Connection("MySQL CA PEM 中未找到有效证书".into()));
        }
    } else {
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    }

    let builder = rustls::ClientConfig::builder().with_root_certificates(roots.clone());
    let cert = profile.tls_client_cert_pem.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let key = profile.tls_client_key_pem.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let mut tls_cfg = match (cert, key) {
        (Some(cert), Some(key)) => {
            let certs: std::result::Result<Vec<_>, _> = rustls_pemfile::certs(&mut cert.as_bytes()).collect();
            let certs = certs.map_err(|e| DbError::Connection(format!("解析 MySQL 客户端证书失败：{e}")))?;
            if certs.is_empty() {
                return Err(DbError::Connection("MySQL 客户端证书 PEM 无效".into()));
            }
            let key = rustls_pemfile::private_key(&mut key.as_bytes())
                .map_err(|e| DbError::Connection(format!("解析 MySQL 客户端私钥失败：{e}")))?
                .ok_or_else(|| DbError::Connection("MySQL 客户端私钥 PEM 无效".into()))?;
            builder
                .with_client_auth_cert(certs, key)
                .map_err(|e| DbError::Connection(format!("加载 MySQL 客户端证书失败：{e}")))?
        }
        (None, None) => builder.with_no_client_auth(),
        _ => return Err(DbError::Connection("MySQL 客户端证书与私钥必须同时填写".into())),
    };
    tls_cfg
        .dangerous()
        .set_certificate_verifier(Arc::new(MysqlCaOnlyVerifier {
            roots: Arc::new(roots),
            supported: provider.signature_verification_algorithms,
        }));
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let connector = tokio_rustls::TlsConnector::from(Arc::new(tls_cfg));
    let mut stream = tokio::net::TcpStream::connect((host, port))
        .await
        .map_err(|e| DbError::Connection(format!("MySQL CA 校验连接 {host}:{port} 失败：{e}")))?;
    // MySQL starts with a plaintext server greeting packet; the client then sends
    // a 32-byte SSLRequest packet (sequence id = 1) before upgrading the socket to TLS.
    let mut hdr = [0u8; 4];
    stream
        .read_exact(&mut hdr)
        .await
        .map_err(|e| DbError::Connection(format!("读取 MySQL 握手包失败：{e}")))?;
    let greeting_len = (hdr[0] as usize) | ((hdr[1] as usize) << 8) | ((hdr[2] as usize) << 16);
    if greeting_len < 10 || greeting_len > 4096 {
        return Err(DbError::Connection("MySQL 握手包长度异常".into()));
    }
    let mut greeting = vec![0u8; greeting_len];
    stream
        .read_exact(&mut greeting)
        .await
        .map_err(|e| DbError::Connection(format!("读取 MySQL 握手内容失败：{e}")))?;
    let mut ssl_req = [0u8; 4 + 32];
    ssl_req[0] = 32;
    ssl_req[3] = 1; // sequence id
    let client_flags: u32 = 0x0008_AA05; // PROTOCOL_41|SSL|SECURE_CONNECTION|PLUGIN_AUTH|LONG_PASSWORD|LONG_FLAG|TRANSACTIONS
    ssl_req[4..8].copy_from_slice(&client_flags.to_le_bytes());
    ssl_req[8..12].copy_from_slice(&16_777_216u32.to_le_bytes());
    ssl_req[12] = 45; // utf8mb4_general_ci
    stream
        .write_all(&ssl_req)
        .await
        .map_err(|e| DbError::Connection(format!("发送 MySQL SSLRequest 失败：{e}")))?;
    stream
        .flush()
        .await
        .map_err(|e| DbError::Connection(format!("发送 MySQL SSLRequest 失败：{e}")))?;
    let server_name = ServerName::try_from(host.to_string())
        .or_else(|_| ServerName::try_from("localhost".to_string()))
        .map_err(|e| DbError::Connection(format!("MySQL TLS 主机名无效：{e}")))?;
    connector
        .connect(server_name, stream)
        .await
        .map_err(|e| DbError::Connection(format!("MySQL CA 证书校验失败：{e}")))?;
    Ok(())
}

pub(crate) async fn connect_mysql(profile: &ConnectionProfile) -> Result<(Pool, Conn)> {
    let host = profile.host.as_deref().unwrap_or("127.0.0.1");
    let port = profile.port.or(profile.engine.default_port()).unwrap_or(3306);
    let user = profile.user.as_deref().unwrap_or("root");
    let pass = profile.password.as_deref().unwrap_or("");
    let db = profile.database.as_deref().unwrap_or("");

    let mut opts = OptsBuilder::default()
        .ip_or_hostname(host)
        .tcp_port(port)
        .user(Some(user))
        .pass(Some(pass));
    if !db.is_empty() {
        opts = opts.db_name(Some(db));
    }

    if profile.tls_mode != storage_core::TlsMode::Disable {
        let mut ssl = SslOpts::default();
        match profile.tls_mode {
            storage_core::TlsMode::Disable | storage_core::TlsMode::VerifyFull => {}
            storage_core::TlsMode::Require => {
                ssl = ssl
                    .with_danger_accept_invalid_certs(true)
                    .with_danger_skip_domain_validation(true);
            }
            storage_core::TlsMode::VerifyCa => {
                verify_mysql_ca_preflight(profile, host, port).await?;
                ssl = ssl
                    .with_danger_accept_invalid_certs(true)
                    .with_danger_skip_domain_validation(true);
            }
        }
        if let Some(ca) = profile.tls_ca_pem.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            if !ca.contains("-----BEGIN CERTIFICATE-----") {
                return Err(DbError::Connection("MySQL CA PEM 格式无效".into()));
            }
            ssl = ssl.with_root_certs(vec![ca.as_bytes().to_vec().into()]);
        }
        let cert = profile.tls_client_cert_pem.as_deref().map(str::trim).filter(|s| !s.is_empty());
        let key = profile.tls_client_key_pem.as_deref().map(str::trim).filter(|s| !s.is_empty());
        match (cert, key) {
            (Some(cert), Some(key)) => {
                ssl = ssl.with_client_identity(Some(ClientIdentity::new(
                    cert.as_bytes().to_vec().into(),
                    key.as_bytes().to_vec().into(),
                )));
            }
            (None, None) => {}
            _ => return Err(DbError::Connection("MySQL 客户端证书与私钥必须同时填写".into())),
        }
        opts = opts.ssl_opts(Some(ssl));
    }

    let pool = Pool::new(opts);
    let conn = pool
        .get_conn()
        .await
        .map_err(|e| DbError::Connection(format!("MySQL connect failed: {e}")))?;
    Ok((pool, conn))
}

fn format_fraction_us(us: u32) -> String {
    if us == 0 {
        return String::new();
    }
    let s = format!("{us:06}");
    let trimmed = s.trim_end_matches('0');
    format!(".{trimmed}")
}

pub(crate) fn mysql_val_to_json(v: MyVal) -> Value {
    match v {
        MyVal::NULL => Value::Null,
        MyVal::Bytes(b) => match String::from_utf8(b) {
            Ok(s) => Value::String(s),
            Err(e) => {
                let raw = e.into_bytes();
                if raw.len() <= 16 * 1024 * 1024 {
                    let mut h = String::with_capacity(2 + raw.len() * 2);
                    h.push_str("0x");
                    for byte in &raw {
                        use std::fmt::Write;
                        let _ = write!(&mut h, "{byte:02x}");
                    }
                    Value::String(h)
                } else {
                    Value::String(format!("<BLOB {} bytes>", raw.len()))
                }
            }
        },
        MyVal::Int(i) => Value::from(i),
        MyVal::UInt(u) => Value::from(u),
        MyVal::Float(f) => Number::from_f64(f as f64).map(Value::Number).unwrap_or(Value::Null),
        MyVal::Double(d) => Number::from_f64(d).map(Value::Number).unwrap_or(Value::Null),
        MyVal::Date(y, m, d, h, min, s, us) => {
            if h == 0 && min == 0 && s == 0 && us == 0 {
                Value::String(format!("{y:04}-{m:02}-{d:02}"))
            } else {
                let frac = format_fraction_us(us);
                Value::String(format!("{y:04}-{m:02}-{d:02} {h:02}:{min:02}:{s:02}{frac}"))
            }
        }
        MyVal::Time(neg, days, h, min, s, us) => {
            let sign = if neg { "-" } else { "" };
            let frac = format_fraction_us(us);
            Value::String(format!("{sign}{}:{min:02}:{s:02}{frac}", days * 24 + h as u32))
        }
    }
}

pub async fn mysql_version(profile: &ConnectionProfile) -> Result<String> {
    let (pool, mut conn) = connect_mysql(profile).await?;
    let ver: Option<String> = conn
        .query_first("SELECT VERSION()")
        .await
        .map_err(|e| DbError::Query(e.to_string()))?;
    drop(conn);
    let _ = pool.disconnect().await;
    Ok(ver.unwrap_or_else(|| "MySQL".into()))
}

pub async fn list_schemas(profile: &ConnectionProfile) -> Result<Vec<String>> {
    let (pool, mut conn) = connect_mysql(profile).await?;
    let rows: Vec<String> = conn
        .query("SELECT SCHEMA_NAME FROM INFORMATION_SCHEMA.SCHEMATA ORDER BY SCHEMA_NAME")
        .await
        .map_err(|e| DbError::Query(e.to_string()))?;
    drop(conn);
    let _ = pool.disconnect().await;
    Ok(rows)
}

pub async fn list_tables(
    profile: &ConnectionProfile,
    schema: &str,
    limit: usize,
) -> Result<Vec<TableInfo>> {
    let (pool, mut conn) = connect_mysql(profile).await?;
    let rows: Vec<(String, String, Option<i64>)> = conn
        .exec(
            "SELECT TABLE_NAME, TABLE_TYPE, TABLE_ROWS FROM INFORMATION_SCHEMA.TABLES \
             WHERE TABLE_SCHEMA = ? ORDER BY TABLE_TYPE, TABLE_NAME LIMIT ?",
            (schema, limit as u64),
        )
        .await
        .map_err(|e| DbError::Query(e.to_string()))?;
    drop(conn);
    let _ = pool.disconnect().await;
    Ok(rows
        .into_iter()
        .map(|(name, ttype, est)| TableInfo {
            schema: schema.to_string(),
            name,
            table_type: if ttype.contains("VIEW") { "view".into() } else { "table".into() },
            estimated_rows: est,
            geometry_columns: Vec::new(),
            distribution: None,
            time_series_kind: None,
            stable_name: None,
        })
        .collect())
}

pub async fn list_columns(
    profile: &ConnectionProfile,
    schema: &str,
    table: &str,
) -> Result<Vec<ColumnInfo>> {
    let (pool, mut conn) = connect_mysql(profile).await?;
    let rows: Vec<(String, String, String, String, Option<String>)> = conn
        .exec(
            "SELECT COLUMN_NAME, DATA_TYPE, IS_NULLABLE, COLUMN_KEY, COLUMN_DEFAULT \
             FROM INFORMATION_SCHEMA.COLUMNS \
             WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ? ORDER BY ORDINAL_POSITION",
            (schema, table),
        )
        .await
        .map_err(|e| DbError::Query(e.to_string()))?;
    drop(conn);
    let _ = pool.disconnect().await;
    Ok(rows
        .into_iter()
        .map(|(name, data_type, nullable, key, default_value)| ColumnInfo {
            name,
            data_type,
            nullable: nullable == "YES",
            primary_key: key == "PRI",
            default_value,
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

pub(crate) async fn execute_query_inner(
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
    let (pool, mut conn) = connect_mysql(profile).await?;
    let mut result = conn
        .query_iter(trimmed)
        .await
        .map_err(|e| DbError::Query(e.to_string()))?;
    let columns: Vec<String> = crate::unique_columns(
        result
            .columns()
            .as_ref()
            .map(|cols| cols.iter().map(|c| c.name_str().to_string()).collect())
            .unwrap_or_default(),
    );

    let mut out_rows = Vec::with_capacity(max_rows.min(1024));
    let mut total_bytes = 0usize;
    let mut omitted_rows = 0usize;
    while let Some(mut row) = result.next().await.map_err(|e|DbError::Query(e.to_string()))? {
        if out_rows.len() >= max_rows || total_bytes >= max_bytes || omitted_rows > 0 {
            omitted_rows += 1;
            continue;
        }
        let before = total_bytes;
        let mut obj = Map::with_capacity(columns.len());
        for (i, col) in columns.iter().enumerate() {
            let val = row.take::<MyVal, _>(i).map(mysql_val_to_json).unwrap_or(Value::Null);
            total_bytes += val.as_str().map_or_else(||val.to_string().len(), |s|s.len()+2) + col.len() + 3;
            if total_bytes > max_bytes {
                total_bytes = before;
                omitted_rows += 1;
                break;
            }
            obj.insert(col.clone(), val);
        }
        if omitted_rows == 0 {out_rows.push(obj);}
    }
    drop(result);
    drop(conn);
    let _ = pool.disconnect().await;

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
mod tests {
    use super::*;

    #[test]
    fn mysql_date_and_time_preserve_subsecond_precision() {
        assert_eq!(
            mysql_val_to_json(MyVal::Date(2026, 12, 21, 0, 0, 0, 0)),
            Value::String("2026-12-21".into())
        );
        assert_eq!(
            mysql_val_to_json(MyVal::Date(2026, 12, 21, 17, 13, 2, 0)),
            Value::String("2026-12-21 17:13:02".into())
        );
        assert_eq!(
            mysql_val_to_json(MyVal::Date(2026, 12, 21, 17, 13, 2, 456000)),
            Value::String("2026-12-21 17:13:02.456".into())
        );
        assert_eq!(
            mysql_val_to_json(MyVal::Date(2026, 12, 21, 17, 13, 2, 123456)),
            Value::String("2026-12-21 17:13:02.123456".into())
        );
        assert_eq!(
            mysql_val_to_json(MyVal::Time(true, 1, 2, 3, 4, 50000)),
            Value::String("-26:03:04.05".into())
        );
    }
}
