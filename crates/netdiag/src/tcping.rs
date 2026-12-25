//! TCP 端口连通性：单点、批量、CIDR 扫描与持续监测。

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Result;
use tokio::net::TcpStream;
use tokio::sync::{mpsc, Mutex, Semaphore};
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;

use crate::cidr::expand_hosts;
use crate::models::TcpPingResult;

/// DB Studio 默认常用端口（Web / 数据库 / SSH / FTP）。
pub const DEFAULT_DB_PORTS: &[u16] = &[
    80, 443, 8080, 8443, 3306, 5432, 1433, 1521, 5236, 6379, 27017, 8123, 9030, 22, 21,
];

/// 安全上限：单次 CIDR 扫描最多主机数与最大并发。
pub const MAX_CIDR_SCAN_HOSTS: usize = 4096;
pub const MAX_CIDR_CONCURRENCY: usize = 128;

pub async fn tcping(host: impl Into<String>, port: u16, timeout_ms: u64) -> TcpPingResult {
    let host = host.into();
    let mut result = TcpPingResult::new(&host, port);
    let target = format!("{host}:{port}");
    let started = Instant::now();
    match timeout(Duration::from_millis(timeout_ms.max(1)), TcpStream::connect(&target)).await {
        Ok(Ok(_stream)) => {
            result.reachable = true;
            result.latency_ms = Some(started.elapsed().as_secs_f64() * 1000.0);
        }
        Ok(Err(err)) => result.error = Some(err.to_string()),
        Err(_) => result.error = Some("connect timeout".to_owned()),
    }
    result
}

fn parse_port_spec(spec: &str) -> Vec<u16> {
    let mut ports = Vec::new();
    for token in spec.split([',', ' ', ';']).map(str::trim).filter(|s| !s.is_empty()) {
        if let Some((start, end)) = token.split_once('-') {
            if let (Ok(s), Ok(e)) = (start.trim().parse::<u16>(), end.trim().parse::<u16>()) {
                let (lo, hi) = if s <= e { (s, e) } else { (e, s) };
                for p in lo..=hi {
                    if p > 0 {
                        ports.push(p);
                    }
                }
            }
        } else if let Ok(p) = token.parse::<u16>() {
            if p > 0 {
                ports.push(p);
            }
        }
    }
    ports
}

/// 解析多行 `IP:Port`、`IP:80-82,443`、`IP,port1,port2`、`IP` + 默认端口列表。
pub fn parse_targets(input: &str, default_ports: &[u16]) -> Vec<(String, u16)> {
    let mut out = Vec::new();
    for line in input.lines().map(str::trim).filter(|line| !line.is_empty()) {
        let (host, ports) = if let Some((host, ports)) = line.split_once(':') {
            (host.trim(), parse_port_spec(ports))
        } else if let Some((host, ports)) = line.split_once(',') {
            (host.trim(), parse_port_spec(ports))
        } else {
            (line, default_ports.to_vec())
        };
        if host.is_empty() {
            continue;
        }
        for port in ports {
            out.push((host.to_owned(), port));
        }
    }
    out
}

pub async fn batch_tcping(
    targets: Vec<(String, u16)>,
    concurrency: usize,
    timeout_ms: u64,
    progress: Option<mpsc::Sender<TcpPingResult>>,
) -> Vec<TcpPingResult> {
    let semaphore = Arc::new(Semaphore::new(concurrency.clamp(1, MAX_CIDR_CONCURRENCY)));
    let mut tasks = tokio::task::JoinSet::new();
    for (host, port) in targets {
        let semaphore = semaphore.clone();
        let progress = progress.clone();
        tasks.spawn(async move {
            let _permit = semaphore.acquire().await.expect("semaphore closed");
            let result = tcping(host, port, timeout_ms).await;
            if let Some(tx) = progress {
                let _ = tx.send(result.clone()).await;
            }
            result
        });
    }
    let mut results = Vec::new();
    while let Some(joined) = tasks.join_next().await {
        if let Ok(result) = joined {
            results.push(result);
        }
    }
    results
}

/// CIDR 网段端口快扫，流式输出每条可达结果；强制限制主机数与并发上限。
pub async fn cidr_scan(
    cidr: &str,
    port: u16,
    concurrency: usize,
    timeout_ms: u64,
    max_hosts: usize,
    progress: mpsc::Sender<TcpPingResult>,
    cancel: CancellationToken,
) -> Result<usize> {
    let safe_max_hosts = max_hosts.clamp(1, MAX_CIDR_SCAN_HOSTS);
    let safe_concurrency = concurrency.clamp(1, MAX_CIDR_CONCURRENCY);
    let hosts = expand_hosts(cidr, safe_max_hosts)?;
    let targets: Vec<(String, u16)> = hosts.into_iter().map(|host| (host, port)).collect();
    let total = targets.len();
    let semaphore = Arc::new(Semaphore::new(safe_concurrency));
    let mut tasks = tokio::task::JoinSet::new();
    for (host, port) in targets {
        if cancel.is_cancelled() {
            break;
        }
        let semaphore = semaphore.clone();
        let progress = progress.clone();
        let cancel = cancel.clone();
        tasks.spawn(async move {
            let permit = tokio::select! {
                _ = cancel.cancelled() => return,
                p = semaphore.acquire() => match p {
                    Ok(p) => p,
                    Err(_) => return,
                }
            };
            let _permit = permit;
            if cancel.is_cancelled() {
                return;
            }
            let result = tcping(host, port, timeout_ms).await;
            if result.reachable && !cancel.is_cancelled() {
                let _ = progress.send(result).await;
            }
        });
    }
    while !cancel.is_cancelled() && tasks.join_next().await.is_some() {}
    tasks.abort_all();
    Ok(total)
}

