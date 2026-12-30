//! Pure Rust async Redis RESP2 driver over `tokio` + `tokio_rustls`.
//!
//! Features:
//! - Stateful incremental byte-framed RESP2 reader/writer (chunk-safe, binary-safe, max depth 64)
//! - URI parsing (`redis://` / `rediss://`) with percent-decoding & empty-username legacy `AUTH`
//! - TLS (`Disable` / `Require` / `VerifyCa` / `VerifyFull`) preserving original host SNI across SSH tunnels
//! - Quote-aware command tokenizer (`\r\n`/LF newline-delimited, line-start comments)
//! - Single-socket batch execution (`execute_batch`) preserving `SELECT <db>` state
//! - Command safety classification (`classify_redis_command_risk`)
//! - Non-blocking `SCAN` key browsing with pipelined `TYPE` & bounded `HSCAN`/`SSCAN`/`ZRANGE`/`XRANGE`

use std::collections::{BTreeMap, HashSet};
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::client::verify_server_cert_signed_by_trust_anchor;
use rustls::crypto::{verify_tls12_signature, verify_tls13_signature, WebPkiSupportedAlgorithms};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, RootCertStore, SignatureScheme};
use serde_json::{Map, Value};
use storage_core::{ConnectionProfile, TlsMode};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;

use crate::monitor::ActiveSession;
use crate::{
    ssh_tunnel, ColumnInfo, DbError, QueryPreviewMeta, QueryResult, Result, TableInfo,
    PREVIEW_MAX_BYTES,
};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const IO_TIMEOUT: Duration = Duration::from_secs(120);
const MAX_RESP_DEPTH: usize = 64;
const MAX_BULK_BYTES: usize = 512 * 1024 * 1024;
const SCAN_COUNT: usize = 200;
const MAX_SCAN_ROUNDS: usize = 5_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RedisCommandRisk {
    ReadOnly,
    Write,
    Destructive,
}

#[derive(Debug, Clone)]
pub struct RedisBatchItem {
    pub command: String,
    pub result: std::result::Result<QueryResult, String>,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RespValue {
    SimpleString(String),
    Error(String),
    Integer(i64),
    BulkString(Option<Vec<u8>>),
    Array(Option<Vec<RespValue>>),
}

impl RespValue {
    fn as_lossy_string(&self) -> Option<String> {
        match self {
            RespValue::SimpleString(s) => Some(s.clone()),
            RespValue::Integer(n) => Some(n.to_string()),
            RespValue::BulkString(Some(b)) => Some(String::from_utf8_lossy(b).into_owned()),
            RespValue::BulkString(None) | RespValue::Array(None) => None,
            RespValue::Error(e) => Some(e.clone()),
            RespValue::Array(Some(arr)) => Some(
                Value::Array(arr.iter().map(resp_scalar_to_json).collect()).to_string(),
            ),
        }
    }

    fn as_i64(&self) -> Option<i64> {
        match self {
            RespValue::Integer(n) => Some(*n),
            RespValue::BulkString(Some(b)) => std::str::from_utf8(b).ok()?.trim().parse().ok(),
            RespValue::SimpleString(s) => s.trim().parse().ok(),
            _ => None,
        }
    }
}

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

fn build_tls_config(profile: &ConnectionProfile, effective_mode: TlsMode) -> Result<rustls::ClientConfig> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let provider = rustls::crypto::ring::default_provider();

