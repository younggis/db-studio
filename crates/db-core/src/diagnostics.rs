//! Unified connection error diagnostics for DB Studio Next (Rust edition).
//!
//! Produces clear, credential-redacted, actionable Chinese diagnostics for
//! MongoDB (including multi-host replicaSet TCP probes) and all relational /
//! analytical / KV engines when a connection test fails.

use std::time::{Duration, Instant};

use storage_core::{ConnectionProfile, DatabaseEngine};
use tokio::net::TcpStream;
use tokio::time::timeout;

const DEFAULT_PROBE_TIMEOUT: Duration = Duration::from_millis(2500);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TcpProbeStatus {
    Reachable,
    Refused,
    HostUnreachable,
    Timeout,
    DnsError,
    Other,
}

#[derive(Debug, Clone)]
pub struct TcpProbeResult {
    pub host: String,
    pub port: u16,
    pub status: TcpProbeStatus,
    pub latency_ms: u64,
    pub detail: Option<String>,
}

fn engine_label(engine: DatabaseEngine) -> &'static str {
    match engine {
        DatabaseEngine::Mongodb => "MongoDB",
        DatabaseEngine::Postgres => "PostgreSQL",
        DatabaseEngine::Mysql => "MySQL",
        DatabaseEngine::Mariadb => "MariaDB",
        DatabaseEngine::Sqlserver => "SQL Server",
        DatabaseEngine::Oracle => "Oracle",
        DatabaseEngine::Redis => "Redis",
        DatabaseEngine::Sqlite => "SQLite",
        DatabaseEngine::Duckdb => "DuckDB",
        DatabaseEngine::Clickhouse => "ClickHouse",
        DatabaseEngine::Trino => "Trino",
        DatabaseEngine::Elasticsearch => "Elasticsearch",
        DatabaseEngine::Dm8 => "达梦 DM8",
        DatabaseEngine::Hive => "Hive",
        DatabaseEngine::Doris => "Doris",
        DatabaseEngine::Starrocks => "StarRocks",
        DatabaseEngine::Tidb => "TiDB",
        DatabaseEngine::Kingbase => "KingbaseES",
        DatabaseEngine::Opengauss => "openGauss",
    }
}

fn default_port(engine: DatabaseEngine) -> Option<u16> {
    match engine {
        DatabaseEngine::Mongodb => Some(27017),
        DatabaseEngine::Postgres | DatabaseEngine::Kingbase | DatabaseEngine::Opengauss => Some(5432),
        DatabaseEngine::Mysql | DatabaseEngine::Mariadb => Some(3306),
        DatabaseEngine::Doris | DatabaseEngine::Starrocks => Some(9030),
        DatabaseEngine::Tidb => Some(4000),
        DatabaseEngine::Sqlserver => Some(1433),
        DatabaseEngine::Oracle => Some(1521),
        DatabaseEngine::Redis => Some(6379),
        DatabaseEngine::Clickhouse => Some(8123),
        DatabaseEngine::Trino => Some(8080),
        DatabaseEngine::Elasticsearch => Some(9200),
        DatabaseEngine::Dm8 => Some(5236),
        DatabaseEngine::Sqlite | DatabaseEngine::Duckdb | DatabaseEngine::Hive => None,
    }
}

fn classify_network_error(text: &str) -> Option<TcpProbeStatus> {
    let upper = text.to_ascii_uppercase();
    if upper.contains("EHOSTUNREACH")
        || upper.contains("ENETUNREACH")
        || upper.contains("NO ROUTE TO HOST")
        || upper.contains("NETWORK IS UNREACHABLE")
        || upper.contains("10065")
    {
        return Some(TcpProbeStatus::HostUnreachable);
    }
    if upper.contains("ECONNREFUSED")
        || upper.contains("CONNECTION REFUSED")
        || upper.contains("ACTIVELY REFUSED")
        || upper.contains("10061")
    {
        return Some(TcpProbeStatus::Refused);
    }
    if upper.contains("ETIMEDOUT")
        || upper.contains("TIMED OUT")
        || upper.contains("TIMEOUT")
        || upper.contains("DEADLINE HAS ELAPSED")
        || upper.contains("10060")
    {
        return Some(TcpProbeStatus::Timeout);
    }
    if upper.contains("ENOTFOUND")
        || upper.contains("EAI_AGAIN")
        || upper.contains("LOOKUP ADDRESS")
        || upper.contains("NO SUCH HOST")
        || upper.contains("FAILED TO LOOKUP")
        || upper.contains("DNS")
        || upper.contains("UNKNOWN HOST")
    {
        return Some(TcpProbeStatus::DnsError);
    }
    None
}

