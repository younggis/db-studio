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
    connections: Vec<ConnectionProfile>,
    active_conn_id: Option<String>,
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
        let connections = store.load_connections().unwrap_or_default();
        let active_conn_id = connections.first().map(|c| c.id.clone());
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
            connections,
            active_conn_id,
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

    fn render_top_bar(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("DB STUDIO NEXT").strong().size(15.0).color(BRAND_SKY));
            ui.label(RichText::new("PURE RUST · WGPU").small().color(BRAND_EMERALD));
            ui.separator();

            for (label, target) in [
                ("连接", NavPage::Connections),
                ("SQL 工作台", NavPage::SqlWorkbench),
                ("GIS 地图/转换", NavPage::GisExchange),
                ("GIS AI (54)", NavPage::GisAgent),
                ("BI 图表", NavPage::BiCharts),
                ("工具集", NavPage::Tools),
                ("AI 助手", NavPage::AiAssistant),
                ("设置", NavPage::Settings),
            ] {
                let selected = self.page == target;
                if ui.selectable_label(selected, label).clicked() {
                    self.page = target;
                }
            }

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button(if self.dark_mode { "浅色" } else { "深色" }).clicked() {
                    self.dark_mode = !self.dark_mode;
                    apply_theme(ctx, self.dark_mode);
                }
                if let Some(p) = self.active_profile() {
                    ui.label(RichText::new(format!("● {}", p.name)).small().color(BRAND_EMERALD));
                }
            });
        });
    }

    fn render_sidebar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("对象浏览器").strong());
            if ui.small_button("刷新").clicked() {
                self.refresh_tables();
            }
        });
        ui.add(egui::TextEdit::singleline(&mut self.table_filter).hint_text("过滤表/视图 (支持 10,000+ 表)..."));
        ui.separator();

        let term = self.table_filter.trim().to_ascii_lowercase();
        let filtered: Vec<usize> = self
            .tables
            .iter()
            .enumerate()
            .filter(|(_, t)| term.is_empty() || t.name.to_ascii_lowercase().contains(&term))
            .map(|(i, _)| i)
            .collect();

        ui.label(RichText::new(format!("共 {} / {} 项", filtered.len(), self.tables.len())).small().weak());

        // Virtualized scrolling list handles 10,000+ tables at 60fps.
        let mut clicked_table: Option<String> = None;
        let mut preview_table: Option<String> = None;
        let mut inspect_table: Option<String> = None;
        let mut copy_name: Option<String> = None;
        ScrollArea::vertical().auto_shrink([false, false]).show_rows(ui, 22.0, filtered.len(), |ui, range| {
            for pos in range {
                let tbl = &self.tables[filtered[pos]];
                let selected = self.selected_table.as_deref() == Some(tbl.name.as_str());
                let icon = if tbl.table_type == "view" { "◇" } else { "▤" };
                let resp = ui.selectable_label(selected, format!("{icon} {}", tbl.name));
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
        // Tab bar
        ui.horizontal(|ui| {
            let mut close_idx: Option<usize> = None;
            for (i, tab) in self.tabs.iter().enumerate() {
                let active = i == self.active_tab_idx;
                if ui.selectable_label(active, &tab.title).clicked() {
                    self.active_tab_idx = i;
                }
                if self.tabs.len() > 1 && ui.small_button("×").clicked() {
                    close_idx = Some(i);
                }
            }
            if ui.small_button("+ 新建标签").clicked() {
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

        // Action toolbar
        let mut run_clicked = false;
        let mut export_clicked = false;
        ui.horizontal(|ui| {
            let running = self.tabs.get(self.active_tab_idx).is_some_and(|t| t.running);
            if ui.add_enabled(!running, egui::Button::new(RichText::new("▶ 执行 (Ctrl+Enter)").color(BRAND_EMERALD))).clicked() {
                run_clicked = true;
            }
            if ui.button("流式导出 CSV").clicked() {
                export_clicked = true;
            }
            ui.label("预览上限:");
            ui.add(egui::DragValue::new(&mut self.query_limit).range(10..=50_000));
            if let Some(tab) = self.tabs.get(self.active_tab_idx) {
                let (risk_label, risk_color) = match ai_core::classify_sql_risk(&tab.sql) {
                    ai_core::SqlRisk::ReadOnly => ("只读", BRAND_EMERALD),
                    ai_core::SqlRisk::Write => ("写入", BRAND_WARN),
                    ai_core::SqlRisk::Destructive => ("高危", BRAND_DANGER),
                };
                ui.separator();
                ui.colored_label(risk_color, format!("[{risk_label}]"));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.toggle_value(&mut self.show_history, format!("查询历史 ({})", self.history.entries.len()));
            });
        });
        if ui.input(|i| i.modifiers.ctrl && i.key_pressed(egui::Key::Enter)) {
            run_clicked = true;
        }
        if run_clicked {
            self.run_active_query();
        }

        // Optional collapsible Query History drawer
        if self.show_history {
            let mut apply_sql: Option<String> = None;
            ui.group(|ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("查询历史").strong());
                    ui.add(egui::TextEdit::singleline(&mut self.history_filter).hint_text("筛选 SQL / 连接名...").desired_width(240.0));
                });
                let hterm = self.history_filter.trim().to_ascii_lowercase();
                ScrollArea::vertical().id_salt("sql_history_drawer").max_height(130.0).show(ui, |ui| {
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

        // SQL editor with pure-Rust syntax highlighting
        let dark = self.dark_mode;
        if let Some(tab) = self.tabs.get_mut(self.active_tab_idx) {
            let mut layouter = |ui: &egui::Ui, string: &str, wrap_width: f32| {
                let mut job = sql_highlight::highlight_sql_job(string, egui::FontId::monospace(12.5), dark);
                job.wrap.max_width = wrap_width;
                ui.fonts(|f| f.layout_job(job))
            };
            ui.add(
                egui::TextEdit::multiline(&mut tab.sql)
                    .code_editor()
                    .desired_rows(9)
                    .desired_width(f32::INFINITY)
                    .hint_text("输入 SQL 查询...")
                    .layouter(&mut layouter),
            );
            ui.separator();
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
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("{} 行 · {} 列 · {} ms", qr.row_count, qr.columns.len(), qr.duration_ms)).small());
                    if qr.preview.as_ref().is_some_and(|p| p.has_more) {
                        ui.colored_label(BRAND_WARN, "已触发预览截断");
                    }
                });
                // GPU-virtualized table (60fps even on huge result sets)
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
            }
        }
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

        egui::TopBottomPanel::top("top_bar").show(ctx, |ui| {
            self.render_top_bar(ui, ctx);
        });

        egui::TopBottomPanel::bottom("status_bar").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(&self.status_text).small());
            });
        });

        egui::SidePanel::left("object_browser").default_width(260.0).resizable(true).show(ctx, |ui| {
            self.render_sidebar(ui);
        });

        egui::CentralPanel::default().show(ctx, |ui| match self.page {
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

fn load_window_icon() -> Option<egui::IconData> {
    let bytes = include_bytes!("../../../apps/desktop/resources/dbstudio.png");
    let img = image::load_from_memory(bytes)
        .ok()?
        .resize_exact(64, 64, image::imageops::FilterType::Lanczos3)
        .into_rgba8();
    let (width, height) = img.dimensions();
    Some(egui::IconData {
        rgba: img.into_raw(),
        width,
        height,
    })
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
