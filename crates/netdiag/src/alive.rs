//! 禁 Ping / 禁 Telnet 场景下的主机存活探测：
//! 1. 并发 TCP Connect 探测常见端口，区分 Open（SYN/ACK）、Refused（RST，同样证明主机在线！）与 Timeout（DROP/离线）；
//! 2. 尝试读取本机 ARP 邻居表获取同网段 MAC 地址（即使对方防火墙丢弃全部 ICMP 与 TCP 仍可判断二层存活）。

use std::io::ErrorKind;
use std::net::{IpAddr, ToSocketAddrs};
use std::time::{Duration, Instant};

use tokio::net::TcpStream;
use tokio::time::timeout;

use crate::models::{HostAliveReport, PortAliveItem, PortProbeState};

/// 常见系统 / Web / 数据库 / 远程管理端口，适合禁 ping 内网快速探测主机存活。
pub const DEFAULT_ALIVE_PORTS: &[u16] = &[
    22, 80, 135, 139, 443, 445, 1433, 1521, 3306, 3389, 5236, 5432, 6379, 8080, 8443, 27017,
];

/// 将 TCP connect IO 错误归类为 Refused(RST) 或 Error。
pub fn classify_io_error(err: &std::io::Error) -> PortProbeState {
    if err.kind() == ErrorKind::ConnectionRefused {
        return PortProbeState::Refused;
    }
    #[cfg(target_os = "windows")]
    if err.raw_os_error() == Some(10061) {
        return PortProbeState::Refused;
    }
    #[cfg(not(target_os = "windows"))]
    if err.raw_os_error() == Some(111) {
        return PortProbeState::Refused;
    }
    PortProbeState::Error
}

/// 从 `arp -a` / `/proc/net/arp` 输出中解析目标 IP 对应的 MAC 地址。
pub fn parse_arp_mac_from_text(text: &str, ip: &str) -> Option<String> {
    let target = ip.trim();
    if target.is_empty() {
        return None;
    }
    for line in text.lines() {
        let trimmed = line.trim();
        let mut parts = trimmed.split_whitespace();
        let Some(first) = parts.next() else { continue };
        if first != target {
            continue;
        }
        // Windows: "192.168.1.1   00-11-22-33-44-55   dynamic"
        // Linux /proc/net/arp: "192.168.1.1 0x1 0x2 00:11:22:33:44:55 * eth0"
        for token in parts {
            if is_mac_token(token) && !is_zero_or_broadcast_mac(token) {
                return Some(token.to_ascii_lowercase());
            }
        }
    }
    None
}

fn is_mac_token(token: &str) -> bool {
    let sep = if token.contains('-') {
        '-'
    } else if token.contains(':') {
        ':'
    } else {
        return false;
    };
    let octets: Vec<&str> = token.split(sep).collect();
    octets.len() == 6
        && octets
            .iter()
            .all(|o| o.len() == 2 && o.chars().all(|c| c.is_ascii_hexdigit()))
}

fn is_zero_or_broadcast_mac(token: &str) -> bool {
    let norm = token.replace(['-', ':'], "").to_ascii_lowercase();
    norm == "000000000000" || norm == "ffffffffffff"
}

fn lookup_arp_mac(ip: &str) -> Option<String> {
    if cfg!(target_os = "windows") {
        let mut cmd = std::process::Command::new("arp");
        cmd.args(["-a", ip]);
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        let out = cmd.output().ok()?;
        let text = String::from_utf8_lossy(&out.stdout);
        parse_arp_mac_from_text(&text, ip)
    } else if let Ok(text) = std::fs::read_to_string("/proc/net/arp") {
        parse_arp_mac_from_text(&text, ip)
    } else {
        let out = std::process::Command::new("arp")
            .args(["-n", ip])
            .output()
            .ok()?;
        let text = String::from_utf8_lossy(&out.stdout);
        parse_arp_mac_from_text(&text, ip)
    }
}

async fn resolve_ip(host: &str) -> Option<String> {
    if let Ok(ip) = host.parse::<IpAddr>() {
        return Some(ip.to_string());
    }
    let host_owned = host.to_owned();
    tokio::task::spawn_blocking(move || {
        (host_owned.as_str(), 0)
            .to_socket_addrs()
            .ok()
            .and_then(|mut iter| iter.find(|a| a.ip().is_ipv4()).or_else(|| iter.next()))
            .map(|a| a.ip().to_string())
    })
    .await
    .ok()
    .flatten()
}