fn probe_status_label(probe: &TcpProbeResult) -> String {
    match probe.status {
        TcpProbeStatus::Reachable => format!("✓ TCP 可达（{} ms）", probe.latency_ms),
        TcpProbeStatus::Refused => "✗ 端口拒绝连接（Connection refused）".into(),
        TcpProbeStatus::HostUnreachable => "✗ 路由不可达（No route to host）".into(),
        TcpProbeStatus::Timeout => format!("✗ 连接超时（>{} ms）", probe.latency_ms),
        TcpProbeStatus::DnsError => "✗ DNS 解析失败（域名无法解析）".into(),
        TcpProbeStatus::Other => format!(
            "✗ 不可达（{}）",
            probe.detail.as_deref().unwrap_or("未知网络错误")
        ),
    }
}

pub fn redact_credentials(text: &str) -> String {
    let mut out = text.to_string();
    for scheme in [
        "mongodb+srv://",
        "mongodb://",
        "postgresql://",
        "postgres://",
        "mysql://",
        "mariadb://",
        "rediss://",
        "redis://",
        "sqlserver://",
        "mssql://",
    ] {
        let mut search_from = 0;
        while let Some(rel) = out[search_from..].find(scheme) {
            let start = search_from + rel + scheme.len();
            let rest = &out[start..];
            let end = rest
                .find(|c: char| c == '/' || c == '?' || c == '#' || c.is_whitespace())
                .unwrap_or(rest.len());
            let authority = &rest[..end];
            if let Some(at_pos) = authority.rfind('@') {
                let replace_end = start + at_pos;
                out.replace_range(start..replace_end, "***");
                search_from = start + 4;
            } else {
                search_from = start + end;
            }
        }
    }
    out
}

fn is_auth_error(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("authentication failed")
        || lower.contains("auth failed")
        || lower.contains("invalid password")
        || lower.contains("wrongpass")
        || lower.contains("noauth")
        || lower.contains("password authentication failed")
        || lower.contains("access denied for user")
        || lower.contains("login failed for user")
        || lower.contains("ora-01017")
        || lower.contains("code 18")
        || lower.contains("sasl")
        || lower.contains("unauthorized")
        || lower.contains("401")
}

fn is_tls_error(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("certificate")
        || lower.contains("ssl")
        || lower.contains("tls")
        || lower.contains("handshake")
}

fn is_missing_database_error(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    (lower.contains("database") && lower.contains("does not exist"))
        || lower.contains("unknown database")
        || lower.contains("ora-12514")
        || lower.contains("ora-12505")
        || lower.contains("cannot open database")
}

fn split_host_port(entry: &str, fallback_port: u16) -> Option<(String, u16)> {
    let trimmed = entry.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.starts_with('[') {
        let close = trimmed.find(']')?;
        let host = trimmed[1..close].trim().to_string();
        if host.is_empty() {
            return None;
        }
        let rest = &trimmed[close + 1..];
        let port = if let Some(p) = rest.strip_prefix(':') {
            p.parse::<u16>().ok().filter(|&p| p >= 1)?
        } else if rest.is_empty() {
            fallback_port
        } else {
            return None;
        };
        return Some((host, port));
    }
    if let Some(colon) = trimmed.rfind(':') {
        let host = trimmed[..colon].trim().to_string();
        let port_str = trimmed[colon + 1..].trim();
        let port = port_str.parse::<u16>().ok().filter(|&p| p >= 1)?;
        if host.is_empty() {
            return None;
        }
        Some((host, port))
    } else {
        Some((trimmed.to_string(), fallback_port))
    }
}

