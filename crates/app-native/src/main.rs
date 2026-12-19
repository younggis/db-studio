//! DB Studio Next — Pure Rust native GPU desktop workbench (eframe + egui + wgpu).
//!
//! Zero WebView2, zero Node.js sidecar:
//! - Direct in-process `gis-core` (GDAL/GEOS FFI, STR-tree, WKB, streaming CSV/NDJSON)
//! - Direct `db-core` (SQLite bundled, PostgreSQL/PostGIS async, Query Builder, Schema Diff, Backup)
//! - Direct `storage-core` (persistent connections, query history, BI charts, automations, audit log)
//! - Direct `ai-core` & `gis-agent` (54 controlled GIS tools, ApprovalGate, RAG retrieval)

mod map_view;
mod sql_highlight;
mod theme;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::Instant;

use chrono::Utc;
use db_core::{ColumnInfo, QueryResult, TableInfo};
use eframe::egui;
use egui::{Color32, RichText, ScrollArea};
use egui_extras::{Column, TableBuilder};
use egui_plot::{Bar, BarChart, Plot};
use gis_agent::{all_tool_descriptors, AgentSession, RiskLevel, ToolCategory};
use map_view::{render_map_canvas, MapCanvasState, MapLayer};
use storage_core::{
    AiModelSettings, BasemapConfig, ConnectionProfile, DatabaseEngine, LocalStore,
    QueryHistoryEntry, QueryHistoryStore,
};
use theme::{apply_theme, install_cjk_fonts, BRAND_DANGER, BRAND_EMERALD, BRAND_SKY, BRAND_WARN};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NavPage {
    Connections,
    SqlWorkbench,
    GisExchange,
    GisAgent,
    BiCharts,
    Tools,
    AiAssistant,
    Settings,
}

#[derive(Debug)]
enum BgEvent {
    QueryDone { tab_id: String, result: Result<QueryResult, String> },
    TablesLoaded { conn_id: String, tables: Result<Vec<TableInfo>, String> },
    ColumnsLoaded { table: String, columns: Result<Vec<ColumnInfo>, String> },
    ConnectionTested { msg: String, ok: bool },
    GisInspectDone(Result<gis_core::gdal_ffi::NativeInspectResult, String>),
    GisPreviewDone { name: String, result: Result<gis_core::gdal_ffi::NativePreviewResult, String> },
    GisOpDone(Result<String, String>),
    ExportDone(Result<String, String>),
    AiReply(Result<String, String>),
}

struct SqlTab {
    id: String,
    title: String,
    sql: String,
    result: Option<QueryResult>,
    error: Option<String>,
    running: bool,
}

struct DbStudioNextApp {
    rt: tokio::runtime::Runtime,
    tx: Sender<BgEvent>,
    rx: Receiver<BgEvent>,
    store: LocalStore,
    dark_mode: bool,
    page: NavPage,
    status_text: String,
    engine_info: gis_core::EngineInfo,
    startup_ms: u128,

    // Storage-backed state
    logo_texture: Option<egui::TextureHandle>,
    connections: Vec<ConnectionProfile>,
    active_conn_id: Option<String>,
    obj_browser_expanded: bool,
    sql_read_only: bool,
    new_conn_name: String,
    new_conn_engine: DatabaseEngine,
    new_conn_host: String,
    new_conn_port: String,
    new_conn_db: String,
    new_conn_user: String,
    new_conn_pass: String,
    new_conn_path: String,
    history: QueryHistoryStore,
    ai_settings: AiModelSettings,
    basemaps: Vec<BasemapConfig>,

    // Object browser (virtualized for 10,000+ tables)
    tables: Vec<TableInfo>,
    table_filter: String,
    selected_table: Option<String>,
    selected_columns: Vec<ColumnInfo>,

    // SQL Workbench (multi-tab + virtualized 1M-row table)
    tabs: Vec<SqlTab>,
    active_tab_idx: usize,
    query_limit: usize,
    show_history: bool,
    history_filter: String,

    // GIS Exchange & GPU Map Canvas
    gis_input_path: String,
    gis_output_path: String,
    gis_inspect: Option<gis_core::gdal_ffi::NativeInspectResult>,
    gis_buffer_dist: String,
    gis_simplify_tol: String,
    map_state: MapCanvasState,
    map_layers: Vec<MapLayer>,

    // 54-tool GIS Agent
    agent_session: AgentSession,
    agent_tool_filter: String,
    agent_category_filter: Option<ToolCategory>,
    agent_selected_handle: String,

    // AI Assistant
    ai_messages: Vec<(String, String)>,
    ai_input: String,
    ai_busy: bool,

    // Schema Diff & Tools
    diff_result_text: String,
}

impl DbStudioNextApp {
    fn new(cc: &eframe::CreationContext<'_>, started_at: Instant) -> Self {
        install_cjk_fonts(&cc.egui_ctx);
        apply_theme(&cc.egui_ctx, false);

        let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
        let (tx, rx) = channel();
        let store = LocalStore::open(LocalStore::default_dir()).expect("local store");
        let mut connections = store.load_connections().unwrap_or_default();
        if connections.is_empty() {
            let now = Utc::now();
            let preset = |name: &str, engine: DatabaseEngine, host: &str, port: u16, db: &str, user: &str| ConnectionProfile {
                id: Uuid::new_v4().to_string(),
                name: name.into(),
                engine,
                host: Some(host.into()),
                port: Some(port),
                database: Some(db.into()),
                user: Some(user.into()),
                password: Some(String::new()),
                path: None,
                ssl: false,
                tls_mode: storage_core::TlsMode::Disable,
                read_only: false,
                ssh: None,
                service_name: None,
                created_at: now,
                updated_at: now,
            };
            connections = vec![
                preset("PostgreSQL / PostGIS", DatabaseEngine::Postgres, "127.0.0.1", 25432, "dbstudio_test", "dbstudio"),
                preset("MySQL 8.4", DatabaseEngine::Mysql, "127.0.0.1", 23306, "dbstudio_test", "dbstudio"),
                preset("MariaDB 11.4", DatabaseEngine::Mariadb, "127.0.0.1", 23307, "dbstudio_test", "dbstudio"),
                preset("SQL Server 2022", DatabaseEngine::Sqlserver, "127.0.0.1", 21433, "master", "sa"),
                preset("Oracle 26ai Free", DatabaseEngine::Oracle, "127.0.0.1", 21521, "FREEPDB1", "system"),
                preset("MongoDB 7", DatabaseEngine::Mongodb, "127.0.0.1", 27018, "dbstudio_test", "dbstudio"),
                ConnectionProfile::new_sqlite("SQLite (本地文件)", ":memory:"),
            ];
        }
        let active_conn_id = connections.first().map(|c| c.id.clone());
        let logo_texture = load_logo_rgba(64).map(|(rgba, w, h)| {
            cc.egui_ctx.load_texture(
                "db_studio_logo",
                egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba),
                egui::TextureOptions::LINEAR,
            )
        });
        let history = store.load_history().unwrap_or_default();
        let ai_settings = store.load_ai_settings().unwrap_or_default();
        let basemaps = store.load_basemaps().unwrap_or_else(|_| BasemapConfig::defaults());
        let engine_info = gis_core::engine_info();

        let initial_tab = SqlTab {
            id: Uuid::new_v4().to_string(),
            title: "查询 1".into(),
            sql: "SELECT 1 AS id, 'DB Studio Next' AS engine, 'Pure Rust + wgpu' AS mode;".into(),
            result: None,
            error: None,
            running: false,
        };

