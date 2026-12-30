//! PostgreSQL / PostGIS async adapter powered by `tokio-postgres`.

use std::sync::Arc;
use std::time::Instant;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::client::verify_server_cert_signed_by_trust_anchor;
use rustls::crypto::{verify_tls12_signature, verify_tls13_signature, WebPkiSupportedAlgorithms};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, RootCertStore, SignatureScheme};
use serde_json::{Map, Value};
use storage_core::{ConnectionProfile, TlsMode};
use tokio_postgres::{Client, NoTls};
use tokio_postgres_rustls::MakeRustlsConnect;

use crate::{ColumnInfo, DbError, QueryPreviewMeta, QueryResult, Result, TableInfo, PREVIEW_MAX_BYTES};

#[derive(Debug)]
struct AcceptAnyServerCert {
    supported: WebPkiSupportedAlgorithms,
}

impl ServerCertVerifier for AcceptAnyServerCert {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> std::result::Result<ServerCertVerified, rustls::Error> {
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

#[derive(Debug)]
struct VerifyCaOnlyServerCert {
    roots: Arc<RootCertStore>,
    supported: WebPkiSupportedAlgorithms,
}

impl ServerCertVerifier for VerifyCaOnlyServerCert {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        now: UnixTime,
    ) -> std::result::Result<ServerCertVerified, rustls::Error> {
        let parsed = rustls::server::ParsedCertificate::try_from(end_entity)?;
        verify_server_cert_signed_by_trust_anchor(
            &parsed,
            &self.roots,
            intermediates,
            now,
            self.supported.all,
        )?;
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

fn build_pg_tls_config(profile: &ConnectionProfile) -> Result<rustls::ClientConfig> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let provider = rustls::crypto::ring::default_provider();

    let mut roots = RootCertStore::empty();
    if let Some(ca) = profile.tls_ca_pem.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let mut parsed_any = false;
        for cert in rustls_pemfile::certs(&mut ca.as_bytes()) {
            let cert = cert.map_err(|e| DbError::Connection(format!("解析 PostgreSQL CA 证书失败：{e}")))?;
            roots
                .add(cert)
                .map_err(|e| DbError::Connection(format!("加载 PostgreSQL CA 证书失败：{e}")))?;
            parsed_any = true;
        }
        if !parsed_any {
            return Err(DbError::Connection("CA PEM 中未找到有效证书".into()));
        }
    } else {
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    }

    let cert_pem = profile.tls_client_cert_pem.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let key_pem = profile.tls_client_key_pem.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let builder = rustls::ClientConfig::builder().with_root_certificates(roots.clone());
    let mut config = match (cert_pem, key_pem) {
        (Some(cert), Some(key)) => {
            let certs: std::result::Result<Vec<_>, _> = rustls_pemfile::certs(&mut cert.as_bytes()).collect();
            let certs = certs.map_err(|e| DbError::Connection(format!("解析客户端证书失败：{e}")))?;
            if certs.is_empty() {
                return Err(DbError::Connection("客户端证书 PEM 为空或格式无效".into()));
            }
            let key = rustls_pemfile::private_key(&mut key.as_bytes())
                .map_err(|e| DbError::Connection(format!("解析客户端私钥失败：{e}")))?
                .ok_or_else(|| DbError::Connection("客户端私钥 PEM 为空或格式无效".into()))?;
            builder
                .with_client_auth_cert(certs, key)
                .map_err(|e| DbError::Connection(format!("加载客户端证书/私钥失败：{e}")))?
        }
        (None, None) => builder.with_no_client_auth(),
        _ => return Err(DbError::Connection("客户端证书与客户端私钥必须同时填写".into())),
    };