/// Parses a MongoDB URI into `(targets, replica_set, is_srv)` without exposing credentials.
pub fn parse_mongo_uri_targets(uri: &str) -> Result<(Vec<(String, u16)>, Option<String>, bool), String> {
    let trimmed = uri.trim();
    let (is_srv, rest) = if let Some(r) = trimmed.strip_prefix("mongodb+srv://") {
        (true, r)
    } else if let Some(r) = trimmed.strip_prefix("mongodb://") {
        (false, r)
    } else {
        return Err("MongoDB URI 协议头错误，必须以 mongodb:// 或 mongodb+srv:// 开头。".into());
    };
    if trimmed.chars().any(char::is_whitespace) {
        return Err("MongoDB URI 中包含未转义的空格或换行符。".into());
    }
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    let host_list = match authority.rfind('@') {
        Some(idx) => &authority[idx + 1..],
        None => authority,
    };
    if host_list.is_empty() {
        return Err("MongoDB URI 缺少主机地址（若密码包含 @、:、/、? 等特殊字符，请先进行 URL 编码，例如 @ 写为 %40）。".into());
    }
    let raw_hosts: Vec<&str> = host_list.split(',').map(str::trim).collect();
    if raw_hosts.iter().any(|h| h.is_empty()) {
        return Err("MongoDB URI 主机列表中存在空节点（例如末尾多写了逗号）。".into());
    }
    if is_srv && raw_hosts.len() != 1 {
        return Err("mongodb+srv:// 协议只能填写一个 DNS 域名，多节点地址请改用 mongodb://。".into());
    }
    let mut targets = Vec::with_capacity(raw_hosts.len());
    for entry in raw_hosts {
        let parsed = split_host_port(entry, 27017)
            .ok_or_else(|| "MongoDB URI 中存在非法的主机名或端口（端口必须是 1–65535 的整数；若密码包含 : 请编码为 %3A）。".to_string())?;
        targets.push(parsed);
    }
    let replica_set = rest
        .find('?')
        .and_then(|q| {
            let query = rest[q + 1..].split('#').next().unwrap_or("");
            query.split('&').find_map(|pair| {
                let (k, v) = pair.split_once('=')?;
                if k == "replicaSet" && !v.trim().is_empty() {
                    Some(v.trim().to_string())
                } else {
                    None
                }
            })
        });
    Ok((targets, replica_set, is_srv))
}

pub fn format_mongo_uri_error(reason: &str) -> String {
    format!(
        "{reason}\n正确格式示例：mongodb://user:password@host1:27017,host2:27017/mydb?authSource=admin&replicaSet=rs0"
    )
}

pub async fn probe_tcp(host: &str, port: u16, limit: Duration) -> TcpProbeResult {
    let clean_host = host.trim().trim_start_matches('[').trim_end_matches(']').to_string();
    let started = Instant::now();
    let target = if clean_host.contains(':') {
        format!("[{clean_host}]:{port}")
    } else {
        format!("{clean_host}:{port}")
    };
    match timeout(limit, TcpStream::connect(&target)).await {
        Ok(Ok(_stream)) => TcpProbeResult {
            host: clean_host,
            port,
            status: TcpProbeStatus::Reachable,
            latency_ms: started.elapsed().as_millis() as u64,
            detail: None,
        },
        Ok(Err(err)) => {
            let msg = err.to_string();
            let status = classify_network_error(&msg).unwrap_or(TcpProbeStatus::Other);
            TcpProbeResult {
                host: clean_host,
                port,
                status,
                latency_ms: started.elapsed().as_millis() as u64,
                detail: Some(msg),
            }
        }
        Err(_) => TcpProbeResult {
            host: clean_host,
            port,
            status: TcpProbeStatus::Timeout,
            latency_ms: started.elapsed().as_millis() as u64,
            detail: Some(format!("Timed out after {} ms", limit.as_millis())),
        },
    }
}