        let startup_ms = started_at.elapsed().as_millis();
        Self {
            rt,
            tx,
            rx,
            store,
            dark_mode: false,
            page: NavPage::SqlWorkbench,
            status_text: format!(
                "就绪 · 纯 Rust 原生引擎启动耗时 {startup_ms} ms · {} 核心并行",
                engine_info.rayon_threads
            ),
            engine_info,
            startup_ms,
            logo_texture,
            connections,
            active_conn_id,
            obj_browser_expanded: true,
            sql_read_only: false,
            new_conn_name: String::new(),
            new_conn_engine: DatabaseEngine::Sqlite,
            new_conn_host: "127.0.0.1".into(),
            new_conn_port: "5432".into(),
            new_conn_db: "postgres".into(),
            new_conn_user: "postgres".into(),
            new_conn_pass: String::new(),
            new_conn_path: String::new(),
            history,
            ai_settings,
            basemaps,
            tables: Vec::new(),
            table_filter: String::new(),
            selected_table: None,
            selected_columns: Vec::new(),
            tabs: vec![initial_tab],
            active_tab_idx: 0,
            query_limit: 1_000,
            show_history: false,
            history_filter: String::new(),
            gis_input_path: String::new(),
            gis_output_path: String::new(),
            gis_inspect: None,
            gis_buffer_dist: "100".into(),
            gis_simplify_tol: "0.001".into(),
            map_state: MapCanvasState::default(),
            map_layers: Vec::new(),
            agent_session: AgentSession::new(),
            agent_tool_filter: String::new(),
            agent_category_filter: None,
            agent_selected_handle: "L1".into(),
            ai_messages: vec![(
                "assistant".into(),
                "你好！我是 DB Studio Next 原生 AI 助手（纯 Rust + reqwest/rustls），可在「设置」中配置 OpenAI 兼容模型。".into(),
            )],
            ai_input: String::new(),
            ai_busy: false,
            diff_result_text: String::new(),
        }
    }

    fn active_profile(&self) -> Option<&ConnectionProfile> {
        let id = self.active_conn_id.as_deref()?;
        self.connections.iter().find(|c| c.id == id)
    }

    fn poll_events(&mut self, ctx: &egui::Context) {
        while let Ok(ev) = self.rx.try_recv() {
            match ev {
                BgEvent::QueryDone { tab_id, result } => {
                    let conn_name = self
                        .active_profile()
                        .map(|p| p.name.clone())
                        .unwrap_or_else(|| "SQLite".into());
                    let conn_id = self.active_conn_id.clone().unwrap_or_default();
                    if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) {
                        tab.running = false;
                        match result {
                            Ok(qr) => {
                                self.status_text = format!(
                                    "查询完成：{} 行，耗时 {} ms{}",
                                    qr.row_count,
                                    qr.duration_ms,
                                    if qr.preview.as_ref().is_some_and(|p| p.has_more) {
                                        "（已达预览上限，可流式导出全量）"
                                    } else {
                                        ""
                                    }
                                );
                                self.history.entries.push(QueryHistoryEntry {
                                    id: Uuid::new_v4().to_string(),
                                    connection_id: conn_id,
                                    connection_name: conn_name,
                                    sql: tab.sql.clone(),
                                    executed_at: Utc::now(),
                                    duration_ms: qr.duration_ms,
                                    row_count: Some(qr.row_count),
                                    status: "success".into(),
                                    error: None,
                                });
                                let _ = self.store.save_history(&self.history);
                                tab.result = Some(qr);
                                tab.error = None;
                            }
                            Err(e) => {
                                self.status_text = format!("查询失败：{e}");
                                tab.error = Some(e);
                            }
                        }
                    }
                }
                BgEvent::TablesLoaded { conn_id, tables } => {
                    if self.active_conn_id.as_deref() == Some(conn_id.as_str()) {
                        match tables {
                            Ok(list) => {
                                self.status_text = format!("已加载 {} 个对象", list.len());
                                self.tables = list;
                            }
                            Err(e) => self.status_text = format!("读取库表失败：{e}"),
                        }
                    }
                }
                BgEvent::ColumnsLoaded { table, columns } => {
                    if self.selected_table.as_deref() == Some(table.as_str()) {
                        if let Ok(cols) = columns {
                            self.selected_columns = cols;
                        }
                    }
                }
                BgEvent::ConnectionTested { msg, ok } => {
                    self.status_text = if ok { format!("✅ {msg}") } else { format!("❌ {msg}") };
                }
                BgEvent::GisInspectDone(res) => match res {
                    Ok(info) => {
                        self.status_text = format!(
                            "GIS 检视成功：{} ({} 图层)",
                            info.driver_short_name,
                            info.layers.len()
                        );
                        self.gis_inspect = Some(info);
                    }
                    Err(e) => self.status_text = format!("GIS 检视失败：{e}"),
                },
                BgEvent::GisPreviewDone { name, result } => match result {
                    Ok(prev) => {
                        let color = match self.map_layers.len() % 4 {
                            0 => BRAND_SKY,
                            1 => BRAND_EMERALD,
                            2 => Color32::from_rgb(139, 92, 246),
                            _ => BRAND_WARN,
                        };
                        self.map_layers.push(MapLayer {
                            name: name.clone(),
                            geometries: prev.geometries,
                            color,
                            visible: true,
                        });
                        self.map_state.fit_layers(&self.map_layers, egui::Vec2::new(720.0, 420.0));
                        self.status_text = format!("已加载图层「{name}」至原生 GPU 地图画布（{} 要素）", prev.rows.len());
                    }
                    Err(e) => self.status_text = format!("图层预览失败：{e}"),
                },
                BgEvent::GisOpDone(res) => match res {
                    Ok(msg) => self.status_text = format!("✅ {msg}"),
                    Err(e) => self.status_text = format!("❌ {e}"),
                },
                BgEvent::ExportDone(res) => match res {
                    Ok(msg) => self.status_text = format!("✅ {msg}"),
                    Err(e) => self.status_text = format!("❌ 导出失败：{e}"),
                },
                BgEvent::AiReply(res) => {
                    self.ai_busy = false;
                    match res {
                        Ok(text) => self.ai_messages.push(("assistant".into(), text)),
                        Err(e) => self.ai_messages.push(("assistant".into(), format!("请求失败：{e}"))),
                    }
                }
            }
            ctx.request_repaint();
        }
    }

    fn run_active_query(&mut self) {
        let Some(profile) = self.active_profile().cloned() else {
            self.status_text = "请先在左侧选择或添加一个数据库连接".into();
            return;
        };
        if self.tabs.is_empty() {
            return;
        }
        let tab = &mut self.tabs[self.active_tab_idx];
        let tab_id = tab.id.clone();
        let sql = tab.sql.clone();
        let max_rows = self.query_limit;
        tab.running = true;
        tab.error = None;
        let tx = self.tx.clone();
        self.status_text = "正在执行查询...".into();
        self.rt.spawn(async move {
            let res = db_core::execute_query(&profile, &sql, max_rows)
                .await
                .map_err(|e| e.to_string());
            let _ = tx.send(BgEvent::QueryDone { tab_id, result: res });
        });
    }

    fn default_schema(profile: &ConnectionProfile) -> String {
        match profile.engine {
            DatabaseEngine::Sqlite => "main".into(),
            DatabaseEngine::Postgres => "public".into(),
            DatabaseEngine::Sqlserver => "dbo".into(),
            DatabaseEngine::Mysql | DatabaseEngine::Mariadb | DatabaseEngine::Mongodb => {
                profile.database.clone().unwrap_or_else(|| "information_schema".into())
            }
            DatabaseEngine::Oracle => profile.user.clone().unwrap_or_else(|| "SYSTEM".into()).to_ascii_uppercase(),
        }
    }

    fn refresh_tables(&mut self) {
        let Some(profile) = self.active_profile().cloned() else { return };
        let tx = self.tx.clone();
        let conn_id = profile.id.clone();
        let schema = Self::default_schema(&profile);
        self.rt.spawn(async move {
            let res = db_core::list_tables(&profile, &schema, 10_000)
                .await
                .map_err(|e| e.to_string());
            let _ = tx.send(BgEvent::TablesLoaded { conn_id, tables: res });
        });
    }

    fn load_columns(&mut self, table: String) {
        let Some(profile) = self.active_profile().cloned() else { return };
        let tx = self.tx.clone();
        let schema = Self::default_schema(&profile);
        self.selected_table = Some(table.clone());
        self.rt.spawn(async move {
            let res = db_core::list_columns(&profile, &schema, &table)
                .await
                .map_err(|e| e.to_string());
            let _ = tx.send(BgEvent::ColumnsLoaded { table, columns: res });
        });
    }

    fn page_title(&self) -> &'static str {
        match self.page {
            NavPage::Connections => "连接管理",
            NavPage::SqlWorkbench => "SQL 查询",
            NavPage::GisExchange => "GIS 交换",
            NavPage::GisAgent => "GIS AI 助手",
            NavPage::BiCharts => "图表",
            NavPage::Tools => "表设计与工具",
            NavPage::AiAssistant => "AI 助手",
            NavPage::Settings => "模型与地图设置",
        }
    }

    fn render_menu_bar(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        egui::menu::bar(ui, |ui| {
            ui.menu_button("File", |ui| {
                if ui.button("新建查询标签").clicked() {
                    let n = self.tabs.len() + 1;
                    self.tabs.push(SqlTab {
                        id: Uuid::new_v4().to_string(),
                        title: format!("查询 {n}"),
                        sql: String::new(),
                        result: None,
                        error: None,
                        running: false,
                    });
                    self.active_tab_idx = self.tabs.len() - 1;
                    self.page = NavPage::SqlWorkbench;
                    ui.close_menu();
                }
                if ui.button("连接管理").clicked() {
                    self.page = NavPage::Connections;
                    ui.close_menu();
                }
                ui.separator();
                if ui.button("退出").clicked() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            });
            ui.menu_button("Edit", |ui| {
                if ui.button("刷新对象浏览器").clicked() {
                    self.refresh_tables();
                    ui.close_menu();
                }
                if ui.button("切换查询历史").clicked() {
                    self.show_history = !self.show_history;
                    self.page = NavPage::SqlWorkbench;
                    ui.close_menu();
                }
            });
            ui.menu_button("View", |ui| {
                if ui.button(if self.dark_mode { "切换到浅色主题" } else { "切换到深色主题" }).clicked() {
                    self.dark_mode = !self.dark_mode;
                    apply_theme(ctx, self.dark_mode);
                    ui.close_menu();
                }
                ui.separator();
                if ui.button("SQL 编辑器").clicked() { self.page = NavPage::SqlWorkbench; ui.close_menu(); }
                if ui.button("GIS 交换").clicked() { self.page = NavPage::GisExchange; ui.close_menu(); }
                if ui.button("GIS AI (54)").clicked() { self.page = NavPage::GisAgent; ui.close_menu(); }
                if ui.button("BI 图表").clicked() { self.page = NavPage::BiCharts; ui.close_menu(); }
            });
            ui.menu_button("Window", |ui| {
                if ui.button("工具集 / 表设计").clicked() { self.page = NavPage::Tools; ui.close_menu(); }
                if ui.button("AI 助手").clicked() { self.page = NavPage::AiAssistant; ui.close_menu(); }
                if ui.button("设置").clicked() { self.page = NavPage::Settings; ui.close_menu(); }
            });
        });
    }

    fn render_top_bar(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let fg = if self.dark_mode { Color32::from_rgb(0xEE, 0xF3, 0xF8) } else { Color32::from_rgb(0x23, 0x29, 0x25) };
        let muted = if self.dark_mode { Color32::from_rgb(0x9A, 0xAA, 0xBC) } else { Color32::from_rgb(0x58, 0x62, 0x5D) };
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            if let Some(tex) = &self.logo_texture {
                ui.add(egui::Image::new((tex.id(), egui::vec2(22.0, 22.0))));
            }
            ui.label(RichText::new("DB STUDIO").strong().size(13.0).color(fg));
            ui.add_space(6.0);
            ui.label(RichText::new(self.page_title()).size(12.0).color(muted));

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                if ui.small_button("?").on_hover_text("DB Studio Next · Pure Rust + wgpu").clicked() {
                    self.status_text = format!("DB Studio Next · {} 核心并行 · 启动耗时 {} ms", self.engine_info.rayon_threads, self.startup_ms);
                }
                for (label, target) in [
                    ("审计与诊断", NavPage::GisAgent),
                    ("地图配置", NavPage::Settings),
                    ("模型设置", NavPage::Settings),
                    ("图表", NavPage::BiCharts),
                    ("自动化", NavPage::Tools),
                    ("表设计", NavPage::Tools),
                    ("备份", NavPage::Tools),
                ] {
                    if ui.add(egui::Button::new(RichText::new(label).size(11.5).color(fg)).frame(false)).clicked() {
                        self.page = target;
                    }
                }
                ui.separator();
                if ui.add(egui::Button::new(RichText::new(if self.dark_mode { "☀" } else { "☾" }).size(13.0)).frame(false)).on_hover_text("切换深浅色").clicked() {
                    self.dark_mode = !self.dark_mode;
                    apply_theme(ctx, self.dark_mode);
                }
                if ui.add(egui::Button::new(RichText::new("⟳").size(13.0)).frame(false)).on_hover_text("刷新对象").clicked() {
                    self.refresh_tables();
                }
            });
        });
    }

    fn render_sidebar(&mut self, ui: &mut egui::Ui) {
        let accent = if self.dark_mode { theme::BRAND_SKY_DARK } else { BRAND_SKY };
        let selected_bg = if self.dark_mode { Color32::from_rgb(0x35, 0x42, 0x3C) } else { Color32::from_rgb(0xE6, 0xED, 0xE7) };
        let hover_bg = if self.dark_mode { Color32::from_rgb(0x31, 0x39, 0x36) } else { Color32::from_rgb(0xED, 0xF1, 0xED) };
        let muted = if self.dark_mode { Color32::from_rgb(0x9A, 0xAA, 0xBC) } else { Color32::from_rgb(0x66, 0x73, 0x6A) };

        // ---- Upper section: Connections ----
        ui.horizontal(|ui| {
            ui.label(RichText::new("连接").strong().size(11.5));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(egui::Button::new(RichText::new("+").size(14.0)).frame(false)).on_hover_text("新建/管理连接").clicked() {
                    self.page = NavPage::Connections;
                }
            });
        });
        ui.add_space(2.0);

        let mut activate_conn: Option<String> = None;
        let conn_list_h = (ui.available_height() * 0.42).clamp(130.0, 320.0);
        ScrollArea::vertical().id_salt("sidebar_conns").max_height(conn_list_h).show(ui, |ui| {
            for (idx, conn) in self.connections.iter().enumerate() {
                let active = self.active_conn_id.as_deref() == Some(conn.id.as_str());
                let badge = match idx {
                    0 => "①", 1 => "②", 2 => "③", 3 => "④", 4 => "⑤", 5 => "⑥", 6 => "⑦", 7 => "⑧", _ => "●",
                };
                let desired = egui::vec2(ui.available_width(), 36.0);
                let (rect, resp) = ui.allocate_exact_size(desired, egui::Sense::click());
                if active {
                    ui.painter().rect_filled(rect, egui::CornerRadius::same(6), selected_bg);
                    let bar = egui::Rect::from_min_size(rect.min, egui::vec2(3.0, rect.height()));
                    ui.painter().rect_filled(bar, egui::CornerRadius::same(2), accent);
                } else if resp.hovered() {
                    ui.painter().rect_filled(rect, egui::CornerRadius::same(6), hover_bg);
                }
                let text_col = if active { accent } else { ui.visuals().text_color() };
                ui.painter().text(
                    egui::pos2(rect.left() + 10.0, rect.top() + 12.0),
                    egui::Align2::LEFT_CENTER,
                    format!("{badge}  {}", conn.name),
                    egui::FontId::proportional(11.5),
                    text_col,
                );
                ui.painter().text(
                    egui::pos2(rect.left() + 26.0, rect.top() + 26.0),
                    egui::Align2::LEFT_CENTER,
                    conn.endpoint_label(),
                    egui::FontId::monospace(9.5),
                    muted,
                );
                if resp.clicked() {
                    activate_conn = Some(conn.id.clone());
                }
                if resp.double_clicked() {
                    activate_conn = Some(conn.id.clone());
                    self.page = NavPage::SqlWorkbench;
                }
            }
        });
        if let Some(id) = activate_conn {
            self.active_conn_id = Some(id);
            self.refresh_tables();
        }

        ui.add_space(6.0);
        ui.separator();

        // ---- Lower section: Object Browser ----
        ui.horizontal(|ui| {
            ui.label(RichText::new("对象浏览器").strong().size(11.5));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(egui::Button::new("⟳").frame(false)).on_hover_text("刷新对象").clicked() {
                    self.refresh_tables();
                }
                if ui.add(egui::Button::new(if self.obj_browser_expanded { "⌃" } else { "⌄" }).frame(false)).clicked() {
                    self.obj_browser_expanded = !self.obj_browser_expanded;
                }
            });
        });
        ui.add(
            egui::TextEdit::singleline(&mut self.table_filter)
                .desired_width(f32::INFINITY)
                .hint_text("过滤对象 / Schema..."),
        );
        ui.add_space(3.0);

        if let Some(p) = self.active_profile() {
            let db_label = p.database.clone().unwrap_or_else(|| "main".into());
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("▾ 🛢 {}", p.name)).size(11.5).strong());
            });
            ui.horizontal(|ui| {
                ui.add_space(12.0);
                ui.label(RichText::new(format!("› {db_label} ({})", self.tables.len())).size(11.0).color(muted));
            });
        }

        let term = self.table_filter.trim().to_ascii_lowercase();
        let filtered: Vec<usize> = self
            .tables
            .iter()
            .enumerate()
            .filter(|(_, t)| term.is_empty() || t.name.to_ascii_lowercase().contains(&term))
            .map(|(i, _)| i)
            .collect();

        // Virtualized scrolling list handles 10,000+ tables at 60fps.
        let mut clicked_table: Option<String> = None;
        let mut preview_table: Option<String> = None;
        let mut inspect_table: Option<String> = None;
        let mut copy_name: Option<String> = None;
        if self.obj_browser_expanded {
            ScrollArea::vertical().id_salt("sidebar_objects").auto_shrink([false, false]).show_rows(ui, 22.0, filtered.len(), |ui, range| {
                for pos in range {
                    let tbl = &self.tables[filtered[pos]];
                    let selected = self.selected_table.as_deref() == Some(tbl.name.as_str());
                    let icon = if tbl.table_type == "view" { "◇" } else { "▤" };
                    let resp = ui.selectable_label(selected, format!("   {icon} {}", tbl.name));
                    if resp.clicked() {
                        clicked_table = Some(tbl.name.clone());
                    }
                    if resp.double_clicked() {
                        preview_table = Some(tbl.name.clone());
                    }
                    let tname = tbl.name.clone();
                    resp.context_menu(|ui| {
                        if ui.button("预览前 100 行").clicked() {
                            preview_table = Some(tname.clone());
                            ui.close_menu();
                        }
                        if ui.button("查看表结构").clicked() {
                            inspect_table = Some(tname.clone());
                            ui.close_menu();
                        }
                        if ui.button("复制表名").clicked() {
                            copy_name = Some(tname.clone());
                            ui.close_menu();
                        }
                    });
                }
            });
        }
        if let Some(t) = clicked_table {
            self.load_columns(t);
        }
        if let Some(t) = inspect_table {
            self.load_columns(t);
            self.page = NavPage::Tools;
        }
        if let Some(name) = copy_name {
            ui.ctx().copy_text(name.clone());
            self.status_text = format!("已复制表名：{name}");
        }
        if let Some(t) = preview_table {
            let engine = self.active_profile().map(|p| p.engine).unwrap_or(DatabaseEngine::Sqlite);
            let sql = db_core::query_builder::build_select_sql(&db_core::query_builder::SelectBuilderInput {
                engine,
                schema: None,
                table: t.clone(),
                columns: Vec::new(),
                where_clause: None,
                order_by: None,
                order_desc: false,
                limit: Some(100),
            });
            if let Some(tab) = self.tabs.get_mut(self.active_tab_idx) {
                tab.sql = sql;
                tab.title = t;
            }
            self.page = NavPage::SqlWorkbench;
            self.run_active_query();
        }
    }

    fn render_connections(&mut self, ui: &mut egui::Ui) {
        ui.heading("数据库连接管理");
        ui.separator();

        ui.group(|ui| {
            ui.label(RichText::new("新建连接").strong());
            egui::Grid::new("conn_form").num_columns(4).spacing([10.0, 8.0]).show(ui, |ui| {
                ui.label("名称");
                ui.text_edit_singleline(&mut self.new_conn_name);
                ui.label("引擎");
                egui::ComboBox::from_id_salt("engine_cb")
                    .selected_text(self.new_conn_engine.display_name())
                    .show_ui(ui, |ui| {
                        for e in [
                            DatabaseEngine::Sqlite,
                            DatabaseEngine::Postgres,
                            DatabaseEngine::Mysql,
                            DatabaseEngine::Mariadb,
                            DatabaseEngine::Sqlserver,
                            DatabaseEngine::Oracle,
                            DatabaseEngine::Mongodb,
                        ] {
                            ui.selectable_value(&mut self.new_conn_engine, e, e.display_name());
                        }
                    });
                ui.end_row();

                if self.new_conn_engine == DatabaseEngine::Sqlite {
                    ui.label("文件路径");
                    ui.text_edit_singleline(&mut self.new_conn_path);
                    if ui.button("选择文件...").clicked() {
                        if let Some(p) = rfd::FileDialog::new()
                            .add_filter("SQLite", &["db", "sqlite", "sqlite3", "gpkg"])
                            .pick_file()
                        {
                            self.new_conn_path = p.display().to_string();
                        }
                    }
                    ui.end_row();
                } else {
                    ui.label("主机");
                    ui.text_edit_singleline(&mut self.new_conn_host);
                    ui.label("端口");
                    ui.text_edit_singleline(&mut self.new_conn_port);
                    ui.end_row();
                    ui.label("数据库");
                    ui.text_edit_singleline(&mut self.new_conn_db);
                    ui.label("用户名");
                    ui.text_edit_singleline(&mut self.new_conn_user);
                    ui.end_row();
                    ui.label("密码");
                    ui.add(egui::TextEdit::singleline(&mut self.new_conn_pass).password(true));
                    ui.end_row();
                }
            });

            if ui.button("保存连接").clicked() {
                let name = if self.new_conn_name.trim().is_empty() {
                    format!("{} 连接", self.new_conn_engine.display_name())
                } else {
                    self.new_conn_name.trim().to_string()
                };
                let profile = if self.new_conn_engine == DatabaseEngine::Sqlite {
                    ConnectionProfile::new_sqlite(name, if self.new_conn_path.is_empty() { ":memory:" } else { self.new_conn_path.trim() })
                } else {
                    let now = Utc::now();
                    ConnectionProfile {
                        id: Uuid::new_v4().to_string(),
                        name,
                        engine: self.new_conn_engine,
                        host: Some(self.new_conn_host.trim().to_string()),
                        port: self.new_conn_port.trim().parse().ok(),
                        database: Some(self.new_conn_db.trim().to_string()),
                        user: Some(self.new_conn_user.trim().to_string()),
                        password: Some(self.new_conn_pass.clone()),
                        path: None,
                        ssl: false,
                        tls_mode: storage_core::TlsMode::Disable,
                        read_only: false,
                        ssh: None,
                        service_name: None,
                        created_at: now,
                        updated_at: now,
                    }
                };
                self.active_conn_id = Some(profile.id.clone());
                self.connections.push(profile);
                let _ = self.store.save_connections(&self.connections);
                self.status_text = "连接已保存至本地配置".into();
                self.refresh_tables();
            }
        });

        ui.add_space(10.0);
        let mut to_remove: Option<usize> = None;
        let mut to_test: Option<ConnectionProfile> = None;
        let mut to_activate: Option<String> = None;

        ScrollArea::vertical().show(ui, |ui| {
            for (idx, conn) in self.connections.iter().enumerate() {
                ui.group(|ui| {
                    ui.horizontal(|ui| {
                        let active = self.active_conn_id.as_deref() == Some(conn.id.as_str());
                        ui.label(RichText::new(&conn.name).strong().color(if active { BRAND_SKY } else { ui.visuals().text_color() }));
                        ui.label(RichText::new(conn.engine.display_name()).small().weak());
                        ui.label(RichText::new(conn.endpoint_label()).small().monospace());
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("删除").clicked() {
                                to_remove = Some(idx);
                            }
                            if ui.small_button("测试").clicked() {
                                to_test = Some(conn.clone());
                            }
                            if ui.small_button("设为当前").clicked() {
                                to_activate = Some(conn.id.clone());
                            }
                        });
                    });
                });
            }
        });

        if let Some(i) = to_remove {
            self.connections.remove(i);
            let _ = self.store.save_connections(&self.connections);
        }
        if let Some(id) = to_activate {
            self.active_conn_id = Some(id);
            self.refresh_tables();
        }
        if let Some(p) = to_test {
            let tx = self.tx.clone();
            self.status_text = format!("正在测试 {}...", p.name);
            self.rt.spawn(async move {
                let ev = match db_core::test_connection(&p).await {
                    Ok(r) => BgEvent::ConnectionTested {
                        msg: format!("{} ({} ms)", r.version, r.latency_ms),
                        ok: true,
                    },
                    Err(e) => BgEvent::ConnectionTested {
                        msg: e.to_string(),
                        ok: false,
                    },
                };
                let _ = tx.send(ev);
            });
        }
    }

    fn render_sql_workbench(&mut self, ui: &mut egui::Ui) {
        let dark = self.dark_mode;
        let accent = if dark { theme::BRAND_SKY_DARK } else { BRAND_SKY };
        let muted = if dark { Color32::from_rgb(0x9A, 0xAA, 0xBC) } else { Color32::from_rgb(0x66, 0x73, 0x6A) };
        let border_col = if dark { Color32::from_rgb(0x35, 0x3D, 0x39) } else { Color32::from_rgb(0xE2, 0xE7, 0xE1) };
        let subtle_bg = if dark { Color32::from_rgb(0x26, 0x2D, 0x2A) } else { Color32::from_rgb(0xFA, 0xFB, 0xF9) };
        let card_bg = if dark { Color32::from_rgb(0x22, 0x28, 0x26) } else { Color32::WHITE };

        // ---- 1. Workspace Head (Title + Mode Switcher Pills) ----
        ui.horizontal(|ui| {
            let (badge_rect, _) = ui.allocate_exact_size(egui::vec2(28.0, 28.0), egui::Sense::hover());
            let soft_bg = if dark { Color32::from_rgb(0x26, 0x36, 0x46) } else { Color32::from_rgb(0xE8, 0xEF, 0xF6) };
            ui.painter().rect_filled(badge_rect, egui::CornerRadius::same(6), soft_bg);
            ui.painter().text(badge_rect.center(), egui::Align2::CENTER_CENTER, "</>", egui::FontId::monospace(10.5), accent);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.label(RichText::new("SQL 查询").strong().size(14.0));
                ui.label(RichText::new("编写 SQL 并直接查看执行结果").size(10.5).color(muted));
            });

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                for (label, target) in [
                    ("{} Mongo 文档", NavPage::Connections),
                    ("GIS 交换", NavPage::GisExchange),
                    ("</> SQL 编辑器", NavPage::SqlWorkbench),
                ] {
                    let is_active = self.page == target;
                    let btn = if is_active {
                        egui::Button::new(RichText::new(label).size(11.5).color(Color32::WHITE))
                            .fill(accent)
                            .corner_radius(egui::CornerRadius::same(6))
                    } else {
                        egui::Button::new(RichText::new(label).size(11.5).color(muted))
                            .fill(Color32::TRANSPARENT)
                            .frame(false)
                    };
                    if ui.add(btn).clicked() {
                        self.page = target;
                    }
                }
            });
        });
        ui.separator();

        // ---- 2. Connection & Action Toolbar ----
        let mut run_clicked = false;
        let mut export_clicked = false;
        let mut new_tab_clicked = false;
        let active_conn_name = self.active_profile().map(|p| p.name.clone()).unwrap_or_else(|| "未选择连接".into());
        let active_db = self.active_profile().and_then(|p| p.database.clone()).unwrap_or_else(|| "main".into());
        let active_schema = self.active_profile().map(Self::default_schema).unwrap_or_else(|| "public".into());

        egui::Frame::new()
            .fill(subtle_bg)
            .stroke(egui::Stroke::new(1.0_f32, border_col))
            .corner_radius(egui::CornerRadius::same(4))
            .inner_margin(egui::Margin::symmetric(8, 4))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("① {active_conn_name}")).size(11.5));
                    ui.separator();
                    ui.label(RichText::new(&active_db).size(11.5).color(muted));
                    ui.separator();
                    ui.label(RichText::new(&active_schema).size(11.5).color(muted));
                    ui.separator();
                    if let Some(tab) = self.tabs.get(self.active_tab_idx) {
                        let (risk_label, risk_color) = match ai_core::classify_sql_risk(&tab.sql) {
                            ai_core::SqlRisk::ReadOnly => ("默认", BRAND_EMERALD),
                            ai_core::SqlRisk::Write => ("写入", BRAND_WARN),
                            ai_core::SqlRisk::Destructive => ("高危", BRAND_DANGER),
                        };
                        ui.colored_label(risk_color, RichText::new(risk_label).size(11.0));
                    }
                    let lock_icon = if self.sql_read_only { "🔒" } else { "🔓" };
                    ui.toggle_value(&mut self.sql_read_only, lock_icon)
                        .on_hover_text("只读保护开关");

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        if ui.add(egui::Button::new(RichText::new("⟳").size(12.0)).frame(false)).on_hover_text("刷新对象").clicked() {
                            self.refresh_tables();
                        }
                        ui.toggle_value(&mut self.show_history, RichText::new("历史").size(11.5));
                        if ui.add(egui::Button::new(RichText::new("AI 助手").size(11.5)).frame(false)).clicked() {
                            self.page = NavPage::AiAssistant;
                        }
                        if ui.add(egui::Button::new(RichText::new("执行并导出").size(11.5)).frame(false)).clicked() {
                            export_clicked = true;
                        }
                        let running = self.tabs.get(self.active_tab_idx).is_some_and(|t| t.running);
                        if ui.add_enabled(!running, egui::Button::new(RichText::new("▶ 执行查询").size(11.5).color(BRAND_EMERALD)).frame(false)).clicked() {
                            run_clicked = true;
                        }
                        if ui.add(egui::Button::new(RichText::new("+ 新建查询").size(11.5)).frame(false)).clicked() {
                            new_tab_clicked = true;
                        }
                    });
                });
            });
        if new_tab_clicked {
            let n = self.tabs.len() + 1;
            self.tabs.push(SqlTab {
                id: Uuid::new_v4().to_string(),
                title: format!("查询 {n}"),
                sql: String::new(),
                result: None,
                error: None,
                running: false,
            });
            self.active_tab_idx = self.tabs.len() - 1;
        }
        if ui.input(|i| i.modifiers.ctrl && i.key_pressed(egui::Key::Enter)) {
            run_clicked = true;
        }
        if run_clicked {
            self.run_active_query();
        }

        // ---- Optional collapsible Query History drawer ----
        if self.show_history {
            let mut apply_sql: Option<String> = None;
            ui.group(|ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("查询历史").strong().size(11.5));
                    ui.add(egui::TextEdit::singleline(&mut self.history_filter).hint_text("筛选 SQL / 连接名...").desired_width(240.0));
                });
                let hterm = self.history_filter.trim().to_ascii_lowercase();
                ScrollArea::vertical().id_salt("sql_history_drawer").max_height(110.0).show(ui, |ui| {
                    for entry in self.history.entries.iter().rev().take(100) {
                        if !hterm.is_empty()
                            && !entry.sql.to_ascii_lowercase().contains(&hterm)
                            && !entry.connection_name.to_ascii_lowercase().contains(&hterm)
                        {
                            continue;
                        }
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(format!("[{} ms]", entry.duration_ms)).small().monospace().weak());
                            let preview: String = entry.sql.replace('\n', " ").chars().take(72).collect();
                            if ui.small_button("载入").clicked() {
                                apply_sql = Some(entry.sql.clone());
                            }
                            ui.label(RichText::new(preview).small().monospace());
                        });
                    }
                });
            });
            if let Some(sql) = apply_sql {
                if let Some(tab) = self.tabs.get_mut(self.active_tab_idx) {
                    tab.sql = sql;
                }
            }
        }

        ui.add_space(4.0);

        // ---- 3. SQL Editor Card (Tabs + Line-Number Gutter + Highlighted Editor) ----
        let editor_card_h = (ui.available_height() * 0.54).max(180.0);
        egui::Frame::new()
            .fill(card_bg)
            .stroke(egui::Stroke::new(1.0_f32, border_col))
            .corner_radius(egui::CornerRadius::same(4))
            .show(ui, |ui| {
                // Header strip: {} SQL 编辑器
                egui::Frame::new()
                    .fill(subtle_bg)
                    .inner_margin(egui::Margin::symmetric(8, 4))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("{} SQL 编辑器").size(11.0).color(muted));
                        });
                    });
                ui.separator();

                // Tab bar inside editor card
                ui.horizontal(|ui| {
                    ui.add_space(4.0);
                    let mut close_idx: Option<usize> = None;
                    for (i, tab) in self.tabs.iter().enumerate() {
                        let active = i == self.active_tab_idx;
                        let dot_color = if active { accent } else { muted };
                        let label = format!("● {} · {}", tab.title, active_conn_name);
                        let resp = ui.selectable_label(active, RichText::new(label).size(11.0).color(if active { accent } else { dot_color }));
                        if resp.clicked() {
                            self.active_tab_idx = i;
                        }
                        if self.tabs.len() > 1 && ui.small_button("×").clicked() {
                            close_idx = Some(i);
                        }
                    }
                    if ui.add(egui::Button::new(RichText::new("+").size(13.0)).frame(false)).clicked() {
                        let n = self.tabs.len() + 1;
                        self.tabs.push(SqlTab {
                            id: Uuid::new_v4().to_string(),
                            title: format!("查询 {n}"),
                            sql: String::new(),
                            result: None,
                            error: None,
                            running: false,
                        });
                        self.active_tab_idx = self.tabs.len() - 1;
                    }
                    if let Some(idx) = close_idx {
                        self.tabs.remove(idx);
                        self.active_tab_idx = self.active_tab_idx.min(self.tabs.len().saturating_sub(1));
                    }
                });
                ui.separator();

                // Line-number gutter + syntax-highlighted code editor
                let body_h = (editor_card_h - 62.0).max(110.0);
                if let Some(tab) = self.tabs.get_mut(self.active_tab_idx) {
                    let line_count = tab.sql.lines().count().max(1).max(tab.sql.chars().filter(|c| *c == '\n').count() + 1);
                    ScrollArea::vertical().id_salt("sql_editor_scroll").max_height(body_h).show(ui, |ui| {
                        ui.horizontal_top(|ui| {
                            ui.spacing_mut().item_spacing.x = 0.0;
                            let gutter_text = (1..=line_count.max(12)).map(|n| format!("{n:>3}")).collect::<Vec<_>>().join("\n");
                            egui::Frame::new()
                                .fill(subtle_bg)
                                .inner_margin(egui::Margin::symmetric(6, 4))
                                .show(ui, |ui| {
                                    ui.add(egui::Label::new(RichText::new(gutter_text).font(egui::FontId::monospace(12.0)).color(muted)).selectable(false));
                                });
                            ui.add_space(6.0);
                            let mut layouter = |ui: &egui::Ui, string: &str, wrap_width: f32| {
                                let mut job = sql_highlight::highlight_sql_job(string, egui::FontId::monospace(12.0), dark);
                                job.wrap.max_width = wrap_width;
                                ui.fonts(|f| f.layout_job(job))
                            };
                            ui.add(
                                egui::TextEdit::multiline(&mut tab.sql)
                                    .frame(false)
                                    .desired_rows(12)
                                    .desired_width(f32::INFINITY)
                                    .hint_text("输入 SQL 查询...")
                                    .layouter(&mut layouter),
                            );
                        });
                    });
                }
            });

        ui.add_space(4.0);

        // ---- 4. Query Results Card ----
        egui::Frame::new()
            .fill(card_bg)
            .stroke(egui::Stroke::new(1.0_f32, border_col))
            .corner_radius(egui::CornerRadius::same(4))
            .show(ui, |ui| {
                egui::Frame::new()
                    .fill(subtle_bg)
                    .inner_margin(egui::Margin::symmetric(8, 4))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("⊞ 查询结果").size(11.0).color(muted));
                            if let Some(qr) = self.tabs.get(self.active_tab_idx).and_then(|t| t.result.as_ref()) {
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    ui.label(RichText::new(format!("{} 行 · {} 列 · {} ms", qr.row_count, qr.columns.len(), qr.duration_ms)).small().color(muted));
                                });
                            }
                        });
                    });
                ui.separator();

                if let Some(tab) = self.tabs.get(self.active_tab_idx) {
                    if let Some(ref err) = tab.error {
                        ui.colored_label(BRAND_DANGER, err);
                    } else if let Some(ref qr) = tab.result {
                        if export_clicked {
                            if let Some(out) = rfd::FileDialog::new().add_filter("CSV", &["csv"]).save_file() {
                                let req = gis_core::export::ExportRowsRequest {
                                    output_path: out.display().to_string(),
                                    format: "csv".into(),
                                    columns: qr.columns.clone(),
                                    rows: qr.rows.clone(),
                                    include_bom: true,
                                    append: false,
                                };
                                let tx = self.tx.clone();
                                self.rt.spawn_blocking(move || {
                                    let res = gis_core::export::export_rows_to_file(&req)
                                        .map(|r| format!("已流式导出 {} 行 ({:.1} KiB)", r.row_count, r.bytes_written as f64 / 1024.0))
                                        .map_err(|e| e.to_string());
                                    let _ = tx.send(BgEvent::ExportDone(res));
                                });
                            }
                        }
                        let col_count = qr.columns.len().max(1);
                        TableBuilder::new(ui)
                            .striped(true)
                            .resizable(true)
                            .columns(Column::initial(120.0).at_least(60.0), col_count)
                            .header(22.0, |mut header| {
                                for col in &qr.columns {
                                    header.col(|ui| {
                                        ui.strong(col);
                                    });
                                }
                            })
                            .body(|body| {
                                body.rows(20.0, qr.rows.len(), |mut row| {
                                    let item = &qr.rows[row.index()];
                                    for col in &qr.columns {
                                        row.col(|ui| {
                                            let text = match item.get(col) {
                                                None | Some(serde_json::Value::Null) => "NULL".into(),
                                                Some(serde_json::Value::String(s)) => s.clone(),
                                                Some(v) => v.to_string(),
                                            };
                                            ui.label(text);
                                        });
                                    }
                                });
                            });
                    } else {
                        // Crisp centered empty state matching original screenshot
                        let avail = ui.available_size();
                        let h = avail.y.max(120.0);
                        ui.allocate_ui(egui::vec2(avail.x, h), |ui| {
                            ui.vertical_centered(|ui| {
                                ui.add_space((h * 0.34).max(16.0));
                                ui.label(RichText::new("⬓").size(28.0).color(border_col));
                                ui.label(RichText::new("No data").size(11.5).color(muted));
                            });
                        });
                    }
                }
            });
    }

    fn render_gis_exchange(&mut self, ui: &mut egui::Ui) {
        ui.heading("GIS 矢量/栅格工作台 · 原生 GPU 地图画布");
        ui.horizontal(|ui| {
            ui.label("输入文件:");
            ui.add(egui::TextEdit::singleline(&mut self.gis_input_path).desired_width(360.0));
            if ui.button("选择...").clicked() {
                if let Some(p) = rfd::FileDialog::new()
                    .add_filter("GIS", &["gpkg", "shp", "geojson", "geojsonl", "fgb", "kml", "tab", "tif", "tiff"])
                    .pick_file()
                {
                    self.gis_input_path = p.display().to_string();
                }
            }
            if ui.button("检视 (In-Process GDAL)").clicked() && !self.gis_input_path.trim().is_empty() {
                let p = self.gis_input_path.trim().to_string();
                let tx = self.tx.clone();
                self.rt.spawn_blocking(move || {
                    let res = gis_core::gdal_ffi::gdal_inspect(&gis_core::gdal_ffi::GdalInspectRequest {
                        path: p,
                        open_options: Vec::new(),
                        gdal_bin: None,
                        env: BTreeMap::new(),
                    })
                    .map_err(|e| e.to_string());
                    let _ = tx.send(BgEvent::GisInspectDone(res));
                });
            }
            if ui.button("加载到地图").clicked() {
                if let Some(info) = &self.gis_inspect {
                    if let Some(layer) = info.layers.first() {
                        let p = self.gis_input_path.trim().to_string();
                        let lname = layer.name.clone();
                        let tx = self.tx.clone();
                        self.rt.spawn_blocking(move || {
                            let res = gis_core::gdal_ffi::gdal_preview_attributes(&gis_core::gdal_ffi::GdalPreviewRequest {
                                path: p,
                                layer_name: lname.clone(),
                                limit: 20_000,
                                max_bytes: Some(48 * 1024 * 1024),
                                open_options: Vec::new(),
                                gdal_bin: None,
                                env: BTreeMap::new(),
                            })
                            .map_err(|e| e.to_string());
                            let _ = tx.send(BgEvent::GisPreviewDone { name: lname, result: res });
                        });
                    }
                }
            }
        });

        ui.horizontal(|ui| {
            ui.label("输出文件:");
            ui.add(egui::TextEdit::singleline(&mut self.gis_output_path).desired_width(360.0));
            ui.label("缓冲距离:");
            ui.add(egui::TextEdit::singleline(&mut self.gis_buffer_dist).desired_width(60.0));
            if ui.button("GEOS 缓冲").clicked() && !self.gis_input_path.is_empty() && !self.gis_output_path.is_empty() {
                let req = gis_core::spatial_ops::GeosSingleLayerOpRequest {
                    operation: "buffer".into(),
                    input_path: self.gis_input_path.trim().to_string(),
                    output_path: Some(self.gis_output_path.trim().to_string()),
                    driver_name: Some("GPKG".into()),
                    layer_name: None,
                    output_layer_name: None,
                    distance: self.gis_buffer_dist.parse().ok(),
                    quad_segs: Some(8),
                    tolerance: None,
                    preserve_topology: false,
                    gdal_bin: None,
                    env: BTreeMap::new(),
                };
                let tx = self.tx.clone();
                self.rt.spawn_blocking(move || {
                    let res = gis_core::spatial_ops::geos_single_layer_op(&req)
                        .map(|r| format!("GEOS 缓冲完成：{} 要素", r.feature_count))
                        .map_err(|e| e.to_string());
                    let _ = tx.send(BgEvent::GisOpDone(res));
                });
            }
            ui.label("抽稀容差:");
            ui.add(egui::TextEdit::singleline(&mut self.gis_simplify_tol).desired_width(56.0));
            if ui.button("GEOS 抽稀").clicked() && !self.gis_input_path.is_empty() && !self.gis_output_path.is_empty() {
                let req = gis_core::spatial_ops::GeosSingleLayerOpRequest {
                    operation: "simplify".into(),
                    input_path: self.gis_input_path.trim().to_string(),
                    output_path: Some(self.gis_output_path.trim().to_string()),
                    driver_name: Some("GPKG".into()),
                    layer_name: None,
                    output_layer_name: None,
                    distance: None,
                    quad_segs: None,
                    tolerance: self.gis_simplify_tol.parse().ok(),
                    preserve_topology: true,
                    gdal_bin: None,
                    env: BTreeMap::new(),
                };
                let tx = self.tx.clone();
                self.rt.spawn_blocking(move || {
                    let res = gis_core::spatial_ops::geos_single_layer_op(&req)
                        .map(|r| format!("GEOS 抽稀完成：{} 要素", r.feature_count))
                        .map_err(|e| e.to_string());
                    let _ = tx.send(BgEvent::GisOpDone(res));
                });
            }
            if ui.button("修复几何").clicked() && !self.gis_input_path.is_empty() && !self.gis_output_path.is_empty() {
                let req = gis_core::spatial_ops::GeosSingleLayerOpRequest {
                    operation: "fix_geometry".into(),
                    input_path: self.gis_input_path.trim().to_string(),
                    output_path: Some(self.gis_output_path.trim().to_string()),
                    driver_name: Some("GPKG".into()),
                    layer_name: None,
                    output_layer_name: None,
                    distance: None,
                    quad_segs: None,
                    tolerance: None,
                    preserve_topology: false,
                    gdal_bin: None,
                    env: BTreeMap::new(),
                };
                let tx = self.tx.clone();
                self.rt.spawn_blocking(move || {
                    let res = gis_core::spatial_ops::geos_single_layer_op(&req)
                        .map(|r| format!("GEOS 几何修复完成：{} 要素", r.feature_count))
                        .map_err(|e| e.to_string());
                    let _ = tx.send(BgEvent::GisOpDone(res));
                });
            }
            if ui.button("拓扑检查").clicked() && !self.gis_input_path.is_empty() {
                let req = gis_core::spatial_ops::GeosSingleLayerOpRequest {
                    operation: "check_geometry".into(),
                    input_path: self.gis_input_path.trim().to_string(),
                    output_path: None,
                    driver_name: None,
                    layer_name: None,
                    output_layer_name: None,
                    distance: None,
                    quad_segs: None,
                    tolerance: None,
                    preserve_topology: false,
                    gdal_bin: None,
                    env: BTreeMap::new(),
                };
                let tx = self.tx.clone();
                self.rt.spawn_blocking(move || {
                    let res = gis_core::spatial_ops::geos_single_layer_op(&req)
                        .map(|r| format!("拓扑检查完成：{} 要素，{} 无效几何", r.feature_count, r.invalid_count))
                        .map_err(|e| e.to_string());
                    let _ = tx.send(BgEvent::GisOpDone(res));
                });
            }
            if ui.selectable_label(self.map_state.measure_mode, "📏 测距").clicked() {
                self.map_state.measure_mode = !self.map_state.measure_mode;
                if !self.map_state.measure_mode {
                    self.map_state.measure_pts.clear();
                }
            }
            if ui.button("缩放至全图").clicked() {
                self.map_state.fit_layers(&self.map_layers, egui::Vec2::new(720.0, 420.0));
            }
        });

        if !self.map_layers.is_empty() {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("图层:").small().strong());
                for layer in &mut self.map_layers {
                    ui.checkbox(&mut layer.visible, RichText::new(&layer.name).color(layer.color));
                }
            });
        }
        ui.separator();
        render_map_canvas(ui, &mut self.map_state, &self.map_layers, ui.available_height() - 12.0);
    }

    fn render_gis_agent(&mut self, ui: &mut egui::Ui) {
        ui.heading("GIS AI 助手 · 54 受控工具注册表与审批台");

        // Scope registration & handle selector
        ui.horizontal(|ui| {
            if ui.button("注册当前 GIS 文件为句柄").clicked() && !self.gis_input_path.trim().is_empty() {
                let path = self.gis_input_path.trim().to_string();
                let label = PathBuf::from(&path)
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| path.clone());
                let h = self.agent_session.register_file(path, label);
                self.agent_selected_handle = h.id.clone();
                self.status_text = format!("已注册 GIS 句柄 {} -> {}", h.id, h.label);
            }
            ui.label("当前句柄:");
            egui::ComboBox::from_id_salt("agent_handle_cb")
                .selected_text(&self.agent_selected_handle)
                .show_ui(ui, |ui| {
                    for (id, h) in &self.agent_session.handles {
                        ui.selectable_value(&mut self.agent_selected_handle, id.clone(), format!("{id}: {}", h.label));
                    }
                });
            ui.label(RichText::new(format!("已注册 {} 个句柄 · {} 条审批 · {} 条日志", self.agent_session.handles.len(), self.agent_session.checkpoints.len(), self.agent_session.logs.len())).small().weak());
        });

        // L3 Approval Checkpoints panel
        let mut approve_idx: Option<(usize, bool)> = None;
        if !self.agent_session.checkpoints.is_empty() {
            ui.group(|ui| {
                ui.label(RichText::new("L3 写入/导出审批队列").strong().color(BRAND_WARN));
                for (i, cp) in self.agent_session.checkpoints.iter().enumerate() {
                    ui.horizontal(|ui| {
                        let status = match cp.approved {
                            None => ("待审批", BRAND_WARN),
                            Some(true) => ("已批准", BRAND_EMERALD),
                            Some(false) => ("已拒绝", BRAND_DANGER),
                        };
                        ui.colored_label(status.1, format!("[{}]", status.0));
                        ui.monospace(&cp.tool_name);
                        ui.label(&cp.summary);
                        if cp.approved.is_none() {
                            if ui.small_button("批准").clicked() {
                                approve_idx = Some((i, true));
                            }
                            if ui.small_button("拒绝").clicked() {
                                approve_idx = Some((i, false));
                            }
                        }
                    });
                }
            });
        }
        if let Some((i, decision)) = approve_idx {
            if let Some(cp) = self.agent_session.checkpoints.get_mut(i) {
                cp.approved = Some(decision);
                let msg = format!("[approval] {} -> {}", cp.tool_name, if decision { "approved" } else { "rejected" });
                self.agent_session.logs.push(msg.clone());
                self.status_text = msg;
            }
        }

        ui.horizontal(|ui| {
            ui.label("工具过滤:");
            ui.text_edit_singleline(&mut self.agent_tool_filter);
            for (label, cat) in [
                ("全部 (54)", None),
                ("核心", Some(ToolCategory::Core)),
                ("转换/入库", Some(ToolCategory::Data)),
                ("叠加", Some(ToolCategory::Overlay)),
                ("高级矢量", Some(ToolCategory::VectorAdvanced)),
                ("栅格", Some(ToolCategory::Raster)),
            ] {
                if ui.selectable_label(self.agent_category_filter == cat, label).clicked() {
                    self.agent_category_filter = cat;
                }
            }
        });
        ui.separator();

        let tools = all_tool_descriptors();
        let term = self.agent_tool_filter.trim().to_ascii_lowercase();
        let mut tool_to_run: Option<&'static str> = None;
        let log_height = if self.agent_session.logs.is_empty() { 0.0 } else { 110.0 };
        ScrollArea::vertical().max_height((ui.available_height() - log_height - 16.0).max(120.0)).show(ui, |ui| {
            for t in tools {
                if let Some(c) = self.agent_category_filter {
                    if t.category != c {
                        continue;
                    }
                }
                if !term.is_empty() && !t.name.contains(&term) && !t.description.to_ascii_lowercase().contains(&term) {
                    continue;
                }
                ui.horizontal(|ui| {
                    let risk_color = match t.risk {
                        RiskLevel::L1 => BRAND_EMERALD,
                        RiskLevel::L2 => BRAND_SKY,
                        RiskLevel::L3 => BRAND_WARN,
                    };
                    ui.colored_label(risk_color, format!("[{:?}]", t.risk));
                    ui.monospace(t.name);
                    ui.label(t.description);
                    let btn_label = if t.risk == RiskLevel::L3 { "申请审批" } else { "执行" };
                    if ui.small_button(btn_label).clicked() {
                        tool_to_run = Some(t.name);
                    }
                });
            }
        });
        if let Some(name) = tool_to_run {
            let handle_id = self.agent_selected_handle.clone();
            match self.agent_session.execute_core_tool(name, &handle_id) {
                Ok(msg) => self.status_text = format!("✅ {msg}"),
                Err(e) => self.status_text = format!("ℹ️ {e}"),
            }
        }
        if !self.agent_session.logs.is_empty() {
            ui.separator();
            ui.label(RichText::new("执行审计日志").small().strong());
            ScrollArea::vertical().id_salt("agent_logs").max_height(88.0).show(ui, |ui| {
                for line in self.agent_session.logs.iter().rev().take(20) {
                    ui.monospace(RichText::new(line).small());
                }
            });
        }
    }

    fn render_bi_charts(&mut self, ui: &mut egui::Ui) {
        ui.heading("BI 数据可视化（egui_plot 原生 GPU 图表）");
        let active_bars = self
            .tabs
            .get(self.active_tab_idx)
            .and_then(|t| t.result.as_ref())
            .and_then(|qr| {
                let num_col = qr.columns.iter().find(|col| {
                    qr.rows
                        .iter()
                        .take(20)
                        .any(|row| row.get(*col).is_some_and(|v| v.as_f64().is_some()))
                })?;
                let bars: Vec<Bar> = qr
                    .rows
                    .iter()
                    .take(100)
                    .enumerate()
                    .filter_map(|(i, row)| {
                        let y = row.get(num_col)?.as_f64()?;
                        Some(Bar::new(i as f64 + 1.0, y).name(format!("row {}", i + 1)))
                    })
                    .collect();
                if bars.is_empty() { None } else { Some((num_col.clone(), bars)) }
            });

        if let Some((col_name, bars)) = active_bars {
            ui.label(RichText::new(format!("数据源：当前查询结果数值列 `{col_name}`（前 {} 行）", bars.len())).small().color(BRAND_EMERALD));
            Plot::new("bi_query_plot").height(360.0).show(ui, |plot_ui| {
                plot_ui.bar_chart(BarChart::new(bars).width(0.6).color(BRAND_EMERALD));
            });
        } else {
            ui.label(RichText::new("当前无数值查询结果，展示内置 Rust GIS 核心基准耗时（ms）").small().weak());
            let bars = vec![
                Bar::new(1.0, 25.6).name("inspect (Rust)"),
                Bar::new(2.0, 50.8).name("preview (Rust)"),
                Bar::new(3.0, 135.0).name("convert (Rust)"),
                Bar::new(4.0, 26.6).name("reclassify (Rust)"),
            ];
            Plot::new("perf_plot").height(320.0).show(ui, |plot_ui| {
                plot_ui.bar_chart(BarChart::new(bars).width(0.6).color(BRAND_SKY));
            });
        }
    }

    fn render_tools(&mut self, ui: &mut egui::Ui) {
        ui.heading("高级数据管理工具（结构对比 / 备份 / 诊断）");
        ui.horizontal(|ui| {
            if ui.button("运行结构对比示例").clicked() {
                let src = vec![db_core::schema_diff::SchemaTableSnapshot {
                    schema: "public".into(),
                    name: "roads".into(),
                    columns: vec![
                        ColumnInfo { name: "id".into(), data_type: "INTEGER".into(), nullable: false, primary_key: true, default_value: None },
                        ColumnInfo { name: "geom".into(), data_type: "GEOMETRY".into(), nullable: true, primary_key: false, default_value: None },
                    ],
                }];
                let diffs = db_core::schema_diff::diff_tables(DatabaseEngine::Postgres, &src, &[]);
                self.diff_result_text = diffs.iter().map(|d| format!("-- {}\n{}", d.detail, d.ddl)).collect::<Vec<_>>().join("\n\n");
            }
            if ui.button("导出当前查询为 SQL 备份").clicked() {
                if let Some(qr) = self.tabs.get(self.active_tab_idx).and_then(|t| t.result.clone()) {
                    let engine = self.active_profile().map(|p| p.engine).unwrap_or(DatabaseEngine::Sqlite);
                    let table = self.selected_table.clone().unwrap_or_else(|| "export_table".into());
                    if let Some(out) = rfd::FileDialog::new().add_filter("SQL", &["sql"]).save_file() {
                        let tx = self.tx.clone();
                        self.rt.spawn_blocking(move || {
                            let res = db_core::backup::write_sql_inserts(&out, engine, &table, &qr)
                                .map(|n| format!("已导出 {n} 行 SQL 备份至 {}", out.display()))
                                .map_err(|e| e.to_string());
                            let _ = tx.send(BgEvent::ExportDone(res));
                        });
                    }
                } else {
                    self.status_text = "请先在 SQL 工作台执行一次查询".into();
                }
            }
        });
        if !self.diff_result_text.is_empty() {
            ui.add(egui::TextEdit::multiline(&mut self.diff_result_text).code_editor().desired_rows(8).desired_width(f32::INFINITY));
        }
        ui.separator();
        if let Some(tbl) = &self.selected_table {
            ui.label(RichText::new(format!("当前表结构：{tbl}（{} 列）", self.selected_columns.len())).strong());
            if !self.selected_columns.is_empty() {
                TableBuilder::new(ui)
                    .id_salt("table_structure_grid")
                    .striped(true)
                    .resizable(true)
                    .column(Column::initial(160.0))
                    .column(Column::initial(120.0))
                    .column(Column::initial(70.0))
                    .column(Column::initial(70.0))
                    .column(Column::remainder())
                    .header(22.0, |mut h| {
                        h.col(|ui| { ui.strong("列名"); });
                        h.col(|ui| { ui.strong("类型"); });
                        h.col(|ui| { ui.strong("可空"); });
                        h.col(|ui| { ui.strong("主键"); });
                        h.col(|ui| { ui.strong("默认值"); });
                    })
                    .body(|body| {
                        body.rows(20.0, self.selected_columns.len(), |mut row| {
                            let col = &self.selected_columns[row.index()];
                            row.col(|ui| { ui.monospace(&col.name); });
                            row.col(|ui| { ui.label(&col.data_type); });
                            row.col(|ui| { ui.label(if col.nullable { "YES" } else { "NO" }); });
                            row.col(|ui| { ui.label(if col.primary_key { "PK" } else { "-" }); });
                            row.col(|ui| { ui.label(col.default_value.as_deref().unwrap_or("-")); });
                        });
                    });
            }
            ui.separator();
        }
        ui.label(format!("引擎: {} v{}", self.engine_info.name, self.engine_info.version));
        ui.label(format!("并行线程: {}", self.engine_info.rayon_threads));
        ui.label(format!("平台: {}-{}", self.engine_info.platform, self.engine_info.arch));
        ui.label(format!("冷启动耗时: {} ms", self.startup_ms));
    }

    fn render_ai_assistant(&mut self, ui: &mut egui::Ui) {
        ui.heading("AI SQL / GIS 智能助手");
        ScrollArea::vertical().max_height(ui.available_height() - 70.0).show(ui, |ui| {
            for (role, text) in &self.ai_messages {
                ui.group(|ui| {
                    let color = if role == "user" { BRAND_SKY } else { BRAND_EMERALD };
                    ui.colored_label(color, if role == "user" { "我" } else { "AI 助手" });
                    ui.label(text);
                });
            }
        });
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.ai_input).desired_width(ui.available_width() - 90.0).hint_text("输入问题..."));
            if ui.add_enabled(!self.ai_busy, egui::Button::new("发送")).clicked() && !self.ai_input.trim().is_empty() {
                let prompt = self.ai_input.trim().to_string();
                self.ai_input.clear();
                self.ai_messages.push(("user".into(), prompt.clone()));
                self.ai_busy = true;
                let settings = self.ai_settings.clone();
                let docs: Vec<ai_core::SchemaDoc> = self
                    .tables
                    .iter()
                    .take(200)
                    .map(|t| ai_core::SchemaDoc {
                        schema: t.schema.clone(),
                        table: t.name.clone(),
                        columns: if self.selected_table.as_deref() == Some(t.name.as_str()) {
                            self.selected_columns.iter().map(|c| c.name.clone()).collect()
                        } else {
                            Vec::new()
                        },
                    })
                    .collect();
                let rag_hits = ai_core::retrieve_relevant_tables(&docs, &prompt, 5);
                let mut msgs = Vec::new();
                if !rag_hits.is_empty() {
                    let ctx = rag_hits
                        .iter()
                        .map(|d| format!("{}.{}({})", d.schema, d.table, d.columns.join(", ")))
                        .collect::<Vec<_>>()
                        .join("; ");
                    msgs.push(ai_core::ChatMessage {
                        role: "system".into(),
                        content: format!("Relevant database schema context: {ctx}"),
                    });
                }
                msgs.push(ai_core::ChatMessage { role: "user".into(), content: prompt });
                let tx = self.tx.clone();
                self.rt.spawn(async move {
                    let res = ai_core::chat_completion(&settings, &msgs)
                        .await
                        .map_err(|e| e.to_string());
                    let _ = tx.send(BgEvent::AiReply(res));
                });
            }
        });
    }

    fn render_settings(&mut self, ui: &mut egui::Ui) {
        ui.heading("系统设置与 AI 模型配置");
        ui.group(|ui| {
            egui::Grid::new("ai_cfg").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                ui.label("Base URL");
                ui.text_edit_singleline(&mut self.ai_settings.base_url);
                ui.end_row();
                ui.label("Model");
                ui.text_edit_singleline(&mut self.ai_settings.model);
                ui.end_row();
                ui.label("API Key");
                ui.add(egui::TextEdit::singleline(&mut self.ai_settings.api_key).password(true));
                ui.end_row();
            });
            if ui.button("保存 AI 设置").clicked() {
                let _ = self.store.save_ai_settings(&self.ai_settings);
                self.status_text = "AI 配置已保存".into();
            }
        });
        ui.add_space(12.0);
        ui.group(|ui| {
            ui.label(RichText::new("底图配置").strong());
            for bm in &self.basemaps {
                ui.label(format!("• {} [{}] (maxZoom {})", bm.name, bm.crs, bm.max_zoom));
            }
        });
        ui.add_space(12.0);
        ui.label(format!("配置目录：{}", self.store.root().display()));
        let _ = PathBuf::new();
    }
}

