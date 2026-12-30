//! Native GPU network diagnostics workspace (6 tabs matching Web edition 1:1).

use std::sync::Arc;

use egui::{Color32, CornerRadius, FontId, Margin, RichText, ScrollArea, Stroke, StrokeKind, Ui, Vec2};
use egui_extras::{Column, TableBuilder};
use egui_plot::{Line, Plot, PlotPoints};
use netdiag::{
    batch_tcping, cidr_scan, cors_check, dns_compare, host_alive_probe, http_waterfall, inspect_tls,
    ip_info, list_local_ports, parse_targets, quick_diagnose, quick_diagnose_host_port, run_ping,
    start_monitor, start_traceroute, start_webhook_on, subnet_calc, tcping, udp_probe,
    CancellationToken, CorsDiagnoseReport, DnsLookupResult, HostAliveReport, HttpTimingWaterfall,
    IpInfoReport, LocalPort, NetDiagManager, PingResult, PortProbeState, QuickDiagnoseReport,
    SubnetInfo, TcpConnection, TcpMessage, TcpPingResult, TlsCertReport, TraceHop, UdpProbeResult,
    WebhookRecord, WebhookStatus, DEFAULT_DB_PORTS,
};
use tokio::sync::mpsc;
use uuid::Uuid;

use crate::antd_ui::{
    antd_button_sized, antd_checkbox, antd_input_sized, antd_underline_tabs, AntPalette, BtnKind,
};
use crate::http_debugger::HttpDebuggerState;
use crate::theme::{BRAND_DANGER, BRAND_EMERALD, BRAND_WARN};

const MAX_MONITOR_POINTS: usize = 1000;

fn nd_input(
    ui: &mut Ui,
    value: &mut String,
    hint: &str,
    width: f32,
    height: f32,
    dark: bool,
) -> egui::Response {
    antd_input_sized(ui, value, hint, width, height, 12.0, 8.0, false, dark)
}

fn nd_btn(
    ui: &mut Ui,
    label: &str,
    kind: BtnKind,
    height: f32,
    dark: bool,
) -> egui::Response {
    let h = height.max(30.0);
    antd_button_sized(ui, label, None, kind, h, 12.5, 14.0, dark)
}

/// 统一工作台卡片容器（与 `workbench-theme.css` `.netdiag-card` 视觉一致）。
fn nd_card(ui: &mut Ui, title: &str, dark: bool, add_contents: impl FnOnce(&mut Ui)) {
    let pal = AntPalette::for_theme(dark);
    egui::Frame::new()
        .fill(pal.surface)
        .stroke(Stroke::new(1.0_f32, pal.border))
        .corner_radius(CornerRadius::same(6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            // Subtle header strip matching AntD card-head
            egui::Frame::new()
                .fill(pal.subtle)
                .corner_radius(CornerRadius {
                    nw: 6,
                    ne: 6,
                    sw: 0,
                    se: 0,
                })
                .inner_margin(Margin::symmetric(14, 8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        let (bar_rect, _) =
                            ui.allocate_exact_size(Vec2::new(3.0, 13.0), egui::Sense::hover());
                        ui.painter()
                            .rect_filled(bar_rect, CornerRadius::same(2), pal.brand);
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(title)
                                .strong()
                                .size(12.5)
                                .color(pal.text),
                        );
                    });
                });
            // 1px divider under header
            let w = ui.available_width();
            let (line_rect, _) = ui.allocate_exact_size(Vec2::new(w, 1.0), egui::Sense::hover());
            ui.painter().line_segment(
                [line_rect.left_top(), line_rect.right_top()],
                Stroke::new(1.0_f32, pal.border),
            );
            egui::Frame::new()
                .inner_margin(Margin::same(14))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(8.0, 8.0);
                    add_contents(ui);
                });
        });
}

/// 统一软底状态徽章（匹配 AntD `<Tag>`）。
fn nd_badge(ui: &mut Ui, text: &str, color: Color32, dark: bool) {
    let alpha = if dark { 42 } else { 24 };
    let bg = Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), alpha);
    let border = Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), if dark { 110 } else { 72 });
    egui::Frame::new()
        .fill(bg)
        .stroke(Stroke::new(1.0_f32, border))
        .corner_radius(CornerRadius::same(4))
        .inner_margin(Margin::symmetric(6, 2))
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(11.5).color(color));
        });
}

/// 统一深色等宽控制台容器（与 `.netdiag-console` 一致）。
fn nd_console(ui: &mut Ui, dark: bool, add_contents: impl FnOnce(&mut Ui)) {
    let pal = AntPalette::for_theme(dark);
    egui::Frame::new()
        .fill(Color32::from_rgb(0x1A, 0x20, 0x1F))
        .stroke(Stroke::new(1.0_f32, pal.border))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add_contents(ui);
        });
}