    match profile.tls_mode {
        TlsMode::Disable | TlsMode::VerifyFull => {}
        TlsMode::Require => {
            config
                .dangerous()
                .set_certificate_verifier(Arc::new(AcceptAnyServerCert {
                    supported: provider.signature_verification_algorithms,
                }));
        }
        TlsMode::VerifyCa => {
            config
                .dangerous()
                .set_certificate_verifier(Arc::new(VerifyCaOnlyServerCert {
                    roots: Arc::new(roots),
                    supported: provider.signature_verification_algorithms,
                }));
        }
    }
    Ok(config)
}

pub(crate) async fn connect_pg(profile: &ConnectionProfile) -> Result<Client> {
    let host = profile.host.as_deref().unwrap_or("127.0.0.1");
    let port = profile.port.unwrap_or(5432);
    let user = profile.user.as_deref().unwrap_or("postgres");
    let password = profile.password.as_deref().unwrap_or("");
    let dbname = profile.database.as_deref().unwrap_or("postgres");

    let mut cfg = tokio_postgres::Config::new();
    cfg.host(host)
        .port(port)
        .user(user)
        .password(password)
        .dbname(dbname)
        .connect_timeout(std::time::Duration::from_secs(15));
    if profile.tls_mode != TlsMode::Disable {
        cfg.ssl_mode(tokio_postgres::config::SslMode::Require);
    }

    if profile.tls_mode == TlsMode::Disable {
        let (client, connection) = cfg.connect(NoTls).await?;
        tokio::spawn(async move {
            if let Err(err) = connection.await {
                eprintln!("[db-core/pg] connection closed: {err}");
            }
        });
        return Ok(client);
    }

    let tls_config = build_pg_tls_config(profile)?;
    let (client, connection) = cfg
        .connect(MakeRustlsConnect::new(tls_config))
        .await
        .map_err(|e| DbError::Connection(format!("PostgreSQL TLS 连接失败：{e}")))?;
    tokio::spawn(async move {
        if let Err(err) = connection.await {
            eprintln!("[db-core/pg] TLS connection closed: {err}");
        }
    });
    Ok(client)
}

pub async fn postgres_version(profile: &ConnectionProfile) -> Result<String> {
    let client = connect_pg(profile).await?;
    let row = client.query_one("SELECT version()", &[]).await?;
    let ver: String = row.get(0);
    Ok(ver)
}

pub async fn list_schemas(profile: &ConnectionProfile) -> Result<Vec<String>> {
    let client = connect_pg(profile).await?;
    let rows = client
        .query(
            "SELECT nspname FROM pg_catalog.pg_namespace \
             WHERE nspname NOT LIKE 'pg_%' AND nspname <> 'information_schema' \
             ORDER BY nspname",
            &[],
        )
        .await?;
    Ok(rows.into_iter().map(|r| r.get::<_, String>(0)).collect())
}

// GP6+ exposes the complete clause. GP4/5 only have the ordered attrnums
// array. Fetch all policies in one round-trip rather than one per table.
async fn greenplum_policies(client: &Client, schema: &str) -> std::collections::HashMap<String, String> {
    let modern = "SELECT c.relname::text, pg_catalog.pg_get_table_distributedby(c.oid) \
                  FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace \
                  WHERE n.nspname=$1 AND c.relkind='r'";
    if let Ok(rows) = client.query(modern, &[&schema]).await {
        return rows.into_iter().filter_map(|r| {
            let clause = r.try_get::<_, String>(1).ok()?;
            let clause = clause.trim().trim_end_matches(';');
            if !clause.starts_with("DISTRIBUTED ") || clause == "DISTRIBUTED BY ()" { return None; }
            Some((r.get(0), clause.into()))
        }).collect();
    }
    // Avoid LATERAL, WITH ORDINALITY and correlated series on legacy GP.
    let legacy = "SELECT c.relname::text, p.attrnums, a.attnum, a.attname::text \
                  FROM pg_catalog.gp_distribution_policy p JOIN pg_catalog.pg_class c ON c.oid=p.localoid \
                  JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace \
                  LEFT JOIN pg_catalog.pg_attribute a ON a.attrelid=c.oid AND a.attnum=ANY(p.attrnums) AND NOT a.attisdropped \
                  WHERE n.nspname=$1 AND c.relkind='r'";
    let Ok(rows) = client.query(legacy, &[&schema]).await else {
        return Default::default();
    };
    let mut policies = std::collections::HashMap::new();
    for row in rows {
        let Ok(keys) = row.try_get::<_, Option<Vec<i16>>>(1) else { continue };
        let (_, names) = policies.entry(row.get::<_, String>(0))
            .or_insert_with(|| (keys.unwrap_or_default(), std::collections::HashMap::new()));
        if let Some(num) = row.get::<_, Option<i16>>(2) {
            names.insert(num, row.get::<_, String>(3));
        }
    }
    policies.into_iter().filter_map(|(name, (keys, names))| {
        Some((name, legacy_distribution(&keys, &names)?))
    }).collect()
}

fn legacy_distribution(keys: &[i16], names: &std::collections::HashMap<i16, String>) -> Option<String> {
    if keys.is_empty() {
        return Some("DISTRIBUTED RANDOMLY".into());
    }
    let columns = keys.iter().map(|k| {
        names.get(k).map(|name| format!("\"{}\"", name.replace('"', "\"\"")))
    }).collect::<Option<Vec<_>>>()?;
    Some(format!("DISTRIBUTED BY ({})", columns.join(", ")))
}

#[test]
fn greenplum_legacy_keys_preserve_order_and_unknowns() {
    let names = [(1, "a".into()), (2, "b\"c".into())].into_iter().collect();
    assert_eq!(legacy_distribution(&[2, 1], &names).unwrap(), "DISTRIBUTED BY (\"b\"\"c\", \"a\")");
    assert_eq!(legacy_distribution(&[], &names).unwrap(), "DISTRIBUTED RANDOMLY");
    assert_eq!(legacy_distribution(&[3], &names), None);
}

pub async fn list_tables(
    profile: &ConnectionProfile,
    schema: &str,
    limit: usize,
) -> Result<Vec<TableInfo>> {
    let client = connect_pg(profile).await?;
    // Use pg_catalog instead of information_schema.tables so huge schemas
    // (10,000+ tables/partitions) return in milliseconds rather than stalling
    // on per-row privilege expansion.
    let rows = client
        .query(
            "SELECT c.relname AS table_name, \
                    CASE WHEN c.relkind IN ('v', 'm') THEN 'VIEW' ELSE 'BASE TABLE' END AS table_type \
             FROM pg_catalog.pg_class AS c \
             JOIN pg_catalog.pg_namespace AS n ON n.oid = c.relnamespace \
             WHERE n.nspname = $1 AND c.relkind IN ('r', 'p', 'v', 'm', 'f') \
               AND NOT pg_catalog.pg_is_other_temp_schema(n.oid) \
             ORDER BY c.relkind IN ('v', 'm'), c.relname \
             LIMIT $2",
            &[&schema, &(limit as i64)],
        )
        .await?;
    let mut policies = if profile.engine == storage_core::DatabaseEngine::Greenplum {
        greenplum_policies(&client, schema).await
    } else {
        Default::default()
    };
    Ok(rows
        .into_iter()
        .map(|r| {
            let ttype: String = r.get(1);
            TableInfo {
                schema: schema.to_string(),
                name: r.get(0),
                table_type: if ttype.contains("VIEW") {
                    "view".into()
                } else {
                    "table".into()
                },
                estimated_rows: None,
                geometry_columns: Vec::new(),
                distribution: policies.remove(r.get::<_, &str>(0)),
                time_series_kind: None,
                stable_name: None,
            }
        })
        .collect())
}

/// Searches tables/views in a schema directly inside PostgreSQL using
/// case-insensitive `ILIKE` on `pg_catalog.pg_class`, ranking exact matches
/// first, then prefix matches, then substring matches.
pub async fn search_tables(
    profile: &ConnectionProfile,
    schema: &str,
    keyword: &str,
    limit: usize,
) -> Result<Vec<TableInfo>> {
    let trimmed = keyword.trim();
    if trimmed.is_empty() {
        return list_tables(profile, schema, limit).await;
    }
    let escaped = trimmed
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_");
    let contains_pattern = format!("%{escaped}%");
    let prefix_pattern = format!("{escaped}%");
    let client = connect_pg(profile).await?;
    let rows = client
        .query(
            "SELECT c.relname AS table_name, \
                    CASE WHEN c.relkind IN ('v', 'm') THEN 'VIEW' ELSE 'BASE TABLE' END AS table_type \
             FROM pg_catalog.pg_class AS c \
             JOIN pg_catalog.pg_namespace AS n ON n.oid = c.relnamespace \
             WHERE n.nspname = $1 \
               AND c.relkind IN ('r', 'p', 'v', 'm', 'f') \
               AND NOT pg_catalog.pg_is_other_temp_schema(n.oid) \
               AND c.relname ILIKE $2 ESCAPE '\\' \
             ORDER BY \
               CASE \
                 WHEN lower(c.relname) = lower($3) THEN 0 \
                 WHEN c.relname ILIKE $4 ESCAPE '\\' THEN 1 \
                 ELSE 2 \
               END, \
               c.relname \
             LIMIT $5",
            &[&schema, &contains_pattern, &trimmed, &prefix_pattern, &(limit.max(1) as i64)],
        )
        .await?;
    let mut policies = if profile.engine == storage_core::DatabaseEngine::Greenplum {
        greenplum_policies(&client, schema).await
    } else {
        Default::default()
    };
    Ok(rows
        .into_iter()
        .map(|r| {
            let ttype: String = r.get(1);
            TableInfo {
                schema: schema.to_string(),
                name: r.get(0),
                table_type: if ttype.contains("VIEW") {
                    "view".into()
                } else {
                    "table".into()
                },
                estimated_rows: None,
                geometry_columns: Vec::new(),
                distribution: policies.remove(r.get::<_, &str>(0)),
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
    let client = connect_pg(profile).await?;
    let pk_rows = client
        .query(
            "SELECT a.attname \
             FROM pg_index i \
             JOIN pg_class c ON c.oid = i.indrelid \
             JOIN pg_namespace n ON n.oid = c.relnamespace \
             JOIN pg_attribute a ON a.attrelid = c.oid AND a.attnum = ANY(i.indkey) \
             WHERE i.indisprimary AND n.nspname = $1 AND c.relname = $2",
            &[&schema, &table],
        )
        .await?;
    let pk_cols: std::collections::HashSet<String> =
        pk_rows.into_iter().map(|r| r.get::<_, String>(0)).collect();

    let rows = client
        .query(
            "SELECT column_name, CASE WHEN udt_name = 'vector' THEN \
                COALESCE((SELECT pg_catalog.format_type(a.atttypid,a.atttypmod) \
                    FROM pg_catalog.pg_attribute a JOIN pg_catalog.pg_class c ON c.oid=a.attrelid \
                    JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace \
                    WHERE n.nspname=$1 AND c.relname=$2 AND a.attname=columns.column_name), 'vector') \
                ELSE data_type END, is_nullable, column_default \
             FROM information_schema.columns \
             WHERE table_schema = $1 AND table_name = $2 \
             ORDER BY ordinal_position",
            &[&schema, &table],
        )
        .await?;
    Ok(rows
        .into_iter()
        .map(|r| {
            let name: String = r.get(0);
            let nullable: String = r.get(2);
            let primary_key = pk_cols.contains(&name);
            ColumnInfo {
                name,
                data_type: r.get(1),
                nullable: nullable == "YES",
                primary_key,
                default_value: r.get(3),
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
    let client = connect_pg(profile).await?;
    // Use PostgreSQL simple query protocol so ALL column types—including PostGIS
    // `geometry`/`geography` (EWKB hex), `numeric`, `timestamp`, `uuid`, arrays,
    // and custom types—are returned cleanly in text format instead of failing
    // binary `String::from_sql` type checks.
    use futures_util::{pin_mut,TryStreamExt};
    let messages = client.simple_query_raw(trimmed).await?;
    pin_mut!(messages);

    let mut columns: Vec<String> = Vec::new();
    let mut out_rows = Vec::new();
    let mut total_bytes = 0usize;
    let mut omitted_rows = 0usize;
    let mut last_affected: Option<u64> = None;

    // For multi-statement SQL, keep the last result set that returned rows so
    // a later statement never inherits an earlier statement's column names.
    let mut cur_columns: Vec<String> = Vec::new();
    let mut cur_rows = Vec::new();
    let mut cur_bytes = 0usize;
    let mut cur_omitted = 0usize;

    while let Some(msg) = messages.try_next().await? {
        match msg {
            tokio_postgres::SimpleQueryMessage::Row(row) => {
                if cur_columns.is_empty() {
                    cur_columns = crate::unique_columns(
                        row.columns().iter().map(|c| c.name().to_string()).collect(),
                    );
                }
                if cur_rows.len() >= max_rows || cur_bytes >= max_bytes || cur_omitted > 0 {
                    cur_omitted += 1;
                    continue;
                }
                let mut obj = Map::with_capacity(cur_columns.len());
                let before = cur_bytes;
                for (i, col_name) in cur_columns.iter().enumerate() {
                    let val = match row.get(i) {
                        Some(text) => {
                            if text.len() > max_bytes.saturating_sub(cur_bytes) {
                                cur_bytes = before;
                                cur_omitted += 1;
                                break;
                            }
                            cur_bytes += text.len() + col_name.len() + 3;
                            Value::String(text.to_string())
                        }
                        None => {
                            cur_bytes += col_name.len() + 7;
                            Value::Null
                        }
                    };
                    obj.insert(col_name.clone(), val);
                }
                if cur_omitted == 0 {
                    if cur_bytes > max_bytes { cur_bytes = before; cur_omitted += 1; }
                    else {cur_rows.push(obj);}
                }
            }
            tokio_postgres::SimpleQueryMessage::CommandComplete(n) => {
                last_affected = Some(n);
                if !cur_columns.is_empty() || !cur_rows.is_empty() {
                    columns = std::mem::take(&mut cur_columns);
                    out_rows = std::mem::take(&mut cur_rows);
                    total_bytes = cur_bytes;
                    omitted_rows = cur_omitted;
                    cur_bytes = 0;
                    cur_omitted = 0;
                }
            }
            _ => {}
        }
    }
    if !cur_columns.is_empty() || !cur_rows.is_empty() {
        columns = cur_columns;
        out_rows = cur_rows;
        total_bytes = cur_bytes;
        omitted_rows = cur_omitted;
    }

    if columns.is_empty() {
        if let Some(affected) = last_affected {
            columns.push("affected_rows".into());
            let mut m = Map::new();
            m.insert("affected_rows".into(), Value::from(affected));
            out_rows.push(m);
        }
    }

    // The simple protocol deliberately returns text and column names only.
    // Describe a potential vector query without executing it a second time.
    let mut vector_columns = Vec::new();
    if profile.engine == storage_core::DatabaseEngine::Postgres
        && out_rows.iter().any(|r| r.values().any(|v| v.as_str().is_some_and(|s| s.starts_with('['))))
    {
        if let Ok(statement) = client.prepare(trimmed).await {
            for (column, name) in statement.columns().iter().zip(&columns) {
                if column.type_().name() == "vector" {
                    vector_columns.push(name.clone());
                }
            }
        }
    }
    Ok(QueryResult {
        vector_columns,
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