impl eframe::App for DbStudioNextApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_events(ctx);

        let dark = self.dark_mode;
        let header_bg = if dark { Color32::from_rgb(0x1E, 0x24, 0x22) } else { Color32::from_rgb(0xF4, 0xF6, 0xF2) };
        let surface_bg = if dark { Color32::from_rgb(0x22, 0x28, 0x26) } else { Color32::WHITE };
        let border_col = if dark { Color32::from_rgb(0x35, 0x3D, 0x39) } else { Color32::from_rgb(0xE2, 0xE7, 0xE1) };
        let muted = if dark { Color32::from_rgb(0x9A, 0xAA, 0xBC) } else { Color32::from_rgb(0x66, 0x73, 0x6A) };

        egui::TopBottomPanel::top("menu_bar")
            .frame(egui::Frame::new().fill(header_bg).inner_margin(egui::Margin::symmetric(8, 2)))
            .show(ctx, |ui| {
                self.render_menu_bar(ui, ctx);
            });

        egui::TopBottomPanel::top("top_bar")
            .frame(
                egui::Frame::new()
                    .fill(surface_bg)
                    .stroke(egui::Stroke::new(1.0_f32, border_col))
                    .inner_margin(egui::Margin::symmetric(12, 6)),
            )
            .show(ctx, |ui| {
                self.render_top_bar(ui, ctx);
            });

        egui::TopBottomPanel::bottom("status_bar")
            .frame(
                egui::Frame::new()
                    .fill(header_bg)
                    .stroke(egui::Stroke::new(1.0_f32, border_col))
                    .inner_margin(egui::Margin::symmetric(10, 3)),
            )
            .show(ctx, |ui| {
                let db = self.active_profile().and_then(|p| p.database.clone()).unwrap_or_else(|| "main".into());
                let schema = self.active_profile().map(Self::default_schema).unwrap_or_else(|| "public".into());
                let rows = self.tabs.get(self.active_tab_idx).and_then(|t| t.result.as_ref()).map(|r| r.row_count).unwrap_or(0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&self.status_text).small().color(muted));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(RichText::new(format!("{db} · {schema} · {rows} 行")).small().color(muted));
                    });
                });
            });

        egui::SidePanel::left("object_browser")
            .default_width(260.0)
            .resizable(true)
            .frame(
                egui::Frame::new()
                    .fill(header_bg)
                    .stroke(egui::Stroke::new(1.0_f32, border_col))
                    .inner_margin(egui::Margin::symmetric(8, 8)),
            )
            .show(ctx, |ui| {
                self.render_sidebar(ui);
            });

        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(surface_bg).inner_margin(egui::Margin::symmetric(12, 10)))
            .show(ctx, |ui| match self.page {
                NavPage::Connections => self.render_connections(ui),
                NavPage::SqlWorkbench => self.render_sql_workbench(ui),
                NavPage::GisExchange => self.render_gis_exchange(ui),
                NavPage::GisAgent => self.render_gis_agent(ui),
                NavPage::BiCharts => self.render_bi_charts(ui),
                NavPage::Tools => self.render_tools(ui),
                NavPage::AiAssistant => self.render_ai_assistant(ui),
                NavPage::Settings => self.render_settings(ui),
            });
    }
}

