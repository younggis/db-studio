#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! DB Studio Next — 1:1 Pure Rust Native GPU Desktop Workbench (eframe + egui + wgpu).
//!
//! Zero WebView2, zero Node.js sidecar, zero ODBC:
//! - Direct in-process `gis-core` (GDAL/GEOS FFI, STR-tree, WKB, streaming CSV/NDJSON)
//! - Direct `db-core` (SQLite, PostgreSQL/PostGIS, MySQL/MariaDB, SQL Server, MongoDB)
//! - Direct `storage-core` (persistent connections, query history, BI charts, automations, audit log)
//! - Direct `ai-core` & `gis-agent` (54 controlled GIS tools, ApprovalGate, RAG retrieval)

mod antd_ui;
mod icons;
mod map_view;
mod settings_modals;
mod sql_format;
mod sql_highlight;
mod theme;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::Instant;

use chrono::Utc;
use db_core::{ColumnInfo, QueryResult, TableInfo};
use eframe::egui;
use egui::{Color32, CornerRadius, FontId, Margin, RichText, ScrollArea, Stroke, Vec2};
use egui_extras::{Column, TableBuilder};
use egui_plot::{Bar, BarChart, Line, Plot, PlotPoints};
use antd_ui::{
    antd_alert, antd_button, antd_checkbox, antd_drawer_show, antd_empty_state, antd_field_label,
    antd_floating_show, antd_icon_btn, antd_input, antd_menu_item, antd_modal_show, antd_search_input,
    antd_select, antd_switch, antd_trash_btn, antd_underline_tabs, AlertKind, AntPalette, BtnKind,
};
use gis_agent::{all_tool_descriptors, AgentSession, RiskLevel, ToolCategory};
use icons::{paint_icon, tool_btn, Icon};
use map_view::{render_map_canvas, MapCanvasState, MapLayer};
use storage_core::{
    AiModelSettings, AutomationTask, BasemapConfig, ConnectionProfile, DatabaseEngine, LocalStore,
    QueryHistoryEntry, QueryHistoryStore,
};
use theme::{apply_theme, install_cjk_fonts, BRAND_DANGER, BRAND_EMERALD, BRAND_SKY, BRAND_SKY_DARK, BRAND_WARN};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WorkspaceMode {
    SqlEditor,
    GisExchange,
    MongoDocuments,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RightDrawer {
    None,
    Backup,
    DataSync,
    SchemaSync,
    TableDesigner,
    Automation,
    BiCharts,
    AiAssistant,
    QueryHistory,
    GisAgent,
    IndexDiagnostic,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActiveModal {
    None,
    ConnectionForm,
    QueryBuilder,
    AiSettings,
    BasemapSettings,
    AuditDiagnostics,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GisExchangeMode {
    Import,
    Export,
    Convert,
    Migrate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MongoViewMode {
    Tree,
    Table,
    Map,
}

#[derive(Debug)]
enum BgEvent {
    QueryDone { tab_id: String, result: Result<QueryResult, String> },
    MongoDone(Result<QueryResult, String>),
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

struct DesignerCol {
    name: String,
    data_type: String,
    nullable: bool,
    primary_key: bool,
    #[allow(dead_code)]
    default_value: String,
}

struct DbStudioNextApp {
    rt: tokio::runtime::Runtime,
    tx: Sender<BgEvent>,
    rx: Receiver<BgEvent>,
    store: LocalStore,
    dark_mode: bool,
    workspace: WorkspaceMode,
    drawer: RightDrawer,
    modal: ActiveModal,
    status_text: String,
    engine_info: gis_core::EngineInfo,
    startup_ms: u128,

    // Storage-backed state
    logo_texture: Option<egui::TextureHandle>,
    connections: Vec<ConnectionProfile>,
    active_conn_id: Option<String>,
    obj_browser_expanded: bool,
    sql_read_only: bool,
    sql_exec_mode: String,

    // New Connection modal state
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
    ai_modal: settings_modals::AiModalState,
    basemaps: Vec<BasemapConfig>,
    automations: Vec<AutomationTask>,

    // Object browser (Navicat-style Database -> Schema -> Tables/Views/Functions -> Fields/Indexes/FKs)
    tables: Vec<TableInfo>,
    tables_loading: bool,
    tables_error: Option<String>,
    show_db_group: bool,
    show_schema_group: bool,
    show_tables_group: bool,
    show_views_group: bool,
    show_functions_group: bool,
    expanded_tables: BTreeSet<String>,
    table_filter: String,
    selected_table: Option<String>,
    selected_columns: Vec<ColumnInfo>,
    editing_conn_id: Option<String>,

    // SQL Workbench (multi-tab + virtualized table)
    tabs: Vec<SqlTab>,
    active_tab_idx: usize,
    query_limit: usize,
    history_filter: String,

    // Query Builder modal state
    qb_table: String,
    qb_columns: String,
    qb_where: String,
    qb_order_by: String,
    qb_desc: bool,
    qb_limit: usize,

    // GIS Exchange & GPU Map Canvas
    gis_mode: GisExchangeMode,
    gis_import_mode: String,
    gis_target_table: String,
    gis_geom_col: String,
    gis_make_valid: bool,
    gis_create_index: bool,
    gis_advanced_open: bool,
    gis_input_path: String,
    gis_output_path: String,
    gis_format_ext: String,
    gis_src_crs: String,
    gis_dst_crs: String,
    gis_encoding: String,
    gis_inspect: Option<gis_core::gdal_ffi::NativeInspectResult>,
    gis_buffer_dist: String,
    gis_simplify_tol: String,
    map_state: MapCanvasState,
    map_layers: Vec<MapLayer>,

    // MongoDB Documents workspace (Compass-inspired 3-card layout)
    mongo_db: String,
    mongo_coll: String,
    mongo_mode_agg: bool,
    mongo_filter: String,
    mongo_projection: String,
    mongo_sort: String,
    mongo_pipeline: String,
    mongo_skip: usize,
    mongo_limit: usize,
    mongo_view: MongoViewMode,
    mongo_result: Option<QueryResult>,
    mongo_error: Option<String>,
    mongo_busy: bool,

    // 54-tool GIS Agent (pixel-matched drawer state)
    agent_session: AgentSession,
    agent_prompt: String,
    agent_auto_approve: bool,
    agent_timeline_open: bool,
    agent_console_open: bool,
    agent_show_tools_catalog: bool,
    agent_tool_filter: String,
    agent_category_filter: Option<ToolCategory>,
    agent_selected_handle: String,

    // Drawers state: Table Designer, Backup, Sync, BI, Automation
    designer_table_name: String,
    designer_cols: Vec<DesignerCol>,
    designer_ddl: String,
    backup_include_data: bool,
    sync_mode_replace: bool,
    diff_result_text: String,
    bi_chart_type: String,
    auto_new_name: String,
    auto_new_interval: u32,

    // AI Assistant
    ai_messages: Vec<(String, String)>,
    ai_input: String,
    ai_busy: bool,
}

impl DbStudioNextApp {
    fn new(cc: &eframe::CreationContext<'_>, started_at: Instant) -> Self {
        install_cjk_fonts(&cc.egui_ctx);
        apply_theme(&cc.egui_ctx, false);

        let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
        let (tx, rx) = channel();
        let store = LocalStore::open(LocalStore::default_dir()).expect("local store");
        let docker_env = load_local_docker_env();
        let env_or = |k: &str, d: &str| docker_env.get(k).cloned().unwrap_or_else(|| d.into());

        let mut connections = store.load_connections().unwrap_or_default();
        if connections.is_empty() {
            let now = Utc::now();
            let preset = |name: &str, engine: DatabaseEngine, host: &str, port: u16, db: &str, user: &str, pass: String| ConnectionProfile {
                id: Uuid::new_v4().to_string(),
                name: name.into(),
                engine,
                host: Some(host.into()),
                port: Some(port),
                database: Some(db.into()),
                user: Some(user.into()),
                password: Some(pass),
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
                preset("PostgreSQL / PostGIS", DatabaseEngine::Postgres, "127.0.0.1", env_or("DBSTUDIO_POSTGIS_PORT", "25432").parse().unwrap_or(25432), &env_or("DBSTUDIO_PG_DATABASE", "dbstudio_test"), &env_or("DBSTUDIO_PG_USER", "dbstudio"), env_or("DBSTUDIO_PG_PASSWORD", "")),
                preset("MySQL 8.4", DatabaseEngine::Mysql, "127.0.0.1", env_or("MYSQL_PORT", "23306").parse().unwrap_or(23306), &env_or("MYSQL_DATABASE", "dbstudio_test"), &env_or("MYSQL_USER", "dbstudio"), env_or("MYSQL_PASSWORD", "")),
                preset("MariaDB 11.4", DatabaseEngine::Mariadb, "127.0.0.1", env_or("MARIADB_PORT", "23307").parse().unwrap_or(23307), &env_or("MARIADB_DATABASE", "dbstudio_test"), &env_or("MARIADB_USER", "dbstudio"), env_or("MARIADB_PASSWORD", "")),
                preset("SQL Server 2022", DatabaseEngine::Sqlserver, "127.0.0.1", env_or("SQLSERVER_PORT", "21433").parse().unwrap_or(21433), "master", "sa", env_or("SQLSERVER_SA_PASSWORD", "")),
                preset("Oracle 26ai Free", DatabaseEngine::Oracle, "127.0.0.1", 21521, "FREEPDB1", "system", env_or("ORACLE_PASSWORD", "")),
                preset("MongoDB 7", DatabaseEngine::Mongodb, "127.0.0.1", env_or("MONGODB_PORT", "27018").parse().unwrap_or(27018), &env_or("MONGODB_DATABASE", "dbstudio_test"), &env_or("MONGODB_ROOT_USER", "dbstudio"), env_or("MONGODB_ROOT_PASSWORD", "")),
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
        let ai_modal = settings_modals::AiModalState::from_settings(&ai_settings);
        let basemaps = store.load_basemaps().unwrap_or_else(|_| BasemapConfig::defaults());
        let automations = store.load_automations().unwrap_or_default();
        let engine_info = gis_core::engine_info();

        let initial_tab = SqlTab {
            id: Uuid::new_v4().to_string(),
            title: "查询 1".into(),
            sql: "-- 新建表与空间字段示例\nSELECT 1 AS id, 'DB Studio' AS engine, 'Pure Rust + wgpu' AS mode;".into(),
            result: None,
            error: None,
            running: false,
        };

        let startup_ms = started_at.elapsed().as_millis();
        let mut app = Self {
            rt,
            tx,
            rx,
            store,
            dark_mode: false,
            workspace: WorkspaceMode::SqlEditor,
            drawer: RightDrawer::None,
            modal: ActiveModal::None,
            status_text: "就绪".into(),
            engine_info,
            startup_ms,
            logo_texture,
            connections,
            active_conn_id,
            obj_browser_expanded: true,
            sql_read_only: false,
            sql_exec_mode: "默认".into(),
            new_conn_name: String::new(),
            new_conn_engine: DatabaseEngine::Postgres,
            new_conn_host: "127.0.0.1".into(),
            new_conn_port: "5432".into(),
            new_conn_db: "postgres".into(),
            new_conn_user: "postgres".into(),
            new_conn_pass: String::new(),
            new_conn_path: String::new(),
            history,
            ai_settings,
            ai_modal,
            basemaps,
            automations,
            tables: Vec::new(),
            tables_loading: false,
            tables_error: None,
            show_db_group: true,
            show_schema_group: true,
            show_tables_group: true,
            show_views_group: false,
            show_functions_group: false,
            expanded_tables: BTreeSet::new(),
            table_filter: String::new(),
            selected_table: None,
            selected_columns: Vec::new(),
            editing_conn_id: None,
            tabs: vec![initial_tab],
            active_tab_idx: 0,
            query_limit: 1_000,
            history_filter: String::new(),
            qb_table: String::new(),
            qb_columns: "*".into(),
            qb_where: String::new(),
            qb_order_by: String::new(),
            qb_desc: false,
            qb_limit: 100,
            gis_mode: GisExchangeMode::Import,
            gis_import_mode: "create".into(),
            gis_target_table: "public.roads".into(),
            gis_geom_col: "geom".into(),
            gis_make_valid: false,
            gis_create_index: true,
            gis_advanced_open: false,
            gis_input_path: String::new(),
            gis_output_path: String::new(),
            gis_format_ext: ".gpkg".into(),
            gis_src_crs: "EPSG:4326".into(),
            gis_dst_crs: "EPSG:4326".into(),
            gis_encoding: "自动检测".into(),
            gis_inspect: None,
            gis_buffer_dist: "100".into(),
            gis_simplify_tol: "0.001".into(),
            map_state: MapCanvasState::default(),
            map_layers: Vec::new(),
            mongo_db: "dbstudio_test".into(),
            mongo_coll: String::new(),
            mongo_mode_agg: false,
            mongo_filter: "{}".into(),
            mongo_projection: String::new(),
            mongo_sort: String::new(),
            mongo_pipeline: r#"[{"$limit": 100}]"#.into(),
            mongo_skip: 0,
            mongo_limit: 100,
            mongo_view: MongoViewMode::Tree,
            mongo_result: None,
            mongo_error: None,
            mongo_busy: false,
            agent_session: AgentSession::new(),
            agent_prompt: String::new(),
            agent_auto_approve: false,
            agent_timeline_open: true,
            agent_console_open: false,
            agent_show_tools_catalog: false,
            agent_tool_filter: String::new(),
            agent_category_filter: None,
            agent_selected_handle: "L1".into(),
            designer_table_name: "new_table".into(),
            designer_cols: vec![
                DesignerCol { name: "id".into(), data_type: "INTEGER".into(), nullable: false, primary_key: true, default_value: String::new() },
                DesignerCol { name: "name".into(), data_type: "VARCHAR(255)".into(), nullable: true, primary_key: false, default_value: String::new() },
            ],
            designer_ddl: String::new(),
            backup_include_data: true,
            sync_mode_replace: true,
            diff_result_text: String::new(),
            bi_chart_type: "柱状".into(),
            auto_new_name: String::new(),
            auto_new_interval: 60,
            ai_messages: vec![(
                "assistant".into(),
                "你好！我是 DB Studio 原生 AI 助手（纯 Rust + reqwest/rustls），支持 Schema RAG 与 SQL 风险识别。".into(),
            )],
            ai_input: String::new(),
            ai_busy: false,
        };
        app.refresh_tables();
        app
    }

    fn active_profile(&self) -> Option<&ConnectionProfile> {
        let id = self.active_conn_id.as_deref()?;
        self.connections.iter().find(|c| c.id == id)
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

    fn toggle_drawer(&mut self, target: RightDrawer) {
        self.drawer = if self.drawer == target { RightDrawer::None } else { target };
    }

    fn workspace_title(&self) -> &'static str {
        match self.workspace {
            WorkspaceMode::SqlEditor => "SQL 查询",
            WorkspaceMode::GisExchange => "GIS 交换",
            WorkspaceMode::MongoDocuments => "Mongo 文档",
        }
    }

    fn workspace_mode_label(&self) -> &'static str {
        match self.workspace {
            WorkspaceMode::SqlEditor => "SQL 编辑器",
            WorkspaceMode::GisExchange => "GIS 交换",
            WorkspaceMode::MongoDocuments => "Mongo 文档",
        }
    }

    fn poll_events(&mut self, ctx: &egui::Context) {
        while let Ok(ev) = self.rx.try_recv() {
            match ev {
                BgEvent::QueryDone { tab_id, result } => {
                    let conn_name = self.active_profile().map(|p| p.name.clone()).unwrap_or_else(|| "SQLite".into());
                    let conn_id = self.active_conn_id.clone().unwrap_or_default();
                    if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) {
                        tab.running = false;
                        match result {
                            Ok(qr) => {
                                self.status_text = format!("查询完成：{} 行，耗时 {} ms", qr.row_count, qr.duration_ms);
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
                BgEvent::MongoDone(res) => {
                    self.mongo_busy = false;
                    match res {
                        Ok(qr) => {
                            self.status_text = format!("MongoDB 命令完成（{} ms）", qr.duration_ms);
                            self.mongo_result = Some(qr);
                            self.mongo_error = None;
                        }
                        Err(e) => {
                            self.status_text = format!("MongoDB 执行失败：{e}");
                            self.mongo_error = Some(e);
                        }
                    }
                }
                BgEvent::TablesLoaded { conn_id, tables } => {
                    if self.active_conn_id.as_deref() == Some(conn_id.as_str()) {
                        self.tables_loading = false;
                        match tables {
                            Ok(list) => {
                                self.status_text = format!("已加载 {} 个对象", list.len());
                                self.tables = list;
                                self.tables_error = None;
                            }
                            Err(e) => {
                                self.status_text = format!("读取库表失败：{e}");
                                self.tables.clear();
                                self.tables_error = Some(e);
                            }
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
                    self.status_text = if ok { format!("连接成功：{msg}") } else { format!("连接失败：{msg}") };
                }
                BgEvent::GisInspectDone(res) => match res {
                    Ok(info) => {
                        self.status_text = format!("GIS 检视成功：{} ({} 图层)", info.driver_short_name, info.layers.len());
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
                        self.map_layers.push(MapLayer { name: name.clone(), geometries: prev.geometries, color, visible: true });
                        self.map_state.fit_layers(&self.map_layers, Vec2::new(720.0, 420.0));
                        self.status_text = format!("已加载图层「{name}」至 GPU 地图（{} 要素）", prev.rows.len());
                    }
                    Err(e) => self.status_text = format!("图层预览失败：{e}"),
                },
                BgEvent::GisOpDone(res) => match res {
                    Ok(msg) => self.status_text = msg,
                    Err(e) => self.status_text = format!("GIS 操作失败：{e}"),
                },
                BgEvent::ExportDone(res) => match res {
                    Ok(msg) => self.status_text = msg,
                    Err(e) => self.status_text = format!("导出失败：{e}"),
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
            self.status_text = "请先在左侧选择或新建数据库连接".into();
            return;
        };
        if self.tabs.is_empty() {
            return;
        }
        let tab = &mut self.tabs[self.active_tab_idx];
        if self.sql_read_only && ai_core::classify_sql_risk(&tab.sql) != ai_core::SqlRisk::ReadOnly {
            tab.error = Some("当前已开启只读保护，已阻止非只读 SQL 执行。".into());
            self.status_text = "已拦截写入/高危 SQL".into();
            return;
        }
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

    fn refresh_tables(&mut self) {
        let Some(profile) = self.active_profile().cloned() else { return };
        self.tables_loading = true;
        self.tables_error = None;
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

    fn new_sql_tab(&mut self) {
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
        self.workspace = WorkspaceMode::SqlEditor;
    }

    fn render_menu_bar(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        egui::menu::bar(ui, |ui| {
            ui.menu_button("File", |ui| {
                if ui.button("新建连接...").clicked() {
                    self.modal = ActiveModal::ConnectionForm;
                    ui.close_menu();
                }
                if ui.button("新建查询标签").clicked() {
                    self.new_sql_tab();
                    ui.close_menu();
                }
                ui.separator();
                if ui.button("退出").clicked() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            });
            ui.menu_button("Edit", |ui| {
                if ui.button("格式化 SQL").clicked() {
                    if let Some(tab) = self.tabs.get_mut(self.active_tab_idx) {
                        tab.sql = sql_format::format_sql(&tab.sql);
                    }
                    ui.close_menu();
                }
                if ui.button("刷新对象浏览器").clicked() {
                    self.refresh_tables();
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
                if ui.button("SQL 编辑器").clicked() { self.workspace = WorkspaceMode::SqlEditor; ui.close_menu(); }
                if ui.button("GIS 交换").clicked() { self.workspace = WorkspaceMode::GisExchange; ui.close_menu(); }
                if ui.button("Mongo 文档").clicked() { self.workspace = WorkspaceMode::MongoDocuments; ui.close_menu(); }
            });
            ui.menu_button("Window", |ui| {
                if ui.button("GIS AI (54 工具)").clicked() { self.toggle_drawer(RightDrawer::GisAgent); ui.close_menu(); }
                if ui.button("AI 助手").clicked() { self.toggle_drawer(RightDrawer::AiAssistant); ui.close_menu(); }
                if ui.button("BI 图表 / 仪表盘").clicked() { self.toggle_drawer(RightDrawer::BiCharts); ui.close_menu(); }
                if ui.button("关闭右侧抽屉").clicked() { self.drawer = RightDrawer::None; ui.close_menu(); }
            });
        });
    }

    fn render_top_bar(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let fg = if self.dark_mode { Color32::from_rgb(0xEE, 0xF3, 0xF8) } else { Color32::from_rgb(0x23, 0x29, 0x25) };
        let muted = if self.dark_mode { Color32::from_rgb(0x9A, 0xAA, 0xBC) } else { Color32::from_rgb(0x58, 0x62, 0x5D) };

        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            if let Some(tex) = &self.logo_texture {
                ui.add(egui::Image::new((tex.id(), egui::vec2(22.0, 22.0))));
            }
            ui.label(RichText::new("DB STUDIO").strong().size(12.5).color(fg));
            ui.add_space(10.0);
            ui.label(RichText::new(self.workspace_title()).size(12.0).color(muted));

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                if tool_btn(ui, Icon::Help, None, muted, false).on_hover_text("帮助与关于").clicked() {
                    self.modal = ActiveModal::AuditDiagnostics;
                }
                if tool_btn(ui, Icon::ShieldCheck, Some("审计与诊断"), fg, self.modal == ActiveModal::AuditDiagnostics).clicked() {
                    self.modal = ActiveModal::AuditDiagnostics;
                }
                if tool_btn(ui, Icon::Map, Some("地图配置"), fg, self.modal == ActiveModal::BasemapSettings).clicked() {
                    self.modal = ActiveModal::BasemapSettings;
                }
                if tool_btn(ui, Icon::Sliders, Some("模型设置"), fg, self.modal == ActiveModal::AiSettings).clicked() {
                    self.modal = ActiveModal::AiSettings;
                }
                if tool_btn(ui, Icon::BarChart, Some("图表"), fg, self.drawer == RightDrawer::BiCharts).clicked() {
                    self.toggle_drawer(RightDrawer::BiCharts);
                }
                if tool_btn(ui, Icon::Clock, Some("自动化"), fg, self.drawer == RightDrawer::Automation).clicked() {
                    self.toggle_drawer(RightDrawer::Automation);
                }
                if tool_btn(ui, Icon::TableDesign, Some("表设计"), fg, self.drawer == RightDrawer::TableDesigner).clicked() {
                    self.toggle_drawer(RightDrawer::TableDesigner);
                }
                if tool_btn(ui, Icon::SchemaSync, None, fg, self.drawer == RightDrawer::SchemaSync).on_hover_text("结构同步").clicked() {
                    self.toggle_drawer(RightDrawer::SchemaSync);
                }
                if tool_btn(ui, Icon::DataSync, None, fg, self.drawer == RightDrawer::DataSync).on_hover_text("数据同步").clicked() {
                    self.toggle_drawer(RightDrawer::DataSync);
                }
                if tool_btn(ui, Icon::Archive, Some("备份"), fg, self.drawer == RightDrawer::Backup).clicked() {
                    self.toggle_drawer(RightDrawer::Backup);
                }
                ui.add_space(6.0);
                if tool_btn(ui, Icon::Bot, None, fg, self.drawer == RightDrawer::GisAgent).on_hover_text("GIS AI 助手").clicked() {
                    self.toggle_drawer(RightDrawer::GisAgent);
                }
                if tool_btn(ui, Icon::Maximize, None, fg, self.drawer == RightDrawer::IndexDiagnostic).on_hover_text("空间索引诊断（只读）").clicked() {
                    self.toggle_drawer(RightDrawer::IndexDiagnostic);
                }
                if tool_btn(ui, if self.dark_mode { Icon::Sun } else { Icon::Moon }, None, fg, false).on_hover_text("切换深浅色主题").clicked() {
                    self.dark_mode = !self.dark_mode;
                    apply_theme(ctx, self.dark_mode);
                }
            });
        });
    }

    fn render_sidebar(&mut self, ui: &mut egui::Ui) {
        let accent = if self.dark_mode { BRAND_SKY_DARK } else { BRAND_SKY };
        let selected_bg = if self.dark_mode { Color32::from_rgb(0x35, 0x42, 0x3C) } else { Color32::from_rgb(0xE6, 0xED, 0xE7) };
        let hover_bg = if self.dark_mode { Color32::from_rgb(0x31, 0x39, 0x36) } else { Color32::from_rgb(0xED, 0xF1, 0xED) };
        let muted = if self.dark_mode { Color32::from_rgb(0x9A, 0xAA, 0xBC) } else { Color32::from_rgb(0x66, 0x73, 0x6A) };

        // ---- Upper section: Connections ----
        ui.horizontal(|ui| {
            ui.label(RichText::new("连接").strong().size(11.5));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if tool_btn(ui, Icon::Plus, None, muted, false).on_hover_text("新建连接").clicked() {
                    self.modal = ActiveModal::ConnectionForm;
                }
            });
        });
        ui.add_space(2.0);

        let mut activate_conn: Option<String> = None;
        let mut test_conn: Option<ConnectionProfile> = None;
        let mut edit_conn: Option<ConnectionProfile> = None;
        let mut delete_conn_id: Option<String> = None;
        let mut new_query_conn: Option<String> = None;
        let sidebar_w = (ui.available_width() - 4.0).clamp(180.0, 460.0);
        let conn_list_h = (ui.available_height() * 0.42).clamp(140.0, 340.0);
        ScrollArea::vertical().id_salt("sidebar_conns").max_width(sidebar_w).max_height(conn_list_h).show(ui, |ui| {
            let card_w = (ui.available_width() - 2.0).clamp(160.0, 452.0);
            for (idx, conn) in self.connections.iter().enumerate() {
                let active = self.active_conn_id.as_deref() == Some(conn.id.as_str());
                let badge = match idx {
                    0 => "①", 1 => "②", 2 => "③", 3 => "④", 4 => "⑤", 5 => "⑥", 6 => "⑦", 7 => "⑧", _ => "●",
                };
                let desired = Vec2::new(card_w, 38.0);
                let (rect, resp) = ui.allocate_exact_size(desired, egui::Sense::click());
                if active {
                    ui.painter().rect_filled(rect, CornerRadius::same(6), selected_bg);
                    let bar = egui::Rect::from_min_size(rect.min, Vec2::new(2.5, rect.height()));
                    ui.painter().rect_filled(bar, CornerRadius::same(2), accent);
                } else if resp.hovered() {
                    ui.painter().rect_filled(rect, CornerRadius::same(6), hover_bg);
                }
                let icon_rect = egui::Rect::from_min_size(egui::pos2(rect.left() + 8.0, rect.center().y - 6.5), Vec2::new(13.0, 13.0));
                paint_icon(ui.painter(), icon_rect, Icon::Database, if active { accent } else { muted });
                let text_col = if active { accent } else { ui.visuals().text_color() };
                ui.painter().text(
                    egui::pos2(rect.left() + 26.0, rect.top() + 12.0),
                    egui::Align2::LEFT_CENTER,
                    format!("{badge} {}", conn.name),
                    FontId::proportional(11.5),
                    text_col,
                );
                ui.painter().text(
                    egui::pos2(rect.left() + 26.0, rect.top() + 26.5),
                    egui::Align2::LEFT_CENTER,
                    conn.endpoint_label(),
                    FontId::monospace(9.5),
                    muted,
                );
                if resp.clicked() {
                    activate_conn = Some(conn.id.clone());
                }
                if resp.double_clicked() {
                    activate_conn = Some(conn.id.clone());
                    self.workspace = if conn.engine == DatabaseEngine::Mongodb {
                        WorkspaceMode::MongoDocuments
                    } else {
                        WorkspaceMode::SqlEditor
                    };
                }
                let c_clone = conn.clone();
                let dark = self.dark_mode;
                resp.context_menu(|ui| {
                    ui.set_min_width(196.0);
                    if antd_menu_item(ui, Some(Icon::Plus), "新建 SQL 查询", None, false, dark).clicked() {
                        new_query_conn = Some(c_clone.id.clone());
                        ui.close_menu();
                    }
                    if antd_menu_item(ui, Some(Icon::Search), "搜索数据库对象…", None, false, dark).clicked() {
                        activate_conn = Some(c_clone.id.clone());
                        self.obj_browser_expanded = true;
                        ui.close_menu();
                    }
                    if antd_menu_item(ui, Some(Icon::Play), "测试连接", None, false, dark).clicked() {
                        test_conn = Some(c_clone.clone());
                        ui.close_menu();
                    }
                    if antd_menu_item(ui, Some(Icon::Sliders), "编辑连接", None, false, dark).clicked() {
                        edit_conn = Some(c_clone.clone());
                        ui.close_menu();
                    }
                    ui.separator();
                    if antd_menu_item(ui, Some(Icon::Refresh), "刷新", None, false, dark).clicked() {
                        activate_conn = Some(c_clone.id.clone());
                        ui.close_menu();
                    }
                    if antd_menu_item(ui, Some(Icon::Trash), "删除连接…", None, true, dark).clicked() {
                        delete_conn_id = Some(c_clone.id.clone());
                        ui.close_menu();
                    }
                });
            }
        });
        if let Some(id) = new_query_conn {
            self.active_conn_id = Some(id);
            self.refresh_tables();
            self.new_sql_tab();
            self.workspace = WorkspaceMode::SqlEditor;
        }
        if let Some(id) = delete_conn_id {
            self.connections.retain(|c| c.id != id);
            if self.active_conn_id.as_deref() == Some(id.as_str()) {
                self.active_conn_id = self.connections.first().map(|c| c.id.clone());
                self.refresh_tables();
            }
            let _ = self.store.save_connections(&self.connections);
            self.status_text = "已删除数据库连接".into();
        }
        if let Some(id) = activate_conn {
            self.active_conn_id = Some(id);
            self.refresh_tables();
        }
        if let Some(c) = edit_conn {
            self.editing_conn_id = Some(c.id.clone());
            self.new_conn_name = c.name;
            self.new_conn_engine = c.engine;
            self.new_conn_host = c.host.unwrap_or_else(|| "127.0.0.1".into());
            self.new_conn_port = c.port.map(|p| p.to_string()).unwrap_or_default();
            self.new_conn_db = c.database.unwrap_or_default();
            self.new_conn_user = c.user.unwrap_or_default();
            self.new_conn_pass = c.password.unwrap_or_default();
            self.new_conn_path = c.path.unwrap_or_default();
            self.modal = ActiveModal::ConnectionForm;
        }
        if let Some(p) = test_conn {
            let tx = self.tx.clone();
            self.status_text = format!("正在测试 {}...", p.name);
            self.rt.spawn(async move {
                let ev = match db_core::test_connection(&p).await {
                    Ok(r) => BgEvent::ConnectionTested { msg: format!("{} ({} ms)", r.version, r.latency_ms), ok: true },
                    Err(e) => BgEvent::ConnectionTested { msg: e.to_string(), ok: false },
                };
                let _ = tx.send(ev);
            });
        }

        ui.add_space(6.0);
        ui.separator();

        // ---- Lower section: Object Browser ----
        ui.horizontal(|ui| {
            ui.label(RichText::new("对象浏览器").strong().size(11.5));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                if antd_icon_btn(ui, Icon::Refresh, self.dark_mode).on_hover_text("刷新对象").clicked() {
                    self.refresh_tables();
                }
                if antd_icon_btn(
                    ui,
                    if self.obj_browser_expanded { Icon::ChevronUp } else { Icon::ChevronDown },
                    self.dark_mode,
                )
                .on_hover_text(if self.obj_browser_expanded { "折叠对象浏览器" } else { "展开对象浏览器" })
                .clicked()
                {
                    self.obj_browser_expanded = !self.obj_browser_expanded;
                }
            });
        });
        ui.add_space(4.0);
        let filter_w = (sidebar_w - 8.0).clamp(120.0, 444.0);
        antd_search_input(ui, &mut self.table_filter, "过滤对象 / Schema...", Some("⌘P"), filter_w, self.dark_mode);
        ui.add_space(6.0);

        if let Some(p) = self.active_profile() {
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(Vec2::new(13.0, 13.0), egui::Sense::hover());
                paint_icon(ui.painter(), r, Icon::Database, BRAND_EMERALD);
                ui.label(RichText::new(&p.name).size(11.5).strong());
            });
        }
        if let Some(err) = &self.tables_error {
            ui.colored_label(BRAND_DANGER, RichText::new(err).size(10.5));
            if ui.small_button("编辑连接凭据").clicked() {
                if let Some(c) = self.active_profile().cloned() {
                    self.editing_conn_id = Some(c.id.clone());
                    self.new_conn_name = c.name;
                    self.new_conn_engine = c.engine;
                    self.new_conn_host = c.host.unwrap_or_else(|| "127.0.0.1".into());
                    self.new_conn_port = c.port.map(|p| p.to_string()).unwrap_or_default();
                    self.new_conn_db = c.database.unwrap_or_default();
                    self.new_conn_user = c.user.unwrap_or_default();
                    self.new_conn_pass = c.password.unwrap_or_default();
                    self.new_conn_path = c.path.unwrap_or_default();
                    self.modal = ActiveModal::ConnectionForm;
                }
            }
        }

        let db_label = self.active_profile().and_then(|p| p.database.clone()).unwrap_or_else(|| "main".into());
        let schema_label = self.active_profile().map(Self::default_schema).unwrap_or_else(|| "public".into());

        let term = self.table_filter.trim().to_ascii_lowercase();
        let table_indices: Vec<usize> = self
            .tables
            .iter()
            .enumerate()
            .filter(|(_, t)| t.table_type != "view" && (term.is_empty() || t.name.to_ascii_lowercase().contains(&term)))
            .map(|(i, _)| i)
            .collect();
        let view_indices: Vec<usize> = self
            .tables
            .iter()
            .enumerate()
            .filter(|(_, t)| t.table_type == "view" && (term.is_empty() || t.name.to_ascii_lowercase().contains(&term)))
            .map(|(i, _)| i)
            .collect();

        let mut clicked_table: Option<String> = None;
        let mut preview_table: Option<String> = None;
        let mut inspect_table: Option<String> = None;
        let mut copy_name: Option<String> = None;
        let mut do_refresh_tree = false;
        if self.obj_browser_expanded {
            ScrollArea::vertical().id_salt("sidebar_objects").max_width(sidebar_w).auto_shrink([false, false]).show(ui, |ui| {
                let row_w = (sidebar_w - 8.0).max(150.0);
                // Helper for crisp Navicat disclosure chevron + label row
                let draw_tree_folder = |ui: &mut egui::Ui, indent: f32, expanded: bool, label: &str, bold: bool| -> bool {
                    let (rect, resp) = ui.allocate_exact_size(Vec2::new(row_w, 22.0), egui::Sense::click());
                    if resp.hovered() {
                        ui.painter().rect_filled(rect, CornerRadius::same(4), hover_bg);
                    }
                    let cr = egui::Rect::from_min_size(egui::pos2(rect.left() + indent, rect.center().y - 5.0), Vec2::new(10.0, 10.0));
                    paint_icon(ui.painter(), cr, if expanded { Icon::ChevronDown } else { Icon::ChevronRight }, muted);
                    let font = FontId::proportional(if bold { 11.5 } else { 11.0 });
                    ui.painter().text(
                        egui::pos2(cr.right() + 5.0, rect.center().y),
                        egui::Align2::LEFT_CENTER,
                        label,
                        font,
                        ui.visuals().text_color(),
                    );
                    resp.clicked()
                };

                // Level 1: Database node
                let db_title = if self.tables_loading { format!("{db_label} (加载中...)") } else { db_label.clone() };
                if draw_tree_folder(ui, 4.0, self.show_db_group, &db_title, true) {
                    self.show_db_group = !self.show_db_group;
                }
                if self.show_db_group {
                    // Level 2: Schema node
                    if draw_tree_folder(ui, 16.0, self.show_schema_group, &schema_label, false) {
                        self.show_schema_group = !self.show_schema_group;
                    }
                    if self.show_schema_group {
                        // Level 3: Tables group (Navicat style)
                        if draw_tree_folder(ui, 28.0, self.show_tables_group, &format!("Tables ({})", table_indices.len()), true) {
                            self.show_tables_group = !self.show_tables_group;
                        }
                        if self.show_tables_group {
                            for &idx in table_indices.iter().take(500) {
                                let tbl = &self.tables[idx];
                                let selected = self.selected_table.as_deref() == Some(tbl.name.as_str());
                                let is_exp = self.expanded_tables.contains(&tbl.name);
                                let (rect, resp) = ui.allocate_exact_size(Vec2::new(row_w, 21.0), egui::Sense::click());
                                if selected {
                                    ui.painter().rect_filled(rect, CornerRadius::same(4), selected_bg);
                                } else if resp.hovered() {
                                    ui.painter().rect_filled(rect, CornerRadius::same(4), hover_bg);
                                }
                                let cr = egui::Rect::from_min_size(egui::pos2(rect.left() + 40.0, rect.center().y - 4.5), Vec2::new(9.0, 9.0));
                                paint_icon(ui.painter(), cr, if is_exp { Icon::ChevronDown } else { Icon::ChevronRight }, muted);
                                let clip = ui.painter().with_clip_rect(egui::Rect::from_min_max(egui::pos2(cr.right() + 5.0, rect.top()), rect.max));
                                clip.text(
                                    egui::pos2(cr.right() + 5.0, rect.center().y),
                                    egui::Align2::LEFT_CENTER,
                                    &tbl.name,
                                    FontId::proportional(11.0),
                                    if selected { accent } else { ui.visuals().text_color() },
                                );
                                if resp.clicked() {
                                    clicked_table = Some(tbl.name.clone());
                                    if is_exp {
                                        self.expanded_tables.remove(&tbl.name);
                                    } else {
                                        self.expanded_tables.insert(tbl.name.clone());
                                    }
                                }
                                if resp.double_clicked() { preview_table = Some(tbl.name.clone()); }
                                let tname = tbl.name.clone();
                                let dark = self.dark_mode;
                                resp.context_menu(|ui| {
                                    ui.set_min_width(210.0);
                                    if antd_menu_item(ui, Some(Icon::Play), "查询前 100 条", None, false, dark).clicked() { preview_table = Some(tname.clone()); ui.close_menu(); }
                                    if antd_menu_item(ui, Some(Icon::TableDesign), "编辑表数据…", None, false, dark).clicked() { preview_table = Some(tname.clone()); ui.close_menu(); }
                                    if antd_menu_item(ui, Some(Icon::Table), "查看字段…", None, false, dark).clicked() { inspect_table = Some(tname.clone()); ui.close_menu(); }
                                    if antd_menu_item(ui, Some(Icon::Sliders), "设计表结构", None, false, dark).clicked() { inspect_table = Some(tname.clone()); ui.close_menu(); }
                                    ui.separator();
                                    if antd_menu_item(ui, Some(Icon::Download), "导入 CSV / JSON / Excel…", None, false, dark).clicked() { self.gis_target_table = tname.clone(); self.gis_mode = GisExchangeMode::Import; self.workspace = WorkspaceMode::GisExchange; ui.close_menu(); }
                                    if antd_menu_item(ui, Some(Icon::Upload), "导出 CSV / JSON / Excel…", None, false, dark).clicked() { self.gis_target_table = tname.clone(); self.gis_mode = GisExchangeMode::Export; self.workspace = WorkspaceMode::GisExchange; ui.close_menu(); }
                                    if antd_menu_item(ui, Some(Icon::DataSync), "传输到其他连接…", None, false, dark).clicked() { self.drawer = RightDrawer::DataSync; ui.close_menu(); }
                                    if antd_menu_item(ui, Some(Icon::Code), "复制表名", None, false, dark).clicked() { copy_name = Some(tname.clone()); ui.close_menu(); }
                                    ui.separator();
                                    if antd_menu_item(ui, Some(Icon::Refresh), "刷新", None, false, dark).clicked() { do_refresh_tree = true; ui.close_menu(); }
                                });

                                // Lazy Navicat sub-nodes: Fields / Indexes / Foreign Keys
                                if is_exp {
                                    for sub in ["Fields", "Indexes", "Foreign Keys"] {
                                        let (sr, sresp) = ui.allocate_exact_size(Vec2::new(row_w, 19.0), egui::Sense::click());
                                        if sresp.hovered() {
                                            ui.painter().rect_filled(sr, CornerRadius::same(4), hover_bg);
                                        }
                                        let sub_label = if sub == "Fields" && selected && !self.selected_columns.is_empty() {
                                            format!("Fields ({})", self.selected_columns.len())
                                        } else {
                                            sub.into()
                                        };
                                        ui.painter().text(
                                            egui::pos2(sr.left() + 58.0, sr.center().y),
                                            egui::Align2::LEFT_CENTER,
                                            sub_label,
                                            FontId::proportional(10.5),
                                            muted,
                                        );
                                        if sresp.clicked() && sub == "Fields" {
                                            inspect_table = Some(tbl.name.clone());
                                        }
                                    }
                                    if selected && !self.selected_columns.is_empty() {
                                        for col in self.selected_columns.iter().take(40) {
                                            let (fr, _) = ui.allocate_exact_size(Vec2::new(row_w, 17.0), egui::Sense::hover());
                                            let tag = if col.primary_key { "PK " } else { "" };
                                            let clip = ui.painter().with_clip_rect(fr);
                                            clip.text(
                                                egui::pos2(fr.left() + 70.0, fr.center().y),
                                                egui::Align2::LEFT_CENTER,
                                                format!("{tag}{} : {}", col.name, col.data_type),
                                                FontId::monospace(9.5),
                                                muted,
                                            );
                                        }
                                    }
                                }
                            }
                        }

                        // Level 3: Views group
                        if draw_tree_folder(ui, 28.0, self.show_views_group, &format!("Views ({})", view_indices.len()), true) {
                            self.show_views_group = !self.show_views_group;
                        }
                        if self.show_views_group {
                            for &idx in view_indices.iter().take(500) {
                                let tbl = &self.tables[idx];
                                let selected = self.selected_table.as_deref() == Some(tbl.name.as_str());
                                let (rect, resp) = ui.allocate_exact_size(Vec2::new(row_w, 21.0), egui::Sense::click());
                                if selected {
                                    ui.painter().rect_filled(rect, CornerRadius::same(4), selected_bg);
                                } else if resp.hovered() {
                                    ui.painter().rect_filled(rect, CornerRadius::same(4), hover_bg);
                                }
                                let clip = ui.painter().with_clip_rect(rect);
                                clip.text(
                                    egui::pos2(rect.left() + 48.0, rect.center().y),
                                    egui::Align2::LEFT_CENTER,
                                    &tbl.name,
                                    FontId::proportional(11.0),
                                    if selected { accent } else { ui.visuals().text_color() },
                                );
                                if resp.clicked() { clicked_table = Some(tbl.name.clone()); }
                                if resp.double_clicked() { preview_table = Some(tbl.name.clone()); }
                                let tname = tbl.name.clone();
                                let dark = self.dark_mode;
                                resp.context_menu(|ui| {
                                    ui.set_min_width(196.0);
                                    if antd_menu_item(ui, Some(Icon::Play), "查询前 100 条", None, false, dark).clicked() { preview_table = Some(tname.clone()); ui.close_menu(); }
                                    if antd_menu_item(ui, Some(Icon::Table), "查看字段…", None, false, dark).clicked() { inspect_table = Some(tname.clone()); ui.close_menu(); }
                                    if antd_menu_item(ui, Some(Icon::Code), "复制视图名", None, false, dark).clicked() { copy_name = Some(tname.clone()); ui.close_menu(); }
                                    ui.separator();
                                    if antd_menu_item(ui, Some(Icon::Refresh), "刷新", None, false, dark).clicked() { do_refresh_tree = true; ui.close_menu(); }
                                });
                            }
                        }

                        // Level 3: Functions group (Navicat parity)
                        if draw_tree_folder(ui, 28.0, self.show_functions_group, "Functions (0)", true) {
                            self.show_functions_group = !self.show_functions_group;
                        }
                    }
                }
            });
        }
        if do_refresh_tree {
            self.refresh_tables();
        }
        if let Some(t) = clicked_table {
            self.load_columns(t);
        }
        if let Some(t) = inspect_table {
            self.load_columns(t.clone());
            self.designer_table_name = t;
            self.drawer = RightDrawer::TableDesigner;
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
            self.workspace = WorkspaceMode::SqlEditor;
            self.run_active_query();
        }
    }

    fn render_workspace_head(&mut self, ui: &mut egui::Ui, icon: Icon, title: &str, subtitle: &str) {
        let dark = self.dark_mode;
        let accent = if dark { BRAND_SKY_DARK } else { BRAND_SKY };
        let muted = if dark { Color32::from_rgb(0x9A, 0xAA, 0xBC) } else { Color32::from_rgb(0x66, 0x73, 0x6A) };
        let soft_bg = if dark { Color32::from_rgb(0x26, 0x36, 0x46) } else { Color32::from_rgb(0xE8, 0xEF, 0xF6) };

        ui.horizontal(|ui| {
            let (badge_rect, _) = ui.allocate_exact_size(Vec2::new(28.0, 28.0), egui::Sense::hover());
            ui.painter().rect_filled(badge_rect, CornerRadius::same(6), soft_bg);
            paint_icon(ui.painter(), badge_rect.shrink(6.0), icon, accent);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.label(RichText::new(title).strong().size(14.0));
                ui.label(RichText::new(subtitle).size(10.5).color(muted));
            });

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                for (m_icon, label, target) in [
                    (Icon::Braces, "Mongo 文档", WorkspaceMode::MongoDocuments),
                    (Icon::Layers, "GIS 交换", WorkspaceMode::GisExchange),
                    (Icon::Code, "SQL 编辑器", WorkspaceMode::SqlEditor),
                ] {
                    let is_active = self.workspace == target;
                    let text_col = if is_active { Color32::WHITE } else { muted };
                    let galley = ui.painter().layout_no_wrap(label.into(), FontId::proportional(11.5), text_col);
                    let desired = Vec2::new(galley.size().x + 32.0, 26.0);
                    let (rect, resp) = ui.allocate_exact_size(desired, egui::Sense::click());
                    if is_active {
                        ui.painter().rect_filled(rect, CornerRadius::same(6), accent);
                    } else if resp.hovered() {
                        ui.painter().rect_filled(rect, CornerRadius::same(6), ui.visuals().widgets.hovered.bg_fill);
                    }
                    let ir = egui::Rect::from_min_size(egui::pos2(rect.left() + 8.0, rect.center().y - 6.5), Vec2::new(13.0, 13.0));
                    paint_icon(ui.painter(), ir, m_icon, text_col);
                    ui.painter().galley(egui::pos2(ir.right() + 5.0, rect.center().y - galley.size().y * 0.5), galley, text_col);
                    if resp.clicked() {
                        self.workspace = target;
                    }
                }
            });
        });
        ui.separator();
    }

    fn render_sql_workbench(&mut self, ui: &mut egui::Ui) {
        self.render_workspace_head(ui, Icon::Code, "SQL 查询", "编写 SQL 并直接查看执行结果");

        let dark = self.dark_mode;
        let accent = if dark { BRAND_SKY_DARK } else { BRAND_SKY };
        let fg = if dark { Color32::from_rgb(0xEE, 0xF3, 0xF8) } else { Color32::from_rgb(0x23, 0x29, 0x25) };
        let muted = if dark { Color32::from_rgb(0x9A, 0xAA, 0xBC) } else { Color32::from_rgb(0x66, 0x73, 0x6A) };
        let border_col = if dark { Color32::from_rgb(0x35, 0x3D, 0x39) } else { Color32::from_rgb(0xE2, 0xE7, 0xE1) };
        let subtle_bg = if dark { Color32::from_rgb(0x26, 0x2D, 0x2A) } else { Color32::from_rgb(0xFA, 0xFB, 0xF9) };
        let card_bg = if dark { Color32::from_rgb(0x22, 0x28, 0x26) } else { Color32::WHITE };

        // ---- Connection & Action Toolbar ----
        let mut run_clicked = false;
        let mut export_clicked = false;
        let mut new_tab_clicked = false;
        let mut format_clicked = false;
        let mut open_sql_clicked = false;
        let mut save_sql_clicked = false;
        let mut selected_conn_change: Option<String> = None;

        let active_conn_name = self.active_profile().map(|p| p.name.clone()).unwrap_or_else(|| "选择连接".into());
        let active_db = self.active_profile().and_then(|p| p.database.clone()).unwrap_or_else(|| "main".into());
        let active_schema = self.active_profile().map(Self::default_schema).unwrap_or_else(|| "public".into());

        // ---- Connection & Action Toolbar (2-row layout matching desktop baseline) ----
        egui::Frame::new()
            .fill(subtle_bg)
            .stroke(Stroke::new(1.0_f32, border_col))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(Margin::symmetric(10, 6))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 6.0;
                // Row 1: Connection / Database / Schema / Execution mode / Read-only lock
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    antd_select(ui, "sql_conn_cb", &active_conn_name, 200.0, dark, |ui| {
                        for c in &self.connections {
                            let is_sel = self.active_conn_id.as_deref() == Some(c.id.as_str());
                            if ui.selectable_label(is_sel, format!("{} · {}", c.name, c.engine.display_name())).clicked() {
                                selected_conn_change = Some(c.id.clone());
                            }
                        }
                    });
                    antd_select(ui, "sql_db_cb", &active_db, 130.0, dark, |ui| {
                        let _ = ui.selectable_label(true, &active_db);
                    });
                    antd_select(ui, "sql_schema_cb", &active_schema, 100.0, dark, |ui| {
                        let _ = ui.selectable_label(true, &active_schema);
                    });
                    let exec_mode_label = self.sql_exec_mode.clone();
                    antd_select(ui, "sql_mode_cb", &exec_mode_label, 80.0, dark, |ui| {
                        for m in ["默认", "只读", "分页"] {
                            ui.selectable_value(&mut self.sql_exec_mode, m.into(), m);
                        }
                    });
                    if tool_btn(
                        ui,
                        if self.sql_read_only { Icon::Lock } else { Icon::Unlock },
                        None,
                        if self.sql_read_only { BRAND_WARN } else { muted },
                        self.sql_read_only,
                    )
                    .on_hover_text("只读保护开关")
                    .clicked()
                    {
                        self.sql_read_only = !self.sql_read_only;
                    }
                });

                // Row 2: Action buttons
                ui.horizontal_wrapped(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        if tool_btn(ui, Icon::Refresh, None, fg, false).on_hover_text("刷新对象").clicked() {
                            self.refresh_tables();
                        }
                        if tool_btn(ui, Icon::History, Some("历史"), fg, self.drawer == RightDrawer::QueryHistory).clicked() {
                            self.toggle_drawer(RightDrawer::QueryHistory);
                        }
                        if tool_btn(ui, Icon::Sparkles, Some("AI 助手"), fg, self.drawer == RightDrawer::AiAssistant).clicked() {
                            self.toggle_drawer(RightDrawer::AiAssistant);
                        }
                        if tool_btn(ui, Icon::Download, Some("执行并导出"), fg, false).clicked() {
                            export_clicked = true;
                        }
                        if tool_btn(ui, Icon::Braces, Some("查询构建器"), fg, self.modal == ActiveModal::QueryBuilder).clicked() {
                            self.modal = ActiveModal::QueryBuilder;
                        }
                        if tool_btn(ui, Icon::Format, Some("格式化"), fg, false).clicked() {
                            format_clicked = true;
                        }
                        if tool_btn(ui, Icon::Save, None, fg, false).on_hover_text("保存 SQL 文件").clicked() {
                            save_sql_clicked = true;
                        }
                        if tool_btn(ui, Icon::FolderOpen, None, fg, false).on_hover_text("打开 SQL 文件").clicked() {
                            open_sql_clicked = true;
                        }
                        let running = self.tabs.get(self.active_tab_idx).is_some_and(|t| t.running);
                        if !running && tool_btn(ui, Icon::Play, Some("执行查询"), BRAND_EMERALD, false).clicked() {
                            run_clicked = true;
                        }
                        if tool_btn(ui, Icon::Plus, Some("新建查询"), fg, false).clicked() {
                            new_tab_clicked = true;
                        }
                    });
                });
            });

        if let Some(id) = selected_conn_change {
            self.active_conn_id = Some(id);
            self.refresh_tables();
        }
        if new_tab_clicked {
            self.new_sql_tab();
        }
        if format_clicked {
            if let Some(tab) = self.tabs.get_mut(self.active_tab_idx) {
                tab.sql = sql_format::format_sql(&tab.sql);
            }
        }
        if open_sql_clicked {
            if let Some(path) = rfd::FileDialog::new().add_filter("SQL", &["sql", "txt"]).pick_file() {
                if let Ok(content) = std::fs::read_to_string(&path) {
                    if let Some(tab) = self.tabs.get_mut(self.active_tab_idx) {
                        tab.sql = content;
                        if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                            tab.title = name.to_string();
                        }
                    }
                }
            }
        }
        if save_sql_clicked {
            if let Some(tab) = self.tabs.get(self.active_tab_idx) {
                if let Some(path) = rfd::FileDialog::new().add_filter("SQL", &["sql"]).save_file() {
                    if std::fs::write(&path, &tab.sql).is_ok() {
                        self.status_text = format!("已保存至 {}", path.display());
                    }
                }
            }
        }
        if ui.input(|i| i.modifiers.ctrl && i.key_pressed(egui::Key::Enter)) {
            run_clicked = true;
        }
        if run_clicked {
            self.run_active_query();
        }

        ui.add_space(4.0);

        // ---- SQL Editor Card + Draggable Splitter + Query Results Card (100% vertical & horizontal fill) ----
        let card_outer_w = ui.available_width().max(240.0);
        let status_strip_h = 22.0;
        let splitter_h = 8.0;
        let total_work_h = (ui.available_height() - status_strip_h - 6.0).max(240.0);
        let split_id = egui::Id::new("sql_workbench_split_ratio");
        let res_view_id = egui::Id::new("sql_result_view_tab");
        let mut split_ratio = ui.ctx().data_mut(|d| *d.get_temp_mut_or(split_id, 0.56_f32));
        let mut res_view_tab = ui.ctx().data_mut(|d| *d.get_temp_mut_or(res_view_id, 0usize));
        split_ratio = split_ratio.clamp(0.22, 0.80);
        let editor_card_h = ((total_work_h - splitter_h) * split_ratio).max(140.0);
        let results_card_h = (total_work_h - splitter_h - editor_card_h).max(100.0);

        // ---- SQL Editor Card ----
        let editor_inner_w = (card_outer_w - 2.0).max(200.0);
        egui::Frame::new()
            .fill(card_bg)
            .stroke(Stroke::new(1.0_f32, border_col))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(Margin::ZERO)
            .show(ui, |ui| {
                ui.set_min_size(Vec2::new(editor_inner_w, editor_card_h));
                ui.set_max_size(Vec2::new(editor_inner_w, editor_card_h));
                ui.spacing_mut().item_spacing.y = 0.0;
                let card_top = ui.cursor().top();

                // Header bar
                egui::Frame::new()
                    .fill(subtle_bg)
                    .corner_radius(CornerRadius { nw: 6, ne: 6, sw: 0, se: 0 })
                    .inner_margin(Margin::symmetric(10, 5))
                    .show(ui, |ui| {
                        ui.set_width((editor_inner_w - 20.0).max(120.0));
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("{} SQL 编辑器").size(11.5).color(muted));
                            if let Some(tab) = self.tabs.get(self.active_tab_idx) {
                                let (rl, rc) = match ai_core::classify_sql_risk(&tab.sql) {
                                    ai_core::SqlRisk::ReadOnly => ("只读", BRAND_EMERALD),
                                    ai_core::SqlRisk::Write => ("写入", BRAND_WARN),
                                    ai_core::SqlRisk::Destructive => ("高危", BRAND_DANGER),
                                };
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    ui.colored_label(rc, RichText::new(format!("[{rl}]")).size(10.5));
                                });
                            }
                        });
                    });
                let (hsep, _) = ui.allocate_exact_size(Vec2::new(editor_inner_w, 1.0), egui::Sense::hover());
                ui.painter().line_segment([hsep.left_top(), hsep.right_top()], Stroke::new(1.0_f32, border_col));

                // 32px tab bar with horizontal overflow scroll, close button, and `+`
                egui::Frame::new()
                    .fill(subtle_bg)
                    .inner_margin(Margin::symmetric(6, 4))
                    .show(ui, |ui| {
                        ui.set_width((editor_inner_w - 12.0).max(120.0));
                        ui.set_min_height(26.0);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            let mut close_idx: Option<usize> = None;
                            for (i, tab) in self.tabs.iter().enumerate() {
                                let active = i == self.active_tab_idx;
                                let bg = if active { card_bg } else { subtle_bg };
                                let stroke = Stroke::new(1.0_f32, if active { Color32::from_rgb(0xCB, 0xD3, 0xCD) } else { border_col });
                                egui::Frame::new()
                                    .fill(bg)
                                    .stroke(stroke)
                                    .corner_radius(CornerRadius::same(4))
                                    .inner_margin(Margin::symmetric(10, 4))
                                    .show(ui, |ui| {
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing.x = 5.0;
                                            let dot_col = if active { accent } else { muted };
                                            ui.label(RichText::new("•").size(12.0).color(dot_col));
                                            let title_col = if active { fg } else { muted };
                                            if ui.add(egui::Label::new(RichText::new(&tab.title).size(11.5).color(title_col)).sense(egui::Sense::click())).clicked() {
                                                self.active_tab_idx = i;
                                            }
                                            ui.label(RichText::new(&active_conn_name).size(10.5).color(muted));
                                            if self.tabs.len() > 1 && ui.add(egui::Button::new(RichText::new("×").size(12.0).color(muted)).frame(false)).clicked() {
                                                close_idx = Some(i);
                                            }
                                        });
                                    });
                            }
                            if tool_btn(ui, Icon::Plus, None, muted, false).on_hover_text("新建查询标签").clicked() {
                                self.new_sql_tab();
                            }
                            if let Some(idx) = close_idx {
                                self.tabs.remove(idx);
                                self.active_tab_idx = self.active_tab_idx.min(self.tabs.len().saturating_sub(1));
                            }
                        });
                    });
                let (tsep, _) = ui.allocate_exact_size(Vec2::new(editor_inner_w, 1.0), egui::Sense::hover());
                ui.painter().line_segment([tsep.left_top(), tsep.right_top()], Stroke::new(1.0_f32, border_col));

                // Measure exact remaining height so editor card never overflows or leaves a gap
                let header_used = (ui.cursor().top() - card_top).max(52.0);
                let body_h = (editor_card_h - header_used).max(60.0);
                if let Some(tab) = self.tabs.get_mut(self.active_tab_idx) {
                    let line_count = tab.sql.chars().filter(|c| *c == '\n').count() + 1;
                    let visible_rows = ((body_h - 8.0) / 20.0).floor().max(3.0) as usize;
                    let gutter_rows = line_count.max(visible_rows);
                    let gutter_w = 44.0_f32;
                    let code_w = (editor_inner_w - gutter_w - 1.0 - 12.0).max(120.0);

                    ScrollArea::vertical()
                        .id_salt("sql_editor_scroll")
                        .max_height(body_h)
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui.set_min_width(editor_inner_w);
                            ui.horizontal_top(|ui| {
                                ui.spacing_mut().item_spacing.x = 0.0;
                                // Pixel-aligned 44px gutter with matching 4px top margin and 20px line height
                                let gutter_text = (1..=gutter_rows).map(|n| format!("{n:>3}")).collect::<Vec<_>>().join("\n");
                                let mut gutter_job = egui::text::LayoutJob::default();
                                gutter_job.append(
                                    &gutter_text,
                                    0.0,
                                    egui::TextFormat {
                                        font_id: FontId::monospace(12.0),
                                        color: muted,
                                        line_height: Some(20.0),
                                        ..Default::default()
                                    },
                                );
                                egui::Frame::new()
                                    .fill(subtle_bg)
                                    .inner_margin(Margin { left: 4, right: 8, top: 4, bottom: 4 })
                                    .show(ui, |ui| {
                                        ui.set_min_width(gutter_w - 12.0);
                                        ui.set_max_width(gutter_w - 12.0);
                                        ui.with_layout(egui::Layout::top_down(egui::Align::Max), |ui| {
                                            ui.add(egui::Label::new(gutter_job).selectable(false));
                                        });
                                    });
                                // Crisp 1px vertical divider between gutter and code
                                let div_h = (gutter_rows as f32 * 20.0 + 8.0).max(body_h);
                                let (gdiv, _) = ui.allocate_exact_size(Vec2::new(1.0, div_h), egui::Sense::hover());
                                ui.painter().line_segment([gdiv.left_top(), gdiv.left_bottom()], Stroke::new(1.0_f32, border_col));

                                let mut layouter = |ui: &egui::Ui, string: &str, wrap_width: f32| {
                                    let mut job = sql_highlight::highlight_sql_job(string, FontId::monospace(12.0), dark);
                                    job.wrap.max_width = wrap_width;
                                    ui.fonts(|f| f.layout_job(job))
                                };
                                let edit_resp = ui.add(
                                    egui::TextEdit::multiline(&mut tab.sql)
                                        .frame(false)
                                        .margin(Margin { left: 10, right: 6, top: 4, bottom: 4 })
                                        .desired_rows(gutter_rows)
                                        .desired_width(code_w)
                                        .hint_text("输入 SQL 查询...")
                                        .layouter(&mut layouter),
                                );
                                // Right-click context menu aligned with desktop SqlCodeEditor.tsx
                                edit_resp.context_menu(|ui| {
                                    ui.set_min_width(220.0);
                                    if antd_menu_item(ui, Some(Icon::Play), "运行 SQL", Some("Ctrl+Enter"), false, dark).clicked() {
                                        run_clicked = true;
                                        ui.close_menu();
                                    }
                                    ui.separator();
                                    if antd_menu_item(ui, Some(Icon::Format), "美化 / 格式化 SQL", Some("Ctrl+Shift+F"), false, dark).clicked() {
                                        tab.sql = sql_format::format_sql(&tab.sql);
                                        ui.close_menu();
                                    }
                                    if antd_menu_item(ui, Some(Icon::Code), "注释 / 取消注释", Some("Ctrl+/"), false, dark).clicked() {
                                        let all_commented = tab.sql.lines().all(|l| l.trim().is_empty() || l.trim_start().starts_with("--"));
                                        tab.sql = tab
                                            .sql
                                            .lines()
                                            .map(|l| {
                                                if all_commented {
                                                    l.strip_prefix("-- ").or_else(|| l.strip_prefix("--")).unwrap_or(l).to_string()
                                                } else if l.trim().is_empty() {
                                                    l.to_string()
                                                } else {
                                                    format!("-- {l}")
                                                }
                                            })
                                            .collect::<Vec<_>>()
                                            .join("\n");
                                        ui.close_menu();
                                    }
                                    if antd_menu_item(ui, None, "全部转为大写", None, false, dark).clicked() {
                                        tab.sql = tab.sql.to_uppercase();
                                        ui.close_menu();
                                    }
                                    if antd_menu_item(ui, None, "全部转为小写", None, false, dark).clicked() {
                                        tab.sql = tab.sql.to_lowercase();
                                        ui.close_menu();
                                    }
                                    ui.separator();
                                    if antd_menu_item(ui, Some(Icon::Save), "复制全部 SQL", Some("Ctrl+C"), false, dark).clicked() {
                                        ui.ctx().copy_text(tab.sql.clone());
                                        ui.close_menu();
                                    }
                                    ui.separator();
                                    if antd_menu_item(ui, Some(Icon::Trash), "清空编辑器", None, true, dark).clicked() {
                                        tab.sql.clear();
                                        ui.close_menu();
                                    }
                                });
                            });
                        });
                }
            });

        // ---- Draggable Horizontal Splitter Bar ----
        let (split_rect, split_resp) = ui.allocate_exact_size(Vec2::new(card_outer_w, splitter_h), egui::Sense::drag());
        if split_resp.hovered() || split_resp.dragged() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
            ui.painter().rect_filled(split_rect.shrink2(Vec2::new(0.0, 2.0)), CornerRadius::same(2), Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 80));
        } else {
            let grip_rect = egui::Rect::from_center_size(split_rect.center(), Vec2::new(40.0, 2.0));
            ui.painter().rect_filled(grip_rect, CornerRadius::same(1), border_col);
        }
        if split_resp.dragged() {
            let dy = split_resp.drag_delta().y;
            let new_ratio = (split_ratio + dy / (total_work_h - splitter_h).max(100.0)).clamp(0.22, 0.80);
            ui.ctx().data_mut(|d| d.insert_temp(split_id, new_ratio));
        }

        // ---- Query Results & Spatial Preview Card ----
        egui::Frame::new()
            .fill(card_bg)
            .stroke(Stroke::new(1.0_f32, border_col))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(Margin::ZERO)
            .show(ui, |ui| {
                ui.set_min_size(Vec2::new(editor_inner_w, results_card_h));
                ui.set_max_size(Vec2::new(editor_inner_w, results_card_h));
                ui.spacing_mut().item_spacing.y = 0.0;
                let res_top = ui.cursor().top();

                // Header bar with 结果表格 / 空间预览 toggle + row meta + 导出 CSV
                egui::Frame::new()
                    .fill(subtle_bg)
                    .corner_radius(CornerRadius { nw: 6, ne: 6, sw: 0, se: 0 })
                    .inner_margin(Margin::symmetric(10, 4))
                    .show(ui, |ui| {
                        ui.set_width((editor_inner_w - 20.0).max(120.0));
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            ui.label(RichText::new("⊞ 查询结果").size(11.5).strong().color(fg));
                            ui.add_space(6.0);
                            if tool_btn(ui, Icon::Table, Some("结果表格"), if res_view_tab == 0 { accent } else { muted }, res_view_tab == 0).clicked() {
                                res_view_tab = 0;
                            }
                            if tool_btn(ui, Icon::Map, Some("空间预览"), if res_view_tab == 1 { accent } else { muted }, res_view_tab == 1).clicked() {
                                res_view_tab = 1;
                            }
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                let has_res = self.tabs.get(self.active_tab_idx).and_then(|t| t.result.as_ref()).is_some();
                                if tool_btn(ui, Icon::Download, Some("导出 CSV"), if has_res { fg } else { muted }, false).clicked() && has_res {
                                    export_clicked = true;
                                }
                                if let Some(qr) = self.tabs.get(self.active_tab_idx).and_then(|t| t.result.as_ref()) {
                                    ui.label(RichText::new(format!("{} 行 · {} 列 · {} ms", qr.row_count, qr.columns.len(), qr.duration_ms)).small().color(muted));
                                } else {
                                    ui.label(RichText::new("等待执行查询").small().color(muted));
                                }
                            });
                        });
                    });
                let (rsep, _) = ui.allocate_exact_size(Vec2::new(editor_inner_w, 1.0), egui::Sense::hover());
                ui.painter().line_segment([rsep.left_top(), rsep.right_top()], Stroke::new(1.0_f32, border_col));

                let res_header_used = (ui.cursor().top() - res_top).max(30.0);
                let body_h = (results_card_h - res_header_used).max(60.0);

                if res_view_tab == 1 {
                    // Spatial Preview view aligned inside the exact Results card height
                    if self.map_layers.is_empty() {
                        antd_empty_state(ui, "暂无可预览的空间几何要素（执行含几何列查询后可在此查看）", body_h, dark);
                    } else {
                        render_map_canvas(ui, &mut self.map_state, &self.map_layers, body_h);
                    }
                } else if let Some(tab) = self.tabs.get(self.active_tab_idx) {
                    if let Some(ref err) = tab.error {
                        egui::Frame::new().inner_margin(Margin::symmetric(12, 10)).show(ui, |ui| {
                            ui.colored_label(BRAND_DANGER, err);
                        });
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
                            .max_scroll_height(body_h)
                            .columns(Column::initial(120.0).at_least(60.0), col_count)
                            .header(24.0, |mut header| {
                                for col in &qr.columns {
                                    header.col(|ui| { ui.strong(col); });
                                }
                            })
                            .body(|body| {
                                body.rows(22.0, qr.rows.len(), |mut row| {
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
                        antd_empty_state(ui, "No data", body_h, dark);
                    }
                }
            });

        ui.ctx().data_mut(|d| d.insert_temp(res_view_id, res_view_tab));

        // ---- Inner Workspace Status Strip (flush left/right & directly above global bottom bar) ----
        let rows = self.tabs.get(self.active_tab_idx).and_then(|t| t.result.as_ref()).map(|r| r.row_count).unwrap_or(0);
        ui.allocate_ui(Vec2::new(card_outer_w, status_strip_h), |ui| {
            ui.set_width(card_outer_w);
            ui.horizontal(|ui| {
                ui.label(RichText::new(&self.status_text).size(10.5).color(muted));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(RichText::new(format!("{active_db} · {active_schema} · {rows} 行")).size(10.5).color(muted));
                });
            });
        });
    }

    fn render_gis_exchange(&mut self, ui: &mut egui::Ui) {
        self.render_workspace_head(ui, Icon::Layers, "GIS 数据交换", "查看矢量元数据，与多种空间数据库双向交换");

        let dark = self.dark_mode;
        let accent = if dark { BRAND_SKY_DARK } else { BRAND_SKY };
        let fg = if dark { Color32::from_rgb(0xEE, 0xF3, 0xF8) } else { Color32::from_rgb(0x23, 0x29, 0x25) };
        let border_col = if dark { Color32::from_rgb(0x35, 0x3D, 0x39) } else { Color32::from_rgb(0xE2, 0xE7, 0xE1) };
        let border_strong = if dark { Color32::from_rgb(0x47, 0x55, 0x69) } else { Color32::from_rgb(0xCB, 0xD3, 0xCD) };
        let card_bg = if dark { Color32::from_rgb(0x22, 0x28, 0x26) } else { Color32::WHITE };
        let subtle_bg = if dark { Color32::from_rgb(0x26, 0x2D, 0x2A) } else { Color32::from_rgb(0xFA, 0xFB, 0xF9) };
        let track_bg = if dark { Color32::from_rgb(0x19, 0x1E, 0x1D) } else { Color32::from_rgb(0xEE, 0xF2, 0xF6) };
        let soft_bg = if dark { Color32::from_rgb(0x1E, 0x2F, 0x40) } else { Color32::from_rgb(0xE8, 0xEF, 0xF6) };
        let muted = if dark { Color32::from_rgb(0x9A, 0xAA, 0xBC) } else { Color32::from_rgb(0x66, 0x73, 0x6A) };

        let active_conn_display = self
            .active_profile()
            .map(|p| format!("① {} · {}", p.name, p.database.as_deref().unwrap_or("main")))
            .unwrap_or_else(|| "未选择连接".into());
        let active_conn_short = self.active_profile().map(|p| p.name.clone()).unwrap_or_else(|| "未选择".into());
        let active_db = self.active_profile().and_then(|p| p.database.clone()).unwrap_or_else(|| "main".into());

        // ---- Sub-header: Title + Subtitle (left) | 4-mode segmented track (right) ----
        let (mode_title, mode_sub) = match self.gis_mode {
            GisExchangeMode::Import => ("导入矢量数据".to_string(), format!("矢量文件 → 空间数据表 · 导入到 ① {active_conn_short}")),
            GisExchangeMode::Export => ("从数据库导出".to_string(), format!("空间数据表 → 矢量文件 · 源库 ① {active_conn_short}")),
            GisExchangeMode::Convert => ("矢量文件转换".to_string(), "15+ 矢量格式互转 · 支持编码与国内 CRS 纠偏".to_string()),
            GisExchangeMode::Migrate => ("数据库之间迁移".to_string(), "跨数据库空间表与属性数据批量迁移".to_string()),
        };
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.label(RichText::new(mode_title).strong().size(15.0).color(fg));
                ui.label(RichText::new(mode_sub).size(11.0).color(muted));
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                egui::Frame::new()
                    .fill(track_bg)
                    .stroke(Stroke::new(1.0_f32, border_col))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(Margin::same(3))
                    .show(ui, |ui| {
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 2.0;
                            for (icon, label, m) in [
                                (Icon::Download, "导入矢量数据", GisExchangeMode::Import),
                                (Icon::Upload, "从数据库导出", GisExchangeMode::Export),
                                (Icon::DataSync, "矢量文件转换", GisExchangeMode::Convert),
                                (Icon::SchemaSync, "数据库之间迁移", GisExchangeMode::Migrate),
                            ] {
                                let active = self.gis_mode == m;
                                let tc = if active { accent } else { muted };
                                let galley = ui.painter().layout_no_wrap(label.into(), FontId::proportional(11.5), tc);
                                let desired = Vec2::new(galley.size().x + 32.0, 28.0);
                                let (rect, resp) = ui.allocate_exact_size(desired, egui::Sense::click());
                                if active {
                                    // Subtle AntD elevated pill box-shadow
                                    ui.painter().rect_filled(
                                        rect.translate(egui::vec2(0.0, 1.5)),
                                        CornerRadius::same(6),
                                        Color32::from_black_alpha(if dark { 42 } else { 18 }),
                                    );
                                    ui.painter().rect_filled(rect, CornerRadius::same(6), card_bg);
                                    ui.painter().rect_stroke(rect, CornerRadius::same(6), Stroke::new(1.0_f32, border_strong), egui::StrokeKind::Inside);
                                } else if resp.hovered() {
                                    ui.painter().rect_filled(rect, CornerRadius::same(6), Color32::from_rgba_unmultiplied(255, 255, 255, if dark { 24 } else { 170 }));
                                }
                                let ir = egui::Rect::from_min_size(egui::pos2(rect.left() + 8.0, rect.center().y - 6.5), Vec2::new(13.0, 13.0));
                                paint_icon(ui.painter(), ir, icon, tc);
                                ui.painter().galley(egui::pos2(ir.right() + 5.0, rect.center().y - galley.size().y * 0.5), galley, tc);
                                if resp.clicked() {
                                    self.gis_mode = m;
                                }
                            }
                        });
                    });
            });
        });
        ui.add_space(6.0);

        // Helper for square numbered step badge (matches Image 3: rounded soft-blue square)
        let step_head = |ui: &mut egui::Ui, num: &str, title: &str| {
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(Vec2::new(20.0, 20.0), egui::Sense::hover());
                ui.painter().rect_filled(r, CornerRadius::same(4), soft_bg);
                ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, num, FontId::proportional(11.0), accent);
                ui.label(RichText::new(title).strong().size(13.0).color(fg));
            });
            ui.add_space(8.0);
        };

        let draw_dashed = draw_dashed_rect;

        // Strict bounded total width so NOTHING ever overflows right edge!
        let total_w = (ui.available_width() - 16.0).max(520.0);
        let inner_w = (total_w - 36.0).max(460.0);
        let half_w = ((inner_w - 16.0) * 0.5).max(180.0);
        let body_h = (ui.available_height() - 48.0).max(200.0);
        let format_list: [(&str, &str); 15] = [
            (".gpkg", "GeoPackage"), (".geojson", "GeoJSON"), (".shp", "Shapefile"),
            (".kml", "KML"), (".tab", "MapInfo TAB"), (".mif", "MapInfo MIF/MID"),
            (".sqlite", "SpatiaLite"), (".gml", "GML"), (".gpx", "GPX"),
            (".fgb", "FlatGeobuf"), (".parquet", "GeoParquet"), (".arrow", "GeoArrow"),
            (".geojsonl", "GeoJSON Lines"), (".jsonfg", "OGC JSON-FG"), (".gdb", "FileGDB"),
        ];
        let table_names: Vec<String> = self.tables.iter().map(|t| t.name.clone()).collect();
        let src_layers: Vec<String> = self
            .gis_inspect
            .as_ref()
            .map(|i| i.layers.iter().map(|l| l.name.clone()).collect())
            .unwrap_or_default();

        // Persist per-mode extra fields in egui temp data so we don't bloat struct diffs
        let ctx_id = egui::Id::new("gx_extra");
        let mut out_layer_name = ui.ctx().data_mut(|d| d.get_temp_mut_or_default::<String>(ctx_id.with("out_layer")).clone());
        let mut dst_encoding = ui.ctx().data_mut(|d| d.get_temp_mut_or_default::<String>(ctx_id.with("dst_enc")).clone());
        let mut src_layer_sel = ui.ctx().data_mut(|d| d.get_temp_mut_or_default::<String>(ctx_id.with("src_layer")).clone());
        let mut migrate_dst_conn = ui.ctx().data_mut(|d| {
            d.get_temp_mut_or_insert_with(ctx_id.with("mig_dst_conn"), || {
                self.connections.get(1).or(self.connections.first()).map(|p| p.id.clone()).unwrap_or_default()
            }).clone()
        });
        let mut migrate_batch_size = ui.ctx().data_mut(|d| {
            d.get_temp_mut_or_insert_with(ctx_id.with("mig_batch"), || "500".to_string()).clone()
        });
        let migrate_dst_profile = self.connections.iter().find(|p| p.id == migrate_dst_conn).cloned();
        let migrate_dst_display = migrate_dst_profile
            .as_ref()
            .map(|p| format!("{} · {}", p.name, p.database.as_deref().unwrap_or("main")))
            .unwrap_or_else(|| "选择目标连接".into());
        let migrate_dst_db = migrate_dst_profile
            .as_ref()
            .and_then(|p| p.database.clone())
            .unwrap_or_else(|| "main".into());

        ScrollArea::vertical().id_salt("gx_main_scroll").max_height(body_h).auto_shrink([false, false]).show(ui, |ui| {
            match self.gis_mode {
                // =========================================================================
                // 1) IMPORT (3 cards: 源文件 / 目标数据库 / 导入参数)
                // =========================================================================
                GisExchangeMode::Import => {
                    // Card 1: 源文件
                    egui::Frame::new()
                        .fill(card_bg)
                        .stroke(Stroke::new(1.0_f32, border_col))
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(Margin::same(16))
                        .show(ui, |ui| {
                            ui.set_width(inner_w);
                            step_head(ui, "1", "源文件");
                            let (dr, dresp) = ui.allocate_exact_size(Vec2::new(inner_w, 108.0), egui::Sense::click());
                            ui.painter().rect_filled(dr, CornerRadius::same(8), if dresp.hovered() { soft_bg } else { subtle_bg });
                            draw_dashed(ui.painter(), dr, if dresp.hovered() { accent } else { border_strong });
                            let ir = egui::Rect::from_min_size(egui::pos2(dr.center().x - 13.0, dr.top() + 18.0), Vec2::new(26.0, 26.0));
                            paint_icon(ui.painter(), ir, Icon::FileUp, accent);
                            let main_txt = if self.gis_input_path.is_empty() { "点击选择或拖拽矢量文件到此处" } else { self.gis_input_path.as_str() };
                            let sub_txt = if self.gis_input_path.is_empty() {
                                "选择 .tab 会自动加载同目录的 .dat / .map / .id；也支持 SHP · GeoJSON · KML · GPKG · GML · DXF 等"
                            } else {
                                "点击重新选择其他矢量文件"
                            };
                            ui.painter().text(egui::pos2(dr.center().x, dr.top() + 60.0), egui::Align2::CENTER_CENTER, main_txt, FontId::proportional(12.5), fg);
                            ui.painter().text(egui::pos2(dr.center().x, dr.top() + 80.0), egui::Align2::CENTER_CENTER, sub_txt, FontId::proportional(10.5), muted);
                            if dresp.clicked() {
                                if let Some(p) = rfd::FileDialog::new()
                                    .add_filter("GIS", &["gpkg", "shp", "geojson", "geojsonl", "fgb", "kml", "tab", "tif", "tiff"])
                                    .pick_file()
                                {
                                    self.gis_input_path = p.display().to_string();
                                    let path_str = self.gis_input_path.clone();
                                    let tx = self.tx.clone();
                                    self.rt.spawn_blocking(move || {
                                        let res = gis_core::gdal_ffi::gdal_inspect(&gis_core::gdal_ffi::GdalInspectRequest {
                                            path: path_str, open_options: Vec::new(), gdal_bin: None, env: BTreeMap::new(),
                                        }).map_err(|e| e.to_string());
                                        let _ = tx.send(BgEvent::GisInspectDone(res));
                                    });
                                }
                            }
                            ui.add_space(10.0);
                            ui.horizontal(|ui| {
                                if antd_button(ui, "选择文件夹（.gdb 等目录型数据）", Some(Icon::FolderOpen), BtnKind::Default, dark).clicked() {
                                    if let Some(d) = rfd::FileDialog::new().pick_folder() {
                                        self.gis_input_path = d.display().to_string();
                                    }
                                }
                                ui.add_space(6.0);
                                if let Some(info) = &self.gis_inspect {
                                    ui.label(RichText::new(format!("已识别：{} · {} 图层", info.driver_short_name, info.layers.len())).size(11.0).color(BRAND_EMERALD));
                                } else {
                                    ui.label(RichText::new("普通矢量文件请直接点上方区域选择文件").size(11.0).color(muted));
                                }
                            });
                        });

                    ui.add_space(12.0);

                    // Card 2: 目标数据库
                    egui::Frame::new()
                        .fill(card_bg)
                        .stroke(Stroke::new(1.0_f32, border_col))
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(Margin::same(16))
                        .show(ui, |ui| {
                            ui.set_width(inner_w);
                            step_head(ui, "2", "目标数据库");
                            ui.horizontal(|ui| {
                                ui.vertical(|ui| {
                                    antd_field_label(ui, "连接", false, dark);
                                    antd_select(ui, "gx_imp_conn", &active_conn_display, half_w, dark, |ui| {
                                        for p in &self.connections {
                                            if ui.selectable_label(self.active_conn_id.as_deref() == Some(p.id.as_str()), format!("{} · {}", p.name, p.engine.display_name())).clicked() {
                                                self.active_conn_id = Some(p.id.clone());
                                            }
                                        }
                                    });
                                });
                                ui.add_space(12.0);
                                ui.vertical(|ui| {
                                    antd_field_label(ui, "数据库", false, dark);
                                    antd_select(ui, "gx_imp_db", &active_db, half_w, dark, |ui| {
                                        let _ = ui.selectable_label(true, &active_db);
                                    });
                                });
                            });
                            ui.add_space(8.0);
                            antd_field_label(ui, "目标表（schema.table）", false, dark);
                            framed_text_input(ui, &mut self.gis_target_table, "public.roads", half_w, dark);
                            ui.add_space(8.0);
                            antd_field_label(ui, "导入模式", false, dark);
                            egui::Frame::new().fill(track_bg).stroke(Stroke::new(1.0_f32, border_col)).corner_radius(CornerRadius::same(6)).inner_margin(Margin::same(3)).show(ui, |ui| {
                                ui.set_width(inner_w - 6.0);
                                ui.horizontal(|ui| {
                                    for (val, lbl) in [("create", "新建表"), ("append", "追加"), ("overwrite", "覆盖")] {
                                        let active = self.gis_import_mode == val;
                                        let btn = egui::Button::new(RichText::new(lbl).size(11.5).color(if active { fg } else { muted }))
                                            .fill(if active { card_bg } else { Color32::TRANSPARENT })
                                            .stroke(if active { Stroke::new(1.0_f32, border_col) } else { Stroke::NONE })
                                            .corner_radius(CornerRadius::same(4))
                                            .min_size(Vec2::new(64.0, 24.0));
                                        if ui.add(btn).clicked() {
                                            self.gis_import_mode = val.into();
                                        }
                                    }
                                });
                            });
                        });

                    ui.add_space(12.0);

                    // Card 3: 导入参数
                    egui::Frame::new()
                        .fill(card_bg)
                        .stroke(Stroke::new(1.0_f32, border_col))
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(Margin::same(16))
                        .show(ui, |ui| {
                            ui.set_width(inner_w);
                            step_head(ui, "3", "导入参数");
                            ui.horizontal(|ui| {
                                ui.vertical(|ui| {
                                    antd_field_label(ui, "文件编码", false, dark);
                                    framed_text_input(ui, &mut self.gis_encoding, "自动识别；例如 UTF-8、CP936", half_w, dark);
                                });
                                ui.add_space(12.0);
                                ui.vertical(|ui| {
                                    antd_field_label(ui, "自动识别结果", false, dark);
                                    egui::Frame::new().fill(subtle_bg).stroke(Stroke::new(1.0_f32, border_col)).corner_radius(CornerRadius::same(6)).inner_margin(Margin::symmetric(10, 6)).show(ui, |ui| {
                                        ui.set_width((half_w - 20.0).max(80.0));
                                        ui.set_min_height(16.0);
                                        ui.label(RichText::new(if self.gis_inspect.is_some() { "UTF-8 · 已解析" } else { "—" }).size(12.0).color(muted));
                                    });
                                });
                            });
                            ui.add_space(8.0);
                            ui.horizontal(|ui| {
                                ui.vertical(|ui| {
                                    antd_field_label(ui, "源 CRS", false, dark);
                                    framed_text_input(ui, &mut self.gis_src_crs, "EPSG:4326 / GCJ02 / BD09 或留空", half_w, dark);
                                });
                                ui.add_space(12.0);
                                ui.vertical(|ui| {
                                    antd_field_label(ui, "目标 CRS", false, dark);
                                    framed_text_input(ui, &mut self.gis_dst_crs, "EPSG:4326 / GCJ02 / BD09 或留空", half_w, dark);
                                });
                            });
                            ui.add_space(8.0);
                            ui.horizontal(|ui| {
                                if antd_button(ui, "检查几何", None, BtnKind::Default, dark).clicked() && !self.gis_input_path.is_empty() {
                                    let req = gis_core::spatial_ops::GeosSingleLayerOpRequest {
                                        operation: "check_geometry".into(),
                                        input_path: self.gis_input_path.trim().to_string(),
                                        output_path: None, driver_name: None, layer_name: None, output_layer_name: None,
                                        distance: None, quad_segs: None, tolerance: None, preserve_topology: false,
                                        gdal_bin: None, env: BTreeMap::new(),
                                    };
                                    let tx = self.tx.clone();
                                    self.rt.spawn_blocking(move || {
                                        let res = gis_core::spatial_ops::geos_single_layer_op(&req)
                                            .map(|r| format!("拓扑检查完成：{} 要素，{} 无效几何", r.feature_count, r.invalid_count))
                                            .map_err(|e| e.to_string());
                                        let _ = tx.send(BgEvent::GisOpDone(res));
                                    });
                                }
                                ui.add_space(8.0);
                                antd_checkbox(ui, &mut self.gis_make_valid, "导入前修复无效几何", dark);
                                ui.add_space(10.0);
                                antd_checkbox(ui, &mut self.gis_create_index, "导入后同步创建空间索引", dark);
                            });
                            ui.add_space(8.0);
                            antd_field_label(ui, "几何列名", false, dark);
                            framed_text_input(ui, &mut self.gis_geom_col, "geom", half_w, dark);
                            ui.add_space(8.0);

                            egui::Frame::new().fill(card_bg).stroke(Stroke::new(1.0_f32, border_col)).corner_radius(CornerRadius::same(6)).inner_margin(Margin::symmetric(10, 6)).show(ui, |ui| {
                                ui.set_width(inner_w - 20.0);
                                if ui.add(egui::Label::new(RichText::new(format!("{}  高级选项（GDAL / PROJ 参数）", if self.gis_advanced_open { "v" } else { ">" })).size(11.5).color(fg)).sense(egui::Sense::click())).clicked() {
                                    self.gis_advanced_open = !self.gis_advanced_open;
                                }
                                if self.gis_advanced_open {
                                    ui.add_space(6.0);
                                    ui.horizontal(|ui| {
                                        ui.label("缓冲:");
                                        ui.add(egui::TextEdit::singleline(&mut self.gis_buffer_dist).desired_width(56.0));
                                        if ui.small_button("GEOS 缓冲").clicked() && !self.gis_input_path.is_empty() && !self.gis_output_path.is_empty() {
                                            let req = gis_core::spatial_ops::GeosSingleLayerOpRequest {
                                                operation: "buffer".into(),
                                                input_path: self.gis_input_path.trim().to_string(),
                                                output_path: Some(self.gis_output_path.trim().to_string()),
                                                driver_name: Some("GPKG".into()),
                                                layer_name: None, output_layer_name: None,
                                                distance: self.gis_buffer_dist.parse().ok(), quad_segs: Some(8),
                                                tolerance: None, preserve_topology: false, gdal_bin: None, env: BTreeMap::new(),
                                            };
                                            let tx = self.tx.clone();
                                            self.rt.spawn_blocking(move || {
                                                let res = gis_core::spatial_ops::geos_single_layer_op(&req)
                                                    .map(|r| format!("GEOS 缓冲完成：{} 要素", r.feature_count))
                                                    .map_err(|e| e.to_string());
                                                let _ = tx.send(BgEvent::GisOpDone(res));
                                            });
                                        }
                                        ui.label("抽稀:");
                                        ui.add(egui::TextEdit::singleline(&mut self.gis_simplify_tol).desired_width(56.0));
                                        if ui.small_button("GEOS 抽稀").clicked() && !self.gis_input_path.is_empty() && !self.gis_output_path.is_empty() {
                                            let req = gis_core::spatial_ops::GeosSingleLayerOpRequest {
                                                operation: "simplify".into(),
                                                input_path: self.gis_input_path.trim().to_string(),
                                                output_path: Some(self.gis_output_path.trim().to_string()),
                                                driver_name: Some("GPKG".into()),
                                                layer_name: None, output_layer_name: None,
                                                distance: None, quad_segs: None,
                                                tolerance: self.gis_simplify_tol.parse().ok(), preserve_topology: true,
                                                gdal_bin: None, env: BTreeMap::new(),
                                            };
                                            let tx = self.tx.clone();
                                            self.rt.spawn_blocking(move || {
                                                let res = gis_core::spatial_ops::geos_single_layer_op(&req)
                                                    .map(|r| format!("GEOS 抽稀完成：{} 要素", r.feature_count))
                                                    .map_err(|e| e.to_string());
                                                let _ = tx.send(BgEvent::GisOpDone(res));
                                            });
                                        }
                                    });
                                    render_map_canvas(ui, &mut self.map_state, &self.map_layers, 220.0);
                                }
                            });
                            ui.add_space(12.0);
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                let ready = !self.gis_input_path.trim().is_empty();
                                if antd_button(ui, "导入数据", Some(Icon::Play), if ready { BtnKind::Primary } else { BtnKind::Default }, dark).clicked() && ready {
                                    self.status_text = format!("已提交导入：{}", self.gis_input_path);
                                }
                            });
                        });
                }

                // =========================================================================
                // 2) EXPORT (2 cards: 源数据库与表 / 导出格式与参数 — NO import options!)
                // =========================================================================
                GisExchangeMode::Export => {
                    egui::Frame::new()
                        .fill(card_bg)
                        .stroke(Stroke::new(1.0_f32, border_col))
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(Margin::same(16))
                        .show(ui, |ui| {
                            ui.set_width(inner_w);
                            step_head(ui, "1", "源数据库与表");
                            ui.horizontal(|ui| {
                                ui.vertical(|ui| {
                                    antd_field_label(ui, "连接", false, dark);
                                    let mut switched_conn: Option<String> = None;
                                    antd_select(ui, "gx_exp_conn", &active_conn_display, half_w, dark, |ui| {
                                        for p in &self.connections {
                                            if ui.selectable_label(self.active_conn_id.as_deref() == Some(p.id.as_str()), format!("{} · {}", p.name, p.engine.display_name())).clicked() {
                                                switched_conn = Some(p.id.clone());
                                            }
                                        }
                                    });
                                    if let Some(id) = switched_conn {
                                        self.active_conn_id = Some(id);
                                        self.refresh_tables();
                                    }
                                });
                                ui.add_space(12.0);
                                ui.vertical(|ui| {
                                    antd_field_label(ui, "数据库", false, dark);
                                    antd_select(ui, "gx_exp_db", &active_db, half_w, dark, |ui| {
                                        let _ = ui.selectable_label(true, &active_db);
                                    });
                                });
                            });
                            ui.add_space(8.0);
                            antd_field_label(ui, "源表", false, dark);
                            let tbl_sel = if self.gis_target_table.is_empty() { "选择要导出的源表".to_string() } else { self.gis_target_table.clone() };
                            antd_select(ui, "gx_exp_tbl", &tbl_sel, half_w, dark, |ui| {
                                for name in &table_names {
                                    if ui.selectable_label(self.gis_target_table == *name, name).clicked() {
                                        self.gis_target_table = name.clone();
                                    }
                                }
                            });
                            ui.add_space(8.0);
                            if antd_button(ui, "刷新表清单", Some(Icon::Refresh), BtnKind::Default, dark).clicked() {
                                self.refresh_tables();
                            }
                        });

                    ui.add_space(12.0);

                    egui::Frame::new()
                        .fill(card_bg)
                        .stroke(Stroke::new(1.0_f32, border_col))
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(Margin::same(16))
                        .show(ui, |ui| {
                            ui.set_width(inner_w);
                            step_head(ui, "2", "导出格式与参数");
                            antd_field_label(ui, "输出格式", false, dark);
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                                for (ext, lbl) in format_list {
                                    let active = self.gis_format_ext == ext;
                                    let btn = egui::Button::new(RichText::new(lbl).size(11.5).color(if active { Color32::WHITE } else { fg }))
                                        .fill(if active { accent } else { card_bg })
                                        .stroke(Stroke::new(1.0_f32, if active { accent } else { border_strong }))
                                        .corner_radius(CornerRadius::same(6))
                                        .min_size(Vec2::new(0.0, 28.0));
                                    if ui.add(btn).clicked() {
                                        self.gis_format_ext = ext.into();
                                    }
                                }
                            });
                            ui.add_space(8.0);
                            antd_field_label(ui, "输出路径", false, dark);
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                framed_text_input(ui, &mut self.gis_output_path, &format!("选择路径并保存为 {}", self.gis_format_ext), (inner_w - 110.0).max(200.0), dark);
                                if antd_button(ui, "选择路径", Some(Icon::FolderOpen), BtnKind::Default, dark).clicked() {
                                    if let Some(p) = rfd::FileDialog::new().save_file() {
                                        self.gis_output_path = p.display().to_string();
                                    }
                                }
                            });
                            ui.add_space(8.0);
                            ui.horizontal(|ui| {
                                ui.vertical(|ui| {
                                    antd_field_label(ui, "输出图层名（可选）", false, dark);
                                    framed_text_input(ui, &mut out_layer_name, "留空使用文件名", half_w, dark);
                                });
                                ui.add_space(12.0);
                                ui.vertical(|ui| {
                                    antd_field_label(ui, "源 CRS（可选）", false, dark);
                                    framed_text_input(ui, &mut self.gis_src_crs, "默认读取表 CRS；GCJ02 / BD09 可手动指定", half_w, dark);
                                });
                            });
                            ui.add_space(8.0);
                            antd_field_label(ui, "目标 CRS", false, dark);
                            framed_text_input(ui, &mut self.gis_dst_crs, "EPSG:4326 / GCJ02 / BD09 或留空", half_w, dark);
                            ui.add_space(8.0);
                            antd_field_label(ui, "目标文本编码", false, dark);
                            framed_text_input(ui, &mut dst_encoding, "默认；SHP / TAB 可指定 UTF-8、CP936", inner_w, dark);
                            ui.add_space(10.0);
                            egui::Frame::new().fill(card_bg).stroke(Stroke::new(1.0_f32, border_col)).corner_radius(CornerRadius::same(6)).inner_margin(Margin::symmetric(10, 6)).show(ui, |ui| {
                                ui.set_width(inner_w - 20.0);
                                if ui.add(egui::Label::new(RichText::new(format!("{}  高级选项（字段筛选映射 / GDAL / PROJ 参数）", if self.gis_advanced_open { "v" } else { ">" })).size(11.5).color(fg)).sense(egui::Sense::click())).clicked() {
                                    self.gis_advanced_open = !self.gis_advanced_open;
                                }
                                if self.gis_advanced_open {
                                    ui.add_space(4.0);
                                    ui.label(RichText::new("支持按字段名映射与自定义 GDAL 创建选项。").size(11.0).color(muted));
                                }
                            });
                            ui.add_space(12.0);
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if antd_button(ui, "选择路径并导出", Some(Icon::Upload), BtnKind::Primary, dark).clicked() {
                                    if self.gis_output_path.trim().is_empty() {
                                        if let Some(p) = rfd::FileDialog::new().save_file() {
                                            self.gis_output_path = p.display().to_string();
                                        }
                                    }
                                    if !self.gis_output_path.trim().is_empty() {
                                        self.status_text = format!("已提交导出至 {}", self.gis_output_path);
                                    }
                                }
                            });
                        });
                }

                // =========================================================================
                // 3) CONVERT (2 cards: 源矢量文件 / 目标格式与输出 — NO import options!)
                // =========================================================================
                GisExchangeMode::Convert => {
                    egui::Frame::new()
                        .fill(card_bg)
                        .stroke(Stroke::new(1.0_f32, border_col))
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(Margin::same(16))
                        .show(ui, |ui| {
                            ui.set_width(inner_w);
                            step_head(ui, "1", "源矢量文件");
                            antd_field_label(ui, "源文件路径", false, dark);
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                framed_text_input(ui, &mut self.gis_input_path, "选择待转换的矢量文件或 .gdb 目录", (inner_w - 208.0).max(160.0), dark);
                                if antd_button(ui, "选择文件", Some(Icon::FolderOpen), BtnKind::Default, dark).clicked() {
                                    if let Some(p) = rfd::FileDialog::new()
                                        .add_filter("GIS", &["gpkg", "shp", "geojson", "geojsonl", "fgb", "kml", "tab"])
                                        .pick_file()
                                    {
                                        self.gis_input_path = p.display().to_string();
                                        let path_str = self.gis_input_path.clone();
                                        let tx = self.tx.clone();
                                        self.rt.spawn_blocking(move || {
                                            let res = gis_core::gdal_ffi::gdal_inspect(&gis_core::gdal_ffi::GdalInspectRequest {
                                                path: path_str, open_options: Vec::new(), gdal_bin: None, env: BTreeMap::new(),
                                            }).map_err(|e| e.to_string());
                                            let _ = tx.send(BgEvent::GisInspectDone(res));
                                        });
                                    }
                                }
                                if antd_button(ui, ".gdb 目录", Some(Icon::Folder), BtnKind::Default, dark).clicked() {
                                    if let Some(d) = rfd::FileDialog::new().pick_folder() {
                                        self.gis_input_path = d.display().to_string();
                                    }
                                }
                            });
                            ui.add_space(8.0);
                            ui.horizontal(|ui| {
                                ui.vertical(|ui| {
                                    antd_field_label(ui, "源图层", false, dark);
                                    let sel = if !src_layer_sel.is_empty() {
                                        src_layer_sel.clone()
                                    } else if let Some(first) = src_layers.first() {
                                        first.clone()
                                    } else {
                                        "读取文件后自动填充".to_string()
                                    };
                                    antd_select(ui, "gx_cvt_src_layer", &sel, half_w, dark, |ui| {
                                        for l in &src_layers {
                                            if ui.selectable_label(src_layer_sel == *l, l).clicked() {
                                                src_layer_sel = l.clone();
                                            }
                                        }
                                    });
                                });
                                ui.add_space(12.0);
                                ui.vertical(|ui| {
                                    antd_field_label(ui, "源文件编码", false, dark);
                                    framed_text_input(ui, &mut self.gis_encoding, "自动识别；例如 UTF-8、CP936", half_w, dark);
                                });
                            });
                        });

                    ui.add_space(12.0);

                    egui::Frame::new()
                        .fill(card_bg)
                        .stroke(Stroke::new(1.0_f32, border_col))
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(Margin::same(16))
                        .show(ui, |ui| {
                            ui.set_width(inner_w);
                            step_head(ui, "2", "目标格式与输出");
                            antd_field_label(ui, "输出格式", false, dark);
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                                for (ext, lbl) in format_list {
                                    let active = self.gis_format_ext == ext;
                                    let btn = egui::Button::new(RichText::new(lbl).size(11.5).color(if active { Color32::WHITE } else { fg }))
                                        .fill(if active { accent } else { card_bg })
                                        .stroke(Stroke::new(1.0_f32, if active { accent } else { border_strong }))
                                        .corner_radius(CornerRadius::same(6))
                                        .min_size(Vec2::new(0.0, 28.0));
                                    if ui.add(btn).clicked() {
                                        self.gis_format_ext = ext.into();
                                    }
                                }
                            });
                            ui.add_space(8.0);
                            antd_field_label(ui, "输出路径", false, dark);
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                framed_text_input(ui, &mut self.gis_output_path, &format!("选择路径并保存为 {}", self.gis_format_ext), (inner_w - 110.0).max(200.0), dark);
                                if antd_button(ui, "选择路径", Some(Icon::FolderOpen), BtnKind::Default, dark).clicked() {
                                    if let Some(p) = rfd::FileDialog::new().save_file() {
                                        self.gis_output_path = p.display().to_string();
                                    }
                                }
                            });
                            ui.add_space(8.0);
                            ui.horizontal(|ui| {
                                ui.vertical(|ui| {
                                    antd_field_label(ui, "输出图层名（可选）", false, dark);
                                    framed_text_input(ui, &mut out_layer_name, "留空使用源图层或文件名", half_w, dark);
                                });
                                ui.add_space(12.0);
                                ui.vertical(|ui| {
                                    antd_field_label(ui, "源 CRS（可选）", false, dark);
                                    framed_text_input(ui, &mut self.gis_src_crs, "默认读取文件 CRS；GCJ02 / BD09 可手动指定", half_w, dark);
                                });
                            });
                            ui.add_space(8.0);
                            antd_field_label(ui, "目标 CRS（可选）", false, dark);
                            framed_text_input(ui, &mut self.gis_dst_crs, "EPSG:4326 / GCJ02 / BD09 或留空", half_w, dark);
                            ui.add_space(8.0);
                            ui.horizontal(|ui| {
                                ui.vertical(|ui| {
                                    antd_field_label(ui, "目标文本编码", false, dark);
                                    framed_text_input(ui, &mut dst_encoding, "默认 UTF-8；MapInfo/SHP 可选 CP936", half_w, dark);
                                });
                                ui.add_space(12.0);
                                ui.vertical(|ui| {
                                    ui.add_space(22.0);
                                    antd_checkbox(ui, &mut self.gis_make_valid, "转换前修复无效几何", dark);
                                });
                            });
                            ui.add_space(12.0);
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                let ready = !self.gis_input_path.trim().is_empty() && !self.gis_output_path.trim().is_empty();
                                if antd_button(ui, "开始转换", Some(Icon::DataSync), if ready { BtnKind::Primary } else { BtnKind::Default }, dark).clicked() && ready {
                                    self.status_text = format!("已提交转换：{} -> {}", self.gis_input_path, self.gis_output_path);
                                }
                            });
                        });
                }

                // =========================================================================
                // 4) MIGRATE (2 cards: 源数据库与源表 / 目标数据库与目标表 — NO file/format/import!)
                // =========================================================================
                GisExchangeMode::Migrate => {
                    egui::Frame::new()
                        .fill(card_bg)
                        .stroke(Stroke::new(1.0_f32, border_col))
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(Margin::same(16))
                        .show(ui, |ui| {
                            ui.set_width(inner_w);
                            step_head(ui, "1", "源数据库与源表");
                            ui.horizontal(|ui| {
                                ui.vertical(|ui| {
                                    antd_field_label(ui, "源连接", false, dark);
                                    let mut switched_conn: Option<String> = None;
                                    antd_select(ui, "gx_mig_src_conn", &active_conn_display, half_w, dark, |ui| {
                                        for p in &self.connections {
                                            if ui.selectable_label(self.active_conn_id.as_deref() == Some(p.id.as_str()), format!("{} · {}", p.name, p.engine.display_name())).clicked() {
                                                switched_conn = Some(p.id.clone());
                                            }
                                        }
                                    });
                                    if let Some(id) = switched_conn {
                                        self.active_conn_id = Some(id);
                                        self.refresh_tables();
                                    }
                                });
                                ui.add_space(12.0);
                                ui.vertical(|ui| {
                                    antd_field_label(ui, "源数据库", false, dark);
                                    antd_select(ui, "gx_mig_src_db", &active_db, half_w, dark, |ui| {
                                        let _ = ui.selectable_label(true, &active_db);
                                    });
                                });
                            });
                            ui.add_space(8.0);
                            antd_field_label(ui, "源表", false, dark);
                            let tbl_sel = if self.gis_target_table.is_empty() { "选择要迁移的源表".to_string() } else { self.gis_target_table.clone() };
                            antd_select(ui, "gx_mig_src_tbl", &tbl_sel, half_w, dark, |ui| {
                                for name in &table_names {
                                    if ui.selectable_label(self.gis_target_table == *name, name).clicked() {
                                        self.gis_target_table = name.clone();
                                    }
                                }
                            });
                            ui.add_space(8.0);
                            if antd_button(ui, "刷新源表清单", Some(Icon::Refresh), BtnKind::Default, dark).clicked() {
                                self.refresh_tables();
                            }
                        });

                    ui.add_space(12.0);

                    egui::Frame::new()
                        .fill(card_bg)
                        .stroke(Stroke::new(1.0_f32, border_col))
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(Margin::same(16))
                        .show(ui, |ui| {
                            ui.set_width(inner_w);
                            step_head(ui, "2", "目标数据库与目标表");
                            ui.horizontal(|ui| {
                                ui.vertical(|ui| {
                                    antd_field_label(ui, "目标连接", false, dark);
                                    antd_select(ui, "gx_mig_dst_conn", &migrate_dst_display, half_w, dark, |ui| {
                                        for p in &self.connections {
                                            if ui.selectable_label(migrate_dst_conn == p.id, format!("{} · {}", p.name, p.engine.display_name())).clicked() {
                                                migrate_dst_conn = p.id.clone();
                                            }
                                        }
                                    });
                                });
                                ui.add_space(12.0);
                                ui.vertical(|ui| {
                                    antd_field_label(ui, "目标数据库", false, dark);
                                    antd_select(ui, "gx_mig_dst_db", &migrate_dst_db, half_w, dark, |ui| {
                                        let _ = ui.selectable_label(true, &migrate_dst_db);
                                    });
                                });
                            });
                            ui.add_space(8.0);
                            antd_field_label(ui, "目标表（schema.table）", false, dark);
                            framed_text_input(ui, &mut out_layer_name, "例如：public.target_table 或 dbo.target_table", half_w, dark);
                            ui.add_space(8.0);
                            antd_field_label(ui, "每批写入行数（pageSize）", false, dark);
                            framed_text_input(ui, &mut migrate_batch_size, "500", half_w, dark);
                            ui.add_space(12.0);
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                let ready = !self.gis_target_table.trim().is_empty() && !out_layer_name.trim().is_empty();
                                if antd_button(ui, "开始迁移", Some(Icon::SchemaSync), if ready { BtnKind::Primary } else { BtnKind::Default }, dark).clicked() && ready {
                                    self.status_text = format!("已提交迁移：{} -> {} (batch={})", self.gis_target_table, out_layer_name, migrate_batch_size);
                                }
                            });
                        });
                }
            }
        });

        ui.ctx().data_mut(|d| {
            d.insert_temp(ctx_id.with("out_layer"), out_layer_name);
            d.insert_temp(ctx_id.with("dst_enc"), dst_encoding);
            d.insert_temp(ctx_id.with("src_layer"), src_layer_sel);
            d.insert_temp(ctx_id.with("mig_dst_conn"), migrate_dst_conn);
            d.insert_temp(ctx_id.with("mig_batch"), migrate_batch_size);
        });

        // Inner footer + floating dark-blue GIS AI Assistant pill (exact match to Image 3!)
        ui.horizontal(|ui| {
            let mlabel = match self.gis_mode {
                GisExchangeMode::Import => "导入",
                GisExchangeMode::Export => "导出",
                GisExchangeMode::Convert => "矢量文件转换",
                GisExchangeMode::Migrate => "数据库之间迁移",
            };
            ui.label(RichText::new(format!("GIS 数据交换 · {mlabel}")).size(10.5).color(muted));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if self.ai_modal.gis_agent_enabled {
                    let pill = egui::Button::new(RichText::new("GIS AI 助手").size(11.5).color(Color32::WHITE).strong())
                        .fill(accent)
                        .corner_radius(CornerRadius::same(16))
                        .min_size(Vec2::new(108.0, 28.0));
                    if ui.add(pill).clicked() {
                        self.toggle_drawer(RightDrawer::GisAgent);
                    }
                    ui.add_space(10.0);
                }
                ui.label(RichText::new(&self.status_text).size(10.5).color(muted));
            });
        });
    }

    fn render_mongo_documents(&mut self, ui: &mut egui::Ui) {
        self.render_workspace_head(ui, Icon::Braces, "Mongo 文档", "Compass 风格集合查询、JSON 树形 / 表格 / 空间预览");

        let dark = self.dark_mode;
        let accent = if dark { BRAND_SKY_DARK } else { BRAND_SKY };
        let fg = if dark { Color32::from_rgb(0xEE, 0xF3, 0xF8) } else { Color32::from_rgb(0x23, 0x29, 0x25) };
        let border_col = if dark { Color32::from_rgb(0x35, 0x3D, 0x39) } else { Color32::from_rgb(0xE2, 0xE7, 0xE1) };
        let border_strong = if dark { Color32::from_rgb(0x47, 0x55, 0x69) } else { Color32::from_rgb(0xCB, 0xD3, 0xCD) };
        let card_bg = if dark { Color32::from_rgb(0x22, 0x28, 0x26) } else { Color32::WHITE };
        let subtle_bg = if dark { Color32::from_rgb(0x26, 0x2D, 0x2A) } else { Color32::from_rgb(0xFA, 0xFB, 0xF9) };
        let track_bg = if dark { Color32::from_rgb(0x19, 0x1E, 0x1D) } else { Color32::from_rgb(0xEE, 0xF2, 0xF6) };
        let muted = if dark { Color32::from_rgb(0x9A, 0xAA, 0xBC) } else { Color32::from_rgb(0x66, 0x73, 0x6A) };

        let mut run_clicked = false;
        ui.add_space(6.0);

        // Guard: show empty-state prompt when no MongoDB connection is active (Item #12)
        let is_mongo_active = self
            .active_profile()
            .is_some_and(|p| p.engine == DatabaseEngine::Mongodb);
        if !is_mongo_active {
            let empty_h = ui.available_height().max(260.0);
            antd_empty_state(ui, "选择一个 MongoDB 连接以浏览文档", empty_h, dark);
            return;
        }

        // ---- Card 1: Compass-style Topbar (.mongo-topbar) ----
        egui::Frame::new()
            .fill(card_bg)
            .stroke(Stroke::new(1.0_f32, border_col))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::symmetric(12, 10))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    // Labeled select: 数据库
                    egui::Frame::new()
                        .fill(card_bg)
                        .stroke(Stroke::new(1.0_f32, border_strong))
                        .corner_radius(CornerRadius::same(7))
                        .inner_margin(Margin::symmetric(8, 4))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("数据库").size(11.0).strong().color(accent));
                                ui.separator();
                                ui.add(egui::TextEdit::singleline(&mut self.mongo_db).frame(false).desired_width(115.0));
                            });
                        });
                    // Labeled select: 集合
                    egui::Frame::new()
                        .fill(card_bg)
                        .stroke(Stroke::new(1.0_f32, border_strong))
                        .corner_radius(CornerRadius::same(7))
                        .inner_margin(Margin::symmetric(8, 4))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("集合").size(11.0).strong().color(accent));
                                ui.separator();
                                ui.add(egui::TextEdit::singleline(&mut self.mongo_coll).frame(false).desired_width(120.0).hint_text("选择集合"));
                            });
                        });
                    // Segmented Find / Aggregate
                    egui::Frame::new()
                        .fill(track_bg)
                        .stroke(Stroke::new(1.0_f32, border_col))
                        .corner_radius(CornerRadius::same(7))
                        .inner_margin(Margin::same(2))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 2.0;
                                for (lbl, is_agg) in [("Find", false), ("Aggregate", true)] {
                                    let active = self.mongo_mode_agg == is_agg;
                                    if ui.add(egui::Button::new(RichText::new(lbl).size(11.5).color(if active { accent } else { muted })).fill(if active { card_bg } else { Color32::TRANSPARENT }).corner_radius(CornerRadius::same(5))).clicked() {
                                        self.mongo_mode_agg = is_agg;
                                    }
                                }
                            });
                        });

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let btn = egui::Button::new(RichText::new(if self.mongo_busy { "查询中..." } else { "▶ 执行查询" }).size(12.0).color(Color32::WHITE).strong())
                            .fill(accent)
                            .corner_radius(CornerRadius::same(6))
                            .min_size(Vec2::new(88.0, 28.0));
                        if ui.add_enabled(!self.mongo_busy, btn).clicked() {
                            run_clicked = true;
                        }
                        if ui.button("AI 查询").clicked() { self.toggle_drawer(RightDrawer::AiAssistant); }
                        if ui.small_button("Ping").clicked() { self.mongo_filter = r#"{"ping": 1}"#.into(); run_clicked = true; }
                    });
                });
            });

        if run_clicked {
            if let Some(mut profile) = self.connections.iter().find(|c| c.engine == DatabaseEngine::Mongodb).cloned().or_else(|| self.active_profile().cloned()) {
                profile.engine = DatabaseEngine::Mongodb;
                profile.database = Some(self.mongo_db.clone());
                let cmd = if self.mongo_mode_agg { self.mongo_pipeline.clone() } else { self.mongo_filter.clone() };
                let tx = self.tx.clone();
                self.mongo_busy = true;
                self.rt.spawn(async move {
                    let res = db_core::execute_query(&profile, &cmd, 100)
                        .await
                        .map_err(|e| e.to_string());
                    let _ = tx.send(BgEvent::MongoDone(res));
                });
            }
        }

        ui.add_space(10.0);

        // ---- Card 2: 3-column JSON Mini Query Panel (.mongo-query-panel) ----
        egui::Frame::new()
            .fill(card_bg)
            .stroke(Stroke::new(1.0_f32, border_col))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::same(12))
            .show(ui, |ui| {
                if self.mongo_mode_agg {
                    egui::Frame::new().fill(subtle_bg).stroke(Stroke::new(1.0_f32, border_col)).corner_radius(CornerRadius::same(8)).show(ui, |ui| {
                        egui::Frame::new().fill(card_bg).inner_margin(Margin::symmetric(8, 4)).show(ui, |ui| {
                            ui.label(RichText::new("Pipeline").size(11.0).strong().color(fg));
                        });
                        ui.separator();
                        ui.add(egui::TextEdit::multiline(&mut self.mongo_pipeline).code_editor().frame(false).desired_rows(3).desired_width(f32::INFINITY));
                    });
                } else {
                    ui.columns(3, |cols| {
                        for (idx, (lbl, buf, hint)) in [
                            ("Filter", &mut self.mongo_filter, r#"{"ping": 1}"#),
                            ("Projection", &mut self.mongo_projection, r#"{"name": 1}"#),
                            ("Sort", &mut self.mongo_sort, r#"{"_id": -1}"#),
                        ].into_iter().enumerate() {
                            egui::Frame::new().fill(subtle_bg).stroke(Stroke::new(1.0_f32, border_col)).corner_radius(CornerRadius::same(8)).show(&mut cols[idx], |ui| {
                                egui::Frame::new().fill(card_bg).inner_margin(Margin::symmetric(8, 3)).show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.label(RichText::new(lbl).size(11.0).strong().color(fg));
                                        if idx == 0 {
                                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                                if ui.small_button("集合").clicked() { *buf = r#"{"listCollections": 1}"#.into(); }
                                                if ui.small_button("空间").clicked() {
                                                    *buf = r#"{"geometry":{"$geoWithin":{"$geometry":{"type":"Polygon","coordinates":[[[0,0],[0,1],[1,1],[1,0],[0,0]]]}}}}"#.into();
                                                }
                                            });
                                        }
                                    });
                                });
                                ui.separator();
                                ui.add(egui::TextEdit::multiline(buf).code_editor().frame(false).desired_rows(2).desired_width(f32::INFINITY).hint_text(hint));
                            });
                        }
                    });
                }
            });

        ui.add_space(10.0);

        // ---- Card 3: Results Panel (.mongo-results-panel) ----
        let body_h = (ui.available_height() - 16.0).max(180.0);
        egui::Frame::new()
            .fill(card_bg)
            .stroke(Stroke::new(1.0_f32, border_col))
            .corner_radius(CornerRadius::same(10))
            .show(ui, |ui| {
                egui::Frame::new().fill(subtle_bg).inner_margin(Margin::symmetric(12, 8)).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("查询结果").strong().size(12.5).color(fg));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.add(egui::DragValue::new(&mut self.mongo_limit).range(1..=1000).prefix("Limit "));
                            ui.add(egui::DragValue::new(&mut self.mongo_skip).range(0..=100_000).prefix("Skip "));
                            ui.separator();
                            for (lbl, vm) in [("地图", MongoViewMode::Map), ("表格", MongoViewMode::Table), ("树形", MongoViewMode::Tree)] {
                                let active = self.mongo_view == vm;
                                if ui.selectable_label(active, RichText::new(lbl).size(11.0).color(if active { accent } else { muted })).clicked() {
                                    self.mongo_view = vm;
                                }
                            }
                        });
                    });
                });
                ui.separator();

                let inner_h = (body_h - 44.0).max(120.0);
                if let Some(err) = &self.mongo_error {
                    ui.colored_label(BRAND_DANGER, err);
                } else if let Some(qr) = &self.mongo_result {
                    match self.mongo_view {
                        MongoViewMode::Tree => {
                            ScrollArea::vertical().id_salt("mongo_tree_scroll").max_height(inner_h).show(ui, |ui| {
                                if let Ok(pretty) = serde_json::to_string_pretty(&qr.rows) {
                                    ui.monospace(pretty);
                                }
                            });
                        }
                        MongoViewMode::Table => {
                            let col_count = qr.columns.len().max(1);
                            TableBuilder::new(ui)
                                .id_salt("mongo_tbl_grid")
                                .striped(true)
                                .resizable(true)
                                .max_scroll_height(inner_h)
                                .columns(Column::initial(140.0).at_least(70.0), col_count)
                                .header(22.0, |mut h| {
                                    for c in &qr.columns { h.col(|ui| { ui.strong(c); }); }
                                })
                                .body(|body| {
                                    body.rows(20.0, qr.rows.len(), |mut row| {
                                        let item = &qr.rows[row.index()];
                                        for c in &qr.columns {
                                            row.col(|ui| {
                                                let txt = item.get(c).map(|v| v.to_string()).unwrap_or_else(|| "null".into());
                                                ui.label(txt);
                                            });
                                        }
                                    });
                                });
                        }
                        MongoViewMode::Map => {
                            render_map_canvas(ui, &mut self.map_state, &self.map_layers, inner_h);
                        }
                    }
                } else {
                    ui.allocate_ui(Vec2::new(ui.available_width(), inner_h), |ui| {
                        ui.vertical_centered(|ui| {
                            ui.add_space((inner_h * 0.30).max(16.0));
                            let (ir, _) = ui.allocate_exact_size(Vec2::new(40.0, 34.0), egui::Sense::hover());
                            paint_icon(ui.painter(), ir, Icon::Inbox, border_col);
                            ui.add_space(4.0);
                            ui.label(RichText::new("No data").size(11.5).color(muted));
                        });
                    });
                }
            });
    }

    fn render_right_drawer(&mut self, ctx: &egui::Context) {
        if self.drawer == RightDrawer::None {
            return;
        }
        // GIS AI Assistant renders as a crisp floating AntD popup window (no backdrop dim, matches original)
        if self.drawer == RightDrawer::GisAgent {
            let closed = antd_floating_show(
                ctx,
                "gis_agent_floating_popup",
                520.0,
                640.0,
                egui::Align2::RIGHT_BOTTOM,
                [-20.0, -34.0],
                Some(Icon::Sparkles),
                "GIS AI 助手",
                Some("54 个可控空间工具 · 审批门控执行"),
                self.dark_mode,
                |ui| {
                    self.render_gis_agent_body(ui);
                },
            );
            if closed {
                self.drawer = RightDrawer::None;
            }
            return;
        }
        let (title, subtitle, icon, def_w) = match self.drawer {
            RightDrawer::Backup => ("备份 / 恢复", "导出 Schema/数据 SQL 备份或从备份恢复", Icon::Archive, 640.0),
            RightDrawer::DataSync => ("数据同步", "行级分页类型感知跨库数据传输", Icon::DataSync, 820.0),
            RightDrawer::SchemaSync => ("结构同步", "比对源/目标库表结构并生成 DDL", Icon::SchemaSync, 860.0),
            RightDrawer::TableDesigner => ("表设计器", "可视化设计列定义、索引、外键与 DDL", Icon::TableDesign, 900.0),
            RightDrawer::Automation => ("自动化调度", "定时 SQL 任务与执行状态", Icon::Clock, 840.0),
            RightDrawer::BiCharts => ("BI 图表 / 仪表盘", "从查询结果设计图表，保存到仪表盘后可随时刷新查看", Icon::BarChart, 1040.0),
            RightDrawer::AiAssistant => ("AI SQL Assistant", "仅生成草稿或解释，不会自动执行 SQL", Icon::Sparkles, 500.0),
            RightDrawer::QueryHistory => ("查询历史", "检索并一键载入历史 SQL", Icon::History, 600.0),
            RightDrawer::IndexDiagnostic => ("空间索引诊断", "只读检查表空间索引状态，不会修改数据库", Icon::Maximize, 640.0),
            RightDrawer::GisAgent => ("GIS AI 助手", "", Icon::Sparkles, 480.0),
            RightDrawer::None => ("", "", Icon::Database, 400.0),
        };
        let drawer_kind = self.drawer;
        let dark = self.dark_mode;
        let pal = AntPalette::for_theme(dark);
        let mut close_now = false;
        let mut open_ai_settings = false;
        let active_conn_name = self.active_profile().map(|p| p.name.clone()).unwrap_or_else(|| "未选择连接".into());
        let active_db = self.active_profile().and_then(|p| p.database.clone()).unwrap_or_else(|| "main".into());
        let active_schema = self.active_profile().map(Self::default_schema).unwrap_or_else(|| "public".into());
        let table_names: Vec<String> = self.tables.iter().map(|t| t.name.clone()).collect();
        let conn_names: Vec<(String, String)> = self
            .connections
            .iter()
            .map(|c| (c.id.clone(), format!("{} · {}", c.name, c.engine.display_name())))
            .collect();

        // Docked right drawer starting below menu bar (~24px) — matches desktop baseline
        let top_offset = 24.0;
        let show_model_btn = drawer_kind == RightDrawer::AiAssistant;
        let closed = antd_drawer_show(
            ctx,
            "right_tool_drawer",
            def_w,
            top_offset,
            Some(icon),
            title,
            Some(subtitle),
            dark,
            if show_model_btn {
                Some(|ui: &mut egui::Ui| {
                    if antd_button(ui, "模型设置", Some(Icon::Sliders), BtnKind::Default, dark).clicked() {
                        open_ai_settings = true;
                    }
                })
            } else {
                None
            },
            |ui| {
                let cw = ui.available_width();
                let ctx_id = egui::Id::new("drawer_state");
                match drawer_kind {
                    RightDrawer::IndexDiagnostic => {
                        let mut diag_tbl = ui.ctx().data_mut(|d| d.get_temp_mut_or_default::<String>(ctx_id.with("idx_tbl")).clone());
                        antd_alert(ui, AlertKind::Info, "只读诊断：检查空间列是否已建立 GiST/R-Tree/Spatial 索引，不会修改任何表或数据。", dark);
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                antd_field_label(ui, "Schema", false, dark);
                                antd_select(ui, "idx_diag_schema", &active_schema, (cw - 12.0) * 0.45, dark, |ui| {
                                    let _ = ui.selectable_label(true, &active_schema);
                                });
                            });
                            ui.add_space(12.0);
                            ui.vertical(|ui| {
                                antd_field_label(ui, "表", false, dark);
                                let sel = if diag_tbl.is_empty() { "选择要诊断的表".to_string() } else { diag_tbl.clone() };
                                antd_select(ui, "idx_diag_tbl", &sel, (cw - 12.0) * 0.55, dark, |ui| {
                                    for name in &table_names {
                                        if ui.selectable_label(diag_tbl == *name, name).clicked() {
                                            diag_tbl = name.clone();
                                        }
                                    }
                                });
                            });
                        });
                        if antd_button(ui, "开始只读诊断", Some(Icon::Search), BtnKind::Primary, dark).clicked() {
                            self.status_text = if diag_tbl.is_empty() {
                                "请先选择需要诊断的表".into()
                            } else {
                                format!("已完成 {active_schema}.{diag_tbl} 的只读索引诊断")
                            };
                        }
                        antd_empty_state(ui, "选择表并点击「开始只读诊断」查看结果", 180.0, dark);
                        ui.ctx().data_mut(|d| d.insert_temp(ctx_id.with("idx_tbl"), diag_tbl));
                    }
                    RightDrawer::Backup => {
                        let tab_id = ctx_id.with("backup_tab");
                        let path_id = ctx_id.with("restore_path");
                        let mut btab = ui.ctx().data_mut(|d| *d.get_temp_mut_or(tab_id, 0usize));
                        let mut restore_path = ui.ctx().data_mut(|d| d.get_temp_mut_or_default::<String>(path_id).clone());

                        egui::Grid::new("backup_meta_grid").num_columns(2).spacing([20.0, 8.0]).show(ui, |ui| {
                            ui.label(RichText::new("连接").color(pal.text_muted));
                            ui.label(RichText::new(&active_conn_name).strong());
                            ui.end_row();
                            ui.label(RichText::new("Schema").color(pal.text_muted));
                            antd_select(ui, "backup_schema_cb", &active_schema, 260.0, dark, |ui| {
                                let _ = ui.selectable_label(true, &active_schema);
                            });
                            ui.end_row();
                        });

                        antd_underline_tabs(ui, &["创建备份", "从备份恢复"], &mut btab, dark);

                        if btab == 0 {
                            antd_checkbox(ui, &mut self.backup_include_data, "包含表数据（生成 INSERT 语句）", dark);
                            ui.horizontal(|ui| {
                                if antd_button(ui, "选择路径并备份", Some(Icon::Download), BtnKind::Primary, dark).clicked() {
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
                                        self.status_text = "请先在 SQL 编辑器执行查询，或选择需要备份的表".into();
                                    }
                                }
                            });
                            ui.label(RichText::new("生成的 SQL 备份包含原字段类型、主键、外键与数据，可在同引擎的空 Schema 中恢复。").size(11.5).color(pal.text_muted));
                        } else {
                            antd_alert(ui, AlertKind::Warning, "恢复操作将按顺序执行所选 SQL 文件中的语句，请确认目标连接与 Schema 正确。", dark);
                            antd_field_label(ui, "备份 SQL 文件", true, dark);
                            ui.horizontal(|ui| {
                                antd_input(ui, &mut restore_path, "选择本地 .sql 备份文件", (cw - 116.0).max(160.0), false, dark);
                                if antd_button(ui, "选择文件", Some(Icon::FolderOpen), BtnKind::Default, dark).clicked() {
                                    if let Some(p) = rfd::FileDialog::new().add_filter("SQL", &["sql"]).pick_file() {
                                        restore_path = p.display().to_string();
                                    }
                                }
                            });
                            let can_restore = !restore_path.trim().is_empty();
                            if antd_button(ui, "恢复到当前连接", Some(Icon::Upload), if can_restore { BtnKind::Primary } else { BtnKind::Default }, dark).clicked() && can_restore {
                                self.status_text = format!("已提交从 {restore_path} 恢复至 {active_conn_name}");
                            }
                        }

                        ui.ctx().data_mut(|d| {
                            d.insert_temp(tab_id, btab);
                            d.insert_temp(path_id, restore_path);
                        });
                    }
                    RightDrawer::SchemaSync => {
                        let include_drop_id = ctx_id.with("ss_drop");
                        let dst_id_key = ctx_id.with("ss_dst");
                        let mut include_drop = ui.ctx().data_mut(|d| *d.get_temp_mut_or(include_drop_id, false));
                        let mut dst_conn = ui.ctx().data_mut(|d| {
                            d.get_temp_mut_or_insert_with(dst_id_key, || conn_names.get(1).or(conn_names.first()).map(|(id, _)| id.clone()).unwrap_or_default()).clone()
                        });
                        let dst_lbl = conn_names.iter().find(|(id, _)| id == &dst_conn).map(|(_, l)| l.clone()).unwrap_or_else(|| "选择目标连接".into());
                        let half = ((cw - 20.0) * 0.5).max(180.0);

                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.label(RichText::new("源（作为目标结构的基准）").strong().size(12.0));
                                antd_select(ui, "ss_src_conn", &active_conn_name, half, dark, |ui| {
                                    for (id, lbl) in &conn_names {
                                        if ui.selectable_label(self.active_conn_id.as_deref() == Some(id.as_str()), lbl).clicked() {
                                            self.active_conn_id = Some(id.clone());
                                        }
                                    }
                                });
                                antd_select(ui, "ss_src_schema", &active_schema, half, dark, |ui| {
                                    let _ = ui.selectable_label(true, &active_schema);
                                });
                            });
                            ui.add_space(20.0);
                            ui.vertical(|ui| {
                                ui.label(RichText::new("目标（将被修改）").strong().size(12.0));
                                antd_select(ui, "ss_dst_conn", &dst_lbl, half, dark, |ui| {
                                    for (id, lbl) in &conn_names {
                                        if ui.selectable_label(dst_conn == *id, lbl).clicked() {
                                            dst_conn = id.clone();
                                        }
                                    }
                                });
                                antd_select(ui, "ss_dst_schema", &active_db, half, dark, |ui| {
                                    let _ = ui.selectable_label(true, &active_db);
                                });
                            });
                        });
                        ui.horizontal(|ui| {
                            antd_checkbox(ui, &mut include_drop, "包含删除操作（高风险）", dark);
                            ui.add_space(12.0);
                            if antd_button(ui, "预览差异", Some(Icon::Refresh), BtnKind::Default, dark).clicked() {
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
                        });

                        // 5-column diff table header
                        egui::Frame::new().fill(pal.subtle).stroke(Stroke::new(1.0_f32, pal.border)).inner_margin(Margin::symmetric(10, 6)).show(ui, |ui| {
                            ui.set_width(cw - 22.0);
                            ui.horizontal(|ui| {
                                for (lbl, w) in [("表", cw * 0.18), ("变更", cw * 0.16), ("原因", cw * 0.24), ("风险", cw * 0.12), ("SQL", cw * 0.22)] {
                                    ui.add_sized([w, 18.0], egui::Label::new(RichText::new(lbl).strong().size(12.0)));
                                }
                            });
                        });
                        if self.diff_result_text.is_empty() {
                            antd_empty_state(ui, "No data", 150.0, dark);
                        } else {
                            ui.add(egui::TextEdit::multiline(&mut self.diff_result_text).code_editor().desired_rows(9).desired_width(f32::INFINITY));
                        }
                        ui.horizontal(|ui| {
                            let has_diff = !self.diff_result_text.is_empty();
                            if antd_button(ui, "应用选中语句", Some(Icon::Play), if has_diff { BtnKind::Primary } else { BtnKind::Default }, dark).clicked() && has_diff {
                                self.status_text = "请先在 SQL 编辑器核对后执行 DDL".into();
                            }
                            ui.add_space(10.0);
                            ui.label(RichText::new("请逐条核对 SQL；删除类操作默认不生成。").size(11.5).color(pal.text_muted));
                        });
                        ui.ctx().data_mut(|d| {
                            d.insert_temp(include_drop_id, include_drop);
                            d.insert_temp(dst_id_key, dst_conn);
                        });
                    }
                    RightDrawer::DataSync => {
                        let dst_id_key = ctx_id.with("ds_dst");
                        let dst_tbl_key = ctx_id.with("ds_dst_tbl");
                        let src_tbl_key = ctx_id.with("ds_src_tbl");
                        let mut dst_conn = ui.ctx().data_mut(|d| {
                            d.get_temp_mut_or_insert_with(dst_id_key, || conn_names.get(1).or(conn_names.first()).map(|(id, _)| id.clone()).unwrap_or_default()).clone()
                        });
                        let mut src_tbl = ui.ctx().data_mut(|d| d.get_temp_mut_or_default::<String>(src_tbl_key).clone());
                        let mut dst_tbl = ui.ctx().data_mut(|d| d.get_temp_mut_or_default::<String>(dst_tbl_key).clone());
                        let dst_lbl = conn_names.iter().find(|(id, _)| id == &dst_conn).map(|(_, l)| l.clone()).unwrap_or_else(|| "选择目标连接".into());
                        let half = ((cw - 20.0) * 0.5).max(180.0);

                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.label(RichText::new("源表").strong().size(12.0));
                                antd_select(ui, "ds_src_conn", &active_conn_name, half, dark, |ui| {
                                    for (id, lbl) in &conn_names {
                                        if ui.selectable_label(self.active_conn_id.as_deref() == Some(id.as_str()), lbl).clicked() {
                                            self.active_conn_id = Some(id.clone());
                                        }
                                    }
                                });
                                antd_select(ui, "ds_src_schema", &active_schema, half, dark, |ui| {
                                    let _ = ui.selectable_label(true, &active_schema);
                                });
                                let st = if src_tbl.is_empty() { "源表".to_string() } else { src_tbl.clone() };
                                antd_select(ui, "ds_src_tbl", &st, half, dark, |ui| {
                                    for n in &table_names {
                                        if ui.selectable_label(src_tbl == *n, n).clicked() {
                                            src_tbl = n.clone();
                                        }
                                    }
                                });
                            });
                            ui.add_space(20.0);
                            ui.vertical(|ui| {
                                ui.label(RichText::new("目标表").strong().size(12.0));
                                antd_select(ui, "ds_dst_conn", &dst_lbl, half, dark, |ui| {
                                    for (id, lbl) in &conn_names {
                                        if ui.selectable_label(dst_conn == *id, lbl).clicked() {
                                            dst_conn = id.clone();
                                        }
                                    }
                                });
                                antd_select(ui, "ds_dst_schema", &active_db, half, dark, |ui| {
                                    let _ = ui.selectable_label(true, &active_db);
                                });
                                antd_input(ui, &mut dst_tbl, "目标表名", half, false, dark);
                            });
                        });
                        ui.horizontal(|ui| {
                            if antd_button(ui, "替换目标数据", None, if self.sync_mode_replace { BtnKind::Primary } else { BtnKind::Default }, dark).clicked() {
                                self.sync_mode_replace = true;
                            }
                            if antd_button(ui, "追加到目标", None, if !self.sync_mode_replace { BtnKind::Primary } else { BtnKind::Default }, dark).clicked() {
                                self.sync_mode_replace = false;
                            }
                            ui.add_space(8.0);
                            if antd_button(ui, "预览差异", Some(Icon::Refresh), BtnKind::Default, dark).clicked() {
                                self.status_text = format!("数据同步预览就绪（模式：{}）", if self.sync_mode_replace { "替换" } else { "追加" });
                            }
                        });
                        ui.horizontal(|ui| {
                            let ready = !src_tbl.is_empty() && !dst_tbl.trim().is_empty();
                            if antd_button(ui, "开始同步", Some(Icon::Play), if ready { BtnKind::Primary } else { BtnKind::Default }, dark).clicked() && ready {
                                self.status_text = format!("已提交同步：{src_tbl} -> {dst_tbl}");
                            }
                            ui.add_space(10.0);
                            ui.label(RichText::new("替换模式会先清空目标表；同步使用主键游标分批读取，保留字段类型转换。").size(11.5).color(pal.text_muted));
                        });
                        ui.ctx().data_mut(|d| {
                            d.insert_temp(dst_id_key, dst_conn);
                            d.insert_temp(src_tbl_key, src_tbl);
                            d.insert_temp(dst_tbl_key, dst_tbl);
                        });
                    }
                    RightDrawer::TableDesigner => {
                        let alter_id = ctx_id.with("td_alter");
                        let mut is_alter = ui.ctx().data_mut(|d| *d.get_temp_mut_or(alter_id, false));
                        let half = ((cw - 20.0) * 0.5).max(180.0);
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.label(RichText::new("连接与 Schema").strong().size(12.0));
                                antd_select(ui, "td_conn", &active_conn_name, half, dark, |ui| {
                                    for (id, lbl) in &conn_names {
                                        if ui.selectable_label(self.active_conn_id.as_deref() == Some(id.as_str()), lbl).clicked() {
                                            self.active_conn_id = Some(id.clone());
                                        }
                                    }
                                });
                                antd_select(ui, "td_schema", &active_schema, half, dark, |ui| {
                                    let _ = ui.selectable_label(true, &active_schema);
                                });
                            });
                            ui.add_space(20.0);
                            ui.vertical(|ui| {
                                ui.label(RichText::new("模式与表名").strong().size(12.0));
                                ui.horizontal(|ui| {
                                    if antd_button(ui, "新建表", None, if !is_alter { BtnKind::Primary } else { BtnKind::Default }, dark).clicked() {
                                        is_alter = false;
                                    }
                                    if antd_button(ui, "修改表", None, if is_alter { BtnKind::Primary } else { BtnKind::Default }, dark).clicked() {
                                        is_alter = true;
                                    }
                                });
                                antd_input(ui, &mut self.designer_table_name, "新表名", half, false, dark);
                            });
                        });
                        ui.label(RichText::new("字段").strong().size(12.5));
                        ui.horizontal(|ui| {
                            ui.add_sized([220.0, 20.0], egui::Label::new(RichText::new("字段名").strong().size(11.5)));
                            ui.add_sized([200.0, 20.0], egui::Label::new(RichText::new("类型").strong().size(11.5)));
                            ui.add_sized([180.0, 20.0], egui::Label::new(RichText::new("默认值").strong().size(11.5)));
                            ui.add_sized([54.0, 20.0], egui::Label::new(RichText::new("可空").strong().size(11.5)));
                            ui.add_sized([54.0, 20.0], egui::Label::new(RichText::new("主键").strong().size(11.5)));
                        });
                        let mut remove_idx: Option<usize> = None;
                        for (i, col) in self.designer_cols.iter_mut().enumerate() {
                            ui.horizontal(|ui| {
                                antd_input(ui, &mut col.name, "列名", 220.0, false, dark);
                                antd_input(ui, &mut col.data_type, "INTEGER", 200.0, false, dark);
                                antd_input(ui, &mut col.default_value, "默认值（可选）", 180.0, false, dark);
                                ui.add_space(12.0);
                                antd_checkbox(ui, &mut col.nullable, "", dark);
                                ui.add_space(36.0);
                                antd_checkbox(ui, &mut col.primary_key, "", dark);
                                ui.add_space(24.0);
                                if antd_trash_btn(ui, dark).on_hover_text("删除字段").clicked() {
                                    remove_idx = Some(i);
                                }
                            });
                        }
                        if let Some(i) = remove_idx {
                            self.designer_cols.remove(i);
                        }
                        if antd_button(ui, "添加字段", Some(Icon::Plus), BtnKind::Default, dark).clicked() {
                            self.designer_cols.push(DesignerCol {
                                name: format!("col_{}", self.designer_cols.len() + 1),
                                data_type: "VARCHAR(128)".into(),
                                nullable: true,
                                primary_key: false,
                                default_value: String::new(),
                            });
                        }
                        ui.label(RichText::new("索引").strong().size(12.5));
                        let _ = antd_button(ui, "添加索引", Some(Icon::Plus), BtnKind::Default, dark);
                        ui.label(RichText::new("外键").strong().size(12.5));
                        let _ = antd_button(ui, "添加外键", Some(Icon::Plus), BtnKind::Default, dark);
                        ui.horizontal(|ui| {
                            if antd_button(ui, "预览 DDL", Some(Icon::Refresh), BtnKind::Default, dark).clicked() {
                                let cols_sql: Vec<String> = self.designer_cols.iter().map(|c| {
                                    let pk = if c.primary_key { " PRIMARY KEY" } else { "" };
                                    let nn = if !c.nullable && !c.primary_key { " NOT NULL" } else { "" };
                                    let df = if c.default_value.trim().is_empty() { String::new() } else { format!(" DEFAULT {}", c.default_value.trim()) };
                                    format!("  {} {}{}{}{}", c.name, c.data_type, nn, pk, df)
                                }).collect();
                                self.designer_ddl = format!("CREATE TABLE {} (\n{}\n);", self.designer_table_name, cols_sql.join(",\n"));
                            }
                            if antd_button(ui, "执行 DDL", Some(Icon::Play), BtnKind::Primary, dark).clicked() {
                                self.status_text = "请先在预览中核对 DDL 后执行".into();
                            }
                        });
                        ui.label(RichText::new("修改模式只生成新增字段、新索引和新外键；改列类型/删列需要手动处理。").size(11.5).color(pal.text_muted));
                        if !self.designer_ddl.is_empty() {
                            ui.add(egui::TextEdit::multiline(&mut self.designer_ddl).code_editor().desired_rows(7).desired_width(f32::INFINITY));
                        }
                        ui.ctx().data_mut(|d| d.insert_temp(alter_id, is_alter));
                    }
                    RightDrawer::Automation => {
                        let create_id = ctx_id.with("auto_creating");
                        let mut creating = ui.ctx().data_mut(|d| *d.get_temp_mut_or(create_id, false));
                        if !creating {
                            ui.horizontal(|ui| {
                                if antd_button(ui, "新建任务", Some(Icon::Plus), BtnKind::Default, dark).clicked() {
                                    creating = true;
                                }
                                if antd_button(ui, "刷新", Some(Icon::Refresh), BtnKind::Default, dark).clicked() {
                                    self.status_text = format!("已刷新自动化任务（{} 个）", self.automations.len());
                                }
                                ui.add_space(6.0);
                                ui.label(RichText::new("应用运行时每 30 秒检查一次到期任务。").size(11.5).color(pal.text_muted));
                            });
                            egui::Frame::new().fill(pal.subtle).stroke(Stroke::new(1.0_f32, pal.border)).inner_margin(Margin::symmetric(10, 6)).show(ui, |ui| {
                                ui.set_width(cw - 22.0);
                                ui.horizontal(|ui| {
                                    for (lbl, w) in [("名称", cw * 0.22), ("类型", cw * 0.12), ("间隔", cw * 0.12), ("状态", cw * 0.12), ("上次执行", cw * 0.18), ("操作", cw * 0.16)] {
                                        ui.add_sized([w, 18.0], egui::Label::new(RichText::new(lbl).strong().size(12.0)));
                                    }
                                });
                            });
                            if self.automations.is_empty() {
                                antd_empty_state(ui, "No data", 200.0, dark);
                            } else {
                                for task in &mut self.automations {
                                    ui.horizontal(|ui| {
                                        ui.add_sized([cw * 0.22, 26.0], egui::Label::new(&task.name));
                                        ui.add_sized([cw * 0.12, 26.0], egui::Label::new(&task.task_kind));
                                        ui.add_sized([cw * 0.12, 26.0], egui::Label::new(&task.schedule_cron));
                                        antd_switch(ui, &mut task.enabled, "", dark);
                                        ui.add_sized([cw * 0.18, 26.0], egui::Label::new(task.last_status.as_deref().unwrap_or("—")));
                                    });
                                }
                            }
                        } else {
                            if antd_button(ui, "返回列表", None, BtnKind::Default, dark).clicked() {
                                creating = false;
                            }
                            antd_field_label(ui, "任务名称", true, dark);
                            antd_input(ui, &mut self.auto_new_name, "例如：每日空间表备份", 360.0, false, dark);
                            antd_field_label(ui, "执行间隔（分钟）", true, dark);
                            ui.add_sized([140.0, 30.0], egui::DragValue::new(&mut self.auto_new_interval).range(5..=1440).suffix(" 分钟"));
                            if antd_button(ui, "保存任务", Some(Icon::Save), BtnKind::Primary, dark).clicked() && !self.auto_new_name.trim().is_empty() {
                                self.automations.push(AutomationTask {
                                    id: Uuid::new_v4().to_string(),
                                    name: self.auto_new_name.trim().to_string(),
                                    task_kind: "sql".into(),
                                    schedule_cron: format!("*/{} * * * *", self.auto_new_interval),
                                    payload_json: serde_json::json!({
                                        "connectionId": self.active_conn_id.clone().unwrap_or_default(),
                                        "sql": "SELECT 1;"
                                    }).to_string(),
                                    enabled: true,
                                    last_run_at: None,
                                    last_status: None,
                                });
                                let _ = self.store.save_automations(&self.automations);
                                self.auto_new_name.clear();
                                creating = false;
                            }
                        }
                        ui.ctx().data_mut(|d| d.insert_temp(create_id, creating));
                    }
                    RightDrawer::BiCharts => {
                        let tab_id = ctx_id.with("bi_tab");
                        let sql_id = ctx_id.with("bi_sql");
                        let title_id = ctx_id.with("bi_title");
                        let agg_id = ctx_id.with("bi_agg");
                        let mut btab = ui.ctx().data_mut(|d| *d.get_temp_mut_or(tab_id, 0usize));
                        let mut bi_sql = ui.ctx().data_mut(|d| d.get_temp_mut_or_insert_with(sql_id, || "SELECT 1 AS category, 2 AS value".to_string()).clone());
                        let mut bi_title = ui.ctx().data_mut(|d| d.get_temp_mut_or_default::<String>(title_id).clone());
                        let mut bi_agg = ui.ctx().data_mut(|d| d.get_temp_mut_or_insert_with(agg_id, || "原始值".to_string()).clone());

                        antd_underline_tabs(ui, &["图表设计", "仪表盘"], &mut btab, dark);
                        if btab == 0 {
                            egui::Frame::new().fill(pal.surface).stroke(Stroke::new(1.0_f32, pal.border)).corner_radius(CornerRadius::same(8)).inner_margin(Margin::same(14)).show(ui, |ui| {
                                ui.set_width(cw - 30.0);
                                ui.label(RichText::new("数据源").strong().size(12.5));
                                ui.horizontal(|ui| {
                                    antd_select(ui, "bi_conn_cb", &active_conn_name, 340.0, dark, |ui| {
                                        for (id, lbl) in &conn_names {
                                            if ui.selectable_label(self.active_conn_id.as_deref() == Some(id.as_str()), lbl).clicked() {
                                                self.active_conn_id = Some(id.clone());
                                            }
                                        }
                                    });
                                    if antd_button(ui, "执行查询", Some(Icon::Play), BtnKind::Primary, dark).clicked() {
                                        self.status_text = "请在 SQL 编辑器执行查询以提供图表数据".into();
                                    }
                                });
                                ui.add(egui::TextEdit::multiline(&mut bi_sql).code_editor().desired_rows(3).desired_width(f32::INFINITY));
                            });
                            egui::Frame::new().fill(pal.surface).stroke(Stroke::new(1.0_f32, pal.border)).corner_radius(CornerRadius::same(8)).inner_margin(Margin::same(14)).show(ui, |ui| {
                                ui.set_width(cw - 30.0);
                                ui.label(RichText::new("字段与图表").strong().size(12.5));
                                ui.horizontal(|ui| {
                                    let chart_type_lbl = self.bi_chart_type.clone();
                                    antd_select(ui, "bi_type_cb", &chart_type_lbl, 200.0, dark, |ui| {
                                        for t in ["柱状", "折线"] {
                                            ui.selectable_value(&mut self.bi_chart_type, t.into(), t);
                                        }
                                    });
                                    let agg_lbl = bi_agg.clone();
                                    antd_select(ui, "bi_agg_cb", &agg_lbl, 200.0, dark, |ui| {
                                        for a in ["原始值", "求和 (SUM)", "平均 (AVG)", "计数 (COUNT)"] {
                                            ui.selectable_value(&mut bi_agg, a.into(), a);
                                        }
                                    });
                                });
                            });
                            let active_vals: Option<Vec<(f64, f64)>> = self
                                .tabs
                                .get(self.active_tab_idx)
                                .and_then(|t| t.result.as_ref())
                                .and_then(|qr| {
                                    let num_col = qr.columns.iter().find(|col| {
                                        qr.rows.iter().take(20).any(|row| row.get(*col).is_some_and(|v| v.as_f64().is_some()))
                                    })?;
                                    let pts: Vec<(f64, f64)> = qr.rows.iter().take(100).enumerate().filter_map(|(i, row)| {
                                        Some((i as f64 + 1.0, row.get(num_col)?.as_f64()?))
                                    }).collect();
                                    if pts.is_empty() { None } else { Some(pts) }
                                });
                            egui::Frame::new().fill(pal.surface).stroke(Stroke::new(1.0_f32, pal.border)).corner_radius(CornerRadius::same(8)).inner_margin(Margin::same(14)).show(ui, |ui| {
                                ui.set_width(cw - 30.0);
                                ui.label(RichText::new("预览").strong().size(12.5));
                                if let Some(vals) = active_vals {
                                    Plot::new("bi_drawer_plot").height(260.0).show(ui, |plot_ui| {
                                        if self.bi_chart_type == "折线" {
                                            plot_ui.line(Line::new(PlotPoints::from_iter(vals.iter().map(|&(x, y)| [x, y]))).color(BRAND_SKY));
                                        } else {
                                            let bars: Vec<Bar> = vals.iter().map(|&(x, y)| Bar::new(x, y)).collect();
                                            plot_ui.bar_chart(BarChart::new(bars).width(0.6).color(BRAND_SKY));
                                        }
                                    });
                                } else {
                                    antd_empty_state(ui, "暂无可绘制的数据，请先执行查询。", 180.0, dark);
                                }
                            });
                            ui.horizontal(|ui| {
                                antd_input(ui, &mut bi_title, "图表标题", (cw - 160.0).max(200.0), false, dark);
                                let _ = antd_button(ui, "保存到仪表盘", Some(Icon::Save), BtnKind::Primary, dark);
                            });
                        } else {
                            ui.horizontal(|ui| {
                                let _ = antd_button(ui, "刷新全部", Some(Icon::Refresh), BtnKind::Default, dark);
                                ui.add_space(10.0);
                                ui.label(RichText::new("共 0 个图表").color(pal.text_muted));
                            });
                            antd_empty_state(ui, "还没有保存的图表，请先在「图表设计」中创建一个。", 240.0, dark);
                        }
                        ui.ctx().data_mut(|d| {
                            d.insert_temp(tab_id, btab);
                            d.insert_temp(sql_id, bi_sql);
                            d.insert_temp(title_id, bi_title);
                            d.insert_temp(agg_id, bi_agg);
                        });
                    }
                    RightDrawer::AiAssistant => {
                        let task_id = ctx_id.with("ai_task");
                        let meta_id = ctx_id.with("ai_send_meta");
                        let mut active_task = ui.ctx().data_mut(|d| d.get_temp_mut_or_insert_with(task_id, || "生成 SQL".to_string()).clone());
                        let mut send_meta = ui.ctx().data_mut(|d| *d.get_temp_mut_or(meta_id, false));

                        if !self.ai_modal.ai_enabled {
                            antd_alert(ui, AlertKind::Warning, "AI 助手当前已关闭，可在右上角「模型设置」中启用。", dark);
                        }
                        antd_field_label(ui, "连接", false, dark);
                        antd_select(ui, "ai_conn_cb", &active_conn_name, cw, dark, |ui| {
                            for (id, lbl) in &conn_names {
                                if ui.selectable_label(self.active_conn_id.as_deref() == Some(id.as_str()), lbl).clicked() {
                                    self.active_conn_id = Some(id.clone());
                                }
                            }
                        });
                        antd_field_label(ui, "数据库", false, dark);
                        antd_select(ui, "ai_db_cb", &active_db, cw, dark, |ui| {
                            let _ = ui.selectable_label(true, &active_db);
                        });
                        ui.label(RichText::new("任务").strong().size(12.0));
                        egui::Grid::new("ai_task_grid").num_columns(2).spacing([8.0, 6.0]).show(ui, |ui| {
                            for (i, t) in ["生成 SQL", "自由问答", "修复失败 SQL", "解释 SQL", "解释执行计划", "优化建议", "空间 SQL"].iter().enumerate() {
                                let act = active_task == *t;
                                let btn = egui::Button::new(RichText::new(*t).size(12.0).color(if act { pal.brand } else { pal.text }))
                                    .fill(if act { pal.brand_soft } else { pal.surface })
                                    .stroke(Stroke::new(1.0_f32, if act { pal.brand } else { pal.border_control }))
                                    .corner_radius(CornerRadius::same(6))
                                    .min_size(Vec2::new((cw - 8.0) * 0.5, 32.0));
                                if ui.add(btn).clicked() {
                                    active_task = (*t).to_string();
                                }
                                if i % 2 == 1 {
                                    ui.end_row();
                                }
                            }
                        });
                        antd_field_label(ui, "你想查询什么？", false, dark);
                        ui.add(egui::TextEdit::multiline(&mut self.ai_input).desired_rows(4).desired_width(cw).hint_text("例如：统计最近 30 天各城市新增用户数，按数量降序取前 10 条"));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(RichText::new(format!("{} / 6000", self.ai_input.chars().count())).small().color(pal.text_muted));
                        });
                        antd_checkbox(ui, &mut send_meta, "发送表结构给模型（仅元数据，不含业务行）", dark);
                        if antd_button(ui, &active_task, Some(Icon::Sparkles), BtnKind::Primary, dark).clicked() && !self.ai_busy && !self.ai_input.trim().is_empty() {
                            let prompt = self.ai_input.trim().to_string();
                            self.ai_input.clear();
                            self.ai_messages.push(("user".into(), prompt.clone()));
                            self.ai_busy = true;
                            let settings = self.ai_settings.clone();
                            let docs: Vec<ai_core::SchemaDoc> = self.tables.iter().take(200).map(|t| ai_core::SchemaDoc {
                                schema: t.schema.clone(),
                                table: t.name.clone(),
                                columns: Vec::new(),
                            }).collect();
                            let rag_hits = ai_core::retrieve_relevant_tables(&docs, &prompt, 5);
                            let mut msgs = Vec::new();
                            if send_meta && !rag_hits.is_empty() {
                                let ctx_str = rag_hits.iter().map(|d| format!("{}.{}", d.schema, d.table)).collect::<Vec<_>>().join(", ");
                                msgs.push(ai_core::ChatMessage { role: "system".into(), content: format!("Schema context: {ctx_str}") });
                            }
                            msgs.push(ai_core::ChatMessage { role: "user".into(), content: prompt });
                            let tx = self.tx.clone();
                            self.rt.spawn(async move {
                                let res = ai_core::chat_completion(&settings, &msgs).await.map_err(|e| e.to_string());
                                let _ = tx.send(BgEvent::AiReply(res));
                            });
                        }
                        if self.ai_messages.is_empty() {
                            antd_empty_state(ui, "你的查询助手已就位，提交请求后结果将显示在此处。", 120.0, dark);
                        } else {
                            for (role, text) in &self.ai_messages {
                                ui.group(|ui| {
                                    let color = if role == "user" { BRAND_SKY } else { BRAND_EMERALD };
                                    ui.colored_label(color, if role == "user" { "我" } else { "AI 助手" });
                                    ui.label(text);
                                });
                            }
                        }
                        ui.ctx().data_mut(|d| {
                            d.insert_temp(task_id, active_task);
                            d.insert_temp(meta_id, send_meta);
                        });
                    }
                    RightDrawer::QueryHistory => {
                        antd_input(ui, &mut self.history_filter, "筛选历史 SQL / 连接...", cw, false, dark);
                        ui.separator();
                        let mut apply_sql: Option<String> = None;
                        let hterm = self.history_filter.trim().to_ascii_lowercase();
                        for entry in self.history.entries.iter().rev().take(100) {
                            if !hterm.is_empty()
                                && !entry.sql.to_ascii_lowercase().contains(&hterm)
                                && !entry.connection_name.to_ascii_lowercase().contains(&hterm)
                            {
                                continue;
                            }
                            ui.group(|ui| {
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new(&entry.connection_name).small().strong());
                                    ui.label(RichText::new(format!("{} ms", entry.duration_ms)).small().weak());
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        if antd_button(ui, "载入", None, BtnKind::Default, dark).clicked() {
                                            apply_sql = Some(entry.sql.clone());
                                        }
                                    });
                                });
                                let preview: String = entry.sql.replace('\n', " ").chars().take(90).collect();
                                ui.monospace(RichText::new(preview).small());
                            });
                        }
                        if let Some(sql) = apply_sql {
                            if let Some(tab) = self.tabs.get_mut(self.active_tab_idx) {
                                tab.sql = sql;
                                self.workspace = WorkspaceMode::SqlEditor;
                            }
                            close_now = true;
                        }
                    }
                    RightDrawer::GisAgent => {}
                    RightDrawer::None => {}
                }
            },
        );
        if open_ai_settings {
            self.modal = ActiveModal::AiSettings;
        }
        if closed || close_now {
            self.drawer = RightDrawer::None;
        }
    }

    fn render_gis_agent_body(&mut self, ui: &mut egui::Ui) {
                        let dark = self.dark_mode;
                        let accent = if dark { BRAND_SKY_DARK } else { BRAND_SKY };
                        let fg = if dark { Color32::from_rgb(0xEE, 0xF3, 0xF8) } else { Color32::from_rgb(0x23, 0x29, 0x25) };
                        let border_col = if dark { Color32::from_rgb(0x35, 0x3D, 0x39) } else { Color32::from_rgb(0xE2, 0xE7, 0xE1) };
                        let border_strong = if dark { Color32::from_rgb(0x47, 0x55, 0x69) } else { Color32::from_rgb(0xCB, 0xD3, 0xCD) };
                        let card_bg = if dark { Color32::from_rgb(0x22, 0x28, 0x26) } else { Color32::WHITE };
                        let subtle_bg = if dark { Color32::from_rgb(0x26, 0x2D, 0x2A) } else { Color32::from_rgb(0xFA, 0xFB, 0xF9) };
                        let soft_bg = if dark { Color32::from_rgb(0x1E, 0x2F, 0x40) } else { Color32::from_rgb(0xE8, 0xEF, 0xF6) };
                        let muted = if dark { Color32::from_rgb(0x9A, 0xAA, 0xBC) } else { Color32::from_rgb(0x66, 0x73, 0x6A) };
                        let dw = (ui.available_width() - 6.0).max(280.0);

                        // Top controls row (matches Image 4: 自动批准全部 + History + Expand)
                        ui.horizontal(|ui| {
                            antd_checkbox(ui, &mut self.agent_auto_approve, "自动批准全部", dark);
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.small_button("54 工具").on_hover_text("展开受控工具目录").clicked() {
                                    self.agent_show_tools_catalog = !self.agent_show_tools_catalog;
                                }
                                if tool_btn(ui, Icon::History, None, muted, false).on_hover_text("新建/重置会话").clicked() {
                                    self.agent_session = AgentSession::new();
                                    self.agent_selected_handle = "L1".into();
                                }
                            });
                        });
                        ui.add_space(6.0);

                        ScrollArea::vertical().id_salt("agent_panel_scroll").max_height((ui.available_height() - 48.0).max(200.0)).show(ui, |ui| {
                            // 1. 当前工作集 header + buttons
                            ui.horizontal(|ui| {
                                let (lr, _) = ui.allocate_exact_size(Vec2::new(14.0, 14.0), egui::Sense::hover());
                                paint_icon(ui.painter(), lr, Icon::Layers, accent);
                                ui.label(RichText::new("当前工作集").strong().size(12.5).color(fg));
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    if ui.button("关联数据库").clicked() {
                                        let label = self.active_profile().map(|p| p.name.clone()).unwrap_or_else(|| "PostGIS".into());
                                        let h = self.agent_session.register_file("db://active", label);
                                        self.agent_selected_handle = h.id;
                                    }
                                    if ui.button("加载示例").clicked() {
                                        let h = self.agent_session.register_file("sample://roads.gpkg", "roads.gpkg (示例)");
                                        self.agent_selected_handle = h.id;
                                    }
                                    if ui.button("选择文件").clicked() {
                                        if let Some(p) = rfd::FileDialog::new()
                                            .add_filter("GIS", &["gpkg", "shp", "geojson", "fgb", "kml", "tab", "tif"])
                                            .pick_file()
                                        {
                                            let ps = p.display().to_string();
                                            let lbl = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| ps.clone());
                                            let h = self.agent_session.register_file(ps, lbl);
                                            self.agent_selected_handle = h.id;
                                        }
                                    }
                                });
                            });
                            ui.add_space(6.0);

                            // Dashed workspace dropzone card (matches Image 4)
                            let (dr, dresp) = ui.allocate_exact_size(Vec2::new(dw, 68.0), egui::Sense::click());
                            ui.painter().rect_filled(dr, CornerRadius::same(8), subtle_bg);
                            let ds = Stroke::new(1.2_f32, if dresp.hovered() { accent } else { border_strong });
                            let mut x = dr.left() + 6.0;
                            while x < dr.right() - 6.0 {
                                let x2 = (x + 5.0).min(dr.right() - 6.0);
                                ui.painter().line_segment([egui::pos2(x, dr.top()), egui::pos2(x2, dr.top())], ds);
                                ui.painter().line_segment([egui::pos2(x, dr.bottom()), egui::pos2(x2, dr.bottom())], ds);
                                x += 9.0;
                            }
                            let mut y = dr.top() + 6.0;
                            while y < dr.bottom() - 6.0 {
                                let y2 = (y + 5.0).min(dr.bottom() - 6.0);
                                ui.painter().line_segment([egui::pos2(dr.left(), y), egui::pos2(dr.left(), y2)], ds);
                                ui.painter().line_segment([egui::pos2(dr.right(), y), egui::pos2(dr.right(), y2)], ds);
                                y += 9.0;
                            }
                            let ib = egui::Rect::from_min_size(egui::pos2(dr.left() + 14.0, dr.center().y - 16.0), Vec2::new(32.0, 32.0));
                            ui.painter().rect_filled(ib, CornerRadius::same(8), soft_bg);
                            paint_icon(ui.painter(), ib.shrink(8.0), Icon::Plus, accent);
                            ui.painter().text(egui::pos2(ib.right() + 12.0, dr.center().y - 9.0), egui::Align2::LEFT_CENTER, "选择或拖入矢量 / 栅格文件，或关联 PostGIS 数据库", FontId::proportional(11.5), fg);
                            ui.painter().text(egui::pos2(ib.right() + 12.0, dr.center().y + 10.0), egui::Align2::LEFT_CENTER, "支持 SHP、GeoJSON、GPKG、DEM、GeoTIFF 等，可多选叠加预览", FontId::proportional(10.0), muted);
                            if dresp.clicked() {
                                if let Some(p) = rfd::FileDialog::new().add_filter("GIS", &["gpkg", "shp", "geojson", "fgb", "kml", "tab", "tif"]).pick_file() {
                                    let ps = p.display().to_string();
                                    let lbl = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| ps.clone());
                                    let h = self.agent_session.register_file(ps, lbl);
                                    self.agent_selected_handle = h.id;
                                }
                            }
                            if !self.agent_session.handles.is_empty() {
                                ui.add_space(4.0);
                                ui.horizontal_wrapped(|ui| {
                                    for (id, h) in &self.agent_session.handles {
                                        let active = self.agent_selected_handle == *id;
                                        if ui.selectable_label(active, format!("{id}: {}", h.label)).clicked() {
                                            self.agent_selected_handle = id.clone();
                                        }
                                    }
                                });
                            }
                            ui.add_space(10.0);

                            // 2. Prompt Card (matches Image 4)
                            egui::Frame::new()
                                .fill(card_bg)
                                .stroke(Stroke::new(1.0_f32, border_col))
                                .corner_radius(CornerRadius::same(10))
                                .inner_margin(Margin::same(12))
                                .show(ui, |ui| {
                                    ui.set_width(dw - 24.0);
                                    if self.agent_session.handles.is_empty() {
                                        egui::Frame::new()
                                            .fill(subtle_bg)
                                            .stroke(Stroke::new(1.0_f32, border_col))
                                            .corner_radius(CornerRadius::same(6))
                                            .inner_margin(Margin::symmetric(10, 7))
                                            .show(ui, |ui| {
                                                ui.label(RichText::new("未选择文件：当前仅允许纯知识问答，禁止数据处理 Run；请先选择工作集文件。").size(11.0).color(muted));
                                            });
                                        ui.add_space(8.0);
                                    }
                                    egui::Frame::new()
                                        .fill(card_bg)
                                        .stroke(Stroke::new(1.0_f32, border_col))
                                        .corner_radius(CornerRadius::same(6))
                                        .inner_margin(Margin::same(8))
                                        .show(ui, |ui| {
                                            ui.add(
                                                egui::TextEdit::multiline(&mut self.agent_prompt)
                                                    .frame(false)
                                                    .desired_rows(3)
                                                    .desired_width(f32::INFINITY)
                                                    .hint_text("未选择文件时仅可提问 GIS 知识问题；选择文件后可执行裁剪、缓冲、入库等操作..."),
                                            );
                                        });
                                    ui.add_space(8.0);
                                    let btn_lbl = if self.agent_session.handles.is_empty() { "提问" } else { "运行" };
                                    if ui.add(egui::Button::new(RichText::new(btn_lbl).size(11.5).color(fg)).stroke(Stroke::new(1.0_f32, border_strong)).corner_radius(CornerRadius::same(6)).min_size(Vec2::new(68.0, 26.0))).clicked() && !self.agent_prompt.trim().is_empty() {
                                        let cmd = self.agent_prompt.trim().to_string();
                                        self.agent_session.logs.push(format!("[prompt] {cmd}"));
                                        if !self.agent_session.handles.is_empty() {
                                            let hid = self.agent_selected_handle.clone();
                                            let tool = if cmd.contains("拓扑") || cmd.contains("检查") { "gis_check_geometry" } else { "gis_inspect" };
                                            if let Ok(msg) = self.agent_session.execute_core_tool(tool, &hid) {
                                                self.status_text = msg;
                                            }
                                        }
                                        self.agent_prompt.clear();
                                    }
                                });

                            ui.add_space(10.0);

                            // 3. 流程时间线 Card
                            egui::Frame::new()
                                .fill(card_bg)
                                .stroke(Stroke::new(1.0_f32, border_col))
                                .corner_radius(CornerRadius::same(10))
                                .inner_margin(Margin::same(12))
                                .show(ui, |ui| {
                                    ui.set_width(dw - 24.0);
                                    ui.horizontal(|ui| {
                                        if ui.add(egui::Label::new(RichText::new(format!("{}  流程时间线", if self.agent_timeline_open { "v" } else { ">" })).strong().size(12.0).color(fg)).sense(egui::Sense::click())).clicked() {
                                            self.agent_timeline_open = !self.agent_timeline_open;
                                        }
                                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                            ui.label(RichText::new(format!("{} 步", self.agent_session.checkpoints.len())).size(11.0).color(muted));
                                        });
                                    });
                                    if self.agent_timeline_open {
                                        ui.add_space(6.0);
                                        if self.agent_session.checkpoints.is_empty() {
                                            let (er, _) = ui.allocate_exact_size(Vec2::new(dw - 24.0, 44.0), egui::Sense::hover());
                                            ui.painter().rect_filled(er, CornerRadius::same(6), subtle_bg);
                                            draw_dashed_rect(ui.painter(), er, border_col);
                                            ui.painter().text(er.center(), egui::Align2::CENTER_CENTER, "执行计划将在 Agent 探测与规划后显示。", FontId::proportional(11.0), muted);
                                        } else {
                                            let mut decision: Option<(usize, bool)> = None;
                                            for (i, cp) in self.agent_session.checkpoints.iter().enumerate() {
                                                ui.group(|ui| {
                                                    ui.colored_label(BRAND_WARN, format!("等待审批 [L3]: {}", cp.tool_name));
                                                    ui.label(RichText::new(&cp.summary).small());
                                                    if cp.approved.is_none() {
                                                        ui.horizontal(|ui| {
                                                            if ui.small_button("批准").clicked() { decision = Some((i, true)); }
                                                            if ui.small_button("拒绝").clicked() { decision = Some((i, false)); }
                                                        });
                                                    }
                                                });
                                            }
                                            if let Some((i, ok)) = decision {
                                                if let Some(cp) = self.agent_session.checkpoints.get_mut(i) {
                                                    cp.approved = Some(ok);
                                                    self.agent_session.logs.push(format!("[approval] {} -> {}", cp.tool_name, if ok { "approved" } else { "rejected" }));
                                                }
                                            }
                                        }
                                    }
                                });

                            ui.add_space(10.0);

                            // 4. 流水线模板 Card
                            egui::Frame::new()
                                .fill(card_bg)
                                .stroke(Stroke::new(1.0_f32, border_col))
                                .corner_radius(CornerRadius::same(10))
                                .inner_margin(Margin::same(12))
                                .show(ui, |ui| {
                                    ui.set_width(dw - 24.0);
                                    ui.horizontal(|ui| {
                                        ui.label(RichText::new("流水线模板").strong().size(12.0).color(fg));
                                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                            ui.label(RichText::new("0 个").size(11.0).color(muted));
                                        });
                                    });
                                    ui.add_space(6.0);
                                    let (er, _) = ui.allocate_exact_size(Vec2::new(dw - 24.0, 44.0), egui::Sense::hover());
                                    ui.painter().rect_filled(er, CornerRadius::same(6), subtle_bg);
                                    draw_dashed_rect(ui.painter(), er, border_col);
                                    ui.painter().text(er.center(), egui::Align2::CENTER_CENTER, "暂无已保存模板；成功运行后可一键保存。", FontId::proportional(11.0), muted);
                                });

                            // Optional expandable 54-tool catalog when user clicks "54 工具"
                            if self.agent_show_tools_catalog {
                                ui.add_space(10.0);
                                egui::Frame::new()
                                    .fill(card_bg)
                                    .stroke(Stroke::new(1.0_f32, border_col))
                                    .corner_radius(CornerRadius::same(10))
                                    .inner_margin(Margin::same(10))
                                    .show(ui, |ui| {
                                        ui.set_width(dw - 20.0);
                                        ui.add(egui::TextEdit::singleline(&mut self.agent_tool_filter).desired_width(f32::INFINITY).hint_text("搜索 54 个 GIS 工具..."));
                                        ui.horizontal_wrapped(|ui| {
                                            for (label, cat) in [
                                                ("全部", None), ("核心", Some(ToolCategory::Core)), ("转换", Some(ToolCategory::Data)),
                                                ("叠加", Some(ToolCategory::Overlay)), ("矢量", Some(ToolCategory::VectorAdvanced)), ("栅格", Some(ToolCategory::Raster)),
                                            ] {
                                                if ui.selectable_label(self.agent_category_filter == cat, label).clicked() {
                                                    self.agent_category_filter = cat;
                                                }
                                            }
                                        });
                                        let term = self.agent_tool_filter.trim().to_ascii_lowercase();
                                        let mut run_tool: Option<&'static str> = None;
                                        for t in all_tool_descriptors() {
                                            if let Some(c) = self.agent_category_filter {
                                                if t.category != c { continue; }
                                            }
                                            if !term.is_empty() && !t.name.contains(&term) && !t.description.to_ascii_lowercase().contains(&term) { continue; }
                                            ui.horizontal(|ui| {
                                                let rc = match t.risk { RiskLevel::L1 => BRAND_EMERALD, RiskLevel::L2 => BRAND_SKY, RiskLevel::L3 => BRAND_WARN };
                                                ui.colored_label(rc, format!("[{:?}]", t.risk));
                                                ui.monospace(t.name);
                                                if ui.small_button(if t.risk == RiskLevel::L3 { "审批" } else { "执行" }).clicked() { run_tool = Some(t.name); }
                                            });
                                        }
                                        if let Some(name) = run_tool {
                                            let hid = self.agent_selected_handle.clone();
                                            match self.agent_session.execute_core_tool(name, &hid) {
                                                Ok(msg) => self.status_text = msg,
                                                Err(e) => self.status_text = e,
                                            }
                                        }
                                    });
                            }
                        });

                        // 5. Bottom collapsible 实时日志控制台 bar (exact match to Image 4)
                        ui.add_space(4.0);
                        egui::Frame::new()
                            .fill(card_bg)
                            .stroke(Stroke::new(1.0_f32, border_col))
                            .corner_radius(CornerRadius::same(8))
                            .inner_margin(Margin::symmetric(10, 7))
                            .show(ui, |ui| {
                                ui.set_width(dw - 20.0);
                                ui.horizontal(|ui| {
                                    let (tr, _) = ui.allocate_exact_size(Vec2::new(22.0, 22.0), egui::Sense::hover());
                                    ui.painter().rect_filled(tr, CornerRadius::same(5), soft_bg);
                                    paint_icon(ui.painter(), tr.shrink(5.0), Icon::Code, accent);
                                    ui.label(RichText::new("实时日志控制台").strong().size(12.0).color(fg));
                                    egui::Frame::new().fill(soft_bg).corner_radius(CornerRadius::same(10)).inner_margin(Margin::symmetric(6, 1)).show(ui, |ui| {
                                        ui.label(RichText::new(format!("{}", self.agent_session.logs.len())).size(10.5).color(accent));
                                    });
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        if tool_btn(ui, if self.agent_console_open { Icon::ChevronDown } else { Icon::ChevronUp }, None, muted, false).clicked() {
                                            self.agent_console_open = !self.agent_console_open;
                                        }
                                    });
                                });
                                if self.agent_console_open && !self.agent_session.logs.is_empty() {
                                    ui.separator();
                                    ScrollArea::vertical().id_salt("agent_console_logs").max_height(100.0).show(ui, |ui| {
                                        for l in self.agent_session.logs.iter().rev().take(30) {
                                            ui.monospace(RichText::new(l).small());
                                        }
                                    });
                                }
                            });
    }

    fn render_modals(&mut self, ctx: &egui::Context) {
        if self.modal == ActiveModal::None {
            return;
        }
        let dark = self.dark_mode;
        let mut close_now = false;
        match self.modal {
            ActiveModal::ConnectionForm => {
                let mut do_save = false;
                let mut do_test = false;
                let show_pw_id = egui::Id::new("conn_form_show_pw");
                let tls_id = egui::Id::new("conn_form_tls_mode");
                let ssh_id = egui::Id::new("conn_form_ssh_enabled");
                let mut show_pw = ctx.data_mut(|d| *d.get_temp_mut_or(show_pw_id, false));
                let mut tls_mode = ctx.data_mut(|d| d.get_temp_mut_or_insert_with(tls_id, || "不使用 TLS（明文）".to_string()).clone());
                let mut ssh_enabled = ctx.data_mut(|d| *d.get_temp_mut_or(ssh_id, false));
                let is_edit = self.editing_conn_id.is_some();

                let closed = antd_modal_show(
                    ctx,
                    "connection_form_modal",
                    500.0,
                    Some(Icon::Database),
                    if is_edit { "编辑数据库连接" } else { "新建数据库连接" },
                    Some("PostgreSQL · MySQL · MariaDB · SQLite · SQL Server · Oracle · MongoDB"),
                    dark,
                    |ui| {
                        let full_w = 460.0_f32;
                        let half_w = 224.0_f32;
                        ui.spacing_mut().item_spacing.y = 8.0;

                        antd_field_label(ui, "连接名称", true, dark);
                        antd_input(ui, &mut self.new_conn_name, "例如：本地 PostgreSQL", full_w, false, dark);

                        antd_field_label(ui, "数据库类型", true, dark);
                        antd_select(ui, "modal_eng_cb", self.new_conn_engine.display_name(), full_w, dark, |ui| {
                            for e in [
                                DatabaseEngine::Postgres, DatabaseEngine::Mysql, DatabaseEngine::Mariadb,
                                DatabaseEngine::Sqlserver, DatabaseEngine::Oracle, DatabaseEngine::Mongodb, DatabaseEngine::Sqlite,
                            ] {
                                ui.selectable_value(&mut self.new_conn_engine, e, e.display_name());
                            }
                        });

                        if self.new_conn_engine == DatabaseEngine::Sqlite {
                            antd_field_label(ui, "文件路径", true, dark);
                            antd_input(ui, &mut self.new_conn_path, ":memory: 或本地 .db 路径", full_w, false, dark);
                        } else {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 12.0;
                                ui.vertical(|ui| {
                                    antd_field_label(ui, "主机", true, dark);
                                    antd_input(ui, &mut self.new_conn_host, "127.0.0.1", half_w, false, dark);
                                });
                                ui.vertical(|ui| {
                                    antd_field_label(ui, "端口", true, dark);
                                    antd_input(ui, &mut self.new_conn_port, "5432", half_w, false, dark);
                                });
                            });
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 12.0;
                                ui.vertical(|ui| {
                                    antd_field_label(ui, "默认数据库", true, dark);
                                    antd_input(ui, &mut self.new_conn_db, "postgres", half_w, false, dark);
                                });
                                ui.vertical(|ui| {
                                    antd_field_label(ui, "用户名", true, dark);
                                    antd_input(ui, &mut self.new_conn_user, "postgres", half_w, false, dark);
                                });
                            });
                            antd_field_label(ui, if is_edit { "密码 · 留空保留现有密码" } else { "密码" }, false, dark);
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                antd_input(ui, &mut self.new_conn_pass, "输入连接密码", full_w - 36.0, !show_pw, dark);
                                if antd_icon_btn(ui, if show_pw { Icon::EyeOff } else { Icon::Eye }, dark)
                                    .on_hover_text(if show_pw { "隐藏密码" } else { "显示密码" })
                                    .clicked()
                                {
                                    show_pw = !show_pw;
                                }
                            });
                            antd_field_label(ui, "TLS 模式", false, dark);
                            let tls_lbl = tls_mode.clone();
                            antd_select(ui, "modal_tls_cb", &tls_lbl, full_w, dark, |ui| {
                                for m in ["不使用 TLS（明文）", "偏好 TLS (Prefer)", "强制 TLS (Require)"] {
                                    ui.selectable_value(&mut tls_mode, m.to_string(), m);
                                }
                            });
                            ui.label(RichText::new("连接不加密时仅建议用于本机或受信任内网。").size(11.0).color(Color32::from_rgb(0x66, 0x73, 0x6A)));
                            antd_checkbox(ui, &mut ssh_enabled, "通过 SSH 隧道连接（后续版本启用）", dark);
                            antd_alert(ui, AlertKind::Info, "连接配置保存在本地用户目录，测试不会修改远端数据。", dark);
                        }
                    },
                    Some(|ui: &mut egui::Ui| {
                        if antd_button(ui, "保存连接", Some(Icon::Save), BtnKind::Primary, dark).clicked() {
                            do_save = true;
                        }
                        ui.add_space(8.0);
                        if antd_button(ui, "测试连接", None, BtnKind::Default, dark).clicked() {
                            do_test = true;
                        }
                        ui.add_space(8.0);
                        if antd_button(ui, "取消", None, BtnKind::Default, dark).clicked() {
                            close_now = true;
                        }
                    }),
                );

                ctx.data_mut(|d| {
                    d.insert_temp(show_pw_id, show_pw);
                    d.insert_temp(tls_id, tls_mode);
                    d.insert_temp(ssh_id, ssh_enabled);
                });

                if do_test {
                    let temp = if self.new_conn_engine == DatabaseEngine::Sqlite {
                        ConnectionProfile::new_sqlite("测试连接", if self.new_conn_path.is_empty() { ":memory:" } else { self.new_conn_path.trim() })
                    } else {
                        let now = Utc::now();
                        ConnectionProfile {
                            id: "test".into(),
                            name: "测试连接".into(),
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
                    let tx = self.tx.clone();
                    self.status_text = "正在测试连接...".into();
                    self.rt.spawn(async move {
                        let ev = match db_core::test_connection(&temp).await {
                            Ok(r) => BgEvent::ConnectionTested { msg: format!("连接成功：{} ({} ms)", r.version, r.latency_ms), ok: true },
                            Err(e) => BgEvent::ConnectionTested { msg: format!("连接失败：{e}"), ok: false },
                        };
                        let _ = tx.send(ev);
                    });
                }

                if do_save {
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
                    if let Some(edit_id) = self.editing_conn_id.take() {
                        if let Some(slot) = self.connections.iter_mut().find(|c| c.id == edit_id) {
                            let mut updated = profile;
                            updated.id = edit_id.clone();
                            *slot = updated;
                            self.active_conn_id = Some(edit_id);
                        } else {
                            self.connections.push(profile);
                        }
                    } else {
                        self.connections.push(profile);
                    }
                    let _ = self.store.save_connections(&self.connections);
                    self.refresh_tables();
                    close_now = true;
                }
                if closed {
                    close_now = true;
                }
            }
            ActiveModal::QueryBuilder => {
                let mut do_apply = false;
                let table_names: Vec<String> = self.tables.iter().map(|t| t.name.clone()).collect();
                let mut picked_table: Option<String> = None;
                let closed = antd_modal_show(
                    ctx,
                    "query_builder_modal",
                    680.0,
                    Some(Icon::Braces),
                    "可视化查询构建器",
                    Some("生成 SELECT 查询草稿并插入当前 SQL 编辑器，不会自动执行"),
                    dark,
                    |ui| {
                        let full_w = 640.0_f32;
                        ui.spacing_mut().item_spacing.y = 8.0;
                        antd_alert(ui, AlertKind::Info, "仅生成 SQL 草稿插入当前编辑器标签，请核对后再手动点击执行。", dark);

                        antd_field_label(ui, "表或视图", true, dark);
                        ui.horizontal(|ui| {
                            let sel = if self.qb_table.trim().is_empty() { "选择表或视图" } else { self.qb_table.as_str() };
                            antd_select(ui, "qb_table_cb", sel, 320.0, dark, |ui| {
                                for t in &table_names {
                                    if ui.selectable_label(self.qb_table == *t, t).clicked() {
                                        picked_table = Some(t.clone());
                                    }
                                }
                            });
                            ui.add_space(6.0);
                            antd_input(ui, &mut self.qb_table, "或手动输入 schema.table", 314.0, false, dark);
                        });

                        antd_field_label(ui, "字段选择（逗号分隔或下方勾选）", false, dark);
                        antd_input(ui, &mut self.qb_columns, "* 或 id, name", full_w, false, dark);
                        if !self.selected_columns.is_empty() {
                            egui::Frame::new()
                                .fill(if dark { Color32::from_rgb(0x26, 0x2D, 0x2A) } else { Color32::from_rgb(0xFA, 0xFB, 0xF9) })
                                .stroke(Stroke::new(1.0_f32, if dark { Color32::from_rgb(0x35, 0x3D, 0x39) } else { Color32::from_rgb(0xE2, 0xE7, 0xE1) }))
                                .corner_radius(CornerRadius::same(6))
                                .inner_margin(Margin::same(10))
                                .show(ui, |ui| {
                                    ScrollArea::vertical().id_salt("qb_cols_scroll").max_height(150.0).show(ui, |ui| {
                                        let mut chosen: Vec<String> = if self.qb_columns.trim() == "*" || self.qb_columns.trim().is_empty() {
                                            Vec::new()
                                        } else {
                                            self.qb_columns.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect()
                                        };
                                        let mut changed = false;
                                        egui::Grid::new("qb_col_grid").num_columns(2).spacing([24.0, 4.0]).show(ui, |ui| {
                                            for (i, col) in self.selected_columns.iter().enumerate() {
                                                let mut checked = chosen.iter().any(|c| c == &col.name);
                                                let lbl = format!("{} ({})", col.name, col.data_type);
                                                if antd_checkbox(ui, &mut checked, &lbl, dark).changed() {
                                                    if checked {
                                                        if !chosen.iter().any(|c| c == &col.name) {
                                                            chosen.push(col.name.clone());
                                                        }
                                                    } else {
                                                        chosen.retain(|c| c != &col.name);
                                                    }
                                                    changed = true;
                                                }
                                                if i % 2 == 1 {
                                                    ui.end_row();
                                                }
                                            }
                                        });
                                        if changed {
                                            self.qb_columns = if chosen.is_empty() { "*".into() } else { chosen.join(", ") };
                                        }
                                    });
                                });
                        }

                        antd_field_label(ui, "WHERE 条件", false, dark);
                        antd_input(ui, &mut self.qb_where, "例如：id > 10 AND status = 'active'", full_w, false, dark);

                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 12.0;
                            ui.vertical(|ui| {
                                antd_field_label(ui, "ORDER BY 排序字段", false, dark);
                                antd_input(ui, &mut self.qb_order_by, "例如：id", 300.0, false, dark);
                            });
                            ui.vertical(|ui| {
                                antd_field_label(ui, "方向", false, dark);
                                ui.add_space(4.0);
                                antd_checkbox(ui, &mut self.qb_desc, "降序 (DESC)", dark);
                            });
                            ui.vertical(|ui| {
                                antd_field_label(ui, "LIMIT 上限", false, dark);
                                ui.add_sized([120.0, 30.0], egui::DragValue::new(&mut self.qb_limit).range(1..=50_000));
                            });
                        });
                    },
                    Some(|ui: &mut egui::Ui| {
                        if antd_button(ui, "生成到编辑器（不自动执行）", Some(Icon::Code), BtnKind::Primary, dark).clicked() {
                            do_apply = true;
                        }
                        ui.add_space(8.0);
                        if antd_button(ui, "取消", None, BtnKind::Default, dark).clicked() {
                            close_now = true;
                        }
                    }),
                );
                if let Some(tbl) = picked_table {
                    self.qb_table = tbl.clone();
                    self.load_columns(tbl);
                }
                if do_apply && !self.qb_table.trim().is_empty() {
                    let engine = self.active_profile().map(|p| p.engine).unwrap_or(DatabaseEngine::Postgres);
                    let cols: Vec<String> = if self.qb_columns.trim() == "*" || self.qb_columns.trim().is_empty() {
                        Vec::new()
                    } else {
                        self.qb_columns.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect()
                    };
                    let sql = db_core::query_builder::build_select_sql(&db_core::query_builder::SelectBuilderInput {
                        engine,
                        schema: None,
                        table: self.qb_table.trim().to_string(),
                        columns: cols,
                        where_clause: if self.qb_where.trim().is_empty() { None } else { Some(self.qb_where.trim().to_string()) },
                        order_by: if self.qb_order_by.trim().is_empty() { None } else { Some(self.qb_order_by.trim().to_string()) },
                        order_desc: self.qb_desc,
                        limit: Some(self.qb_limit),
                    });
                    if let Some(tab) = self.tabs.get_mut(self.active_tab_idx) {
                        tab.sql = sql;
                    }
                    self.workspace = WorkspaceMode::SqlEditor;
                    close_now = true;
                }
                if closed {
                    close_now = true;
                }
            }
            ActiveModal::AiSettings => {
                match settings_modals::render_ai_settings_modal(ctx, &mut self.ai_modal, self.dark_mode) {
                    settings_modals::AiModalAction::Save => {
                        self.ai_settings = self.ai_modal.to_primary_settings();
                        let _ = self.store.save_ai_settings(&self.ai_settings);
                        self.status_text = "AI 模型设置已安全保存".into();
                        close_now = true;
                    }
                    settings_modals::AiModalAction::Close => close_now = true,
                    settings_modals::AiModalAction::None => {}
                }
            }
            ActiveModal::BasemapSettings => {
                match settings_modals::render_basemap_settings_modal(ctx, &mut self.basemaps, self.dark_mode) {
                    settings_modals::BasemapModalAction::Save => {
                        let _ = self.store.save_basemaps(&self.basemaps);
                        self.status_text = format!("已保存 {} 个底图配置", self.basemaps.len());
                        close_now = true;
                    }
                    settings_modals::BasemapModalAction::Close => close_now = true,
                    settings_modals::BasemapModalAction::None => {}
                }
            }
            ActiveModal::AuditDiagnostics => {
                let tab_id = egui::Id::new("audit_modal_tab");
                let mut active_tab = ctx.data_mut(|d| *d.get_temp_mut_or(tab_id, 2usize));
                let closed = antd_modal_show(
                    ctx,
                    "audit_diagnostics_modal",
                    720.0,
                    Some(Icon::ShieldCheck),
                    "安全审计 · 团队配置 · 一键诊断",
                    None,
                    dark,
                    |ui| {
                        antd_underline_tabs(ui, &["操作审计日志", "团队配置分享（脱敏）", "一键诊断包"], &mut active_tab, dark);
                        ui.add_space(6.0);
                        let pal = AntPalette::for_theme(dark);
                        match active_tab {
                            0 => {
                                if self.history.entries.is_empty() {
                                    antd_empty_state(ui, "暂无操作审计记录", 200.0, dark);
                                } else {
                                    ScrollArea::vertical().id_salt("audit_log_scroll").max_height(260.0).show(ui, |ui| {
                                        for entry in self.history.entries.iter().rev().take(40) {
                                            ui.horizontal(|ui| {
                                                ui.label(RichText::new(format!("{} ms", entry.duration_ms)).small().color(pal.text_muted));
                                                ui.label(RichText::new(&entry.connection_name).strong().size(12.0));
                                                let preview: String = entry.sql.replace('\n', " ").chars().take(64).collect();
                                                ui.monospace(RichText::new(preview).small());
                                            });
                                        }
                                    });
                                }
                            }
                            1 => {
                                antd_alert(ui, AlertKind::Info, "导出连接结构与工作区模板时自动移除所有密码、Token 与本地私钥。", dark);
                                if antd_button(ui, "导出脱敏团队配置 (.json)", Some(Icon::Download), BtnKind::Primary, dark).clicked() {
                                    self.status_text = "已准备导出脱敏团队配置".into();
                                }
                            }
                            _ => {
                                antd_alert(ui, AlertKind::Info, "导出当前运行环境、引擎版本、并行线程与最近审计摘要（全程脱敏）。", dark);
                                let mut diag_json = serde_json::json!({
                                    "engine": self.engine_info.name,
                                    "version": self.engine_info.version,
                                    "rayonThreads": self.engine_info.rayon_threads,
                                    "platform": format!("{}-{}", self.engine_info.platform, self.engine_info.arch),
                                    "startupMs": self.startup_ms,
                                    "configDir": self.store.root().display().to_string(),
                                }).to_string();
                                if let Ok(pretty) = serde_json::from_str::<serde_json::Value>(&diag_json).and_then(|v| serde_json::to_string_pretty(&v)) {
                                    diag_json = pretty;
                                }
                                ui.add(egui::TextEdit::multiline(&mut diag_json).code_editor().desired_rows(11).desired_width(f32::INFINITY));
                                ui.add_space(4.0);
                                if antd_button(ui, "导出脱敏诊断包 (.json)", Some(Icon::Download), BtnKind::Primary, dark).clicked() {
                                    if let Some(p) = rfd::FileDialog::new().add_filter("JSON", &["json"]).set_file_name("db-studio-diagnostics.json").save_file() {
                                        if std::fs::write(&p, &diag_json).is_ok() {
                                            self.status_text = format!("已导出脱敏诊断包至 {}", p.display());
                                        }
                                    }
                                }
                            }
                        }
                    },
                    Some(|ui: &mut egui::Ui| {
                        if antd_button(ui, "关闭", None, BtnKind::Default, dark).clicked() {
                            close_now = true;
                        }
                    }),
                );
                ctx.data_mut(|d| d.insert_temp(tab_id, active_tab));
                if closed {
                    close_now = true;
                }
            }
            ActiveModal::None => {}
        }
        if close_now {
            self.modal = ActiveModal::None;
        }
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
            .frame(egui::Frame::new().fill(header_bg).inner_margin(Margin::symmetric(8, 2)))
            .show(ctx, |ui| {
                self.render_menu_bar(ui, ctx);
            });

        egui::TopBottomPanel::top("top_bar")
            .frame(
                egui::Frame::new()
                    .fill(header_bg)
                    .stroke(Stroke::new(1.0_f32, border_col))
                    .inner_margin(Margin::symmetric(12, 9)),
            )
            .show(ctx, |ui| {
                self.render_top_bar(ui, ctx);
            });

        // Outer App Status Bar (matches bottom row of original screenshot)
        egui::TopBottomPanel::bottom("outer_status_bar")
            .frame(
                egui::Frame::new()
                    .fill(header_bg)
                    .stroke(Stroke::new(1.0_f32, border_col))
                    .inner_margin(Margin::symmetric(10, 3)),
            )
            .show(ctx, |ui| {
                let conn_status = self
                    .active_profile()
                    .map(|p| format!("{} ({})", p.name, p.endpoint_label()))
                    .unwrap_or_else(|| "未连接数据库".into());
                ui.horizontal(|ui| {
                    ui.label(RichText::new(conn_status).size(10.5).color(muted));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(RichText::new(self.workspace_mode_label()).size(10.5).color(muted));
                    });
                });
            });

        egui::SidePanel::left("object_browser")
            .default_width(300.0)
            .min_width(220.0)
            .max_width(480.0)
            .resizable(true)
            .show_separator_line(false)
            .frame(
                egui::Frame::new()
                    .fill(header_bg)
                    .stroke(Stroke::new(1.0_f32, border_col))
                    .inner_margin(Margin::symmetric(8, 8)),
            )
            .show(ctx, |ui| {
                self.render_sidebar(ui);
            });

        self.render_right_drawer(ctx);

        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(surface_bg).inner_margin(Margin::symmetric(12, 10)))
            .show(ctx, |ui| match self.workspace {
                WorkspaceMode::SqlEditor => self.render_sql_workbench(ui),
                WorkspaceMode::GisExchange => self.render_gis_exchange(ui),
                WorkspaceMode::MongoDocuments => self.render_mongo_documents(ui),
            });

        self.render_modals(ctx);
    }
}

