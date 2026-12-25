//! 网络诊断模块统一数据结构（与 Tauri IPC / app-native 共用）。

use chrono::Utc;
use serde::{Deserialize, Serialize};

fn now() -> i64 {
    Utc::now().timestamp()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TcpPingResult {
    pub host: String,
    pub port: u16,
    pub reachable: bool,
    pub latency_ms: Option<f64>,
    pub error: Option<String>,
    pub timestamp: i64,
}

impl TcpPingResult {
    pub fn new(host: impl Into<String>, port: u16) -> Self {
        Self {
            host: host.into(),
            port,
            reachable: false,
            latency_ms: None,
            error: None,
            timestamp: now(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PingResult {
    pub host: String,
    pub sent: usize,
    pub received: usize,
    pub loss_percent: f64,
    pub min_ms: Option<f64>,
    pub avg_ms: Option<f64>,
    pub max_ms: Option<f64>,
    pub jitter_ms: Option<f64>,
    pub samples_ms: Vec<f64>,
    pub method: String,
    pub error: Option<String>,
    pub timestamp: i64,
}

impl PingResult {
    pub fn new(host: impl Into<String>, method: impl Into<String>) -> Self {
        Self {
            host: host.into(),
            sent: 0,
            received: 0,
            loss_percent: 100.0,
            min_ms: None,
            avg_ms: None,
            max_ms: None,
            jitter_ms: None,
            samples_ms: Vec::new(),
            method: method.into(),
            error: None,
            timestamp: now(),
        }
    }

    pub fn finish(&mut self) {
        self.loss_percent = if self.sent == 0 {
            100.0
        } else {
            ((self.sent - self.received) as f64 / self.sent as f64) * 100.0
        };
        if !self.samples_ms.is_empty() {
            let min = self.samples_ms.iter().copied().fold(f64::INFINITY, f64::min);
            let max = self.samples_ms.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            let avg = self.samples_ms.iter().sum::<f64>() / self.samples_ms.len() as f64;
            let jitter = if self.samples_ms.len() > 1 {
                self.samples_ms.windows(2).map(|w| (w[1] - w[0]).abs()).sum::<f64>()
                    / (self.samples_ms.len() - 1) as f64
            } else {
                0.0
            };
            self.min_ms = Some(min);
            self.avg_ms = Some(avg);
            self.max_ms = Some(max);
            self.jitter_ms = Some(jitter);
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DnsLookupResult {
    pub domain: String,
    pub record_type: String,
    pub server: String,
    pub values: Vec<String>,
    pub latency_ms: f64,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HttpTimingWaterfall {
    pub dns_ms: f64,
    pub tcp_ms: f64,
    pub tls_ms: Option<f64>,
    pub ttfb_ms: f64,
    pub transfer_ms: f64,
    pub total_ms: f64,
    pub resolved_ip: String,
    pub status_code: u16,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TlsCertReport {
    pub subject: String,
    pub issuer: String,
    pub valid_from: String,
    pub valid_until: String,
    pub days_remaining: i64,
    pub san_domains: Vec<String>,
    pub negotiated_protocol: String,
    pub alpn: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QuickDiagnoseReport {
    pub target_host: String,
    pub target_port: u16,
    pub dns_ips: Vec<String>,
    pub ip_location: Option<String>,
    pub tcp_check: TcpPingResult,
    pub tls_check: Option<TlsCertReport>,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CorsDiagnoseReport {
    pub allowed: bool,
    pub allow_origin: Option<String>,
    pub allow_methods: Option<String>,
    pub allow_headers: Option<String>,
    pub allow_credentials: Option<bool>,
    pub issues: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WebhookRecord {
    pub id: String,
    pub timestamp: i64,
    pub method: String,
    pub path: String,
    pub query: String,
    pub headers: Vec<(String, String)>,
    pub body: String,
    pub remote_addr: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SubnetInfo {
    pub cidr: String,
    pub network: String,
    pub netmask: String,
    pub broadcast: String,
    pub first_usable: String,
    pub last_usable: String,
    pub total_hosts: u64,
    pub usable_hosts: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IpInfoReport {
    pub local_interfaces: Vec<LocalInterface>,
    pub public_ip: Option<String>,
    pub public_ip_error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LocalInterface {
    pub name: String,
    pub addresses: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LocalPort {
    pub protocol: String,
    pub address: String,
    pub port: u16,
    pub state: String,
    pub pid: Option<u32>,
    pub process: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UdpProbeResult {
    pub target: String,
    pub sent_bytes: usize,
    pub reply: Option<String>,
    pub reply_hex: Option<String>,
    pub latency_ms: Option<f64>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TraceHop {
    pub hop: usize,
    pub ip: String,
    pub latency_ms: Option<f64>,
    pub raw: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TcpMessage {
    pub direction: String,
    pub payload: String,
    pub hex: String,
    pub timestamp: i64,
}

impl TcpMessage {
    pub fn new(direction: &str, bytes: &[u8]) -> Self {
        Self {
            direction: direction.to_owned(),
            payload: String::from_utf8_lossy(bytes).into_owned(),
            hex: bytes.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(" "),
            timestamp: now(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WebhookStatus {
    pub running: bool,
    pub port: u16,
    pub status_code: u16,
    pub body: String,
    pub records: Vec<WebhookRecord>,
}

/// 禁 ping / 禁 telnet 场景下的单端口状态判定。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PortProbeState {
    /// TCP 三次握手成功（端口开放，主机在线）
    Open,
    /// 收到 TCP RST（端口未监听，但主机协议栈明确在线）
    Refused,
    /// 连接超时（可能主机离线或防火墙 DROP）
    Timeout,
    /// 网络/路由不可达或其他错误
    Error,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PortAliveItem {
    pub port: u16,
    pub state: PortProbeState,
    pub latency_ms: Option<f64>,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostAliveReport {
    pub host: String,
    pub resolved_ip: Option<String>,
    pub alive: bool,
    /// 判定依据：open_port / tcp_rst / arp_cache / none
    pub evidence: String,
    pub open_ports: Vec<u16>,
    pub refused_ports: Vec<u16>,
    pub timeout_ports: Vec<u16>,
    pub arp_mac: Option<String>,
    pub items: Vec<PortAliveItem>,
    pub summary: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ping_result_statistics() {
        let mut result = PingResult::new("127.0.0.1", "test");
        result.sent = 4;
        result.received = 3;
        result.samples_ms = vec![10.0, 12.0, 14.0];
        result.finish();
        assert_eq!(result.loss_percent, 25.0);
        assert_eq!(result.min_ms, Some(10.0));
        assert_eq!(result.max_ms, Some(14.0));
        assert_eq!(result.avg_ms, Some(12.0));
        assert_eq!(result.jitter_ms, Some(2.0));
    }

    #[test]
    fn tcp_message_contains_hex_and_text() {
        let message = TcpMessage::new("sent", b"hi");
        assert_eq!(message.payload, "hi");
        assert_eq!(message.hex, "68 69");
    }
}
