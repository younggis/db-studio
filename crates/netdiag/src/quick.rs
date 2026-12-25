//! 一键诊断：DNS → IP 归属地 → TCP 连通性 → TLS 证书，并给出中文诊断结论。

use anyhow::{anyhow, Context, Result};

use crate::dns::dns_lookup;
use crate::ip_info::{ip_location, local_interfaces};
use crate::models::{QuickDiagnoseReport, TcpPingResult, TlsCertReport};
use crate::tcping::tcping;
use crate::tls::inspect_tls;

fn parse_target(url: &str) -> Result<(String, u16, bool)> {
    let with_scheme = if url.contains("://") {
        url.to_owned()
    } else {
        let port = url.rsplit_once(':').and_then(|(_, p)| p.parse::<u16>().ok());
        let scheme = if port == Some(443) || port == Some(8443) {
            "https"
        } else {
            "http"
        };
        format!("{scheme}://{url}")
    };
    let parsed = url::Url::parse(&with_scheme).context("invalid target URL")?;
    let host = parsed
        .host_str()
        .ok_or_else(|| anyhow!("target has no host"))?
        .to_owned();
    let secure = parsed.scheme() == "https";
    let port = parsed
        .port_or_known_default()
        .unwrap_or(if secure { 443 } else { 80 });
    Ok((host, port, secure))
}

pub async fn quick_diagnose(url: &str, timeout_ms: u64) -> Result<QuickDiagnoseReport> {
    let (host, port, secure) = parse_target(url)?;
    quick_diagnose_inner(&host, port, secure, 1, timeout_ms).await
}

/// 面向数据库 / SSH 连接场景的一键诊断（host:port，非 HTTP URL）。
/// 一次性执行 DNS 解析、TCPing（3 次取最佳）、可选 TLS 探测与本机出口网卡检查。
pub async fn quick_diagnose_host_port(
    host: &str,
    port: u16,
    timeout_ms: u64,
) -> Result<QuickDiagnoseReport> {
    let host = host.trim().trim_matches(['[', ']']);
    if host.is_empty() {
        return Err(anyhow!("target host cannot be empty"));
    }
    let secure = matches!(port, 443 | 8443 | 6443);
    quick_diagnose_inner(host, port, secure, 3, timeout_ms).await
}

async fn quick_diagnose_inner(
    host: &str,
    port: u16,
    secure: bool,
    tcp_attempts: usize,
    timeout_ms: u64,
) -> Result<QuickDiagnoseReport> {
    let is_ip = host.parse::<std::net::IpAddr>().is_ok();
    let (dns_ips, dns_error) = if is_ip {
        (vec![host.to_owned()], None)
    } else {
        let dns = dns_lookup(host, "A", "system").await;
        (dns.values, dns.error)
    };
    let primary_ip = dns_ips
        .first()
        .cloned()
        .unwrap_or_else(|| if is_ip { host.to_owned() } else { String::new() });
    let ip_loc = if primary_ip.is_empty() {
        None
    } else {
        ip_location(&primary_ip)
    };

    let target_for_tcp = if primary_ip.is_empty() {
        host.to_owned()
    } else {
        primary_ip.clone()
    };

    let mut tcp_check = TcpPingResult::new(&target_for_tcp, port);
    let mut best_latency: Option<f64> = None;
    let attempts = tcp_attempts.max(1);
    for _ in 0..attempts {
        let sample = tcping(&target_for_tcp, port, timeout_ms).await;
        if sample.reachable {
            tcp_check.reachable = true;
            if let Some(ms) = sample.latency_ms {
                best_latency = Some(best_latency.map_or(ms, |cur| cur.min(ms)));
            }
            tcp_check.error = None;
        } else if !tcp_check.reachable {
            tcp_check.error = sample.error;
        }
    }
    tcp_check.latency_ms = best_latency;

    let tls_check: Option<TlsCertReport> = if secure && tcp_check.reachable {
        inspect_tls(&format!("{host}:{port}"), timeout_ms).await.ok()
    } else {
        None
    };

    let local_iface_count = local_interfaces().map(|list| list.len()).unwrap_or(0);

    let mut summary_parts = Vec::new();
    if is_ip {
        summary_parts.push(format!("目标为 IP 地址 {host}"));
    } else if dns_error.is_some() || dns_ips.is_empty() {
        summary_parts.push(format!(
            "DNS 解析失败：{}",
            dns_error.unwrap_or_else(|| "无 A 记录".to_owned())
        ));
    } else {
        summary_parts.push(format!("DNS 解析成功（{} 个 IPv4）", dns_ips.len()));
    }
    summary_parts.push(if tcp_check.reachable {
        format!(
            "TCP {host}:{port} 可达，延迟 {:.1}ms",
            tcp_check.latency_ms.unwrap_or(0.0)
        )
    } else {
        format!(
            "TCP {host}:{port} 不可达（{}），请检查目标服务是否监听及安全组/防火墙策略",
            tcp_check.error.clone().unwrap_or_else(|| "连接失败".to_owned())
        )
    });
    if let Some(cert) = &tls_check {
        summary_parts.push(format!(
            "TLS {}，证书剩余 {} 天，颁发者 {}",
            cert.negotiated_protocol, cert.days_remaining, cert.issuer
        ));
    } else if secure && tcp_check.reachable {
        summary_parts.push("TLS 证书未能获取（可能为明文协议或握手失败）".to_owned());
    }
    if local_iface_count > 0 {
        summary_parts.push(format!("本机检测到 {local_iface_count} 个网卡接口"));
    }

    Ok(QuickDiagnoseReport {
        target_host: host.to_owned(),
        target_port: port,
        dns_ips,
        ip_location: ip_loc,
        tcp_check,
        tls_check,
        summary: summary_parts.join("；"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_targets() {
        let (host, port, secure) = parse_target("https://example.com/api").unwrap();
        assert_eq!(host, "example.com");
        assert_eq!(port, 443);
        assert!(secure);
        let (host, port, secure) = parse_target("127.0.0.1:8080").unwrap();
        assert_eq!(host, "127.0.0.1");
        assert_eq!(port, 8080);
        assert!(!secure);
    }

    #[tokio::test]
    async fn diagnoses_local_service() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let report = quick_diagnose(&format!("http://127.0.0.1:{port}"), 500)
            .await
            .unwrap();
        assert_eq!(report.target_port, port);
        assert!(report.tcp_check.reachable);
        assert!(report.summary.contains("TCP"));
    }

    #[tokio::test]
    async fn diagnoses_host_port_for_database_connection() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let report = quick_diagnose_host_port("127.0.0.1", port, 500)
            .await
            .unwrap();
        assert_eq!(report.target_host, "127.0.0.1");
        assert_eq!(report.target_port, port);
        assert!(report.tcp_check.reachable);
        assert!(report.summary.contains("可达"));
    }
}