    let mut roots = RootCertStore::empty();
    if let Some(ca) = profile.tls_ca_pem.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let mut parsed_any = false;
        for cert in rustls_pemfile::certs(&mut ca.as_bytes()) {
            let cert = cert.map_err(|e| DbError::Connection(format!("解析 Redis CA 证书失败：{e}")))?;
            roots
                .add(cert)
                .map_err(|e| DbError::Connection(format!("加载 Redis CA 证书失败：{e}")))?;
            parsed_any = true;
        }
        if !parsed_any {
            return Err(DbError::Connection("Redis CA PEM 中未找到有效证书".into()));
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
            let certs = certs.map_err(|e| DbError::Connection(format!("解析 Redis 客户端证书失败：{e}")))?;
            if certs.is_empty() {
                return Err(DbError::Connection("Redis 客户端证书 PEM 为空或格式无效".into()));
            }
            let key = rustls_pemfile::private_key(&mut key.as_bytes())
                .map_err(|e| DbError::Connection(format!("解析 Redis 客户端私钥失败：{e}")))?
                .ok_or_else(|| DbError::Connection("Redis 客户端私钥 PEM 为空或格式无效".into()))?;
            builder
                .with_client_auth_cert(certs, key)
                .map_err(|e| DbError::Connection(format!("加载 Redis 客户端证书/私钥失败：{e}")))?
        }
        (None, None) => builder.with_no_client_auth(),
        _ => return Err(DbError::Connection("Redis 客户端证书与私钥必须同时填写".into())),
    };

    match effective_mode {
        TlsMode::Disable => {}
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
        TlsMode::VerifyFull => {}
    }
    Ok(config)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ParsedRedisUri {
    pub tls: bool,
    pub host: String,
    pub port: Option<u16>,
    pub user: Option<String>,
    pub password: Option<String>,
    pub database: Option<u32>,
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (
                (bytes[i + 1] as char).to_digit(16),
                (bytes[i + 2] as char).to_digit(16),
            ) {
                out.push(((hi << 4) | lo) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub(crate) fn parse_db_index(raw: &str) -> Result<u32> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(0);
    }
    let digits = if trimmed.len() >= 2 && trimmed[..2].eq_ignore_ascii_case("db") {
        &trimmed[2..]
    } else {
        trimmed
    };
    digits
        .parse::<u32>()
        .map_err(|_| DbError::Connection(format!("无效的 Redis 数据库索引：{raw}")))
}

pub(crate) fn parse_redis_uri(raw_uri: &str) -> Result<ParsedRedisUri> {
    let trimmed = raw_uri.trim();
    let lower = trimmed.to_ascii_lowercase();
    let (tls, rest) = if lower.starts_with("rediss://") {
        (true, &trimmed[9..])
    } else if lower.starts_with("redis://") {
        (false, &trimmed[8..])
    } else {
        return Err(DbError::Connection(
            "Redis URI 必须以 redis:// 或 rediss:// 开头".into(),
        ));
    };

    let (before_query, query) = rest.split_once('?').unwrap_or((rest, ""));
    let (authority, path_part) = before_query.split_once('/').unwrap_or((before_query, ""));
    if authority.is_empty() {
        return Err(DbError::Connection("Redis URI 缺少主机地址".into()));
    }

    let (userinfo, hostport) = match authority.rfind('@') {
        Some(idx) => (Some(&authority[..idx]), &authority[idx + 1..]),
        None => (None, authority),
    };

    let (user, password) = match userinfo {
        Some(info) => {
            if let Some((u, p)) = info.split_once(':') {
                let decoded_u = percent_decode(u);
                let decoded_p = percent_decode(p);
                (
                    (!decoded_u.is_empty()).then_some(decoded_u),
                    (!decoded_p.is_empty()).then_some(decoded_p),
                )
            } else {
                let decoded_u = percent_decode(info);
                ((!decoded_u.is_empty()).then_some(decoded_u), None)
            }
        }
        None => (None, None),
    };

    let (host, port) = if hostport.starts_with('[') {
        let Some(end_bracket) = hostport.find(']') else {
            return Err(DbError::Connection("Redis URI IPv6 地址缺少 ']'".into()));
        };
        let h = &hostport[1..end_bracket];
        let tail = &hostport[end_bracket + 1..];
        let p = if let Some(port_str) = tail.strip_prefix(':') {
            if port_str.is_empty() {
                None
            } else {
                Some(
                    port_str
                        .parse::<u16>()
                        .map_err(|_| DbError::Connection(format!("Redis URI 端口无效：{port_str}")))?,
                )
            }
        } else if tail.is_empty() {
            None
        } else {
            return Err(DbError::Connection("Redis URI 主机格式无效".into()));
        };
        (h.to_string(), p)
    } else if let Some((h, port_str)) = hostport.rsplit_once(':') {
        let p = if port_str.is_empty() {
            None
        } else {
            Some(
                port_str
                    .parse::<u16>()
                    .map_err(|_| DbError::Connection(format!("Redis URI 端口无效：{port_str}")))?,
            )
        };
        (h.to_string(), p)
    } else {
        (hostport.to_string(), None)
    };

    if host.trim().is_empty() {
        return Err(DbError::Connection("Redis URI 主机名为空".into()));
    }

    let db_seg = path_part.split('/').next().unwrap_or("").trim();
    let mut database = if !db_seg.is_empty() {
        Some(parse_db_index(db_seg)?)
    } else {
        None
    };

    if database.is_none() && !query.is_empty() {
        for pair in query.split('&') {
            if let Some((k, v)) = pair.split_once('=') {
                if k.eq_ignore_ascii_case("db") && !v.trim().is_empty() {
                    database = Some(parse_db_index(v)?);
                }
            }
        }
    }

    Ok(ParsedRedisUri {
        tls,
        host,
        port,
        user,
        password,
        database,
    })
}

#[derive(Debug, Clone)]
struct ResolvedEndpoint {
    connect_host: String,
    connect_port: u16,
    sni_host: String,
    user: Option<String>,
    password: Option<String>,
    db: u32,
    tls_mode: TlsMode,
}

fn resolve_endpoint(
    profile: &ConnectionProfile,
    original_host: Option<&str>,
    tunneled: bool,
) -> Result<ResolvedEndpoint> {
    let parsed_uri = profile
        .uri
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(parse_redis_uri)
        .transpose()?;

    let profile_host = profile
        .host
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let orig_host = original_host
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let is_tunneled = tunneled
        || orig_host.is_some_and(|orig| profile_host == Some("127.0.0.1") && orig != "127.0.0.1");

    let (connect_host, connect_port, sni_host) = if is_tunneled {
        let ch = profile_host.unwrap_or("127.0.0.1").to_string();
        let cp = profile.port.unwrap_or(6379);
        let sh = parsed_uri
            .as_ref()
            .map(|u| u.host.clone())
            .or_else(|| orig_host.map(str::to_string))
            .unwrap_or_else(|| ch.clone());
        (ch, cp, sh)
    } else if let Some(ref u) = parsed_uri {
        let sh = orig_host
            .filter(|o| *o != "127.0.0.1" || u.host == "127.0.0.1")
            .map(str::to_string)
            .unwrap_or_else(|| u.host.clone());
        (
            u.host.clone(),
            u.port.or(profile.port).unwrap_or(6379),
            sh,
        )
    } else {
        let ch = profile_host.unwrap_or("127.0.0.1").to_string();
        let cp = profile.port.unwrap_or(6379);
        let sh = orig_host.unwrap_or(&ch).to_string();
        (ch, cp, sh)
    };

    let user = parsed_uri
        .as_ref()
        .and_then(|u| u.user.clone())
        .or_else(|| {
            profile
                .user
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        });

    let password = parsed_uri
        .as_ref()
        .and_then(|u| u.password.clone())
        .or_else(|| {
            profile
                .password
                .as_deref()
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        });

    let explicit_db = profile
        .database
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let db = if let Some(db_str) = explicit_db {
        parse_db_index(db_str)?
    } else if let Some(d) = parsed_uri.as_ref().and_then(|u| u.database) {
        d
    } else {
        0
    };

    let uri_tls = parsed_uri.as_ref().is_some_and(|u| u.tls);
    let tls_mode = if profile.tls_mode != TlsMode::Disable {
        profile.tls_mode
    } else if profile.ssl || uri_tls {
        TlsMode::Require
    } else {
        TlsMode::Disable
    };

    Ok(ResolvedEndpoint {
        connect_host,
        connect_port,
        sni_host,
        user,
        password,
        db,
        tls_mode,
    })
}

enum Transport {
    Plain(TcpStream),
    Tls(Box<tokio_rustls::client::TlsStream<TcpStream>>),
}

impl AsyncRead for Transport {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            Transport::Plain(s) => Pin::new(s).poll_read(cx, buf),
            Transport::Tls(s) => Pin::new(s.as_mut()).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for Transport {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        match self.get_mut() {
            Transport::Plain(s) => Pin::new(s).poll_write(cx, buf),
            Transport::Tls(s) => Pin::new(s.as_mut()).poll_write(cx, buf),
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            Transport::Plain(s) => Pin::new(s).poll_flush(cx),
            Transport::Tls(s) => Pin::new(s.as_mut()).poll_flush(cx),
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            Transport::Plain(s) => Pin::new(s).poll_shutdown(cx),
            Transport::Tls(s) => Pin::new(s.as_mut()).poll_shutdown(cx),
        }
    }
}

fn find_crlf(buf: &[u8]) -> Option<usize> {
    buf.windows(2).position(|w| w == b"\r\n")
}

/// Pure incremental byte-framed RESP2 decoder.
/// Returns `Ok(None)` when more bytes are needed.
pub(crate) fn parse_resp2(
    buf: &[u8],
    depth: usize,
) -> std::result::Result<Option<(RespValue, usize)>, DbError> {
    if depth > MAX_RESP_DEPTH {
        return Err(DbError::Query(format!(
            "RESP2 响应数组嵌套深度超过上限 ({MAX_RESP_DEPTH})"
        )));
    }
    if buf.is_empty() {
        return Ok(None);
    }
    let Some(rel_eol) = find_crlf(&buf[1..]) else {
        return Ok(None);
    };
    let line_end = 1 + rel_eol;
    let line = &buf[1..line_end];
    let after_line = line_end + 2;

    match buf[0] {
        b'+' => Ok(Some((
            RespValue::SimpleString(String::from_utf8_lossy(line).into_owned()),
            after_line,
        ))),
        b'-' => Ok(Some((
            RespValue::Error(String::from_utf8_lossy(line).into_owned()),
            after_line,
        ))),
        b':' => {
            let text = std::str::from_utf8(line)
                .map_err(|_| DbError::Query("RESP2 整数响应包含无效 UTF-8".into()))?;
            let n = text
                .trim()
                .parse::<i64>()
                .map_err(|_| DbError::Query(format!("RESP2 整数格式无效：{text}")))?;
            Ok(Some((RespValue::Integer(n), after_line)))
        }
        b'$' => {
            let text = std::str::from_utf8(line)
                .map_err(|_| DbError::Query("RESP2 BulkString 长度包含无效 UTF-8".into()))?;
            let len = text
                .trim()
                .parse::<isize>()
                .map_err(|_| DbError::Query(format!("RESP2 BulkString 长度无效：{text}")))?;
            if len == -1 {
                return Ok(Some((RespValue::BulkString(None), after_line)));
            }
            if len < -1 {
                return Err(DbError::Query(format!("RESP2 BulkString 非法长度：{len}")));
            }
            let len = len as usize;
            if len > MAX_BULK_BYTES {
                return Err(DbError::Query(format!(
                    "RESP2 BulkString 超过最大允许长度 ({MAX_BULK_BYTES} bytes)"
                )));
            }
            let needed = after_line
                .checked_add(len)
                .and_then(|v| v.checked_add(2))
                .ok_or_else(|| DbError::Query("RESP2 BulkString 长度溢出".into()))?;
            if buf.len() < needed {
                return Ok(None);
            }
            if &buf[after_line + len..after_line + len + 2] != b"\r\n" {
                return Err(DbError::Query("RESP2 BulkString 缺少结尾 CRLF".into()));
            }
            let payload = buf[after_line..after_line + len].to_vec();
            Ok(Some((RespValue::BulkString(Some(payload)), needed)))
        }
        b'*' => {
            let text = std::str::from_utf8(line)
                .map_err(|_| DbError::Query("RESP2 数组长度包含无效 UTF-8".into()))?;
            let count = text
                .trim()
                .parse::<isize>()
                .map_err(|_| DbError::Query(format!("RESP2 数组长度无效：{text}")))?;
            if count == -1 {
                return Ok(Some((RespValue::Array(None), after_line)));
            }
            if count < -1 {
                return Err(DbError::Query(format!("RESP2 数组非法长度：{count}")));
            }
            let count = count as usize;
            let mut offset = after_line;
            let mut items = Vec::with_capacity(count.min(4096));
            for _ in 0..count {
                let Some((item, used)) = parse_resp2(&buf[offset..], depth + 1)? else {
                    return Ok(None);
                };
                items.push(item);
                offset += used;
            }
            Ok(Some((RespValue::Array(Some(items)), offset)))
        }
        other => Err(DbError::Query(format!(
            "未知 RESP2 响应前缀字节 0x{other:02x}"
        ))),
    }
}

pub(crate) fn encode_resp2_command(args: &[&str], out: &mut Vec<u8>) {
    use std::io::Write as _;
    let _ = write!(out, "*{}\r\n", args.len());
    for arg in args {
        let bytes = arg.as_bytes();
        let _ = write!(out, "${}\r\n", bytes.len());
        out.extend_from_slice(bytes);
        out.extend_from_slice(b"\r\n");
    }
}

struct RedisClient {
    stream: Transport,
    read_buf: Vec<u8>,
    pos: usize,
}

impl RedisClient {
    async fn connect(profile: &ConnectionProfile, ep: &ResolvedEndpoint) -> Result<Self> {
        let addr = format!("{}:{}", ep.connect_host, ep.connect_port);
        let tcp = tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(&addr))
            .await
            .map_err(|_| DbError::Connection(format!("连接 Redis ({addr}) 超时")))?
            .map_err(|e| DbError::Connection(format!("连接 Redis ({addr}) 失败：{e}")))?;
        let _ = tcp.set_nodelay(true);

        let stream = if ep.tls_mode == TlsMode::Disable {
            Transport::Plain(tcp)
        } else {
            let tls_cfg = build_tls_config(profile, ep.tls_mode)?;
            let connector = TlsConnector::from(Arc::new(tls_cfg));
            let sni = match ServerName::try_from(ep.sni_host.clone()) {
                Ok(name) => name,
                Err(_) if matches!(ep.tls_mode, TlsMode::Require | TlsMode::VerifyCa) => {
                    ServerName::try_from("localhost".to_string())
                        .map_err(|e| DbError::Connection(format!("无效 TLS SNI：{e}")))?
                }
                Err(e) => {
                    return Err(DbError::Connection(format!(
                        "VerifyFull 模式下 TLS 主机名 '{}' 无效：{e}",
                        ep.sni_host
                    )));
                }
            };
            let tls_stream = tokio::time::timeout(CONNECT_TIMEOUT, connector.connect(sni, tcp))
                .await
                .map_err(|_| DbError::Connection(format!("Redis TLS 握手 ({addr}) 超时")))?
                .map_err(|e| DbError::Connection(format!("Redis TLS 握手失败：{e}")))?;
            Transport::Tls(Box::new(tls_stream))
        };

        let mut client = Self {
            stream,
            read_buf: Vec::with_capacity(8192),
            pos: 0,
        };

        if let Some(pass) = ep.password.as_deref() {
            let auth_res = if let Some(user) = ep.user.as_deref() {
                client.call(&["AUTH", user, pass]).await
            } else {
                client.call(&["AUTH", pass]).await
            };
            match auth_res {
                Ok(RespValue::Error(msg)) => {
                    return Err(DbError::Connection(format!("Redis 认证失败：{msg}")));
                }
                Err(e) => return Err(DbError::Connection(format!("Redis 认证失败：{e}"))),
                Ok(_) => {}
            }
        } else if let Some(user) = ep.user.as_deref() {
            let auth_res = client.call(&["AUTH", user, ""]).await;
            if let Ok(RespValue::Error(msg)) = auth_res {
                return Err(DbError::Connection(format!("Redis 认证失败：{msg}")));
            }
        }

        if ep.db > 0 {
            let db_str = ep.db.to_string();
            match client.call(&["SELECT", &db_str]).await? {
                RespValue::Error(msg) => {
                    return Err(DbError::Connection(format!("Redis SELECT {db_str} 失败：{msg}")));
                }
                _ => {}
            }
        }

        Ok(client)
    }

    async fn read_value(&mut self) -> Result<RespValue> {
        let mut temp = [0u8; 8192];
        loop {
            if self.pos < self.read_buf.len() {
                if let Some((val, used)) = parse_resp2(&self.read_buf[self.pos..], 0)? {
                    self.pos += used;
                    if self.pos == self.read_buf.len() {
                        self.read_buf.clear();
                        self.pos = 0;
                    } else if self.pos > 4096 && self.pos >= self.read_buf.len() / 2 {
                        self.read_buf.drain(..self.pos);
                        self.pos = 0;
                    }
                    return Ok(val);
                }
            }
            let n = tokio::time::timeout(IO_TIMEOUT, self.stream.read(&mut temp))
                .await
                .map_err(|_| DbError::Query("读取 Redis 响应超时".into()))?
                .map_err(|e| DbError::Connection(format!("读取 Redis 响应失败：{e}")))?;
            if n == 0 {
                return Err(DbError::Connection("Redis 连接已由远端关闭 (EOF)".into()));
            }
            self.read_buf.extend_from_slice(&temp[..n]);
        }
    }

    async fn call(&mut self, args: &[&str]) -> Result<RespValue> {
        let mut buf = Vec::with_capacity(64);
        encode_resp2_command(args, &mut buf);
        tokio::time::timeout(IO_TIMEOUT, async {
            self.stream.write_all(&buf).await?;
            self.stream.flush().await
        })
        .await
        .map_err(|_| DbError::Query("发送 Redis 命令超时".into()))?
        .map_err(|e| DbError::Connection(format!("发送 Redis 命令失败：{e}")))?;
        self.read_value().await
    }

    async fn pipeline(&mut self, cmds: &[Vec<&str>]) -> Result<Vec<RespValue>> {
        if cmds.is_empty() {
            return Ok(Vec::new());
        }
        let mut buf = Vec::with_capacity(cmds.len() * 32);
        for cmd in cmds {
            encode_resp2_command(cmd, &mut buf);
        }
        tokio::time::timeout(IO_TIMEOUT, async {
            self.stream.write_all(&buf).await?;
            self.stream.flush().await
        })
        .await
        .map_err(|_| DbError::Query("发送 Redis 管道命令超时".into()))?
        .map_err(|e| DbError::Connection(format!("发送 Redis 管道命令失败：{e}")))?;
        let mut out = Vec::with_capacity(cmds.len());
        for _ in 0..cmds.len() {
            out.push(self.read_value().await?);
        }
        Ok(out)
    }
}