/// 并发 TCP 端口存活探测 + ARP 邻居表检查（无需 ICMP ping / telnet）。
pub async fn host_alive_probe(
    host: &str,
    ports: Option<&[u16]>,
    timeout_ms: u64,
) -> HostAliveReport {
    let host = host.trim();
    let probe_ports: Vec<u16> = ports
        .filter(|p| !p.is_empty())
        .map(|p| p.to_vec())
        .unwrap_or_else(|| DEFAULT_ALIVE_PORTS.to_vec());
    let timeout_ms = timeout_ms.clamp(100, 10_000);
    let resolved_ip = resolve_ip(host).await;
    let target_host = resolved_ip.clone().unwrap_or_else(|| host.to_owned());

    let mut tasks = tokio::task::JoinSet::new();
    for port in probe_ports {
        let target = target_host.clone();
        tasks.spawn(async move {
            let started = Instant::now();
            match timeout(
                Duration::from_millis(timeout_ms),
                TcpStream::connect(format!("{target}:{port}")),
            )
            .await
            {
                Ok(Ok(_stream)) => PortAliveItem {
                    port,
                    state: PortProbeState::Open,
                    latency_ms: Some(started.elapsed().as_secs_f64() * 1000.0),
                    detail: Some("SYN/ACK 握手成功".to_owned()),
                },
                Ok(Err(err)) => {
                    let state = classify_io_error(&err);
                    PortAliveItem {
                        port,
                        state,
                        latency_ms: Some(started.elapsed().as_secs_f64() * 1000.0),
                        detail: Some(if state == PortProbeState::Refused {
                            "收到 TCP RST（主机协议栈在线，端口未监听）".to_owned()
                        } else {
                            err.to_string()
                        }),
                    }
                }
                Err(_) => PortAliveItem {
                    port,
                    state: PortProbeState::Timeout,
                    latency_ms: None,
                    detail: Some("超时（可能离线或防火墙 DROP）".to_owned()),
                },
            }
        });
    }

    let mut items = Vec::new();
    while let Some(res) = tasks.join_next().await {
        if let Ok(item) = res {
            items.push(item);
        }
    }
    items.sort_by_key(|i| i.port);

    let open_ports: Vec<u16> = items
        .iter()
        .filter(|i| i.state == PortProbeState::Open)
        .map(|i| i.port)
        .collect();
    let refused_ports: Vec<u16> = items
        .iter()
        .filter(|i| i.state == PortProbeState::Refused)
        .map(|i| i.port)
        .collect();
    let timeout_ports: Vec<u16> = items
        .iter()
        .filter(|i| i.state == PortProbeState::Timeout)
        .map(|i| i.port)
        .collect();

    // 探测完之后再查 ARP 表，确保同网段刚触发的 ARP 解析已被系统缓存。
    let arp_mac = match resolved_ip.clone() {
        Some(ip) => tokio::task::spawn_blocking(move || lookup_arp_mac(&ip))
            .await
            .ok()
            .flatten(),
        None => None,
    };

    let (alive, evidence) = if !open_ports.is_empty() {
        (true, "open_port".to_owned())
    } else if !refused_ports.is_empty() {
        (true, "tcp_rst".to_owned())
    } else if arp_mac.is_some() {
        (true, "arp_cache".to_owned())
    } else {
        (false, "none".to_owned())
    };

    let mut parts = Vec::new();
    if !open_ports.is_empty() {
        parts.push(format!("开放端口 {} 个 ({:?})", open_ports.len(), open_ports));
    }
    if !refused_ports.is_empty() {
        parts.push(format!(
            "收到 TCP RST {} 个（主机明确在线但端口未开放）",
            refused_ports.len()
        ));
    }
    if let Some(mac) = &arp_mac {
        parts.push(format!("ARP 命中二层 MAC {mac}"));
    }
    if !alive {
        parts.push(format!(
            "全部 {} 个探测端口均超时/不可达且无 ARP 命中（可能主机离线、路由不通或防火墙静默丢包）",
            items.len()
        ));
    }

    let summary = if alive {
        format!("主机在线：{}", parts.join("；"))
    } else {
        format!("未检测到存活信号：{}", parts.join("；"))
    };

    HostAliveReport {
        host: host.to_owned(),
        resolved_ip,
        alive,
        evidence,
        open_ports,
        refused_ports,
        timeout_ports,
        arp_mac,
        items,
        summary,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_windows_and_linux_arp_output() {
        let win = "Interface: 192.168.1.10 --- 0x3\n  Internet Address      Physical Address      Type\n  192.168.1.1           aa-bb-cc-dd-ee-ff     dynamic\n  192.168.1.255         ff-ff-ff-ff-ff-ff     static\n";
        assert_eq!(
            parse_arp_mac_from_text(win, "192.168.1.1").as_deref(),
            Some("aa-bb-cc-dd-ee-ff")
        );
        assert!(parse_arp_mac_from_text(win, "192.168.1.255").is_none());

        let linux = "IP address       HW type     Flags       HW address            Mask     Device\n10.0.0.5         0x1         0x2         00:1a:2b:3c:4d:5e     *        eth0\n";
        assert_eq!(
            parse_arp_mac_from_text(linux, "10.0.0.5").as_deref(),
            Some("00:1a:2b:3c:4d:5e")
        );
    }

    #[tokio::test]
    async fn detects_open_and_refused_ports_without_icmp() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let open_port = listener.local_addr().unwrap().port();
        drop(std::net::TcpListener::bind("127.0.0.1:0"));
        let report = host_alive_probe("127.0.0.1", Some(&[open_port, 1]), 500).await;
        assert!(report.alive);
        assert_eq!(report.evidence, "open_port");
        assert!(report.open_ports.contains(&open_port));
    }
}
