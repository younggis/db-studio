//! ICMP Ping，优先使用 surge-ping；无 Raw Socket 权限时降级调用系统 ping。

use std::net::{IpAddr, ToSocketAddrs};
use std::time::Duration;

use anyhow::{anyhow, Result};
use regex::Regex;
use tokio::process::Command;
use tokio::time::timeout;

use crate::models::PingResult;

async fn resolve(host: &str) -> Result<IpAddr> {
    if let Ok(ip) = host.parse::<IpAddr>() {
        return Ok(ip);
    }
    let addr = tokio::task::spawn_blocking({
        let host = host.to_owned();
        move || (host.as_str(), 0).to_socket_addrs()
    })
    .await
    .map_err(|err| anyhow!("DNS resolve task failed: {err}"))?
    .map_err(|err| anyhow!("DNS resolve failed: {err}"))?
    .find(|addr| addr.ip().is_ipv4())
    .map(|addr| addr.ip())
    .ok_or_else(|| anyhow!("no IPv4 address resolved for {host}"))?;
    Ok(addr)
}

async fn icmp_ping(host: &str, count: usize, timeout_ms: u64) -> Result<PingResult> {
    let ip = resolve(host).await?;
    let payload = b"dbstudio-netdiag";
    let mut result = PingResult::new(host, "icmp");
    for _ in 0..count {
        result.sent += 1;
        match timeout(
            Duration::from_millis(timeout_ms.max(100)),
            surge_ping::ping(ip, payload),
        )
        .await
        {
            Ok(Ok((_packet, duration))) => {
                result.samples_ms.push(duration.as_secs_f64() * 1000.0);
                result.received += 1;
            }
            Ok(Err(err)) => result.error = Some(format!("ICMP error: {err}")),
            Err(_) => result.error = Some("ICMP timeout".to_owned()),
        }
    }
    result.finish();
    if result.received == 0 {
        return Err(anyhow!(result.error.clone().unwrap_or_else(|| "no ICMP reply".to_owned())));
    }
    Ok(result)
}

/// 解析系统 ping 输出中的 RTT（兼容 Windows 中文/英文与 Linux/macOS）。
fn parse_system_ping(output: &str) -> Vec<f64> {
    let re = Regex::new(r"(?i)(?:time|时间)\s*[=<]\s*(\d+(?:\.\d+)?)\s*(?:ms|毫秒)").unwrap();
    re.captures_iter(output)
        .filter_map(|caps| caps.get(1).and_then(|m| m.as_str().parse::<f64>().ok()))
        .collect()
}

async fn system_ping(host: &str, count: usize, timeout_ms: u64) -> Result<PingResult> {
    let mut command = Command::new("ping");
    if cfg!(target_os = "windows") {
        command.args(["-n", &count.to_string(), "-w", &timeout_ms.to_string(), host]);
    } else {
        command.args(["-c", &count.to_string(), "-W", &(timeout_ms / 1000).max(1).to_string(), host]);
    }
    let output = timeout(
        Duration::from_millis(timeout_ms * count as u64 + 3000),
        command.output(),
    )
    .await
    .map_err(|_| anyhow!("system ping timeout"))?
    .map_err(|err| anyhow!("failed to spawn system ping: {err}"))?;

    let text = String::from_utf8_lossy(&output.stdout);
    let samples = parse_system_ping(&text);
    let mut result = PingResult::new(host, "system-ping");
    result.sent = count;
    result.received = samples.len();
    result.samples_ms = samples;
    result.finish();
    if result.received == 0 && !output.status.success() {
        return Err(anyhow!("system ping failed: {}", String::from_utf8_lossy(&output.stderr).trim()));
    }
    Ok(result)
}

pub async fn run_ping(host: &str, count: usize, timeout_ms: u64) -> PingResult {
    let count = count.clamp(1, 100);
    match icmp_ping(host, count, timeout_ms).await {
        Ok(result) => result,
        Err(err) => match system_ping(host, count, timeout_ms).await {
            Ok(mut result) => {
                result.error = Some(format!("ICMP 不可用，已降级为系统 ping: {err}"));
                result
            }
            Err(fallback) => {
                let mut result = PingResult::new(host, "system-ping");
                result.sent = count;
                result.error = Some(format!("{err}; 系统 ping 也失败: {fallback}"));
                result.finish();
                result
            }
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_windows_and_linux_ping_output() {
        let windows = "Pinging 127.0.0.1 with 32 bytes of data:\nReply from 127.0.0.1: bytes=32 time=12ms TTL=128\nReply from 127.0.0.1: 字节=32 时间=15毫秒 TTL=128";
        assert_eq!(parse_system_ping(windows), vec![12.0, 15.0]);
        let linux = "64 bytes from 127.0.0.1: icmp_seq=1 ttl=64 time=0.041 ms\n64 bytes from 127.0.0.1: icmp_seq=2 ttl=64 time=0.052 ms";
        assert_eq!(parse_system_ping(linux), vec![0.041, 0.052]);
    }

    #[tokio::test]
    async fn ping_localhost_returns_statistics() {
        let result = run_ping("127.0.0.1", 2, 1000).await;
        assert_eq!(result.sent, 2);
        if result.received > 0 {
            assert!(result.avg_ms.is_some());
            assert!(result.min_ms.unwrap() <= result.max_ms.unwrap());
        }
    }
}