fn check_blocking_command(tokens: &[String]) -> Result<()> {
    let Some(cmd) = tokens.first() else {
        return Ok(());
    };
    let upper = cmd.to_ascii_uppercase();
    match upper.as_str() {
        "SUBSCRIBE" | "PSUBSCRIBE" | "SSUBSCRIBE" | "MONITOR" | "BLPOP" | "BRPOP" | "BLMOVE"
        | "BZPOPMIN" | "BZPOPMAX" => Err(DbError::Unsupported(format!(
            "命令 {upper} 为阻塞/流式订阅命令，请求-响应连接不支持执行"
        ))),
        "WAIT" => {
            let timeout_ms = tokens.get(2).and_then(|s| s.parse::<i64>().ok()).unwrap_or(0);
            if timeout_ms <= 0 {
                Err(DbError::Unsupported(
                    "WAIT 未指定正整数超时时间，会无限阻塞连接，已被拦截".into(),
                ))
            } else {
                Ok(())
            }
        }
        _ => Ok(()),
    }
}

fn format_resp_server_error(msg: &str) -> DbError {
    if msg.starts_with("MOVED ") || msg.starts_with("ASK ") {
        DbError::Unsupported(format!(
            "检测到 Redis Cluster 重定向 ({msg})：基础版本仅支持单机/主从实例，暂不支持 Cluster 自动跳转"
        ))
    } else {
        DbError::Query(msg.to_string())
    }
}

fn call_checked_error(val: RespValue) -> Result<RespValue> {
    match val {
        RespValue::Error(msg) => Err(format_resp_server_error(&msg)),
        other => Ok(other),
    }
}

/// Tokenizes newline-delimited Redis commands.
///
/// - Normalizes `\r\n` / `\r` to `\n`.
/// - Skips blank lines and line-start-only comments (`#`, `--`, `//`).
/// - Preserves mid-line `#` / `--` / `;` inside arguments or quotes.
/// - Supports single quotes (`'...'`) and double quotes (`"..."` with `\"`, `\\`, `\n`, `\r`, `\t`, `\xHH`).
/// - Rejects unclosed quotes with a clear diagnostic error.
pub fn split_redis_commands(input: &str) -> Result<Vec<Vec<String>>> {
    let normalized = input.replace("\r\n", "\n").replace('\r', "\n");
    let bytes = normalized.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut commands: Vec<Vec<String>> = Vec::new();

    while i < len {
        // At start of a line / command: skip horizontal spaces.
        while i < len && (bytes[i] == b' ' || bytes[i] == b'\t') {
            i += 1;
        }
        if i >= len {
            break;
        }
        if bytes[i] == b'\n' {
            i += 1;
            continue;
        }
        // Line-start-only comment detection.
        if bytes[i] == b'#'
            || (i + 1 < len && bytes[i] == b'-' && bytes[i + 1] == b'-')
            || (i + 1 < len && bytes[i] == b'/' && bytes[i + 1] == b'/')
        {
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            if i < len && bytes[i] == b'\n' {
                i += 1;
            }
            continue;
        }

        // Parse tokens on this command line until unquoted '\n' or EOF.
        let mut tokens: Vec<String> = Vec::new();
        loop {
            while i < len && (bytes[i] == b' ' || bytes[i] == b'\t') {
                i += 1;
            }
            if i >= len {
                break;
            }
            if bytes[i] == b'\n' {
                i += 1;
                break;
            }

            let mut tok_bytes: Vec<u8> = Vec::new();
            let mut has_token = false;
            while i < len && bytes[i] != b' ' && bytes[i] != b'\t' && bytes[i] != b'\n' {
                match bytes[i] {
                    b'"' => {
                        has_token = true;
                        i += 1;
                        let mut closed = false;
                        while i < len {
                            if bytes[i] == b'"' {
                                closed = true;
                                i += 1;
                                break;
                            }
                            if bytes[i] == b'\\' {
                                i += 1;
                                if i >= len {
                                    break;
                                }
                                match bytes[i] {
                                    b'n' => {
                                        tok_bytes.push(b'\n');
                                        i += 1;
                                    }
                                    b'r' => {
                                        tok_bytes.push(b'\r');
                                        i += 1;
                                    }
                                    b't' => {
                                        tok_bytes.push(b'\t');
                                        i += 1;
                                    }
                                    b'0' => {
                                        tok_bytes.push(0);
                                        i += 1;
                                    }
                                    b'\\' => {
                                        tok_bytes.push(b'\\');
                                        i += 1;
                                    }
                                    b'"' => {
                                        tok_bytes.push(b'"');
                                        i += 1;
                                    }
                                    b'x' if i + 2 < len => {
                                        if let (Some(hi), Some(lo)) = (
                                            (bytes[i + 1] as char).to_digit(16),
                                            (bytes[i + 2] as char).to_digit(16),
                                        ) {
                                            tok_bytes.push(((hi << 4) | lo) as u8);
                                            i += 3;
                                        } else {
                                            tok_bytes.push(b'\\');
                                            tok_bytes.push(b'x');
                                            i += 1;
                                        }
                                    }
                                    other => {
                                        tok_bytes.push(other);
                                        i += 1;
                                    }
                                }
                            } else {
                                tok_bytes.push(bytes[i]);
                                i += 1;
                            }
                        }
                        if !closed {
                            return Err(DbError::Query(
                                "Redis 命令语法错误：存在未闭合的双引号 (\")".into(),
                            ));
                        }
                    }
                    b'\'' => {
                        has_token = true;
                        i += 1;
                        let mut closed = false;
                        while i < len {
                            if bytes[i] == b'\'' {
                                closed = true;
                                i += 1;
                                break;
                            }
                            if bytes[i] == b'\\' && i + 1 < len && (bytes[i + 1] == b'\'' || bytes[i + 1] == b'\\') {
                                tok_bytes.push(bytes[i + 1]);
                                i += 2;
                            } else {
                                tok_bytes.push(bytes[i]);
                                i += 1;
                            }
                        }
                        if !closed {
                            return Err(DbError::Query(
                                "Redis 命令语法错误：存在未闭合的单引号 (')".into(),
                            ));
                        }
                    }
                    b => {
                        has_token = true;
                        tok_bytes.push(b);
                        i += 1;
                    }
                }
            }

            if has_token {
                let s = match String::from_utf8(tok_bytes) {
                    Ok(valid) => valid,
                    Err(e) => String::from_utf8_lossy(e.as_bytes()).into_owned(),
                };
                tokens.push(s);
            }
        }

        if !tokens.is_empty() {
            commands.push(tokens);
        }
    }

    Ok(commands)
}