fn load_logo_rgba(size: u32) -> Option<(Vec<u8>, u32, u32)> {
    let bytes = include_bytes!("../../../apps/desktop/resources/dbstudio.png");
    let img = image::load_from_memory(bytes)
        .ok()?
        .resize_exact(size, size, image::imageops::FilterType::Lanczos3)
        .into_rgba8();
    let (width, height) = img.dimensions();
    Some((img.into_raw(), width, height))
}

fn load_window_icon() -> Option<egui::IconData> {
    let (rgba, width, height) = load_logo_rgba(64)?;
    Some(egui::IconData { rgba, width, height })
}

fn main() -> eframe::Result<()> {
    let started_at = Instant::now();
    // On Windows, default wgpu backend probing can hang or fail on DX12 surfaces.
    // Prefer GL (lightweight, ~182 MiB, instant window creation) unless the user
    // explicitly sets WGPU_BACKEND (e.g. WGPU_BACKEND=vulkan).
    #[cfg(target_os = "windows")]
    if std::env::var_os("WGPU_BACKEND").is_none() {
        std::env::set_var("WGPU_BACKEND", "gl");
    }

    let mut viewport = egui::ViewportBuilder::default()
        .with_title("DB Studio Next (Pure Rust + wgpu)")
        .with_inner_size([1440.0, 900.0])
        .with_min_inner_size([1024.0, 680.0])
        .with_active(true);
    if let Some(icon) = load_window_icon() {
        viewport = viewport.with_icon(icon);
    }
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    eframe::run_native(
        "DB Studio Next",
        options,
        Box::new(move |cc| Ok(Box::new(DbStudioNextApp::new(cc, started_at)))),
    )
}