#[allow(dead_code)]
fn _nd_unused_stroke_kind(_: StrokeKind) {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NetDiagTab {
    HttpDebugger,
    Connectivity,
    Waterfall,
    DnsTlsCors,
    IpSubnetPorts,
    SocketTrace,
    Webhook,
}

pub enum NetDiagEvent {
    Quick(Result<QuickDiagnoseReport, String>),
    TcpPing(Vec<TcpPingResult>),
    Ping(PingResult),
    Alive(HostAliveReport),
    BatchScan(Vec<TcpPingResult>),
    ScanTick(TcpPingResult),
    ScanDone {
        total: Option<usize>,
        error: Option<String>,
    },
    MonitorTick(TcpPingResult),
    Waterfall(Result<HttpTimingWaterfall, String>),
    Dns(Vec<DnsLookupResult>),
    Tls(Result<TlsCertReport, String>),
    Cors(Result<CorsDiagnoseReport, String>),
    IpInfo(IpInfoReport),
    LocalPorts(Result<Vec<LocalPort>, String>),
    Udp(Result<UdpProbeResult, String>),
    TraceHop(TraceHop),
    TcpConnected(Result<String, String>),
    TcpMsg(TcpMessage),
    WebhookStarted(Result<WebhookStatus, String>),
    WebhookStopped(WebhookStatus),
    WebhookRecord(WebhookRecord),
}

pub struct NetDiagWorkspaceState {
    rt: tokio::runtime::Handle,
    pub manager: Arc<NetDiagManager>,
    tx: mpsc::UnboundedSender<NetDiagEvent>,
    rx: mpsc::UnboundedReceiver<NetDiagEvent>,

    active_tab: NetDiagTab,
    http_dbg: HttpDebuggerState,

    // 1. Connectivity & Monitor
    quick_target: String,
    quick_busy: bool,
    quick_report: Option<QuickDiagnoseReport>,
    quick_error: Option<String>,

    tcp_host: String,
    tcp_port: String,
    tcp_count: String,
    tcp_busy: bool,
    tcp_results: Vec<TcpPingResult>,

    ping_busy: bool,
    ping_result: Option<PingResult>,

    alive_host: String,
    alive_busy: bool,
    alive_report: Option<HostAliveReport>,

    batch_input: String,
    batch_busy: bool,
    batch_results: Vec<TcpPingResult>,

    cidr_input: String,
    cidr_port: String,
    cidr_concurrency: String,
    cidr_task_id: Option<String>,
    cidr_note: String,
    cidr_results: Vec<TcpPingResult>,

    monitor_interval_ms: String,
    monitor_task_id: Option<String>,
    monitor_points: Vec<TcpPingResult>,

    // 2. HTTP Waterfall
    http_url: String,
    http_busy: bool,
    http_report: Option<HttpTimingWaterfall>,
    http_error: Option<String>,

    // 3. DNS / TLS / CORS
    dns_domain: String,
    dns_type: String,
    dns_busy: bool,
    dns_results: Vec<DnsLookupResult>,

    tls_target: String,
    tls_busy: bool,
    tls_report: Option<TlsCertReport>,
    tls_error: Option<String>,

    cors_url: String,
    cors_origin: String,
    cors_method: String,
    cors_headers: String,
    cors_busy: bool,
    cors_report: Option<CorsDiagnoseReport>,
    cors_error: Option<String>,

    // 4. IP / Subnet / Ports
    ip_busy: bool,
    ip_report: Option<IpInfoReport>,
    subnet_cidr: String,
    subnet_info: Option<SubnetInfo>,
    subnet_error: Option<String>,
    port_filter: String,
    ports_busy: bool,
    local_ports: Vec<LocalPort>,

    // 5. UDP / Trace / TCP
    udp_target: String,
    udp_payload: String,
    udp_hex: bool,
    udp_busy: bool,
    udp_result: Option<UdpProbeResult>,
    udp_error: Option<String>,

    trace_host: String,
    trace_task_id: Option<String>,
    trace_hops: Vec<TraceHop>,

    raw_tcp_host: String,
    raw_tcp_port: String,
    raw_tcp_id: Option<String>,
    raw_tcp_send: String,
    raw_tcp_hex: bool,
    raw_tcp_logs: Vec<TcpMessage>,

    // 6. Webhook Echo
    wh_bind: String,
    wh_port: String,
    wh_status_code: String,
    wh_body: String,
    wh_running: bool,
    wh_records: Vec<WebhookRecord>,
    wh_selected_idx: Option<usize>,
    wh_error: Option<String>,
}

impl Drop for NetDiagWorkspaceState {
    fn drop(&mut self) {
        let mgr = self.manager.clone();
        self.rt.spawn(async move {
            mgr.stop_all().await;
        });
    }
}

impl NetDiagWorkspaceState {
    pub fn new(rt: tokio::runtime::Handle) -> Self {
        let http_dbg = HttpDebuggerState::new(rt.clone());
        let (tx, rx) = mpsc::unbounded_channel();
        let initial_subnet = subnet_calc("192.168.1.0/24").ok();
        Self {
            rt,
            manager: Arc::new(NetDiagManager::new()),
            tx,
            rx,
            active_tab: NetDiagTab::HttpDebugger,
            http_dbg,
            quick_target: "127.0.0.1:5432".into(),
            quick_busy: false,
            quick_report: None,
            quick_error: None,
            tcp_host: "127.0.0.1".into(),
            tcp_port: "5432".into(),
            tcp_count: "4".into(),
            tcp_busy: false,
            tcp_results: Vec::new(),
            ping_busy: false,
            ping_result: None,
            alive_host: "127.0.0.1".into(),
            alive_busy: false,
            alive_report: None,
            batch_input: "127.0.0.1:3306,5432,6379,27017".into(),
            batch_busy: false,
            batch_results: Vec::new(),
            cidr_input: "127.0.0.0/30".into(),
            cidr_port: "5432".into(),
            cidr_concurrency: "32".into(),
            cidr_task_id: None,
            cidr_note: String::new(),
            cidr_results: Vec::new(),
            monitor_interval_ms: "1000".into(),
            monitor_task_id: None,
            monitor_points: Vec::new(),
            http_url: "https://example.com".into(),
            http_busy: false,
            http_report: None,
            http_error: None,
            dns_domain: "example.com".into(),
            dns_type: "A".into(),
            dns_busy: false,
            dns_results: Vec::new(),
            tls_target: "example.com:443".into(),
            tls_busy: false,
            tls_report: None,
            tls_error: None,
            cors_url: "https://example.com/api".into(),
            cors_origin: "http://localhost:5173".into(),
            cors_method: "POST".into(),
            cors_headers: "content-type, authorization".into(),
            cors_busy: false,
            cors_report: None,
            cors_error: None,
            ip_busy: false,
            ip_report: None,
            subnet_cidr: "192.168.1.0/24".into(),
            subnet_info: initial_subnet,
            subnet_error: None,
            port_filter: String::new(),
            ports_busy: false,
            local_ports: Vec::new(),
            udp_target: "127.0.0.1:53".into(),
            udp_payload: "ping".into(),
            udp_hex: false,
            udp_busy: false,
            udp_result: None,
            udp_error: None,
            trace_host: "127.0.0.1".into(),
            trace_task_id: None,
            trace_hops: Vec::new(),
            raw_tcp_host: "127.0.0.1".into(),
            raw_tcp_port: "5432".into(),
            raw_tcp_id: None,
            raw_tcp_send: "hello".into(),
            raw_tcp_hex: false,
            raw_tcp_logs: Vec::new(),
            wh_bind: "127.0.0.1".into(),
            wh_port: "9090".into(),
            wh_status_code: "200".into(),
            wh_body: r#"{"ok":true}"#.into(),
            wh_running: false,
            wh_records: Vec::new(),
            wh_selected_idx: None,
            wh_error: None,
        }
    }

    /// 从数据库连接或 SSH 主机右键一键拉起网络诊断并自动运行。
    pub fn prefill_and_diagnose(&mut self, host: String, port: u16) {
        self.active_tab = NetDiagTab::Connectivity;
        self.tcp_host = host.clone();
        self.tcp_port = port.to_string();
        self.quick_target = format!("{host}:{port}");
        self.trigger_quick_host(host, port);
    }

    fn trigger_quick_host(&mut self, host: String, port: u16) {
        self.quick_busy = true;
        self.quick_error = None;
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let res = quick_diagnose_host_port(&host, port, 2500)
                .await
                .map_err(|e| e.to_string());
            let _ = tx.send(NetDiagEvent::Quick(res));
        });
    }

    fn trigger_quick(&mut self) {
        let target = self.quick_target.trim().to_owned();
        if target.is_empty() {
            return;
        }
        if !target.contains("://") {
            if let Some((h, p_str)) = target.rsplit_once(':') {
                if let Ok(port) = p_str.parse::<u16>() {
                    let host = h.trim_matches(['[', ']']).to_owned();
                    if !host.is_empty() && port > 0 {
                        self.tcp_host = host.clone();
                        self.tcp_port = port.to_string();
                        self.trigger_quick_host(host, port);
                        return;
                    }
                }
            }
        }
        self.quick_busy = true;
        self.quick_error = None;
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let res = quick_diagnose(&target, 2500)
                .await
                .map_err(|e| e.to_string());
            let _ = tx.send(NetDiagEvent::Quick(res));
        });
    }

    fn poll(&mut self) {
        while let Ok(ev) = self.rx.try_recv() {
            match ev {
                NetDiagEvent::Quick(Ok(report)) => {
                    self.quick_busy = false;
                    self.quick_report = Some(report);
                    self.quick_error = None;
                }
                NetDiagEvent::Quick(Err(err)) => {
                    self.quick_busy = false;
                    self.quick_error = Some(err);
                }
                NetDiagEvent::TcpPing(res) => {
                    self.tcp_busy = false;
                    self.tcp_results = res;
                }
                NetDiagEvent::Ping(res) => {
                    self.ping_busy = false;
                    self.ping_result = Some(res);
                }
                NetDiagEvent::Alive(rep) => {
                    self.alive_busy = false;
                    self.alive_report = Some(rep);
                }
                NetDiagEvent::BatchScan(res) => {
                    self.batch_busy = false;
                    self.batch_results = res;
                }
                NetDiagEvent::ScanTick(res) => self.cidr_results.push(res),
                NetDiagEvent::ScanDone { total, error } => {
                    self.cidr_task_id = None;
                    self.cidr_note = match error {
                        Some(err) => format!("扫描失败: {err}"),
                        None => format!("扫描完成，共探测 {} 个主机", total.unwrap_or(0)),
                    };
                }
                NetDiagEvent::MonitorTick(res) => {
                    self.monitor_points.push(res);
                    if self.monitor_points.len() > MAX_MONITOR_POINTS {
                        let drop_n = self.monitor_points.len() - MAX_MONITOR_POINTS;
                        self.monitor_points.drain(0..drop_n);
                    }
                }
                NetDiagEvent::Waterfall(Ok(rep)) => {
                    self.http_busy = false;
                    self.http_report = Some(rep);
                    self.http_error = None;
                }
                NetDiagEvent::Waterfall(Err(err)) => {
                    self.http_busy = false;
                    self.http_error = Some(err);
                }
                NetDiagEvent::Dns(res) => {
                    self.dns_busy = false;
                    self.dns_results = res;
                }
                NetDiagEvent::Tls(Ok(rep)) => {
                    self.tls_busy = false;
                    self.tls_report = Some(rep);
                    self.tls_error = None;
                }
                NetDiagEvent::Tls(Err(err)) => {
                    self.tls_busy = false;
                    self.tls_error = Some(err);
                }
                NetDiagEvent::Cors(Ok(rep)) => {
                    self.cors_busy = false;
                    self.cors_report = Some(rep);
                    self.cors_error = None;
                }
                NetDiagEvent::Cors(Err(err)) => {
                    self.cors_busy = false;
                    self.cors_error = Some(err);
                }
                NetDiagEvent::IpInfo(rep) => {
                    self.ip_busy = false;
                    self.ip_report = Some(rep);
                }
                NetDiagEvent::LocalPorts(Ok(list)) => {
                    self.ports_busy = false;
                    self.local_ports = list;
                }
                NetDiagEvent::LocalPorts(Err(_)) => self.ports_busy = false,
                NetDiagEvent::Udp(Ok(res)) => {
                    self.udp_busy = false;
                    self.udp_result = Some(res);
                    self.udp_error = None;
                }
                NetDiagEvent::Udp(Err(err)) => {
                    self.udp_busy = false;
                    self.udp_error = Some(err);
                }
                NetDiagEvent::TraceHop(hop) => self.trace_hops.push(hop),
                NetDiagEvent::TcpConnected(Ok(id)) => self.raw_tcp_id = Some(id),
                NetDiagEvent::TcpConnected(Err(err)) => {
                    self.raw_tcp_logs.push(TcpMessage::new("error", err.as_bytes()));
                }
                NetDiagEvent::TcpMsg(msg) => {
                    self.raw_tcp_logs.push(msg);
                    if self.raw_tcp_logs.len() > 500 {
                        let drop_n = self.raw_tcp_logs.len() - 500;
                        self.raw_tcp_logs.drain(0..drop_n);
                    }
                }
                NetDiagEvent::WebhookStarted(Ok(status)) => {
                    self.wh_running = status.running;
                    self.wh_error = None;
                }
                NetDiagEvent::WebhookStarted(Err(err)) => {
                    self.wh_running = false;
                    self.wh_error = Some(err);
                }
                NetDiagEvent::WebhookStopped(status) => {
                    self.wh_running = status.running;
                }
                NetDiagEvent::WebhookRecord(rec) => {
                    self.wh_records.insert(0, rec);
                    if self.wh_records.len() > 500 {
                        self.wh_records.truncate(500);
                    }
                    if self.wh_selected_idx.is_none() {
                        self.wh_selected_idx = Some(0);
                    }
                }
            }
        }
    }

    pub fn render(&mut self, ui: &mut Ui, mono: FontId, dark: bool) {
        self.poll();
        let pal = AntPalette::for_theme(dark);

        let labels = [
            "接口调试",
            "连通性与监测",
            "HTTP 链路耗时",
            "DNS / TLS / CORS",
            "IP / 子网 / 端口",
            "UDP / Trace / TCP",
            "Webhook Echo",
        ];
        let mut idx = match self.active_tab {
            NetDiagTab::HttpDebugger => 0,
            NetDiagTab::Connectivity => 1,
            NetDiagTab::Waterfall => 2,
            NetDiagTab::DnsTlsCors => 3,
            NetDiagTab::IpSubnetPorts => 4,
            NetDiagTab::SocketTrace => 5,
            NetDiagTab::Webhook => 6,
        };
        if antd_underline_tabs(ui, &labels, &mut idx, dark) {
            self.active_tab = match idx {
                0 => NetDiagTab::HttpDebugger,
                1 => NetDiagTab::Connectivity,
                2 => NetDiagTab::Waterfall,
                3 => NetDiagTab::DnsTlsCors,
                4 => NetDiagTab::IpSubnetPorts,
                5 => NetDiagTab::SocketTrace,
                _ => NetDiagTab::Webhook,
            };
        }
        ui.add_space(8.0);

        let bg = if dark {
            Color32::from_rgb(0x19, 0x1E, 0x1D)
        } else {
            Color32::from_rgb(0xF4, 0xF6, 0xF2)
        };
        egui::Frame::new()
            .fill(bg)
            .inner_margin(Margin::symmetric(10, 8))
            .show(ui, |ui| {
                ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 10.0;
                    match self.active_tab {
                        NetDiagTab::HttpDebugger => self.http_dbg.render(ui, &mono, dark),
                        NetDiagTab::Connectivity => self.render_connectivity(ui, &mono, dark, pal),
                        NetDiagTab::Waterfall => self.render_waterfall(ui, &mono, dark),
                        NetDiagTab::DnsTlsCors => self.render_dns_tls_cors(ui, &mono, dark),
                        NetDiagTab::IpSubnetPorts => self.render_ip_subnet_ports(ui, &mono, dark),
                        NetDiagTab::SocketTrace => self.render_socket_trace(ui, &mono, dark),
                        NetDiagTab::Webhook => self.render_webhook(ui, &mono, dark),
                    }
                });
            });

        if self.monitor_task_id.is_some()
            || self.cidr_task_id.is_some()
            || self.trace_task_id.is_some()
            || self.wh_running
            || self.quick_busy
            || self.tcp_busy
            || self.ping_busy
            || self.alive_busy
            || self.http_busy
            || self.dns_busy
            || self.tls_busy
            || self.cors_busy
        {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(120));
        }
    }

    fn render_connectivity(&mut self, ui: &mut Ui, mono: &FontId, dark: bool, pal: AntPalette) {
        nd_card(ui, "一键快速诊断（数据库 host:port / URL）", dark, |ui| {
            ui.horizontal(|ui| {
                nd_input(ui, &mut self.quick_target, "127.0.0.1:5432 或 https://example.com", 320.0, 30.0, dark);
                if nd_btn(ui, if self.quick_busy { "诊断中..." } else { "开始诊断" }, BtnKind::Primary, 30.0, dark)
                    .clicked()
                    && !self.quick_busy
                {
                    self.trigger_quick();
                }
            });
            if let Some(err) = &self.quick_error {
                nd_badge(ui, err, BRAND_DANGER, dark);
            }
            if let Some(rep) = &self.quick_report {
                let col = if rep.tcp_check.reachable { BRAND_EMERALD } else { BRAND_DANGER };
                ui.horizontal_wrapped(|ui| {
                    nd_badge(
                        ui,
                        &format!(
                            "{}:{} · {}",
                            rep.target_host,
                            rep.target_port,
                            if rep.tcp_check.reachable { "可达" } else { "不可达" }
                        ),
                        col,
                        dark,
                    );
                    ui.label(RichText::new(&rep.summary).size(12.0).color(pal.text));
                });
            }
        });

        nd_card(ui, "无 Ping 存活探测（禁 ping / 禁 telnet 内网专用）", dark, |ui| {
            ui.horizontal_wrapped(|ui| {
                nd_input(ui, &mut self.alive_host, "目标 IP 或域名", 240.0, 30.0, dark);
                if nd_btn(ui, if self.alive_busy { "探测中..." } else { "无 Ping 探测" }, BtnKind::Primary, 30.0, dark).clicked() && !self.alive_busy {
                    let host = if self.alive_host.trim().is_empty() {
                        self.tcp_host.trim().to_owned()
                    } else {
                        self.alive_host.trim().to_owned()
                    };
                    self.alive_busy = true;
                    let tx = self.tx.clone();
                    self.rt.spawn(async move {
                        let rep = host_alive_probe(&host, None, 900).await;
                        let _ = tx.send(NetDiagEvent::Alive(rep));
                    });
                }
                ui.label(RichText::new("并发探测 16 个常见端口：开放或收到 TCP RST 均证明主机在线，并自动查 ARP MAC").size(11.5).color(pal.text_muted));
            });
            if let Some(rep) = &self.alive_report {
                let col = if rep.alive { BRAND_EMERALD } else { BRAND_WARN };
                ui.horizontal_wrapped(|ui| {
                    nd_badge(ui, if rep.alive { "在线" } else { "未检测到存活信号" }, col, dark);
                    if let Some(mac) = &rep.arp_mac {
                        nd_badge(ui, &format!("ARP MAC: {mac}"), pal.brand, dark);
                    }
                    ui.label(RichText::new(&rep.summary).size(12.0));
                });
                ui.horizontal_wrapped(|ui| {
                    for item in &rep.items {
                        let (label, c) = match item.state {
                            PortProbeState::Open => (format!(":{} 开放", item.port), BRAND_EMERALD),
                            PortProbeState::Refused => (format!(":{} RST(在线)", item.port), BRAND_WARN),
                            PortProbeState::Timeout => (format!(":{} 超时", item.port), pal.text_muted),
                            PortProbeState::Error => (format!(":{} 异常", item.port), BRAND_DANGER),
                        };
                        nd_badge(ui, &label, c, dark);
                    }
                });
            }
        });

        nd_card(ui, "TCPing / ICMP Ping / 持续监测（egui_plot，最近 1,000 点）", dark, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label("主机");
                nd_input(ui, &mut self.tcp_host, "127.0.0.1", 150.0, 30.0, dark);
                ui.label("端口");
                nd_input(ui, &mut self.tcp_port, "5432", 68.0, 30.0, dark);
                ui.label("次数");
                nd_input(ui, &mut self.tcp_count, "4", 46.0, 30.0, dark);
                if nd_btn(ui, if self.tcp_busy { "探测中..." } else { "TCPing" }, BtnKind::Primary, 30.0, dark).clicked() && !self.tcp_busy {
                    let host = self.tcp_host.trim().to_owned();
                    let port = self.tcp_port.trim().parse::<u16>().unwrap_or(80);
                    let count = self.tcp_count.trim().parse::<usize>().unwrap_or(4).clamp(1, 50);
                    self.tcp_busy = true;
                    let tx = self.tx.clone();
                    self.rt.spawn(async move {
                        let mut out = Vec::new();
                        for _ in 0..count {
                            out.push(tcping(&host, port, 2000).await);
                        }
                        let _ = tx.send(NetDiagEvent::TcpPing(out));
                    });
                }
                if nd_btn(ui, if self.ping_busy { "Ping中..." } else { "Ping" }, BtnKind::Default, 30.0, dark).clicked() && !self.ping_busy {
                    let host = self.tcp_host.trim().to_owned();
                    let count = self.tcp_count.trim().parse::<usize>().unwrap_or(4).clamp(1, 50);
                    self.ping_busy = true;
                    let tx = self.tx.clone();
                    self.rt.spawn(async move {
                        let res = run_ping(&host, count, 1500).await;
                        let _ = tx.send(NetDiagEvent::Ping(res));
                    });
                }
                ui.add_space(6.0);
                let (sep_rect, _) = ui.allocate_exact_size(Vec2::new(1.0, 18.0), egui::Sense::hover());
                ui.painter().line_segment(
                    [sep_rect.center_top(), sep_rect.center_bottom()],
                    Stroke::new(1.0_f32, pal.border),
                );
                ui.add_space(6.0);
                ui.label("间隔 ms");
                nd_input(ui, &mut self.monitor_interval_ms, "1000", 62.0, 30.0, dark);
                if let Some(id) = self.monitor_task_id.clone() {
                    if nd_btn(ui, "停止监测", BtnKind::Danger, 30.0, dark).clicked() {
                        let mgr = self.manager.clone();
                        self.monitor_task_id = None;
                        self.rt.spawn(async move {
                            mgr.stop_task(&id).await;
                        });
                    }
                } else if nd_btn(ui, "开始监测", BtnKind::Primary, 30.0, dark).clicked() {
                    self.monitor_points.clear();
                    let host = self.tcp_host.trim().to_owned();
                    let port = self.tcp_port.trim().parse::<u16>().unwrap_or(80);
                    let interval = self.monitor_interval_ms.trim().parse::<u64>().unwrap_or(1000).max(200);
                    let id = Uuid::new_v4().to_string();
                    self.monitor_task_id = Some(id.clone());
                    let tx = self.tx.clone();
                    let mgr = self.manager.clone();
                    self.rt.spawn(async move {
                        let (mtx, mut mrx) = mpsc::channel(128);
                        let handle = start_monitor(host, port, 1500, interval, mtx);
                        mgr.monitors.insert(id, handle).await;
                        while let Some(tick) = mrx.recv().await {
                            if tx.send(NetDiagEvent::MonitorTick(tick)).is_err() {
                                break;
                            }
                        }
                    });
                }
            });

            if let Some(p) = &self.ping_result {
                ui.label(RichText::new(format!(
                    "[{}] 收 {}/{} · 丢包 {:.1}% · avg {} ms · jitter {} ms",
                    p.method,
                    p.received,
                    p.sent,
                    p.loss_percent,
                    p.avg_ms.map(|v| format!("{v:.1}")).unwrap_or_else(|| "-".into()),
                    p.jitter_ms.map(|v| format!("{v:.1}")).unwrap_or_else(|| "-".into()),
                )).color(if p.received > 0 { BRAND_EMERALD } else { BRAND_DANGER }));
            }

            if !self.monitor_points.is_empty() {
                let pts: PlotPoints = self
                    .monitor_points
                    .iter()
                    .enumerate()
                    .filter(|(_, p)| p.reachable)
                    .map(|(i, p)| [i as f64, p.latency_ms.unwrap_or(0.0)])
                    .collect();
                Plot::new("netdiag_monitor_plot")
                    .height(160.0)
                    .allow_zoom(false)
                    .allow_drag(false)
                    .show(ui, |plot_ui| {
                        plot_ui.line(Line::new(pts).color(pal.brand).width(2.0_f32).name("TCPing ms"));
                    });
            }

            if !self.tcp_results.is_empty() {
                TableBuilder::new(ui)
                    .striped(true)
                    .column(Column::initial(180.0))
                    .column(Column::initial(80.0))
                    .column(Column::remainder())
                    .header(22.0, |mut h| {
                        h.col(|ui| { ui.strong("目标"); });
                        h.col(|ui| { ui.strong("状态"); });
                        h.col(|ui| { ui.strong("耗时 / 错误"); });
                    })
                    .body(|mut b| {
                        for r in &self.tcp_results {
                            b.row(20.0, |mut row| {
                                row.col(|ui| { ui.label(RichText::new(format!("{}:{}", r.host, r.port)).font(mono.clone())); });
                                row.col(|ui| {
                                    ui.label(RichText::new(if r.reachable { "可达" } else { "失败" })
                                        .color(if r.reachable { BRAND_EMERALD } else { BRAND_DANGER }));
                                });
                                row.col(|ui| {
                                    let text = r.latency_ms.map(|v| format!("{v:.2} ms")).or_else(|| r.error.clone()).unwrap_or_default();
                                    ui.label(text);
                                });
                            });
                        }
                    });
            }
        });

        nd_card(ui, "批量端口扫描（默认包含常用数据库端口）", dark, |ui| {
            ui.horizontal(|ui| {
                nd_input(ui, &mut self.batch_input, "127.0.0.1:3306,5432,6379", 360.0, 30.0, dark);
                if nd_btn(ui, if self.batch_busy { "扫描中..." } else { "批量扫描" }, BtnKind::Primary, 30.0, dark).clicked() && !self.batch_busy {
                    let targets = parse_targets(&self.batch_input, DEFAULT_DB_PORTS);
                    self.batch_busy = true;
                    let tx = self.tx.clone();
                    self.rt.spawn(async move {
                        let res = batch_tcping(targets, 32, 1500, None).await;
                        let _ = tx.send(NetDiagEvent::BatchScan(res));
                    });
                }
            });
            if !self.batch_results.is_empty() {
                for r in self.batch_results.iter().take(40) {
                    let col = if r.reachable { BRAND_EMERALD } else { pal.text_muted };
                    ui.label(RichText::new(format!(
                        "{}:{}  {}  {}",
                        r.host,
                        r.port,
                        if r.reachable { "开放" } else { "关闭" },
                        r.latency_ms.map(|v| format!("{v:.1}ms")).unwrap_or_default()
                    )).font(mono.clone()).color(col));
                }
            }
        });

        nd_card(ui, "CIDR 网段端口扫描（上限 4,096 主机 / 128 并发）", dark, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label("网段");
                nd_input(ui, &mut self.cidr_input, "127.0.0.0/30", 160.0, 30.0, dark);
                ui.label("端口");
                nd_input(ui, &mut self.cidr_port, "5432", 68.0, 30.0, dark);
                ui.label("并发");
                nd_input(ui, &mut self.cidr_concurrency, "32", 52.0, 30.0, dark);
                if let Some(id) = self.cidr_task_id.clone() {
                    if nd_btn(ui, "停止", BtnKind::Danger, 26.0, dark).clicked() {
                        let mgr = self.manager.clone();
                        self.cidr_task_id = None;
                        self.cidr_note = "已停止扫描".into();
                        self.rt.spawn(async move {
                            mgr.stop_task(&id).await;
                        });
                    }
                } else if nd_btn(ui, "扫描网段", BtnKind::Primary, 26.0, dark).clicked() {
                    self.cidr_results.clear();
                    self.cidr_note = "正在扫描...".into();
                    let cidr = self.cidr_input.trim().to_owned();
                    let port = self.cidr_port.trim().parse::<u16>().unwrap_or(5432);
                    let conc = self.cidr_concurrency.trim().parse::<usize>().unwrap_or(32).clamp(1, 128);
                    let id = Uuid::new_v4().to_string();
                    self.cidr_task_id = Some(id.clone());
                    let cancel = CancellationToken::new();
                    let mgr = self.manager.clone();
                    let tx = self.tx.clone();
                    self.rt.spawn(async move {
                        mgr.register_scan(id.clone(), cancel.clone()).await;
                        let (stx, mut srx) = mpsc::channel(128);
                        let forward_tx = tx.clone();
                        tokio::spawn(async move {
                            while let Some(res) = srx.recv().await {
                                let _ = forward_tx.send(NetDiagEvent::ScanTick(res));
                            }
                        });
                        let out = cidr_scan(&cidr, port, conc, 1200, 4096, stx, cancel).await;
                        mgr.finish_scan(&id).await;
                        match out {
                            Ok(total) => { let _ = tx.send(NetDiagEvent::ScanDone { total: Some(total), error: None }); }
                            Err(err) => { let _ = tx.send(NetDiagEvent::ScanDone { total: None, error: Some(err.to_string()) }); }
                        }
                    });
                }
            });
            if !self.cidr_note.is_empty() {
                ui.label(RichText::new(&self.cidr_note).size(12.0));
            }
            for r in self.cidr_results.iter().take(100) {
                ui.label(RichText::new(format!("存活 {}:{} ({:.1} ms)", r.host, r.port, r.latency_ms.unwrap_or(0.0))).font(mono.clone()).color(BRAND_EMERALD));
            }
        });
    }

    fn render_waterfall(&mut self, ui: &mut Ui, mono: &FontId, dark: bool) {
        nd_card(ui, "HTTP 五阶段链路耗时瀑布图（DNS / TCP / TLS / TTFB / Transfer）", dark, |ui| {
            ui.horizontal(|ui| {
                nd_input(ui, &mut self.http_url, "https://example.com", 400.0, 26.0, dark);
                if nd_btn(ui, if self.http_busy { "分析中..." } else { "分析耗时" }, BtnKind::Primary, 26.0, dark).clicked() && !self.http_busy {
                    let url = self.http_url.trim().to_owned();
                    self.http_busy = true;
                    self.http_error = None;
                    let tx = self.tx.clone();
                    self.rt.spawn(async move {
                        let res = http_waterfall(&url, 15000).await.map_err(|e| e.to_string());
                        let _ = tx.send(NetDiagEvent::Waterfall(res));
                    });
                }
            });
            if let Some(err) = &self.http_error {
                ui.label(RichText::new(err).color(BRAND_DANGER));
            }
            if let Some(rep) = &self.http_report {
                ui.add_space(6.0);
                ui.label(format!("HTTP {} · IP {} · 总耗时 {:.2} ms", rep.status_code, rep.resolved_ip, rep.total_ms));
                let total = rep.total_ms.max(0.1) as f32;
                let mut offset = 0.0f32;
                let mut stages = vec![
                    ("DNS 解析", rep.dns_ms as f32, Color32::from_rgb(0x31, 0x5E, 0x87)),
                    ("TCP 建连", rep.tcp_ms as f32, Color32::from_rgb(0xD9, 0x77, 0x06)),
                ];
                if let Some(tls) = rep.tls_ms {
                    stages.push(("TLS 握手", tls as f32, Color32::from_rgb(0x6D, 0x5C, 0xAE)));
                }
                stages.push(("TTFB 首字节", rep.ttfb_ms as f32, Color32::from_rgb(0x00, 0xB4, 0x2A)));
                stages.push(("响应下载", rep.transfer_ms as f32, Color32::from_rgb(0x08, 0x91, 0xB2)));
                for (name, ms, color) in stages {
                    ui.horizontal(|ui| {
                        ui.add_sized([100.0, 22.0], egui::Label::new(name));
                        let track_w = (ui.available_width() - 100.0).max(160.0);
                        let (rect, resp) = ui.allocate_exact_size(Vec2::new(track_w, 20.0), egui::Sense::hover());
                        ui.painter().rect_filled(rect, CornerRadius::same(4), Color32::from_rgba_unmultiplied(148, 163, 184, 40));
                        let start_x = rect.left() + (offset / total).min(0.98) * track_w;
                        let bar_w = ((ms / total) * track_w).max(3.0).min(rect.right() - start_x);
                        let bar = egui::Rect::from_min_size(egui::pos2(start_x, rect.top() + 2.0), Vec2::new(bar_w, 16.0));
                        ui.painter().rect_filled(bar, CornerRadius::same(3), color);
                        resp.on_hover_text(format!("{name}: {ms:.2} ms ({:.1}%)", ms / total * 100.0));
                        ui.label(RichText::new(format!("{ms:.2} ms")).font(mono.clone()));
                    });
                    offset += ms;
                }
            }
        });
    }

    fn render_dns_tls_cors(&mut self, ui: &mut Ui, mono: &FontId, dark: bool) {
        nd_card(ui, "DNS 多服务器并行对比（系统 / 阿里 / Cloudflare / Google）", dark, |ui| {
            ui.horizontal(|ui| {
                nd_input(ui, &mut self.dns_domain, "example.com", 240.0, 26.0, dark);
                nd_input(ui, &mut self.dns_type, "A", 70.0, 26.0, dark);
                if nd_btn(ui, if self.dns_busy { "查询中..." } else { "并行对比" }, BtnKind::Primary, 26.0, dark).clicked() && !self.dns_busy {
                    let domain = self.dns_domain.trim().to_owned();
                    let rtype = self.dns_type.trim().to_owned();
                    self.dns_busy = true;
                    let tx = self.tx.clone();
                    self.rt.spawn(async move {
                        let res = dns_compare(&domain, &rtype).await;
                        let _ = tx.send(NetDiagEvent::Dns(res));
                    });
                }
            });
            for r in &self.dns_results {
                let text = r.error.as_deref().map(|e| format!("ERR: {e}")).unwrap_or_else(|| r.values.join(", "));
                ui.label(RichText::new(format!("{:<12} {:>6.1}ms  {}", r.server, r.latency_ms, text)).font(mono.clone()));
            }
        });

        nd_card(ui, "TLS 证书检查", dark, |ui| {
            ui.horizontal(|ui| {
                nd_input(ui, &mut self.tls_target, "example.com:443", 240.0, 26.0, dark);
                if nd_btn(ui, if self.tls_busy { "探测中..." } else { "检查证书" }, BtnKind::Primary, 26.0, dark).clicked() && !self.tls_busy {
                    let target = self.tls_target.trim().to_owned();
                    self.tls_busy = true;
                    self.tls_error = None;
                    let tx = self.tx.clone();
                    self.rt.spawn(async move {
                        let res = inspect_tls(&target, 6000).await.map_err(|e| e.to_string());
                        let _ = tx.send(NetDiagEvent::Tls(res));
                    });
                }
            });
            if let Some(err) = &self.tls_error {
                ui.label(RichText::new(err).color(BRAND_DANGER));
            }
            if let Some(cert) = &self.tls_report {
                let col = if cert.days_remaining < 0 {
                    BRAND_DANGER
                } else if cert.days_remaining < 30 {
                    BRAND_WARN
                } else {
                    BRAND_EMERALD
                };
                ui.label(RichText::new(format!("{} · 剩余 {} 天", cert.negotiated_protocol, cert.days_remaining)).color(col).strong());
                ui.label(format!("颁发者: {}", cert.issuer));
                ui.label(format!("主题: {}", cert.subject));
                ui.label(format!("SAN: {}", cert.san_domains.join(", ")));
            }
        });

        nd_card(ui, "CORS 预检诊断", dark, |ui| {
            ui.horizontal(|ui| {
                ui.label("URL");
                nd_input(ui, &mut self.cors_url, "https://example.com/api", 280.0, 26.0, dark);
                ui.label("Origin");
                nd_input(ui, &mut self.cors_origin, "http://localhost:5173", 180.0, 26.0, dark);
                nd_input(ui, &mut self.cors_method, "POST", 70.0, 26.0, dark);
                if nd_btn(ui, if self.cors_busy { "预检中..." } else { "执行预检" }, BtnKind::Primary, 26.0, dark).clicked() && !self.cors_busy {
                    let url = self.cors_url.trim().to_owned();
                    let origin = self.cors_origin.trim().to_owned();
                    let method = self.cors_method.trim().to_owned();
                    let headers: Vec<String> = self.cors_headers.split(',').map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()).collect();
                    self.cors_busy = true;
                    self.cors_error = None;
                    let tx = self.tx.clone();
                    self.rt.spawn(async move {
                        let res = cors_check(&url, &origin, &method, &headers, 6000).await.map_err(|e| e.to_string());
                        let _ = tx.send(NetDiagEvent::Cors(res));
                    });
                }
            });
            if let Some(err) = &self.cors_error {
                ui.label(RichText::new(err).color(BRAND_DANGER));
            }
            if let Some(rep) = &self.cors_report {
                ui.label(RichText::new(if rep.allowed { "CORS 预检通过" } else { "CORS 预检存在问题" })
                    .color(if rep.allowed { BRAND_EMERALD } else { BRAND_DANGER }).strong());
                for issue in &rep.issues {
                    ui.label(format!("• {issue}"));
                }
            }
        });
    }

    fn render_ip_subnet_ports(&mut self, ui: &mut Ui, mono: &FontId, dark: bool) {
        nd_card(ui, "本机网卡与公网 IP", dark, |ui| {
            ui.horizontal(|ui| {
                if nd_btn(ui, if self.ip_busy { "刷新中..." } else { "刷新 IP 信息" }, BtnKind::Primary, 26.0, dark).clicked() && !self.ip_busy {
                    self.ip_busy = true;
                    let tx = self.tx.clone();
                    self.rt.spawn(async move {
                        let _ = tx.send(NetDiagEvent::IpInfo(ip_info(5000).await));
                    });
                }
            });
            if let Some(rep) = &self.ip_report {
                ui.label(format!("公网 IP: {}", rep.public_ip.as_deref().unwrap_or_else(|| rep.public_ip_error.as_deref().unwrap_or("未获取"))));
                for iface in &rep.local_interfaces {
                    ui.label(RichText::new(format!("{:<20} {}", iface.name, iface.addresses.join(", "))).font(mono.clone()));
                }
            }
        });

        nd_card(ui, "CIDR 子网计算器（实时同步）", dark, |ui| {
            if nd_input(ui, &mut self.subnet_cidr, "192.168.1.0/24", 220.0, 26.0, dark).changed() {
                match subnet_calc(&self.subnet_cidr) {
                    Ok(info) => { self.subnet_info = Some(info); self.subnet_error = None; }
                    Err(err) => { self.subnet_info = None; self.subnet_error = Some(err.to_string()); }
                }
            }
            if let Some(err) = &self.subnet_error {
                ui.label(RichText::new(err).color(BRAND_DANGER));
            }
            if let Some(info) = &self.subnet_info {
                ui.label(RichText::new(format!(
                    "网络: {}  掩码: {}  广播: {}  可用: {} - {} ({}/{})",
                    info.network, info.netmask, info.broadcast, info.first_usable, info.last_usable, info.usable_hosts, info.total_hosts
                )).font(mono.clone()));
            }
        });

        nd_card(ui, "本机监听端口", dark, |ui| {
            ui.horizontal(|ui| {
                nd_input(ui, &mut self.port_filter, "按端口/进程/协议过滤", 240.0, 26.0, dark);
                if nd_btn(ui, if self.ports_busy { "读取中..." } else { "查询端口" }, BtnKind::Primary, 26.0, dark).clicked() && !self.ports_busy {
                    let filter = self.port_filter.trim().to_owned();
                    self.ports_busy = true;
                    let tx = self.tx.clone();
                    self.rt.spawn(async move {
                        let res = tokio::task::spawn_blocking(move || list_local_ports(&filter).map_err(|e| e.to_string()))
                            .await
                            .unwrap_or_else(|e| Err(e.to_string()));
                        let _ = tx.send(NetDiagEvent::LocalPorts(res));
                    });
                }
            });
            for p in self.local_ports.iter().take(60) {
                ui.label(RichText::new(format!(
                    "{:<4} {:<18} :{:<6} {:<12} {:>6}  {}",
                    p.protocol,
                    p.address,
                    p.port,
                    p.state,
                    p.pid.map(|v| v.to_string()).unwrap_or_else(|| "-".into()),
                    p.process
                )).font(mono.clone()));
            }
        });
    }

    fn render_socket_trace(&mut self, ui: &mut Ui, mono: &FontId, dark: bool) {
        nd_card(ui, "UDP 探测（Text / Hex）", dark, |ui| {
            ui.horizontal(|ui| {
                nd_input(ui, &mut self.udp_target, "127.0.0.1:53", 180.0, 26.0, dark);
                nd_input(ui, &mut self.udp_payload, "ping", 200.0, 26.0, dark);
                antd_checkbox(ui, &mut self.udp_hex, "Hex", dark);
                if nd_btn(ui, if self.udp_busy { "发送中..." } else { "发送" }, BtnKind::Primary, 26.0, dark).clicked() && !self.udp_busy {
                    let target = self.udp_target.trim().to_owned();
                    let payload = self.udp_payload.clone();
                    let is_hex = self.udp_hex;
                    self.udp_busy = true;
                    self.udp_error = None;
                    let tx = self.tx.clone();
                    self.rt.spawn(async move {
                        let res = udp_probe(&target, &payload, is_hex, 2000).await.map_err(|e| e.to_string());
                        let _ = tx.send(NetDiagEvent::Udp(res));
                    });
                }
            });
            if let Some(err) = &self.udp_error {
                ui.label(RichText::new(err).color(BRAND_DANGER));
            }
            if let Some(res) = &self.udp_result {
                nd_console(ui, dark, |ui| {
                    ui.label(RichText::new(format!(
                        "目标: {} | 发送 {}B | 回复: {} | Hex: {} | 耗时: {}",
                        res.target,
                        res.sent_bytes,
                        res.reply.as_deref().unwrap_or("-"),
                        res.reply_hex.as_deref().unwrap_or("-"),
                        res.latency_ms.map(|v| format!("{v:.2}ms")).unwrap_or_else(|| res.error.clone().unwrap_or_default())
                    )).font(mono.clone()).color(Color32::from_rgb(0xE7, 0xED, 0xF4)));
                });
            }
        });

        nd_card(ui, "Traceroute 路由追踪", dark, |ui| {
            ui.horizontal(|ui| {
                nd_input(ui, &mut self.trace_host, "127.0.0.1", 220.0, 26.0, dark);
                if let Some(id) = self.trace_task_id.clone() {
                    if nd_btn(ui, "停止", BtnKind::Danger, 26.0, dark).clicked() {
                        let mgr = self.manager.clone();
                        self.trace_task_id = None;
                        self.rt.spawn(async move {
                            mgr.stop_task(&id).await;
                        });
                    }
                } else if nd_btn(ui, "开始追踪", BtnKind::Primary, 26.0, dark).clicked() {
                    self.trace_hops.clear();
                    let host = self.trace_host.trim().to_owned();
                    let id = Uuid::new_v4().to_string();
                    self.trace_task_id = Some(id.clone());
                    let mgr = self.manager.clone();
                    let tx = self.tx.clone();
                    self.rt.spawn(async move {
                        if let Ok(mut handle) = start_traceroute(&host, 30) {
                            if let Some(mut rx) = handle.take_rx() {
                                tokio::spawn(async move {
                                    while let Some(hop) = rx.recv().await {
                                        if tx.send(NetDiagEvent::TraceHop(hop)).is_err() {
                                            break;
                                        }
                                    }
                                });
                            }
                            mgr.insert_trace(id, handle).await;
                        }
                    });
                }
            });
            if !self.trace_hops.is_empty() {
                nd_console(ui, dark, |ui| {
                    for h in &self.trace_hops {
                        ui.label(RichText::new(format!("#{} {} {}", h.hop, h.ip, h.raw)).font(mono.clone()).color(Color32::from_rgb(0xE7, 0xED, 0xF4)));
                    }
                });
            }
        });

        nd_card(ui, "原始 TCP 交互客户端", dark, |ui| {
            ui.horizontal(|ui| {
                nd_input(ui, &mut self.raw_tcp_host, "127.0.0.1", 150.0, 26.0, dark);
                nd_input(ui, &mut self.raw_tcp_port, "5432", 68.0, 26.0, dark);
                if let Some(id) = self.raw_tcp_id.clone() {
                    if nd_btn(ui, "断开", BtnKind::Danger, 26.0, dark).clicked() {
                        self.raw_tcp_id = None;
                        let mgr = self.manager.clone();
                        self.rt.spawn(async move {
                            mgr.tcp_clients.disconnect(&id).await;
                        });
                    }
                } else if nd_btn(ui, "连接", BtnKind::Primary, 26.0, dark).clicked() {
                    let host = self.raw_tcp_host.trim().to_owned();
                    let port = self.raw_tcp_port.trim().parse::<u16>().unwrap_or(80);
                    let mgr = self.manager.clone();
                    let tx = self.tx.clone();
                    self.rt.spawn(async move {
                        match TcpConnection::connect(&host, port, 5000).await {
                            Ok(mut conn) => {
                                let id = conn.id.clone();
                                if let Some(mut rx) = conn.take_messages() {
                                    let mtx = tx.clone();
                                    tokio::spawn(async move {
                                        while let Some(msg) = rx.recv().await {
                                            if mtx.send(NetDiagEvent::TcpMsg(msg)).is_err() {
                                                break;
                                            }
                                        }
                                    });
                                }
                                mgr.tcp_clients.insert(conn).await;
                                let _ = tx.send(NetDiagEvent::TcpConnected(Ok(id)));
                            }
                            Err(err) => {
                                let _ = tx.send(NetDiagEvent::TcpConnected(Err(err.to_string())));
                            }
                        }
                    });
                }
                nd_input(ui, &mut self.raw_tcp_send, "发送内容", 200.0, 26.0, dark);
                antd_checkbox(ui, &mut self.raw_tcp_hex, "Hex", dark);
                if nd_btn(ui, "发送", BtnKind::Default, 26.0, dark).clicked() {
                    if let Some(id) = self.raw_tcp_id.clone() {
                        let payload = self.raw_tcp_send.clone();
                        let is_hex = self.raw_tcp_hex;
                        let mgr = self.manager.clone();
                        self.rt.spawn(async move {
                            let _ = mgr.tcp_clients.send(&id, &payload, is_hex).await;
                        });
                    }
                }
            });
            if !self.raw_tcp_logs.is_empty() {
                nd_console(ui, dark, |ui| {
                    for msg in self.raw_tcp_logs.iter().rev().take(40) {
                        ui.label(RichText::new(format!("[{}] {} ({})", msg.direction.to_uppercase(), msg.payload, msg.hex)).font(mono.clone()).color(Color32::from_rgb(0xE7, 0xED, 0xF4)));
                    }
                });
            }
        });
    }

    fn render_webhook(&mut self, ui: &mut Ui, mono: &FontId, dark: bool) {
        nd_card(ui, "本地 Webhook Echo Server", dark, |ui| {
            ui.horizontal_wrapped(|ui| {
                nd_input(ui, &mut self.wh_bind, "127.0.0.1", 100.0, 26.0, dark);
                nd_input(ui, &mut self.wh_port, "9090", 68.0, 26.0, dark);
                nd_input(ui, &mut self.wh_status_code, "200", 54.0, 26.0, dark);
                nd_input(ui, &mut self.wh_body, r#"{"ok":true}"#, 200.0, 26.0, dark);
                if self.wh_running {
                    if nd_btn(ui, "停止", BtnKind::Danger, 26.0, dark).clicked() {
                        let mgr = self.manager.clone();
                        let tx = self.tx.clone();
                        self.rt.spawn(async move {
                            let prev = mgr.webhook.lock().await.take();
                            let status = if let Some(mut srv) = prev {
                                let _ = srv.stop().await;
                                srv.status()
                            } else {
                                WebhookStatus { running: false, port: 9090, status_code: 200, body: String::new(), records: Vec::new() }
                            };
                            let _ = tx.send(NetDiagEvent::WebhookStopped(status));
                        });
                    }
                } else if nd_btn(ui, "启动", BtnKind::Primary, 26.0, dark).clicked() {
                    let bind = self.wh_bind.trim().to_owned();
                    let port = self.wh_port.trim().parse::<u16>().unwrap_or(9090);
                    let status = self.wh_status_code.trim().parse::<u16>().unwrap_or(200);
                    let body = self.wh_body.clone();
                    let mgr = self.manager.clone();
                    let tx = self.tx.clone();
                    self.rt.spawn(async move {
                        let prev = mgr.webhook.lock().await.take();
                        if let Some(mut srv) = prev {
                            let _ = srv.stop().await;
                        }
                        match start_webhook_on(&bind, port, status, body).await {
                            Ok(mut srv) => {
                                if let Some(mut rx) = srv.events.take() {
                                    let rtx = tx.clone();
                                    tokio::spawn(async move {
                                        while let Some(rec) = rx.recv().await {
                                            if rtx.send(NetDiagEvent::WebhookRecord(rec)).is_err() {
                                                break;
                                            }
                                        }
                                    });
                                }
                                let snap = srv.status();
                                *mgr.webhook.lock().await = Some(srv);
                                let _ = tx.send(NetDiagEvent::WebhookStarted(Ok(snap)));
                            }
                            Err(err) => {
                                let _ = tx.send(NetDiagEvent::WebhookStarted(Err(err.to_string())));
                            }
                        }
                    });
                }
                if nd_btn(ui, "清空", BtnKind::Default, 26.0, dark).clicked() {
                    self.wh_records.clear();
                    self.wh_selected_idx = None;
                }
            });
            if self.wh_bind.trim() == "0.0.0.0" {
                ui.label(RichText::new("注意：绑定 0.0.0.0 后局域网其他主机也可访问此回调端口").color(BRAND_WARN).size(12.0));
            }
            if let Some(err) = &self.wh_error {
                ui.label(RichText::new(err).color(BRAND_DANGER));
            }
            ui.add_space(6.0);
            ui.columns(2, |cols| {
                cols[0].strong(format!("回调记录 ({})", self.wh_records.len()));
                for (i, rec) in self.wh_records.iter().enumerate().take(60) {
                    let selected = self.wh_selected_idx == Some(i);
                    let label = format!("{} {} {}", rec.method, rec.path, rec.remote_addr);
                    if cols[0].selectable_label(selected, label).clicked() {
                        self.wh_selected_idx = Some(i);
                    }
                }
                cols[1].strong("请求详情");
                if let Some(rec) = self.wh_selected_idx.and_then(|i| self.wh_records.get(i)) {
                    cols[1].label(RichText::new(format!("{} {}{}", rec.method, rec.path, if rec.query.is_empty() { String::new() } else { format!("?{}", rec.query) })).font(mono.clone()).strong());
                    for (k, v) in &rec.headers {
                        cols[1].label(RichText::new(format!("{k}: {v}")).font(mono.clone()).size(11.5));
                    }
                    cols[1].separator();
                    cols[1].label(RichText::new(&rec.body).font(mono.clone()));
                } else {
                    cols[1].label("选择左侧一条记录查看详情");
                }
            });
        });
    }
}