/// Classifies a Redis command into ReadOnly / Write / Destructive for read-only locks & confirmation modals.
pub fn classify_redis_command_risk(cmd: &str, args: &[&str]) -> RedisCommandRisk {
    let upper = cmd.trim().to_ascii_uppercase();
    let sub = args
        .first()
        .map(|s| s.trim().to_ascii_uppercase())
        .unwrap_or_default();

    match upper.as_str() {
        "DEL" | "UNLINK" | "FLUSHDB" | "FLUSHALL" | "SWAPDB" | "SHUTDOWN" | "SLAVEOF"
        | "REPLICAOF" | "BGSAVE" | "SAVE" | "MIGRATE" | "FAILOVER" | "DEBUG" => {
            RedisCommandRisk::Destructive
        }
        "CONFIG" => match sub.as_str() {
            "GET" | "" => RedisCommandRisk::ReadOnly,
            "SET" | "REWRITE" | "RESETSTAT" => RedisCommandRisk::Destructive,
            _ => RedisCommandRisk::Write,
        },
        "ACL" => match sub.as_str() {
            "LIST" | "WHOAMI" | "USERS" | "GETUSER" | "CAT" | "LOG" | "DRYRUN" | "" => {
                RedisCommandRisk::ReadOnly
            }
            "SETUSER" | "DELUSER" | "LOAD" | "SAVE" => RedisCommandRisk::Destructive,
            _ => RedisCommandRisk::Write,
        },
        "SCRIPT" => match sub.as_str() {
            "EXISTS" => RedisCommandRisk::ReadOnly,
            "FLUSH" | "KILL" => RedisCommandRisk::Destructive,
            _ => RedisCommandRisk::Write,
        },
        "CLIENT" => match sub.as_str() {
            "LIST" | "ID" | "INFO" | "GETNAME" | "TRACKINGINFO" | "" => RedisCommandRisk::ReadOnly,
            "KILL" | "PAUSE" | "UNPAUSE" => RedisCommandRisk::Destructive,
            _ => RedisCommandRisk::Write,
        },
        "CLUSTER" => match sub.as_str() {
            "INFO" | "NODES" | "SLOTS" | "SHARDS" | "KEYSLOT" | "" => RedisCommandRisk::ReadOnly,
            _ => RedisCommandRisk::Destructive,
        },
        "FUNCTION" => match sub.as_str() {
            "LIST" | "STATS" | "DUMP" => RedisCommandRisk::ReadOnly,
            "DELETE" | "FLUSH" | "RESTORE" => RedisCommandRisk::Destructive,
            _ => RedisCommandRisk::Write,
        },
        "MODULE" => match sub.as_str() {
            "LIST" => RedisCommandRisk::ReadOnly,
            "LOAD" | "LOADEX" | "UNLOAD" => RedisCommandRisk::Destructive,
            _ => RedisCommandRisk::Write,
        },
        "SLOWLOG" => match sub.as_str() {
            "GET" | "LEN" | "" => RedisCommandRisk::ReadOnly,
            _ => RedisCommandRisk::Destructive,
        },
        "MEMORY" => match sub.as_str() {
            "USAGE" | "STATS" | "DOCTOR" | "MALLOC-STATS" | "" => RedisCommandRisk::ReadOnly,
            _ => RedisCommandRisk::Write,
        },
        "LATENCY" => match sub.as_str() {
            "LATEST" | "HISTORY" | "DOCTOR" | "GRAPH" | "HISTOGRAM" | "" => {
                RedisCommandRisk::ReadOnly
            }
            "RESET" => RedisCommandRisk::Destructive,
            _ => RedisCommandRisk::Write,
        },
        "COMMAND" => match sub.as_str() {
            "" | "COUNT" | "INFO" | "LIST" | "DOCS" | "GETKEYS" | "GETKEYSANDFLAGS" => {
                RedisCommandRisk::ReadOnly
            }
            _ => RedisCommandRisk::Write,
        },
        "OBJECT" | "XINFO" => RedisCommandRisk::ReadOnly,
        "PING" | "ECHO" | "INFO" | "DBSIZE" | "TYPE" | "TTL" | "PTTL" | "EXPIRETIME"
        | "PEXPIRETIME" | "EXISTS" | "GET" | "MGET" | "STRLEN" | "GETRANGE" | "SUBSTR"
        | "GETBIT" | "BITCOUNT" | "BITPOS" | "HGET" | "HMGET" | "HGETALL" | "HKEYS" | "HVALS"
        | "HLEN" | "HEXISTS" | "HRANDFIELD" | "HSTRLEN" | "LRANGE" | "LLEN" | "LINDEX"
        | "LPOS" | "SMEMBERS" | "SCARD" | "SISMEMBER" | "SMISMEMBER" | "SRANDMEMBER" | "SDIFF"
        | "SINTER" | "SUNION" | "ZRANGE" | "ZREVRANGE" | "ZRANGEBYSCORE" | "ZREVRANGEBYSCORE"
        | "ZRANGEBYLEX" | "ZREVRANGEBYLEX" | "ZSCORE" | "ZMSCORE" | "ZCARD" | "ZCOUNT"
        | "ZLEXCOUNT" | "ZRANK" | "ZREVRANK" | "ZRANDMEMBER" | "XLEN" | "XRANGE" | "XREVRANGE"
        | "XPENDING" | "SCAN" | "HSCAN" | "SSCAN" | "ZSCAN" | "KEYS" | "RANDOMKEY" | "SELECT"
        | "TIME" | "ROLE" | "LASTSAVE" | "AUTH" | "HELLO" | "QUIT" | "READONLY"
        | "DUMP" | "PFCOUNT" | "GEOPOS" | "GEODIST" | "GEOHASH" | "GEOSEARCH"
        | "GEORADIUS_RO" | "GEORADIUSBYMEMBER_RO" | "EVAL_RO" | "EVALSHA_RO" | "FCALL_RO" => {
            RedisCommandRisk::ReadOnly
        }
        _ => RedisCommandRisk::Write,
    }
}

fn hex_preview(bytes: &[u8], limit: usize) -> String {
    bytes
        .iter()
        .take(limit)
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join("")
}

fn resp_scalar_to_json(val: &RespValue) -> Value {
    match val {
        RespValue::SimpleString(s) => Value::String(s.clone()),
        RespValue::Integer(n) => Value::from(*n),
        RespValue::BulkString(None) | RespValue::Array(None) => Value::Null,
        RespValue::BulkString(Some(bytes)) => match std::str::from_utf8(bytes) {
            Ok(s) => Value::String(s.to_string()),
            Err(_) => Value::String(format!(
                "<BINARY {} bytes: {}>",
                bytes.len(),
                hex_preview(bytes, 32)
            )),
        },
        RespValue::Array(Some(items)) => {
            Value::Array(items.iter().map(resp_scalar_to_json).collect())
        }
        RespValue::Error(e) => Value::String(format!("ERR {e}")),
    }
}

fn truncate_rows(
    all_rows: Vec<Map<String, Value>>,
    max_rows: usize,
) -> (Vec<Map<String, Value>>, Option<QueryPreviewMeta>) {
    let total_rows = all_rows.len();
    let enforce_byte_cap = max_rows < usize::MAX / 8;
    let mut kept = Vec::with_capacity(total_rows.min(max_rows));
    let mut total_bytes = 0usize;
    let mut truncated = false;

    for row in all_rows {
        if kept.len() >= max_rows {
            truncated = true;
            break;
        }
        let est_bytes = serde_json::to_string(&row).map(|s| s.len() + 2).unwrap_or(64);
        if enforce_byte_cap && !kept.is_empty() && total_bytes + est_bytes > PREVIEW_MAX_BYTES {
            truncated = true;
            break;
        }
        total_bytes += est_bytes;
        kept.push(row);
    }

    let preview = if truncated {
        Some(QueryPreviewMeta {
            has_more: true,
            omitted_rows: total_rows.saturating_sub(kept.len()),
            omitted_cells: 0,
            total_bytes,
        })
    } else {
        None
    };

    (kept, preview)
}

pub(crate) fn parse_client_list_text(text: &str) -> Vec<BTreeMap<String, String>> {
    let mut records = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut map = BTreeMap::new();
        for tok in trimmed.split_whitespace() {
            if let Some((k, v)) = tok.split_once('=') {
                map.insert(k.to_string(), v.to_string());
            }
        }
        if !map.is_empty() {
            records.push(map);
        }
    }
    records
}