pub async fn diagnose_mongo_error(uri: &str, raw_error: &str) -> String {
    let clean_error = redact_credentials(raw_error);
    let lower = clean_error.to_ascii_lowercase();
    if lower.contains("invalid uri") || lower.contains("connection string") && lower.contains("invalid") {
        if let Err(reason) = parse_mongo_uri_targets(uri) {
            return format!("{}\n原始信息：{clean_error}", format_mongo_uri_error(&reason));
        }
        return format!("{}\n原始信息：{clean_error}", format_mongo_uri_error("MongoDB URI 格式无效。"));
    }

    if is_auth_error(&clean_error) {
        return format!(
            "MongoDB 认证失败\n原始信息：{clean_error}\n\n可能原因与建议：\n1. 请检查用户名和密码是否正确；若密码含 @、:、/、? 等字符，需 URL 编码（如 @ 写为 %40）。\n2. 请核对 authSource（常见为 admin 或业务库名）与 authMechanism（如 SCRAM-SHA-1 / SCRAM-SHA-256）。"
        );
    }
    if is_tls_error(&clean_error) {
        return format!(
            "MongoDB TLS/SSL 握手或证书校验失败\n原始信息：{clean_error}\n\n建议：确认服务端是否启用 TLS，并检查 URI 中的 tls / ssl 参数与证书配置。"
        );
    }

    let (targets, replica_set, is_srv) = match parse_mongo_uri_targets(uri) {
        Ok(v) => v,
        Err(reason) => return format!("{}\n原始信息：{clean_error}", format_mongo_uri_error(&reason)),
    };

    if is_srv || targets.is_empty() {
        return format!(
            "MongoDB 连接失败\n原始信息：{clean_error}\n\n建议：请检查 SRV 域名解析、网络/VPN 及防火墙策略。"
        );
    }

    let probes = futures_util::future::join_all(
        targets
            .iter()
            .map(|(h, p)| probe_tcp(h, *p, DEFAULT_PROBE_TIMEOUT)),
    )
    .await;

    let reachable = probes.iter().filter(|p| p.status == TcpProbeStatus::Reachable).count();
    let total = probes.len();
    let unreachable = total.saturating_sub(reachable);

    let headline = if unreachable == total {
        "MongoDB 所有节点均不可达"
    } else if total > 1 && reachable > 0 && unreachable > 0 {
        "MongoDB 副本集节点部分不可达"
    } else {
        "MongoDB 连接超时或无法选中可用节点"
    };

    let mut lines = vec![headline.to_string(), "".into(), "节点状态：".into()];
    for p in &probes {
        lines.push(format!("- {}:{}  {}", p.host, p.port, probe_status_label(p)));
    }
    lines.push("".into());
    lines.push("可能原因与建议：".into());
    if total > 1 && reachable > 0 && unreachable > 0 {
        lines.push(format!(
            "1. 当前仅 {reachable}/{total} 个节点可达；若主节点（Primary）位于不可达节点上，replicaSet 模式将无法完成选主。"
        ));
        lines.push("2. 请联系网络/运维排查不可达节点的 27017 端口路由与防火墙策略。".into());
        lines.push("3. 如需临时验证连通性，可仅保留可达节点并移除 replicaSet 参数、加上 directConnection=true（直连单个节点，注意区分主从）。".into());
    } else if unreachable == total {
        lines.push("1. 请检查网络/VPN、防火墙放行规则及 MongoDB 服务是否已启动并监听对应地址。".into());
    } else if replica_set.is_some() {
        lines.push("1. 节点 TCP 可达但无法完成连接/选主，请检查副本集名、成员广告地址解析及服务端 MongoDB 版本兼容性。".into());
    } else {
        lines.push("1. 节点 TCP 可达但握手失败，请检查 MongoDB 协议版本、认证机制与超时设置。".into());
    }
    lines.push(format!("原始信息：{clean_error}"));
    lines.join("\n")
}

