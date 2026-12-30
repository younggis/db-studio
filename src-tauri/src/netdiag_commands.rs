//! Tauri IPC commands exposing `netdiag` directly to the WebView.

use std::sync::Arc;

use netdiag::{
    batch_tcping, cidr_scan, cors_check, dns_compare, dns_lookup, host_alive_probe, http_waterfall,
    inspect_tls, ip_info, list_local_ports, parse_targets, quick_diagnose,
    quick_diagnose_host_port, run_ping, send_request, start_monitor, start_traceroute,
    start_webhook_on, subnet_calc, tcping, udp_probe, CancellationToken, CorsDiagnoseReport,
    DnsLookupResult, HostAliveReport, HttpCollection, HttpEnvironmentFile, HttpFolder,
    HttpTimingWaterfall, HttpWorkspaceSnapshot, HttpWorkspaceStore, IpInfoReport, LocalPort,
    NetDiagManager, PingResult, QuickDiagnoseReport, RequestIR, ResponseSnapshot,
    StoredHttpRequest, SubnetInfo, TcpConnection, TcpMessage, TcpPingResult, TlsCertReport,
    TraceHop, UdpProbeResult, WebhookRecord, WebhookStatus, DEFAULT_DB_PORTS,
};
use serde::Serialize;
use tauri::ipc::Channel;
use tauri::State;
use tokio::sync::mpsc;
use uuid::Uuid;

pub struct NetDiagState {
    pub manager: Arc<NetDiagManager>,
}

impl Default for NetDiagState {
    fn default() -> Self {
        Self::new()
    }
}