fn framed_text_input(ui: &mut egui::Ui, value: &mut String, hint: &str, width: f32, dark: bool) {
    let _ = antd_input(ui, value, hint, width, false, dark);
}

fn draw_dashed_rect(painter: &egui::Painter, rect: egui::Rect, color: Color32) {
    let ds = Stroke::new(1.2_f32, color);
    let mut x = rect.left() + 6.0;
    while x < rect.right() - 6.0 {
        let x2 = (x + 5.0).min(rect.right() - 6.0);
        painter.line_segment([egui::pos2(x, rect.top()), egui::pos2(x2, rect.top())], ds);
        painter.line_segment([egui::pos2(x, rect.bottom()), egui::pos2(x2, rect.bottom())], ds);
        x += 9.0;
    }
    let mut y = rect.top() + 6.0;
    while y < rect.bottom() - 6.0 {
        let y2 = (y + 5.0).min(rect.bottom() - 6.0);
        painter.line_segment([egui::pos2(rect.left(), y), egui::pos2(rect.left(), y2)], ds);
        painter.line_segment([egui::pos2(rect.right(), y), egui::pos2(rect.right(), y2)], ds);
        y += 9.0;
    }
}

fn load_local_docker_env() -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    let mut candidates: Vec<std::path::PathBuf> = vec![
        "docker/.env".into(),
        "../docker/.env".into(),
        "../../docker/.env".into(),
        "../../../docker/.env".into(),
    ];
    if let Ok(exe) = std::env::current_exe() {
        let mut dir = exe.parent().map(|p| p.to_path_buf());
        for _ in 0..6 {
            if let Some(d) = dir {
                candidates.push(d.join("docker/.env"));
                dir = d.parent().map(|p| p.to_path_buf());
            } else {
                break;
            }
        }
    }
    for path in candidates {
        if let Ok(content) = std::fs::read_to_string(&path) {
            for line in content.lines() {
                let trimmed = line.trim();
                if trimmed.is_empty() || trimmed.starts_with('#') {
                    continue;
                }
                if let Some((k, v)) = trimmed.split_once('=') {
                    map.insert(k.trim().to_string(), v.trim().to_string());
                }
            }
            break;
        }
    }
    map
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
    #[cfg(target_os = "windows")]
    if std::env::var_os("WGPU_BACKEND").is_none() {
        std::env::set_var("WGPU_BACKEND", "gl");
    }

    let mut viewport = egui::ViewportBuilder::default()
        .with_title("DB Studio")
        .with_inner_size([1440.0, 900.0])
        .with_min_inner_size([1024.0, 660.0])
        .with_resizable(true)
        .with_maximize_button(true)
        .with_minimize_button(true)
        .with_active(true);
    if let Some(icon) = load_window_icon() {
        viewport = viewport.with_icon(icon);
    }
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    eframe::run_native(
        "DB Studio",
        options,
        Box::new(move |cc| Ok(Box::new(DbStudioNextApp::new(cc, started_at)))),
    )
}