pub async fn diagnose_connection_error(profile: &ConnectionProfile, raw_error: &str) -> String {
    if profile.engine == DatabaseEngine::Mongodb {
        let uri = profile
            .uri
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| {
                let host = profile.host.as_deref().unwrap_or("127.0.0.1");
                let port = profile.port.unwrap_or(27017);
                format!("mongodb://{host}:{port}/")
            });
        return diagnose_mongo_error(&uri, raw_error).await;
    }

    let label = engine_label(profile.engine);
    let clean_error = redact_credentials(raw_error);

    if matches!(profile.engine, DatabaseEngine::Sqlite | DatabaseEngine::Duckdb) {
        return format!(
            "{label} 文件打开失败\n原始信息：{clean_error}\n建议：请检查文件路径是否存在、是否包含非法字符以及当前账号是否有读写权限。"
        );
    }

    if is_auth_error(&clean_error) {
        let mut hints = vec!["1. 请检查用户名和密码是否正确。"];
        match profile.engine {
            DatabaseEngine::Postgres | DatabaseEngine::Kingbase | DatabaseEngine::Opengauss => {
                hints.push("2. 检查 pg_hba.conf 是否允许当前来源 IP 与认证方式。");
            }
            DatabaseEngine::Mysql | DatabaseEngine::Mariadb => {
                hints.push("2. 检查该用户是否授权从当前 IP 访问（如 'user'@'%'）。");
            }
            DatabaseEngine::Sqlserver => {
                hints.push("2. 确认 SQL Server 已启用 SQL 身份验证模式。");
            }
            DatabaseEngine::Oracle => {
                hints.push("2. 核对 Oracle 用户名、密码及账号是否被锁定。");
            }
            DatabaseEngine::Redis => {
                hints.push("2. 核对 Redis 密码 / ACL 用户名及 URI 中的凭据编码。");
            }
            _ => {}
        }
        return format!(
            "{label} 认证失败\n原始信息：{clean_error}\n\n可能原因与建议：\n{}",
            hints.join("\n")
        );
    }

    if is_missing_database_error(&clean_error) {
        return format!(
            "{label} 目标数据库或服务名不存在\n原始信息：{clean_error}\n建议：请检查默认数据库 / 服务名拼写（例如 PostgreSQL 数据库名、Oracle 服务名 FREEPDB1）。"
        );
    }

    if is_tls_error(&clean_error) {
        return format!(
            "{label} TLS/SSL 握手或证书校验失败\n原始信息：{clean_error}\n建议：请检查 TLS 模式、自签名证书选项及 CA 证书配置。"
        );
    }

    if let Some(net_status) = classify_network_error(&clean_error) {
        if let (Some(host), Some(port)) = (
            profile.host.as_deref().map(str::trim).filter(|s| !s.is_empty()),
            profile.port.or_else(|| default_port(profile.engine)),
        ) {
            let probe = probe_tcp(host, port, DEFAULT_PROBE_TIMEOUT).await;
            let headline = match net_status {
                TcpProbeStatus::DnsError => format!("{label} 主机名解析失败"),
                TcpProbeStatus::Refused => format!("{label} 端口拒绝连接"),
                TcpProbeStatus::HostUnreachable => format!("{label} 路由不可达"),
                _ => format!("{label} 连接超时"),
            };
            return format!(
                "{headline}\n目标节点：{}:{}  {}\n原始信息：{clean_error}\n\n可能原因与建议：\n1. 请确认主机地址和端口是否正确，以及目标数据库服务是否已启动。\n2. 请检查本机网络/VPN 及防火墙策略是否放行该端口。",
                probe.host,
                probe.port,
                probe_status_label(&probe)
            );
        }
    }

    format!("{label} 连接失败：{clean_error}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_multi_host_mongo_uri_without_exposing_credentials() {
        let uri = "mongodb://root:Mondb%402026@10.110.39.199:27017,10.110.39.200:27017,10.110.39.201:27017/ans_platform?authSource=admin&replicaSet=rs0";
        let (targets, rs, is_srv) = parse_mongo_uri_targets(uri).unwrap();
        assert_eq!(targets.len(), 3);
        assert_eq!(targets[0], ("10.110.39.199".into(), 27017));
        assert_eq!(targets[2], ("10.110.39.201".into(), 27017));
        assert_eq!(rs.as_deref(), Some("rs0"));
        assert!(!is_srv);
    }

    #[test]
    fn redacts_uri_credentials_in_error_messages() {
        let raw = "failed connecting to mongodb://root:Secret%40123@10.0.0.1:27017/ans_platform";
        let redacted = redact_credentials(raw);
        assert!(redacted.contains("mongodb://***@10.0.0.1:27017/ans_platform"));
        assert!(!redacted.contains("Secret"));
        assert!(!redacted.contains("root:"));
    }

    #[test]
    fn validates_bad_mongo_uris_with_clear_messages() {
        assert!(parse_mongo_uri_targets("postgres://127.0.0.1/db").unwrap_err().contains("协议头错误"));
        assert!(parse_mongo_uri_targets("mongodb:///db").unwrap_err().contains("缺少主机地址"));
        assert!(parse_mongo_uri_targets("mongodb+srv://a.com,b.com/db").unwrap_err().contains("只能填写一个"));
    }

    #[test]
    fn classifies_network_and_auth_errors() {
        assert_eq!(classify_network_error("No route to host (os error 113)"), Some(TcpProbeStatus::HostUnreachable));
        assert_eq!(classify_network_error("Connection refused (os error 111)"), Some(TcpProbeStatus::Refused));
        assert_eq!(classify_network_error("timed out waiting for server"), Some(TcpProbeStatus::Timeout));
        assert!(is_auth_error("ORA-01017: invalid username/password"));
        assert!(is_missing_database_error("ORA-12514: TNS:listener does not currently know of service requested"));
    }
}