fn format_command_label(tokens: &[String]) -> String {
    tokens
        .iter()
        .map(|t| {
            if t.is_empty() || t.chars().any(|c| c.is_whitespace() || c == '"' || c == '\'') {
                format!("\"{}\"", t.replace('\\', "\\\\").replace('"', "\\\""))
            } else {
                t.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

pub(crate) fn resp_to_query_result(
    tokens: &[String],
    val: &RespValue,
    max_rows: usize,
    duration_ms: u64,
) -> QueryResult {
    let cmd_upper = tokens
        .first()
        .map(|s| s.to_ascii_uppercase())
        .unwrap_or_default();
    let mut command_label = cmd_upper.clone();

    let (columns, all_rows): (Vec<String>, Vec<Map<String, Value>>) = match cmd_upper.as_str() {
        "INFO" => {
            let text = val.as_lossy_string().unwrap_or_default();
            let mut section = "general".to_string();
            let mut rows = Vec::new();
            for raw_line in text.lines() {
                let line = raw_line.trim();
                if line.is_empty() {
                    continue;
                }
                if let Some(sec) = line.strip_prefix('#') {
                    let s = sec.trim();
                    if !s.is_empty() {
                        section = s.to_string();
                    }
                    continue;
                }
                if let Some((k, v)) = line.split_once(':') {
                    let mut row = Map::new();
                    row.insert("section".into(), Value::String(section.clone()));
                    row.insert("key".into(), Value::String(k.trim().to_string()));
                    row.insert("value".into(), Value::String(v.trim().to_string()));
                    rows.push(row);
                }
            }
            (
                vec!["section".into(), "key".into(), "value".into()],
                rows,
            )
        }
        "SCAN" | "SSCAN" | "HSCAN" | "ZSCAN" => {
            if let RespValue::Array(Some(outer)) = val {
                if outer.len() >= 2 {
                    let cursor_str = outer[0].as_lossy_string().unwrap_or_else(|| "0".into());
                    command_label = format!("{cmd_upper} cursor={cursor_str}");
                    let items = match &outer[1] {
                        RespValue::Array(Some(arr)) => arr.as_slice(),
                        _ => &[],
                    };
                    match cmd_upper.as_str() {
                        "HSCAN" => {
                            let mut rows = Vec::new();
                            if items.is_empty() {
                                let mut row = Map::new();
                                row.insert("cursor".into(), Value::String(cursor_str));
                                row.insert("field".into(), Value::Null);
                                row.insert("value".into(), Value::Null);
                                rows.push(row);
                            } else {
                                for pair in items.chunks(2) {
                                    let mut row = Map::new();
                                    row.insert("cursor".into(), Value::String(cursor_str.clone()));
                                    row.insert("field".into(), resp_scalar_to_json(&pair[0]));
                                    row.insert(
                                        "value".into(),
                                        pair.get(1).map(resp_scalar_to_json).unwrap_or(Value::Null),
                                    );
                                    rows.push(row);
                                }
                            }
                            (vec!["cursor".into(), "field".into(), "value".into()], rows)
                        }
                        "ZSCAN" => {
                            let mut rows = Vec::new();
                            if items.is_empty() {
                                let mut row = Map::new();
                                row.insert("cursor".into(), Value::String(cursor_str));
                                row.insert("member".into(), Value::Null);
                                row.insert("score".into(), Value::Null);
                                rows.push(row);
                            } else {
                                for pair in items.chunks(2) {
                                    let mut row = Map::new();
                                    row.insert("cursor".into(), Value::String(cursor_str.clone()));
                                    row.insert("member".into(), resp_scalar_to_json(&pair[0]));
                                    row.insert(
                                        "score".into(),
                                        pair.get(1).map(resp_scalar_to_json).unwrap_or(Value::Null),
                                    );
                                    rows.push(row);
                                }
                            }
                            (vec!["cursor".into(), "member".into(), "score".into()], rows)
                        }
                        _ => {
                            let mut rows = Vec::new();
                            if items.is_empty() {
                                let mut row = Map::new();
                                row.insert("cursor".into(), Value::String(cursor_str));
                                row.insert("item".into(), Value::Null);
                                rows.push(row);
                            } else {
                                for item in items {
                                    let mut row = Map::new();
                                    row.insert("cursor".into(), Value::String(cursor_str.clone()));
                                    row.insert("item".into(), resp_scalar_to_json(item));
                                    rows.push(row);
                                }
                            }
                            (vec!["cursor".into(), "item".into()], rows)
                        }
                    }
                } else {
                    let mut row = Map::new();
                    row.insert("result".into(), resp_scalar_to_json(val));
                    (vec!["result".into()], vec![row])
                }
            } else {
                let mut row = Map::new();
                row.insert("result".into(), resp_scalar_to_json(val));
                (vec!["result".into()], vec![row])
            }
        }
        "HGETALL" => {
            if let RespValue::Array(Some(items)) = val {
                let mut rows = Vec::new();
                for pair in items.chunks(2) {
                    let mut row = Map::new();
                    row.insert("field".into(), resp_scalar_to_json(&pair[0]));
                    row.insert(
                        "value".into(),
                        pair.get(1).map(resp_scalar_to_json).unwrap_or(Value::Null),
                    );
                    rows.push(row);
                }
                (vec!["field".into(), "value".into()], rows)
            } else {
                let mut row = Map::new();
                row.insert("result".into(), resp_scalar_to_json(val));
                (vec!["result".into()], vec![row])
            }
        }
        "ZRANGE" | "ZREVRANGE" | "ZRANGEBYSCORE" | "ZREVRANGEBYSCORE" | "ZRANGEBYLEX"
        | "ZREVRANGEBYLEX" | "ZPOPMIN" | "ZPOPMAX" => {
            let has_withscores = tokens.iter().any(|t| t.eq_ignore_ascii_case("WITHSCORES"))
                || matches!(cmd_upper.as_str(), "ZPOPMIN" | "ZPOPMAX");
            if has_withscores {
                if let RespValue::Array(Some(items)) = val {
                    let mut rows = Vec::new();
                    for pair in items.chunks(2) {
                        let mut row = Map::new();
                        row.insert("member".into(), resp_scalar_to_json(&pair[0]));
                        row.insert(
                            "score".into(),
                            pair.get(1).map(resp_scalar_to_json).unwrap_or(Value::Null),
                        );
                        rows.push(row);
                    }
                    (vec!["member".into(), "score".into()], rows)
                } else {
                    let mut row = Map::new();
                    row.insert("result".into(), resp_scalar_to_json(val));
                    (vec!["result".into()], vec![row])
                }
            } else {
                map_generic_resp(val)
            }
        }
        "XRANGE" | "XREVRANGE" => {
            if let RespValue::Array(Some(entries)) = val {
                let mut rows = Vec::new();
                for entry in entries {
                    let mut row = Map::new();
                    if let RespValue::Array(Some(pair)) = entry {
                        let id_val = pair.first().map(resp_scalar_to_json).unwrap_or(Value::Null);
                        let mut fields_map = Map::new();
                        if let Some(RespValue::Array(Some(kv))) = pair.get(1) {
                            for chunk in kv.chunks(2) {
                                let fk = chunk[0]
                                    .as_lossy_string()
                                    .unwrap_or_else(|| "field".into());
                                let fv = chunk
                                    .get(1)
                                    .map(resp_scalar_to_json)
                                    .unwrap_or(Value::Null);
                                fields_map.insert(fk, fv);
                            }
                        }
                        row.insert("id".into(), id_val);
                        row.insert("fields".into(), Value::Object(fields_map));
                    } else {
                        row.insert("id".into(), resp_scalar_to_json(entry));
                        row.insert("fields".into(), Value::Null);
                    }
                    rows.push(row);
                }
                (vec!["id".into(), "fields".into()], rows)
            } else {
                map_generic_resp(val)
            }
        }
        "CLIENT"
            if tokens
                .get(1)
                .is_some_and(|s| s.eq_ignore_ascii_case("LIST")) =>
        {
            let text = val.as_lossy_string().unwrap_or_default();
            let records = parse_client_list_text(&text);
            if records.is_empty() {
                (vec!["result".into()], Vec::new())
            } else {
                let mut cols = Vec::new();
                let mut col_set = HashSet::new();
                for rec in &records {
                    for k in rec.keys() {
                        if col_set.insert(k.clone()) {
                            cols.push(k.clone());
                        }
                    }
                }
                let rows = records
                    .into_iter()
                    .map(|rec| {
                        let mut row = Map::new();
                        for c in &cols {
                            let v = rec
                                .get(c)
                                .map(|s| Value::String(s.clone()))
                                .unwrap_or(Value::Null);
                            row.insert(c.clone(), v);
                        }
                        row
                    })
                    .collect();
                (cols, rows)
            }
        }
        _ => map_generic_resp(val),
    };

    let (rows, preview) = truncate_rows(all_rows, max_rows);
    let row_count = rows.len();
    QueryResult {
        vector_columns: Vec::new(),
        columns,
        rows,
        row_count,
        duration_ms,
        command: command_label,
        preview,
        graph: None,
    }
}

fn map_generic_resp(val: &RespValue) -> (Vec<String>, Vec<Map<String, Value>>) {
    match val {
        RespValue::Array(Some(items)) => {
            let mut rows = Vec::with_capacity(items.len());
            for (idx, item) in items.iter().enumerate() {
                let mut row = Map::new();
                row.insert("index".into(), Value::from(idx as u64));
                row.insert("value".into(), resp_scalar_to_json(item));
                rows.push(row);
            }
            (vec!["index".into(), "value".into()], rows)
        }
        other => {
            let mut row = Map::new();
            row.insert("result".into(), resp_scalar_to_json(other));
            (vec!["result".into()], vec![row])
        }
    }
}

/// Executes one or more newline-delimited Redis commands over a single socket,
/// preserving session state (e.g. `SELECT <db>`). Stops on the first server error.
pub async fn execute_batch(
    profile: &ConnectionProfile,
    input: &str,
    max_rows: usize,
) -> Result<Vec<RedisBatchItem>> {
    let original_host = profile.host.clone();
    let tunneled = profile.ssh.as_ref().is_some_and(|s| s.enabled);
    let _tunnel = ssh_tunnel::open_if_configured(profile).await?;
    execute_batch_with_sni(
        &_tunnel.effective_profile,
        original_host.as_deref(),
        tunneled,
        input,
        max_rows,
    )
    .await
}

pub(crate) async fn execute_batch_with_sni(
    profile: &ConnectionProfile,
    original_host: Option<&str>,
    tunneled: bool,
    input: &str,
    max_rows: usize,
) -> Result<Vec<RedisBatchItem>> {
    let commands = split_redis_commands(input)?;
    if commands.is_empty() {
        return Err(DbError::Query("Redis 命令内容为空".into()));
    }
    for cmd_tokens in &commands {
        check_blocking_command(cmd_tokens)?;
    }

    let ep = resolve_endpoint(profile, original_host, tunneled)?;
    let mut client = RedisClient::connect(profile, &ep).await?;
    let mut items = Vec::with_capacity(commands.len());

    for cmd_tokens in commands {
        let cmd_label = format_command_label(&cmd_tokens);
        let started = Instant::now();
        let arg_refs: Vec<&str> = cmd_tokens.iter().map(String::as_str).collect();
        let reply = client.call(&arg_refs).await;
        let duration_ms = started.elapsed().as_millis() as u64;

        match reply {
            Ok(RespValue::Error(msg)) => {
                let err = format_resp_server_error(&msg);
                items.push(RedisBatchItem {
                    command: cmd_label,
                    result: Err(err.to_string()),
                    duration_ms,
                });
                break;
            }
            Ok(val) => {
                let qr = resp_to_query_result(&cmd_tokens, &val, max_rows, duration_ms);
                items.push(RedisBatchItem {
                    command: cmd_label,
                    result: Ok(qr),
                    duration_ms,
                });
            }
            Err(e) => {
                items.push(RedisBatchItem {
                    command: cmd_label,
                    result: Err(e.to_string()),
                    duration_ms,
                });
                break;
            }
        }
    }

    Ok(items)
}

pub(crate) fn extract_redis_version_from_info(info_text: &str) -> String {
    for line in info_text.lines() {
        let trimmed = line.trim();
        if let Some((k, v)) = trimmed.split_once(':') {
            if k.trim() == "redis_version" && !v.trim().is_empty() {
                return format!("Redis {}", v.trim());
            }
        }
    }
    "Redis".into()
}

pub async fn redis_version(profile: &ConnectionProfile) -> Result<String> {
    let original_host = profile.host.clone();
    let tunneled = profile.ssh.as_ref().is_some_and(|s| s.enabled);
    let _tunnel = ssh_tunnel::open_if_configured(profile).await?;
    redis_version_with_sni(&_tunnel.effective_profile, original_host.as_deref(), tunneled).await
}

pub(crate) async fn redis_version_with_sni(
    profile: &ConnectionProfile,
    original_host: Option<&str>,
    tunneled: bool,
) -> Result<String> {
    let ep = resolve_endpoint(profile, original_host, tunneled)?;
    let mut client = RedisClient::connect(profile, &ep).await?;
    let ping = call_checked_error(client.call(&["PING"]).await?)?;
    if !matches!(ping, RespValue::SimpleString(_) | RespValue::BulkString(_)) {
        return Err(DbError::Connection("Redis PING 返回了非预期响应".into()));
    }
    let info = call_checked_error(client.call(&["INFO", "server"]).await?)?;
    let info_text = info.as_lossy_string().unwrap_or_default();
    Ok(extract_redis_version_from_info(&info_text))
}

pub(crate) async fn list_schemas_with_sni(
    profile: &ConnectionProfile,
    original_host: Option<&str>,
    tunneled: bool,
) -> Result<Vec<String>> {
    let ep = resolve_endpoint(profile, original_host, tunneled)?;
    let mut client = RedisClient::connect(profile, &ep).await?;

    let mut count: Option<u32> = None;
    if let Ok(RespValue::Array(Some(arr))) = client.call(&["CONFIG", "GET", "databases"]).await {
        if arr.len() >= 2 {
            if let Some(n) = arr[1].as_lossy_string().and_then(|s| s.trim().parse::<u32>().ok()) {
                if n > 0 {
                    count = Some(n.min(1024));
                }
            }
        }
    }

    let final_count = if let Some(n) = count {
        n
    } else {
        let mut max_idx = ep.db.max(15);
        if let Ok(RespValue::BulkString(Some(bytes))) = client.call(&["INFO", "keyspace"]).await {
            let text = String::from_utf8_lossy(&bytes);
            for line in text.lines() {
                let t = line.trim();
                if let Some((db_name, _)) = t.split_once(':') {
                    if let Some(idx_str) = db_name.strip_prefix("db") {
                        if let Ok(idx) = idx_str.parse::<u32>() {
                            max_idx = max_idx.max(idx);
                        }
                    }
                }
            }
        }
        (max_idx + 1).min(1024)
    };

    Ok((0..final_count).map(|i| format!("db{i}")).collect())
}

pub(crate) async fn list_tables_with_sni(
    profile: &ConnectionProfile,
    original_host: Option<&str>,
    tunneled: bool,
    schema: &str,
    limit: usize,
) -> Result<Vec<TableInfo>> {
    let ep = resolve_endpoint(profile, original_host, tunneled)?;
    let db_idx = if schema.trim().is_empty() {
        ep.db
    } else {
        parse_db_index(schema)?
    };
    let mut client = RedisClient::connect(profile, &ep).await?;
    let db_str = db_idx.to_string();
    call_checked_error(client.call(&["SELECT", &db_str]).await?)?;

    let cap = limit.clamp(1, 100_000);
    let scan_count_str = SCAN_COUNT.to_string();
    let mut cursor = "0".to_string();
    let mut seen: HashSet<String> = HashSet::new();
    let schema_label = format!("db{db_idx}");
    let mut tables = Vec::with_capacity(cap.min(256));

    for _ in 0..MAX_SCAN_ROUNDS {
        let reply = call_checked_error(
            client
                .call(&["SCAN", &cursor, "MATCH", "*", "COUNT", &scan_count_str])
                .await?,
        )?;
        let RespValue::Array(Some(outer)) = reply else {
            return Err(DbError::Query("Redis SCAN 返回了非数组响应".into()));
        };
        if outer.len() < 2 {
            break;
        }
        let next_cursor = outer[0].as_lossy_string().unwrap_or_else(|| "0".into());
        let mut batch_keys = Vec::new();
        if let RespValue::Array(Some(keys)) = &outer[1] {
            for k in keys {
                if let Some(key_name) = k.as_lossy_string() {
                    if seen.insert(key_name.clone()) {
                        batch_keys.push(key_name);
                    }
                }
            }
        }
        for chunk in batch_keys.chunks(100) {
            if tables.len() >= cap {
                break;
            }
            let cmds: Vec<Vec<&str>> = chunk.iter().map(|k| vec!["TYPE", k.as_str()]).collect();
            let types = client.pipeline(&cmds).await?;
            for (key, type_val) in chunk.iter().zip(types.into_iter()) {
                if tables.len() >= cap {
                    break;
                }
                let key_type = match type_val {
                    RespValue::Error(_) => continue,
                    other => other.as_lossy_string().unwrap_or_else(|| "none".into()),
                };
                if key_type == "none" {
                    continue;
                }
                tables.push(TableInfo {
                    schema: schema_label.clone(),
                    name: key.clone(),
                    table_type: key_type,
                    estimated_rows: None,
                    geometry_columns: Vec::new(),
                    distribution: None,
                    time_series_kind: None,
                    stable_name: None,
                });
            }
        }
        if next_cursor == "0" || next_cursor.is_empty() || tables.len() >= cap {
            break;
        }
        cursor = next_cursor;
    }

    Ok(tables)
}

pub(crate) async fn list_columns_with_sni(
    profile: &ConnectionProfile,
    original_host: Option<&str>,
    tunneled: bool,
    schema: &str,
    table: &str,
) -> Result<Vec<ColumnInfo>> {
    let ep = resolve_endpoint(profile, original_host, tunneled)?;
    let db_idx = if schema.trim().is_empty() {
        ep.db
    } else {
        parse_db_index(schema)?
    };
    let mut client = RedisClient::connect(profile, &ep).await?;
    let db_str = db_idx.to_string();
    call_checked_error(client.call(&["SELECT", &db_str]).await?)?;

    let meta_cmds = vec![
        vec!["TYPE", table],
        vec!["TTL", table],
        vec!["OBJECT", "ENCODING", table],
    ];
    let meta = client.pipeline(&meta_cmds).await?;
    let key_type = meta
        .first()
        .and_then(RespValue::as_lossy_string)
        .unwrap_or_else(|| "none".into());
    if key_type == "none" {
        return Ok(Vec::new());
    }
    let ttl_val = meta.get(1).and_then(RespValue::as_i64).unwrap_or(-2);
    let encoding_val = meta
        .get(2)
        .and_then(|v| match v {
            RespValue::Error(_) => None,
            other => other.as_lossy_string(),
        });

    let len_cmd = match key_type.as_str() {
        "string" => Some("STRLEN"),
        "hash" => Some("HLEN"),
        "list" => Some("LLEN"),
        "set" => Some("SCARD"),
        "zset" => Some("ZCARD"),
        "stream" => Some("XLEN"),
        _ => None,
    };
    let cardinality = if let Some(cmd) = len_cmd {
        match client.call(&[cmd, table]).await {
            Ok(v) => v.as_i64(),
            Err(_) => None,
        }
    } else {
        None
    };

    let mut cols = vec![
        ColumnInfo {
            name: "key".into(),
            data_type: key_type.clone(),
            nullable: false,
            primary_key: true,
            default_value: Some(table.to_string()),
        },
        ColumnInfo {
            name: "type".into(),
            data_type: "string".into(),
            nullable: false,
            primary_key: false,
            default_value: Some(key_type.clone()),
        },
        ColumnInfo {
            name: "ttl_seconds".into(),
            data_type: "integer".into(),
            nullable: false,
            primary_key: false,
            default_value: Some(ttl_val.to_string()),
        },
        ColumnInfo {
            name: "length".into(),
            data_type: "integer".into(),
            nullable: true,
            primary_key: false,
            default_value: cardinality.map(|n| n.to_string()),
        },
        ColumnInfo {
            name: "encoding".into(),
            data_type: "string".into(),
            nullable: true,
            primary_key: false,
            default_value: encoding_val,
        },
    ];

    if key_type == "hash" {
        if let Ok(RespValue::Array(Some(outer))) =
            client.call(&["HSCAN", table, "0", "COUNT", "50"]).await
        {
            if let Some(RespValue::Array(Some(items))) = outer.get(1) {
                let mut seen_fields = HashSet::new();
                for pair in items.chunks(2).take(50) {
                    if let Some(field) = pair[0].as_lossy_string() {
                        if seen_fields.insert(field.clone()) {
                            let val_preview = pair.get(1).and_then(RespValue::as_lossy_string);
                            cols.push(ColumnInfo {
                                name: format!("field:{field}"),
                                data_type: "hash_field".into(),
                                nullable: true,
                                primary_key: false,
                                default_value: val_preview,
                            });
                        }
                    }
                }
            }
        }
    }

    Ok(cols)
}

pub(crate) async fn execute_query_with_sni(
    profile: &ConnectionProfile,
    original_host: Option<&str>,
    tunneled: bool,
    input: &str,
    max_rows: usize,
) -> Result<QueryResult> {
    let items = execute_batch_with_sni(profile, original_host, tunneled, input, max_rows).await?;
    let last = items
        .into_iter()
        .last()
        .ok_or_else(|| DbError::Query("Redis 未执行任何命令".into()))?;
    match last.result {
        Ok(qr) => Ok(qr),
        Err(msg) => {
            if msg.contains("Redis Cluster 重定向") || msg.contains("阻塞/流式") {
                Err(DbError::Unsupported(msg))
            } else {
                Err(DbError::Query(msg))
            }
        }
    }
}

pub(crate) async fn execute_query_full_with_sni(
    profile: &ConnectionProfile,
    original_host: Option<&str>,
    tunneled: bool,
    input: &str,
) -> Result<QueryResult> {
    execute_query_with_sni(profile, original_host, tunneled, input, usize::MAX / 4).await
}

pub async fn list_clients(profile: &ConnectionProfile) -> Result<Vec<ActiveSession>> {
    let original_host = profile.host.clone();
    let tunneled = profile.ssh.as_ref().is_some_and(|s| s.enabled);
    let _tunnel = ssh_tunnel::open_if_configured(profile).await?;
    let ep = resolve_endpoint(&_tunnel.effective_profile, original_host.as_deref(), tunneled)?;
    let mut client = RedisClient::connect(&_tunnel.effective_profile, &ep).await?;
    let reply = call_checked_error(client.call(&["CLIENT", "LIST"]).await?)?;
    let text = reply.as_lossy_string().unwrap_or_default();
    let records = parse_client_list_text(&text);

    Ok(records
        .into_iter()
        .take(200)
        .map(|rec| {
            let id = rec.get("id").cloned().unwrap_or_default();
            let user = rec.get("user").cloned().unwrap_or_default();
            let host = rec.get("addr").cloned().unwrap_or_default();
            let database = rec
                .get("db")
                .map(|d| format!("db{d}"))
                .unwrap_or_default();
            let cmd = rec.get("cmd").cloned().unwrap_or_default();
            let flags = rec.get("flags").cloned().unwrap_or_else(|| "N".into());
            let duration_ms = rec
                .get("age")
                .and_then(|s| s.parse::<u64>().ok())
                .map(|s| s * 1000);
            ActiveSession {
                id,
                user,
                host,
                database,
                state: flags,
                duration_ms,
                wait_event: None,
                query_text: cmd,
                can_cancel: false,
                can_terminate: true,
            }
        })
        .collect())
}

pub async fn kill_client(profile: &ConnectionProfile, client_id: &str) -> Result<()> {
    let cid: u64 = client_id
        .trim()
        .parse()
        .map_err(|_| DbError::Query(format!("无效 Redis client id：{client_id}")))?;
    let original_host = profile.host.clone();
    let tunneled = profile.ssh.as_ref().is_some_and(|s| s.enabled);
    let _tunnel = ssh_tunnel::open_if_configured(profile).await?;
    let ep = resolve_endpoint(&_tunnel.effective_profile, original_host.as_deref(), tunneled)?;
    let mut client = RedisClient::connect(&_tunnel.effective_profile, &ep).await?;
    let cid_str = cid.to_string();
    call_checked_error(client.call(&["CLIENT", "KILL", "ID", &cid_str]).await?)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use storage_core::DatabaseEngine;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use uuid::Uuid;

    fn base_profile(port: u16) -> ConnectionProfile {
        let now = Utc::now();
        ConnectionProfile {
            id: Uuid::new_v4().to_string(),
            name: "redis-test".into(),
            engine: DatabaseEngine::Redis,
            host: Some("127.0.0.1".into()),
            port: Some(port),
            database: Some("0".into()),
            user: None,
            password: None,
            path: None,
            uri: None,
            encrypt: None,
            trust_server_certificate: None,
            ssl: false,
            tls_mode: TlsMode::Disable,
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

    #[test]
    fn resp2_parses_all_types_and_partial_chunks() {
        assert_eq!(
            parse_resp2(b"+PONG\r\n", 0).unwrap(),
            Some((RespValue::SimpleString("PONG".into()), 7))
        );
        assert_eq!(
            parse_resp2(b"-ERR bad\r\n", 0).unwrap(),
            Some((RespValue::Error("ERR bad".into()), 10))
        );
        assert_eq!(
            parse_resp2(b":42\r\n", 0).unwrap(),
            Some((RespValue::Integer(42), 5))
        );
        assert_eq!(
            parse_resp2(b"$0\r\n\r\n", 0).unwrap(),
            Some((RespValue::BulkString(Some(Vec::new())), 6))
        );
        assert_eq!(
            parse_resp2(b"$-1\r\n", 0).unwrap(),
            Some((RespValue::BulkString(None), 5))
        );
        assert_eq!(
            parse_resp2(b"*0\r\n", 0).unwrap(),
            Some((RespValue::Array(Some(Vec::new())), 4))
        );
        assert_eq!(
            parse_resp2(b"*-1\r\n", 0).unwrap(),
            Some((RespValue::Array(None), 5))
        );

        // Embedded CRLF inside bulk payload (e.g. INFO)
        let info_frame = b"$16\r\n# Server\r\na:1\r\nb\r\n";
        assert_eq!(
            parse_resp2(info_frame, 0).unwrap(),
            Some((
                RespValue::BulkString(Some(b"# Server\r\na:1\r\nb".to_vec())),
                info_frame.len()
            ))
        );

        // Incremental split chunk returns None until complete
        let nested = b"*2\r\n$3\r\nfoo\r\n:7\r\n";
        for cut in 0..nested.len() {
            assert_eq!(parse_resp2(&nested[..cut], 0).unwrap(), None);
        }
        assert_eq!(
            parse_resp2(nested, 0).unwrap(),
            Some((
                RespValue::Array(Some(vec![
                    RespValue::BulkString(Some(b"foo".to_vec())),
                    RespValue::Integer(7),
                ])),
                nested.len()
            ))
        );
    }

    #[test]
    fn resp2_enforces_max_nesting_depth() {
        let mut deep = Vec::new();
        for _ in 0..=65 {
            deep.extend_from_slice(b"*1\r\n");
        }
        deep.extend_from_slice(b":1\r\n");
        assert!(parse_resp2(&deep, 0).is_err());
    }

    #[test]
    fn tokenizer_handles_quotes_escapes_comments_and_errors() {
        let script = "\
            # comment line\r\n\
            -- sql comment\n\
            // slash comment\n\
            SET k1 \"hello; #world --notcomment\" \n\
            SET k2 'it\\'s \\\\ fine'\n\
            HGET k3 --flag\n\
            SET k4 \"line1\\nline2\\x41\"\n\
            SET empty \"\"\n\
        ";
        let cmds = split_redis_commands(script).unwrap();
        assert_eq!(cmds.len(), 5);
        assert_eq!(cmds[0], vec!["SET", "k1", "hello; #world --notcomment"]);
        assert_eq!(cmds[1], vec!["SET", "k2", "it's \\ fine"]);
        assert_eq!(cmds[2], vec!["HGET", "k3", "--flag"]);
        assert_eq!(cmds[3], vec!["SET", "k4", "line1\nline2A"]);
        assert_eq!(cmds[4], vec!["SET", "empty", ""]);

        assert!(split_redis_commands("SET k \"unclosed").is_err());
        assert!(split_redis_commands("SET k 'unclosed").is_err());
    }

    #[test]
    fn parses_redis_uris_and_preserves_empty_user_and_tunnel_sni() {
        let u1 = parse_redis_uri("rediss://:p%40ss%23word@redis.prod.internal:6380/2").unwrap();
        assert!(u1.tls);
        assert_eq!(u1.user, None);
        assert_eq!(u1.password.as_deref(), Some("p@ss#word"));
        assert_eq!(u1.host, "redis.prod.internal");
        assert_eq!(u1.port, Some(6380));
        assert_eq!(u1.database, Some(2));

        let u2 = parse_redis_uri("redis://alice:secret@[::1]:6379/db3").unwrap();
        assert!(!u2.tls);
        assert_eq!(u2.user.as_deref(), Some("alice"));
        assert_eq!(u2.password.as_deref(), Some("secret"));
        assert_eq!(u2.host, "::1");
        assert_eq!(u2.database, Some(3));

        let mut p = base_profile(54321);
        p.host = Some("127.0.0.1".into());
        p.tls_mode = TlsMode::VerifyFull;
        let ep = resolve_endpoint(&p, Some("redis.internal.corp"), true).unwrap();
        assert_eq!(ep.connect_host, "127.0.0.1");
        assert_eq!(ep.connect_port, 54321);
        assert_eq!(ep.sni_host, "redis.internal.corp");

        // Explicit non-empty profile.database overrides URI /db; None/blank uses URI /db
        let mut override_db = base_profile(6379);
        override_db.uri = Some("redis://:pw@127.0.0.1:6379/2".into());
        override_db.database = Some("db5".into());
        assert_eq!(resolve_endpoint(&override_db, None, false).unwrap().db, 5);

        override_db.database = None;
        assert_eq!(resolve_endpoint(&override_db, None, false).unwrap().db, 2);

        override_db.database = Some("   ".into());
        assert_eq!(resolve_endpoint(&override_db, None, false).unwrap().db, 2);
    }

    #[test]
    fn classifies_command_risk_correctly() {
        assert_eq!(classify_redis_command_risk("get", &["k"]), RedisCommandRisk::ReadOnly);
        assert_eq!(classify_redis_command_risk("SCAN", &["0"]), RedisCommandRisk::ReadOnly);
        assert_eq!(classify_redis_command_risk("CONFIG", &["GET", "databases"]), RedisCommandRisk::ReadOnly);
        assert_eq!(classify_redis_command_risk("CLIENT", &["LIST"]), RedisCommandRisk::ReadOnly);
        assert_eq!(classify_redis_command_risk("SET", &["k", "v"]), RedisCommandRisk::Write);
        assert_eq!(classify_redis_command_risk("EXPIRE", &["k", "60"]), RedisCommandRisk::Write);
        assert_eq!(classify_redis_command_risk("WAIT", &["1", "100"]), RedisCommandRisk::Write);
        assert_eq!(classify_redis_command_risk("DEL", &["k"]), RedisCommandRisk::Destructive);
        assert_eq!(classify_redis_command_risk("FLUSHALL", &[]), RedisCommandRisk::Destructive);
        assert_eq!(classify_redis_command_risk("CONFIG", &["SET", "a", "b"]), RedisCommandRisk::Destructive);
        assert_eq!(classify_redis_command_risk("CLIENT", &["KILL", "ID", "1"]), RedisCommandRisk::Destructive);
    }

    #[test]
    fn maps_info_hgetall_zrange_and_empty_scan_to_query_results() {
        let info_val = RespValue::BulkString(Some(
            b"# Server\r\nredis_version:7.2.4\r\nos:Linux\r\n# Clients\r\nconnected_clients:3\r\n"
                .to_vec(),
        ));
        let info_qr = resp_to_query_result(&["INFO".into()], &info_val, 100, 1);
        assert_eq!(info_qr.columns, vec!["section", "key", "value"]);
        assert_eq!(info_qr.rows.len(), 3);
        assert_eq!(info_qr.rows[0].get("section").and_then(Value::as_str), Some("Server"));
        assert_eq!(info_qr.rows[2].get("section").and_then(Value::as_str), Some("Clients"));

        let h_val = RespValue::Array(Some(vec![
            RespValue::BulkString(Some(b"f1".to_vec())),
            RespValue::BulkString(Some(b"v1".to_vec())),
        ]));
        let h_qr = resp_to_query_result(&["HGETALL".into(), "k".into()], &h_val, 100, 1);
        assert_eq!(h_qr.columns, vec!["field", "value"]);
        assert_eq!(h_qr.rows[0].get("field").and_then(Value::as_str), Some("f1"));

        let z_val = RespValue::Array(Some(vec![
            RespValue::BulkString(Some(b"m1".to_vec())),
            RespValue::BulkString(Some(b"1.5".to_vec())),
        ]));
        let z_qr = resp_to_query_result(
            &["ZRANGE".into(), "z".into(), "0".into(), "-1".into(), "WITHSCORES".into()],
            &z_val,
            100,
            1,
        );
        assert_eq!(z_qr.columns, vec!["member", "score"]);
        assert_eq!(z_qr.rows[0].get("score").and_then(Value::as_str), Some("1.5"));

        // Empty SCAN iteration must still emit 1 row with cursor + item: null
        let scan_empty = RespValue::Array(Some(vec![
            RespValue::BulkString(Some(b"42".to_vec())),
            RespValue::Array(Some(Vec::new())),
        ]));
        let scan_qr = resp_to_query_result(&["SCAN".into(), "0".into()], &scan_empty, 100, 1);
        assert_eq!(scan_qr.columns, vec!["cursor", "item"]);
        assert_eq!(scan_qr.rows.len(), 1);
        assert_eq!(scan_qr.rows[0].get("cursor").and_then(Value::as_str), Some("42"));
        assert_eq!(scan_qr.rows[0].get("item"), Some(&Value::Null));
    }

    #[tokio::test]
    async fn mock_tcp_roundtrip_handles_split_chunks_auth_select_and_errors() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();

        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = Vec::new();
            let mut tmp = [0u8; 256];
            let mut selected_db = 0;

            loop {
                while let Some((RespValue::Array(Some(args)), used)) = parse_resp2(&buf, 0).unwrap() {
                    buf.drain(..used);
                    let cmd = args[0].as_lossy_string().unwrap().to_ascii_uppercase();
                    let resp: &[u8] = match cmd.as_str() {
                        "AUTH" => {
                            assert_eq!(args.len(), 2, "empty-user URI must use 1-arg AUTH");
                            b"+OK\r\n"
                        }
                        "SELECT" => {
                            selected_db = args[1].as_lossy_string().unwrap().parse().unwrap();
                            b"+OK\r\n"
                        }
                        "PING" => {
                            // Write response split across 2 TCP writes to test chunked client parsing
                            sock.write_all(b"+PO").await.unwrap();
                            tokio::time::sleep(Duration::from_millis(10)).await;
                            b"NG\r\n"
                        }
                        "GET" => {
                            if selected_db == 2 {
                                b"$5\r\nhello\r\n"
                            } else {
                                b"$-1\r\n"
                            }
                        }
                        "CLUSTER_TEST" => b"-MOVED 3999 127.0.0.1:6381\r\n",
                        _ => b"-ERR unknown command\r\n",
                    };
                    sock.write_all(resp).await.unwrap();
                }
                let n = sock.read(&mut tmp).await.unwrap();
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&tmp[..n]);
            }
        });

        let mut p = base_profile(port);
        p.database = None;
        p.uri = Some(format!("redis://:s3cr3t@127.0.0.1:{port}/2"));
        let items = execute_batch(&p, "PING\nGET mykey\nCLUSTER_TEST\nPING", 100)
            .await
            .unwrap();
        assert_eq!(items.len(), 3, "stops on first error");
        assert_eq!(
            items[0].result.as_ref().unwrap().rows[0].get("result").and_then(Value::as_str),
            Some("PONG")
        );
        assert_eq!(
            items[1].result.as_ref().unwrap().rows[0].get("result").and_then(Value::as_str),
            Some("hello")
        );
        assert!(items[2].result.as_ref().unwrap_err().contains("Cluster"));

        // Blocking commands are rejected before execution
        let blocked = execute_batch(&p, "BLPOP mylist 0", 10).await;
        assert!(matches!(blocked, Err(DbError::Unsupported(_))));

        drop(server);
    }

    #[tokio::test]
    async fn list_tables_continues_scanning_past_expired_keys_until_limit() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();

        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = Vec::new();
            let mut tmp = [0u8; 512];

            loop {
                while let Some((RespValue::Array(Some(args)), used)) = parse_resp2(&buf, 0).unwrap() {
                    buf.drain(..used);
                    let cmd = args[0].as_lossy_string().unwrap().to_ascii_uppercase();
                    let resp: Vec<u8> = match cmd.as_str() {
                        "SELECT" => b"+OK\r\n".to_vec(),
                        "SCAN" => {
                            let cursor = args[1].as_lossy_string().unwrap();
                            if cursor == "0" {
                                b"*2\r\n$1\r\n1\r\n*3\r\n$9\r\nexpired:1\r\n$9\r\nexpired:2\r\n$9\r\nexpired:3\r\n".to_vec()
                            } else {
                                b"*2\r\n$1\r\n0\r\n*3\r\n$6\r\nlive:1\r\n$6\r\nlive:2\r\n$6\r\nlive:3\r\n".to_vec()
                            }
                        }
                        "TYPE" => {
                            let key = args[1].as_lossy_string().unwrap();
                            if key.starts_with("expired:") {
                                b"+none\r\n".to_vec()
                            } else {
                                b"+string\r\n".to_vec()
                            }
                        }
                        _ => b"-ERR unexpected\r\n".to_vec(),
                    };
                    sock.write_all(&resp).await.unwrap();
                }
                let n = sock.read(&mut tmp).await.unwrap();
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&tmp[..n]);
            }
        });

        let p = base_profile(port);
        let tables = list_tables_with_sni(&p, None, false, "db0", 2).await.unwrap();
        assert_eq!(tables.len(), 2);
        assert_eq!(tables[0].name, "live:1");
        assert_eq!(tables[1].name, "live:2");

        drop(server);
    }

    #[tokio::test]
    async fn tls_verify_ca_and_verify_full_ignore_trust_server_certificate() {
        const TEST_CERT_PEM: &str = "\
-----BEGIN CERTIFICATE-----\n\
MIIBQzCB66ADAgECAhQwMe38D+W9YNRd7Qbi31TFqXOlnzAKBggqhkjOPQQDAjAV\n\
MRMwEQYDVQQDDApyZWRpcy50ZXN0MB4XDTI1MDEwMTAwMDAwMFoXDTM5MTIyOTAw\n\
MDAwMFowFTETMBEGA1UEAwwKcmVkaXMudGVzdDBZMBMGByqGSM49AgEGCCqGSM49\n\
AwEHA0IABF5Hg8I0d1wc9I2CSENqr3e3nP37Bevj2V3g/Rk1TzBBTpL3K7qcorRt\n\
TA1zvBrb8fXRRvcHbtu4JRkNSfA3JrOjGTAXMBUGA1UdEQQOMAyCCnJlZGlzLnRl\n\
c3QwCgYIKoZIzj0EAwIDRwAwRAIgK95vgMGQMMNXUGFuerDTVZjrPu2aecwLoYAA\n\
sKKKo10CIGwkQIFuwICu28bg+DVr4PnfimkRsasu/LvsvlYhMkHT\n\
-----END CERTIFICATE-----\n";
        const TEST_KEY_PEM: &str = "\
-----BEGIN PRIVATE KEY-----\n\
MIGHAgEAMBMGByqGSM49AgEGCCqGSM49AwEHBG0wawIBAQQg2smybEs6+bZamb1b\n\
eoz0b171ecaIRh6v/6yNNLULPx2hRANCAAReR4PCNHdcHPSNgkhDaq93t5z9+wXr\n\
49ld4P0ZNU8wQU6S9yu6nKK0bUwNc7wa2/H10Ub3B27buCUZDUnwNyaz\n\
-----END PRIVATE KEY-----\n";

        let _ = rustls::crypto::ring::default_provider().install_default();
        let certs: Vec<_> = rustls_pemfile::certs(&mut TEST_CERT_PEM.as_bytes())
            .collect::<std::result::Result<Vec<_>, _>>()
            .unwrap();
        let key = rustls_pemfile::private_key(&mut TEST_KEY_PEM.as_bytes())
            .unwrap()
            .unwrap();
        let server_cfg = Arc::new(
            rustls::ServerConfig::builder()
                .with_no_client_auth()
                .with_single_cert(certs, key)
                .unwrap(),
        );
        let acceptor = tokio_rustls::TlsAcceptor::from(server_cfg);

        async fn try_handshake(
            acceptor: &tokio_rustls::TlsAcceptor,
            profile: &ConnectionProfile,
            mode: TlsMode,
            sni: &str,
        ) -> bool {
            let client_cfg = build_tls_config(profile, mode).unwrap();
            let connector = TlsConnector::from(Arc::new(client_cfg));
            let (client_io, server_io) = tokio::io::duplex(8192);
            let acc = acceptor.clone();
            let server_task = tokio::spawn(async move {
                let _ = acc.accept(server_io).await;
            });
            let server_name = ServerName::try_from(sni.to_string()).unwrap();
            let ok = connector.connect(server_name, client_io).await.is_ok();
            let _ = server_task.await;
            ok
        }

        // VerifyCa & VerifyFull with untrusted self-signed cert MUST fail even if trust_server_certificate = Some(true)
        let mut untrusted = base_profile(6379);
        untrusted.trust_server_certificate = Some(true);
        assert!(try_handshake(&acceptor, &untrusted, TlsMode::Require, "wrong.host").await);
        assert!(!try_handshake(&acceptor, &untrusted, TlsMode::VerifyCa, "redis.test").await);
        assert!(!try_handshake(&acceptor, &untrusted, TlsMode::VerifyFull, "redis.test").await);

        // With matching CA PEM: VerifyCa accepts wrong hostname; VerifyFull enforces hostname
        let mut with_ca = base_profile(6379);
        with_ca.tls_ca_pem = Some(TEST_CERT_PEM.into());
        with_ca.trust_server_certificate = Some(true);
        assert!(try_handshake(&acceptor, &with_ca, TlsMode::VerifyCa, "wrong.host").await);
        assert!(!try_handshake(&acceptor, &with_ca, TlsMode::VerifyFull, "wrong.host").await);
        assert!(try_handshake(&acceptor, &with_ca, TlsMode::VerifyFull, "redis.test").await);
    }
}