pub struct MonitorHandle {
    pub cancel: CancellationToken,
    pub task: tokio::task::JoinHandle<()>,
}

impl Drop for MonitorHandle {
    fn drop(&mut self) {
        self.cancel.cancel();
        self.task.abort();
    }
}

/// 持续 TCPing 监测，按周期推送结果。
pub fn start_monitor(
    host: String,
    port: u16,
    timeout_ms: u64,
    interval_ms: u64,
    tx: mpsc::Sender<TcpPingResult>,
) -> MonitorHandle {
    let cancel = CancellationToken::new();
    let token = cancel.clone();
    let task = tokio::spawn(async move {
        loop {
            if token.is_cancelled() {
                break;
            }
            let result = tcping(&host, port, timeout_ms).await;
            if tx.send(result).await.is_err() {
                break;
            }
            tokio::select! {
                _ = token.cancelled() => break,
                _ = tokio::time::sleep(Duration::from_millis(interval_ms.max(100))) => {}
            }
        }
    });
    MonitorHandle { cancel, task }
}

/// 供 UI 使用的会话注册表。
#[derive(Clone)]
pub struct MonitorRegistry {
    handles: Arc<Mutex<HashMap<String, MonitorHandle>>>,
}

impl MonitorRegistry {
    pub fn new() -> Self {
        Self { handles: Arc::new(Mutex::new(HashMap::new())) }
    }

    pub async fn insert(&self, id: String, handle: MonitorHandle) {
        self.handles.lock().await.insert(id, handle);
    }

    pub async fn stop(&self, id: &str) -> bool {
        self.handles.lock().await.remove(id).is_some()
    }

    pub async fn stop_all(&self) {
        self.handles.lock().await.clear();
    }
}

impl Default for MonitorRegistry {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_multiline_targets_and_ranges() {
        let input = "127.0.0.1:80-82,443\n10.0.0.1\n192.168.1.1:8080";
        let targets = parse_targets(input, &[5432, 3306]);
        assert_eq!(targets.len(), 7);
        assert!(targets.contains(&("127.0.0.1".to_owned(), 80)));
        assert!(targets.contains(&("127.0.0.1".to_owned(), 81)));
        assert!(targets.contains(&("127.0.0.1".to_owned(), 82)));
        assert!(targets.contains(&("127.0.0.1".to_owned(), 443)));
        assert!(targets.contains(&("10.0.0.1".to_owned(), 5432)));
        assert!(targets.contains(&("10.0.0.1".to_owned(), 3306)));
    }

    #[test]
    fn default_db_ports_include_common_databases() {
        for p in [3306, 5432, 1433, 1521, 5236, 6379, 27017, 8123, 9030, 22] {
            assert!(DEFAULT_DB_PORTS.contains(&p), "missing port {p}");
        }
    }

    #[tokio::test]
    async fn tcping_detects_open_and_closed_ports() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let open = tcping("127.0.0.1", port, 500).await;
        assert!(open.reachable);
        assert!(open.latency_ms.is_some());
        drop(listener);

        let closed = tcping("127.0.0.1", port, 200).await;
        assert!(!closed.reachable);
        assert!(closed.error.is_some());
    }

    #[tokio::test]
    async fn batch_tcping_streams_results() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tx, mut rx) = mpsc::channel(16);
        let results = batch_tcping(
            vec![("127.0.0.1".to_owned(), port), ("127.0.0.1".to_owned(), 1)],
            2,
            300,
            Some(tx),
        )
        .await;
        assert_eq!(results.len(), 2);
        assert_eq!(rx.recv().await.unwrap().port, port);
    }

    #[tokio::test]
    async fn cidr_scan_reports_only_reachable_hosts() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tx, mut rx) = mpsc::channel(16);
        let scanned = cidr_scan("127.0.0.0/30", port, 4, 120, 10, tx, CancellationToken::new())
            .await
            .unwrap();
        assert!(scanned > 0);
        let found = rx.recv().await.unwrap();
        assert!(found.reachable);
    }

    #[tokio::test]
    async fn monitor_emits_ticks_and_stops() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tx, mut rx) = mpsc::channel(8);
        let handle = start_monitor("127.0.0.1".to_owned(), port, 300, 100, tx);
        let first = rx.recv().await.unwrap();
        assert!(first.reachable);
        drop(handle);
    }
}
