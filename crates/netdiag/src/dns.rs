//! 多 DNS 服务器对比查询（A / AAAA / CNAME / MX / TXT / NS / SOA）。

use std::net::SocketAddr;
use std::time::Duration;

use anyhow::Result;
use hickory_resolver::config::{NameServerConfig, ResolverConfig, ResolverOpts};
use hickory_resolver::net::runtime::TokioRuntimeProvider;
use hickory_resolver::TokioResolver;

use crate::models::DnsLookupResult;

pub const DNS_SERVERS: &[(&str, &str)] = &[
    ("system", "系统默认"),
    ("223.5.5.5", "阿里 DNS"),
    ("1.1.1.1", "Cloudflare"),
    ("8.8.8.8", "Google"),
];

pub fn parse_record_type(input: &str) -> hickory_resolver::proto::rr::RecordType {
    use hickory_resolver::proto::rr::RecordType;
    match input.trim().to_ascii_uppercase().as_str() {
        "AAAA" => RecordType::AAAA,
        "CNAME" => RecordType::CNAME,
        "MX" => RecordType::MX,
        "TXT" => RecordType::TXT,
        "NS" => RecordType::NS,
        "SOA" => RecordType::SOA,
        "PTR" => RecordType::PTR,
        _ => RecordType::A,
    }
}

fn resolver_for(server: &str) -> Result<TokioResolver> {
    if server.eq_ignore_ascii_case("system") || server.trim().is_empty() {
        return TokioResolver::builder_tokio()
            .map_err(|err| anyhow::anyhow!("failed to build system resolver: {err}"))?
            .build()
            .map_err(|err| anyhow::anyhow!("failed to build system resolver: {err}"));
    }
    let addr: SocketAddr = if server.contains(':') {
        server.parse()?
    } else {
        format!("{server}:53").parse()?
    };
    let config = ResolverConfig::from_parts(
        None,
        vec![],
        vec![NameServerConfig::udp(addr.ip())],
    );
    let mut opts = ResolverOpts::default();
    opts.timeout = Duration::from_secs(3);
    let mut builder = TokioResolver::builder_with_config(config, TokioRuntimeProvider::default());
    *builder.options_mut() = opts;
    builder
        .build()
        .map_err(|err| anyhow::anyhow!("failed to build resolver: {err}"))
}

pub async fn dns_lookup(
    domain: &str,
    record_type: &str,
    server: &str,
) -> DnsLookupResult {
    let started = std::time::Instant::now();
    let mut result = DnsLookupResult {
        domain: domain.to_owned(),
        record_type: record_type.to_ascii_uppercase(),
        server: server.to_owned(),
        values: Vec::new(),
        latency_ms: 0.0,
        error: None,
    };
    match resolver_for(server) {
        Err(err) => result.error = Some(err.to_string()),
        Ok(resolver) => {
            let record = parse_record_type(record_type);
            match tokio::time::timeout(Duration::from_secs(5), resolver.lookup(domain, record)).await {
                Ok(Ok(lookup)) => {
                    result.values = lookup.answers().iter().map(|item| item.data.to_string()).collect();
                }
                Ok(Err(err)) => result.error = Some(err.to_string()),
                Err(_) => result.error = Some("DNS query timeout".to_owned()),
            }
        }
    }
    result.latency_ms = started.elapsed().as_secs_f64() * 1000.0;
    result
}

pub async fn dns_compare(
    domain: &str,
    record_type: &str,
) -> Vec<DnsLookupResult> {
    let mut tasks = Vec::with_capacity(DNS_SERVERS.len());
    for &(server, _) in DNS_SERVERS {
        let domain = domain.to_owned();
        let record_type = record_type.to_owned();
        let server = server.to_owned();
        tasks.push(tokio::spawn(async move {
            dns_lookup(&domain, &record_type, &server).await
        }));
    }
    let mut results = Vec::with_capacity(tasks.len());
    for task in tasks {
        if let Ok(item) = task.await {
            results.push(item);
        }
    }
    results
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_record_types() {
        assert_eq!(parse_record_type("A"), hickory_resolver::proto::rr::RecordType::A);
        assert_eq!(parse_record_type("mx"), hickory_resolver::proto::rr::RecordType::MX);
        assert_eq!(parse_record_type("unknown"), hickory_resolver::proto::rr::RecordType::A);
    }

    #[test]
    fn builds_resolvers_for_all_servers() {
        for (server, _) in DNS_SERVERS {
            assert!(resolver_for(server).is_ok(), "server={server}");
        }
        assert!(resolver_for("bad-server").is_err());
    }

    #[tokio::test]
    async fn queries_localhost_via_system_resolver() {
        let result = dns_lookup("localhost", "A", "system").await;
        assert_eq!(result.domain, "localhost");
        assert!(result.latency_ms >= 0.0);
        if result.error.is_none() {
            assert!(!result.values.is_empty());
        }
    }
}