impl NetDiagState {
    pub fn new() -> Self {
        Self {
            manager: Arc::new(NetDiagManager::new()),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TcpClientEvent {
    pub id: String,
    pub message: TcpMessage,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanStreamEvent {
    pub task_id: String,
    pub result: Option<TcpPingResult>,
    pub done: bool,
    pub total_hosts: Option<usize>,
    pub error: Option<String>,
}

#[tauri::command]
pub async fn netdiag_tcping(host: String, port: u16, count: usize) -> Vec<TcpPingResult> {
    let mut results = Vec::new();
    for _ in 0..count.clamp(1, 50) {
        results.push(tcping(&host, port, 2000).await);
    }
    results
}

#[tauri::command]
pub async fn netdiag_ping(host: String, count: usize, timeout_ms: Option<u64>) -> PingResult {
    run_ping(&host, count.clamp(1, 50), timeout_ms.unwrap_or(1500)).await
}

#[tauri::command]
pub async fn netdiag_host_alive(
    host: String,
    ports: Option<Vec<u16>>,
    timeout_ms: Option<u64>,
) -> HostAliveReport {
    host_alive_probe(&host, ports.as_deref(), timeout_ms.unwrap_or(900)).await
}

#[tauri::command]
pub fn netdiag_parse_targets(input: String) -> Vec<(String, u16)> {
    parse_targets(&input, DEFAULT_DB_PORTS)
}

#[tauri::command]
pub async fn netdiag_batch_port_scan(
    targets: Vec<(String, u16)>,
    concurrency: usize,
) -> Vec<TcpPingResult> {
    batch_tcping(targets, concurrency.clamp(1, 128), 1500, None).await
}

#[tauri::command]
pub async fn netdiag_cidr_scan(
    state: State<'_, NetDiagState>,
    cidr: String,
    port: u16,
    concurrency: usize,
    on_event: Channel<ScanStreamEvent>,
) -> Result<String, String> {
    let id = Uuid::new_v4().to_string();
    let cancel = CancellationToken::new();
    state.manager.register_scan(id.clone(), cancel.clone()).await;

    let (tx, mut rx) = mpsc::channel::<TcpPingResult>(128);
    let forward_id = id.clone();
    let forward_ch = on_event.clone();
    tokio::spawn(async move {
        while let Some(result) = rx.recv().await {
            let _ = forward_ch.send(ScanStreamEvent {
                task_id: forward_id.clone(),
                result: Some(result),
                done: false,
                total_hosts: None,
                error: None,
            });
        }
    });

    let manager = state.manager.clone();
    let scan_id = id.clone();
    tokio::spawn(async move {
        let outcome = cidr_scan(
            &cidr,
            port,
            concurrency.clamp(1, 128),
            1200,
            4096,
            tx,
            cancel,
        )
        .await;
        manager.finish_scan(&scan_id).await;
        match outcome {
            Ok(total) => {
                let _ = on_event.send(ScanStreamEvent {
                    task_id: scan_id,
                    result: None,
                    done: true,
                    total_hosts: Some(total),
                    error: None,
                });
            }
            Err(err) => {
                let _ = on_event.send(ScanStreamEvent {
                    task_id: scan_id,
                    result: None,
                    done: true,
                    total_hosts: None,
                    error: Some(err.to_string()),
                });
            }
        }
    });

    Ok(id)
}

#[tauri::command]
pub async fn netdiag_start_monitor(
    state: State<'_, NetDiagState>,
    host: String,
    port: u16,
    interval_ms: u64,
    on_tick: Channel<TcpPingResult>,
) -> Result<String, String> {
    let id = Uuid::new_v4().to_string();
    let (tx, mut rx) = mpsc::channel::<TcpPingResult>(128);
    tokio::spawn(async move {
        while let Some(result) = rx.recv().await {
            if on_tick.send(result).is_err() {
                break;
            }
        }
    });
    let handle = start_monitor(host, port, 1500, interval_ms.max(200), tx);
    state.manager.monitors.insert(id.clone(), handle).await;
    Ok(id)
}

#[tauri::command]
pub async fn netdiag_stop_task(state: State<'_, NetDiagState>, id: String) -> Result<bool, String> {
    Ok(state.manager.stop_task(&id).await)
}

#[tauri::command]
pub async fn netdiag_dns_lookup(
    domain: String,
    record_type: String,
    server: String,
) -> DnsLookupResult {
    dns_lookup(&domain, &record_type, &server).await
}

#[tauri::command]
pub async fn netdiag_dns_compare(domain: String, record_type: String) -> Vec<DnsLookupResult> {
    dns_compare(&domain, &record_type).await
}

#[tauri::command]
pub async fn netdiag_tls_inspect(target: String) -> Result<TlsCertReport, String> {
    inspect_tls(&target, 6000)
        .await
        .map_err(|err| err.to_string())
}

#[tauri::command]
pub async fn netdiag_http_waterfall(url: String) -> Result<HttpTimingWaterfall, String> {
    http_waterfall(&url, 15000)
        .await
        .map_err(|err| err.to_string())
}

#[tauri::command]
pub async fn netdiag_cors_check(
    url: String,
    origin: String,
    method: String,
    headers: Vec<String>,
) -> Result<CorsDiagnoseReport, String> {
    cors_check(&url, &origin, &method, &headers, 6000)
        .await
        .map_err(|err| err.to_string())
}

#[tauri::command]
pub async fn netdiag_ip_info() -> IpInfoReport {
    ip_info(5000).await
}

#[tauri::command]
pub fn netdiag_subnet_calc(cidr: String) -> Result<SubnetInfo, String> {
    subnet_calc(&cidr).map_err(|err| err.to_string())
}

#[tauri::command]
pub fn netdiag_local_ports(filter: String) -> Result<Vec<LocalPort>, String> {
    list_local_ports(&filter).map_err(|err| err.to_string())
}

#[tauri::command]
pub async fn netdiag_udp_probe(
    target: String,
    payload: String,
    is_hex: bool,
    timeout_ms: u64,
) -> Result<UdpProbeResult, String> {
    udp_probe(&target, &payload, is_hex, timeout_ms)
        .await
        .map_err(|err| err.to_string())
}

#[tauri::command]
pub async fn netdiag_traceroute(
    state: State<'_, NetDiagState>,
    host: String,
    on_hop: Channel<TraceHop>,
) -> Result<String, String> {
    let id = Uuid::new_v4().to_string();
    let mut handle = start_traceroute(&host, 30).map_err(|err| err.to_string())?;
    let mut rx = handle
        .take_rx()
        .ok_or_else(|| "trace stream already consumed".to_owned())?;
    tokio::spawn(async move {
        while let Some(hop) = rx.recv().await {
            if on_hop.send(hop).is_err() {
                break;
            }
        }
    });
    state.manager.insert_trace(id.clone(), handle).await;
    Ok(id)
}

#[tauri::command]
pub async fn netdiag_quick_diagnose(url: String) -> Result<QuickDiagnoseReport, String> {
    quick_diagnose(&url, 2500)
        .await
        .map_err(|err| err.to_string())
}

#[tauri::command]
pub async fn netdiag_quick_diagnose_host(
    host: String,
    port: u16,
    timeout_ms: Option<u64>,
) -> Result<QuickDiagnoseReport, String> {
    quick_diagnose_host_port(&host, port, timeout_ms.unwrap_or(2500))
        .await
        .map_err(|err| err.to_string())
}

#[tauri::command]
pub async fn netdiag_tcp_connect(
    state: State<'_, NetDiagState>,
    host: String,
    port: u16,
    on_message: Channel<TcpClientEvent>,
) -> Result<String, String> {
    let mut connection = TcpConnection::connect(&host, port, 5000)
        .await
        .map_err(|err| err.to_string())?;
    let id = connection.id.clone();
    if let Some(mut messages) = connection.take_messages() {
        let stream_id = id.clone();
        tokio::spawn(async move {
            while let Some(message) = messages.recv().await {
                if on_message
                    .send(TcpClientEvent {
                        id: stream_id.clone(),
                        message,
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
    }
    state.manager.tcp_clients.insert(connection).await;
    Ok(id)
}

#[tauri::command]
pub async fn netdiag_tcp_send(
    state: State<'_, NetDiagState>,
    id: String,
    payload: String,
    is_hex: bool,
) -> Result<usize, String> {
    state
        .manager
        .tcp_clients
        .send(&id, &payload, is_hex)
        .await
        .map_err(|err| err.to_string())
}

#[tauri::command]
pub async fn netdiag_tcp_close(
    state: State<'_, NetDiagState>,
    id: String,
) -> Result<bool, String> {
    Ok(state.manager.tcp_clients.disconnect(&id).await)
}

#[tauri::command]
pub async fn netdiag_webhook_start(
    state: State<'_, NetDiagState>,
    port: u16,
    status: u16,
    body: String,
    bind_addr: Option<String>,
    on_record: Channel<WebhookRecord>,
) -> Result<WebhookStatus, String> {
    {
        let previous = state.manager.webhook.lock().await.take();
        if let Some(mut server) = previous {
            let _ = server.stop().await;
        }
    }
    let addr = bind_addr
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "127.0.0.1".to_owned());
    let mut server = start_webhook_on(&addr, port, status, body)
        .await
        .map_err(|err| err.to_string())?;
    if let Some(mut events) = server.events.take() {
        tokio::spawn(async move {
            while let Some(record) = events.recv().await {
                if on_record.send(record).is_err() {
                    break;
                }
            }
        });
    }
    let snapshot = server.status();
    *state.manager.webhook.lock().await = Some(server);
    Ok(snapshot)
}

#[tauri::command]
pub async fn netdiag_webhook_stop(
    state: State<'_, NetDiagState>,
) -> Result<WebhookStatus, String> {
    let previous = state.manager.webhook.lock().await.take();
    let status = if let Some(mut server) = previous {
        let _ = server.stop().await;
        server.status()
    } else {
        WebhookStatus {
            running: false,
            port: 9000,
            status_code: 200,
            body: String::new(),
            records: Vec::new(),
        }
    };
    Ok(status)
}

#[tauri::command]
pub async fn netdiag_webhook_status(state: State<'_, NetDiagState>) -> Result<WebhookStatus, String> {
    let guard = state.manager.webhook.lock().await;
    Ok(guard
        .as_ref()
        .map(|server| server.status())
        .unwrap_or(WebhookStatus {
            running: false,
            port: 9000,
            status_code: 200,
            body: String::new(),
            records: Vec::new(),
        }))
}

#[tauri::command]
pub async fn netdiag_webhook_clear(state: State<'_, NetDiagState>) -> Result<(), String> {
    if let Some(server) = state.manager.webhook.lock().await.as_ref() {
        server.clear();
    }
    Ok(())
}

// ---- HTTP 接口调试（完整版：Send / Collections / Environments / History）----

fn open_http_store() -> Result<HttpWorkspaceStore, String> {
    HttpWorkspaceStore::open(HttpWorkspaceStore::default_dir()).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn netdiag_http_load_workspace() -> Result<HttpWorkspaceSnapshot, String> {
    Ok(open_http_store()?.load_snapshot())
}

#[tauri::command]
pub async fn netdiag_http_send(
    request: RequestIR,
    env: Option<std::collections::HashMap<String, String>>,
) -> Result<ResponseSnapshot, String> {
    let store = open_http_store()?;
    let env_map = env.unwrap_or_else(|| store.load_environments().active_map());
    let snapshot = send_request(&request, &env_map).await;
    let _ = store.append_history(snapshot.clone());
    Ok(snapshot)
}

#[tauri::command]
pub fn netdiag_http_save_folder(folder: HttpFolder) -> Result<HttpCollection, String> {
    open_http_store()?
        .upsert_folder(folder)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn netdiag_http_delete_folder(folder_id: String) -> Result<HttpCollection, String> {
    open_http_store()?
        .delete_folder(&folder_id)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn netdiag_http_save_request(item: StoredHttpRequest) -> Result<HttpCollection, String> {
    open_http_store()?
        .upsert_request(item)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn netdiag_http_delete_request(request_id: String) -> Result<HttpCollection, String> {
    open_http_store()?
        .delete_request(&request_id)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn netdiag_http_save_environments(
    environments: HttpEnvironmentFile,
) -> Result<HttpEnvironmentFile, String> {
    open_http_store()?
        .save_environments(&environments)
        .map_err(|e| e.to_string())?;
    Ok(environments)
}

#[tauri::command]
pub fn netdiag_http_clear_history() -> Result<(), String> {
    open_http_store()?.clear_history().map_err(|e| e.to_string())
}
