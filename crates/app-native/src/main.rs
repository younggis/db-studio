#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! DB Studio Next — 1:1 Pure Rust Native GPU Desktop Workbench (eframe + egui + wgpu).
//!
//! Zero WebView2, zero Node.js sidecar, zero ODBC:
//! - Direct in-process `gis-core` (GDAL/GEOS FFI, STR-tree, WKB, streaming CSV/NDJSON)
//! - Direct `db-core` (SQLite, PostgreSQL/PostGIS, MySQL/MariaDB, SQL Server, MongoDB)
//! - Direct `storage-core` (persistent connections, query history, BI charts, automations, audit log)
//! - Direct `ai-core` & `gis-agent` (54 controlled GIS tools, ApprovalGate, RAG retrieval)

mod antd_ui;
mod automation_runtime;
mod bi_chart;
mod gis_exchange;
mod gpu_map;
mod icons;
mod map_view;
mod settings_modals;
mod spatial_preview;
mod mvt;
mod sql_drafts;
mod team_bundle;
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
use egui_plot::{Bar, BarChart, Line, Plot, PlotPoints, Points};
use serde_json::Value;
use antd_ui::{
    antd_alert, antd_button, antd_checkbox, antd_context_menu_style, antd_drawer_show,
    antd_empty_state, antd_field_label, antd_icon_btn, antd_input,
    antd_menu_divider, antd_menu_item, antd_modal_show, antd_search_input, antd_select,
    antd_button_sized, antd_input_sized, antd_modal_frame, antd_search_input_sized,
    antd_select_sized, antd_submenu, antd_switch, antd_trash_btn, antd_underline_tabs, AlertKind,
    AntPalette, BtnKind,
};
use gis_agent::{all_tool_descriptors, AgentSession, PlanStepStatus, RiskLevel, ToolCategory};
use icons::{paint_icon, tool_btn, Icon};
use map_view::{render_map_canvas_with_basemap, BasemapSpec, MapCanvasState, MapLayer, MapToolMode, TileCache};
use storage_core::{
    AiModelSettings, AutomationTask, BasemapConfig, BiChartConfig, ChartKind, ConnectionProfile,
    trim_history, DatabaseEngine, LocalStore, QueryFavorite, QueryHistoryEntry, QueryHistoryStore,
};
use theme::{apply_theme, editor_mono_font, install_cjk_fonts, BRAND_DANGER, BRAND_EMERALD, BRAND_SKY, BRAND_SKY_DARK, BRAND_WARN};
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
    LayerHealth,
    SpatialPreview,
    MongoAi,
    MongoIndexes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActiveModal {
    None,
    ConnectionForm,
    QueryBuilder,
    AiSettings,
    BasemapSettings,
    AuditDiagnostics,
    ObjectSearch,
    TableStructure,
    CellInspector,
    RenameTab,
    NamedSqlDraft,
    PostgisProcessing,
    TableDataEditor,
    GisDbAuth,
    ConfirmDangerousSql,
    ConfirmDeleteConnection,
}

struct ActiveBasemap {
    url: String,
    subdomains: String,
    min_zoom: u8,
    max_zoom: u8,
    opacity: f32,
}

#[derive(Debug, Clone)]
struct SyncMappingRow {
    source: String,
    target: String,
    enabled: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ToastKind {
    Success,
    Error,
    Warning,
    Info,
}

#[derive(Debug, Clone)]
struct ToastItem {
    kind: ToastKind,
    text: String,
    created_at: Instant,
    duration_secs: f32,
}

#[derive(Debug, Clone)]
struct PendingDangerousSql {
    profile: ConnectionProfile,
    tab_id: String,
    stmts: Vec<String>,
    is_selection: bool,
    is_prod: bool,
    reasons: Vec<String>,
    preview_sql: String,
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

#[derive(Debug, Clone)]
struct StatementResult {
    sql: String,
    result: Result<QueryResult, String>,
    duration_ms: u64,
}

#[derive(Debug, Clone)]
struct AiAssistantResult {
    task: String,
    explanation: String,
    sql: String,
    original_sql: String,
}

#[derive(Clone)]
struct HistoryUiState {
    tab: usize,
    conn_filter: String,
    retention_open: bool,
    draft_entries: String,
    draft_days: String,
    favorite_open: bool,
    favorite_title: String,
    favorite_sql: String,
    favorite_conn_id: Option<String>,
    favorite_conn_name: String,
    favorite_engine: String,
    pending_remove_fav: Option<String>,
    pending_clear: Option<String>,
}

impl Default for HistoryUiState {
    fn default() -> Self {
        Self {
            tab: 0,
            conn_filter: "all".into(),
            retention_open: false,
            draft_entries: "80".into(),
            draft_days: String::new(),
            favorite_open: false,
            favorite_title: String::new(),
            favorite_sql: String::new(),
            favorite_conn_id: None,
            favorite_conn_name: String::new(),
            favorite_engine: String::new(),
            pending_remove_fav: None,
            pending_clear: None,
        }
    }
}

#[derive(Clone, Copy)]
enum HistoryTagKind {
    Default,
    Success,
    Error,
}

#[derive(Debug)]
enum BgEvent {
    QueryDone { tab_id: String, results: Vec<StatementResult> },
    MongoDone(Result<QueryResult, String>),
    MongoDocActionDone { ok: bool, message: String },
    SchemasLoaded { conn_id: String, schemas: Result<Vec<String>, String> },
    TablesLoaded { conn_id: String, tables: Result<Vec<TableInfo>, String> },
    ColumnsLoaded { table: String, columns: Result<Vec<ColumnInfo>, String> },
    ConnectionTested { msg: String, ok: bool },
    GisInspectDone(Result<gis_core::gdal_ffi::NativeInspectResult, String>),
    LayerHealthDone {
        path: String,
        inspect: Result<gis_core::gdal_ffi::NativeInspectResult, String>,
        invalid_count: Option<usize>,
    },
    GisPreviewDone { name: String, result: Result<gis_core::gdal_ffi::NativePreviewResult, String> },
    GisOpDone(Result<String, String>),
    MigrateDone(Result<String, String>),
    GisAgentModelPlanDone { prompt: String, preferred: String, result: Result<Vec<gis_agent::ModelPlanStep>, String> },
    ExportDone(Result<String, String>),
    IndexDiagDone(Result<QueryResult, String>),
    BiQueryDone(Result<QueryResult, String>),
    ViewDefDone { title: String, result: Result<String, String> },
    DdlExecDone(Result<String, String>),
    TableMetaLoaded { table: String, kind: &'static str, items: Result<Vec<(String, String)>, String> },
    TableEditorLoaded { table: String, cols: Result<Vec<ColumnInfo>, String>, rows: Result<QueryResult, String> },
    TableEditorSaved(Result<usize, String>),
    PostgisSecondaryColsLoaded { table: String, cols: Result<Vec<ColumnInfo>, String> },
    DatabasesLoaded { conn_id: String, databases: Result<Vec<String>, String> },
    MongoIoDone { ok: bool, message: String, reload: bool },
    MongoIndexesLoaded(Result<Vec<Value>, String>),
    MongoIndexCreated(Result<String, String>),
    MongoAiReply(Result<String, String>),
    AiReply { seq: u64, result: Result<String, String> },
    AiSchemaTablesLoaded { schema: String, result: Result<Vec<(String, String, bool)>, String> },
    AiTestDone { ok: bool, message: String },
    SyncMappingLoaded { pair_key: String, result: Result<(Vec<ColumnInfo>, Vec<ColumnInfo>), String> },
    SyncProgress(String),
    SchemaDiffDone(Result<(String, String), String>),
    AutomationDone { task_id: String, result: Result<String, String> },
    BiChartsRefreshed(Result<Vec<(String, QueryResult)>, String>),
}

#[derive(Clone)]
struct SqlTab {
    id: String,
    title: String,
    sql: String,
    result: Option<QueryResult>,
    results: Vec<StatementResult>,
    active_result_idx: usize,
    error: Option<String>,
    running: bool,
    // Per-tab SQL connection context (desktop QueryTab.connectionId / databaseScope / schema)
    conn_id: Option<String>,
    db_override: Option<String>,
    schema: String,
}

impl SqlTab {
    fn select_result(&mut self, idx: usize) {
        if let Some(sr) = self.results.get(idx) {
            self.active_result_idx = idx;
            match &sr.result {
                Ok(qr) => {
                    self.result = Some(qr.clone());
                    self.error = None;
                }
                Err(e) => {
                    self.result = None;
                    self.error = Some(e.clone());
                }
            }
        }
    }
}

struct DesignerCol {
    name: String,
    data_type: String,
    nullable: bool,
    primary_key: bool,
    default_value: String,
}

struct DesignerIndex {
    name: String,
    columns: String,
    unique: bool,
}

struct DesignerFk {
    name: String,
    column: String,
    ref_table: String,
    ref_column: String,
}

#[derive(Clone)]
struct SavedBiChart {
    #[allow(dead_code)]
    id: String,
    title: String,
    sql: String,
    chart_type: String,
    x_col: String,
    y_col: String,
    aggregation: String,
    connection_id: String,
    #[allow(dead_code)]
    points: Vec<(f64, f64)>,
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
    new_conn_tls_ca_pem: String,
    new_conn_tls_client_cert: String,
    new_conn_tls_client_key: String,
    new_conn_tls_client_key_pass: String,
    new_conn_uri: String,
    new_conn_encrypt: bool,
    new_conn_trust_cert: bool,
    new_conn_ssh_enabled: bool,
    new_conn_ssh_host: String,
    new_conn_ssh_port: String,
    new_conn_ssh_user: String,
    new_conn_ssh_auth_mode: String,
    new_conn_ssh_pass: String,
    new_conn_ssh_key_path: String,
    new_conn_ssh_private_key: String,
    new_conn_ssh_fingerprint: String,
    new_conn_ssh_passphrase: String,

    history: QueryHistoryStore,
    audit_entries: Vec<storage_core::AuditLogEntry>,
    ai_settings: AiModelSettings,
    ai_modal: settings_modals::AiModalState,
    basemaps: Vec<BasemapConfig>,
    automations: Vec<AutomationTask>,

    // Object browser (Navicat-style Database -> Schema -> Tables/Views/Functions -> Fields/Indexes/FKs)
    databases: Vec<String>,
    active_db_override: Option<String>,
    schemas: Vec<String>,
    active_schema: String,
    sidebar_conn_height: f32,
    sidebar_width: f32,
    ui_layout_dirty: bool,
    focus_table_filter: bool,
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
    obj_search_query: String,
    cell_inspector: Option<(usize, String, String)>,
    rename_tab_idx: Option<usize>,
    rename_tab_title: String,
    named_draft_title: String,
    named_draft_prompt: String,
    named_draft_value: String,
    named_draft_kind: String,
    named_draft_target: String,
    named_draft_schema: String,
    struct_modal_table: String,
    struct_modal_schema: String,
    toasts: Vec<ToastItem>,
    pending_dangerous_sql: Option<PendingDangerousSql>,
    pending_delete_conn: Option<(String, String)>,
    conn_form_test_result: Option<(bool, String)>,

    // SQL Workbench (multi-tab + virtualized table)
    tabs: Vec<SqlTab>,
    active_tab_idx: usize,
    query_limit: usize,
    history_filter: String,
    result_filter: String,
    sql_find_open: bool,
    sql_replace_open: bool,
    sql_find_query: String,
    sql_replace_text: String,
    sql_find_case_sensitive: bool,
    sql_find_match_idx: usize,
    spatial_preview_col: String,
    spatial_preview_maximized: bool,
    spatial_preview_renderer: String,
    spatial_preview_theme_col: String,
    spatial_preview_legend: Vec<(String, Color32)>,
    spatial_preview_basemap: String,
    spatial_preview_layer: Option<MapLayer>,
    spatial_preview_notice: Option<String>,
    mvt_is_active: bool,
    mvt_layers_available: Vec<String>,
    mvt_layer_filter: String,
    mvt_z_input: String,
    mvt_x_input: String,
    mvt_y_input: String,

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
    gis_preview_loading: bool,
    gis_preview_error: Option<String>,
    gis_migrate_busy: bool,
    gis_transfer_busy: bool,
    ai_testing: bool,
    sync_mapping_loading: bool,
    gis_field_map: String,
    gis_gdal_options: String,
    gis_extra_args: String,
    export_busy: bool,
    gis_buffer_dist: String,
    gis_simplify_tol: String,
    map_state: MapCanvasState,
    map_layers: Vec<MapLayer>,
    tile_cache: TileCache,
    running_query_aborts: BTreeMap<String, tokio::task::AbortHandle>,
    ai_schema_index: Vec<ai_core::SchemaDoc>,
    ai_diff_sql: Option<String>,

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
    mongo_reload_pending: bool,
    mongo_edit_filter: Option<String>,
    mongo_edit_text: String,
    mongo_delete_filter: Option<String>,
    mongo_delete_preview: String,
    mongo_geometry_field: String,
    mongo_map_autofit: bool,
    mongo_io_busy: bool,
    mongo_indexes: Vec<Value>,
    mongo_indexes_loading: bool,
    mongo_indexes_error: Option<String>,

    // SQL Autocomplete & Selection
    sql_ac_open: bool,
    sql_ac_suppressed: Option<String>,
    sql_cursor_char: usize,
    sql_selection_range: Option<(usize, usize)>,

    // Mongo AI Assistant
    mongo_ai_prompt: String,
    mongo_ai_reply: String,
    mongo_ai_busy: bool,
    mongo_ai_mode: String,

    // 54-tool GIS Agent (pixel-matched drawer state)
    agent_session: AgentSession,
    agent_prompt: String,
    agent_auto_approve: bool,
    gis_auth_conn_id: String,
    gis_auth_access_mode: String,
    gis_auth_allow_ddl: bool,
    gis_auth_authorized_db: Option<(String, String, String)>,
    agent_timeline_open: bool,
    agent_console_open: bool,
    agent_show_tools_catalog: bool,
    agent_tool_filter: String,
    agent_category_filter: Option<ToolCategory>,
    agent_selected_handle: String,
    agent_sample_loaded: bool,
    agent_history_open: bool,
    agent_template_name: String,
    agent_steer_text: String,
    agent_model_planning: bool,
    agent_preview_open: bool,
    agent_map_state: MapCanvasState,
    agent_map_layers: Vec<MapLayer>,
    agent_panel_pos: Option<(f32, f32)>,
    agent_launcher_pos: Option<(f32, f32)>,
    agent_maximized: bool,

    // Drawers state: Table Designer, Backup, Sync, BI, Automation, Diagnostics
    designer_table_name: String,
    designer_cols: Vec<DesignerCol>,
    designer_indexes: Vec<DesignerIndex>,
    designer_fks: Vec<DesignerFk>,
    designer_ddl: String,
    designer_sync_on_load: bool,
    backup_include_data: bool,
    sync_mode_replace: bool,
    sync_batch_size: usize,
    sync_progress: Option<String>,
    sync_mappings: Vec<SyncMappingRow>,
    sync_mapping_key: String,
    diff_result_text: String,
    diff_apply_sql: String,
    diff_dst_schema: String,
    bi_chart_type: String,
    bi_result: Option<QueryResult>,
    bi_error: Option<String>,
    bi_x_col: String,
    bi_y_col: String,
    bi_saved_charts: Vec<SavedBiChart>,
    bi_dashboard_results: BTreeMap<String, QueryResult>,
    index_diag_result: Option<QueryResult>,
    index_diag_error: Option<String>,
    layer_health_path: String,
    layer_health_inspect: Option<gis_core::gdal_ffi::NativeInspectResult>,
    layer_health_invalid: Option<usize>,
    layer_health_error: Option<String>,
    auto_new_name: String,
    auto_new_interval: u32,
    auto_new_sql: String,
    auto_new_conn: String,
    auto_running: BTreeSet<String>,
    last_auto_tick: Instant,

    // AI Assistant (desktop AiAssistantPanel.tsx parity)
    ai_task: String,
    ai_selected_model: String,
    ai_include_schema: bool,
    ai_privacy_help_open: bool,
    ai_selected_schemas: Vec<String>,
    ai_selected_tables: Vec<String>,
    ai_refresh_schema: bool,
    ai_execution_plan: String,
    ai_index_status: Option<(AlertKind, String)>,
    ai_result: Option<AiAssistantResult>,
    ai_running_task: String,
    ai_running_original_sql: String,
    ai_request_seq: u64,
    ai_schema_scope_key: String,
    ai_schema_tables: BTreeMap<String, Vec<(String, String, bool)>>,
    ai_schema_tables_loading: BTreeSet<String>,
    ai_schema_tables_errors: BTreeMap<String, String>,
    ai_diff_open: bool,
    ai_diff_original_sql: String,
    ai_input: String,
    ai_busy: bool,

    // P0: Object Browser lazy sub-nodes (Indexes / Foreign Keys / Partitions)
    expanded_table_subs: BTreeSet<String>,
    table_indexes_cache: BTreeMap<String, Vec<(String, String)>>,
    table_fks_cache: BTreeMap<String, Vec<(String, String)>>,
    table_partitions_cache: BTreeMap<String, Vec<(String, String)>>,

    // P0: PostGIS 10-op Spatial Processor modal
    pg_proc_schema: String,
    pg_proc_table: String,
    pg_proc_geom_col: String,
    pg_proc_op: sql_drafts::PostgisOp,
    pg_proc_param: String,
    pg_proc_group_by: String,
    pg_proc_output_col: String,
    pg_proc_secondary_table: String,
    pg_proc_secondary_cols: Vec<ColumnInfo>,
    pg_proc_secondary_geom_col: String,
    pg_proc_error: Option<String>,

    // P0: Table Data Editor modal (primary-key cell editing + batch UPDATE)
    tde_schema: String,
    tde_table: String,
    tde_cols: Vec<ColumnInfo>,
    tde_rows: Vec<serde_json::Map<String, serde_json::Value>>,
    tde_edits: BTreeMap<(usize, String), String>,
    tde_loading: bool,
    tde_saving: bool,
    tde_error: Option<String>,
}

impl DbStudioNextApp {
    fn new(cc: &eframe::CreationContext<'_>, started_at: Instant) -> Self {
        install_cjk_fonts(&cc.egui_ctx);
        apply_theme(&cc.egui_ctx, false);
        if let Some(rs) = cc.wgpu_render_state.as_ref() {
            gpu_map::init_gpu_map_resources(rs);
        }

        let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
        let (tx, rx) = channel();
        let store = LocalStore::open(LocalStore::default_dir()).expect("local store");
        let ui_layout = store.load_ui_layout().unwrap_or_default();
        let (agent_state_auto, agent_state_templates, agent_state_history) = load_agent_state(&store);
        let agent_window_state = load_agent_window_state(&store);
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
                uri: None,
                encrypt: None,
                trust_server_certificate: None,
                ssl: false,
                tls_mode: storage_core::TlsMode::Disable,
                tls_ca_pem: None,
                tls_client_cert_pem: None,
                tls_client_key_pem: None,
                tls_client_key_passphrase: None,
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
                preset("本地 PostgreSQL", DatabaseEngine::Postgres, "localhost", 5432, "postgres", "postgres", env_or("DBSTUDIO_LOCAL_PG_PASSWORD", "")),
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
        let mut ai_settings = store.load_ai_settings().unwrap_or_default();
        // Optional environment bootstrap: OPENAI_API_KEY / OPENAI_BASE_URL / OPENAI_MODEL
        if let Ok(key) = std::env::var("OPENAI_API_KEY") {
            if !key.trim().is_empty() {
                ai_settings.api_key = key.trim().to_string();
                if let Ok(url) = std::env::var("OPENAI_BASE_URL") {
                    if !url.trim().is_empty() { ai_settings.base_url = url.trim().to_string(); }
                }
                if let Ok(model) = std::env::var("OPENAI_MODEL") {
                    if !model.trim().is_empty() { ai_settings.model = model.trim().to_string(); }
                }
            }
        }
        let ai_modal = settings_modals::AiModalState::from_settings(&ai_settings);
        let basemaps = store.load_basemaps().unwrap_or_else(|_| BasemapConfig::defaults());
        let automations = store.load_automations().unwrap_or_default();
        let engine_info = gis_core::engine_info();

        let initial_schema = active_conn_id
            .as_ref()
            .and_then(|id| connections.iter().find(|c| &c.id == id))
            .map(Self::default_schema)
            .unwrap_or_else(|| "public".into());
        let initial_tab = SqlTab {
            id: Uuid::new_v4().to_string(),
            title: "查询 1".into(),
            sql: "-- SQL 示例查询\nSELECT 1 AS id, 'DB Studio' AS app, 'SQL Workbench' AS mode;".into(),
            result: None,
            results: Vec::new(),
            active_result_idx: 0,
            error: None,
            running: false,
            conn_id: active_conn_id.clone(),
            db_override: None,
            schema: initial_schema,
        };

        let startup_ms = started_at.elapsed().as_millis();
        let bi_saved_charts = load_bi_saved_charts(&store);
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
            new_conn_name: "本地 PostgreSQL".into(),
            new_conn_engine: DatabaseEngine::Postgres,
            new_conn_host: "127.0.0.1".into(),
            new_conn_port: "5432".into(),
            new_conn_db: "postgres".into(),
            new_conn_user: "postgres".into(),
            new_conn_pass: String::new(),
            new_conn_path: String::new(),
            new_conn_tls_ca_pem: String::new(),
            new_conn_tls_client_cert: String::new(),
            new_conn_tls_client_key: String::new(),
            new_conn_tls_client_key_pass: String::new(),
            new_conn_uri: String::new(),
            new_conn_encrypt: false,
            new_conn_trust_cert: true,
            new_conn_ssh_enabled: false,
            new_conn_ssh_host: String::new(),
            new_conn_ssh_port: "22".into(),
            new_conn_ssh_user: "root".into(),
            new_conn_ssh_auth_mode: "password".into(),
            new_conn_ssh_pass: String::new(),
            new_conn_ssh_key_path: String::new(),
            new_conn_ssh_private_key: String::new(),
            new_conn_ssh_fingerprint: String::new(),
            new_conn_ssh_passphrase: String::new(),
            history,
            audit_entries: Vec::new(),
            ai_settings,
            ai_modal,
            basemaps,
            automations,
            databases: Vec::new(),
            active_db_override: None,
            schemas: Vec::new(),
            active_schema: String::new(),
            sidebar_conn_height: ui_layout.sidebar_conn_height,
            sidebar_width: ui_layout.sidebar_width,
            ui_layout_dirty: false,
            focus_table_filter: false,
            tables: Vec::new(),
            tables_loading: false,
            tables_error: None,
            // Desktop object tree expands only the connection root by default;
            // databases/schemas/tables stay collapsed until the user drills in.
            show_db_group: false,
            show_schema_group: false,
            show_tables_group: false,
            show_views_group: false,
            show_functions_group: false,
            expanded_tables: BTreeSet::new(),
            table_filter: String::new(),
            selected_table: None,
            selected_columns: Vec::new(),
            editing_conn_id: None,
            obj_search_query: String::new(),
            cell_inspector: None,
            rename_tab_idx: None,
            rename_tab_title: String::new(),
            named_draft_title: String::new(),
            named_draft_prompt: String::new(),
            named_draft_value: String::new(),
            named_draft_kind: String::new(),
            named_draft_target: String::new(),
            named_draft_schema: String::new(),
            struct_modal_table: String::new(),
            struct_modal_schema: String::new(),
            toasts: Vec::new(),
            pending_dangerous_sql: None,
            pending_delete_conn: None,
            conn_form_test_result: None,
            tabs: vec![initial_tab],
            active_tab_idx: 0,
            query_limit: 100_000,
            history_filter: String::new(),
            result_filter: String::new(),
            sql_find_open: false,
            sql_replace_open: false,
            sql_find_query: String::new(),
            sql_replace_text: String::new(),
            sql_find_case_sensitive: false,
            sql_find_match_idx: 0,
            spatial_preview_col: String::new(),
            spatial_preview_maximized: false,
            spatial_preview_renderer: "单一符号".into(),
            spatial_preview_theme_col: String::new(),
            spatial_preview_legend: Vec::new(),
            spatial_preview_basemap: "无底图".into(),
            spatial_preview_layer: None,
            spatial_preview_notice: None,
            mvt_is_active: false,
            mvt_layers_available: Vec::new(),
            mvt_layer_filter: String::new(),
            mvt_z_input: String::new(),
            mvt_x_input: String::new(),
            mvt_y_input: String::new(),
            qb_table: String::new(),
            qb_columns: "*".into(),
            qb_where: String::new(),
            qb_order_by: String::new(),
            qb_desc: false,
            qb_limit: 100,
            gis_mode: GisExchangeMode::Import,
            gis_import_mode: "create".into(),
            gis_target_table: String::new(),
            gis_geom_col: "geom".into(),
            gis_make_valid: false,
            gis_create_index: true,
            gis_advanced_open: false,
            gis_input_path: String::new(),
            gis_output_path: String::new(),
            gis_format_ext: ".gpkg".into(),
            gis_src_crs: String::new(),
            gis_dst_crs: String::new(),
            gis_encoding: String::new(),
            gis_inspect: None,
            gis_preview_loading: false,
            gis_preview_error: None,
            gis_migrate_busy: false,
            gis_transfer_busy: false,
            ai_testing: false,
            sync_mapping_loading: false,
            gis_field_map: String::new(),
            gis_gdal_options: String::new(),
            gis_extra_args: String::new(),
            export_busy: false,
            gis_buffer_dist: "100".into(),
            gis_simplify_tol: "0.001".into(),
            map_state: MapCanvasState::default(),
            map_layers: Vec::new(),
            tile_cache: TileCache::default(),
            running_query_aborts: BTreeMap::new(),
            ai_schema_index: Vec::new(),
            ai_diff_sql: None,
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
            mongo_reload_pending: false,
            mongo_edit_filter: None,
            mongo_edit_text: String::new(),
            mongo_delete_filter: None,
            mongo_delete_preview: String::new(),
            mongo_geometry_field: "geometry".into(),
            mongo_map_autofit: true,
            mongo_io_busy: false,
            mongo_indexes: Vec::new(),
            mongo_indexes_loading: false,
            mongo_indexes_error: None,
            sql_ac_open: false,
            sql_ac_suppressed: None,
            sql_cursor_char: 0,
            sql_selection_range: None,
            mongo_ai_prompt: String::new(),
            mongo_ai_reply: String::new(),
            mongo_ai_busy: false,
            mongo_ai_mode: "find".into(),
            agent_session: {
                let mut s = AgentSession::new();
                s.templates = agent_state_templates;
                s.history = agent_state_history;
                s
            },
            agent_prompt: String::new(),
            agent_auto_approve: agent_state_auto,
            gis_auth_conn_id: String::new(),
            gis_auth_access_mode: "readonly".into(),
            gis_auth_allow_ddl: false,
            gis_auth_authorized_db: None,
            agent_timeline_open: true,
            agent_console_open: false,
            agent_show_tools_catalog: false,
            agent_tool_filter: String::new(),
            agent_category_filter: None,
            agent_selected_handle: "L1".into(),
            agent_sample_loaded: false,
            agent_history_open: false,
            agent_template_name: String::new(),
            agent_steer_text: String::new(),
            agent_model_planning: false,
            agent_preview_open: true,
            agent_map_state: MapCanvasState::default(),
            agent_map_layers: Vec::new(),
            agent_panel_pos: agent_window_state.panel_pos,
            agent_launcher_pos: agent_window_state.launcher_pos,
            agent_maximized: agent_window_state.maximized,
            designer_table_name: "new_table".into(),
            designer_cols: vec![
                DesignerCol { name: "id".into(), data_type: "INTEGER".into(), nullable: false, primary_key: true, default_value: String::new() },
                DesignerCol { name: "name".into(), data_type: "VARCHAR(255)".into(), nullable: true, primary_key: false, default_value: String::new() },
            ],
            designer_indexes: Vec::new(),
            designer_fks: Vec::new(),
            designer_ddl: String::new(),
            designer_sync_on_load: false,
            backup_include_data: true,
            sync_mode_replace: true,
            sync_batch_size: 500,
            sync_progress: None,
            sync_mappings: Vec::new(),
            sync_mapping_key: String::new(),
            diff_result_text: String::new(),
            diff_apply_sql: String::new(),
            diff_dst_schema: "public".into(),
            bi_chart_type: "柱状".into(),
            bi_result: None,
            bi_error: None,
            bi_x_col: String::new(),
            bi_y_col: String::new(),
            bi_saved_charts,
            bi_dashboard_results: BTreeMap::new(),
            index_diag_result: None,
            index_diag_error: None,
            layer_health_path: String::new(),
            layer_health_inspect: None,
            layer_health_invalid: None,
            layer_health_error: None,
            auto_new_name: String::new(),
            auto_new_interval: 60,
            auto_new_sql: "SELECT 1;".into(),
            auto_new_conn: String::new(),
            auto_running: BTreeSet::new(),
            last_auto_tick: Instant::now() - std::time::Duration::from_secs(31),
            ai_task: "generate".into(),
            ai_selected_model: String::new(),
            ai_include_schema: false,
            ai_privacy_help_open: false,
            ai_selected_schemas: Vec::new(),
            ai_selected_tables: Vec::new(),
            ai_refresh_schema: false,
            ai_execution_plan: String::new(),
            ai_index_status: None,
            ai_result: None,
            ai_running_task: String::new(),
            ai_running_original_sql: String::new(),
            ai_request_seq: 0,
            ai_schema_scope_key: String::new(),
            ai_schema_tables: BTreeMap::new(),
            ai_schema_tables_loading: BTreeSet::new(),
            ai_schema_tables_errors: BTreeMap::new(),
            ai_diff_open: false,
            ai_diff_original_sql: String::new(),
            ai_input: String::new(),
            ai_busy: false,
            expanded_table_subs: BTreeSet::new(),
            table_indexes_cache: BTreeMap::new(),
            table_fks_cache: BTreeMap::new(),
            table_partitions_cache: BTreeMap::new(),
            pg_proc_schema: String::new(),
            pg_proc_table: String::new(),
            pg_proc_geom_col: String::new(),
            pg_proc_op: sql_drafts::PostgisOp::Buffer,
            pg_proc_param: "100".into(),
            pg_proc_group_by: String::new(),
            pg_proc_output_col: "result_geom".into(),
            pg_proc_secondary_table: String::new(),
            pg_proc_secondary_cols: Vec::new(),
            pg_proc_secondary_geom_col: String::new(),
            pg_proc_error: None,
            tde_schema: String::new(),
            tde_table: String::new(),
            tde_cols: Vec::new(),
            tde_rows: Vec::new(),
            tde_edits: BTreeMap::new(),
            tde_loading: false,
            tde_saving: false,
            tde_error: None,
        };
        app.refresh_schemas_and_tables();
        app
    }

    fn active_profile(&self) -> Option<&ConnectionProfile> {
        let id = self.active_conn_id.as_deref()?;
        self.connections.iter().find(|c| c.id == id)
    }

    fn effective_profile(&self) -> Option<ConnectionProfile> {
        let mut p = self.active_profile()?.clone();
        if let Some(ref ov) = self.active_db_override {
            if !ov.trim().is_empty() {
                p.database = Some(ov.clone());
            }
        }
        Some(p)
    }

    fn load_ssh_form_from(&mut self, ssh: Option<&storage_core::SshTunnelConfig>) {
        if let Some(s) = ssh {
            self.new_conn_ssh_enabled = s.enabled;
            self.new_conn_ssh_host = s.host.clone();
            self.new_conn_ssh_port = if s.port == 0 { "22".into() } else { s.port.to_string() };
            self.new_conn_ssh_user = s.username.clone();
            self.new_conn_ssh_key_path = s.private_key_path.clone().unwrap_or_default();
            self.new_conn_ssh_private_key = s.private_key.clone().unwrap_or_default();
            self.new_conn_ssh_fingerprint = s.host_fingerprint.clone().unwrap_or_default();
            self.new_conn_ssh_auth_mode = if !self.new_conn_ssh_key_path.is_empty() || !self.new_conn_ssh_private_key.is_empty() { "key".into() } else { "password".into() };
            self.new_conn_ssh_pass = String::new();
            self.new_conn_ssh_passphrase = String::new();
        } else {
            self.new_conn_ssh_enabled = false;
            self.new_conn_ssh_host.clear();
            self.new_conn_ssh_port = "22".into();
            self.new_conn_ssh_user = "root".into();
            self.new_conn_ssh_auth_mode = "password".into();
            self.new_conn_ssh_pass.clear();
            self.new_conn_ssh_key_path.clear();
            self.new_conn_ssh_private_key.clear();
            self.new_conn_ssh_fingerprint.clear();
            self.new_conn_ssh_passphrase.clear();
        }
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
        self.tile_cache.poll_uploads(ctx);
        while let Ok(ev) = self.rx.try_recv() {
            match ev {
                BgEvent::QueryDone { tab_id, results } => {
                    self.running_query_aborts.remove(&tab_id);
                    let conn_name = self.active_profile().map(|p| p.name.clone()).unwrap_or_else(|| "SQLite".into());
                    let conn_id = self.active_conn_id.clone().unwrap_or_default();
                    if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) {
                        tab.running = false;
                        tab.results = results;
                        tab.active_result_idx = 0;
                        if tab.results.is_empty() {
                            tab.result = None;
                            tab.error = None;
                            self.status_text = "没有可执行的 SQL 语句".into();
                        } else {
                            let total_ms: u64 = tab.results.iter().map(|r| r.duration_ms).sum();
                            let ok_count = tab.results.iter().filter(|r| r.result.is_ok()).count();
                            let total_rows: usize = tab.results.iter().filter_map(|r| r.result.as_ref().ok().map(|q| q.row_count)).sum();
                            let first_err = tab.results.iter().find_map(|r| r.result.as_ref().err().cloned());
                            if tab.results.len() == 1 {
                                match &tab.results[0].result {
                                    Ok(qr) => {
                                        self.status_text = if qr.preview.as_ref().is_some_and(|p| p.omitted_rows > 0) {
                                            format!("查询完成：共 {} 行（网格预览前 {} 行），耗时 {} ms", format_thousands(qr.row_count), qr.rows.len(), qr.duration_ms)
                                        } else {
                                            format!("查询完成：{} 行，耗时 {} ms", format_thousands(qr.row_count), qr.duration_ms)
                                        };
                                    }
                                    Err(e) => self.status_text = format!("查询失败：{e}"),
                                }
                            } else {
                                self.status_text = format!("多语句执行完成：{ok_count} / {} 成功，总耗时 {total_ms} ms", tab.results.len());
                            }
                            self.history.entries.push(QueryHistoryEntry {
                                id: Uuid::new_v4().to_string(),
                                connection_id: conn_id,
                                connection_name: conn_name,
                                sql: tab.sql.clone(),
                                executed_at: Utc::now(),
                                duration_ms: total_ms,
                                row_count: if first_err.is_none() { Some(total_rows) } else { None },
                                status: if first_err.is_none() { "success".into() } else { "error".into() },
                                error: first_err,
                            });
                            trim_history(&mut self.history);
                            let _ = self.store.save_history(&self.history);
                            if let Some(entry) = self.history.entries.last() {
                                let action = if entry.status == "success" { "执行 SQL" } else { "执行 SQL 失败" };
                                let detail: String = format!("{} · {}", entry.connection_name, entry.sql.replace('\n', " "))
                                    .chars()
                                    .take(240)
                                    .collect();
                                let _ = self.store.append_audit("query", action, &detail, &entry.status);
                                if self.modal == ActiveModal::AuditDiagnostics {
                                    self.audit_entries = self.store.load_audit_log().unwrap_or_default();
                                }
                            }
                            tab.select_result(0);
                        }
                    }
                    if self.drawer == RightDrawer::SpatialPreview {
                        let is_active = self.tabs.get(self.active_tab_idx).map(|t| t.id == tab_id).unwrap_or(false);
                        if is_active {
                            self.rebuild_spatial_preview_layer();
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
                            self.mongo_map_autofit = true;
                        }
                        Err(e) => {
                            self.status_text = format!("MongoDB 执行失败：{e}");
                            self.mongo_error = Some(e);
                        }
                    }
                }

                BgEvent::MongoDocActionDone { ok, message } => {
                    if ok {
                        self.mongo_reload_pending = true;
                        self.status_text = message.clone();
                        self.push_toast(ToastKind::Success, message);
                    } else {
                        self.status_text = message.clone();
                        self.push_toast(ToastKind::Error, message);
                    }
                }
                BgEvent::SchemasLoaded { conn_id, schemas } => {
                    if self.active_conn_id.as_deref() == Some(conn_id.as_str()) {
                        if let Ok(list) = schemas {
                            self.schemas = list;
                            if !self.schemas.is_empty() && !self.schemas.contains(&self.active_schema) {
                                let def = self.active_profile().map(Self::default_schema).unwrap_or_default();
                                self.active_schema = if self.schemas.contains(&def) {
                                    def
                                } else {
                                    self.schemas[0].clone()
                                };
                            }
                        }
                        self.capture_active_tab_context();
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
                            if self.designer_sync_on_load {
                                self.designer_cols = cols
                                    .iter()
                                    .map(|c| DesignerCol {
                                        name: c.name.clone(),
                                        data_type: c.data_type.clone(),
                                        nullable: c.nullable,
                                        primary_key: c.primary_key,
                                        default_value: c.default_value.clone().unwrap_or_default(),
                                    })
                                    .collect();
                                self.designer_sync_on_load = false;
                            }
                            self.selected_columns = cols;
                        }
                    }
                }
                BgEvent::ConnectionTested { msg, ok } => {
                    let display = if ok { format!("连接测试通过：{msg}") } else { format!("连接测试失败：{msg}") };
                    self.status_text = display.clone();
                    if self.modal == ActiveModal::ConnectionForm {
                        self.conn_form_test_result = Some((ok, msg));
                    } else {
                        self.push_toast(if ok { ToastKind::Success } else { ToastKind::Error }, display);
                    }
                }
                BgEvent::GisInspectDone(res) => match res {
                    Ok(info) => {
                        let first_layer = info.layers.first().map(|l| l.name.clone());
                        self.status_text = format!("GIS 检视成功：{} ({} 图层)，正在加载空间预览…", info.driver_short_name, info.layers.len());
                        self.gis_inspect = Some(info);
                        self.gis_preview_error = None;
                        if let Some(layer_name) = first_layer {
                            let path_str = self.gis_input_path.trim().to_string();
                            if !path_str.is_empty() {
                                self.gis_preview_loading = true;
                                let tx = self.tx.clone();
                                let name_for_ev = layer_name.clone();
                                self.rt.spawn_blocking(move || {
                                    let res = gis_core::gdal_ffi::gdal_preview_attributes(&gis_core::gdal_ffi::GdalPreviewRequest {
                                        path: path_str,
                                        layer_name,
                                        limit: 100_000,
                                        max_bytes: Some(512 * 1024 * 1024),
                                        open_options: Vec::new(),
                                        gdal_bin: None,
                                        env: BTreeMap::new(),
                                    })
                                    .map_err(|e| e.to_string());
                                    let _ = tx.send(BgEvent::GisPreviewDone { name: name_for_ev, result: res });
                                });
                            } else {
                                self.gis_preview_loading = false;
                            }
                        } else {
                            self.gis_preview_loading = false;
                        }
                    }
                    Err(e) => {
                        self.gis_inspect = None;
                        self.gis_preview_loading = false;
                        self.map_layers.clear();
                        let msg = format!("GIS 检视失败：{e}");
                        self.gis_preview_error = Some(msg.clone());
                        self.status_text = msg.clone();
                        self.push_toast(ToastKind::Error, msg);
                    }
                },
                BgEvent::LayerHealthDone { path, inspect, invalid_count } => {
                    self.layer_health_path = path;
                    self.layer_health_invalid = invalid_count;
                    match inspect {
                        Ok(info) => {
                            self.status_text = format!("图层体检完成：{} ({} 图层)", info.driver_short_name, info.layers.len());
                            self.layer_health_inspect = Some(info);
                            self.layer_health_error = None;
                        }
                        Err(e) => {
                            self.status_text = format!("图层体检失败：{e}");
                            self.layer_health_inspect = None;
                            self.layer_health_error = Some(e);
                        }
                    }
                }
                BgEvent::GisPreviewDone { name, result } => {
                    self.gis_preview_loading = false;
                    match result {
                        Ok(prev) => {
                            let feat_count = prev.geometries.len();
                            self.gis_preview_error = None;
                            self.map_layers = vec![MapLayer {
                                name: name.clone(),
                                geometries: prev.geometries,
                                properties: prev.rows,
                                feature_colors: Vec::new(),
                                heatmap: false,
                                color: BRAND_SKY,
                                visible: true,
                            }];
                            self.map_state.selected_feature = None;
                            self.map_state.fit_layers(&self.map_layers, Vec2::new(720.0, 280.0));
                            self.status_text = format!("已加载图层「{name}」至空间预览（{feat_count} 要素）");
                        }
                        Err(e) => {
                            let msg = format!("图层预览失败：{e}");
                            self.gis_preview_error = Some(msg.clone());
                            self.status_text = msg.clone();
                            self.push_toast(ToastKind::Error, msg);
                        }
                    }
                },
                BgEvent::GisOpDone(res) => {
                    self.gis_transfer_busy = false;
                    match res {
                        Ok(msg) => {
                            self.status_text = msg.clone();
                            self.push_toast(ToastKind::Success, msg);
                        }
                        Err(e) => {
                            let msg = format!("GIS 操作失败：{e}");
                            self.status_text = msg.clone();
                            self.push_toast(ToastKind::Error, msg);
                        }
                    }
                },
                BgEvent::MigrateDone(res) => {
                    self.gis_migrate_busy = false;
                    match res {
                        Ok(msg) => {
                            self.status_text = msg.clone();
                            self.push_toast(ToastKind::Success, msg);
                        }
                        Err(e) => {
                            let msg = format!("迁移失败：{e}");
                            self.status_text = msg.clone();
                            self.push_toast(ToastKind::Error, msg);
                        }
                    }
                }
                BgEvent::GisAgentModelPlanDone { prompt, preferred, result } => {
                    self.agent_model_planning = false;
                    if !self.agent_session.running {
                        // Run was stopped while the model call was in flight.
                    } else {
                        match result {
                            Ok(steps) => match self.agent_session.apply_model_plan(steps) {
                                Ok(()) => {
                                    self.step_gis_agent_plan();
                                    self.agent_timeline_open = true;
                                    self.agent_console_open = true;
                                }
                                Err(e) => {
                                    self.agent_session.logs.push(format!("[AGENT] 模型计划无效（{e}），回退本地规划器"));
                                    let _ = self.agent_session.start_plan(&prompt, &preferred);
                                    // Avoid duplicate history entry when begin_run was already called.
                                    if self.agent_session.history.len() >= 2 {
                                        let n = self.agent_session.history.len();
                                        if self.agent_session.history[n - 1].prompt == self.agent_session.history[n - 2].prompt {
                                            self.agent_session.history.remove(n - 1);
                                        }
                                    }
                                    self.step_gis_agent_plan();
                                    self.agent_timeline_open = true;
                                    self.agent_console_open = true;
                                }
                            },
                            Err(e) => {
                                self.agent_session.logs.push(format!("[AGENT] 模型规划失败（{e}），回退本地规划器"));
                                let _ = self.agent_session.start_plan(&prompt, &preferred);
                                if self.agent_session.history.len() >= 2 {
                                    let n = self.agent_session.history.len();
                                    if self.agent_session.history[n - 1].prompt == self.agent_session.history[n - 2].prompt {
                                        self.agent_session.history.remove(n - 1);
                                    }
                                }
                                self.step_gis_agent_plan();
                                self.agent_timeline_open = true;
                                self.agent_console_open = true;
                            }
                        }
                    }
                }
                BgEvent::ExportDone(res) => {
                    self.export_busy = false;
                    match res {
                        Ok(msg) => {
                            self.status_text = msg.clone();
                            self.push_toast(ToastKind::Success, msg);
                        }
                        Err(e) => {
                            let msg = format!("导出失败：{e}");
                            self.status_text = msg.clone();
                            self.push_toast(ToastKind::Error, msg);
                        }
                    }
                },
                BgEvent::IndexDiagDone(res) => match res {
                    Ok(qr) => {
                        self.status_text = format!("空间索引诊断完成：发现 {} 条索引记录", qr.row_count);
                        self.index_diag_result = Some(qr);
                        self.index_diag_error = None;
                    }
                    Err(e) => {
                        self.status_text = format!("空间索引诊断失败：{e}");
                        self.index_diag_error = Some(e);
                    }
                },
                BgEvent::BiQueryDone(res) => match res {
                    Ok(qr) => {
                        self.status_text = format!("BI 数据查询完成：{} 行", qr.row_count);
                        if self.bi_x_col.is_empty() || !qr.columns.contains(&self.bi_x_col) {
                            self.bi_x_col = qr.columns.first().cloned().unwrap_or_default();
                        }
                        if self.bi_y_col.is_empty() || !qr.columns.contains(&self.bi_y_col) {
                            self.bi_y_col = qr.columns.iter().find(|col| {
                                qr.rows.iter().take(20).any(|row| row.get(*col).is_some_and(|v| v.as_f64().is_some()))
                            }).or_else(|| qr.columns.get(1)).cloned().unwrap_or_default();
                        }
                        self.bi_result = Some(qr);
                        self.bi_error = None;
                    }
                    Err(e) => {
                        self.status_text = format!("BI 查询失败：{e}");
                        self.bi_error = Some(e);
                    }
                },
                BgEvent::TableMetaLoaded { table, kind, items } => {
                    let list = match items {
                        Ok(v) => v,
                        Err(e) => vec![("读取失败".into(), e)],
                    };
                    match kind {
                        "indexes" => { self.table_indexes_cache.insert(table, list); }
                        "fks" => { self.table_fks_cache.insert(table, list); }
                        "partitions" => { self.table_partitions_cache.insert(table, list); }
                        _ => {}
                    }
                }
                BgEvent::TableEditorLoaded { table, cols, rows } => {
                    if self.tde_table == table {
                        self.tde_loading = false;
                        self.tde_edits.clear();
                        match (cols, rows) {
                            (Ok(c), Ok(qr)) => {
                                self.tde_cols = c;
                                self.tde_rows = qr.rows;
                                self.tde_error = None;
                            }
                            (Err(e), _) | (_, Err(e)) => {
                                self.tde_error = Some(e);
                            }
                        }
                    }
                }
                BgEvent::TableEditorSaved(res) => {
                    self.tde_saving = false;
                    match res {
                        Ok(n) => {
                            self.tde_edits.clear();
                            self.tde_error = None;
                            self.status_text = format!("表数据已提交更新：{n} 行");
                            let sc = self.tde_schema.clone();
                            let tb = self.tde_table.clone();
                            if !tb.is_empty() {
                                self.open_table_data_editor(sc, tb);
                            }
                        }
                        Err(e) => {
                            self.tde_error = Some(e.clone());
                            self.status_text = format!("保存表数据失败：{e}");
                        }
                    }
                }
                BgEvent::PostgisSecondaryColsLoaded { table, cols } => {
                    if self.pg_proc_secondary_table == table {
                        if let Ok(c) = cols {
                            self.pg_proc_secondary_geom_col = c
                                .iter()
                                .find(|col| sql_drafts::is_spatial_column_type(&col.data_type))
                                .map(|col| col.name.clone())
                                .unwrap_or_default();
                            self.pg_proc_secondary_cols = c;
                        }
                    }
                }
                BgEvent::ViewDefDone { title, result } => match result {
                    Ok(def) => {
                        self.open_sql_tab_with(title, def, false);
                    }
                    Err(e) => self.status_text = format!("读取视图定义失败：{e}"),
                },
                BgEvent::DdlExecDone(res) => match res {
                    Ok(msg) => {
                        self.gis_transfer_busy = false;
                        self.status_text = msg.clone();
                        self.refresh_tables();
                        self.push_toast(ToastKind::Success, msg);
                    }
                    Err(e) => {
                        self.gis_transfer_busy = false;
                        let msg = format!("DDL 执行失败：{e}");
                        self.status_text = msg.clone();
                        self.push_toast(ToastKind::Error, msg);
                    }
                },
                BgEvent::DatabasesLoaded { conn_id, databases } => {
                    if self.active_conn_id.as_deref() == Some(conn_id.as_str()) {
                        if let Ok(dbs) = databases {
                            self.databases = dbs;
                        }
                    }
                }
                BgEvent::MongoIoDone { ok, message, reload } => {
                    self.mongo_io_busy = false;
                    if ok && reload {
                        self.mongo_reload_pending = true;
                    }
                    self.status_text = message.clone();
                    self.push_toast(if ok { ToastKind::Success } else { ToastKind::Error }, message);
                }
                BgEvent::MongoIndexesLoaded(res) => {
                    self.mongo_indexes_loading = false;
                    match res {
                        Ok(list) => {
                            self.mongo_indexes = list;
                            self.mongo_indexes_error = None;
                        }
                        Err(e) => {
                            self.mongo_indexes_error = Some(e.clone());
                            self.status_text = format!("读取 MongoDB 索引失败：{e}");
                        }
                    }
                }
                BgEvent::MongoIndexCreated(res) => match res {
                    Ok(name) => {
                        self.push_toast(ToastKind::Success, format!("已创建空间索引 {name}"));
                        self.load_mongo_indexes();
                    }
                    Err(e) => {
                        self.mongo_indexes_loading = false;
                        self.mongo_indexes_error = Some(e.clone());
                        self.push_toast(ToastKind::Error, format!("创建 2dsphere 索引失败：{e}"));
                    }
                },
                BgEvent::MongoAiReply(res) => {
                    self.mongo_ai_busy = false;
                    match res {
                        Ok(text) => self.mongo_ai_reply = text,
                        Err(e) => self.mongo_ai_reply = format!("// 请求失败：{e}"),
                    }
                }
                BgEvent::SyncMappingLoaded { pair_key, result } => {
                    self.sync_mapping_loading = false;
                    if self.sync_mapping_key == pair_key {
                        match result {
                            Ok((src, dst)) => {
                                self.sync_mappings = src
                                    .iter()
                                    .map(|c| {
                                        let matched = dst.iter().any(|d| d.name == c.name);
                                        SyncMappingRow {
                                            source: c.name.clone(),
                                            target: c.name.clone(),
                                            enabled: dst.is_empty() || matched,
                                        }
                                    })
                                    .collect();
                                self.sync_progress = Some(if dst.is_empty() {
                                    format!("目标表不存在，将按 {} 个源字段自动建表", src.len())
                                } else {
                                    format!(
                                        "已加载字段映射：源 {} 列 / 目标 {} 列（同名匹配 {} 列，未匹配列默认不勾选）",
                                        src.len(),
                                        dst.len(),
                                        self.sync_mappings.iter().filter(|m| m.enabled).count()
                                    )
                                });
                            }
                            Err(e) => {
                                self.sync_mappings.clear();
                                self.sync_progress = Some(format!("加载字段映射失败：{e}"));
                            }
                        }
                    }
                }
                BgEvent::SyncProgress(msg) => {
                    self.sync_progress = Some(msg);
                }
                BgEvent::AiTestDone { ok, message } => {
                    self.ai_testing = false;
                    self.ai_modal.test_msg = Some(message.clone());
                    self.status_text = message.clone();
                    self.push_toast(if ok { ToastKind::Success } else { ToastKind::Error }, message);
                }
                BgEvent::AiSchemaTablesLoaded { schema, result } => {
                    self.ai_schema_tables_loading.remove(&schema);
                    match result {
                        Ok(rows) => {
                            self.ai_schema_tables.insert(schema.clone(), rows);
                            self.ai_schema_tables_errors.remove(&schema);
                        }
                        Err(e) => {
                            self.ai_schema_tables_errors.insert(schema, e);
                        }
                    }
                }
                BgEvent::AiReply { seq, result } => {
                    if seq == self.ai_request_seq {
                        self.ai_busy = false;
                        match result {
                            Ok(text) => {
                                let (explanation, sql) = split_ai_sql_reply(&text);
                                self.ai_result = Some(AiAssistantResult {
                                    task: self.ai_running_task.clone(),
                                    explanation,
                                    sql,
                                    original_sql: self.ai_running_original_sql.clone(),
                                });
                                self.status_text = "AI 回复已生成（仅草稿/解释，不会自动执行）".into();
                            }
                            Err(e) => {
                                let msg = format!("AI 请求失败：{e}");
                                self.status_text = msg.clone();
                                self.push_toast(ToastKind::Error, msg);
                            }
                        }
                    }
                }
                BgEvent::SchemaDiffDone(res) => match res {
                    Ok((display, ddl)) => {
                        self.diff_result_text = display;
                        self.diff_apply_sql = ddl;
                        self.status_text = format!("结构差异预览完成（{} 条 DDL）", db_core::backup::split_sql_script(&self.diff_apply_sql).len());
                    }
                    Err(e) => {
                        self.diff_result_text.clear();
                        self.diff_apply_sql.clear();
                        self.status_text = format!("结构差异预览失败：{e}");
                        self.push_toast(ToastKind::Error, format!("结构差异预览失败：{e}"));
                    }
                },
                BgEvent::AutomationDone { task_id, result } => {
                    self.auto_running.remove(&task_id);
                    let ok = result.is_ok();
                    let msg = match result {
                        Ok(m) => m,
                        Err(e) => e,
                    };
                    if let Some(t) = self.automations.iter_mut().find(|t| t.id == task_id) {
                        t.last_run_at = Some(Utc::now());
                        t.last_status = Some(msg.clone());
                    }
                    let _ = self.store.save_automations(&self.automations);
                    self.status_text = format!("自动化任务完成：{msg}");
                    self.push_toast(if ok { ToastKind::Success } else { ToastKind::Error }, msg);
                }
                BgEvent::BiChartsRefreshed(res) => match res {
                    Ok(items) => {
                        self.bi_dashboard_results.clear();
                        for (id, qr) in items {
                            self.bi_dashboard_results.insert(id, qr);
                        }
                        self.status_text = format!("仪表盘刷新完成（{} 个图表）", self.bi_saved_charts.len());
                    }
                    Err(e) => {
                        self.status_text = format!("仪表盘刷新失败：{e}");
                        self.push_toast(ToastKind::Error, format!("仪表盘刷新失败：{e}"));
                    }
                },
            }
            ctx.request_repaint();
        }
    }

    fn current_schema(&self) -> String {
        if !self.active_schema.trim().is_empty() {
            self.active_schema.clone()
        } else {
            self.effective_profile().as_ref().map(Self::default_schema).unwrap_or_else(|| "public".into())
        }
    }

    fn basemap_options(&self) -> Vec<(String, String, u8)> {
        let mut list: Vec<(String, String, u8)> = Vec::new();
        for (name, fallback_url, fallback_max) in [
            ("OpenStreetMap", "https://tile.openstreetmap.org/{z}/{x}/{y}.png", 19u8),
            ("CartoDB 浅色", "https://a.basemaps.cartocdn.com/light_all/{z}/{x}/{y}.png", 19u8),
            ("高德矢量", "https://webrd01.is.autonavi.com/appmaptile?lang=zh_cn&size=1&scale=1&style=8&x={x}&y={y}&z={z}", 18u8),
            ("Esri 影像", "https://server.arcgisonline.com/ArcGIS/rest/services/World_Imagery/MapServer/tile/{z}/{y}/{x}", 18u8),
        ] {
            if let Some(b) = self.basemaps.iter().find(|b| b.name == name) {
                if b.enabled {
                    list.push((b.name.clone(), b.url_template.clone(), b.max_zoom));
                }
            } else {
                list.push((name.to_string(), fallback_url.to_string(), fallback_max));
            }
        }
        for b in &self.basemaps {
            if b.enabled && !list.iter().any(|(n, _, _)| n == &b.name) {
                list.push((b.name.clone(), b.url_template.clone(), b.max_zoom));
            }
        }
        list
    }

    fn resolve_basemap(&self, name: &str) -> Option<ActiveBasemap> {
        if let Some(b) = self.basemaps.iter().find(|b| b.name == name) {
            if !b.enabled {
                return None;
            }
            return Some(ActiveBasemap {
                url: b.url_template.clone(),
                subdomains: b.subdomains.clone(),
                min_zoom: b.min_zoom,
                max_zoom: b.max_zoom,
                opacity: b.opacity,
            });
        }
        let (url, max_zoom) = match name {
            "OpenStreetMap" => ("https://tile.openstreetmap.org/{z}/{x}/{y}.png", 19u8),
            "CartoDB 浅色" => ("https://a.basemaps.cartocdn.com/light_all/{z}/{x}/{y}.png", 19u8),
            "高德矢量" => ("https://webrd01.is.autonavi.com/appmaptile?lang=zh_cn&size=1&scale=1&style=8&x={x}&y={y}&z={z}", 18u8),
            "Esri 影像" => ("https://server.arcgisonline.com/ArcGIS/rest/services/World_Imagery/MapServer/tile/{z}/{y}/{x}", 18u8),
            _ => return None,
        };
        Some(ActiveBasemap {
            url: url.to_string(),
            subdomains: String::new(),
            min_zoom: 0,
            max_zoom,
            opacity: 1.0,
        })
    }

    fn push_toast(&mut self, kind: ToastKind, text: impl Into<String>) {
        let text = text.into();
        let duration_secs = match kind {
            ToastKind::Error => 4.2,
            ToastKind::Warning => 3.6,
            ToastKind::Success | ToastKind::Info => 3.0,
        };
        self.toasts.push(ToastItem {
            kind,
            text,
            created_at: Instant::now(),
            duration_secs,
        });
        if self.toasts.len() > 4 {
            self.toasts.remove(0);
        }
    }

    fn render_toasts(&mut self, ctx: &egui::Context) {
        let now = Instant::now();
        self.toasts.retain(|t| now.duration_since(t.created_at).as_secs_f32() < t.duration_secs);
        if self.toasts.is_empty() {
            return;
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(120));
        let dark = self.dark_mode;
        let mut dismiss_idx: Option<usize> = None;
        egui::Area::new(egui::Id::new("wb_top_toasts"))
            .anchor(egui::Align2::CENTER_TOP, Vec2::new(0.0, 14.0))
            .order(egui::Order::Tooltip)
            .interactable(true)
            .show(ctx, |ui| {
                ui.vertical_centered(|ui| {
                    ui.spacing_mut().item_spacing.y = 6.0;
                    for (idx, toast) in self.toasts.iter().enumerate() {
                        let (icon, icon_col) = match toast.kind {
                            ToastKind::Success => (Icon::Check, BRAND_EMERALD),
                            ToastKind::Error => (Icon::X, BRAND_DANGER),
                            ToastKind::Warning => (Icon::AlertTriangle, BRAND_WARN),
                            ToastKind::Info => (Icon::Info, if dark { BRAND_SKY_DARK } else { BRAND_SKY }),
                        };
                        let bg = if dark { Color32::from_rgb(0x26, 0x2D, 0x2A) } else { Color32::WHITE };
                        let border = if dark { Color32::from_rgb(0x3D, 0x48, 0x43) } else { Color32::from_rgb(0xE2, 0xE7, 0xE1) };
                        let fg = if dark { Color32::from_rgb(0xE7, 0xED, 0xF4) } else { Color32::from_rgb(0x23, 0x29, 0x25) };
                        let resp = egui::Frame::new()
                            .fill(bg)
                            .stroke(Stroke::new(1.0_f32, border))
                            .corner_radius(CornerRadius::same(8))
                            .shadow(egui::epaint::Shadow {
                                offset: [0, 4],
                                blur: 12,
                                spread: 0,
                                color: Color32::from_black_alpha(if dark { 110 } else { 32 }),
                            })
                            .inner_margin(Margin::symmetric(14, 8))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 8.0;
                                    let (ir, _) = ui.allocate_exact_size(Vec2::splat(14.0), egui::Sense::hover());
                                    paint_icon(ui.painter(), ir, icon, icon_col);
                                    ui.label(RichText::new(&toast.text).size(12.0).color(fg));
                                });
                            })
                            .response;
                        if resp.clicked() {
                            dismiss_idx = Some(idx);
                        }
                    }
                });
            });
        if let Some(idx) = dismiss_idx {
            if idx < self.toasts.len() {
                self.toasts.remove(idx);
            }
        }
    }

    fn run_active_query(&mut self) {
        let Some(profile) = self.effective_profile() else {
            let msg = "请先在左侧选择或新建数据库连接";
            self.status_text = msg.into();
            self.push_toast(ToastKind::Warning, msg);
            return;
        };
        let Some(tab) = self.tabs.get_mut(self.active_tab_idx) else {
            return;
        };
        let (sql_source, is_selection) = if let Some((a, b)) = self.sql_selection_range {
            if a != b {
                let (bs, be) = sql_drafts::char_range_to_byte_range(&tab.sql, a, b);
                let slice = tab.sql.get(bs..be).map(str::trim).unwrap_or("");
                if !slice.is_empty() {
                    (slice.to_string(), true)
                } else {
                    (tab.sql.clone(), false)
                }
            } else {
                (tab.sql.clone(), false)
            }
        } else {
            (tab.sql.clone(), false)
        };
        let stmts = sql_drafts::split_sql_statements(&sql_source);
        if stmts.is_empty() {
            let msg = "请输入要执行的 SQL 语句";
            self.status_text = msg.into();
            self.push_toast(ToastKind::Warning, msg);
            return;
        }
        let has_non_readonly = stmts.iter().any(|s| ai_core::classify_sql_risk(s) != ai_core::SqlRisk::ReadOnly);
        if self.sql_read_only && has_non_readonly {
            let msg = "当前连接已开启「只读保护锁」，禁止执行写入或 DDL 语句。";
            tab.error = Some(msg.into());
            self.status_text = "已拦截写入/高危 SQL".into();
            self.push_toast(ToastKind::Warning, msg);
            return;
        }
        let has_destructive = stmts.iter().any(|s| ai_core::classify_sql_risk(s) == ai_core::SqlRisk::Destructive);
        let is_prod = self.sql_exec_mode == "生产";
        let tab_id = tab.id.clone();
        if has_destructive || (is_prod && has_non_readonly) {
            let mut reasons = Vec::new();
            if is_prod {
                reasons.push("当前处于「生产」执行环境，写入或结构变更操作需要二次确认。".to_string());
            }
            if has_destructive {
                reasons.push("包含高危语句（如 DROP / TRUNCATE / ALTER 或无 WHERE 条件的 DELETE）。".to_string());
            }
            let preview_sql = if sql_source.chars().count() > 260 {
                format!("{}…", sql_source.chars().take(260).collect::<String>())
            } else {
                sql_source
            };
            self.pending_dangerous_sql = Some(PendingDangerousSql {
                profile,
                tab_id,
                stmts,
                is_selection,
                is_prod,
                reasons,
                preview_sql,
            });
            self.modal = ActiveModal::ConfirmDangerousSql;
            return;
        }
        self.execute_sql_statements_now(profile, tab_id, stmts, is_selection);
    }

    fn execute_sql_statements_now(
        &mut self,
        profile: ConnectionProfile,
        tab_id: String,
        stmts: Vec<String>,
        is_selection: bool,
    ) {
        if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) {
            tab.running = true;
            tab.error = None;
        }
        let max_rows = self.query_limit;
        let tx = self.tx.clone();
        self.status_text = if is_selection {
            format!("正在执行选中 SQL（{} 条语句）...", stmts.len())
        } else if stmts.len() > 1 {
            format!("正在依次执行 {} 条 SQL 语句...", stmts.len())
        } else {
            "正在执行查询...".into()
        };
        let tab_id_key = tab_id.clone();
        let handle = self.rt.spawn(async move {
            let mut results = Vec::with_capacity(stmts.len());
            for stmt in stmts {
                let step_started = std::time::Instant::now();
                let res = db_core::execute_query(&profile, &stmt, max_rows)
                    .await
                    .map_err(|e| e.to_string());
                let elapsed = step_started.elapsed().as_millis() as u64;
                let duration_ms = match &res {
                    Ok(qr) => qr.duration_ms.max(elapsed),
                    Err(_) => elapsed,
                };
                let is_err = res.is_err();
                results.push(StatementResult { sql: stmt, result: res, duration_ms });
                if is_err {
                    break;
                }
            }
            let _ = tx.send(BgEvent::QueryDone { tab_id, results });
        });
        if let Some(prev) = self.running_query_aborts.insert(tab_id_key, handle.abort_handle()) {
            prev.abort();
        }
    }

    fn cancel_active_query(&mut self) {
        if let Some(tab) = self.tabs.get_mut(self.active_tab_idx) {
            if let Some(ah) = self.running_query_aborts.remove(&tab.id) {
                ah.abort();
            }
            tab.running = false;
            tab.error = Some("已取消当前 SQL 执行".into());
            self.status_text = "已取消当前 SQL 执行".into();
            self.push_toast(ToastKind::Info, "已取消当前 SQL 执行");
        }
    }

    fn refresh_databases(&mut self) {
        let Some(profile) = self.active_profile().cloned() else { return };
        let Some(sql) = sql_drafts::build_list_databases_sql(profile.engine) else {
            self.databases.clear();
            return;
        };
        let tx = self.tx.clone();
        let conn_id = profile.id.clone();
        self.rt.spawn(async move {
            let res = db_core::execute_query(&profile, &sql, 200)
                .await
                .map(|qr| {
                    qr.rows
                        .iter()
                        .filter_map(|row| row.values().next().and_then(|v| v.as_str()).map(|s| s.to_string()))
                        .collect::<Vec<_>>()
                })
                .map_err(|e| e.to_string());
            let _ = tx.send(BgEvent::DatabasesLoaded { conn_id, databases: res });
        });
    }

    fn refresh_schemas_and_tables(&mut self) {
        self.refresh_schemas_and_tables_with_schema(None);
    }

    fn refresh_schemas_and_tables_with_schema(&mut self, preferred_schema: Option<String>) {
        let Some(profile) = self.effective_profile() else { return };
        self.active_schema = match preferred_schema {
            Some(sc) if !sc.trim().is_empty() => sc,
            _ => Self::default_schema(&profile),
        };
        let tx = self.tx.clone();
        let conn_id = profile.id.clone();
        let p_clone = profile.clone();
        self.rt.spawn(async move {
            let res = db_core::list_schemas(&p_clone).await.map_err(|e| e.to_string());
            let _ = tx.send(BgEvent::SchemasLoaded { conn_id, schemas: res });
        });
        if self.databases.is_empty() {
            self.refresh_databases();
        }
        self.refresh_tables();
    }

    fn refresh_agent_preview(&mut self) {
        let mut handles: Vec<gis_agent::LayerHandle> = self.agent_session.handles.values().cloned().collect();
        handles.sort_by_key(|h| {
            let prefix = if h.id.starts_with('L') { 0 } else { 1 };
            let num = h.id[1..].parse::<usize>().unwrap_or(0);
            (prefix, num)
        });
        let palette = [
            Color32::from_rgb(0x16, 0x77, 0xFF),
            Color32::from_rgb(0xFA, 0x8C, 0x16),
            Color32::from_rgb(0x52, 0xC4, 0x1A),
            Color32::from_rgb(0xEB, 0x2F, 0x96),
            Color32::from_rgb(0x72, 0x2E, 0xD1),
            Color32::from_rgb(0x13, 0xC2, 0xC2),
        ];
        let mut layers: Vec<MapLayer> = Vec::new();
        for (idx, h) in handles.iter().enumerate() {
            let Ok(info) = gis_core::gdal_ffi::gdal_inspect(&gis_core::gdal_ffi::GdalInspectRequest {
                path: h.path.clone(), open_options: Vec::new(), gdal_bin: None, env: BTreeMap::new(),
            }) else { continue };
            let Some(first_layer) = info.layers.first() else { continue };
            let Ok(prev) = gis_core::gdal_ffi::gdal_preview_attributes(&gis_core::gdal_ffi::GdalPreviewRequest {
                path: h.path.clone(),
                layer_name: first_layer.name.clone(),
                limit: 100_000,
                max_bytes: Some(512 * 1024 * 1024),
                open_options: Vec::new(),
                gdal_bin: None,
                env: BTreeMap::new(),
            }) else { continue };
            layers.push(MapLayer {
                name: format!("{} · {}", h.id, h.label),
                geometries: prev.geometries,
                properties: prev.rows,
                feature_colors: Vec::new(),
                heatmap: false,
                color: palette[idx % palette.len()],
                visible: true,
            });
        }
        if !layers.is_empty() {
            self.agent_map_state.fit_layers(&layers, Vec2::new(430.0, 150.0));
        }
        self.agent_map_layers = layers;
    }

    fn refresh_tables(&mut self) {
        let Some(profile) = self.effective_profile() else { return };
        self.tables_loading = true;
        self.tables_error = None;
        let tx = self.tx.clone();
        let conn_id = profile.id.clone();
        let schema = self.current_schema();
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
        let schema = self.current_schema();
        self.selected_table = Some(table.clone());
        self.rt.spawn(async move {
            let res = db_core::list_columns(&profile, &schema, &table)
                .await
                .map_err(|e| e.to_string());
            let _ = tx.send(BgEvent::ColumnsLoaded { table, columns: res });
        });
    }

    fn open_layer_health_picker(&mut self) {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("矢量文件", &["gpkg", "shp", "geojson", "geojsonl", "fgb", "kml", "tab", "gml"])
            .pick_file()
        {
            let path_str = path.display().to_string();
            self.layer_health_path = path_str.clone();
            self.layer_health_inspect = None;
            self.layer_health_invalid = None;
            self.layer_health_error = None;
            self.drawer = RightDrawer::LayerHealth;
            self.status_text = format!("正在体检矢量文件：{path_str}");
            let tx = self.tx.clone();
            self.rt.spawn_blocking(move || {
                let inspect = gis_core::gdal_ffi::gdal_inspect(&gis_core::gdal_ffi::GdalInspectRequest {
                    path: path_str.clone(),
                    open_options: Vec::new(),
                    gdal_bin: None,
                    env: BTreeMap::new(),
                })
                .map_err(|e| e.to_string());
                let invalid_count = gis_core::spatial_ops::geos_single_layer_op(&gis_core::spatial_ops::GeosSingleLayerOpRequest {
                    operation: "check_geometry".into(),
                    input_path: path_str.clone(),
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
                })
                .ok()
                .map(|r| r.invalid_count);
                let _ = tx.send(BgEvent::LayerHealthDone {
                    path: path_str,
                    inspect,
                    invalid_count,
                });
            });
        }
    }

    fn open_named_draft(&mut self, kind: &str, title: String, prompt: String, default_val: String, schema: String, target: String) {
        self.named_draft_kind = kind.into();
        self.named_draft_title = title;
        self.named_draft_prompt = prompt;
        self.named_draft_value = default_val;
        self.named_draft_schema = schema;
        self.named_draft_target = target;
        self.modal = ActiveModal::NamedSqlDraft;
    }

    fn open_sql_tab_with(&mut self, title: String, sql: String, auto_run: bool) {
        let conn_id = self.active_conn_id.clone();
        let db_override = self.active_db_override.clone();
        let schema = self.current_schema();
        self.tabs.push(SqlTab {
            id: Uuid::new_v4().to_string(),
            title,
            sql,
            result: None,
            results: Vec::new(),
            active_result_idx: 0,
            error: None,
            running: false,
            conn_id,
            db_override,
            schema,
        });
        self.active_tab_idx = self.tabs.len() - 1;
        self.workspace = WorkspaceMode::SqlEditor;
        if auto_run {
            self.run_active_query();
        }
    }

    fn capture_active_tab_context(&mut self) {
        let conn = self.active_conn_id.clone();
        let db = self.active_db_override.clone();
        let schema = self.current_schema();
        if let Some(tab) = self.tabs.get_mut(self.active_tab_idx) {
            tab.conn_id = conn;
            tab.db_override = db;
            tab.schema = schema;
        }
    }

    fn restore_active_tab_context(&mut self) {
        let Some(tab) = self.tabs.get(self.active_tab_idx).cloned() else {
            return;
        };
        let target_conn = tab.conn_id.clone();
        let target_db = tab.db_override.clone();
        let mut target_schema = tab.schema.clone();
        if target_schema.trim().is_empty() {
            target_schema = target_conn
                .as_ref()
                .and_then(|id| self.connections.iter().find(|c| &c.id == id))
                .map(Self::default_schema)
                .unwrap_or_else(|| "public".into());
        }
        let conn_changed = self.active_conn_id != target_conn;
        let db_changed = self.active_db_override != target_db;
        let schema_changed = self.current_schema() != target_schema;
        if conn_changed {
            self.active_conn_id = target_conn;
            self.databases.clear();
        }
        self.active_db_override = target_db;
        self.active_schema = target_schema.clone();
        if conn_changed || db_changed {
            self.schemas.clear();
            self.tables.clear();
            self.tables_error = None;
            self.expanded_tables.clear();
            self.expanded_table_subs.clear();
            self.table_indexes_cache.clear();
            self.table_fks_cache.clear();
            self.table_partitions_cache.clear();
            self.selected_table = None;
            self.selected_columns.clear();
            self.refresh_schemas_and_tables_with_schema(Some(target_schema.clone()));
        } else if schema_changed {
            self.refresh_tables();
        }
        if let Some(t) = self.tabs.get_mut(self.active_tab_idx) {
            t.schema = target_schema;
        }
        self.sql_selection_range = None;
        self.result_filter.clear();
    }

    fn switch_sql_tab_to(&mut self, idx: usize) {
        if idx >= self.tabs.len() || idx == self.active_tab_idx {
            return;
        }
        self.active_tab_idx = idx;
        self.restore_active_tab_context();
    }

    fn new_sql_tab(&mut self) {
        let n = self.tabs.len() + 1;
        self.open_sql_tab_with(format!("查询 {n}"), String::new(), false);
    }

    fn rebuild_spatial_preview_layer(&mut self) {
        let Some(qr) = self.tabs.get(self.active_tab_idx).and_then(|t| t.result.as_ref()) else {
            self.spatial_preview_layer = None;
            self.spatial_preview_legend.clear();
            self.spatial_preview_notice = None;
            self.map_state.selected_feature = None;
            return;
        };
        let geom_cols = sql_drafts::find_geometry_columns(qr);
        if self.spatial_preview_col.is_empty() || !geom_cols.contains(&self.spatial_preview_col) {
            self.spatial_preview_col = geom_cols.first().cloned().unwrap_or_default();
        }
        if self.spatial_preview_col.is_empty() {
            self.spatial_preview_layer = None;
            self.spatial_preview_legend.clear();
            self.spatial_preview_notice = None;
            self.map_state.selected_feature = None;
            return;
        }
        let col = self.spatial_preview_col.clone();
        let attr_cols: Vec<String> = qr.columns.iter().filter(|c| !geom_cols.contains(*c)).cloned().collect();
        if (self.spatial_preview_renderer == "分类渲染" || self.spatial_preview_renderer == "分级渲染")
            && (self.spatial_preview_theme_col.is_empty() || !attr_cols.contains(&self.spatial_preview_theme_col))
        {
            self.spatial_preview_theme_col = attr_cols.first().cloned().unwrap_or_default();
        }

        let active_sql = self.tabs.get(self.active_tab_idx).map(|t| t.sql.as_str()).unwrap_or("");
        let sql_zxy = mvt::extract_zxy_from_sql(active_sql);
        let manual_zxy: Option<(u32, u32, u32)> = match (
            self.mvt_z_input.trim().parse::<u32>(),
            self.mvt_x_input.trim().parse::<u32>(),
            self.mvt_y_input.trim().parse::<u32>(),
        ) {
            (Ok(z), Ok(x), Ok(y)) if z <= 22 && (x as u64) < (1u64 << z) && (y as u64) < (1u64 << z) => Some((z, x, y)),
            _ => None,
        };
        let fallback_zxy = manual_zxy.or(sql_zxy);

        // Detect geometry class from sample rows (supports both WKT/GeoJSON and MVT columns).
        let mut detected_classes: Vec<spatial_preview::SpatialGeometryClass> = Vec::new();
        for sample_idx in spatial_preview::sample_spatial_preview_row_indices(qr.rows.len(), 32) {
            let Some(row) = qr.rows.get(sample_idx) else { continue };
            let Some(cell_val) = row.get(&col) else { continue };
            if mvt::is_mvt_value(cell_val) {
                let row_zxy = mvt::read_row_tile_zxy(row).or(fallback_zxy);
                if let Some(tile) = mvt::decode_mvt_from_value(cell_val, row_zxy) {
                    for feat in &tile.features {
                        if let Some(ty) = feat.geometry.get("type").and_then(|v| v.as_str()) {
                            let class = spatial_preview::classify_spatial_geometry_type(ty);
                            if !detected_classes.contains(&class) {
                                detected_classes.push(class);
                            }
                        }
                    }
                }
            } else if let Some(g) = sql_drafts::parse_geometry_to_geojson(cell_val) {
                if let Some(ty) = g.get("type").and_then(|v| v.as_str()) {
                    let class = spatial_preview::classify_spatial_geometry_type(ty);
                    if !detected_classes.contains(&class) {
                        detected_classes.push(class);
                    }
                }
            }
        }
        let geometry_class = if detected_classes.len() == 1 {
            detected_classes[0]
        } else {
            spatial_preview::SpatialGeometryClass::Mixed
        };
        let preview_limit = spatial_preview::spatial_preview_feature_limit(geometry_class);
        let row_indices = spatial_preview::sample_spatial_preview_row_indices(qr.rows.len(), preview_limit);
        let sampled_rows = row_indices.len() < qr.rows.len();

        let mut raw_features: Vec<(Value, serde_json::Map<String, Value>)> = Vec::new();
        let mut mvt_detected = false;
        let mut layer_set = BTreeSet::new();
        for row_idx in &row_indices {
            let Some(row) = qr.rows.get(*row_idx) else { continue };
            let Some(cell_val) = row.get(&col) else { continue };
            if mvt::is_mvt_value(cell_val) {
                mvt_detected = true;
                let row_zxy = mvt::read_row_tile_zxy(row).or(fallback_zxy);
                if let Some(tile) = mvt::decode_mvt_from_value(cell_val, row_zxy) {
                    for ln in &tile.layers {
                        if !ln.is_empty() {
                            layer_set.insert(ln.clone());
                        }
                    }
                    for feat in tile.features {
                        if !self.mvt_layer_filter.is_empty() && feat.layer_name != self.mvt_layer_filter {
                            continue;
                        }
                        let mut p = feat.properties;
                        for ac in &attr_cols {
                            if !p.contains_key(ac) {
                                if let Some(v) = row.get(ac) {
                                    p.insert(ac.clone(), v.clone());
                                }
                            }
                        }
                        raw_features.push((feat.geometry, p));
                    }
                    continue;
                }
            }
            if let Some(g) = sql_drafts::parse_geometry_to_geojson(cell_val) {
                let mut p = serde_json::Map::new();
                for ac in &attr_cols {
                    if let Some(v) = row.get(ac) {
                        p.insert(ac.clone(), v.clone());
                    }
                }
                raw_features.push((g, p));
            }
        }

        // Preserve full geometry vertices in memory so zooming in never loses detail;
        // viewport bbox culling and cached triangulation in map_view keep panning smooth.
        let mut geoms = Vec::with_capacity(raw_features.len());
        let mut props = Vec::with_capacity(raw_features.len());
        for (geometry, properties) in raw_features {
            if !geometry.is_null() {
                geoms.push(geometry);
                props.push(properties);
            }
        }

        let mut notices: Vec<String> = Vec::new();
        if sampled_rows {
            notices.push(format!(
                "当前结果 {} 行，按{}预览上限均匀采样渲染 {} 个要素",
                qr.rows.len(),
                geometry_class.label(),
                row_indices.len()
            ));
        }
        if qr.rows.is_empty() {
            notices.clear();
        }
        self.spatial_preview_notice = if notices.is_empty() { None } else { Some(notices.join("；")) };

        self.mvt_is_active = mvt_detected;
        self.mvt_layers_available = layer_set.into_iter().collect();
        if mvt_detected {
            if !self.mvt_layer_filter.is_empty() && !self.mvt_layers_available.contains(&self.mvt_layer_filter) {
                self.mvt_layer_filter.clear();
            }
            if self.mvt_z_input.is_empty() && self.mvt_x_input.is_empty() && self.mvt_y_input.is_empty() {
                if let Some((z, x, y)) = sql_zxy {
                    self.mvt_z_input = z.to_string();
                    self.mvt_x_input = x.to_string();
                    self.mvt_y_input = y.to_string();
                }
            }
        } else {
            self.mvt_layers_available.clear();
            self.mvt_layer_filter.clear();
        }

        let mut feature_colors = Vec::new();
        let mut legend: Vec<(String, Color32)> = Vec::new();
        let mut heatmap = false;
        let theme_col = self.spatial_preview_theme_col.clone();

        match self.spatial_preview_renderer.as_str() {
            "分类渲染" if !theme_col.is_empty() => {
                let palette = [
                    Color32::from_rgb(0x16, 0x77, 0xFF),
                    Color32::from_rgb(0x10, 0xB9, 0x81),
                    Color32::from_rgb(0xF5, 0x9E, 0x0B),
                    Color32::from_rgb(0xEF, 0x44, 0x44),
                    Color32::from_rgb(0x8B, 0x5C, 0xF6),
                    Color32::from_rgb(0x06, 0xB6, 0xD4),
                    Color32::from_rgb(0xEC, 0x48, 0x99),
                    Color32::from_rgb(0x84, 0xCC, 0x16),
                ];
                let other_col = Color32::from_rgb(0x94, 0xA3, 0xB8);
                let mut cat_map: BTreeMap<String, Color32> = BTreeMap::new();
                let mut has_other = false;
                for p in &props {
                    let key = sql_drafts::format_cell_text(p.get(&theme_col));
                    let c = if let Some(&existing) = cat_map.get(&key) {
                        existing
                    } else if cat_map.len() < palette.len() {
                        let c = palette[cat_map.len()];
                        cat_map.insert(key.clone(), c);
                        legend.push((key, c));
                        c
                    } else {
                        has_other = true;
                        other_col
                    };
                    feature_colors.push(c);
                }
                if has_other {
                    legend.push(("其他".into(), other_col));
                }
            }
            "分级渲染" if !theme_col.is_empty() => {
                let ramp = [
                    Color32::from_rgb(0xFE, 0xF0, 0x8A),
                    Color32::from_rgb(0xFD, 0xBA, 0x74),
                    Color32::from_rgb(0xF9, 0x73, 0x16),
                    Color32::from_rgb(0xDC, 0x26, 0x26),
                    Color32::from_rgb(0x7F, 0x1D, 0x1D),
                ];
                let nums: Vec<Option<f64>> = props
                    .iter()
                    .map(|p| p.get(&theme_col).and_then(|v| v.as_f64().or_else(|| v.as_str().and_then(|s| s.trim().parse::<f64>().ok()))))
                    .collect();
                let mut min_v = f64::INFINITY;
                let mut max_v = f64::NEG_INFINITY;
                for v in nums.iter().flatten() {
                    if v.is_finite() {
                        if *v < min_v { min_v = *v; }
                        if *v > max_v { max_v = *v; }
                    }
                }
                if min_v.is_finite() && max_v.is_finite() {
                    let span = (max_v - min_v).max(1e-9);
                    for n in &nums {
                        let c = match n {
                            Some(v) if v.is_finite() => {
                                let t = ((*v - min_v) / span).clamp(0.0, 0.9999);
                                ramp[(t * ramp.len() as f64) as usize]
                            }
                            _ => Color32::from_rgb(0x94, 0xA3, 0xB8),
                        };
                        feature_colors.push(c);
                    }
                    for (idx, &c) in ramp.iter().enumerate() {
                        let lo = min_v + span * (idx as f64 / ramp.len() as f64);
                        let hi = min_v + span * ((idx + 1) as f64 / ramp.len() as f64);
                        legend.push((format!("{lo:.2} ~ {hi:.2}"), c));
                    }
                }
            }
            "热力图" => {
                heatmap = true;
                legend.push(("低密度".into(), Color32::from_rgb(250, 204, 21)));
                legend.push(("中密度".into(), Color32::from_rgb(249, 115, 22)));
                legend.push(("高密度".into(), Color32::from_rgb(220, 38, 38)));
            }
            _ => {}
        }

        let layer = MapLayer {
            name: col,
            geometries: geoms,
            properties: props,
            feature_colors,
            heatmap,
            color: BRAND_SKY,
            visible: true,
        };
        self.spatial_preview_legend = legend;
        self.map_state.selected_feature = None;
        self.map_state.fit_layers(std::slice::from_ref(&layer), Vec2::new(960.0, 560.0));
        self.spatial_preview_layer = Some(layer);
    }

    fn open_spatial_preview(&mut self, preferred_col: Option<String>) {
        if let Some(c) = preferred_col {
            self.spatial_preview_col = c;
        }
        self.rebuild_spatial_preview_layer();
        self.drawer = RightDrawer::SpatialPreview;
    }

    fn load_table_sub_meta(&mut self, table: String, kind: &'static str) {
        let Some(profile) = self.active_profile().cloned() else { return; };
        let schema = self.current_schema();
        let sql_opt = match kind {
            "indexes" => sql_drafts::build_table_indexes_sql(profile.engine, &schema, &table),
            "fks" => sql_drafts::build_table_foreign_keys_sql(profile.engine, &schema, &table),
            "partitions" => sql_drafts::build_table_partitions_sql(profile.engine, &schema, &table),
            _ => None,
        };
        let Some(sql) = sql_opt else {
            let _ = self.tx.send(BgEvent::TableMetaLoaded { table, kind, items: Ok(Vec::new()) });
            return;
        };
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let res = db_core::execute_query(&profile, &sql, 200).await.map_err(|e| e.to_string()).map(|qr| {
                qr.rows
                    .into_iter()
                    .map(|row| {
                        let name = row
                            .get("name")
                            .or_else(|| row.get("table"))
                            .or_else(|| row.values().next())
                            .map(|v| sql_drafts::format_cell_text(Some(v)))
                            .unwrap_or_default();
                        let detail = row
                            .get("detail")
                            .or_else(|| row.get("from"))
                            .or_else(|| row.values().nth(1))
                            .map(|v| sql_drafts::format_cell_text(Some(v)))
                            .unwrap_or_default();
                        (name, detail)
                    })
                    .collect()
            });
            let _ = tx.send(BgEvent::TableMetaLoaded { table, kind, items: res });
        });
    }

    fn open_postgis_processing(&mut self, schema: String, table: String) {
        self.pg_proc_schema = schema;
        self.pg_proc_table = table.clone();
        self.pg_proc_op = sql_drafts::PostgisOp::Buffer;
        self.pg_proc_param = "100".into();
        self.pg_proc_group_by.clear();
        self.pg_proc_output_col = "result_geom".into();
        self.pg_proc_secondary_table.clear();
        self.pg_proc_secondary_cols.clear();
        self.pg_proc_secondary_geom_col.clear();
        self.pg_proc_error = None;
        if self.selected_table.as_deref() == Some(table.as_str()) && !self.selected_columns.is_empty() {
            self.pg_proc_geom_col = self
                .selected_columns
                .iter()
                .find(|c| sql_drafts::is_spatial_column_type(&c.data_type))
                .map(|c| c.name.clone())
                .unwrap_or_default();
        } else {
            self.pg_proc_geom_col.clear();
            self.load_columns(table);
        }
        self.modal = ActiveModal::PostgisProcessing;
    }

    fn load_postgis_secondary_cols(&mut self, table: String) {
        let Some(profile) = self.active_profile().cloned() else { return; };
        let schema = self.pg_proc_schema.clone();
        self.pg_proc_secondary_table = table.clone();
        self.pg_proc_secondary_cols.clear();
        self.pg_proc_secondary_geom_col.clear();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let sc = if schema.trim().is_empty() { "public" } else { schema.trim() };
            let res = db_core::list_columns(&profile, sc, &table).await.map_err(|e| e.to_string());
            let _ = tx.send(BgEvent::PostgisSecondaryColsLoaded { table, cols: res });
        });
    }

    fn open_table_data_editor(&mut self, schema: String, table: String) {
        let Some(profile) = self.active_profile().cloned() else {
            self.status_text = "请先选择数据库连接".into();
            return;
        };
        self.tde_schema = schema.clone();
        self.tde_table = table.clone();
        self.tde_edits.clear();
        self.tde_loading = true;
        self.tde_saving = false;
        self.tde_error = None;
        self.modal = ActiveModal::TableDataEditor;
        let sql = sql_drafts::build_preview_sql(profile.engine, &schema, &table, 100);
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let sc = if schema.trim().is_empty() { "public" } else { schema.trim() };
            let cols = db_core::list_columns(&profile, sc, &table).await.map_err(|e| e.to_string());
            let rows = db_core::execute_query(&profile, &sql, 100).await.map_err(|e| e.to_string());
            let _ = tx.send(BgEvent::TableEditorLoaded { table, cols, rows });
        });
    }

    fn render_menu_bar(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let dark = self.dark_mode;
        let muted = if dark { Color32::from_rgb(0x9A, 0xAA, 0xBC) } else { Color32::from_rgb(0x58, 0x62, 0x5D) };
        let fg = if dark { Color32::from_rgb(0xEE, 0xF3, 0xF8) } else { Color32::from_rgb(0x23, 0x29, 0x25) };
        let hover_bg = if dark { Color32::from_rgb(0x31, 0x39, 0x36) } else { Color32::from_rgb(0xED, 0xF1, 0xED) };
        let is_max = ctx.input(|i| i.viewport().maximized.unwrap_or(false));

        let bar_h = 32.0_f32;
        let controls_w = 46.0_f32 * 3.0;
        let (bar_rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width().max(200.0), bar_h), egui::Sense::hover());

        // Left: File / Edit / View / Window
        let menu_max_w = (bar_rect.width() - controls_w).max(160.0);
        let menu_rect = egui::Rect::from_min_size(bar_rect.min, Vec2::new(menu_max_w, bar_h));
        let mut menu_end_x = bar_rect.left() + 8.0;
        ui.allocate_new_ui(egui::UiBuilder::new().max_rect(menu_rect), |ui| {
            ui.horizontal_centered(|ui| {
                ui.add_space(4.0);
                ui.spacing_mut().item_spacing.x = 2.0;
                ui.style_mut().visuals.widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
                ui.style_mut().visuals.widgets.inactive.bg_stroke = Stroke::NONE;
                ui.style_mut().visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, muted);
                ui.style_mut().visuals.widgets.hovered.weak_bg_fill = hover_bg;
                ui.style_mut().visuals.widgets.hovered.bg_stroke = Stroke::NONE;
                ui.style_mut().visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, fg);
                ui.style_mut().visuals.widgets.open.weak_bg_fill = hover_bg;
                ui.style_mut().visuals.widgets.open.bg_stroke = Stroke::NONE;
                ui.style_mut().visuals.widgets.open.fg_stroke = Stroke::new(1.0_f32, fg);
                ui.style_mut().visuals.widgets.inactive.corner_radius = CornerRadius::same(4);
                ui.style_mut().visuals.widgets.hovered.corner_radius = CornerRadius::same(4);
                ui.style_mut().visuals.widgets.open.corner_radius = CornerRadius::same(4);
                ui.style_mut().spacing.button_padding = Vec2::new(8.0, 4.0);

                ui.menu_button(RichText::new("File").size(13.0), |ui| {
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
                ui.menu_button(RichText::new("Edit").size(13.0), |ui| {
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
                    ui.separator();
                    if ui.button("搜索数据库对象...").clicked() {
                        self.obj_search_query.clear();
                        self.modal = ActiveModal::ObjectSearch;
                        ui.close_menu();
                    }
                });
                ui.menu_button(RichText::new("View").size(13.0), |ui| {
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
                ui.menu_button(RichText::new("Window").size(13.0), |ui| {
                    if ui.button("GIS AI (54 工具)").clicked() { self.toggle_drawer(RightDrawer::GisAgent); ui.close_menu(); }
                    if ui.button("AI 助手").clicked() { self.toggle_drawer(RightDrawer::AiAssistant); ui.close_menu(); }
                    if ui.button("BI 图表 / 仪表盘").clicked() { self.toggle_drawer(RightDrawer::BiCharts); ui.close_menu(); }
                    if ui.button("关闭右侧抽屉").clicked() { self.drawer = RightDrawer::None; ui.close_menu(); }
                });
                menu_end_x = ui.min_rect().right();
            });
        });

        // Middle: draggable title strip (double-click to toggle maximize)
        let drag_rect = egui::Rect::from_min_max(
            egui::pos2(menu_end_x, bar_rect.top()),
            egui::pos2((bar_rect.right() - controls_w).max(menu_end_x), bar_rect.bottom()),
        );
        if drag_rect.width() > 4.0 {
            let drag_resp = ui.interact(drag_rect, ui.id().with("win_drag_strip"), egui::Sense::click_and_drag());
            if drag_resp.drag_started_by(egui::PointerButton::Primary) {
                ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
            }
            if drag_resp.double_clicked() {
                ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!is_max));
            }
        }

        // Right: Windows-style caption buttons (46px × 32px each)
        let close_rect = egui::Rect::from_min_size(egui::pos2(bar_rect.right() - 46.0, bar_rect.top()), Vec2::new(46.0, bar_h));
        let max_rect = egui::Rect::from_min_size(egui::pos2(close_rect.left() - 46.0, bar_rect.top()), Vec2::new(46.0, bar_h));
        let min_rect = egui::Rect::from_min_size(egui::pos2(max_rect.left() - 46.0, bar_rect.top()), Vec2::new(46.0, bar_h));

        let min_resp = ui
            .interact(min_rect, ui.id().with("win_btn_min"), egui::Sense::click())
            .on_hover_text("最小化窗口");
        if min_resp.hovered() {
            ui.painter().rect_filled(min_rect, 0.0, hover_bg);
        }
        let min_col = if min_resp.hovered() { fg } else { muted };
        let mc = min_rect.center();
        ui.painter().line_segment([egui::pos2(mc.x - 5.0, mc.y), egui::pos2(mc.x + 5.0, mc.y)], Stroke::new(1.0_f32, min_col));
        if min_resp.clicked() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
        }

        let max_resp = ui
            .interact(max_rect, ui.id().with("win_btn_max"), egui::Sense::click())
            .on_hover_text(if is_max { "还原窗口" } else { "最大化窗口" });
        if max_resp.hovered() {
            ui.painter().rect_filled(max_rect, 0.0, hover_bg);
        }
        let max_col = if max_resp.hovered() { fg } else { muted };
        let xc = max_rect.center();
        if is_max {
            ui.painter().rect_stroke(egui::Rect::from_center_size(egui::pos2(xc.x + 1.5, xc.y - 1.5), Vec2::splat(8.0)), 0.0, Stroke::new(1.0_f32, max_col), egui::StrokeKind::Middle);
            ui.painter().rect_filled(egui::Rect::from_center_size(egui::pos2(xc.x - 1.5, xc.y + 1.5), Vec2::splat(8.0)), 0.0, if max_resp.hovered() { hover_bg } else if dark { Color32::from_rgb(0x1E, 0x24, 0x22) } else { Color32::from_rgb(0xF4, 0xF6, 0xF2) });
            ui.painter().rect_stroke(egui::Rect::from_center_size(egui::pos2(xc.x - 1.5, xc.y + 1.5), Vec2::splat(8.0)), 0.0, Stroke::new(1.0_f32, max_col), egui::StrokeKind::Middle);
        } else {
            ui.painter().rect_stroke(egui::Rect::from_center_size(xc, Vec2::splat(9.5)), 0.0, Stroke::new(1.0_f32, max_col), egui::StrokeKind::Middle);
        }
        if max_resp.clicked() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!is_max));
        }

        let close_resp = ui
            .interact(close_rect, ui.id().with("win_btn_close"), egui::Sense::click())
            .on_hover_text("关闭窗口");
        if close_resp.hovered() {
            ui.painter().rect_filled(close_rect, 0.0, Color32::from_rgb(0xC4, 0x2B, 0x1C));
        }
        let close_col = if close_resp.hovered() { Color32::WHITE } else { muted };
        let cc = close_rect.center();
        ui.painter().line_segment([egui::pos2(cc.x - 4.8, cc.y - 4.8), egui::pos2(cc.x + 4.8, cc.y + 4.8)], Stroke::new(1.1_f32, close_col));
        ui.painter().line_segment([egui::pos2(cc.x + 4.8, cc.y - 4.8), egui::pos2(cc.x - 4.8, cc.y + 4.8)], Stroke::new(1.1_f32, close_col));
        if close_resp.clicked() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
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

            // Desktop Phase3Launcher.tsx exact Left->Right order:
            // 主题 | 索引诊断 | 图层体检 || 备份 | 结构同步 | 数据同步 | 表设计 || 自动化 | 图表 | 模型设置 | 地图配置 | 审计与诊断 | 帮助(tooltip)
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                tool_btn(ui, Icon::Help, None, muted, false).on_hover_text(
                    "快捷键：Ctrl+Enter 执行 SQL · Ctrl+Shift+F 格式化 · Ctrl+/ 注释 · Ctrl+P 搜索对象",
                );
                if tool_btn(ui, Icon::ShieldCheck, Some("审计与诊断"), fg, self.modal == ActiveModal::AuditDiagnostics)
                    .on_hover_text("查看操作审计日志、导出/导入脱敏团队配置包、一键导出诊断包")
                    .clicked()
                {
                    self.audit_entries = self.store.load_audit_log().unwrap_or_default();
                    self.modal = ActiveModal::AuditDiagnostics;
                }
                if tool_btn(ui, Icon::Map, Some("地图配置"), fg, self.modal == ActiveModal::BasemapSettings)
                    .on_hover_text("配置 Web 墨卡托（Google XYZ 切片）底图")
                    .clicked()
                {
                    self.modal = ActiveModal::BasemapSettings;
                }
                if tool_btn(ui, Icon::Sliders, Some("模型设置"), fg, self.modal == ActiveModal::AiSettings)
                    .on_hover_text("配置 AI 对话 / Embedding / Rerank 模型与隐私设置")
                    .clicked()
                {
                    self.modal = ActiveModal::AiSettings;
                }
                if tool_btn(ui, Icon::BarChart, Some("图表"), fg, self.drawer == RightDrawer::BiCharts)
                    .on_hover_text("查询结果图表与仪表盘")
                    .clicked()
                {
                    self.toggle_drawer(RightDrawer::BiCharts);
                }
                if tool_btn(ui, Icon::Clock, Some("自动化"), fg, self.drawer == RightDrawer::Automation)
                    .on_hover_text("定时备份与 SQL 任务")
                    .clicked()
                {
                    self.toggle_drawer(RightDrawer::Automation);
                }
                ui.add_space(4.0);
                if tool_btn(ui, Icon::TableDesign, Some("表设计"), fg, self.drawer == RightDrawer::TableDesigner)
                    .on_hover_text("可视化建表与改表 DDL")
                    .clicked()
                {
                    self.toggle_drawer(RightDrawer::TableDesigner);
                }
                if tool_btn(ui, Icon::DataSync, None, fg, self.drawer == RightDrawer::DataSync).on_hover_text("跨库同步表数据（替换或追加）").clicked() {
                    self.toggle_drawer(RightDrawer::DataSync);
                }
                if tool_btn(ui, Icon::SchemaSync, None, fg, self.drawer == RightDrawer::SchemaSync).on_hover_text("对比两个 Schema 的结构差异并同步").clicked() {
                    self.toggle_drawer(RightDrawer::SchemaSync);
                }
                if tool_btn(ui, Icon::Archive, Some("备份"), fg, self.drawer == RightDrawer::Backup).on_hover_text("逻辑备份与 SQL 恢复").clicked() {
                    self.toggle_drawer(RightDrawer::Backup);
                }
                ui.add_space(6.0);
                if tool_btn(ui, Icon::Activity, None, fg, self.drawer == RightDrawer::LayerHealth)
                    .on_hover_text("选择矢量文件并做导入前体检")
                    .clicked()
                {
                    if self.drawer == RightDrawer::LayerHealth {
                        self.drawer = RightDrawer::None;
                    } else if self.layer_health_inspect.is_some() {
                        self.drawer = RightDrawer::LayerHealth;
                    } else {
                        self.open_layer_health_picker();
                    }
                }
                if tool_btn(ui, Icon::ScanSearch, None, fg, self.drawer == RightDrawer::IndexDiagnostic)
                    .on_hover_text("查看当前连接的表空间索引建议（只展示不执行）")
                    .clicked()
                {
                    self.toggle_drawer(RightDrawer::IndexDiagnostic);
                }
                if tool_btn(ui, if self.dark_mode { Icon::Sun } else { Icon::Moon }, None, fg, false)
                    .on_hover_text(if self.dark_mode { "切换浅色主题" } else { "切换深色护眼主题" })
                    .clicked()
                {
                    self.dark_mode = !self.dark_mode;
                    apply_theme(ctx, self.dark_mode);
                }
            });
        });
    }

    fn render_sidebar(&mut self, ui: &mut egui::Ui) {
        let dark = self.dark_mode;
        let accent = if dark { BRAND_SKY_DARK } else { BRAND_SKY };
        let selected_bg = if dark { Color32::from_rgb(0x35, 0x42, 0x3C) } else { Color32::from_rgb(0xE6, 0xED, 0xE7) };
        let hover_bg = if dark { Color32::from_rgb(0x31, 0x39, 0x36) } else { Color32::from_rgb(0xED, 0xF1, 0xED) };
        let muted = if dark { Color32::from_rgb(0x9A, 0xAA, 0xBC) } else { Color32::from_rgb(0x66, 0x73, 0x6A) };
        let border_col = if dark { Color32::from_rgb(0x35, 0x3D, 0x39) } else { Color32::from_rgb(0xE2, 0xE7, 0xE1) };

        // ---- Upper section: Connections ----
        ui.allocate_ui_with_layout(
            Vec2::new(ui.available_width(), 26.0),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.label(RichText::new("连接").strong().size(11.5));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if tool_btn(ui, Icon::Plus, None, muted, false).on_hover_text("新建连接").clicked() {
                    self.editing_conn_id = None;
                    // Desktop `initialConnectionValues()` prefills the local PostgreSQL defaults.
                    self.new_conn_name = "本地 PostgreSQL".into();
                    self.new_conn_engine = DatabaseEngine::Postgres;
                    self.new_conn_host = "127.0.0.1".into();
                    self.new_conn_port = "5432".into();
                    self.new_conn_db = "postgres".into();
                    self.new_conn_user = "postgres".into();
                    self.new_conn_pass.clear();
                    self.new_conn_path.clear();
                    self.new_conn_tls_ca_pem.clear();
                    self.new_conn_tls_client_cert.clear();
                    self.new_conn_tls_client_key.clear();
                    self.new_conn_tls_client_key_pass.clear();
                    self.new_conn_uri.clear();
                    self.new_conn_encrypt = false;
                    self.new_conn_trust_cert = true;
                    self.new_conn_ssh_enabled = false;
                    self.new_conn_ssh_host.clear();
                    self.new_conn_ssh_port = "22".into();
                    self.new_conn_ssh_user = "root".into();
                    self.new_conn_ssh_auth_mode = "password".into();
                    self.new_conn_ssh_pass.clear();
                    self.new_conn_ssh_key_path.clear();
                    self.new_conn_ssh_private_key.clear();
                    self.new_conn_ssh_fingerprint.clear();
                    self.new_conn_ssh_passphrase.clear();
                    self.conn_form_test_result = None;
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
        let mut open_obj_search_for: Option<String> = None;

        let sidebar_w = (ui.available_width() - 4.0).clamp(180.0, 460.0);
        let max_conn_h = (ui.available_height() - 160.0).max(120.0);
        self.sidebar_conn_height = self.sidebar_conn_height.clamp(110.0, max_conn_h);

        ScrollArea::vertical().id_salt("sidebar_conns").max_width(sidebar_w).max_height(self.sidebar_conn_height).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let card_w = (ui.available_width() - 2.0).clamp(160.0, 452.0);
            for (idx, conn) in self.connections.iter().enumerate() {
                let _ = idx;
                let active = self.active_conn_id.as_deref() == Some(conn.id.as_str());
                let desired = Vec2::new(card_w, 40.0);
                let (rect, resp) = ui.allocate_exact_size(desired, egui::Sense::click());
                if active {
                    ui.painter().rect_filled(rect, CornerRadius::same(6), selected_bg);
                } else if resp.hovered() {
                    ui.painter().rect_filled(rect, CornerRadius::same(6), hover_bg);
                }
                let icon_rect = egui::Rect::from_min_size(egui::pos2(rect.left() + 8.0, rect.center().y - 6.5), Vec2::new(13.0, 13.0));
                paint_icon(ui.painter(), icon_rect, Icon::Database, if active { accent } else { muted });
                let text_col = if active { accent } else { ui.visuals().text_color() };

                let show_quick = ui.rect_contains_pointer(rect);
                let text_right = if show_quick { rect.right() - 64.0 } else { rect.right() - 6.0 };
                let text_clip = ui.painter().with_clip_rect(egui::Rect::from_min_max(
                    egui::pos2(rect.left() + 24.0, rect.top()),
                    egui::pos2(text_right.max(rect.left() + 60.0), rect.bottom()),
                ));
                text_clip.text(
                    egui::pos2(rect.left() + 26.0, rect.top() + 13.0),
                    egui::Align2::LEFT_CENTER,
                    &conn.name,
                    FontId::proportional(11.5),
                    text_col,
                );
                text_clip.text(
                    egui::pos2(rect.left() + 26.0, rect.top() + 27.5),
                    egui::Align2::LEFT_CENTER,
                    conn.endpoint_label(),
                    FontId::monospace(9.5),
                    muted,
                );

                // Inline quick action icons (测试 / 编辑 / 删除) matching desktop AppSource.tsx
                let mut quick_hit = false;
                if show_quick {
                    let btn_y = rect.center().y - 9.0;
                    let specs = [
                        (rect.right() - 60.0, Icon::Wifi, "测试连接", false, 0usize),
                        (rect.right() - 40.0, Icon::Sliders, "编辑", false, 1usize),
                        (rect.right() - 20.0, Icon::Trash, "删除", true, 2usize),
                    ];
                    for (bx, ic, tip, is_danger, kind) in specs {
                        let brect = egui::Rect::from_min_size(egui::pos2(bx, btn_y), Vec2::new(18.0, 18.0));
                        let bresp = ui.interact(brect, ui.id().with(("conn_q", &conn.id, kind)), egui::Sense::click()).on_hover_text(tip);
                        if bresp.hovered() {
                            ui.painter().rect_filled(brect, CornerRadius::same(4), if dark { Color32::from_rgb(0x3D, 0x47, 0x43) } else { Color32::from_rgb(0xDC, 0xE4, 0xDE) });
                        }
                        let ic_col = if is_danger && bresp.hovered() { BRAND_DANGER } else { muted };
                        paint_icon(ui.painter(), brect.shrink(3.5), ic, ic_col);
                        if bresp.clicked() {
                            quick_hit = true;
                            match kind {
                                0 => test_conn = Some(conn.clone()),
                                1 => edit_conn = Some(conn.clone()),
                                _ => delete_conn_id = Some(conn.id.clone()),
                            }
                        }
                    }
                }

                if !quick_hit && resp.clicked() {
                    activate_conn = Some(conn.id.clone());
                }
                if !quick_hit && resp.double_clicked() {
                    activate_conn = Some(conn.id.clone());
                    self.workspace = if conn.engine == DatabaseEngine::Mongodb {
                        WorkspaceMode::MongoDocuments
                    } else {
                        WorkspaceMode::SqlEditor
                    };
                }
                let c_clone = conn.clone();
                resp.context_menu(|ui| {
                    antd_context_menu_style(ui, dark);
                    if antd_menu_item(ui, None, "新建 SQL 查询", None, false, dark).clicked() {
                        new_query_conn = Some(c_clone.id.clone());
                        ui.close_menu();
                    }
                    if antd_menu_item(ui, None, "搜索数据库对象…", None, false, dark).clicked() {
                        open_obj_search_for = Some(c_clone.id.clone());
                        ui.close_menu();
                    }
                    if antd_menu_item(ui, None, "测试连接", None, false, dark).clicked() {
                        test_conn = Some(c_clone.clone());
                        ui.close_menu();
                    }
                    if antd_menu_item(ui, None, "编辑连接", None, false, dark).clicked() {
                        edit_conn = Some(c_clone.clone());
                        ui.close_menu();
                    }
                    antd_menu_divider(ui, dark);
                    if antd_menu_item(ui, None, "刷新", None, false, dark).clicked() {
                        activate_conn = Some(c_clone.id.clone());
                        ui.close_menu();
                    }
                    if antd_menu_item(ui, None, "删除连接…", None, true, dark).clicked() {
                        delete_conn_id = Some(c_clone.id.clone());
                        ui.close_menu();
                    }
                });
            }
        });
        if let Some(id) = new_query_conn {
            self.active_conn_id = Some(id);
            self.refresh_schemas_and_tables();
            self.new_sql_tab();
            self.workspace = WorkspaceMode::SqlEditor;
        }
        if let Some(id) = open_obj_search_for {
            self.active_conn_id = Some(id);
            self.refresh_schemas_and_tables();
            self.capture_active_tab_context();
            self.obj_search_query.clear();
            self.modal = ActiveModal::ObjectSearch;
        }
        if let Some(id) = delete_conn_id {
            let name = self
                .connections
                .iter()
                .find(|c| c.id == id)
                .map(|c| c.name.clone())
                .unwrap_or_else(|| id.clone());
            self.pending_delete_conn = Some((id, name));
            self.modal = ActiveModal::ConfirmDeleteConnection;
        }
        if let Some(id) = activate_conn {
            let changed = self.active_conn_id.as_deref() != Some(id.as_str());
            self.active_conn_id = Some(id);
            if changed {
                self.active_db_override = None;
                self.databases.clear();
            }
            if changed || self.tables.is_empty() {
                self.refresh_schemas_and_tables();
            } else {
                self.refresh_tables();
            }
            self.capture_active_tab_context();
        }
        if let Some(c) = edit_conn {
            self.editing_conn_id = Some(c.id.clone());
            self.new_conn_name = c.name;
            self.new_conn_engine = c.engine;
            self.new_conn_host = c.host.unwrap_or_else(|| "127.0.0.1".into());
            self.new_conn_port = c.port.map(|p| p.to_string()).unwrap_or_default();
            self.new_conn_db = c.database.unwrap_or_default();
            self.new_conn_user = c.user.unwrap_or_default();
            self.new_conn_pass = String::new();
            self.new_conn_path = c.path.unwrap_or_default();
            self.new_conn_uri = c.uri.clone().unwrap_or_default();
            self.new_conn_encrypt = c.encrypt.unwrap_or(false);
            self.new_conn_trust_cert = c.trust_server_certificate.unwrap_or(true);
            self.new_conn_tls_ca_pem = c.tls_ca_pem.clone().unwrap_or_default();
            self.new_conn_tls_client_cert = c.tls_client_cert_pem.clone().unwrap_or_default();
            self.new_conn_tls_client_key = c.tls_client_key_pem.clone().unwrap_or_default();
            self.new_conn_tls_client_key_pass = c.tls_client_key_passphrase.clone().unwrap_or_default();
            self.load_ssh_form_from(c.ssh.as_ref());
            let tls_str = match c.tls_mode {
                storage_core::TlsMode::Disable => "不使用 TLS（明文）",
                storage_core::TlsMode::Require => "TLS（不校验服务器证书）",
                storage_core::TlsMode::VerifyCa => "TLS + 校验证书链",
                storage_core::TlsMode::VerifyFull => "TLS + 校验证书链与主机名",
            };
            ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new("conn_form_tls_mode"), tls_str.to_string()));
            self.conn_form_test_result = None;
            self.modal = ActiveModal::ConnectionForm;
        }
        if let Some(p) = test_conn {
            let tx = self.tx.clone();
            self.status_text = format!("正在测试 {}...", p.name);
            self.rt.spawn(async move {
                let ev = match db_core::test_connection(&p).await {
                    Ok(r) => BgEvent::ConnectionTested { msg: format!("{} ({} ms)", r.version, r.latency_ms), ok: true },
                    Err(e) => BgEvent::ConnectionTested {
                        msg: sql_drafts::diagnose_connection_error(&e.to_string(), p.password.as_deref(), p.tls_mode),
                        ok: false,
                    },
                };
                let _ = tx.send(ev);
            });
        }

        // Draggable horizontal splitter between Connections and Object Browser (matching desktop)
        let (sp_rect, sp_resp) = ui.allocate_exact_size(Vec2::new(sidebar_w, 8.0), egui::Sense::drag());
        let sp_resp = sp_resp.on_hover_text("上下拖动调整连接列表与对象浏览器高度");
        if sp_resp.hovered() || sp_resp.dragged() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
            ui.painter().rect_filled(sp_rect.shrink2(Vec2::new(0.0, 2.5)), CornerRadius::same(2), Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 90));
        } else {
            ui.painter().line_segment([egui::pos2(sp_rect.left(), sp_rect.center().y), egui::pos2(sp_rect.right(), sp_rect.center().y)], Stroke::new(1.0_f32, border_col));
        }
        if sp_resp.dragged() {
            self.sidebar_conn_height = (self.sidebar_conn_height + sp_resp.drag_delta().y).clamp(110.0, max_conn_h);
            self.ui_layout_dirty = true;
        }

        // ---- Lower section: Object Browser ----
        ui.allocate_ui_with_layout(
            Vec2::new(ui.available_width(), 26.0),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.label(RichText::new("对象浏览器").strong().size(11.5));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    if antd_icon_btn(ui, Icon::Refresh, dark).on_hover_text("刷新对象列表").clicked() {
                        self.table_indexes_cache.clear();
                        self.table_fks_cache.clear();
                        self.table_partitions_cache.clear();
                        self.refresh_schemas_and_tables();
                    }
                    if antd_icon_btn(ui, Icon::ChevronUp, dark).on_hover_text("折叠全部对象").clicked() {
                        self.show_db_group = false;
                        self.show_schema_group = false;
                        self.show_tables_group = false;
                        self.show_functions_group = false;
                        self.expanded_tables.clear();
                        self.expanded_table_subs.clear();
                    }
                });
            },
        );
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let kbd_w = 34.0_f32;
            let filter_w = (sidebar_w - kbd_w - 6.0).clamp(100.0, 404.0);
            let filter_resp = antd_search_input(ui, &mut self.table_filter, "过滤对象 / Schema...", None, filter_w, dark);
            if self.focus_table_filter {
                filter_resp.request_focus();
                self.focus_table_filter = false;
            }
            let (btn_rect, btn_resp) = ui.allocate_exact_size(Vec2::new(kbd_w, 26.0), egui::Sense::click());
            let btn_bg = if btn_resp.hovered() {
                if dark { Color32::from_rgb(0x31, 0x39, 0x36) } else { Color32::from_rgb(0xEA, 0xF0, 0xF5) }
            } else {
                if dark { Color32::from_rgb(0x26, 0x2D, 0x2A) } else { Color32::from_rgb(0xF6, 0xF8, 0xF6) }
            };
            let btn_stroke = if btn_resp.hovered() { accent } else { border_col };
            ui.painter().rect_filled(btn_rect, CornerRadius::same(4), btn_bg);
            ui.painter().rect_stroke(btn_rect, CornerRadius::same(4), Stroke::new(1.0_f32, btn_stroke), egui::StrokeKind::Inside);
            let kbd_col = if btn_resp.hovered() { accent } else { muted };
            let kbd_galley = ui.painter().layout_no_wrap("⌘P".to_string(), FontId::proportional(10.5), kbd_col);
            ui.painter().galley(
                egui::pos2(btn_rect.center().x - kbd_galley.size().x * 0.5, btn_rect.center().y - kbd_galley.size().y * 0.5),
                kbd_galley,
                kbd_col,
            );
            if btn_resp.on_hover_text("全局搜索数据库对象（Ctrl+P）").clicked() {
                self.obj_search_query.clear();
                self.modal = ActiveModal::ObjectSearch;
            }
        });
        ui.add_space(6.0);

        let active_engine = self.active_profile().map(|p| p.engine).unwrap_or(DatabaseEngine::Postgres);
        if active_engine == DatabaseEngine::Mongodb {
            if let Some(p) = self.active_profile() {
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(Vec2::new(13.0, 13.0), egui::Sense::hover());
                    paint_icon(ui.painter(), r, Icon::Braces, BRAND_EMERALD);
                    ui.label(RichText::new(&p.name).size(11.5).strong());
                });
            }
            ui.add_space(6.0);
            ui.label(RichText::new("MongoDB 连接请在右侧「Mongo 文档」工作台浏览数据库与集合。").size(11.0).color(muted));
            ui.add_space(6.0);
            if antd_button(ui, "打开 Mongo 文档工作台", Some(Icon::Braces), BtnKind::Primary, dark).clicked() {
                self.workspace = WorkspaceMode::MongoDocuments;
            }
            return;
        }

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
                    self.new_conn_pass = String::new();
                    self.new_conn_path = c.path.unwrap_or_default();
                    self.new_conn_uri = c.uri.clone().unwrap_or_default();
                    self.new_conn_encrypt = c.encrypt.unwrap_or(false);
                    self.new_conn_trust_cert = c.trust_server_certificate.unwrap_or(true);
                    self.new_conn_tls_ca_pem = c.tls_ca_pem.clone().unwrap_or_default();
                    self.new_conn_tls_client_cert = c.tls_client_cert_pem.clone().unwrap_or_default();
                    self.new_conn_tls_client_key = c.tls_client_key_pem.clone().unwrap_or_default();
                    self.new_conn_tls_client_key_pass = c.tls_client_key_passphrase.clone().unwrap_or_default();
                    self.load_ssh_form_from(c.ssh.as_ref());
                    self.modal = ActiveModal::ConnectionForm;
                }
            }
        }

        let db_label = self.effective_profile().and_then(|p| p.database).unwrap_or_else(|| "main".into());
        let schema_label = self.current_schema();
        let all_schemas: Vec<String> = if self.schemas.is_empty() {
            vec![schema_label.clone()]
        } else {
            self.schemas.clone()
        };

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

        enum TreeAction {
            ClickTable(String),
            PreviewTable(String),
            OpenInNewTabSelect(String),
            ViewStructure(String),
            DesignTable(String),
            DumpStructureSql(String),
            ImportTable(String),
            ExportTable(String),
            TransferTable(String),
            CopyText(String, String),
            OpenSqlDraft(String, String),
            OpenNamedDraft { kind: &'static str, title: String, prompt: String, default_val: String, target: String },
            ViewDefinition(String),
            SwitchDatabase(Option<String>),
            SwitchSchema(String),
            OpenNewQuery,
            OpenObjectSearch,
            OpenBackup,
            OpenSchemaSync,
            OpenIndexDiag(String),
            OpenPostgisProcessing(String),
            OpenTableDataEditor(String),
            LoadTableSubMeta(String, &'static str),
            RefreshTree,
        }
        let mut actions: Vec<TreeAction> = Vec::new();
        let is_pg = active_engine == DatabaseEngine::Postgres;

        if self.obj_browser_expanded {
            ScrollArea::vertical().id_salt("sidebar_objects").max_width(sidebar_w).auto_shrink([false, false]).show(ui, |ui| {
                let row_w = (sidebar_w - 8.0).max(150.0);
                let draw_tree_folder = |ui: &mut egui::Ui, indent: f32, expanded: bool, label: &str, bold: bool| -> egui::Response {
                    let (rect, resp) = ui.allocate_exact_size(Vec2::new(row_w, 24.0), egui::Sense::click());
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
                    resp
                };

                // Level 1: Database nodes in stable order; the expanded database renders its schemas inline below its own row.
                let is_mysql = matches!(active_engine, DatabaseEngine::Mysql | DatabaseEngine::Mariadb);
                let db_title = if self.tables_loading {
                    format!("{db_label} (加载中...)")
                } else if self.active_db_override.is_some() {
                    format!("{db_label} [已切换]")
                } else {
                    db_label.clone()
                };
                let mut db_rows: Vec<String> = self.databases.clone();
                if db_rows.is_empty() {
                    db_rows.push(db_label.clone());
                } else if !db_rows.iter().any(|d| d == &db_label) {
                    db_rows.push(db_label.clone());
                }
                for db_name in db_rows {
                    if db_name == db_label {
                        let expanded_now = self.show_db_group;
                        let db_resp = draw_tree_folder(ui, 4.0, expanded_now, &db_title, true);
                        if db_resp.clicked() {
                            self.show_db_group = !self.show_db_group;
                            if self.show_db_group {
                                self.show_schema_group = true;
                            }
                        }
                        let db_name_c = db_label.clone();
                        let has_db_override = self.active_db_override.is_some();
                        db_resp.context_menu(|ui| {
                    antd_context_menu_style(ui, dark);
                    if antd_menu_item(ui, None, "新建 SQL 查询", None, false, dark).clicked() { actions.push(TreeAction::OpenNewQuery); ui.close_menu(); }
                    if antd_menu_item(ui, None, "搜索数据库对象…", None, false, dark).clicked() { actions.push(TreeAction::OpenObjectSearch); ui.close_menu(); }
                    if has_db_override && antd_menu_item(ui, None, "返回默认数据库", None, false, dark).clicked() {
                        actions.push(TreeAction::SwitchDatabase(None));
                        ui.close_menu();
                    }
                    antd_menu_divider(ui, dark);
                    if antd_menu_item(ui, None, "备份 / 恢复…", None, false, dark).clicked() { actions.push(TreeAction::OpenBackup); ui.close_menu(); }
                    if antd_menu_item(ui, None, "结构同步…", None, false, dark).clicked() { actions.push(TreeAction::OpenSchemaSync); ui.close_menu(); }
                    if is_pg {
                        antd_menu_divider(ui, dark);
                        if antd_menu_item(ui, None, "查看已安装扩展 (pg_extension)", None, false, dark).clicked() {
                            actions.push(TreeAction::OpenSqlDraft("已安装扩展".into(), "SELECT extname, extversion, extrelocatable FROM pg_extension ORDER BY extname;".into()));
                            ui.close_menu();
                        }
                        if antd_menu_item(ui, None, "数据库维护草稿 (VACUUM ANALYZE)", None, false, dark).clicked() {
                            actions.push(TreeAction::OpenSqlDraft("VACUUM ANALYZE".into(), "VACUUM (VERBOSE, ANALYZE);".into()));
                            ui.close_menu();
                        }
                        if antd_menu_item(ui, None, "重建数据库索引草稿 (REINDEX)", None, false, dark).clicked() {
                            actions.push(TreeAction::OpenSqlDraft("REINDEX DATABASE".into(), format!("REINDEX DATABASE \"{}\";", db_name_c.replace('"', "\"\""))));
                            ui.close_menu();
                        }
                    } else if is_mysql {
                        antd_menu_divider(ui, dark);
                        if antd_menu_item(ui, None, "查看当前会话 (SHOW PROCESSLIST)", None, false, dark).clicked() {
                            actions.push(TreeAction::OpenSqlDraft("SHOW PROCESSLIST".into(), "SHOW FULL PROCESSLIST;".into()));
                            ui.close_menu();
                        }
                        if antd_menu_item(ui, None, "刷新表缓存草稿 (FLUSH TABLES)", None, false, dark).clicked() {
                            actions.push(TreeAction::OpenSqlDraft("FLUSH TABLES".into(), "FLUSH TABLES;".into()));
                            ui.close_menu();
                        }
                    }
                    antd_menu_divider(ui, dark);
                    if antd_menu_item(ui, None, "复制数据库名", None, false, dark).clicked() { actions.push(TreeAction::CopyText(db_name_c.clone(), "数据库名".into())); ui.close_menu(); }
                    if antd_menu_item(ui, None, "刷新", None, false, dark).clicked() { actions.push(TreeAction::RefreshTree); ui.close_menu(); }
                });

                        if expanded_now {
                    // Level 2: Schema nodes (multi-schema support)
                    for sc in &all_schemas {
                        let is_active_sc = *sc == schema_label;
                        let sc_resp = draw_tree_folder(ui, 16.0, is_active_sc && self.show_schema_group, sc, is_active_sc);
                        if sc_resp.clicked() {
                            if is_active_sc {
                                self.show_schema_group = !self.show_schema_group;
                                if self.show_schema_group {
                                    self.show_tables_group = true;
                                }
                            } else {
                                actions.push(TreeAction::SwitchSchema(sc.clone()));
                            }
                        }
                        let sc_c = sc.clone();
                        sc_resp.context_menu(|ui| {
                            antd_context_menu_style(ui, dark);
                            if antd_menu_item(ui, None, "新建 SQL 查询", None, false, dark).clicked() { actions.push(TreeAction::OpenNewQuery); ui.close_menu(); }
                            if antd_menu_item(ui, None, "新建表…", None, false, dark).clicked() { actions.push(TreeAction::DesignTable(String::new())); ui.close_menu(); }
                            if is_pg && antd_menu_item(ui, None, "新建空间表草稿 (PostGIS)…", None, false, dark).clicked() {
                                actions.push(TreeAction::OpenNamedDraft {
                                    kind: "postgis_table",
                                    title: "新建 PostGIS 空间表草稿".into(),
                                    prompt: "输入新空间表名（默认 geom geometry(Geometry, 4326) + GiST 索引）：".into(),
                                    default_val: "spatial_layer".into(),
                                    target: sc_c.clone(),
                                });
                                ui.close_menu();
                            }
                            if is_pg {
                                antd_menu_divider(ui, dark);
                                if antd_menu_item(ui, None, "修改 Schema 所有者草稿…", None, false, dark).clicked() {
                                    actions.push(TreeAction::OpenSqlDraft(
                                        format!("修改 Schema 所有者 {sc_c}"),
                                        format!("ALTER SCHEMA \"{}\" OWNER TO new_owner;", sc_c.replace('"', "\"\"")),
                                    ));
                                    ui.close_menu();
                                }
                            }
                            antd_menu_divider(ui, dark);
                            if antd_menu_item(ui, None, "复制 Schema 名", None, false, dark).clicked() { actions.push(TreeAction::CopyText(sc_c.clone(), "Schema 名".into())); ui.close_menu(); }
                            if antd_menu_item(ui, None, "刷新", None, false, dark).clicked() { actions.push(TreeAction::RefreshTree); ui.close_menu(); }
                        });

                        if is_active_sc && self.show_schema_group {
                            // Level 3: Tables group + context menu
                            let tbl_grp_resp = draw_tree_folder(ui, 28.0, self.show_tables_group, &format!("Tables ({})", table_indices.len()), true);
                            if tbl_grp_resp.clicked() {
                                self.show_tables_group = !self.show_tables_group;
                            }
                            tbl_grp_resp.context_menu(|ui| {
                                antd_context_menu_style(ui, dark);
                                if antd_menu_item(ui, None, "新建表…", None, false, dark).clicked() { actions.push(TreeAction::DesignTable(String::new())); ui.close_menu(); }
                                if is_pg && antd_menu_item(ui, None, "新建空间表草稿 (PostGIS)…", None, false, dark).clicked() {
                                    actions.push(TreeAction::OpenNamedDraft {
                                        kind: "postgis_table",
                                        title: "新建 PostGIS 空间表草稿".into(),
                                        prompt: "输入新空间表名：".into(),
                                        default_val: "spatial_layer".into(),
                                        target: schema_label.clone(),
                                    });
                                    ui.close_menu();
                                }
                                if antd_menu_item(ui, None, "导入数据…", None, false, dark).clicked() { actions.push(TreeAction::ImportTable(String::new())); ui.close_menu(); }
                                antd_menu_divider(ui, dark);
                                if antd_menu_item(ui, None, "刷新表列表", None, false, dark).clicked() { actions.push(TreeAction::RefreshTree); ui.close_menu(); }
                            });

                            if self.show_tables_group {
                                for &idx in table_indices.iter().take(500) {
                                    let tbl = &self.tables[idx];
                                    let selected = self.selected_table.as_deref() == Some(tbl.name.as_str());
                                    let is_exp = self.expanded_tables.contains(&tbl.name);
                                    let (rect, resp) = ui.allocate_exact_size(Vec2::new(row_w, 24.0), egui::Sense::click());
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
                                        actions.push(TreeAction::ClickTable(tbl.name.clone()));
                                        if is_exp {
                                            self.expanded_tables.remove(&tbl.name);
                                        } else {
                                            self.expanded_tables.insert(tbl.name.clone());
                                        }
                                    }
                                    if resp.double_clicked() {
                                        actions.push(TreeAction::PreviewTable(tbl.name.clone()));
                                    }
                                    let tname = tbl.name.clone();
                                    let sc_for_tbl = schema_label.clone();
                                    resp.context_menu(|ui| {
                                        antd_context_menu_style(ui, dark);
                                        if antd_menu_item(ui, None, "查询前 100 条", None, false, dark).clicked() { actions.push(TreeAction::PreviewTable(tname.clone())); ui.close_menu(); }
                                        if antd_menu_item(ui, None, "查看字段", None, false, dark).clicked() { actions.push(TreeAction::ViewStructure(tname.clone())); ui.close_menu(); }
                                        antd_submenu(ui, "转储 SQL 文件", dark, |ui| {
                                            if antd_menu_item(ui, None, "表结构 SQL…", None, false, dark).clicked() { actions.push(TreeAction::DumpStructureSql(tname.clone())); ui.close_menu(); }
                                        });
                                        if antd_menu_item(ui, None, "打开表（编辑数据）…", None, false, dark).clicked() { actions.push(TreeAction::OpenTableDataEditor(tname.clone())); ui.close_menu(); }
                                        if antd_menu_item(ui, None, "设计表…", None, false, dark).clicked() { actions.push(TreeAction::DesignTable(tname.clone())); ui.close_menu(); }
                                        if is_pg {
                                            antd_submenu(ui, "空间结构", dark, |ui| {
                                                if antd_menu_item(ui, None, "空间处理器…", None, false, dark).clicked() { actions.push(TreeAction::OpenPostgisProcessing(tname.clone())); ui.close_menu(); }
                                                if antd_menu_item(ui, None, "空间索引诊断（只读）", None, false, dark).clicked() { actions.push(TreeAction::OpenIndexDiag(tname.clone())); ui.close_menu(); }
                                                if antd_menu_item(ui, None, "添加几何列…", None, false, dark).clicked() {
                                                    actions.push(TreeAction::OpenNamedDraft {
                                                        kind: "add_geom",
                                                        title: format!("添加几何列 — {tname}"),
                                                        prompt: "输入新几何列名（默认 geometry(Geometry, 4326) + GiST 索引）：".into(),
                                                        default_val: "geom".into(),
                                                        target: tname.clone(),
                                                    });
                                                    ui.close_menu();
                                                }
                                                if antd_menu_item(ui, None, "创建空间索引…", None, false, dark).clicked() {
                                                    actions.push(TreeAction::OpenNamedDraft {
                                                        kind: "spatial_idx",
                                                        title: format!("创建空间索引 — {tname}"),
                                                        prompt: "输入几何列名（将生成 CREATE INDEX ... USING GIST 草稿）：".into(),
                                                        default_val: "geom".into(),
                                                        target: tname.clone(),
                                                    });
                                                    ui.close_menu();
                                                }
                                                antd_submenu(ui, "添加约束", dark, |ui| {
                                                    if antd_menu_item(ui, None, "添加主键…", None, false, dark).clicked() {
                                                        actions.push(TreeAction::OpenNamedDraft {
                                                            kind: "add_pk",
                                                            title: format!("添加主键 — {tname}"),
                                                            prompt: "输入主键列名：".into(),
                                                            default_val: "id".into(),
                                                            target: tname.clone(),
                                                        });
                                                        ui.close_menu();
                                                    }
                                                    if antd_menu_item(ui, None, "添加唯一约束…", None, false, dark).clicked() {
                                                        actions.push(TreeAction::OpenNamedDraft {
                                                            kind: "add_uq",
                                                            title: format!("添加唯一约束 — {tname}"),
                                                            prompt: "输入唯一约束列名：".into(),
                                                            default_val: "code".into(),
                                                            target: tname.clone(),
                                                        });
                                                        ui.close_menu();
                                                    }
                                                });
                                            });
                                        }
                                        if antd_menu_item(ui, None, "在新窗口生成 SELECT", None, false, dark).clicked() { actions.push(TreeAction::OpenInNewTabSelect(tname.clone())); ui.close_menu(); }
                                        antd_menu_divider(ui, dark);
                                        if antd_menu_item(ui, None, "导入数据…", None, false, dark).clicked() { actions.push(TreeAction::ImportTable(tname.clone())); ui.close_menu(); }
                                        if antd_menu_item(ui, None, "传输数据到其他表…", None, false, dark).clicked() { actions.push(TreeAction::TransferTable(tname.clone())); ui.close_menu(); }
                                        if antd_menu_item(ui, None, "设置表权限…", None, false, dark).clicked() {
                                            actions.push(TreeAction::OpenNamedDraft {
                                                kind: "grant_table",
                                                title: format!("设置表权限 — {tname}"),
                                                prompt: "输入目标角色/用户名（生成 GRANT 草稿）：".into(),
                                                default_val: "app_user".into(),
                                                target: tname.clone(),
                                            });
                                            ui.close_menu();
                                        }
                                        if antd_menu_item(ui, None, "导出表…", None, false, dark).clicked() { actions.push(TreeAction::ExportTable(tname.clone())); ui.close_menu(); }
                                        antd_menu_divider(ui, dark);
                                        antd_submenu(ui, "复制", dark, |ui| {
                                            let qualified = sql_drafts::quote_qualified(active_engine, &sc_for_tbl, &tname);
                                            if antd_menu_item(ui, None, "复制限定表名", None, false, dark).clicked() { actions.push(TreeAction::CopyText(qualified, "限定表名".into())); ui.close_menu(); }
                                            if antd_menu_item(ui, None, "复制表名", None, false, dark).clicked() { actions.push(TreeAction::CopyText(tname.clone(), "表名".into())); ui.close_menu(); }
                                        });
                                        if antd_menu_item(ui, None, "重命名表…", None, false, dark).clicked() {
                                            actions.push(TreeAction::OpenNamedDraft {
                                                kind: "rename_table",
                                                title: format!("重命名表 — {tname}"),
                                                prompt: "输入新表名（生成 RENAME 草稿，不会自动执行）：".into(),
                                                default_val: format!("{tname}_new"),
                                                target: tname.clone(),
                                            });
                                            ui.close_menu();
                                        }
                                        antd_submenu(ui, "复制表", dark, |ui| {
                                            if antd_menu_item(ui, None, "结构与数据…", None, false, dark).clicked() {
                                                actions.push(TreeAction::OpenNamedDraft {
                                                    kind: "dup_table_data",
                                                    title: format!("复制表（结构与数据）— {tname}"),
                                                    prompt: "输入新表名：".into(),
                                                    default_val: format!("{tname}_copy"),
                                                    target: tname.clone(),
                                                });
                                                ui.close_menu();
                                            }
                                            if antd_menu_item(ui, None, "仅结构…", None, false, dark).clicked() {
                                                actions.push(TreeAction::OpenNamedDraft {
                                                    kind: "dup_table_schema",
                                                    title: format!("复制表（仅结构）— {tname}"),
                                                    prompt: "输入新表名：".into(),
                                                    default_val: format!("{tname}_schema_copy"),
                                                    target: tname.clone(),
                                                });
                                                ui.close_menu();
                                            }
                                        });
                                        let maint = sql_drafts::build_maintenance_drafts(active_engine, &sc_for_tbl, &tname);
                                        if !maint.is_empty() {
                                            antd_submenu(ui, "维护", dark, |ui| {
                                                for (mlbl, msql) in maint {
                                                    if antd_menu_item(ui, None, mlbl, None, false, dark).clicked() {
                                                        actions.push(TreeAction::OpenSqlDraft(format!("{mlbl} {tname}"), msql));
                                                        ui.close_menu();
                                                    }
                                                }
                                            });
                                        }
                                        antd_submenu(ui, "删除与清空草稿", dark, |ui| {
                                            let q = sql_drafts::quote_qualified(active_engine, &sc_for_tbl, &tname);
                                            if antd_menu_item(ui, None, "生成 TRUNCATE / 清空草稿", None, true, dark).clicked() {
                                                let sql = if active_engine == DatabaseEngine::Sqlite {
                                                    format!("DELETE FROM {q};")
                                                } else {
                                                    format!("TRUNCATE TABLE {q};")
                                                };
                                                actions.push(TreeAction::OpenSqlDraft(format!("清空 {tname}"), sql));
                                                ui.close_menu();
                                            }
                                            if antd_menu_item(ui, None, "生成 DROP TABLE 草稿", None, true, dark).clicked() {
                                                actions.push(TreeAction::OpenSqlDraft(format!("删除 {tname}"), format!("DROP TABLE {q};")));
                                                ui.close_menu();
                                            }
                                        });
                                        antd_menu_divider(ui, dark);
                                        if antd_menu_item(ui, None, "刷新", None, false, dark).clicked() { actions.push(TreeAction::RefreshTree); ui.close_menu(); }
                                    });

                                    // Lazy Navicat sub-nodes: Fields / Indexes / Foreign Keys / Partitions
                                    if is_exp {
                                        let fields_key = format!("{}:fields", tbl.name);
                                        let idx_key = format!("{}:indexes", tbl.name);
                                        let fk_key = format!("{}:fks", tbl.name);
                                        let part_key = format!("{}:partitions", tbl.name);

                                        for (kind, label_base, sub_key) in [
                                            ("fields", "字段", &fields_key),
                                            ("indexes", "索引", &idx_key),
                                            ("fks", "外键", &fk_key),
                                            ("partitions", "分区", &part_key),
                                        ] {
                                            let sub_exp = self.expanded_table_subs.contains(sub_key);
                                            let (sr, sresp) = ui.allocate_exact_size(Vec2::new(row_w, 19.0), egui::Sense::click());
                                            if sresp.hovered() {
                                                ui.painter().rect_filled(sr, CornerRadius::same(4), hover_bg);
                                            }
                                            let scr = egui::Rect::from_min_size(egui::pos2(sr.left() + 50.0, sr.center().y - 4.0), Vec2::new(8.0, 8.0));
                                            paint_icon(ui.painter(), scr, if sub_exp { Icon::ChevronDown } else { Icon::ChevronRight }, muted);
                                            let count_opt: Option<usize> = match kind {
                                                "fields" if selected && !self.selected_columns.is_empty() => Some(self.selected_columns.len()),
                                                "indexes" => self.table_indexes_cache.get(&tbl.name).map(|v| v.len()),
                                                "fks" => self.table_fks_cache.get(&tbl.name).map(|v| v.len()),
                                                "partitions" => self.table_partitions_cache.get(&tbl.name).map(|v| v.len()),
                                                _ => None,
                                            };
                                            let sub_label = match count_opt {
                                                Some(n) => format!("{label_base} ({n})"),
                                                None => label_base.to_string(),
                                            };
                                            ui.painter().text(
                                                egui::pos2(scr.right() + 5.0, sr.center().y),
                                                egui::Align2::LEFT_CENTER,
                                                sub_label,
                                                FontId::proportional(10.5),
                                                muted,
                                            );
                                            if sresp.clicked() {
                                                if sub_exp {
                                                    self.expanded_table_subs.remove(sub_key);
                                                } else {
                                                    self.expanded_table_subs.insert(sub_key.clone());
                                                    match kind {
                                                        "fields" => actions.push(TreeAction::ClickTable(tbl.name.clone())),
                                                        "indexes" if !self.table_indexes_cache.contains_key(&tbl.name) => {
                                                            actions.push(TreeAction::LoadTableSubMeta(tbl.name.clone(), "indexes"));
                                                        }
                                                        "fks" if !self.table_fks_cache.contains_key(&tbl.name) => {
                                                            actions.push(TreeAction::LoadTableSubMeta(tbl.name.clone(), "fks"));
                                                        }
                                                        "partitions" if !self.table_partitions_cache.contains_key(&tbl.name) => {
                                                            actions.push(TreeAction::LoadTableSubMeta(tbl.name.clone(), "partitions"));
                                                        }
                                                        _ => {}
                                                    }
                                                }
                                            }
                                            if sub_exp && kind != "fields" {
                                                let cached = match kind {
                                                    "indexes" => self.table_indexes_cache.get(&tbl.name),
                                                    "fks" => self.table_fks_cache.get(&tbl.name),
                                                    _ => self.table_partitions_cache.get(&tbl.name),
                                                };
                                                match cached {
                                                    None => {
                                                        let (lr, _) = ui.allocate_exact_size(Vec2::new(row_w, 17.0), egui::Sense::hover());
                                                        ui.painter().text(egui::pos2(lr.left() + 70.0, lr.center().y), egui::Align2::LEFT_CENTER, "加载中…", FontId::proportional(9.5), muted);
                                                    }
                                                    Some(list) if list.is_empty() => {
                                                        let (lr, _) = ui.allocate_exact_size(Vec2::new(row_w, 17.0), egui::Sense::hover());
                                                        ui.painter().text(egui::pos2(lr.left() + 70.0, lr.center().y), egui::Align2::LEFT_CENTER, "(无)", FontId::proportional(9.5), muted);
                                                    }
                                                    Some(list) => {
                                                        for (iname, idetail) in list.iter().take(40) {
                                                            let (lr, lresp) = ui.allocate_exact_size(Vec2::new(row_w, 18.0), egui::Sense::click());
                                                            if lresp.hovered() {
                                                                ui.painter().rect_filled(lr, CornerRadius::same(4), hover_bg);
                                                            }
                                                            let txt = if idetail.is_empty() { iname.clone() } else { format!("{iname} · {idetail}") };
                                                            let clip = ui.painter().with_clip_rect(lr);
                                                            clip.text(egui::pos2(lr.left() + 70.0, lr.center().y), egui::Align2::LEFT_CENTER, &txt, FontId::monospace(9.5), muted);
                                                            if lresp.hovered() {
                                                                lresp.on_hover_text(&txt);
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                        if self.expanded_table_subs.contains(&fields_key) && selected && !self.selected_columns.is_empty() {
                                            for col in self.selected_columns.iter().take(60) {
                                                let (fr, fresp) = ui.allocate_exact_size(Vec2::new(row_w, 18.0), egui::Sense::click());
                                                if fresp.hovered() {
                                                    ui.painter().rect_filled(fr, CornerRadius::same(4), hover_bg);
                                                }
                                                let tag = if col.primary_key { "PK " } else { "" };
                                                let clip = ui.painter().with_clip_rect(fr);
                                                clip.text(
                                                    egui::pos2(fr.left() + 70.0, fr.center().y),
                                                    egui::Align2::LEFT_CENTER,
                                                    format!("{tag}{} : {}", col.name, col.data_type),
                                                    FontId::monospace(9.5),
                                                    muted,
                                                );
                                                let cname = col.name.clone();
                                                let tname_c = tbl.name.clone();
                                                let sc_c = schema_label.clone();
                                                fresp.context_menu(|ui| {
                                                    antd_context_menu_style(ui, dark);
                                                    if antd_menu_item(ui, None, "复制字段名", None, false, dark).clicked() {
                                                        actions.push(TreeAction::CopyText(cname.clone(), "字段名".into()));
                                                        ui.close_menu();
                                                    }
                                                    if antd_menu_item(ui, None, "复制限定字段名", None, false, dark).clicked() {
                                                        let qc = format!("{}.{}", sql_drafts::quote_ident(active_engine, &tname_c), sql_drafts::quote_ident(active_engine, &cname));
                                                        actions.push(TreeAction::CopyText(qc, "限定字段名".into()));
                                                        ui.close_menu();
                                                    }
                                                    antd_menu_divider(ui, dark);
                                                    if antd_menu_item(ui, None, "重命名字段草稿…", None, false, dark).clicked() {
                                                        actions.push(TreeAction::OpenNamedDraft {
                                                            kind: "rename_col",
                                                            title: format!("重命名字段 — {tname_c}.{cname}"),
                                                            prompt: "输入新字段名（生成 RENAME COLUMN 草稿）：".into(),
                                                            default_val: format!("{cname}_new"),
                                                            target: format!("{tname_c}.{cname}"),
                                                        });
                                                        ui.close_menu();
                                                    }
                                                    if antd_menu_item(ui, None, "生成 DROP COLUMN 草稿", None, true, dark).clicked() {
                                                        let q = sql_drafts::quote_qualified(active_engine, &sc_c, &tname_c);
                                                        let ci = sql_drafts::quote_ident(active_engine, &cname);
                                                        actions.push(TreeAction::OpenSqlDraft(format!("删列 {cname}"), format!("ALTER TABLE {q} DROP COLUMN {ci};")));
                                                        ui.close_menu();
                                                    }
                                                });
                                            }
                                        }
                                    }
                                }
                            }

                            // Level 3: Views group
                            if draw_tree_folder(ui, 28.0, self.show_views_group, &format!("Views ({})", view_indices.len()), true).clicked() {
                                self.show_views_group = !self.show_views_group;
                            }
                            if self.show_views_group {
                                for &idx in view_indices.iter().take(500) {
                                    let tbl = &self.tables[idx];
                                    let selected = self.selected_table.as_deref() == Some(tbl.name.as_str());
                                    let (rect, resp) = ui.allocate_exact_size(Vec2::new(row_w, 24.0), egui::Sense::click());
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
                                    if resp.clicked() { actions.push(TreeAction::ClickTable(tbl.name.clone())); }
                                    if resp.double_clicked() { actions.push(TreeAction::PreviewTable(tbl.name.clone())); }
                                    let vname = tbl.name.clone();
                                    let sc_c = schema_label.clone();
                                    resp.context_menu(|ui| {
                                        antd_context_menu_style(ui, dark);
                                        if antd_menu_item(ui, None, "查询前 100 条", None, false, dark).clicked() { actions.push(TreeAction::PreviewTable(vname.clone())); ui.close_menu(); }
                                        if antd_menu_item(ui, None, "在新窗口生成 SELECT", None, false, dark).clicked() { actions.push(TreeAction::OpenInNewTabSelect(vname.clone())); ui.close_menu(); }
                                        if antd_menu_item(ui, None, "查看字段", None, false, dark).clicked() { actions.push(TreeAction::ViewStructure(vname.clone())); ui.close_menu(); }
                                        if antd_menu_item(ui, None, "查看视图定义…", None, false, dark).clicked() { actions.push(TreeAction::ViewDefinition(vname.clone())); ui.close_menu(); }
                                        antd_menu_divider(ui, dark);
                                        let qv = sql_drafts::quote_qualified(active_engine, &sc_c, &vname);
                                        if antd_menu_item(ui, None, "复制限定视图名", None, false, dark).clicked() { actions.push(TreeAction::CopyText(qv.clone(), "限定视图名".into())); ui.close_menu(); }
                                        if antd_menu_item(ui, None, "复制视图名", None, false, dark).clicked() { actions.push(TreeAction::CopyText(vname.clone(), "视图名".into())); ui.close_menu(); }
                                        antd_menu_divider(ui, dark);
                                        if antd_menu_item(ui, None, "生成 DROP VIEW 草稿", None, true, dark).clicked() {
                                            actions.push(TreeAction::OpenSqlDraft(format!("删除视图 {vname}"), format!("DROP VIEW {qv};")));
                                            ui.close_menu();
                                        }
                                        if antd_menu_item(ui, None, "刷新", None, false, dark).clicked() { actions.push(TreeAction::RefreshTree); ui.close_menu(); }
                                    });
                                }
                            }

                            // Level 3: Functions group
                            if draw_tree_folder(ui, 28.0, self.show_functions_group, "Functions (0)", true).clicked() {
                                self.show_functions_group = !self.show_functions_group;
                            }
                        }
                    }
                        }
                    } else {
                        let odb_resp = draw_tree_folder(ui, 4.0, false, &db_name, false);
                        if odb_resp.clicked() {
                            actions.push(TreeAction::SwitchDatabase(Some(db_name.clone())));
                        }
                        let odb_c = db_name.clone();
                        odb_resp.context_menu(|ui| {
                            antd_context_menu_style(ui, dark);
                            if antd_menu_item(ui, None, "切换为当前数据库", None, false, dark).clicked() {
                                actions.push(TreeAction::SwitchDatabase(Some(odb_c.clone())));
                                ui.close_menu();
                            }
                            if antd_menu_item(ui, None, "复制数据库名", None, false, dark).clicked() {
                                actions.push(TreeAction::CopyText(odb_c.clone(), "数据库名".into()));
                                ui.close_menu();
                            }
                        });
                    }
                }
            });
        }

        // Dispatch collected tree actions cleanly
        for act in actions {
            match act {
                TreeAction::ClickTable(t) => self.load_columns(t),
                TreeAction::PreviewTable(t) => {
                    let sql = sql_drafts::build_preview_sql(active_engine, &schema_label, &t, 100);
                    if let Some(tab) = self.tabs.get_mut(self.active_tab_idx) {
                        tab.sql = sql;
                        tab.title = t;
                    }
                    self.sql_selection_range = None;
                    self.workspace = WorkspaceMode::SqlEditor;
                    self.run_active_query();
                }
                TreeAction::OpenInNewTabSelect(t) => {
                    let sql = sql_drafts::build_preview_sql(active_engine, &schema_label, &t, 100);
                    self.open_sql_tab_with(format!("SELECT {t}"), sql, false);
                }
                TreeAction::ViewStructure(t) => {
                    self.struct_modal_table = t.clone();
                    self.struct_modal_schema = schema_label.clone();
                    self.load_columns(t);
                    self.modal = ActiveModal::TableStructure;
                }
                TreeAction::DesignTable(t) => {
                    self.designer_table_name = t.clone();
                    self.designer_ddl.clear();
                    if !t.is_empty() {
                        self.designer_sync_on_load = true;
                        self.load_columns(t);
                        ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new("drawer_state").with("td_alter"), true));
                    } else {
                        ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new("drawer_state").with("td_alter"), false));
                    }
                    self.drawer = RightDrawer::TableDesigner;
                }
                TreeAction::DumpStructureSql(t) => {
                    if self.selected_table.as_deref() == Some(t.as_str()) && !self.selected_columns.is_empty() {
                        let ddl = sql_drafts::build_table_structure_ddl(active_engine, &schema_label, &t, &self.selected_columns);
                        self.open_sql_tab_with(format!("DDL {t}"), ddl, false);
                    } else {
                        self.load_columns(t.clone());
                        self.struct_modal_table = t;
                        self.struct_modal_schema = schema_label.clone();
                        self.modal = ActiveModal::TableStructure;
                    }
                }
                TreeAction::ImportTable(t) => {
                    self.gis_target_table = if t.is_empty() { String::new() } else { format!("{schema_label}.{t}") };
                    self.gis_mode = GisExchangeMode::Import;
                    self.workspace = WorkspaceMode::GisExchange;
                }
                TreeAction::ExportTable(t) => {
                    self.gis_target_table = t;
                    self.gis_mode = GisExchangeMode::Export;
                    self.workspace = WorkspaceMode::GisExchange;
                }
                TreeAction::TransferTable(t) => {
                    ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new("drawer_state").with("ds_src_tbl"), t));
                    self.drawer = RightDrawer::DataSync;
                }
                TreeAction::CopyText(text, label) => {
                    ui.ctx().copy_text(text.clone());
                    let msg = format!("已复制{label}：{text}");
                    self.status_text = msg.clone();
                    self.push_toast(ToastKind::Success, msg);
                }
                TreeAction::OpenSqlDraft(title, sql) => {
                    self.open_sql_tab_with(title, sql, false);
                }
                TreeAction::OpenNamedDraft { kind, title, prompt, default_val, target } => {
                    self.open_named_draft(kind, title, prompt, default_val, schema_label.clone(), target);
                }
                TreeAction::ViewDefinition(v) => {
                    if let Some(profile) = self.active_profile().cloned() {
                        let sql = sql_drafts::build_view_definition_sql(profile.engine, &schema_label, &v);
                        if !sql.is_empty() {
                            let tx = self.tx.clone();
                            self.status_text = format!("正在查询视图 {v} 定义...");
                            self.rt.spawn(async move {
                                let res = db_core::execute_query(&profile, &sql, 10).await.map_err(|e| e.to_string()).map(|qr| {
                                    qr.rows.first()
                                        .and_then(|r| r.values().find_map(|val| val.as_str()).map(|s| s.to_string()))
                                        .unwrap_or_else(|| "-- 未查询到视图定义".into())
                                });
                                let _ = tx.send(BgEvent::ViewDefDone { title: format!("视图定义 {v}"), result: res });
                            });
                        }
                    }
                }
                TreeAction::SwitchDatabase(db_opt) => {
                    self.active_db_override = db_opt.clone();
                    self.show_db_group = true;
                    self.schemas.clear();
                    self.tables.clear();
                    self.tables_error = None;
                    self.expanded_tables.clear();
                    self.expanded_table_subs.clear();
                    self.table_indexes_cache.clear();
                    self.table_fks_cache.clear();
                    self.table_partitions_cache.clear();
                    self.status_text = match db_opt {
                        Some(d) => format!("已切换至数据库：{d}"),
                        None => "已返回默认数据库".into(),
                    };
                    self.refresh_schemas_and_tables();
                    self.capture_active_tab_context();
                }
                TreeAction::SwitchSchema(sc) => {
                    self.active_schema = sc;
                    self.show_schema_group = true;
                    self.show_tables_group = true;
                    self.refresh_tables();
                    self.capture_active_tab_context();
                }
                TreeAction::OpenNewQuery => self.new_sql_tab(),
                TreeAction::OpenObjectSearch => {
                    self.obj_search_query.clear();
                    self.modal = ActiveModal::ObjectSearch;
                }
                TreeAction::OpenBackup => self.drawer = RightDrawer::Backup,
                TreeAction::OpenSchemaSync => self.drawer = RightDrawer::SchemaSync,
                TreeAction::OpenIndexDiag(t) => {
                    ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new("drawer_state").with("idx_tbl"), t));
                    self.drawer = RightDrawer::IndexDiagnostic;
                }
                TreeAction::OpenPostgisProcessing(t) => {
                    self.open_postgis_processing(schema_label.clone(), t);
                }
                TreeAction::OpenTableDataEditor(t) => {
                    self.open_table_data_editor(schema_label.clone(), t);
                }
                TreeAction::LoadTableSubMeta(t, kind) => {
                    self.load_table_sub_meta(t, kind);
                }
                TreeAction::RefreshTree => {
                    self.table_indexes_cache.clear();
                    self.table_fks_cache.clear();
                    self.table_partitions_cache.clear();
                    self.refresh_schemas_and_tables();
                }
            }
        }
    }

    fn render_workspace_head(&mut self, ui: &mut egui::Ui, icon: Icon, title: &str, subtitle: &str) {
        let dark = self.dark_mode;
        let accent = if dark { BRAND_SKY_DARK } else { BRAND_SKY };
        let muted = if dark { Color32::from_rgb(0x9A, 0xAA, 0xBC) } else { Color32::from_rgb(0x66, 0x73, 0x6A) };
        let soft_bg = if dark { Color32::from_rgb(0x26, 0x36, 0x46) } else { Color32::from_rgb(0xE8, 0xEF, 0xF6) };

        let head_w = ui.available_width().max(320.0);
        ui.allocate_ui_with_layout(
            Vec2::new(head_w, 34.0),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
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
                        let resp = resp.on_hover_text(format!("切换到{label}工作区"));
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
            },
        );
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
        let mut comment_clicked = false;
        let mut open_sql_clicked = false;
        let mut save_sql_clicked = false;
        let mut selected_conn_change: Option<String> = None;
        let mut selected_db_change: Option<String> = None;
        let mut selected_schema_change: Option<String> = None;

        let active_conn_select = self
            .active_profile()
            .map(|p| format!("{} · {}", p.name, engine_slug(p.engine)))
            .unwrap_or_else(|| "选择连接".into());
        let active_engine = self.active_profile().map(|p| p.engine).unwrap_or(DatabaseEngine::Postgres);
        let active_db = self
            .effective_profile()
            .and_then(|p| p.database)
            .unwrap_or_else(|| "main".into());
        let mut db_options = self.databases.clone();
        if !db_options.iter().any(|d| d == &active_db) {
            db_options.push(active_db.clone());
        }
        let active_schema = self.current_schema();
        let schema_list: Vec<String> = if self.schemas.is_empty() {
            vec![active_schema.clone()]
        } else {
            self.schemas.clone()
        };

        // ---- Connection & Action Toolbar (adaptive: single row when wide, 2 rows when narrow) ----
        let has_active_result = self.tabs.get(self.active_tab_idx).and_then(|t| t.result.as_ref()).is_some();
        let toolbar_bg = if dark { Color32::from_rgb(0x26, 0x2D, 0x2A) } else { Color32::from_rgb(0xF7, 0xF8, 0xF6) };
        egui::Frame::new()
            .fill(toolbar_bg)
            .stroke(Stroke::NONE)
            .corner_radius(CornerRadius::ZERO)
            .inner_margin(Margin::symmetric(10, 4))
            .show(ui, |ui| {
                let avail_w = ui.available_width();
                ui.set_width(avail_w);
                ui.spacing_mut().item_spacing.y = 4.0;
                let single_row = avail_w >= 1060.0;
                let (conn_w, db_w, schema_w, mode_w) = if single_row {
                    (210.0, 132.0, 132.0, 76.0)
                } else {
                    (220.0, 136.0, 150.0, 78.0)
                };

                let mut render_left = |app: &mut Self, ui: &mut egui::Ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    antd_select(ui, "sql_conn_cb", &active_conn_select, conn_w, dark, |ui| {
                        for c in &app.connections {
                            let is_sel = app.active_conn_id.as_deref() == Some(c.id.as_str());
                            if ui.selectable_label(is_sel, format!("{} · {}", c.name, engine_slug(c.engine))).clicked() {
                                selected_conn_change = Some(c.id.clone());
                            }
                        }
                    });
                    antd_select(ui, "sql_db_cb", &active_db, db_w, dark, |ui| {
                        for db in &db_options {
                            if ui.selectable_label(*db == active_db, db).clicked() {
                                selected_db_change = Some(db.clone());
                            }
                        }
                    });
                    antd_select(ui, "sql_schema_cb", &active_schema, schema_w, dark, |ui| {
                        for sc in &schema_list {
                            if ui.selectable_label(*sc == active_schema, sc).clicked() {
                                selected_schema_change = Some(sc.clone());
                            }
                        }
                    });
                    let exec_mode_label = app.sql_exec_mode.clone();
                    antd_select(ui, "sql_mode_cb", &exec_mode_label, mode_w, dark, |ui| {
                        for m in ["默认", "开发", "测试", "生产"] {
                            ui.selectable_value(&mut app.sql_exec_mode, m.into(), m);
                        }
                    });
                    if tool_btn(
                        ui,
                        if app.sql_read_only { Icon::Lock } else { Icon::Unlock },
                        if app.sql_read_only { Some("只读锁") } else { None },
                        if app.sql_read_only { BRAND_WARN } else { muted },
                        app.sql_read_only,
                    )
                    .on_hover_text(if app.sql_read_only { "已开启只读保护锁（点击解锁）" } else { "点击开启只读保护锁，阻止写入/DDL" })
                    .clicked()
                    {
                        app.sql_read_only = !app.sql_read_only;
                    }
                };

                let mut render_right = |app: &mut Self, ui: &mut egui::Ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    if tool_btn(ui, Icon::Refresh, None, fg, false).on_hover_text("刷新元数据").clicked() {
                        app.refresh_schemas_and_tables();
                    }
                    if tool_btn(ui, Icon::History, Some("历史"), fg, app.drawer == RightDrawer::QueryHistory)
                        .on_hover_text("最近查询与已收藏 SQL 预设")
                        .clicked()
                    {
                        app.toggle_drawer(RightDrawer::QueryHistory);
                    }
                    if tool_btn(ui, Icon::Sparkles, Some("AI 助手"), fg, app.drawer == RightDrawer::AiAssistant)
                        .on_hover_text(if app.drawer == RightDrawer::AiAssistant { "收起 AI 助手" } else { "打开 AI 助手" })
                        .clicked()
                    {
                        app.toggle_drawer(RightDrawer::AiAssistant);
                    }
                    let sp_col = if has_active_result { fg } else { muted };
                    if tool_btn(ui, Icon::MapPin, None, sp_col, app.drawer == RightDrawer::SpatialPreview)
                        .on_hover_text("空间结果预览（原始几何完整渲染）")
                        .clicked()
                    {
                        if app.drawer == RightDrawer::SpatialPreview {
                            app.drawer = RightDrawer::None;
                        } else {
                            app.open_spatial_preview(None);
                        }
                    }
                    if tool_btn(ui, Icon::Download, Some("执行并导出"), fg, false)
                        .on_hover_text("执行选中的 SQL 或当前编辑内容，将完整结果保存为 NDJSON")
                        .clicked()
                    {
                        export_clicked = true;
                    }
                    if tool_btn(ui, Icon::Braces, Some("查询构建器"), fg, app.modal == ActiveModal::QueryBuilder)
                        .on_hover_text("按表、字段和过滤条件生成 SELECT 草稿")
                        .clicked()
                    {
                        app.modal = ActiveModal::QueryBuilder;
                    }
                    if tool_btn(ui, Icon::Format, Some("格式化"), fg, false)
                        .on_hover_text("美化 / 格式化 SQL（Ctrl+Shift+F；支持仅格式化选中部分）")
                        .clicked()
                    {
                        format_clicked = true;
                    }
                    if tool_btn(ui, Icon::Save, None, fg, false).on_hover_text("保存 SQL (Ctrl+S)").clicked() {
                        save_sql_clicked = true;
                    }
                    if tool_btn(ui, Icon::FolderOpen, None, fg, false).on_hover_text("打开 SQL 文件").clicked() {
                        open_sql_clicked = true;
                    }
                    let running = app.tabs.get(app.active_tab_idx).is_some_and(|t| t.running);
                    if running {
                        if antd_button(ui, "取消执行", None, BtnKind::Danger, dark)
                            .on_hover_text("取消执行（向数据库请求中止当前查询）")
                            .clicked()
                        {
                            app.cancel_active_query();
                        }
                    } else if tool_btn(ui, Icon::Play, Some("执行查询"), BRAND_EMERALD, false)
                        .on_hover_text(
                            if app.active_profile().is_none() {
                                "请先选择数据库连接"
                            } else if app.tabs.get(app.active_tab_idx).map_or(true, |t| t.sql.trim().is_empty()) {
                                "请输入 SQL 语句"
                            } else {
                                "执行查询（F5 / Ctrl+Enter；选中部分 SQL 时仅执行选中内容）"
                            },
                        )
                        .clicked()
                    {
                        run_clicked = true;
                    }
                    if tool_btn(ui, Icon::Plus, Some("新建查询"), fg, false)
                        .on_hover_text("再开一个 SQL 编辑窗口")
                        .clicked()
                    {
                        new_tab_clicked = true;
                    }
                };

                if single_row {
                    ui.horizontal(|ui| {
                        render_left(self, ui);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            render_right(self, ui);
                        });
                    });
                } else {
                    ui.horizontal_wrapped(|ui| {
                        render_left(self, ui);
                    });
                    ui.horizontal_wrapped(|ui| {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            render_right(self, ui);
                        });
                    });
                }
            });

        if let Some(id) = selected_conn_change {
            if self.active_conn_id.as_deref() != Some(id.as_str()) {
                self.active_conn_id = Some(id.clone());
                self.active_db_override = None;
                self.databases.clear();
                self.schemas.clear();
                self.tables.clear();
                self.tables_error = None;
                self.expanded_tables.clear();
                self.expanded_table_subs.clear();
                self.table_indexes_cache.clear();
                self.table_fks_cache.clear();
                self.table_partitions_cache.clear();
                self.selected_table = None;
                self.selected_columns.clear();
                if let Some(tab) = self.tabs.get_mut(self.active_tab_idx) {
                    tab.conn_id = Some(id);
                    tab.db_override = None;
                    tab.schema.clear();
                    tab.result = None;
                    tab.results.clear();
                    tab.active_result_idx = 0;
                    tab.error = None;
                }
                self.refresh_schemas_and_tables();
                self.capture_active_tab_context();
            }
        }
        if let Some(db) = selected_db_change {
            let current_db = self
                .effective_profile()
                .and_then(|p| p.database)
                .unwrap_or_default();
            if current_db != db {
                let default_db = self.active_profile().and_then(|p| p.database.clone());
                self.active_db_override = if default_db.as_deref() == Some(db.as_str()) {
                    None
                } else {
                    Some(db.clone())
                };
                self.schemas.clear();
                self.tables.clear();
                self.tables_error = None;
                self.expanded_tables.clear();
                self.expanded_table_subs.clear();
                self.table_indexes_cache.clear();
                self.table_fks_cache.clear();
                self.table_partitions_cache.clear();
                self.selected_table = None;
                self.selected_columns.clear();
                if let Some(tab) = self.tabs.get_mut(self.active_tab_idx) {
                    tab.db_override = self.active_db_override.clone();
                    tab.schema.clear();
                    tab.result = None;
                    tab.results.clear();
                    tab.active_result_idx = 0;
                    tab.error = None;
                }
                self.refresh_schemas_and_tables();
                self.capture_active_tab_context();
                self.status_text = format!("已切换数据库：{db}");
            }
        }
        if let Some(sc) = selected_schema_change {
            self.active_schema = sc.clone();
            if let Some(tab) = self.tabs.get_mut(self.active_tab_idx) {
                tab.schema = sc;
            }
            self.refresh_tables();
        }
        if new_tab_clicked {
            self.new_sql_tab();
        }
        // Keyboard shortcuts aligned with desktop SqlCodeEditor.tsx
        if ui.input(|i| i.modifiers.ctrl && i.modifiers.shift && i.key_pressed(egui::Key::F)) {
            format_clicked = true;
        } else if ui.input(|i| i.modifiers.ctrl && !i.modifiers.shift && i.key_pressed(egui::Key::F)) {
            self.sql_find_open = true;
        }
        if ui.input(|i| i.modifiers.ctrl && !i.modifiers.shift && i.key_pressed(egui::Key::H)) {
            self.sql_find_open = true;
            self.sql_replace_open = true;
        }
        if self.sql_find_open && self.modal == ActiveModal::None && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.sql_find_open = false;
            self.sql_replace_open = false;
        }
        if self.modal == ActiveModal::None && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            let tok = self
                .tabs
                .get(self.active_tab_idx)
                .map(|t| sql_drafts::extract_prefix_token_before_cursor(&t.sql, self.sql_cursor_char).2)
                .unwrap_or_default();
            let auto_visible = tok.len() >= 2 && tok.to_ascii_lowercase().starts_with("st_");
            if self.sql_ac_open || auto_visible {
                self.sql_ac_open = false;
                self.sql_ac_suppressed = if tok.is_empty() { None } else { Some(tok) };
            }
        }
        if ui.input(|i| i.modifiers.ctrl && i.key_pressed(egui::Key::Space)) {
            self.sql_ac_open = !self.sql_ac_open;
            self.sql_ac_suppressed = None;
        }
        if ui.input(|i| i.modifiers.ctrl && !i.modifiers.shift && i.key_pressed(egui::Key::Slash)) {
            comment_clicked = true;
        }
        if ui.input(|i| i.modifiers.ctrl && i.key_pressed(egui::Key::Enter)) {
            run_clicked = true;
        }

        if format_clicked {
            if let Some(tab) = self.tabs.get_mut(self.active_tab_idx) {
                if let Some((a, b)) = self.sql_selection_range {
                    if a != b {
                        let (bs, be) = sql_drafts::char_range_to_byte_range(&tab.sql, a, b);
                        let formatted = sql_format::format_sql(&tab.sql[bs..be]);
                        let mut next = String::with_capacity(tab.sql.len() + formatted.len());
                        next.push_str(&tab.sql[..bs]);
                        next.push_str(&formatted);
                        next.push_str(&tab.sql[be..]);
                        tab.sql = next;
                        self.status_text = "已格式化选中 SQL 片段".into();
                    } else {
                        tab.sql = sql_format::format_sql(&tab.sql);
                        self.status_text = "已格式化 SQL".into();
                    }
                } else {
                    tab.sql = sql_format::format_sql(&tab.sql);
                    self.status_text = "已格式化 SQL".into();
                }
            }
        }
        if comment_clicked {
            if let Some(tab) = self.tabs.get_mut(self.active_tab_idx) {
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
        if run_clicked {
            self.run_active_query();
        }

        ui.add_space(4.0);

        // ---- SQL Editor Card + Draggable Splitter + Query Results Card ----
        let card_outer_w = ui.available_width().max(240.0);
        let status_strip_h = 22.0;
        let splitter_h = 8.0;
        let total_work_h = (ui.available_height() - status_strip_h - 6.0).max(240.0);
        let split_id = egui::Id::new("sql_workbench_split_ratio");
        let mut split_ratio = ui.ctx().data_mut(|d| *d.get_temp_mut_or(split_id, 0.56_f32));
        split_ratio = split_ratio.clamp(0.22, 0.80);
        let editor_card_h = ((total_work_h - splitter_h) * split_ratio).max(140.0);
        let results_card_h = (total_work_h - splitter_h - editor_card_h).max(100.0);

        let mut editor_run_deferred = false;
        let mut editor_open_find = false;

        // ---- SQL Editor Card ----
        let editor_inner_w = (card_outer_w - 2.0).max(200.0);
        egui::Frame::new()
            .fill(card_bg)
            .stroke(Stroke::NONE)
            .corner_radius(CornerRadius::ZERO)
            .inner_margin(Margin::ZERO)
            .show(ui, |ui| {
                ui.set_min_size(Vec2::new(editor_inner_w, editor_card_h));
                ui.set_max_size(Vec2::new(editor_inner_w, editor_card_h));
                ui.spacing_mut().item_spacing.y = 0.0;
                let card_top = ui.cursor().top();

                // Header bar
                egui::Frame::new()
                    .fill(toolbar_bg)
                    .corner_radius(CornerRadius::ZERO)
                    .inner_margin(Margin::symmetric(10, 5))
                    .show(ui, |ui| {
                        ui.set_width((editor_inner_w - 20.0).max(120.0));
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("{} SQL 编辑器").size(11.5).color(muted));
                            if let Some((a, b)) = self.sql_selection_range {
                                let sel_len = b.saturating_sub(a);
                                if sel_len > 0 {
                                    ui.add_space(6.0);
                                    ui.label(RichText::new(format!("已选中 {sel_len} 字符（运行/格式化仅作用于选区）")).size(10.5).color(accent));
                                }
                            }
                        });
                    });
                let (hsep, _) = ui.allocate_exact_size(Vec2::new(editor_inner_w, 1.0), egui::Sense::hover());
                ui.painter().line_segment([hsep.left_top(), hsep.right_top()], Stroke::new(1.0_f32, border_col));

                // 32px tab bar with full Desktop-aligned right-click context menu
                enum TabCtxAction {
                    Rename(usize),
                    New,
                    Duplicate(usize),
                    Close(usize),
                    CloseOthers(usize),
                    CloseRight(usize),
                    CloseAll,
                }
                let mut tab_action: Option<TabCtxAction> = None;
                let mut switch_tab_idx: Option<usize> = None;
                let tab_conn_names: Vec<String> = self
                    .tabs
                    .iter()
                    .map(|tab| {
                        tab.conn_id
                            .as_deref()
                            .and_then(|id| self.connections.iter().find(|c| c.id == id))
                            .map(|c| c.name.clone())
                            .unwrap_or_else(|| "选择连接".into())
                    })
                    .collect();

                egui::Frame::new()
                    .fill(subtle_bg)
                    .inner_margin(Margin::symmetric(6, 4))
                    .show(ui, |ui| {
                        ui.set_width((editor_inner_w - 12.0).max(120.0));
                        ui.set_min_height(26.0);
                        ScrollArea::horizontal().id_salt("sql_tabs_hscroll").show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 4.0;
                                let tab_count = self.tabs.len();
                                for (i, tab) in self.tabs.iter().enumerate() {
                                    let active = i == self.active_tab_idx;
                                    let bg = if active { card_bg } else { subtle_bg };
                                    let stroke = Stroke::new(1.0_f32, if active { Color32::from_rgb(0xCB, 0xD3, 0xCD) } else { border_col });
                                    let frame_resp = egui::Frame::new()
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
                                                let lbl_resp = ui
                                                    .add(
                                                        egui::Label::new(RichText::new(&tab.title).size(11.5).color(title_col))
                                                            .sense(egui::Sense::click()),
                                                    )
                                                    .on_hover_text("单击切换标签页，双击重命名标签页，右键更多操作");
                                                if lbl_resp.clicked() {
                                                    switch_tab_idx = Some(i);
                                                }
                                                if lbl_resp.double_clicked() {
                                                    tab_action = Some(TabCtxAction::Rename(i));
                                                }
                                                if let Some(conn_lbl) = tab_conn_names.get(i) {
                                                    ui.label(RichText::new(conn_lbl).size(10.5).color(muted));
                                                }
                                                if tab_count > 1
                                                    && ui
                                                        .add(egui::Button::new(RichText::new("×").size(12.0).color(muted)).frame(false))
                                                        .on_hover_text("关闭标签页")
                                                        .clicked()
                                                {
                                                    tab_action = Some(TabCtxAction::Close(i));
                                                }
                                            });
                                        })
                                        .response;

                                    let tab_interact = ui.interact(frame_resp.rect, ui.id().with(("sql_tab_ctx", &tab.id)), egui::Sense::click());
                                    if tab_interact.clicked() {
                                        switch_tab_idx = Some(i);
                                    }
                                    tab_interact.context_menu(|ui| {
                                        antd_context_menu_style(ui, dark);
                                        if antd_menu_item(ui, None, "重命名…", None, false, dark).clicked() {
                                            tab_action = Some(TabCtxAction::Rename(i));
                                            ui.close_menu();
                                        }
                                        if antd_menu_item(ui, None, "新建查询", None, false, dark).clicked() {
                                            tab_action = Some(TabCtxAction::New);
                                            ui.close_menu();
                                        }
                                        if antd_menu_item(ui, None, "复制标签页", None, false, dark).clicked() {
                                            tab_action = Some(TabCtxAction::Duplicate(i));
                                            ui.close_menu();
                                        }
                                        antd_menu_divider(ui, dark);
                                        if tab_count > 1 && antd_menu_item(ui, None, "关闭", None, false, dark).clicked() {
                                            tab_action = Some(TabCtxAction::Close(i));
                                            ui.close_menu();
                                        }
                                        if tab_count > 1 && antd_menu_item(ui, None, "关闭其他标签页", None, false, dark).clicked() {
                                            tab_action = Some(TabCtxAction::CloseOthers(i));
                                            ui.close_menu();
                                        }
                                        if i + 1 < tab_count && antd_menu_item(ui, None, "关闭右侧标签页", None, false, dark).clicked() {
                                            tab_action = Some(TabCtxAction::CloseRight(i));
                                            ui.close_menu();
                                        }
                                        if antd_menu_item(ui, None, "关闭所有标签页", None, true, dark).clicked() {
                                            tab_action = Some(TabCtxAction::CloseAll);
                                            ui.close_menu();
                                        }
                                    });
                                }
                                if tool_btn(ui, Icon::Plus, None, muted, false).on_hover_text("新建查询标签").clicked() {
                                    tab_action = Some(TabCtxAction::New);
                                }
                            });
                        });
                    });

                if let Some(idx) = switch_tab_idx {
                    self.switch_sql_tab_to(idx);
                }

                if let Some(act) = tab_action {
                    match act {
                        TabCtxAction::Rename(i) => {
                            if let Some(t) = self.tabs.get(i) {
                                self.rename_tab_idx = Some(i);
                                self.rename_tab_title = t.title.clone();
                                self.modal = ActiveModal::RenameTab;
                            }
                        }
                        TabCtxAction::New => self.new_sql_tab(),
                        TabCtxAction::Duplicate(i) => {
                            if let Some(src) = self.tabs.get(i).cloned() {
                                let title = format!("{} 副本", src.title);
                                self.open_sql_tab_with(title, src.sql, false);
                                let new_idx = self.tabs.len() - 1;
                                if let Some(tab) = self.tabs.get_mut(new_idx) {
                                    tab.conn_id = src.conn_id.clone();
                                    tab.db_override = src.db_override.clone();
                                    tab.schema = src.schema.clone();
                                }
                                self.restore_active_tab_context();
                            }
                        }
                        TabCtxAction::Close(i) => {
                            if self.tabs.len() > 1 && i < self.tabs.len() {
                                let active_id = self.tabs.get(self.active_tab_idx).map(|t| t.id.clone());
                                self.tabs.remove(i);
                                self.active_tab_idx = active_id
                                    .and_then(|id| self.tabs.iter().position(|t| t.id == id))
                                    .unwrap_or_else(|| self.active_tab_idx.min(self.tabs.len() - 1));
                                self.restore_active_tab_context();
                            }
                        }
                        TabCtxAction::CloseOthers(i) => {
                            if let Some(keep) = self.tabs.get(i).cloned() {
                                self.tabs = vec![keep];
                                self.active_tab_idx = 0;
                                self.restore_active_tab_context();
                            }
                        }
                        TabCtxAction::CloseRight(i) => {
                            let active_id = self.tabs.get(self.active_tab_idx).map(|t| t.id.clone());
                            self.tabs.truncate(i + 1);
                            self.active_tab_idx = active_id
                                .and_then(|id| self.tabs.iter().position(|t| t.id == id))
                                .unwrap_or_else(|| self.tabs.len() - 1);
                            self.restore_active_tab_context();
                        }
                        TabCtxAction::CloseAll => {
                            let conn_id = self.active_conn_id.clone();
                            let db_override = self.active_db_override.clone();
                            let schema = self.current_schema();
                            self.tabs = vec![SqlTab {
                                id: Uuid::new_v4().to_string(),
                                title: "查询 1".into(),
                                sql: String::new(),
                                result: None,
                                results: Vec::new(),
                                active_result_idx: 0,
                                error: None,
                                running: false,
                                conn_id,
                                db_override,
                                schema,
                            }];
                            self.active_tab_idx = 0;
                        }
                    }
                }

                let (tsep, _) = ui.allocate_exact_size(Vec2::new(editor_inner_w, 1.0), egui::Sense::hover());
                ui.painter().line_segment([tsep.left_top(), tsep.right_top()], Stroke::new(1.0_f32, border_col));

                // Inline Find & Replace bar (Ctrl+F / Ctrl+H)
                if self.sql_find_open {
                    let active_idx = self.active_tab_idx;
                    let match_ranges = self
                        .tabs
                        .get(active_idx)
                        .map(|t| sql_drafts::find_all_match_ranges(&t.sql, &self.sql_find_query, self.sql_find_case_sensitive))
                        .unwrap_or_default();
                    let match_count = match_ranges.len();
                    if match_count > 0 && self.sql_find_match_idx >= match_count {
                        self.sql_find_match_idx = 0;
                    }
                    egui::Frame::new()
                        .fill(subtle_bg)
                        .inner_margin(Margin::symmetric(8, 4))
                        .show(ui, |ui| {
                            ui.set_width((editor_inner_w - 16.0).max(120.0));
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 4.0;
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 6.0;
                                    let chevron = if self.sql_replace_open { "▾" } else { "▸" };
                                    if ui.add(egui::Button::new(RichText::new(chevron).size(11.0).color(muted)).frame(false)).on_hover_text("展开/折叠替换").clicked() {
                                        self.sql_replace_open = !self.sql_replace_open;
                                    }
                                    ui.add(
                                        egui::TextEdit::singleline(&mut self.sql_find_query)
                                            .desired_width(180.0)
                                            .hint_text("查找…"),
                                    );
                                    let badge = if self.sql_find_query.is_empty() {
                                        String::new()
                                    } else if match_count == 0 {
                                        "无匹配".into()
                                    } else {
                                        format!("{} / {}", self.sql_find_match_idx + 1, match_count)
                                    };
                                    if !badge.is_empty() {
                                        ui.label(RichText::new(badge).size(11.0).color(if match_count == 0 { BRAND_DANGER } else { muted }));
                                    }
                                    let cs_btn = ui.selectable_label(self.sql_find_case_sensitive, RichText::new("Aa").size(11.0)).on_hover_text("区分大小写");
                                    if cs_btn.clicked() {
                                        self.sql_find_case_sensitive = !self.sql_find_case_sensitive;
                                    }
                                    if ui.small_button("上一个").on_hover_text("上一个匹配（Shift+Enter）").clicked() && match_count > 0 {
                                        self.sql_find_match_idx = if self.sql_find_match_idx == 0 { match_count - 1 } else { self.sql_find_match_idx - 1 };
                                        if let Some(tab) = self.tabs.get(active_idx) {
                                            if let Some(&(s, _)) = match_ranges.get(self.sql_find_match_idx) {
                                                let line = tab.sql[..s].bytes().filter(|&b| b == b'\n').count() + 1;
                                                self.status_text = format!("匹配 {}/{match_count}（第 {line} 行）", self.sql_find_match_idx + 1);
                                            }
                                        }
                                    }
                                    if ui.small_button("下一个").on_hover_text("下一个匹配（Enter）").clicked() && match_count > 0 {
                                        self.sql_find_match_idx = (self.sql_find_match_idx + 1) % match_count;
                                        if let Some(tab) = self.tabs.get(active_idx) {
                                            if let Some(&(s, _)) = match_ranges.get(self.sql_find_match_idx) {
                                                let line = tab.sql[..s].bytes().filter(|&b| b == b'\n').count() + 1;
                                                self.status_text = format!("匹配 {}/{match_count}（第 {line} 行）", self.sql_find_match_idx + 1);
                                            }
                                        }
                                    }
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        if ui.add(egui::Button::new(RichText::new("×").size(13.0).color(muted)).frame(false)).on_hover_text("关闭 (Esc)").clicked() {
                                            self.sql_find_open = false;
                                            self.sql_replace_open = false;
                                        }
                                    });
                                });
                                if self.sql_replace_open {
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 6.0;
                                        ui.add_space(16.0);
                                        ui.add(
                                            egui::TextEdit::singleline(&mut self.sql_replace_text)
                                                .desired_width(180.0)
                                                .hint_text("替换为…"),
                                        );
                                        if ui.small_button("替换当前").on_hover_text("替换当前匹配项").clicked() && match_count > 0 {
                                            if let Some(tab) = self.tabs.get_mut(active_idx) {
                                                if let Some(next_sql) = sql_drafts::replace_match_at(
                                                    &tab.sql,
                                                    &self.sql_find_query,
                                                    &self.sql_replace_text,
                                                    self.sql_find_match_idx,
                                                    self.sql_find_case_sensitive,
                                                ) {
                                                    tab.sql = next_sql;
                                                    self.status_text = "已替换当前匹配项".into();
                                                }
                                            }
                                        }
                                        if ui.small_button("全部替换").on_hover_text("全部替换所有匹配项").clicked() && match_count > 0 {
                                            if let Some(tab) = self.tabs.get_mut(active_idx) {
                                                let (next_sql, n) = sql_drafts::replace_all_matches(
                                                    &tab.sql,
                                                    &self.sql_find_query,
                                                    &self.sql_replace_text,
                                                    self.sql_find_case_sensitive,
                                                );
                                                if n > 0 {
                                                    tab.sql = next_sql;
                                                    self.status_text = format!("已全部替换 {n} 处匹配项");
                                                }
                                            }
                                        }
                                    });
                                }
                            });
                        });
                    let (fsep, _) = ui.allocate_exact_size(Vec2::new(editor_inner_w, 1.0), egui::Sense::hover());
                    ui.painter().line_segment([fsep.left_top(), fsep.right_top()], Stroke::new(1.0_f32, border_col));
                }

                // P3-1: Smart SQL Autocomplete popup context (Ctrl+Space or ST_*)
                let ac_context: Option<(usize, usize, String, Vec<(&'static str, String, &'static str)>)> = {
                    let (tok_s, tok_e, tok) = self
                        .tabs
                        .get(self.active_tab_idx)
                        .map(|t| sql_drafts::extract_prefix_token_before_cursor(&t.sql, self.sql_cursor_char))
                        .unwrap_or((0, 0, String::new()));
                    let auto_show = tok.len() >= 2
                        && tok.to_ascii_lowercase().starts_with("st_")
                        && self.sql_ac_suppressed.as_deref() != Some(tok.as_str());
                    if self.sql_ac_open || auto_show {
                        let suggestions = sql_drafts::sql_autocomplete_suggestions(&tok, &self.tables, &self.selected_columns);
                        Some((tok_s, tok_e, tok, suggestions))
                    } else {
                        None
                    }
                };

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
                        .drag_to_scroll(false)
                        .max_height(body_h)
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui.set_min_width(editor_inner_w);
                            ui.horizontal_top(|ui| {
                                ui.spacing_mut().item_spacing.x = 0.0;
                                let gutter_text = (1..=gutter_rows).map(|n| format!("{n:>3}")).collect::<Vec<_>>().join("\n");
                                let mut gutter_job = egui::text::LayoutJob::default();
                                gutter_job.append(
                                    &gutter_text,
                                    0.0,
                                    egui::TextFormat {
                                        font_id: editor_mono_font(12.0),
                                        color: muted,
                                        line_height: Some(20.0), valign: egui::Align::Center,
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
                                let div_h = (gutter_rows as f32 * 20.0 + 8.0).max(body_h);
                                let (gdiv, _) = ui.allocate_exact_size(Vec2::new(1.0, div_h), egui::Sense::hover());
                                ui.painter().line_segment([gdiv.left_top(), gdiv.left_bottom()], Stroke::new(1.0_f32, border_col));

                                let mut layouter = |ui: &egui::Ui, string: &str, wrap_width: f32| {
                                    let mut job = sql_highlight::highlight_sql_job(string, editor_mono_font(12.0), dark);
                                    job.wrap.max_width = wrap_width;
                                    ui.fonts(|f| f.layout_job(job))
                                };
                                let edit_out = egui::TextEdit::multiline(&mut tab.sql)
                                    .id(egui::Id::new(("sql_code_editor", &tab.id)))
                                    .frame(false)
                                    .margin(Margin { left: 10, right: 6, top: 4, bottom: 4 })
                                    .desired_rows(gutter_rows)
                                    .desired_width(code_w)
                                    .hint_text("输入 SQL 查询...（Ctrl+Space 智能补全，选中片段可单独运行/格式化）")
                                    .layouter(&mut layouter)
                                    .show(ui);
                                if let Some(cr) = edit_out.cursor_range {
                                    let a = cr.primary.ccursor.index;
                                    let b = cr.secondary.ccursor.index;
                                    self.sql_cursor_char = a;
                                    if edit_out.response.has_focus() || a != b {
                                        self.sql_selection_range = if a != b { Some((a.min(b), a.max(b))) } else { None };
                                    }
                                }
                                let edit_resp = edit_out.response;
                                if let Some((tok_s, tok_e, tok_text, suggestions)) = &ac_context {
                                    if !suggestions.is_empty() {
                                        let anchor_x = edit_resp.rect.left() + 46.0;
                                        let anchor_y = (edit_resp.rect.top() + 22.0)
                                            .min(ui.ctx().screen_rect().bottom() - 240.0)
                                            .max(ui.ctx().screen_rect().top() + 40.0);
                                        let mut apply_insert: Option<String> = None;
                                        let mut close_popup = false;
                                        egui::Area::new(egui::Id::new("sql_ac_popup"))
                                            .order(egui::Order::Foreground)
                                            .fixed_pos(egui::pos2(anchor_x, anchor_y))
                                            .show(ui.ctx(), |ui| {
                                                egui::Frame::popup(ui.style())
                                                    .fill(card_bg)
                                                    .stroke(Stroke::new(1.0_f32, border_col))
                                                    .corner_radius(CornerRadius::same(6))
                                                    .inner_margin(Margin::same(6))
                                                    .show(ui, |ui| {
                                                        ui.set_max_width(440.0);
                                                        ui.label(RichText::new(format!("SQL 补全 · {} 项", suggestions.len())).size(10.5).color(muted));
                                                        ScrollArea::vertical().id_salt("sql_ac_popup_scroll").max_height(220.0).show(ui, |ui| {
                                                            for (kind, text, desc) in suggestions {
                                                                let label = format!("[{kind}] {text}  {desc}");
                                                                if ui.add(egui::Button::new(RichText::new(label).size(11.0).color(fg)).fill(card_bg).stroke(Stroke::NONE).min_size(Vec2::new(400.0, 22.0))).clicked() {
                                                                    apply_insert = Some(text.clone());
                                                                }
                                                            }
                                                        });
                                                        if ui.small_button("关闭").on_hover_text("关闭 SQL 补全列表（Esc）").clicked() { close_popup = true; }
                                                    });
                                            });
                                        if let Some(ins) = apply_insert {
                                            if *tok_s <= *tok_e && *tok_e <= tab.sql.len() {
                                                let mut next = String::with_capacity(tab.sql.len() + ins.len());
                                                next.push_str(&tab.sql[..*tok_s]);
                                                next.push_str(&ins);
                                                next.push_str(&tab.sql[*tok_e..]);
                                                self.sql_cursor_char = next[..*tok_s].chars().count() + ins.chars().count();
                                                tab.sql = next;
                                                let suppressed: String = ins
                                                    .chars()
                                                    .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                                                    .collect();
                                                self.sql_ac_suppressed = Some(if suppressed.is_empty() { ins.clone() } else { suppressed });
                                                self.sql_ac_open = false;
                                            }
                                        }
                                        if close_popup {
                                            self.sql_ac_open = false;
                                            self.sql_ac_suppressed = Some(tok_text.clone());
                                        }
                                    }
                                }
                                // Right-click context menu aligned with desktop SqlCodeEditor.tsx
                                edit_resp.context_menu(|ui| {
                                    antd_context_menu_style(ui, dark);
                                    ui.set_min_width(232.0);
                                    if antd_menu_item(ui, Some(Icon::Play), "运行 SQL", Some("Ctrl+Enter"), false, dark).clicked() {
                                        editor_run_deferred = true;
                                        ui.close_menu();
                                    }
                                    if antd_menu_item(ui, Some(Icon::Search), "查找 / 替换…", Some("Ctrl+F"), false, dark).clicked() {
                                        editor_open_find = true;
                                        ui.close_menu();
                                    }
                                    antd_menu_divider(ui, dark);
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
                                    antd_menu_divider(ui, dark);
                                    if antd_menu_item(ui, Some(Icon::Code), "复制全部 SQL", Some("Ctrl+C"), false, dark).clicked() {
                                        ui.ctx().copy_text(tab.sql.clone());
                                        ui.close_menu();
                                    }
                                    if antd_menu_item(ui, Some(Icon::Trash), "剪切全部 SQL", Some("Ctrl+X"), false, dark).clicked() {
                                        ui.ctx().copy_text(tab.sql.clone());
                                        tab.sql.clear();
                                        ui.close_menu();
                                    }
                                    antd_menu_divider(ui, dark);
                                    if antd_menu_item(ui, Some(Icon::Trash), "清空编辑器", None, true, dark).clicked() {
                                        tab.sql.clear();
                                        ui.close_menu();
                                    }
                                });
                            });
                        });
                }
            });

        if editor_open_find {
            self.sql_find_open = true;
        }
        if editor_run_deferred {
            self.run_active_query();
        }

        // ---- Draggable Horizontal Splitter Bar ----
        let (split_rect, split_resp) = ui.allocate_exact_size(Vec2::new(card_outer_w, splitter_h), egui::Sense::drag());
        let split_resp = split_resp.on_hover_text("上下拖动调整 SQL 编辑器与结果区高度");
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

        let mut open_cell_inspector: Option<(usize, String, String)> = None;
        let mut open_spatial_col: Option<String> = None;
        let mut copy_status: Option<(String, String)> = None;
        let mut switch_result_idx: Option<usize> = None;
        let selected_tbl_for_insert = self.selected_table.clone().unwrap_or_else(|| "target_table".into());

        // Precompute filtered row indices for quick result search (matching desktop SqlWorkbenchPage.tsx)
        let filter_q = self.result_filter.trim().to_lowercase();
        let filtered_indices: Vec<usize> = self
            .tabs
            .get(self.active_tab_idx)
            .and_then(|t| t.result.as_ref())
            .map(|qr| {
                if filter_q.is_empty() {
                    (0..qr.rows.len()).collect()
                } else {
                    qr.rows
                        .iter()
                        .enumerate()
                        .filter_map(|(i, row)| {
                            let matched = qr.columns.iter().any(|c| {
                                sql_drafts::format_cell_text(row.get(c))
                                    .to_lowercase()
                                    .contains(&filter_q)
                            });
                            if matched { Some(i) } else { None }
                        })
                        .collect()
                }
            })
            .unwrap_or_default();

        // ---- Query Results pane (desktop-aligned: flush white surface, header has ⊞ 查询结果 + quick filter + meta; spatial preview opens as right Drawer) ----
        egui::Frame::new()
            .fill(card_bg)
            .stroke(Stroke::NONE)
            .corner_radius(CornerRadius::ZERO)
            .inner_margin(Margin::ZERO)
            .show(ui, |ui| {
                ui.set_min_size(Vec2::new(editor_inner_w, results_card_h));
                ui.set_max_size(Vec2::new(editor_inner_w, results_card_h));
                ui.spacing_mut().item_spacing.y = 0.0;
                let res_top = ui.cursor().top();

                egui::Frame::new()
                    .fill(toolbar_bg)
                    .corner_radius(CornerRadius::ZERO)
                    .inner_margin(Margin::symmetric(10, 4))
                    .show(ui, |ui| {
                        ui.set_width((editor_inner_w - 20.0).max(120.0));
                        ui.allocate_ui_with_layout(
                            Vec2::new((editor_inner_w - 20.0).max(120.0), 26.0),
                            egui::Layout::left_to_right(egui::Align::Center),
                            |ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            ui.label(RichText::new("⊞ 查询结果").size(11.5).strong().color(fg));
                            let total_rows = self
                                .tabs
                                .get(self.active_tab_idx)
                                .and_then(|t| t.result.as_ref())
                                .map(|qr| qr.rows.len())
                                .unwrap_or(0);
                            if total_rows > 0 {
                                antd_search_input(ui, &mut self.result_filter, "快速筛选结果行…", None, 180.0, dark);
                                if !self.result_filter.trim().is_empty() {
                                    ui.label(
                                        RichText::new(format!("匹配 {} / {} 行", filtered_indices.len(), total_rows))
                                            .small()
                                            .color(muted),
                                    );
                                }
                            }
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                if let Some(qr) = self.tabs.get(self.active_tab_idx).and_then(|t| t.result.as_ref()) {
                                    if tool_btn(ui, Icon::Download, Some("导出 CSV"), fg, false)
                                        .on_hover_text(if qr.preview.is_some() {
                                            "导出当前预览结果（CSV，可指定分隔符）"
                                        } else {
                                            "导出查询结果（CSV，可指定分隔符）"
                                        })
                                        .clicked()
                                    {
                                        export_clicked = true;
                                    }
                                    let meta_txt = if qr.preview.as_ref().is_some_and(|p| p.omitted_rows > 0) {
                                        format!("共 {} 行（预览前 {} 行） · {} 列 · {} ms", format_thousands(qr.row_count), qr.rows.len(), qr.columns.len(), qr.duration_ms)
                                    } else {
                                        format!("{} 行 · {} 列 · {} ms", format_thousands(qr.row_count), qr.columns.len(), qr.duration_ms)
                                    };
                                    ui.label(RichText::new(meta_txt).small().color(muted));
                                }
                            });
                            },
                        );
                    });
                let (rsep, _) = ui.allocate_exact_size(Vec2::new(editor_inner_w, 1.0), egui::Sense::hover());
                ui.painter().line_segment([rsep.left_top(), rsep.right_top()], Stroke::new(1.0_f32, border_col));

                // Multi-statement result-set switcher tabs (when >= 2 statements executed)
                if let Some(tab) = self.tabs.get(self.active_tab_idx) {
                    if tab.results.len() > 1 {
                        egui::Frame::new()
                            .fill(subtle_bg)
                            .inner_margin(Margin::symmetric(8, 3))
                            .show(ui, |ui| {
                                ui.set_width((editor_inner_w - 16.0).max(120.0));
                                ScrollArea::horizontal().id_salt("sql_multi_res_tabs").show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 6.0;
                                        for (ri, sr) in tab.results.iter().enumerate() {
                                            let active = ri == tab.active_result_idx;
                                            let (lbl, col) = match &sr.result {
                                                Ok(qr) => (format!("结果 {} ({} 行)", ri + 1, format_thousands(qr.row_count)), if active { accent } else { fg }),
                                                Err(_) => (format!("结果 {} (失败)", ri + 1), BRAND_DANGER),
                                            };
                                            let pill = egui::Button::new(RichText::new(lbl).size(11.0).color(col))
                                                .fill(if active { card_bg } else { Color32::TRANSPARENT })
                                                .stroke(Stroke::new(1.0_f32, if active { accent } else { border_col }))
                                                .corner_radius(CornerRadius::same(4));
                                            let preview_sql: String = sr.sql.chars().take(120).collect();
                                            if ui.add(pill).on_hover_text(preview_sql).clicked() {
                                                switch_result_idx = Some(ri);
                                            }
                                        }
                                    });
                                });
                            });
                        let (msep, _) = ui.allocate_exact_size(Vec2::new(editor_inner_w, 1.0), egui::Sense::hover());
                        ui.painter().line_segment([msep.left_top(), msep.right_top()], Stroke::new(1.0_f32, border_col));
                    }
                }

                if let Some(qr) = self.tabs.get(self.active_tab_idx).and_then(|t| t.result.as_ref()) {
                    if let Some(ref prev) = qr.preview {
                        if prev.omitted_rows > 0 {
                            let notice_bg = if dark { Color32::from_rgb(0x2F, 0x28, 0x1A) } else { Color32::from_rgb(0xFF, 0xFA, 0xEB) };
                            let notice_fg = if dark { Color32::from_rgb(0xFB, 0xBF, 0x24) } else { Color32::from_rgb(0x92, 0x40, 0x0E) };
                            egui::Frame::new()
                                .fill(notice_bg)
                                .inner_margin(Margin::symmetric(10, 4))
                                .show(ui, |ui| {
                                    ui.set_width((editor_inner_w - 20.0).max(120.0));
                                    ui.horizontal_wrapped(|ui| {
                                        ui.spacing_mut().item_spacing.x = 6.0;
                                        let (ir, _) = ui.allocate_exact_size(Vec2::splat(13.0), egui::Sense::hover());
                                        paint_icon(ui.painter(), ir, Icon::Info, notice_fg);
                                        ui.label(
                                            RichText::new(format!(
                                                "共 {} 行，当前表格仅预览前 {} 行（已省略 {} 行）。复制和网格导出仅包含预览，完整数据请使用「执行并导出」。",
                                                format_thousands(qr.row_count),
                                                qr.rows.len(),
                                                format_thousands(prev.omitted_rows),
                                            ))
                                            .size(11.0)
                                            .color(notice_fg),
                                        );
                                    });
                                });
                            let (psep, _) = ui.allocate_exact_size(Vec2::new(editor_inner_w, 1.0), egui::Sense::hover());
                            ui.painter().line_segment([psep.left_top(), psep.right_top()], Stroke::new(1.0_f32, border_col));
                        }
                    }
                }

                let res_header_used = (ui.cursor().top() - res_top).max(30.0);
                let body_h = (results_card_h - res_header_used).max(60.0);

                if let Some(tab) = self.tabs.get(self.active_tab_idx) {
                    if let Some(ref err) = tab.error {
                        egui::Frame::new().inner_margin(Margin::symmetric(12, 10)).show(ui, |ui| {
                            ui.colored_label(BRAND_DANGER, err);
                        });
                    } else if let Some(ref qr) = tab.result {
                        if export_clicked {
                            if let Some(out) = rfd::FileDialog::new().add_filter("CSV", &["csv"]).save_file() {
                                let output_path = out.display().to_string();
                                let preview_truncated = qr.preview.as_ref().is_some_and(|p| p.omitted_rows > 0);
                                let export_sql = self.tabs.get(self.active_tab_idx).and_then(|tab| {
                                    tab.results.get(tab.active_result_idx).map(|sr| sr.sql.clone()).or_else(|| {
                                        if tab.sql.trim().is_empty() { None } else { Some(tab.sql.clone()) }
                                    })
                                });
                                let is_read_sql = export_sql.as_deref().is_some_and(|sql| {
                                    let up = sql.trim_start().to_ascii_uppercase();
                                    up.starts_with("SELECT") || up.starts_with("WITH") || up.starts_with("SHOW")
                                        || up.starts_with("EXPLAIN") || up.starts_with("DESCRIBE") || up.starts_with("PRAGMA")
                                });
                                let tx = self.tx.clone();
                                if preview_truncated && is_read_sql {
                                    if let (Some(profile), Some(sql)) = (self.effective_profile(), export_sql) {
                                        self.export_busy = true;
                                        self.rt.spawn(async move {
                                            let res = match db_core::execute_query_full(&profile, &sql).await {
                                                Ok(full) => {
                                                    let req = gis_core::export::ExportRowsRequest {
                                                        output_path,
                                                        format: "csv".into(),
                                                        columns: full.columns.clone(),
                                                        rows: full.rows.clone(),
                                                        include_bom: true,
                                                        append: false,
                                                    };
                                                    match tokio::task::spawn_blocking(move || gis_core::export::export_rows_to_file(&req)).await {
                                                        Ok(Ok(r)) => Ok(format!("已导出完整结果 {} 行 ({:.1} KiB)", r.row_count, r.bytes_written as f64 / 1024.0)),
                                                        Ok(Err(e)) => Err(e.to_string()),
                                                        Err(e) => Err(e.to_string()),
                                                    }
                                                }
                                                Err(e) => Err(format!("读取完整结果失败：{e}")),
                                            };
                                            let _ = tx.send(BgEvent::ExportDone(res));
                                        });
                                    }
                                } else {
                                    let req = gis_core::export::ExportRowsRequest {
                                        output_path,
                                        format: "csv".into(),
                                        columns: qr.columns.clone(),
                                        rows: qr.rows.clone(),
                                        include_bom: true,
                                        append: false,
                                    };
                                    self.export_busy = true;
                                    self.rt.spawn_blocking(move || {
                                        let res = gis_core::export::export_rows_to_file(&req)
                                            .map(|r| format!("已流式导出 {} 行 ({:.1} KiB)", r.row_count, r.bytes_written as f64 / 1024.0))
                                            .map_err(|e| e.to_string());
                                        let _ = tx.send(BgEvent::ExportDone(res));
                                    });
                                }
                            }
                        }
                        // Desktop Web `.query-table` / `.wb-results-table-host` visual tokens
                        let th_bg = if dark { Color32::from_rgb(0x26, 0x2D, 0x2A) } else { Color32::from_rgb(0xF3, 0xF5, 0xF2) };
                        let row_num_bg = if dark { Color32::from_rgb(0x25, 0x2C, 0x29) } else { Color32::from_rgb(0xF3, 0xF4, 0xF6) };
                        let row_odd_bg = if dark { Color32::from_rgb(0x22, 0x28, 0x26) } else { Color32::WHITE };
                        let row_even_bg = if dark { Color32::from_rgb(0x27, 0x2E, 0x2B) } else { Color32::from_rgb(0xF7, 0xF9, 0xF7) };
                        let row_hover_bg = if dark { Color32::from_rgb(0x2D, 0x39, 0x35) } else { Color32::from_rgb(0xEB, 0xF2, 0xFA) };
                        let grid_line = if dark { Color32::from_rgb(0x38, 0x42, 0x3E) } else { Color32::from_rgb(0xDC, 0xE2, 0xDC) };
                        let head_line = if dark { Color32::from_rgb(0x47, 0x55, 0x69) } else { Color32::from_rgb(0xCB, 0xD3, 0xCD) };
                        let hover_row_id = egui::Id::new("sql_result_hovered_row");
                        let prev_hovered_row: Option<usize> = ui.ctx().data(|d| d.get_temp::<Option<usize>>(hover_row_id).flatten());
                        let mut next_hovered_row: Option<usize> = None;
                        let sel_id = egui::Id::new("sql_result_selection");
                        let mut sel_state: Option<((usize, usize), (usize, usize))> =
                            ui.ctx().data(|d| d.get_temp::<Option<((usize, usize), (usize, usize))>>(sel_id).flatten());
                        if let Some((a, b)) = sel_state {
                            if filtered_indices.is_empty()
                                || a.0 >= filtered_indices.len()
                                || b.0 >= filtered_indices.len()
                                || a.1 >= qr.columns.len()
                                || b.1 >= qr.columns.len()
                            {
                                sel_state = None;
                            }
                        }
                        let extra_sel_id = egui::Id::new("sql_result_selection_extra");
                        let mut extra_sel: Vec<(usize, usize, usize, usize)> =
                            ui.ctx().data(|d| d.get_temp(extra_sel_id)).unwrap_or_default();
                        let sel_before_frame = sel_state;
                        let extra_before_frame = extra_sel.clone();
                        extra_sel.retain(|&(r0, r1, c0, c1)| {
                            !filtered_indices.is_empty()
                                && r1 < filtered_indices.len()
                                && c1 < qr.columns.len()
                                && r0 <= r1
                                && c0 <= c1
                        });
                        let sel_bg = if dark {
                            Color32::from_rgb(0x2A, 0x3B, 0x49)
                        } else {
                            Color32::from_rgb(0xE8, 0xEF, 0xF6)
                        };
                        let sel_bounds = |s: Option<((usize, usize), (usize, usize))>| -> Option<(usize, usize, usize, usize)> {
                            s.map(|((ar, ac), (fr, fc))| (ar.min(fr), ar.max(fr), ac.min(fc), ac.max(fc)))
                        };
                        let shift_down = ui.input(|i| i.modifiers.shift);
                        let ctrl_down = ui.input(|i| i.modifiers.command);
                        let primary_down = ui.input(|i| i.pointer.primary_down());
                        let combined_ranges = |primary: Option<(usize, usize, usize, usize)>,
                                               extras: &[(usize, usize, usize, usize)]|
                         -> Vec<(usize, usize, usize, usize)> {
                            let mut out = Vec::new();
                            if !extras.is_empty() {
                                if let Some(p) = primary {
                                    out.push(p);
                                }
                                out.extend_from_slice(extras);
                            } else if let Some(p) = primary {
                                out.push(p);
                            }
                            out
                        };

                        // Keyboard copy/select-all shortcuts when no text input has focus
                        let text_focused = ui.memory(|m| m.focused().is_some()) && ui.ctx().wants_keyboard_input();
                        if !text_focused && !filtered_indices.is_empty() && !qr.columns.is_empty() {
                            if ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::A)) {
                                sel_state = Some(((0, 0), (filtered_indices.len() - 1, qr.columns.len() - 1)));
                                extra_sel.clear();
                            }
                            // On Windows/Linux, egui-winit translates Ctrl+C into Event::Copy (no Key::C event).
                            let copy_event = ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Copy)));
                            if copy_event && shift_down {
                                let ranges = combined_ranges(sel_bounds(sel_state), &extra_sel);
                                if !ranges.is_empty() {
                                    let (txt, label) = if extra_sel.is_empty() {
                                        let (r0, r1, c0, c1) = ranges[0];
                                        let txt = sql_drafts::format_selection_tsv(qr, &filtered_indices, r0, r1, c0, c1, true);
                                        (txt, format!("已复制 {} 行 × {} 列（含表头）", r1 - r0 + 1, c1 - c0 + 1))
                                    } else {
                                        (sql_drafts::format_selection_tsv_multi(qr, &filtered_indices, &ranges, true), format!("已复制多选区 {} 格（含表头）", ranges.len()))
                                    };
                                    copy_status = Some((txt, label));
                                } else {
                                    copy_status = Some((sql_drafts::format_result_tsv(qr, true), format!("已复制 {} 行（含表头）", qr.rows.len())));
                                }
                            } else if copy_event {
                                let ranges = combined_ranges(sel_bounds(sel_state), &extra_sel);
                                if let Some(&(r0, r1, c0, c1)) = ranges.first() {
                                    let (txt, label) = if extra_sel.is_empty() {
                                        let txt = sql_drafts::format_selection_tsv(qr, &filtered_indices, r0, r1, c0, c1, false);
                                        let label = if r0 == r1 && c0 == c1 {
                                            "已复制单元格".into()
                                        } else {
                                            format!("已复制 {} 行 × {} 列 (TSV)", r1 - r0 + 1, c1 - c0 + 1)
                                        };
                                        (txt, label)
                                    } else {
                                        (sql_drafts::format_selection_tsv_multi(qr, &filtered_indices, &ranges, false), format!("已复制多选区 {} 格 (TSV)", ranges.len()))
                                    };
                                    copy_status = Some((txt, label));
                                }
                            }
                        }

                        let widths_id = egui::Id::new("sql_result_col_widths");
                        let col_widths_map: BTreeMap<String, f32> = ui.ctx().data(|d| d.get_temp(widths_id)).unwrap_or_default();
                        let default_col_width = |name: &str| -> f32 {
                            if qr.rows.iter().take(20).any(|row| sql_drafts::geometry_badge_label(row.get(name)).is_some()) {
                                220.0
                            } else {
                                160.0
                            }
                        };
                        let total_cols_w = 48.0
                            + qr.columns
                                .iter()
                                .map(|col| col_widths_map.get(col).copied().unwrap_or_else(|| default_col_width(col)))
                                .sum::<f32>();
                        let avail_table_w = ui.available_width();
                        let need_hscroll = total_cols_w > avail_table_w + 0.5;
                        let table_scroll_h = if need_hscroll { (body_h - 14.0).max(40.0) } else { body_h };
                        ui.scope(|ui| {
                        ui.spacing_mut().item_spacing = Vec2::ZERO;
                        // Persistent (non-floating) horizontal scrollbar so wide result grids are discoverable.
                        if need_hscroll {
                            let mut solid_scroll = egui::style::ScrollStyle::solid();
                            solid_scroll.foreground_color = true;
                            ui.spacing_mut().scroll = solid_scroll;
                        }
                        egui::ScrollArea::horizontal()
                            .id_salt("sql_result_hscroll")
                            .auto_shrink([false, false])
                            .scroll_bar_visibility(if need_hscroll {
                                egui::scroll_area::ScrollBarVisibility::AlwaysVisible
                            } else {
                                egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded
                            })
                            .show(ui, |ui| {
                        ui.spacing_mut().scroll = egui::style::ScrollStyle::default();
                        ui.set_width(total_cols_w.max(avail_table_w));
                        let mut tb = TableBuilder::new(ui)
                            .striped(false)
                            .resizable(false)
                            .drag_to_scroll(false)
                            .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                            .max_scroll_height(table_scroll_h)
                            .column(Column::exact(48.0).resizable(false).clip(true));
                        for col in &qr.columns {
                            let w = col_widths_map.get(col).copied().unwrap_or_else(|| default_col_width(col));
                            tb = tb.column(Column::exact(w).resizable(false).clip(true));
                        }
                        tb
                            .header(28.0, |mut header| {
                                header.col(|ui| {
                                    let cell_rect = ui.max_rect();
                                    ui.painter().rect_filled(cell_rect, 0.0, th_bg);
                                    ui.painter().line_segment([cell_rect.right_top(), cell_rect.right_bottom()], Stroke::new(1.0_f32, grid_line));
                                    ui.painter().line_segment([cell_rect.left_bottom(), cell_rect.right_bottom()], Stroke::new(1.0_f32, head_line));
                                    let corner_resp = ui
                                        .interact(cell_rect, ui.id().with("res_corner_all"), egui::Sense::click())
                                        .on_hover_text("单击全选所有结果单元格");
                                    if corner_resp.clicked() && !filtered_indices.is_empty() && !qr.columns.is_empty() {
                                        sel_state = Some(((0, 0), (filtered_indices.len() - 1, qr.columns.len() - 1)));
                                        extra_sel.clear();
                                    }
                                    let ng = ui.painter().layout_no_wrap("#".into(), FontId::proportional(11.0), muted);
                                    ui.painter().galley(egui::pos2(cell_rect.right() - 8.0 - ng.size().x, cell_rect.center().y - ng.size().y * 0.5), ng, muted);
                                });
                                for (c_idx, col) in qr.columns.iter().enumerate() {
                                    let default_w = default_col_width(col);
                                    let cur_w = col_widths_map.get(col).copied().unwrap_or(default_w);
                                    header.col(|ui| {
                                        let cell_rect = ui.max_rect();
                                        let col_selected = sel_bounds(sel_state).is_some_and(|(_, _, c0, c1)| c_idx >= c0 && c_idx <= c1);
                                        ui.painter().rect_filled(cell_rect, 0.0, if col_selected { sel_bg } else { th_bg });
                                        ui.painter().line_segment([cell_rect.right_top(), cell_rect.right_bottom()], Stroke::new(1.0_f32, grid_line));
                                        ui.painter().line_segment([cell_rect.left_bottom(), cell_rect.right_bottom()], Stroke::new(1.0_f32, head_line));
                                        let text_col = if col_selected { accent } else { fg };
                                        let text_rect = egui::Rect::from_min_max(
                                            egui::pos2(cell_rect.left() + 8.0, cell_rect.top()),
                                            egui::pos2((cell_rect.right() - 10.0).max(cell_rect.left() + 12.0), cell_rect.bottom()),
                                        );
                                        let galley = ui.painter().layout_no_wrap(col.clone(), FontId::proportional(11.5), text_col);
                                        ui.painter().with_clip_rect(text_rect).galley(
                                            egui::pos2(text_rect.left(), cell_rect.center().y - galley.size().y * 0.5),
                                            galley,
                                            text_col,
                                        );
                                        // Draggable right-edge resize handle (desktop `.wb-col-resize-handle`):
                                        // width keyed by column name, clamp 60..4000, double-click resets default.
                                        let handle_rect = egui::Rect::from_min_max(
                                            egui::pos2(cell_rect.right() - 7.0, cell_rect.top()),
                                            cell_rect.max,
                                        );
                                        let handle = ui.interact(handle_rect, ui.id().with(("res_handle", &qr.columns, c_idx, col)), egui::Sense::click_and_drag())
                                            .on_hover_text("拖动调整列宽，双击恢复默认");
                                        if handle.double_clicked() {
                                            ui.ctx().data_mut(|d| {
                                                let mut m: BTreeMap<String, f32> = d.get_temp(widths_id).unwrap_or_default();
                                                m.remove(col);
                                                d.insert_temp(widths_id, m);
                                            });
                                        } else if handle.dragged() {
                                            let dx = handle.drag_delta().x;
                                            if dx.abs() > 0.01 {
                                                let next_w = (cur_w + dx).clamp(60.0, 4000.0);
                                                ui.ctx().data_mut(|d| {
                                                    let mut m: BTreeMap<String, f32> = d.get_temp(widths_id).unwrap_or_default();
                                                    m.insert(col.clone(), next_w);
                                                    d.insert_temp(widths_id, m);
                                                });
                                            }
                                        }
                                        let hover_handle = handle.hovered() || handle.dragged();
                                        if hover_handle {
                                            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeColumn);
                                            ui.painter().line_segment(
                                                [egui::pos2(cell_rect.right() - 2.0, cell_rect.top() + 4.0), egui::pos2(cell_rect.right() - 2.0, cell_rect.bottom() - 4.0)],
                                                Stroke::new(2.0_f32, accent),
                                            );
                                        }
                                        let click_rect = egui::Rect::from_min_max(
                                            cell_rect.min,
                                            egui::pos2((cell_rect.right() - 7.0).max(cell_rect.left() + 1.0), cell_rect.bottom()),
                                        );
                                        let hresp = ui
                                            .interact(click_rect, ui.id().with(("res_header", &qr.columns, c_idx)), egui::Sense::click())
                                            .on_hover_text(format!("{col}（单击选整列，Ctrl/Shift 多选列，拖动右边缘调列宽）"));
                                        if hresp.clicked() && !hover_handle && !filtered_indices.is_empty() {
                                            sel_state = Some(((0, c_idx), (filtered_indices.len() - 1, c_idx)));
                                            extra_sel.clear();
                                        }
                                        hresp.context_menu(|ui| {
                                            antd_context_menu_style(ui, dark);
                                            if antd_menu_item(ui, None, "复制当前列名", None, false, dark).clicked() {
                                                copy_status = Some((col.clone(), format!("已复制列名：{col}")));
                                                ui.close_menu();
                                            }
                                            if antd_menu_item(ui, None, "复制整列（含表头）", None, false, dark).clicked() {
                                                copy_status = Some((sql_drafts::format_column_text(qr, c_idx, true), format!("已复制列 {col}（含表头）")));
                                                ui.close_menu();
                                            }
                                            if antd_menu_item(ui, None, "复制整列（仅数据）", None, false, dark).clicked() {
                                                copy_status = Some((sql_drafts::format_column_text(qr, c_idx, false), format!("已复制列 {col}")));
                                                ui.close_menu();
                                            }
                                            antd_menu_divider(ui, dark);
                                            if antd_menu_item(ui, None, "仅复制全部表头", None, false, dark).clicked() {
                                                copy_status = Some((qr.columns.join("\t"), "已复制全部表头".into()));
                                                ui.close_menu();
                                            }
                                            if antd_menu_item(ui, None, "全选结果", Some("Ctrl+A"), false, dark).clicked() {
                                                if !filtered_indices.is_empty() && !qr.columns.is_empty() {
                                                    sel_state = Some(((0, 0), (filtered_indices.len() - 1, qr.columns.len() - 1)));
                                                }
                                                ui.close_menu();
                                            }
                                        });
                                    });
                                }
                            })
                            .body(|body| {
                                body.rows(26.0, filtered_indices.len(), |mut row| {
                                    let vis_idx = row.index();
                                    let r_idx = filtered_indices[vis_idx];
                                    let item = &qr.rows[r_idx];
                                    let is_hovered = prev_hovered_row == Some(vis_idx);
                                    let base_bg = if is_hovered {
                                        row_hover_bg
                                    } else if vis_idx % 2 == 1 {
                                        row_even_bg
                                    } else {
                                        row_odd_bg
                                    };
                                    row.col(|ui| {
                                        let cell_rect = ui.max_rect();
                                        if ui.rect_contains_pointer(cell_rect) {
                                            next_hovered_row = Some(vis_idx);
                                        }
                                        let row_selected = sel_bounds(sel_state).is_some_and(|(r0, r1, _, _)| vis_idx >= r0 && vis_idx <= r1);
                                        ui.painter().rect_filled(cell_rect, 0.0, if row_selected { sel_bg } else if is_hovered { row_hover_bg } else { row_num_bg });
                                        ui.painter().line_segment([cell_rect.right_top(), cell_rect.right_bottom()], Stroke::new(1.0_f32, grid_line));
                                        ui.painter().line_segment([cell_rect.left_bottom(), cell_rect.right_bottom()], Stroke::new(1.0_f32, grid_line));
                                        let nresp = ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                            ui.add_space(8.0);
                                            ui.add(
                                                egui::Label::new(RichText::new(format!("{}", r_idx + 1)).monospace().size(11.0).color(if row_selected { accent } else if is_hovered { fg } else { muted }))
                                                    .selectable(false)
                                                    .sense(egui::Sense::click()),
                                            )
                                        }).inner.on_hover_text(format!("第 {} 行（单击选整行，复制时不包含序号列）", r_idx + 1));
                                        if nresp.clicked() && !qr.columns.is_empty() {
                                            sel_state = Some(((vis_idx, 0), (vis_idx, qr.columns.len() - 1)));
                                            extra_sel.clear();
                                        }
                                        nresp.context_menu(|ui| {
                                            antd_context_menu_style(ui, dark);
                                            if antd_menu_item(ui, None, "复制整行", None, false, dark).clicked() {
                                                copy_status = Some((sql_drafts::format_row_tsv(qr, r_idx), format!("已复制第 {} 行", r_idx + 1)));
                                                ui.close_menu();
                                            }
                                            if antd_menu_item(ui, None, "复制当前行为 INSERT 语句", None, false, dark).clicked() {
                                                let ins = sql_drafts::format_result_insert(qr, active_engine, &active_schema, &selected_tbl_for_insert, Some(r_idx));
                                                copy_status = Some((ins, format!("已复制第 {} 行为 INSERT SQL", r_idx + 1)));
                                                ui.close_menu();
                                            }
                                        });
                                    });
                                    for (c_idx, col) in qr.columns.iter().enumerate() {
                                        row.col(|ui| {
                                            let cell_rect = ui.max_rect();
                                            let ptr_in = ui.rect_contains_pointer(cell_rect);
                                            if ptr_in {
                                                next_hovered_row = Some(vis_idx);
                                            }
                                            let in_extra = extra_sel.iter().any(|&(r0, r1, c0, c1)| {
                                                vis_idx >= r0 && vis_idx <= r1 && c_idx >= c0 && c_idx <= c1
                                            });
                                            let is_selected = sel_bounds(sel_state)
                                                .is_some_and(|(r0, r1, c0, c1)| vis_idx >= r0 && vis_idx <= r1 && c_idx >= c0 && c_idx <= c1)
                                                || in_extra;
                                            ui.painter().rect_filled(cell_rect, 0.0, if is_selected { sel_bg } else { base_bg });
                                            ui.painter().line_segment([cell_rect.right_top(), cell_rect.right_bottom()], Stroke::new(1.0_f32, grid_line));
                                            ui.painter().line_segment([cell_rect.left_bottom(), cell_rect.right_bottom()], Stroke::new(1.0_f32, grid_line));
                                            if is_selected {
                                                ui.painter().rect_stroke(cell_rect, 0.0, Stroke::new(1.0_f32, accent), egui::StrokeKind::Inside);
                                            }
                                            ui.add_space(8.0);
                                            let raw_val = item.get(col);
                                            let is_null = matches!(raw_val, None | Some(serde_json::Value::Null));
                                            let text = sql_drafts::format_cell_text(raw_val);
                                            let is_geom = sql_drafts::geometry_badge_label(raw_val).is_some();
                                            let display = if text.chars().count() > 120 {
                                                format!("{}…", text.chars().take(120).collect::<String>())
                                            } else {
                                                text.clone()
                                            };
                                            let lbl = if is_null {
                                                RichText::new("null").size(11.5).color(muted)
                                            } else if is_geom {
                                                RichText::new(display).monospace().size(11.0).color(fg)
                                            } else {
                                                RichText::new(display).size(11.5).color(fg)
                                            };
                                            let cell_hit = ui.interact(cell_rect, ui.id().with(("res_cell", vis_idx, c_idx)), egui::Sense::click_and_drag());
                                            let _cresp = ui.add(egui::Label::new(lbl).selectable(false).truncate());
                                            if cell_hit.drag_started() {
                                                ui.memory_mut(|m| m.stop_text_input());
                                                extra_sel.clear();
                                                sel_state = Some(((vis_idx, c_idx), (vis_idx, c_idx)));
                                            }
                                            if cell_hit.clicked() {
                                                ui.memory_mut(|m| m.stop_text_input());
                                                if ctrl_down {
                                                    if in_extra {
                                                        extra_sel.retain(|&(r0, r1, c0, c1)| {
                                                            !(vis_idx >= r0 && vis_idx <= r1 && c_idx >= c0 && c_idx <= c1)
                                                        });
                                                    } else if sel_state != Some(((vis_idx, c_idx), (vis_idx, c_idx))) {
                                                        extra_sel.push((vis_idx, vis_idx, c_idx, c_idx));
                                                    }
                                                    if sel_state.is_none() {
                                                        sel_state = Some(((vis_idx, c_idx), (vis_idx, c_idx)));
                                                    }
                                                } else if shift_down {
                                                    if let Some((anchor, _)) = sel_state {
                                                        sel_state = Some((anchor, (vis_idx, c_idx)));
                                                    } else {
                                                        sel_state = Some(((vis_idx, c_idx), (vis_idx, c_idx)));
                                                    }
                                                    extra_sel.clear();
                                                } else {
                                                    sel_state = Some(((vis_idx, c_idx), (vis_idx, c_idx)));
                                                    extra_sel.clear();
                                                }
                                            } else if cell_hit.secondary_clicked() && !is_selected {
                                                sel_state = Some(((vis_idx, c_idx), (vis_idx, c_idx)));
                                                extra_sel.clear();
                                            } else if primary_down && ptr_in && ui.input(|i| i.pointer.is_moving()) {
                                                if cell_hit.drag_started() {
                                                    extra_sel.clear();
                                                }
                                                if let Some((anchor, _)) = sel_state {
                                                    sel_state = Some((anchor, (vis_idx, c_idx)));
                                                }
                                            }
                                            if cell_hit.double_clicked() {
                                                open_cell_inspector = Some((r_idx + 1, col.clone(), text.clone()));
                                            }
                                            cell_hit.context_menu(|ui| {
                                                antd_context_menu_style(ui, dark);
                                                let cur_bounds = sel_bounds(sel_state).unwrap_or((vis_idx, vis_idx, c_idx, c_idx));
                                                let (r0, r1, c0, c1) = cur_bounds;
                                                let rc = r1 - r0 + 1;
                                                let cc = c1 - c0 + 1;
                                                let cell_count = rc * cc;
                                                if antd_menu_item(ui, None, "查看单元格详情…", Some("双击"), false, dark).clicked() {
                                                    open_cell_inspector = Some((r_idx + 1, col.clone(), text.clone()));
                                                    ui.close_menu();
                                                }
                                                if is_geom && antd_menu_item(ui, None, "在空间预览中查看", None, false, dark).clicked() {
                                                    open_spatial_col = Some(col.clone());
                                                    ui.close_menu();
                                                }
                                                antd_menu_divider(ui, dark);
                                                if antd_menu_item(ui, None, "复制数据（Tab 分隔）", Some("Ctrl+C"), false, dark).clicked() {
                                                    let txt = sql_drafts::format_selection_tsv(qr, &filtered_indices, r0, r1, c0, c1, false);
                                                    copy_status = Some((txt, if cell_count == 1 { "已复制单元格".into() } else { format!("已复制 {rc} 行 × {cc} 列 (TSV)") }));
                                                    ui.close_menu();
                                                }
                                                if antd_menu_item(ui, None, "复制表头和数据", Some("Ctrl+Shift+C"), false, dark).clicked() {
                                                    let txt = sql_drafts::format_selection_tsv(qr, &filtered_indices, r0, r1, c0, c1, true);
                                                    copy_status = Some((txt, format!("已复制 {rc} 行 × {cc} 列（含表头）")));
                                                    ui.close_menu();
                                                }
                                                if antd_menu_item(ui, None, "仅复制表头（选中列名）", None, false, dark).clicked() {
                                                    let txt = sql_drafts::format_selection_headers(qr, c0, c1);
                                                    copy_status = Some((txt, format!("已复制 {cc} 个列名")));
                                                    ui.close_menu();
                                                }
                                                antd_menu_divider(ui, dark);
                                                if antd_menu_item(ui, None, "复制为 CSV（含表头）", None, false, dark).clicked() {
                                                    let txt = sql_drafts::format_selection_csv(qr, &filtered_indices, r0, r1, c0, c1, true);
                                                    copy_status = Some((txt, format!("已复制 {rc} 行 × {cc} 列 (CSV 含表头)")));
                                                    ui.close_menu();
                                                }
                                                if antd_menu_item(ui, None, "复制为 CSV（仅数据）", None, false, dark).clicked() {
                                                    let txt = sql_drafts::format_selection_csv(qr, &filtered_indices, r0, r1, c0, c1, false);
                                                    copy_status = Some((txt, format!("已复制 {rc} 行 × {cc} 列 (CSV)")));
                                                    ui.close_menu();
                                                }
                                                if antd_menu_item(ui, None, "复制为 JSON", None, false, dark).clicked() {
                                                    let txt = sql_drafts::format_selection_json(qr, &filtered_indices, r0, r1, c0, c1);
                                                    copy_status = Some((txt, format!("已复制 {rc} 行 × {cc} 列 (JSON)")));
                                                    ui.close_menu();
                                                }
                                                if antd_menu_item(ui, None, "复制为 INSERT 语句", None, false, dark).clicked() {
                                                    let ins = sql_drafts::format_selection_insert(qr, active_engine, &active_schema, &selected_tbl_for_insert, &filtered_indices, r0, r1, c0, c1);
                                                    copy_status = Some((ins, format!("已复制 {rc} 行为 INSERT 语句")));
                                                    ui.close_menu();
                                                }
                                                antd_menu_divider(ui, dark);
                                                if antd_menu_item(ui, None, "复制当前单元格", None, false, dark).clicked() {
                                                    copy_status = Some((text.clone(), "已复制单元格".into()));
                                                    ui.close_menu();
                                                }
                                                if antd_menu_item(ui, None, "复制整行", None, false, dark).clicked() {
                                                    copy_status = Some((sql_drafts::format_row_tsv(qr, r_idx), format!("已复制第 {} 行", r_idx + 1)));
                                                    ui.close_menu();
                                                }
                                                if antd_menu_item(ui, None, "复制整列（含表头）", None, false, dark).clicked() {
                                                    copy_status = Some((sql_drafts::format_column_text(qr, c_idx, true), format!("已复制列 {col}（含表头）")));
                                                    ui.close_menu();
                                                }
                                                if antd_menu_item(ui, None, "复制整列（仅数据）", None, false, dark).clicked() {
                                                    copy_status = Some((sql_drafts::format_column_text(qr, c_idx, false), format!("已复制列 {col}")));
                                                    ui.close_menu();
                                                }
                                                if antd_menu_item(ui, None, "复制当前列名", None, false, dark).clicked() {
                                                    copy_status = Some((col.clone(), format!("已复制列名：{col}")));
                                                    ui.close_menu();
                                                }
                                                antd_menu_divider(ui, dark);
                                                if antd_menu_item(ui, None, "全选结果", Some("Ctrl+A"), false, dark).clicked() {
                                                    if !filtered_indices.is_empty() && !qr.columns.is_empty() {
                                                        sel_state = Some(((0, 0), (filtered_indices.len() - 1, qr.columns.len() - 1)));
                                                    }
                                                    ui.close_menu();
                                                }
                                                let sel_label = if cell_count == 1 {
                                                    "1 个单元格".to_string()
                                                } else if rc == 1 {
                                                    format!("{cc} 列")
                                                } else if cc == 1 {
                                                    format!("{rc} 行")
                                                } else {
                                                    format!("{rc} 行 × {cc} 列")
                                                };
                                                ui.add_space(2.0);
                                                ui.label(RichText::new(format!("已选择：{sel_label}")).size(10.5).color(muted));
                                            });
                                        });
                                    }
                                });
                            });
                        });
                        });
                        if sel_before_frame != sel_state || extra_before_frame != extra_sel {
                            ui.ctx().request_repaint();
                        }
                        ui.ctx().data_mut(|d| {
                            d.insert_temp(hover_row_id, next_hovered_row);
                            d.insert_temp(sel_id, sel_state);
                            d.insert_temp(extra_sel_id, extra_sel.clone());
                        });
                    } else {
                        antd_empty_state(ui, "No data", body_h, dark);
                    }
                }
            });

        if let Some(idx) = switch_result_idx {
            if let Some(tab) = self.tabs.get_mut(self.active_tab_idx) {
                tab.select_result(idx);
            }
            self.result_filter.clear();
            if self.drawer == RightDrawer::SpatialPreview {
                self.rebuild_spatial_preview_layer();
            }
        }
        if let Some(col) = open_spatial_col {
            self.open_spatial_preview(Some(col));
        }
        if let Some((row_num, col_name, val)) = open_cell_inspector {
            self.cell_inspector = Some((row_num, col_name, val));
            self.modal = ActiveModal::CellInspector;
        }
        if let Some((clip, msg)) = copy_status {
            ui.ctx().copy_text(clip);
            self.status_text = msg.clone();
            self.push_toast(ToastKind::Success, msg);
        }

        // ---- Inner Workspace Status Strip ----
        let rows = self.tabs.get(self.active_tab_idx).and_then(|t| t.result.as_ref()).map(|r| r.row_count).unwrap_or(0);
        ui.allocate_ui(Vec2::new(card_outer_w, status_strip_h), |ui| {
            ui.set_width(card_outer_w);
            ui.horizontal(|ui| {
                ui.label(RichText::new(&self.status_text).size(10.5).color(muted));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(RichText::new(format!("{active_db} · {active_schema} · {} 行", format_thousands(rows))).size(10.5).color(muted));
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
        let header_w = (ui.available_width() - 4.0).max(520.0);
        let tab_specs = [
            (Icon::Download, "导入矢量数据", GisExchangeMode::Import),
            (Icon::Upload, "从数据库导出", GisExchangeMode::Export),
            (Icon::DataSync, "矢量文件转换", GisExchangeMode::Convert),
            (Icon::SchemaSync, "数据库之间迁移", GisExchangeMode::Migrate),
        ];
        let mut tab_widths = [0.0_f32; 4];
        let mut total_tabs_inner_w = 0.0_f32;
        for (i, (_, label, _)) in tab_specs.iter().enumerate() {
            let g = ui.painter().layout_no_wrap((*label).into(), FontId::proportional(11.5), fg);
            tab_widths[i] = g.size().x + 32.0;
            total_tabs_inner_w += tab_widths[i];
            if i > 0 {
                total_tabs_inner_w += 2.0;
            }
        }
        let track_w = total_tabs_inner_w + 8.0; // inner margin 3*2 + stroke 1*2
        let track_h = 36.0_f32;
        let row_h = 42.0_f32;
        let (row_rect, _) = ui.allocate_exact_size(Vec2::new(header_w, row_h), egui::Sense::hover());

        // Left block: Title + Subtitle
        let left_max_w = (row_rect.width() - track_w - 16.0).max(120.0);
        let left_rect = egui::Rect::from_min_size(row_rect.min, Vec2::new(left_max_w, row_h));
        ui.allocate_new_ui(egui::UiBuilder::new().max_rect(left_rect), |ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.label(RichText::new(mode_title).strong().size(15.0).color(fg));
                ui.add(egui::Label::new(RichText::new(mode_sub).size(11.0).color(muted)).truncate());
            });
        });

        // Right block: 4-mode segmented track strictly flush right
        let track_rect = egui::Rect::from_min_size(
            egui::pos2(row_rect.right() - track_w, row_rect.center().y - track_h * 0.5),
            Vec2::new(track_w, track_h),
        );
        ui.painter().rect_filled(track_rect, CornerRadius::same(8), track_bg);
        ui.painter().rect_stroke(track_rect, CornerRadius::same(8), Stroke::new(1.0_f32, border_col), egui::StrokeKind::Inside);
        let mut cursor_x = track_rect.left() + 4.0;
        for (i, (icon, label, m)) in tab_specs.into_iter().enumerate() {
            let item_w = tab_widths[i];
            let rect = egui::Rect::from_min_size(egui::pos2(cursor_x, track_rect.center().y - 14.0), Vec2::new(item_w, 28.0));
            let tab_tip = match label {
                "导入矢量数据" => "导入矢量数据：矢量文件 → 空间数据表",
                "从数据库导出" => "从数据库导出：空间数据表 → 矢量文件",
                "矢量文件转换" => "矢量文件转换：15+ 矢量格式互转",
                _ => "数据库之间迁移：跨数据库批量迁移空间表",
            };
            let resp = ui
                .interact(rect, ui.id().with(("gis_mode_tab", i)), egui::Sense::click())
                .on_hover_text(tab_tip);
            let active = self.gis_mode == m;
            let tc = if active { accent } else { muted };
            if active {
                ui.painter().rect_filled(rect, CornerRadius::same(6), card_bg);
                ui.painter().rect_stroke(rect, CornerRadius::same(6), Stroke::new(1.0_f32, border_strong), egui::StrokeKind::Inside);
            } else if resp.hovered() {
                ui.painter().rect_filled(
                    rect,
                    CornerRadius::same(6),
                    Color32::from_rgba_unmultiplied(255, 255, 255, if dark { 24 } else { 170 }),
                );
            }
            let ir = egui::Rect::from_min_size(egui::pos2(rect.left() + 8.0, rect.center().y - 6.5), Vec2::new(13.0, 13.0));
            paint_icon(ui.painter(), ir, icon, tc);
            let galley = ui.painter().layout_no_wrap(label.into(), FontId::proportional(11.5), tc);
            ui.painter().galley(egui::pos2(ir.right() + 5.0, rect.center().y - galley.size().y * 0.5), galley, tc);
            if resp.clicked() {
                self.gis_mode = m;
            }
            cursor_x += item_w + 2.0;
        }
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
                            let dresp = dresp.on_hover_text("点击选择矢量文件（支持 SHP / GeoJSON / KML / GPKG / TAB 等）");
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
                                    self.gis_preview_loading = true;
                                    self.gis_preview_error = None;
                                    self.gis_inspect = None;
                                    self.map_layers.clear();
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
                                        self.gis_preview_loading = true;
                                        self.gis_preview_error = None;
                                        self.gis_inspect = None;
                                        self.map_layers.clear();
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
                                ui.add_space(6.0);
                                if self.gis_preview_loading {
                                    ui.spinner();
                                    ui.label(RichText::new("正在解析矢量元数据与几何预览…").size(11.0).color(accent));
                                } else if let Some(info) = &self.gis_inspect {
                                    ui.label(RichText::new(format!("已识别：{} · {} 图层", info.driver_short_name, info.layers.len())).size(11.0).color(BRAND_EMERALD));
                                } else {
                                    ui.label(RichText::new("普通矢量文件请直接点上方区域选择文件").size(11.0).color(muted));
                                }
                            });
                        });

                    ui.add_space(12.0);

                    // Default-visible Spatial & Attribute Preview card (matching GisExchangePage.tsx)
                    egui::Frame::new()
                        .fill(card_bg)
                        .stroke(Stroke::new(1.0_f32, border_col))
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(Margin::same(16))
                        .show(ui, |ui| {
                            ui.set_width(inner_w);
                            let bm_opts = self.basemap_options();
                            ui.allocate_ui_with_layout(
                                Vec2::new(inner_w, 28.0),
                                egui::Layout::left_to_right(egui::Align::Center),
                                |ui| {
                                    let badge_txt = if self.gis_preview_loading { "…" } else if !self.map_layers.is_empty() { "✓" } else { "◎" };
                                    let (r, _) = ui.allocate_exact_size(Vec2::new(20.0, 20.0), egui::Sense::hover());
                                    ui.painter().rect_filled(r, CornerRadius::same(4), soft_bg);
                                    ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, badge_txt, FontId::proportional(11.0), accent);
                                    ui.label(RichText::new("数据与空间预览").strong().size(13.0).color(fg));
                                    if let Some(info) = &self.gis_inspect {
                                        if let Some(layer) = info.layers.first() {
                                            ui.add_space(8.0);
                                            let mut meta_parts = vec![format!("图层：{}", layer.name)];
                                            if let Some(ref gtype) = layer.geometry_type { meta_parts.push(gtype.clone()); }
                                            if let Some(fc) = layer.feature_count { meta_parts.push(format!("{fc} 要素")); }
                                            if let Some(ref crs) = layer.crs { meta_parts.push(crs.clone()); }
                                            ui.label(RichText::new(meta_parts.join(" · ")).size(11.0).color(muted));
                                        }
                                    }
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        ui.spacing_mut().item_spacing.x = 4.0;
                                        if tool_btn(ui, Icon::Maximize, None, fg, false).on_hover_text("缩放至全图").clicked() && !self.map_layers.is_empty() {
                                            self.map_state.fit_layers(&self.map_layers, Vec2::new(inner_w, 280.0));
                                        }
                                        if antd_button(ui, "−", None, BtnKind::Default, dark).on_hover_text("缩小一级").clicked() {
                                            self.map_state.scale = (self.map_state.scale * 0.5).clamp(1e-6, 1e8);
                                        }
                                        if antd_button(ui, "+", None, BtnKind::Default, dark).on_hover_text("放大一级").clicked() {
                                            self.map_state.scale = (self.map_state.scale * 2.0).clamp(1e-6, 1e8);
                                        }
                                        let bm_lbl = self.spatial_preview_basemap.clone();
                                        antd_select(ui, "gx_basemap_cb", &bm_lbl, 112.0, dark, |ui| {
                                            ui.selectable_value(&mut self.spatial_preview_basemap, "无底图".into(), "无底图");
                                            for (name, _, _) in &bm_opts {
                                                ui.selectable_value(&mut self.spatial_preview_basemap, name.clone(), name);
                                            }
                                        });
                                    });
                                },
                            );
                            ui.add_space(8.0);
                            if self.gis_preview_loading {
                                egui::Frame::new()
                                    .fill(subtle_bg)
                                    .stroke(Stroke::new(1.0_f32, border_col))
                                    .corner_radius(CornerRadius::same(6))
                                    .inner_margin(Margin::symmetric(16, 40))
                                    .show(ui, |ui| {
                                        ui.set_width((inner_w - 32.0).max(200.0));
                                        ui.vertical_centered(|ui| {
                                            ui.spinner();
                                            ui.add_space(6.0);
                                            ui.label(RichText::new("正在加载图层几何与属性预览，大文件请稍候…").size(12.0).color(muted));
                                        });
                                    });
                            } else if let Some(ref err) = self.gis_preview_error {
                                antd_alert(ui, AlertKind::Danger, err, dark);
                            } else if !self.map_layers.is_empty() {
                                let bm = self.resolve_basemap(&self.spatial_preview_basemap);
                                let bm_spec = bm.as_ref().map(|b| BasemapSpec {
                                    url_template: &b.url,
                                    subdomains: &b.subdomains,
                                    min_zoom: b.min_zoom,
                                    max_zoom: b.max_zoom,
                                    opacity: b.opacity,
                                });
                                render_map_canvas_with_basemap(
                                    ui,
                                    &mut self.map_state,
                                    &self.map_layers,
                                    280.0,
                                    bm_spec,
                                    &mut self.tile_cache,
                                    &self.rt,
                                );
                            } else {
                                antd_empty_state(
                                    ui,
                                    "选择矢量文件后，此处将自动展示地图空间预览、底图叠加与图层元数据",
                                    160.0,
                                    dark,
                                );
                            }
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
                                if ui
                                    .add(
                                        egui::Label::new(RichText::new(format!("{}  高级选项（GDAL / PROJ 参数）", if self.gis_advanced_open { "v" } else { ">" })).size(11.5).color(fg))
                                            .sense(egui::Sense::click()),
                                    )
                                    .on_hover_text(if self.gis_advanced_open { "收起高级选项" } else { "展开高级选项" })
                                    .clicked()
                                {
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
                                    ui.add_space(8.0);
                                    antd_field_label(ui, "字段映射 / 筛选（旧名=新名, -排除字段, 逗号分隔）", false, dark);
                                    ui.add(egui::TextEdit::singleline(&mut self.gis_field_map).desired_width(inner_w - 20.0).hint_text("NAME=district_name, -CODE"));
                                    ui.add_space(6.0);
                                    antd_field_label(ui, "GDAL 创建选项（每行 KEY=VALUE 或 -lco 参数）", false, dark);
                                    ui.add(egui::TextEdit::multiline(&mut self.gis_gdal_options).code_editor().desired_rows(2).desired_width(inner_w - 20.0).hint_text("PRECISION=NO"));
                                    ui.add_space(6.0);
                                    antd_field_label(ui, "额外 GDAL / PROJ 参数（每行，如 --config KEY VALUE / -where ...）", false, dark);
                                    ui.add(egui::TextEdit::multiline(&mut self.gis_extra_args).code_editor().desired_rows(2).desired_width(inner_w - 20.0).hint_text("--config OGR_SQLITE_SYNCHRONOUS OFF"));
                                }
                            });
                            ui.add_space(12.0);
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                let ready = !self.gis_input_path.trim().is_empty()
                                    && !self.gis_target_table.trim().is_empty()
                                    && !self.gis_transfer_busy;
                                if antd_button(ui, if self.gis_transfer_busy { "正在导入..." } else { "导入数据" }, Some(Icon::Play), if ready { BtnKind::Primary } else { BtnKind::Default }, dark).clicked() && ready {
                                    if let Some(profile) = self.effective_profile() {
                                        let layer = self.gis_inspect.as_ref()
                                            .and_then(|i| i.layers.first())
                                            .map(|l| (
                                                l.name.clone(),
                                                l.fields.iter().map(|f| f.name.clone()).collect::<Vec<_>>(),
                                                l.fields.iter()
                                                    .filter(|f| f.field_type.to_ascii_lowercase().contains("string"))
                                                    .map(|f| f.name.clone())
                                                    .collect::<Vec<_>>(),
                                            ))
                                            .unwrap_or_else(|| {
                                                let stem = std::path::Path::new(&self.gis_input_path)
                                                    .file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
                                                (stem, Vec::new(), Vec::new())
                                            });
                                        let spec = gis_exchange::ImportSpec {
                                            profile: profile.clone(),
                                            input_path: self.gis_input_path.trim().to_string(),
                                            layer_name: layer.0,
                                            source_fields: layer.1,
                                            source_string_fields: layer.2,
                                            target_table: self.gis_target_table.trim().to_string(),
                                            import_mode: self.gis_import_mode.clone(),
                                            geom_col: self.gis_geom_col.trim().to_string(),
                                            encoding: self.gis_encoding.trim().to_string(),
                                            src_crs: self.gis_src_crs.trim().to_string(),
                                            dst_crs: self.gis_dst_crs.trim().to_string(),
                                            field_map: self.gis_field_map.clone(),
                                            gdal_options: self.gis_gdal_options.clone(),
                                            extra_args: self.gis_extra_args.clone(),
                                            make_valid: self.gis_make_valid,
                                        };
                                        match gis_exchange::build_import_request(&spec) {
                                            Ok(req) => {
                                                let tx = self.tx.clone();
                                                let target_profile = profile.clone();
                                                let target_table = self.gis_target_table.trim().to_string();
                                                let geom_col = self.gis_geom_col.trim().to_string();
                                                let create_index = self.gis_create_index;
                                                let input_path = self.gis_input_path.trim().to_string();
                                                self.gis_transfer_busy = true;
                                                self.status_text = format!("正在导入：{input_path} -> {target_table}...");
                                                self.rt.spawn(async move {
                                                    let translate = tokio::task::spawn_blocking(move || {
                                                        gis_core::gdal_ffi::gdal_vector_translate(&req)
                                                    }).await;
                                                    let res: Result<String, String> = match translate {
                                                        Ok(Ok(())) => {
                                                            let (schema_opt, table) = gis_exchange::split_qualified_name(&target_table);
                                                            let schema = schema_opt.unwrap_or_else(|| match target_profile.engine {
                                                                DatabaseEngine::Postgres => "public".into(),
                                                                DatabaseEngine::Mysql | DatabaseEngine::Mariadb => target_profile.database.clone().unwrap_or_default(),
                                                                DatabaseEngine::Sqlite => "main".into(),
                                                                _ => String::new(),
                                                            });
                                                            let mut msg = format!("导入完成：{input_path} -> {target_table}");
                                                            let count_sql = gis_exchange::count_rows_sql(target_profile.engine, &schema, &table);
                                                            if let Ok(qr) = db_core::execute_query(&target_profile, &count_sql, 1).await {
                                                                if let Some(n) = qr.rows.first().and_then(|r| r.get("n")).and_then(|v| v.as_i64()) {
                                                                    msg.push_str(&format!("（{n} 行）"));
                                                                }
                                                            }
                                                            if create_index {
                                                                if let Some(sql) = gis_exchange::spatial_index_sql(target_profile.engine, &schema, &table, &geom_col) {
                                                                    match db_core::execute_query(&target_profile, &sql, 1).await {
                                                                        Ok(_) => msg.push_str("；已创建空间索引"),
                                                                        Err(e) => msg.push_str(&format!("；空间索引创建警告：{e}")),
                                                                    }
                                                                }
                                                            }
                                                            Ok(msg)
                                                        }
                                                        Ok(Err(e)) => Err(format!("导入失败：{e}")),
                                                        Err(e) => Err(format!("导入任务失败：{e}")),
                                                    };
                                                    let _ = tx.send(BgEvent::GisOpDone(res));
                                                });
                                            }
                                            Err(e) => self.push_toast(ToastKind::Warning, e),
                                        }
                                    }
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
                                        self.capture_active_tab_context();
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
                                    if ui.add(btn).on_hover_text(format!("选择输出格式：{lbl}（{ext}）")).clicked() {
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
                                if ui
                                    .add(
                                        egui::Label::new(RichText::new(format!("{}  高级选项（字段筛选映射 / GDAL / PROJ 参数）", if self.gis_advanced_open { "v" } else { ">" })).size(11.5).color(fg))
                                            .sense(egui::Sense::click()),
                                    )
                                    .on_hover_text(if self.gis_advanced_open { "收起高级选项" } else { "展开高级选项" })
                                    .clicked()
                                {
                                    self.gis_advanced_open = !self.gis_advanced_open;
                                }
                                if self.gis_advanced_open {
                                    ui.add_space(4.0);
                                    antd_field_label(ui, "字段筛选 / 映射（旧名=新名, -排除字段, 逗号分隔）", false, dark);
                                    ui.add(egui::TextEdit::singleline(&mut self.gis_field_map).desired_width(inner_w - 20.0).hint_text("name=district_name, -code"));
                                    ui.add_space(6.0);
                                    antd_field_label(ui, "GDAL 创建选项（每行 KEY=VALUE 或 -lco 参数）", false, dark);
                                    ui.add(egui::TextEdit::multiline(&mut self.gis_gdal_options).code_editor().desired_rows(2).desired_width(inner_w - 20.0).hint_text("PRECISION=NO"));
                                    ui.add_space(6.0);
                                    antd_field_label(ui, "额外 GDAL / PROJ 参数（每行，如 --config KEY VALUE / -where ...）", false, dark);
                                    ui.add(egui::TextEdit::multiline(&mut self.gis_extra_args).code_editor().desired_rows(2).desired_width(inner_w - 20.0).hint_text("-where \"code IS NOT NULL\""));
                                }
                            });
                            ui.add_space(12.0);
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                let can_export = !self.gis_target_table.trim().is_empty() && !self.gis_transfer_busy;
                                if antd_button(ui, if self.gis_transfer_busy { "正在导出..." } else { "选择路径并导出" }, Some(Icon::Upload), if can_export { BtnKind::Primary } else { BtnKind::Default }, dark).clicked() && can_export {
                                    if self.gis_output_path.trim().is_empty() {
                                        if let Some(p) = rfd::FileDialog::new().save_file() {
                                            self.gis_output_path = p.display().to_string();
                                        }
                                    }
                                    if let Some(profile) = self.effective_profile() {
                                        let table_spec = self.gis_target_table.trim().to_string();
                                        let (schema_opt, table) = gis_exchange::split_qualified_name(&table_spec);
                                        let default_schema = match profile.engine {
                                            DatabaseEngine::Postgres => self.current_schema(),
                                            DatabaseEngine::Mysql | DatabaseEngine::Mariadb => profile.database.clone().unwrap_or_default(),
                                            DatabaseEngine::Sqlite => "main".into(),
                                            _ => String::new(),
                                        };
                                        let schema = schema_opt.unwrap_or(default_schema);
                                        let output_path = self.gis_output_path.trim().to_string();
                                        let format_ext = self.gis_format_ext.clone();
                                        let out_layer = out_layer_name.trim().to_string();
                                        let src_crs = self.gis_src_crs.trim().to_string();
                                        let dst_crs = self.gis_dst_crs.trim().to_string();
                                        let encoding = dst_encoding.trim().to_string();
                                        let field_map = self.gis_field_map.clone();
                                        let gdal_options = self.gis_gdal_options.clone();
                                        let extra_args = self.gis_extra_args.clone();
                                        let tx = self.tx.clone();
                                        self.gis_transfer_busy = true;
                                        self.status_text = format!("正在导出：{table_spec} -> {output_path}...");
                                        self.rt.spawn(async move {
                                            let res: Result<String, String> = async {
                                                if output_path.is_empty() {
                                                    return Err("未选择输出路径".into());
                                                }
                                                let columns = db_core::list_columns(&profile, &schema, &table).await
                                                    .map_err(|e| format!("读取源表字段失败：{e}"))?;
                                                let attributes: Vec<String> = columns.iter()
                                                    .filter(|c| !gis_exchange::is_geometry_data_type(&c.data_type))
                                                    .map(|c| c.name.clone())
                                                    .collect();
                                                let geom_col = gis_exchange::detect_geometry_column(&profile, &schema, &table, &columns).await;
                                                let spec = gis_exchange::ExportSpec {
                                                    profile: profile.clone(),
                                                    schema: schema.clone(),
                                                    table: table.clone(),
                                                    attributes,
                                                    geometry_column: geom_col,
                                                    output_path: output_path.clone(),
                                                    format_ext,
                                                    out_layer,
                                                    src_crs,
                                                    dst_crs,
                                                    encoding,
                                                    field_map,
                                                    gdal_options,
                                                    extra_args,
                                                };
                                                let req = gis_exchange::build_export_request(&spec)?;
                                                let translate = tokio::task::spawn_blocking(move || {
                                                    gis_core::gdal_ffi::gdal_vector_translate(&req)
                                                }).await.map_err(|e| format!("导出任务失败：{e}"))?;
                                                translate.map_err(|e| format!("导出失败：{e}"))?;
                                                Ok(format!("导出完成：{table_spec} -> {output_path}"))
                                            }.await;
                                            let _ = tx.send(BgEvent::GisOpDone(res));
                                        });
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
                                        self.gis_preview_loading = true;
                                        self.gis_preview_error = None;
                                        self.gis_inspect = None;
                                        self.map_layers.clear();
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
                                        self.gis_preview_loading = true;
                                        self.gis_preview_error = None;
                                        self.gis_inspect = None;
                                        self.map_layers.clear();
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
                                    if ui.add(btn).on_hover_text(format!("选择输出格式：{lbl}（{ext}）")).clicked() {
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
                                    let input_path = self.gis_input_path.trim().to_string();
                                    let output_path = self.gis_output_path.trim().to_string();
                                    let driver = sql_drafts::gdal_driver_for_ext(&self.gis_format_ext);
                                    let mut args: Vec<String> = vec!["-f".into(), driver.into()];
                                    if !out_layer_name.trim().is_empty() {
                                        args.push("-nln".into());
                                        args.push(out_layer_name.trim().to_string());
                                    }
                                    if !self.gis_src_crs.trim().is_empty() {
                                        args.push("-s_srs".into());
                                        args.push(self.gis_src_crs.trim().to_string());
                                    }
                                    if !self.gis_dst_crs.trim().is_empty() {
                                        args.push("-t_srs".into());
                                        args.push(self.gis_dst_crs.trim().to_string());
                                    }
                                    if !dst_encoding.trim().is_empty() {
                                        args.push("-lco".into());
                                        args.push(format!("ENCODING={}", dst_encoding.trim()));
                                    }
                                    if self.gis_make_valid {
                                        args.push("-makevalid".into());
                                    }
                                    if !src_layer_sel.trim().is_empty() {
                                        args.push(src_layer_sel.trim().to_string());
                                    }
                                    let mut open_options = Vec::new();
                                    if !self.gis_encoding.trim().is_empty() {
                                        open_options.push(format!("ENCODING={}", self.gis_encoding.trim()));
                                    }
                                    let req = gis_core::gdal_ffi::GdalVectorTranslateRequest {
                                        input_path: input_path.clone(),
                                        output_path: output_path.clone(),
                                        args,
                                        open_options,
                                        gdal_bin: None,
                                        env: BTreeMap::new(),
                                    };
                                    let tx = self.tx.clone();
                                    self.status_text = format!("正在转换：{input_path} -> {output_path} ({driver})...");
                                    self.rt.spawn_blocking(move || {
                                        let res = gis_core::gdal_ffi::gdal_vector_translate(&req)
                                            .map(|_| format!("矢量转换完成：{output_path}"))
                                            .map_err(|e| format!("矢量转换失败：{e}"));
                                        let _ = tx.send(BgEvent::GisOpDone(res));
                                    });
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
                                        self.capture_active_tab_context();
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
                                let ready = !self.gis_target_table.trim().is_empty() && !out_layer_name.trim().is_empty() && !self.gis_migrate_busy;
                                if antd_button(ui, if self.gis_migrate_busy { "正在迁移..." } else { "开始迁移" }, Some(Icon::SchemaSync), if ready { BtnKind::Primary } else { BtnKind::Default }, dark).clicked() && ready {
                                    if let (Some(src_profile), Some(dst_profile)) = (self.effective_profile(), migrate_dst_profile.clone()) {
                                        let src_schema = self.current_schema();
                                        let src_table = self.gis_target_table.trim().to_string();
                                        let dst_engine = dst_profile.engine;
                                        let target_spec = out_layer_name.trim().to_string();
                                        let (dst_schema, dst_table) = if let Some((s, t)) = target_spec.rsplit_once('.') {
                                            (s.to_string(), t.to_string())
                                        } else if dst_engine == DatabaseEngine::Sqlite {
                                            (String::new(), target_spec.clone())
                                        } else if dst_engine == DatabaseEngine::Postgres {
                                            ("public".to_string(), target_spec.clone())
                                        } else {
                                            (dst_profile.database.clone().unwrap_or_default(), target_spec.clone())
                                        };
                                        let batch: usize = migrate_batch_size.trim().parse().unwrap_or(500).clamp(1, 5000);
                                        let tx = self.tx.clone();
                                        self.gis_migrate_busy = true;
                                        self.status_text = format!("正在迁移 {} -> {}（每批 {} 行）...", src_table, target_spec, batch);
                                        self.rt.spawn(async move {
                                            let res = db_core::migrate_table(
                                                &src_profile, &src_schema, &src_table,
                                                &dst_profile, &dst_schema, &dst_table, batch,
                                            ).await
                                                .map(|n| format!("迁移完成：{} 行 → {}", n, target_spec))
                                                .map_err(|e| e.to_string());
                                            let _ = tx.send(BgEvent::MigrateDone(res));
                                        });
                                    } else {
                                        self.push_toast(ToastKind::Warning, "请选择有效的源连接和目标连接");
                                    }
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
                ui.label(RichText::new(&self.status_text).size(10.5).color(muted));
            });
        });
    }

    fn mongo_connection(&self, db: &str) -> Option<ConnectionProfile> {
        let mut profile = self
            .connections
            .iter()
            .find(|c| c.engine == DatabaseEngine::Mongodb)
            .cloned()
            .or_else(|| self.active_profile().cloned())?;
        profile.engine = DatabaseEngine::Mongodb;
        profile.database = Some(db.to_string());
        Some(profile)
    }

    fn load_mongo_indexes(&mut self) {
        let db = self.mongo_db.clone();
        let coll = self.mongo_coll.trim().to_string();
        if coll.is_empty() {
            self.mongo_indexes_error = Some("请先选择或输入集合名称".into());
            self.mongo_indexes.clear();
            self.mongo_indexes_loading = false;
            return;
        }
        let Some(profile) = self.mongo_connection(&db) else {
            self.mongo_indexes_error = Some("未找到可用的 MongoDB 连接".into());
            self.mongo_indexes_loading = false;
            return;
        };
        self.mongo_indexes_loading = true;
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let res = db_core::mongodb::list_mongo_indexes(&profile, &db, &coll)
                .await
                .map_err(|e| e.to_string());
            let _ = tx.send(BgEvent::MongoIndexesLoaded(res));
        });
    }

    fn start_mongo_import(&mut self, geojson: bool) {
        let db = self.mongo_db.clone();
        let coll = self.mongo_coll.trim().to_string();
        if coll.is_empty() {
            self.push_toast(ToastKind::Warning, "请先选择或输入 MongoDB 集合");
            return;
        }
        let Some(profile) = self.mongo_connection(&db) else {
            self.push_toast(ToastKind::Error, "未找到可用的 MongoDB 连接");
            return;
        };
        let filter_name = if geojson { "GeoJSON" } else { "JSON" };
        let Some(path) = rfd::FileDialog::new()
            .add_filter(filter_name, &["json", "geojson"])
            .pick_file()
        else {
            return;
        };
        let geometry_field = self.mongo_geometry_field.trim().to_string();
        let geometry_field = if geometry_field.is_empty() { "geometry".to_string() } else { geometry_field };
        self.mongo_io_busy = true;
        self.status_text = if geojson {
            format!("正在导入 GeoJSON 到 {coll}...")
        } else {
            format!("正在导入 JSON 到 {coll}...")
        };
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let res = async {
                let content = std::fs::read_to_string(&path).map_err(|e| format!("读取文件失败：{e}"))?;
                if geojson {
                    let count = db_core::mongodb::import_mongo_geojson(&profile, &db, &coll, &content, &geometry_field)
                        .await
                        .map_err(|e| e.to_string())?;
                    Ok::<String, String>(format!("已导入 {count} 个 GeoJSON 要素到 {coll}"))
                } else {
                    let count = db_core::mongodb::import_mongo_json_documents(&profile, &db, &coll, &content)
                        .await
                        .map_err(|e| e.to_string())?;
                    Ok(format!("已导入 {count} 个文档到 {coll}"))
                }
            }
            .await;
            let (ok, message, reload) = match res {
                Ok(m) => (true, m, true),
                Err(e) => (
                    false,
                    format!("导入{}失败：{e}", if geojson { " GeoJSON " } else { " JSON " }),
                    false,
                ),
            };
            let _ = tx.send(BgEvent::MongoIoDone { ok, message, reload });
        });
    }

    fn start_mongo_export(&mut self, geojson: bool) {
        let db = self.mongo_db.clone();
        let coll = self.mongo_coll.trim().to_string();
        if coll.is_empty() {
            self.push_toast(ToastKind::Warning, "请先选择或输入 MongoDB 集合");
            return;
        }
        let Some(profile) = self.mongo_connection(&db) else {
            self.push_toast(ToastKind::Error, "未找到可用的 MongoDB 连接");
            return;
        };
        let default_name = format!("{coll}.{}", if geojson { "geojson" } else { "json" });
        let filter_name = if geojson { "GeoJSON" } else { "JSON" };
        let Some(path) = rfd::FileDialog::new()
            .add_filter(filter_name, &["json", "geojson"])
            .set_file_name(&default_name)
            .save_file()
        else {
            return;
        };
        let filter = self.mongo_filter.clone();
        let geometry_field = self.mongo_geometry_field.trim().to_string();
        let geometry_field = if geometry_field.is_empty() { "geometry".to_string() } else { geometry_field };
        self.mongo_io_busy = true;
        self.status_text = format!("正在导出 {coll}...");
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let res = async {
                if geojson {
                    let value = db_core::mongodb::export_mongo_geojson(&profile, &db, &coll, &geometry_field, &filter)
                        .await
                        .map_err(|e| e.to_string())?;
                    let features = value.get("features").and_then(|v| v.as_array()).map(|a| a.len()).unwrap_or(0);
                    let text = serde_json::to_string_pretty(&value).map_err(|e| e.to_string())?;
                    std::fs::write(&path, text).map_err(|e| format!("写入文件失败：{e}"))?;
                    Ok::<String, String>(format!("已导出 {features} 个 GeoJSON 要素 · {}", path.display()))
                } else {
                    let docs = db_core::mongodb::export_mongo_documents(&profile, &db, &coll, &filter)
                        .await
                        .map_err(|e| e.to_string())?;
                    let count = docs.len();
                    let text = serde_json::to_string_pretty(&docs).map_err(|e| e.to_string())?;
                    std::fs::write(&path, text).map_err(|e| format!("写入文件失败：{e}"))?;
                    Ok(format!("已导出 {count} 个文档 · {}", path.display()))
                }
            }
            .await;
            let (ok, message) = match res {
                Ok(m) => (true, m),
                Err(e) => (
                    false,
                    format!("导出{}失败：{e}", if geojson { " GeoJSON " } else { " JSON " }),
                ),
            };
            let _ = tx.send(BgEvent::MongoIoDone { ok, message, reload: false });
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
        // Mongo workspace buttons follow AntD default (white surface + subtle border) instead of egui's gray weak fill.
        let mongo_pal = AntPalette::for_theme(dark);
        {
            let hover_bg = if dark { Color32::from_rgb(0x31, 0x39, 0x36) } else { Color32::from_rgb(0xED, 0xF1, 0xED) };
            let v = ui.visuals_mut();
            v.widgets.inactive.weak_bg_fill = mongo_pal.surface;
            v.widgets.inactive.bg_fill = mongo_pal.surface;
            v.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, mongo_pal.border_control);
            v.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, mongo_pal.text);
            v.widgets.hovered.weak_bg_fill = hover_bg;
            v.widgets.hovered.bg_fill = hover_bg;
            v.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, mongo_pal.brand);
            v.widgets.active.weak_bg_fill = hover_bg;
            v.widgets.active.bg_fill = hover_bg;
            v.widgets.active.bg_stroke = Stroke::new(1.0_f32, mongo_pal.brand);
            v.widgets.open.weak_bg_fill = mongo_pal.surface;
            v.widgets.open.bg_fill = mongo_pal.surface;
            v.widgets.open.bg_stroke = Stroke::new(1.0_f32, mongo_pal.brand);
        }

        let mut run_clicked = false;
        let mut mongo_import_json = false;
        let mut mongo_import_geo = false;
        let mut mongo_export_json = false;
        let mut mongo_export_geo = false;
        let mut mongo_open_indexes = false;
        if self.mongo_reload_pending && !self.mongo_busy {
            self.mongo_reload_pending = false;
            run_clicked = true;
        }
        let mut mongo_copy_doc: Option<Value> = None;
        let mut mongo_edit_doc: Option<Value> = None;
        let mut mongo_delete_doc: Option<Value> = None;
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
                        if ui.add_enabled(!self.mongo_busy, btn).on_hover_text("执行当前 Find / Aggregate 查询").clicked() {
                            run_clicked = true;
                        }
                        ui.menu_button("导出", |ui| {
                            if ui.button("导出 JSON").clicked() {
                                mongo_export_json = true;
                                ui.close_menu();
                            }
                            if ui.button("导出 GeoJSON").clicked() {
                                mongo_export_geo = true;
                                ui.close_menu();
                            }
                        });
                        ui.menu_button("导入", |ui| {
                            if ui.button("导入 JSON").clicked() {
                                mongo_import_json = true;
                                ui.close_menu();
                            }
                            if ui.button("导入 GeoJSON").clicked() {
                                mongo_import_geo = true;
                                ui.close_menu();
                            }
                        });
                        if ui.button("Mongo AI 助手").on_hover_text("打开 / 收起 Mongo AI 助手").clicked() { self.toggle_drawer(RightDrawer::MongoAi); }
                        let has_coll = !self.mongo_coll.trim().is_empty();
                        if ui
                            .add_enabled(has_coll, egui::Button::new("索引"))
                            .on_hover_text("查看或创建 2dsphere 空间索引")
                            .clicked()
                        {
                            mongo_open_indexes = true;
                        }
                        if ui.small_button("Ping").on_hover_text("填入 ping 命令并执行").clicked() { self.mongo_filter = r#"{"ping": 1}"#.into(); run_clicked = true; }
                    });
                });
            });

        if mongo_open_indexes {
            self.toggle_drawer(RightDrawer::MongoIndexes);
            if self.drawer == RightDrawer::MongoIndexes {
                self.load_mongo_indexes();
            }
        }
        if mongo_import_json {
            self.start_mongo_import(false);
        }
        if mongo_import_geo {
            self.start_mongo_import(true);
        }
        if mongo_export_json {
            self.start_mongo_export(false);
        }
        if mongo_export_geo {
            self.start_mongo_export(true);
        }

        if run_clicked {
            if let Some(mut profile) = self.connections.iter().find(|c| c.engine == DatabaseEngine::Mongodb).cloned().or_else(|| self.active_profile().cloned()) {
                profile.engine = DatabaseEngine::Mongodb;
                profile.database = Some(self.mongo_db.clone());
                let tx = self.tx.clone();
                let db_name = self.mongo_db.clone();
                let coll = self.mongo_coll.trim().to_string();
                let agg = self.mongo_mode_agg;
                let filter = self.mongo_filter.clone();
                let projection = self.mongo_projection.clone();
                let sort = self.mongo_sort.clone();
                let pipeline = self.mongo_pipeline.clone();
                let skip = self.mongo_skip;
                let limit = self.mongo_limit;
                // Raw database commands triggered by Ping / 2dsphere / 集合 / 空间 buttons.
                let raw_cmd = !agg && filter.trim_start().starts_with('{') && {
                    serde_json::from_str::<Value>(filter.trim())
                        .ok()
                        .and_then(|v| v.as_object().cloned())
                        .is_some_and(|m| {
                            ["ping", "listCollections", "listIndexes", "buildInfo", "collStats", "dbStats", "count", "distinct", "find", "aggregate"]
                                .iter()
                                .any(|k| m.contains_key(*k))
                        })
                };
                self.mongo_busy = true;
                self.rt.spawn(async move {
                    let res = if agg {
                        db_core::mongodb::aggregate_documents(&profile, &db_name, &coll, &pipeline).await
                    } else if raw_cmd {
                        db_core::execute_query(&profile, &filter, limit)
                            .await
                    } else {
                        db_core::mongodb::find_documents(&profile, &db_name, &coll, &filter, &projection, &sort, skip, limit).await
                    }.map_err(|e| e.to_string());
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
                                                if ui.small_button("集合").on_hover_text("填入 listCollections 查询模板").clicked() { *buf = r#"{"listCollections": 1}"#.into(); }
                                                if ui.small_button("空间").on_hover_text("填入 $geoWithin 空间查询模板").clicked() {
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
                                    if vm == MongoViewMode::Map {
                                        self.mongo_map_autofit = true;
                                    }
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
                                if qr.rows.is_empty() {
                                    ui.label(RichText::new("No data").size(11.5).color(muted));
                                }
                                for (di, doc) in qr.rows.iter().enumerate() {
                                    egui::Frame::new()
                                        .fill(subtle_bg)
                                        .stroke(Stroke::new(1.0_f32, border_col))
                                        .corner_radius(CornerRadius::same(6))
                                        .inner_margin(Margin::symmetric(8, 6))
                                        .show(ui, |ui| {
                                            ui.horizontal(|ui| {
                                                ui.label(RichText::new(format!("文档 {}", di + 1)).size(11.0).strong().color(accent));
                                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                                    if ui.small_button("删除").on_hover_text("确认后删除当前文档").clicked() { mongo_delete_doc = Some(Value::Object(doc.clone())); }
                                                    if ui.small_button("编辑").on_hover_text("编辑当前文档").clicked() { mongo_edit_doc = Some(Value::Object(doc.clone())); }
                                                    if ui.small_button("复制").on_hover_text("复制文档 JSON").clicked() { mongo_copy_doc = Some(Value::Object(doc.clone())); }
                                                });
                                            });
                                            if let Ok(pretty) = serde_json::to_string_pretty(doc) {
                                                ui.monospace(RichText::new(pretty).size(10.5).color(fg));
                                            }
                                        });
                                    ui.add_space(4.0);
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
                                .column(Column::exact(122.0))
                                .header(28.0, |mut h| {
                                    for c in &qr.columns { h.col(|ui| { ui.strong(c); }); }
                                    h.col(|ui| { ui.strong("操作"); });
                                })
                                .body(|body| {
                                    body.rows(28.0, qr.rows.len(), |mut row| {
                                        let di = row.index();
                                        let item = &qr.rows[di];
                                        for c in &qr.columns {
                                            row.col(|ui| {
                                                let txt = item.get(c).map(|v| v.to_string()).unwrap_or_else(|| "null".into());
                                                ui.label(txt);
                                            });
                                        }
                                        row.col(|ui| {
                                            if ui.small_button("复制").on_hover_text("复制文档 JSON").clicked() { mongo_copy_doc = Some(Value::Object(item.clone())); }
                                            if ui.small_button("编辑").on_hover_text("编辑当前文档").clicked() { mongo_edit_doc = Some(Value::Object(item.clone())); }
                                            if ui.small_button("删除").on_hover_text("确认后删除当前文档").clicked() { mongo_delete_doc = Some(Value::Object(item.clone())); }
                                        });
                                    });
                                });
                        }
                        MongoViewMode::Map => {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("几何字段").size(11.5).color(muted));
                                if ui
                                    .add(
                                        egui::TextEdit::singleline(&mut self.mongo_geometry_field)
                                            .desired_width(140.0)
                                            .hint_text("例如 geometry 或 location.geom"),
                                    )
                                    .changed()
                                {
                                    self.mongo_map_autofit = true;
                                }
                                ui.label(RichText::new("支持 GeoJSON Point/LineString/Polygon 等几何，自动忽略缺失或无效几何").size(10.5).color(muted));
                            });
                            ui.add_space(4.0);
                            let geom_field = self.mongo_geometry_field.trim().to_string();
                            let features = db_core::mongodb::documents_to_geo_features(&qr.rows, &geom_field);
                            if features.is_empty() {
                                antd_empty_state(
                                    ui,
                                    "当前文档没有可预览的 GeoJSON 几何。请检查几何字段名称（如 geometry 或 location.geom）。",
                                    (inner_h - 36.0).max(140.0),
                                    dark,
                                );
                            } else {
                                let layer = MapLayer {
                                    name: "MongoDB".into(),
                                    geometries: features.iter().map(|(g, _)| g.clone()).collect(),
                                    properties: features.iter().map(|(_, p)| p.clone()).collect(),
                                    feature_colors: vec![accent; features.len()],
                                    heatmap: false,
                                    color: accent,
                                    visible: true,
                                };
                                let canvas_w = ui.available_width().max(300.0);
                                let canvas_h = (inner_h - 78.0).max(160.0);
                                if self.mongo_map_autofit {
                                    self.map_state.fit_layers(std::slice::from_ref(&layer), Vec2::new(canvas_w, canvas_h));
                                    self.mongo_map_autofit = false;
                                }
                                let bm_opts = self.basemap_options();
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 6.0;
                                    ui.label(RichText::new(format!("{} 个要素", features.len())).size(11.5).color(muted));
                                    let bm_lbl = self.spatial_preview_basemap.clone();
                                    antd_select(ui, "mongo_basemap_cb", &bm_lbl, 112.0, dark, |ui| {
                                        ui.selectable_value(&mut self.spatial_preview_basemap, "无底图".into(), "无底图");
                                        for (name, _, _) in &bm_opts {
                                            ui.selectable_value(&mut self.spatial_preview_basemap, name.clone(), name);
                                        }
                                    });
                                    if antd_button(ui, "+", None, BtnKind::Default, dark).on_hover_text("放大一级").clicked() {
                                        self.map_state.scale = (self.map_state.scale * 2.0).clamp(1e-6, 1e8);
                                    }
                                    if antd_button(ui, "−", None, BtnKind::Default, dark).on_hover_text("缩小一级").clicked() {
                                        self.map_state.scale = (self.map_state.scale * 0.5).clamp(1e-6, 1e8);
                                    }
                                    if tool_btn(ui, Icon::Maximize, None, fg, false).on_hover_text("缩放至全图").clicked() {
                                        self.map_state.fit_layers(
                                            std::slice::from_ref(&layer),
                                            Vec2::new(canvas_w, canvas_h),
                                        );
                                    }
                                });
                                ui.add_space(4.0);
                                let bm = self.resolve_basemap(&self.spatial_preview_basemap);
                                let bm_spec = bm.as_ref().map(|b| BasemapSpec {
                                    url_template: &b.url,
                                    subdomains: &b.subdomains,
                                    min_zoom: b.min_zoom,
                                    max_zoom: b.max_zoom,
                                    opacity: b.opacity,
                                });
                                render_map_canvas_with_basemap(
                                    ui,
                                    &mut self.map_state,
                                    std::slice::from_ref(&layer),
                                    canvas_h,
                                    bm_spec,
                                    &mut self.tile_cache,
                                    &self.rt,
                                );
                            }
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

        // Deferred document row actions (keeps result borrow released).
        if let Some(doc) = mongo_copy_doc {
            if let Ok(pretty) = serde_json::to_string_pretty(&doc) {
                ui.ctx().copy_text(pretty);
                self.push_toast(ToastKind::Success, "已复制文档 JSON");
            }
        }
        if let Some(doc) = mongo_edit_doc {
            let id_val = doc.get("_id").cloned().unwrap_or(Value::Null);
            if id_val.is_null() {
                self.push_toast(ToastKind::Warning, "当前文档缺少 _id，无法定位编辑");
            } else {
                self.mongo_edit_filter = serde_json::to_string(&serde_json::json!({ "_id": id_val })).ok();
                self.mongo_edit_text = serde_json::to_string_pretty(&doc).unwrap_or_else(|_| doc.to_string());
            }
        }
        if let Some(doc) = mongo_delete_doc {
            let id_val = doc.get("_id").cloned().unwrap_or(Value::Null);
            if id_val.is_null() {
                self.push_toast(ToastKind::Warning, "当前文档缺少 _id，无法删除");
            } else {
                self.mongo_delete_filter = serde_json::to_string(&serde_json::json!({ "_id": id_val })).ok();
                self.mongo_delete_preview = serde_json::to_string_pretty(&doc).unwrap_or_else(|_| doc.to_string());
            }
        }

        // Edit document modal
        if let Some(filter_json) = self.mongo_edit_filter.clone() {
            let mut save_clicked = false;
            let mut cancel_clicked = false;
            let closed = antd_modal_show(
                ui.ctx(),
                "mongo_edit_doc_modal",
                620.0,
                Some(Icon::Braces),
                "编辑文档",
                Some("文档以 JSON 展示，_id 用于定位文档，保存时不要修改。保存前请确认字段值。"),
                dark,
                |ui| {
                    ui.label(RichText::new("文档 JSON").size(11.5).strong());
                    ScrollArea::vertical().id_salt("mongo_edit_scroll").max_height(360.0).show(ui, |ui| {
                        ui.add(
                            egui::TextEdit::multiline(&mut self.mongo_edit_text)
                                .code_editor()
                                .desired_rows(16)
                                .desired_width(f32::INFINITY),
                        );
                    });
                },
                Some(|ui: &mut egui::Ui| {
                    if antd_button(ui, "保存文档", Some(Icon::Save), BtnKind::Primary, dark).clicked() {
                        save_clicked = true;
                    }
                    ui.add_space(8.0);
                    if antd_button(ui, "取消", None, BtnKind::Default, dark).clicked() {
                        cancel_clicked = true;
                    }
                }),
            );
            if save_clicked {
                if let Some(profile) = self.connections.iter().find(|c| c.engine == DatabaseEngine::Mongodb).cloned().or_else(|| self.active_profile().cloned()) {
                    let db = self.mongo_db.clone();
                    let coll = self.mongo_coll.clone();
                    let text = self.mongo_edit_text.clone();
                    let tx = self.tx.clone();
                    self.mongo_edit_filter = None;
                    self.status_text = "正在保存 MongoDB 文档...".into();
                    self.rt.spawn(async move {
                        let res = db_core::mongodb::replace_document(&profile, &db, &coll, &filter_json, &text).await;
                        let (ok, message) = match res {
                            Ok(n) if n > 0 => (true, format!("已更新 {n} 个文档")),
                            Ok(_) => (false, "未匹配到要更新的文档（_id 可能已被修改）".to_string()),
                            Err(e) => (false, format!("保存文档失败：{e}")),
                        };
                        let _ = tx.send(BgEvent::MongoDocActionDone { ok, message });
                    });
                }
            } else if cancel_clicked || closed {
                self.mongo_edit_filter = None;
            }
        }

        // Delete document confirm modal
        if let Some(filter_json) = self.mongo_delete_filter.clone() {
            let mut confirm_clicked = false;
            let mut cancel_clicked = false;
            let preview = self.mongo_delete_preview.clone();
            let closed = antd_modal_show(
                ui.ctx(),
                "mongo_delete_doc_modal",
                520.0,
                Some(Icon::Trash),
                "删除文档？",
                Some("此操作不可撤销，请确认要删除的文档。"),
                dark,
                |ui| {
                    antd_alert(ui, AlertKind::Danger, "此操作将永久删除集合中的该文档。", dark);
                    ui.add_space(6.0);
                    ScrollArea::vertical().id_salt("mongo_delete_preview_scroll").max_height(240.0).show(ui, |ui| {
                        ui.monospace(RichText::new(preview).size(10.5).color(muted));
                    });
                },
                Some(|ui: &mut egui::Ui| {
                    if antd_button(ui, "删除", Some(Icon::Trash), BtnKind::Primary, dark).clicked() {
                        confirm_clicked = true;
                    }
                    ui.add_space(8.0);
                    if antd_button(ui, "取消", None, BtnKind::Default, dark).clicked() {
                        cancel_clicked = true;
                    }
                }),
            );
            if confirm_clicked {
                if let Some(profile) = self.connections.iter().find(|c| c.engine == DatabaseEngine::Mongodb).cloned().or_else(|| self.active_profile().cloned()) {
                    let db = self.mongo_db.clone();
                    let coll = self.mongo_coll.clone();
                    let tx = self.tx.clone();
                    self.mongo_delete_filter = None;
                    self.status_text = "正在删除 MongoDB 文档...".into();
                    self.rt.spawn(async move {
                        let res = db_core::mongodb::delete_document(&profile, &db, &coll, &filter_json).await;
                        let (ok, message) = match res {
                            Ok(n) if n > 0 => (true, format!("已删除 {n} 个文档")),
                            Ok(_) => (false, "未匹配到要删除的文档".to_string()),
                            Err(e) => (false, format!("删除文档失败：{e}")),
                        };
                        let _ = tx.send(BgEvent::MongoDocActionDone { ok, message });
                    });
                }
            } else if cancel_clicked || closed {
                self.mongo_delete_filter = None;
            }
        }
    }

    fn render_gis_agent_launcher(&mut self, ctx: &egui::Context) {
        let dark = self.dark_mode;
        let screen = ctx.screen_rect();
        let accent = if dark { BRAND_SKY_DARK } else { BRAND_SKY };
        let (w, h) = (118.0_f32, 36.0_f32);
        let default_pos = egui::pos2((screen.right() - w - 20.0).max(8.0), (screen.bottom() - h - 38.0).max(60.0));
        let mut pos = self.agent_launcher_pos
            .map(|(x, y)| egui::pos2(x, y))
            .unwrap_or(default_pos);
        pos.x = pos.x.clamp(screen.left() + 4.0, (screen.right() - w - 4.0).max(screen.left() + 4.0));
        pos.y = pos.y.clamp(screen.top() + 44.0, (screen.bottom() - h - 4.0).max(screen.top() + 44.0));
        let mut open_now = false;
        let mut save_pos = false;
        egui::Area::new(egui::Id::new("gis_agent_launcher_area"))
            .order(egui::Order::Foreground)
            .fixed_pos(pos)
            .interactable(true)
            .show(ctx, |ui| {
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, h), egui::Sense::click_and_drag());
                let resp = resp.on_hover_text("打开 GIS AI 助手（可拖动，点击打开）");
                let hovered = resp.hovered();
                let fill = if resp.dragged() {
                    accent.gamma_multiply(0.95)
                } else if hovered {
                    if dark { Color32::from_rgb(0xA5, 0xCA, 0xEB) } else { Color32::from_rgb(0x26, 0x4D, 0x72) }
                } else { accent };
                ui.painter().rect_filled(rect, CornerRadius::same(10), fill);
                let ir = egui::Rect::from_min_size(egui::pos2(rect.left() + 14.0, rect.center().y - 7.0), egui::vec2(14.0, 14.0));
                paint_icon(ui.painter(), ir, Icon::Sparkles, Color32::WHITE);
                ui.painter().text(
                    egui::pos2(ir.right() + 7.0, rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    "GIS AI 助手",
                    FontId::proportional(12.0),
                    Color32::WHITE,
                );
                if resp.dragged() {
                    let d = resp.drag_delta();
                    pos += d;
                    pos.x = pos.x.clamp(screen.left() + 4.0, (screen.right() - w - 4.0).max(screen.left() + 4.0));
                    pos.y = pos.y.clamp(screen.top() + 44.0, (screen.bottom() - h - 4.0).max(screen.top() + 44.0));
                    self.agent_launcher_pos = Some((pos.x, pos.y));
                    ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
                    ctx.request_repaint();
                } else if resp.hovered() {
                    ctx.set_cursor_icon(egui::CursorIcon::Grab);
                }
                if resp.drag_stopped() {
                    save_pos = true;
                }
                if resp.clicked() {
                    open_now = true;
                }
            });
        if save_pos {
            save_agent_window_state(&self.store, self.agent_panel_pos, self.agent_launcher_pos, self.agent_maximized);
        }
        if open_now {
            self.agent_maximized = false;
            self.drawer = RightDrawer::GisAgent;
            save_agent_window_state(&self.store, self.agent_panel_pos, self.agent_launcher_pos, self.agent_maximized);
        }
    }

    fn render_gis_agent_window(&mut self, ctx: &egui::Context) {
        let dark = self.dark_mode;
        let pal = AntPalette::for_theme(dark);
        let accent = if dark { BRAND_SKY_DARK } else { BRAND_SKY };
        let screen = ctx.screen_rect();
        let maximized = self.agent_maximized;
        let (panel_w, panel_h, cur_pos) = if maximized {
            let left = screen.left() + 316.0_f32.min((screen.width() * 0.28).max(220.0));
            let top = screen.top() + 96.0;
            let right = screen.right() - 12.0;
            let bottom = screen.bottom() - 44.0;
            (
                (right - left).max(420.0),
                (bottom - top).max(360.0),
                egui::pos2(left, top),
            )
        } else {
            let (w, h) = (520.0_f32, 640.0_f32);
            let default_pos = egui::pos2(
                (screen.right() - w - 20.0).max(8.0),
                (screen.bottom() - h - 34.0).max(42.0),
            );
            let mut pos = self.agent_panel_pos.map(|(x, y)| egui::pos2(x, y)).unwrap_or(default_pos);
            pos.x = pos.x.clamp(screen.left() + 4.0, (screen.right() - w - 4.0).max(screen.left() + 4.0));
            pos.y = pos.y.clamp(screen.top() + 44.0, (screen.bottom() - h - 4.0).max(screen.top() + 44.0));
            (w, h, pos)
        };
        let win_id = egui::Id::new("gis_agent_floating_popup");
        let mut close_clicked = false;
        let mut toggle_max = false;
        let mut save_pos = false;
        let header_h = 58.0_f32;
        let body_pad_v = 24.0_f32;
        let body_h = (panel_h - header_h - body_pad_v).max(220.0);

        egui::Area::new(win_id)
            .order(egui::Order::Foreground)
            .fixed_pos(cur_pos)
            .interactable(true)
            .show(ctx, |ui| {
                ui.set_min_size(egui::vec2(panel_w, panel_h));
                ui.set_max_size(egui::vec2(panel_w, panel_h));
                ui.spacing_mut().item_spacing.y = 0.0;
                egui::Frame::new()
                    .fill(pal.surface)
                    .stroke(Stroke::new(1.0_f32, pal.border))
                    .corner_radius(CornerRadius::same(10))
                    .shadow(egui::Shadow {
                        offset: [0, 8],
                        blur: 24,
                        spread: 0,
                        color: Color32::from_black_alpha(if dark { 120 } else { 36 }),
                    })
                    .inner_margin(Margin::ZERO)
                    .show(ui, |ui| {
                        ui.set_min_size(egui::vec2(panel_w, panel_h));
                        ui.set_max_size(egui::vec2(panel_w, panel_h));
                        // Header (draggable when not maximized; includes maximize/restore + close actions).
                        let header_resp = egui::Frame::new()
                            .fill(pal.surface)
                            .inner_margin(Margin::symmetric(16, 10))
                            .show(ui, |ui| {
                                ui.set_width((panel_w - 32.0).max(200.0));
                                ui.set_height(header_h - 20.0);
                                ui.horizontal(|ui| {
                                    let (badge, _) = ui.allocate_exact_size(egui::vec2(28.0, 28.0), egui::Sense::hover());
                                    ui.painter().rect_filled(badge, CornerRadius::same(6), pal.brand_soft);
                                    paint_icon(ui.painter(), badge.shrink(6.0), Icon::Sparkles, accent);
                                    ui.add_space(2.0);
                                    ui.vertical(|ui| {
                                        ui.spacing_mut().item_spacing.y = 1.0;
                                        ui.label(RichText::new("GIS AI 助手").strong().size(14.0).color(pal.text));
                                        ui.label(RichText::new("54 个可控空间工具 · 审批门控执行").size(10.5).color(pal.text_muted));
                                    });
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        ui.spacing_mut().item_spacing.x = 4.0;
                                        if tool_btn(ui, Icon::X, None, pal.text_muted, false).on_hover_text("收起 GIS AI 助手").clicked() {
                                            close_clicked = true;
                                        }
                                        if tool_btn(ui, if maximized { Icon::Shrink } else { Icon::Expand }, None, pal.text_muted, false)
                                            .on_hover_text(if maximized { "还原 GIS AI 助手" } else { "最大化 GIS AI 助手" })
                                            .clicked()
                                        {
                                            toggle_max = true;
                                        }
                                    });
                                });
                            })
                            .response;
                        let header_rect = header_resp.rect;
                        if !maximized {
                            let drag_rect = egui::Rect::from_min_max(
                                header_rect.min,
                                egui::pos2((header_rect.right() - 110.0).max(header_rect.left() + 40.0), header_rect.bottom()),
                            );
                            let drag_resp = ui.interact(drag_rect, win_id.with("header_drag"), egui::Sense::click_and_drag());
                            if drag_resp.dragged() {
                                let d = drag_resp.drag_delta();
                                let mut np = cur_pos + d;
                                np.x = np.x.clamp(screen.left() + 4.0, (screen.right() - panel_w - 4.0).max(screen.left() + 4.0));
                                np.y = np.y.clamp(screen.top() + 44.0, (screen.bottom() - panel_h - 4.0).max(screen.top() + 44.0));
                                self.agent_panel_pos = Some((np.x, np.y));
                                ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
                                ctx.request_repaint();
                            } else if drag_resp.hovered() {
                                ctx.set_cursor_icon(egui::CursorIcon::Grab);
                            }
                            if drag_resp.drag_stopped() {
                                save_pos = true;
                            }
                            if drag_resp.double_clicked() {
                                toggle_max = true;
                            }
                        }
                        let (line_rect, _) = ui.allocate_exact_size(egui::vec2(panel_w, 1.0), egui::Sense::hover());
                        ui.painter().line_segment([line_rect.left_top(), line_rect.right_top()], Stroke::new(1.0_f32, pal.border));
                        egui::Frame::new()
                            .fill(pal.surface)
                            .inner_margin(Margin::symmetric(16, 12))
                            .show(ui, |ui| {
                                ui.set_width((panel_w - 32.0).max(160.0));
                                ui.allocate_ui_with_layout(
                                    egui::vec2((panel_w - 32.0).max(160.0), body_h),
                                    egui::Layout::top_down(egui::Align::Min),
                                    |ui| {
                                        ui.set_min_size(egui::vec2((panel_w - 32.0).max(160.0), body_h));
                                        ui.set_max_size(egui::vec2((panel_w - 32.0).max(160.0), body_h));
                                        self.render_gis_agent_body(ui);
                                    },
                                );
                            });
                    });
            });
        if close_clicked {
            self.drawer = RightDrawer::None;
        }
        if toggle_max {
            self.agent_maximized = !self.agent_maximized;
            save_agent_window_state(&self.store, self.agent_panel_pos, self.agent_launcher_pos, self.agent_maximized);
            ctx.request_repaint();
        }
        if save_pos {
            save_agent_window_state(&self.store, self.agent_panel_pos, self.agent_launcher_pos, self.agent_maximized);
        }
    }

    fn render_ai_assistant_body(
        &mut self,
        ui: &mut egui::Ui,
        cw: f32,
        dark: bool,
        open_ai_settings: &mut bool,
    ) {
        ui.spacing_mut().item_spacing.y = 0.0;
        let pal = AntPalette::for_theme(dark);
        let hairline = if dark { pal.border } else { Color32::from_rgb(0xE4, 0xEB, 0xE8) };
        let soft_bg = if dark { pal.subtle } else { Color32::from_rgb(0xFA, 0xFC, 0xFB) };
        let strip_bg = if dark { Color32::from_rgb(0x24, 0x2C, 0x2A) } else { Color32::from_rgb(0xF8, 0xFB, 0xF9) };
        let strip_border = if dark { pal.border } else { Color32::from_rgb(0xE2, 0xEB, 0xE7) };
        let body_text = if dark { pal.text } else { Color32::from_rgb(0x46, 0x5B, 0x58) };
        let soft_text = if dark { pal.text_muted } else { Color32::from_rgb(0x8B, 0x99, 0x95) };
        let green_text = if dark { Color32::from_rgb(0x7F, 0xC4, 0xAE) } else { Color32::from_rgb(0x32, 0x6E, 0x63) };
        let green = if dark { Color32::from_rgb(0x6F, 0xB8, 0xA3) } else { Color32::from_rgb(0x39, 0x7E, 0x70) };
        let green_soft = if dark { Color32::from_rgba_unmultiplied(0x69, 0xB3, 0xA1, 40) } else { Color32::from_rgb(0xED, 0xF6, 0xF2) };
        let green_border = if dark { Color32::from_rgb(0x3F, 0x62, 0x58) } else { Color32::from_rgb(0xA9, 0xCF, 0xC2) };
        let sql_preview_bg = Color32::from_rgb(0x14, 0x26, 0x22);
        let sql_preview_fg = Color32::from_rgb(0xD5, 0xE9, 0xE0);
        let input_border = if dark { pal.border_control } else { Color32::from_rgb(0xCB, 0xD3, 0xCD) };
        let link_blue = if dark { Color32::from_rgb(0x69, 0xB1, 0xFF) } else { Color32::from_rgb(0x16, 0x77, 0xFF) };
        let tag_bg_model = if dark { green_soft } else { Color32::from_rgb(0xE9, 0xF3, 0xEF) };
        let tag_fg_model = if dark { Color32::from_rgb(0x7F, 0xC4, 0xAE) } else { Color32::from_rgb(0x5B, 0x80, 0x77) };

        let active_profile = self.active_profile().cloned();
        let effective_profile = self.effective_profile();
        let active_conn_id = self.active_conn_id.clone();
        let active_db = effective_profile
            .as_ref()
            .and_then(|p| p.database.clone())
            .unwrap_or_else(|| "main".into());
        let active_schema = self.current_schema();
        let engine = effective_profile.as_ref().map(|p| p.engine);
        let is_mongo = engine == Some(DatabaseEngine::Mongodb);

        // Reset panel scope state when the active connection / schema changes
        let scope_key = format!("{}|{}", active_conn_id.clone().unwrap_or_default(), active_schema);
        if self.ai_schema_scope_key != scope_key {
            self.ai_schema_scope_key = scope_key;
            self.ai_selected_schemas = if active_schema.trim().is_empty() {
                Vec::new()
            } else {
                vec![active_schema.clone()]
            };
            self.ai_selected_tables.clear();
            self.ai_result = None;
            self.ai_index_status = None;
            self.ai_refresh_schema = false;
            self.ai_busy = false;
            self.ai_request_seq = self.ai_request_seq.wrapping_add(1);
            self.ai_schema_tables.clear();
            self.ai_schema_tables_loading.clear();
            self.ai_schema_tables_errors.clear();
            self.ai_diff_open = false;
            self.ai_diff_sql = None;
        }

        let available_schemas: Vec<String> = {
            let mut v = Vec::new();
            if !active_schema.trim().is_empty() {
                v.push(active_schema.clone());
            }
            for sc in &self.schemas {
                if !v.contains(sc) {
                    v.push(sc.clone());
                }
            }
            if v.is_empty() {
                v.push("public".into());
            }
            v
        };

        // Enabled chat models (desktop model strip) — model drafts hold the active config.
        let mut models: Vec<(String, String, String, String)> = Vec::new();
        for m in &self.ai_modal.chat_models {
            if m.enabled {
                models.push((m.id.clone(), m.name.clone(), m.model.clone(), "openai-compatible".to_string()));
            }
        }
        if self.ai_selected_model.is_empty() || !models.iter().any(|m| m.0 == self.ai_selected_model) {
            let default_id = self.ai_modal.default_chat_id.clone();
            self.ai_selected_model = if models.iter().any(|m| m.0 == default_id) {
                default_id
            } else {
                models.first().map(|m| m.0.clone()).unwrap_or_default()
            };
        }
        let selected_model = models.iter().find(|m| m.0 == self.ai_selected_model).cloned();
        let model_display = selected_model
            .as_ref()
            .map(|m| format!("{}  {}", m.1, m.2))
            .unwrap_or_else(|| "选择已启用的模型".into());

        // Fetch table lists for selected schemas when schema consent is enabled (desktop effect parity)
        if self.ai_include_schema && !is_mongo && !self.ai_selected_schemas.is_empty() {
            if let Some(profile) = effective_profile.clone() {
                for sc in self.ai_selected_schemas.clone() {
                    if self.ai_schema_tables.contains_key(&sc)
                        || self.ai_schema_tables_loading.contains(&sc)
                        || self.ai_schema_tables_errors.contains_key(&sc)
                    {
                        continue;
                    }
                    self.ai_schema_tables_loading.insert(sc.clone());
                    let profile_c = profile.clone();
                    let tx = self.tx.clone();
                    let schema_c = sc.clone();
                    self.rt.spawn(async move {
                        let res = db_core::list_tables(&profile_c, &schema_c, 2000)
                            .await
                            .map(|ts| {
                                ts.into_iter()
                                    .map(|t| (t.schema, t.name, t.table_type == "view"))
                                    .collect::<Vec<_>>()
                            })
                            .map_err(|e| e.to_string());
                        let _ = tx.send(BgEvent::AiSchemaTablesLoaded { schema: schema_c, result: res });
                    });
                }
            }
        }

        let ai_enabled = self.ai_modal.ai_enabled;
        let emb_enabled = self.ai_settings.emb_enabled;
        let rerank_enabled = self.ai_settings.rerank_enabled;
        let emb_dims = self.ai_settings.emb_dimensions.max(64);

        let task_defs: [(&str, &str, &str); 7] = [
            ("generate", "生成 SQL", "01"),
            ("ask", "自由问答", "02"),
            ("repair", "修复失败 SQL", "03"),
            ("explain", "解释 SQL", "04"),
            ("explain-plan", "解释执行计划", "07"),
            ("optimize", "优化建议", "05"),
            ("gis", "空间 SQL", "06"),
        ];
        let cur_task = if task_defs.iter().any(|t| t.0 == self.ai_task) {
            self.ai_task.clone()
        } else {
            "generate".into()
        };
        let task_label = task_defs
            .iter()
            .find(|t| t.0 == cur_task)
            .map(|t| t.1)
            .unwrap_or("生成 SQL");
        let needs_sql = matches!(cur_task.as_str(), "repair" | "explain" | "explain-plan" | "optimize");
        let requires_schema = matches!(cur_task.as_str(), "generate" | "repair" | "gis");
        let needs_prompt = matches!(cur_task.as_str(), "generate" | "gis" | "ask");

        let tab_snapshot = self.tabs.get(self.active_tab_idx).cloned();
        let effective_sql = tab_snapshot.as_ref().map(|t| t.sql.trim().to_string()).unwrap_or_default();
        let last_error = tab_snapshot.as_ref().and_then(|t| t.error.clone());
        let has_failure = last_error.as_deref().is_some_and(|e| !e.trim().is_empty());

        let blocking_hint: Option<String> = if active_profile.is_none() {
            Some("请先在上方选择一个数据库连接。".into())
        } else if is_mongo {
            Some("MongoDB 请使用文档查询页的 AI 助手。".into())
        } else if !ai_enabled {
            Some("AI 助手尚未启用，请先打开「模型设置」。".into())
        } else if selected_model.is_none() {
            Some("请先在「模型设置」中启用一个 Chat 模型。".into())
        } else if cur_task == "repair" && !has_failure {
            Some("需要先在当前连接执行失败的 SQL。".into())
        } else if needs_sql && effective_sql.is_empty() {
            Some("请先在 SQL 编辑器中输入或选中 SQL。".into())
        } else if cur_task == "explain-plan" && self.ai_execution_plan.trim().is_empty() {
            Some("请先粘贴 EXPLAIN 执行计划。".into())
        } else if requires_schema && !self.ai_include_schema {
            Some("请勾选「发送表结构给模型」，或切换到「自由问答」。".into())
        } else if self.ai_include_schema && self.ai_selected_schemas.is_empty() {
            Some("请至少选择一个 Schema。".into())
        } else if cur_task == "gis" && engine != Some(DatabaseEngine::Postgres) {
            Some("PostGIS 空间 SQL 仅支持 PostgreSQL 连接。".into())
        } else if cur_task == "gis" && self.ai_selected_schemas.len() != 1 {
            Some("PostGIS 空间 SQL 需要仅选择 1 个 Schema。".into())
        } else if cur_task == "gis" && self.ai_selected_tables.is_empty() {
            Some("请在下方「指定相关表」中选择至少一张空间表。".into())
        } else if needs_prompt && self.ai_input.trim().is_empty() {
            Some(if cur_task == "ask" {
                "请输入你想咨询的问题或要生成的 SQL / 函数。".into()
            } else {
                "请输入要完成的 SQL 需求。".into()
            })
        } else {
            None
        };
        let hard_disabled = self.ai_busy
            || active_profile.is_none()
            || is_mongo
            || !ai_enabled
            || selected_model.is_none();

        let mut switch_conn: Option<String> = None;
        let mut switch_db: Option<String> = None;
        let mut do_run = false;
        let mut cancel_run = false;
        let mut clear_records = false;
        let mut rerun_task: Option<String> = None;
        let mut copy_sql: Option<String> = None;
        let mut insert_sql: Option<String> = None;
        let mut open_diff: Option<(String, String)> = None;
        let mut build_index = false;
        let mut clear_index = false;
        let mut open_settings_clicked = false;
        let mut schema_limit_warn = false;

        let gap = 13.0_f32;

        // ---- Connection strip ----
        let non_mongo_conns: Vec<(String, String)> = self
            .connections
            .iter()
            .filter(|c| c.engine != DatabaseEngine::Mongodb)
            .map(|c| (c.id.clone(), format!("{} · {}", c.name, engine_slug(c.engine))))
            .collect();
        if !non_mongo_conns.is_empty() {
            egui::Frame::new()
                .fill(pal.surface)
                .stroke(Stroke::new(1.0_f32, if dark { pal.border } else { Color32::from_rgb(0xE2, 0xEB, 0xE7) }))
                .corner_radius(CornerRadius::same(7))
                .inner_margin(Margin::symmetric(10, 7))
                .show(ui, |ui| {
                    ui.set_width((cw - 20.0).max(120.0));
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        ui.label(RichText::new("连接").size(11.0).color(if dark { pal.text_muted } else { Color32::from_rgb(0x70, 0x85, 0x7C) }));
                        let conn_text = active_profile
                            .as_ref()
                            .map(|p| format!("{} · {}", p.name, engine_slug(p.engine)))
                            .unwrap_or_else(|| "请选择数据库连接".to_string());
                        let sel_w = (cw - 20.0 - 36.0 - 8.0).max(120.0);
                        ai_compact_combo(
                            ui,
                            "ai_conn_cb",
                            RichText::new(&conn_text).size(10.5).color(pal.text),
                            sel_w,
                            dark,
                            false,
                            |ui| {
                            for (id, lbl) in &non_mongo_conns {
                                let selected = active_conn_id.as_deref() == Some(id.as_str());
                                if ui.selectable_label(selected, lbl).clicked() {
                                    switch_conn = Some(id.clone());
                                }
                            }
                        },
                        );
                    });
                });
            ui.add_space(gap);
        }

        // ---- Database strip (only when switchable databases exist) ----
        let db_list = self.databases.clone();
        if !db_list.is_empty() {
            egui::Frame::new()
                .fill(pal.surface)
                .stroke(Stroke::new(1.0_f32, if dark { pal.border } else { Color32::from_rgb(0xE2, 0xEB, 0xE7) }))
                .corner_radius(CornerRadius::same(7))
                .inner_margin(Margin::symmetric(10, 7))
                .show(ui, |ui| {
                    ui.set_width((cw - 20.0).max(120.0));
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        ui.label(RichText::new("数据库").size(11.0).color(if dark { pal.text_muted } else { Color32::from_rgb(0x70, 0x85, 0x7C) }));
                        let sel_w = (cw - 20.0 - 48.0 - 8.0).max(120.0);
                        ai_compact_combo(
                            ui,
                            "ai_db_cb",
                            RichText::new(&active_db).size(10.5).color(pal.text),
                            sel_w,
                            dark,
                            false,
                            |ui| {
                                for db in &db_list {
                                    if ui.selectable_label(*db == active_db, db).clicked() {
                                        switch_db = Some(db.clone());
                                    }
                                }
                            },
                        );
                    });
                });
            ui.add_space(gap);
        }

        // ---- Model strip ----
        egui::Frame::new()
            .fill(strip_bg)
            .stroke(Stroke::new(1.0_f32, strip_border))
            .corner_radius(CornerRadius::same(7))
            .inner_margin(Margin::symmetric(10, 8))
            .show(ui, |ui| {
                ui.set_width((cw - 20.0).max(120.0));
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let (dot_rect, _) = ui.allocate_exact_size(Vec2::splat(6.0), egui::Sense::hover());
                    ui.painter().circle_filled(dot_rect.center(), 3.0, Color32::from_rgb(0x64, 0xB3, 0x91));
                    ui.label(RichText::new("模型").size(9.0).color(if dark { pal.text_muted } else { Color32::from_rgb(0x75, 0x86, 0x81) }));
                    let tag_text = selected_model.as_ref().map(|m| m.3.clone());
                    let tag_w = tag_text
                        .as_ref()
                        .map(|t| ui.painter().layout_no_wrap(t.clone(), FontId::proportional(12.0), tag_fg_model).size().x + 16.0)
                        .unwrap_or(0.0);
                    let sel_w = (cw - 20.0 - 6.0 - 8.0 - 28.0 - 8.0
                        - if tag_text.is_some() { tag_w + 8.0 } else { 0.0 })
                    .max(100.0);
                    if models.is_empty() {
                        ui.add(egui::Label::new(RichText::new("尚未配置模型").size(10.0).color(soft_text)).truncate());
                    } else {
                        let mut model_job = egui::text::LayoutJob::default();
                        if let Some(m) = &selected_model {
                            model_job.append(
                                &m.1,
                                0.0,
                                egui::TextFormat {
                                    font_id: FontId::proportional(10.5),
                                    color: pal.text,
                                    ..Default::default()
                                },
                            );
                            model_job.append(
                                "  ",
                                0.0,
                                egui::TextFormat {
                                    font_id: FontId::proportional(10.5),
                                    color: pal.text,
                                    ..Default::default()
                                },
                            );
                            model_job.append(
                                &m.2,
                                0.0,
                                egui::TextFormat {
                                    font_id: FontId::monospace(9.0),
                                    color: if dark { pal.text_muted } else { Color32::from_rgb(0x99, 0xA4, 0x9F) },
                                    ..Default::default()
                                },
                            );
                        } else {
                            model_job.append(
                                &model_display,
                                0.0,
                                egui::TextFormat {
                                    font_id: FontId::proportional(10.5),
                                    color: pal.text,
                                    ..Default::default()
                                },
                            );
                        }
                        ai_compact_combo(ui, "ai_model_cb", model_job, sel_w, dark, false, |ui| {
                            for m in &models {
                                let sel = self.ai_selected_model == m.0;
                                if ui.selectable_label(sel, format!("{}  ({})", m.1, m.2)).clicked() {
                                    self.ai_selected_model = m.0.clone();
                                }
                            }
                        });
                    }
                    if let (Some(provider), Some(_)) = (tag_text, &selected_model) {
                        let pg = ui.painter().layout_no_wrap(provider, FontId::proportional(12.0), tag_fg_model);
                        let (trect, _) = ui.allocate_exact_size(Vec2::new(pg.size().x + 16.0, 22.0), egui::Sense::hover());
                        ui.painter().rect_filled(trect, CornerRadius::same(4), tag_bg_model);
                        ui.painter().galley(
                            egui::pos2(trect.left() + 8.0, trect.center().y - pg.size().y * 0.5),
                            pg,
                            tag_fg_model,
                        );
                    }
                });
            });
        ui.add_space(gap);

        // ---- Alerts ----
        if !ai_enabled {
            let (bg, border, fg, ic) = ai_alert_colors(AlertKind::Warning, dark);
            egui::Frame::new()
                .fill(bg)
                .stroke(Stroke::new(1.0_f32, border))
                .corner_radius(CornerRadius::same(6))
                .inner_margin(Margin::symmetric(10, 7))
                .show(ui, |ui| {
                    ui.set_width((cw - 20.0).max(80.0));
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 7.0;
                        let (ir, _) = ui.allocate_exact_size(Vec2::splat(13.0), egui::Sense::hover());
                        paint_icon(ui.painter(), ir, ic, fg);
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 2.0;
                            ui.label(RichText::new("AI 助手尚未启用").size(10.0).color(fg));
                            if ui
                                .add(egui::Button::new(RichText::new("打开模型设置").size(9.0).color(fg)).frame(false))
                                .on_hover_text("打开 AI 模型与隐私设置")
                                .clicked()
                            {
                                open_settings_clicked = true;
                            }
                        });
                    });
                });
            ui.add_space(gap);
        }
        if is_mongo {
            ai_alert_card(
                ui,
                AlertKind::Info,
                "MongoDB 使用独立的 Filter / Aggregate 工作流，SQL 助手暂不处理文档查询。",
                None,
                cw,
                dark,
            );
            ui.add_space(gap);
        }

        // ---- Task heading + 2-column grid with numbered task cards ----
        ui.horizontal(|ui| {
            ui.label(RichText::new("任务").size(10.0).strong().color(body_text));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    RichText::new("AI 只生成草稿或解释，不会执行 SQL")
                        .size(9.0)
                        .color(if dark { pal.text_muted } else { Color32::from_rgb(0x98, 0xA3, 0x9F) }),
                );
            });
        });
        ui.add_space(gap);

        let btn_w = ((cw - 7.0) * 0.5).max(90.0);
        for (row_idx, row) in task_defs.chunks(2).enumerate() {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 7.0;
                for (key, label, num) in row {
                    let selected = self.ai_task == *key;
                    let (rect, resp) = ui.allocate_exact_size(Vec2::new(btn_w, 36.0), egui::Sense::click());
                    let resp = resp.on_hover_text(format!("任务 {num}：{label}"));
                    let fill = if selected {
                        green_soft
                    } else if resp.hovered() {
                        if dark { pal.subtle } else { Color32::from_rgb(0xF7, 0xFA, 0xF8) }
                    } else {
                        pal.surface
                    };
                    let border = if selected {
                        green_border
                    } else if dark {
                        if resp.hovered() { pal.border_control } else { pal.border }
                    } else {
                        Color32::from_rgb(0xE5, 0xEB, 0xE8)
                    };
                    ui.painter().rect_filled(rect, CornerRadius::same(6), fill);
                    ui.painter().rect_stroke(rect, CornerRadius::same(6), Stroke::new(1.0_f32, border), egui::StrokeKind::Inside);
                    if selected {
                        ui.painter().rect_filled(
                            egui::Rect::from_min_max(
                                egui::pos2(rect.left(), rect.top() + 1.0),
                                egui::pos2(rect.left() + 2.0, rect.bottom() - 1.0),
                            ),
                            CornerRadius::same(1),
                            if dark { green } else { Color32::from_rgb(0x58, 0xA1, 0x8D) },
                        );
                    }
                    let num_col = if selected {
                        if dark { Color32::from_rgb(0x8F, 0xC9, 0xB6) } else { Color32::from_rgb(0x5D, 0x95, 0x86) }
                    } else if dark {
                        Color32::from_rgb(0x7E, 0x8D, 0x88)
                    } else {
                        Color32::from_rgb(0xA3, 0xB0, 0xAA)
                    };
                    let label_col = if selected {
                        green_text
                    } else if dark {
                        pal.text
                    } else {
                        Color32::from_rgb(0x65, 0x76, 0x72)
                    };
                    let label_galley = ui.painter().layout_no_wrap((*label).to_string(), FontId::proportional(10.0), label_col);
                    let label_x = rect.left() + 11.0;
                    ui.painter().galley(
                        egui::pos2(label_x, rect.center().y - label_galley.size().y * 0.5),
                        label_galley.clone(),
                        label_col,
                    );
                    ui.painter().text(
                        egui::pos2(label_x + label_galley.size().x + 8.0, rect.center().y),
                        egui::Align2::LEFT_CENTER,
                        *num,
                        FontId::monospace(8.0),
                        num_col,
                    );
                    if resp.clicked() {
                        self.ai_task = (*key).to_string();
                    }
                }
            });
            if row_idx + 1 < (task_defs.len() + 1) / 2 {
                ui.add_space(7.0);
            }
        }
        ui.add_space(gap);

        // ---- Repair error context ----
        if cur_task == "repair" {
            if let Some(err) = last_error.as_deref().filter(|e| !e.trim().is_empty()) {
                let preview: String = err.chars().take(280).collect();
                ai_alert_card(ui, AlertKind::Danger, "已附加最近一次查询错误", Some(&preview), cw, dark);
            } else {
                ai_alert_card(
                    ui,
                    AlertKind::Warning,
                    "需要先在当前连接执行失败的 SQL，助手不会使用其他连接的错误信息。",
                    None,
                    cw,
                    dark,
                );
            }
            ui.add_space(gap);
        }

        // ---- Prompt ----
        let prompt_label = match cur_task.as_str() {
            "ask" => "你想咨询什么或生成什么 SQL / 函数？",
            "generate" | "gis" => "你想查询什么？",
            "repair" => "希望修复时保留什么意图？（可选）",
            _ => "补充说明（可选）",
        };
        let prompt_placeholder = match cur_task.as_str() {
            "ask" => "例如：帮我写一个 PostgreSQL 函数计算两个日期之间的工作日天数；或咨询窗口函数 / 索引原理（无需依赖当前表结构）",
            "gis" => "例如：查询距指定点 5 公里内的建筑物",
            "generate" => "例如：统计最近 30 天各城市新增用户数，按数量降序取前 10 条",
            _ => "说明业务口径、期望结果或需要重点检查的部分",
        };
        ui.label(RichText::new(prompt_label).size(10.0).strong().color(body_text));
        ui.add_space(gap - 8.0);
        let prompt_rows = self.ai_input.lines().count().max(1).clamp(3, 7);
        let prompt_empty = self.ai_input.is_empty();
        let prompt_frame = egui::Frame::new()
            .fill(pal.surface)
            .stroke(Stroke::new(1.0_f32, input_border))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(Margin::symmetric(10, 10))
            .show(ui, |ui| {
                ui.set_width((cw - 20.0).max(80.0));
                ui.scope(|ui| {
                    if prompt_empty {
                        ui.visuals_mut().override_text_color = Some(if dark {
                            pal.text_muted
                        } else {
                            Color32::from_rgb(0xBF, 0xBF, 0xBF)
                        });
                    }
                    ui.add(
                        egui::TextEdit::multiline(&mut self.ai_input)
                            .frame(false)
                            .desired_width(f32::INFINITY)
                            .desired_rows(prompt_rows)
                            .font(FontId::proportional(11.0))
                            .hint_text(prompt_placeholder)
                            .char_limit(6000),
                    );
                });
            });
        ui.painter().text(
            egui::pos2(prompt_frame.response.rect.right() - 10.0, prompt_frame.response.rect.bottom() - 5.0),
            egui::Align2::RIGHT_BOTTOM,
            format!("{} / 6000", self.ai_input.chars().count()),
            FontId::proportional(9.0),
            if dark { pal.text_muted } else { Color32::from_rgb(0x8C, 0x8C, 0x8C) },
        );
        ui.add_space(20.0 + gap);

        // ---- EXPLAIN plan conditional block ----
        if cur_task == "explain-plan" {
            ai_alert_card(
                ui,
                AlertKind::Warning,
                "粘贴由数据库客户端生成的 EXPLAIN 计划；本应用不会运行 EXPLAIN 或 ANALYZE。",
                Some("执行计划和当前 SQL 会发送到所选 Chat 服务用于解释，可能包含表名、索引名和估算值；发送前请移除不希望共享的内容。不要粘贴 EXPLAIN ANALYZE 的输出。"),
                cw,
                dark,
            );
            ui.add_space(gap);
            ui.label(RichText::new("执行计划").size(10.0).strong().color(body_text));
            ui.add_space(gap - 8.0);
            let plan_rows = self.ai_execution_plan.lines().count().max(1).clamp(5, 10);
            let plan_empty = self.ai_execution_plan.is_empty();
            let plan_frame = egui::Frame::new()
                .fill(pal.surface)
                .stroke(Stroke::new(1.0_f32, input_border))
                .corner_radius(CornerRadius::same(6))
                .inner_margin(Margin::symmetric(10, 10))
                .show(ui, |ui| {
                    ui.set_width((cw - 20.0).max(80.0));
                    ui.scope(|ui| {
                        if plan_empty {
                            ui.visuals_mut().override_text_color = Some(if dark {
                                pal.text_muted
                            } else {
                                Color32::from_rgb(0xBF, 0xBF, 0xBF)
                            });
                        }
                        ui.add(
                            egui::TextEdit::multiline(&mut self.ai_execution_plan)
                                .frame(false)
                                .desired_width(f32::INFINITY)
                                .desired_rows(plan_rows)
                                .font(FontId::monospace(10.5))
                                .hint_text("粘贴 EXPLAIN 输出（JSON、文本或 XML），最多 12,000 字符")
                                .char_limit(12000),
                        );
                    });
                });
            ui.painter().text(
                egui::pos2(plan_frame.response.rect.right() - 10.0, plan_frame.response.rect.bottom() - 5.0),
                egui::Align2::RIGHT_BOTTOM,
                format!("{} / 12000", self.ai_execution_plan.chars().count()),
                FontId::proportional(9.0),
                if dark { pal.text_muted } else { Color32::from_rgb(0x8C, 0x8C, 0x8C) },
            );
            ui.add_space(20.0 + gap);
        }

        // ---- Schema consent card ----
        let mut tables_for_schemas: Vec<(String, String, bool)> = Vec::new();
        for sc in &self.ai_selected_schemas {
            if let Some(rows) = self.ai_schema_tables.get(sc) {
                for (schema, name, is_view) in rows {
                    tables_for_schemas.push((format!("{schema}.{name}"), name.clone(), *is_view));
                }
            } else if sc == &active_schema && !self.tables.is_empty() {
                for t in &self.tables {
                    tables_for_schemas.push((format!("{}.{}", t.schema, t.name), t.name.clone(), t.table_type == "view"));
                }
            }
        }

        egui::Frame::new()
            .fill(soft_bg)
            .stroke(Stroke::new(1.0_f32, hairline))
            .corner_radius(CornerRadius::same(7))
            .inner_margin(Margin::same(10))
            .show(ui, |ui| {
                ui.set_width((cw - 20.0).max(80.0));
                ui.spacing_mut().item_spacing.y = 7.0;
                let inner_w = (cw - 20.0).max(80.0);
                let scoped_w = (inner_w - 23.0).max(60.0);

                // Privacy checkbox row (indented 23px inside the card, matching `.ai-schema-consent>div`)
                ui.horizontal(|ui| {
                    ui.add_space(23.0);
                    ui.spacing_mut().item_spacing.x = 7.0;
                    let (box_r, box_resp) = ui.allocate_exact_size(Vec2::new(16.0, 25.0), egui::Sense::click());
                    let box_rect = egui::Rect::from_min_size(egui::pos2(box_r.left(), box_r.center().y - 8.0), Vec2::splat(16.0));
                    if self.ai_include_schema {
                        let checked_fill = if box_resp.hovered() {
                            Color32::from_rgb(0x40, 0x96, 0xFF)
                        } else if dark {
                            link_blue
                        } else {
                            Color32::from_rgb(0x16, 0x77, 0xFF)
                        };
                        ui.painter().rect_filled(box_rect, CornerRadius::same(4), checked_fill);
                        let pp = |nx: f32, ny: f32| egui::pos2(box_rect.left() + nx * 16.0, box_rect.top() + ny * 16.0);
                        ui.painter().add(egui::Shape::line(
                            vec![pp(0.24, 0.52), pp(0.43, 0.72), pp(0.78, 0.30)],
                            Stroke::new(1.9_f32, Color32::WHITE),
                        ));
                    } else {
                        ui.painter().rect_filled(box_rect, CornerRadius::same(4), pal.surface);
                        ui.painter().rect_stroke(
                            box_rect,
                            CornerRadius::same(4),
                            Stroke::new(1.0_f32, if box_resp.hovered() { link_blue } else { Color32::from_rgb(0xD9, 0xD9, 0xD9) }),
                            egui::StrokeKind::Inside,
                        );
                    }
                    let lbl_resp = ui.add(
                        egui::Label::new(
                            RichText::new("发送表结构给模型（仅元数据，不含业务行）")
                                .size(10.0)
                                .strong()
                                .color(if dark { pal.text } else { Color32::from_rgb(0x50, 0x63, 0x5E) }),
                        )
                        .sense(egui::Sense::click()),
                    );
                    if !self.ai_busy && (box_resp.clicked() || lbl_resp.clicked()) {
                        self.ai_include_schema = !self.ai_include_schema;
                        self.ai_index_status = None;
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ai_link_button(
                            ui,
                            None,
                            if self.ai_privacy_help_open { "收起说明" } else { "隐私说明" },
                            12.0,
                            12.0,
                            link_blue,
                        )
                        .on_hover_text("查看发送表结构给模型的隐私说明")
                        .clicked()
                        {
                            self.ai_privacy_help_open = !self.ai_privacy_help_open;
                        }
                    });
                });

                if self.ai_privacy_help_open {
                    let mut note = String::from(
                        "默认按需读取相关表结构（最多 8 张表），不会上传业务行、数据库密码或连接串；生成结果仅作预览，不会自动执行。",
                    );
                    if emb_enabled {
                        note.push_str(" 开启 Embedding 时，所选表结构会发送至 Embedding 服务。");
                    }
                    if rerank_enabled {
                        note.push_str(" 开启 Rerank 时，最多 12 条截断到 1,000 字符的 Schema 摘要会发送至 Rerank 服务。");
                    }
                    ui.horizontal(|ui| {
                        ui.add_space(23.0);
                        ui.add(
                            egui::Label::new(RichText::new(note).size(9.0).color(if dark { pal.text_muted } else { Color32::from_rgb(0x8D, 0x99, 0x94) }))
                                .wrap(),
                        );
                    });
                }

                if self.ai_include_schema {
                    ui.horizontal(|ui| {
                        ui.add_space(23.0);
                        ui.vertical(|ui| {
                            ui.set_width(scoped_w);
                            ui.spacing_mut().item_spacing.y = 7.0;

                            // Schema scope heading + refresh
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("Schema 范围").size(9.0).color(if dark { pal.text_muted } else { Color32::from_rgb(0x8D, 0x99, 0x94) }));
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    if !tables_for_schemas.is_empty() {
                                        let refresh_lbl = if self.ai_refresh_schema { "已标记刷新" } else { "刷新字段" };
                                        if ai_link_button(ui, Some(Icon::Refresh), refresh_lbl, 12.0, 12.0, link_blue)
                                            .on_hover_text("在下一次请求前重新读取所选 Schema 字段")
                                            .clicked()
                                        {
                                            self.ai_refresh_schema = true;
                                            for sc in &self.ai_selected_schemas {
                                                self.ai_schema_tables.remove(sc);
                                                self.ai_schema_tables_loading.remove(sc);
                                                self.ai_schema_tables_errors.remove(sc);
                                            }
                                        }
                                    }
                                });
                            });

                            // Multi-select schemas
                            let schema_sel_text = if self.ai_selected_schemas.is_empty() {
                                "选择一个或多个 Schema".to_string()
                            } else {
                                self.ai_selected_schemas.join(", ")
                            };
                            ai_boxed_combo(ui, "ai_schema_ms", &schema_sel_text, scoped_w, dark, true, |ui| {
                                for sc in &available_schemas {
                                    let checked = self.ai_selected_schemas.contains(sc);
                                    if ui.selectable_label(checked, format!("{} {}", if checked { "✓" } else { "  " }, sc)).clicked() {
                                        if checked {
                                            self.ai_selected_schemas.retain(|v| v != sc);
                                        } else if self.ai_selected_schemas.len() >= 16 {
                                            schema_limit_warn = true;
                                        } else {
                                            self.ai_selected_schemas.push(sc.clone());
                                        }
                                        self.ai_selected_tables.clear();
                                        self.ai_index_status = None;
                                        self.ai_result = None;
                                    }
                                }
                            });

                            // Related tables selector
                            if !tables_for_schemas.is_empty() {
                                ui.label(
                                    RichText::new(if cur_task == "gis" { "指定空间表（必选）" } else { "指定相关表（可选）" })
                                        .size(9.0)
                                        .color(if dark { pal.text_muted } else { Color32::from_rgb(0x8D, 0x99, 0x94) }),
                                );
                                let table_sel_text = if self.ai_selected_tables.is_empty() {
                                    if cur_task == "gis" { "请选择至少一张空间表".to_string() } else { "留空由 AI 自动匹配相关表".to_string() }
                                } else {
                                    self.ai_selected_tables.join(", ")
                                };
                                ai_boxed_combo(ui, "ai_tables_ms", &table_sel_text, scoped_w, dark, true, |ui| {
                                    for (key, _name, is_view) in &tables_for_schemas {
                                        let checked = self.ai_selected_tables.contains(key);
                                        let lbl = if *is_view { format!("{key}（视图）") } else { key.clone() };
                                        if ui.selectable_label(checked, format!("{} {}", if checked { "✓" } else { "  " }, lbl)).clicked() {
                                            if checked {
                                                self.ai_selected_tables.retain(|v| v != key);
                                            } else {
                                                self.ai_selected_tables.push(key.clone());
                                            }
                                            self.ai_index_status = None;
                                        }
                                    }
                                });
                            }

                            if !self.ai_selected_tables.is_empty() && emb_enabled {
                                if ai_action_button(ui, None, "建立语义索引", false, false, self.ai_busy, 24.0, 9.0, dark)
                                    .on_hover_text("为所选表构建本机语义索引")
                                    .clicked()
                                {
                                    build_index = true;
                                }
                            }
                            if let Some((kind, text)) = &self.ai_index_status {
                                ai_alert_card(ui, *kind, text, None, scoped_w, dark);
                            }
                            if !self.ai_selected_schemas.is_empty() && emb_enabled {
                                if ai_action_button(ui, None, "清除所选 Schema 索引", false, true, self.ai_busy, 24.0, 9.0, dark)
                                    .on_hover_text("清除所选 Schema 的本机向量索引")
                                    .clicked()
                                {
                                    clear_index = true;
                                }
                            }
                            if self.ai_selected_schemas.is_empty() {
                                ai_alert_card(ui, AlertKind::Warning, "请至少选择一个 Schema。", None, scoped_w, dark);
                            } else {
                                let loading_schemas: Vec<String> = self
                                    .ai_selected_schemas
                                    .iter()
                                    .filter(|sc| self.ai_schema_tables_loading.contains(*sc))
                                    .cloned()
                                    .collect();
                                let schema_errors: Vec<(String, String)> = self
                                    .ai_selected_schemas
                                    .iter()
                                    .filter_map(|sc| self.ai_schema_tables_errors.get(sc).map(|e| (sc.clone(), e.clone())))
                                    .collect();
                                for sc in &loading_schemas {
                                    ui.label(RichText::new(format!("正在读取 {sc}…")).size(9.0).color(soft_text));
                                }
                                for (sc, err) in &schema_errors {
                                    ui.label(
                                        RichText::new(format!("读取 {sc} 失败：{err}"))
                                            .size(9.0)
                                            .color(BRAND_DANGER),
                                    );
                                }
                                if loading_schemas.is_empty() && schema_errors.is_empty() && tables_for_schemas.is_empty() {
                                    ui.label(RichText::new("所选 Schema 暂无可用表。").size(9.0).color(BRAND_WARN));
                                }
                            }
                        });
                    });
                }
            });
        ui.add_space(gap);

        // ---- Run row ----
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let run_label = if self.ai_busy { "正在请求模型" } else { task_label };
            if ai_action_button(ui, Some(Icon::Sparkles), run_label, true, false, hard_disabled, 26.0, 10.0, dark)
                .on_hover_text(blocking_hint.as_deref().unwrap_or("生成 SQL 草稿或解释，不会自动执行 SQL"))
                .clicked()
            {
                do_run = true;
            }

            if self.ai_busy {
                if ai_action_button(ui, Some(Icon::X), "取消", false, false, false, 26.0, 10.0, dark)
                    .on_hover_text("取消当前 AI 请求")
                    .clicked()
                {
                    cancel_run = true;
                }
            }
            if !self.ai_busy
                && (!self.ai_input.trim().is_empty() || self.ai_result.is_some() || !self.ai_execution_plan.trim().is_empty())
            {
                if ui
                    .add(egui::Button::new(RichText::new("清空记录").size(10.0).color(soft_text)).frame(false))
                    .on_hover_text("清空输入、执行计划与当前结果")
                    .clicked()
                {
                    clear_records = true;
                }
            }
            if cur_task == "repair" && has_failure {
                if ai_link_button(ui, None, "重新生成", 10.0, 12.0, link_blue)
                    .on_hover_text("使用当前修复任务重新请求模型")
                    .clicked()
                {
                    rerun_task = Some(cur_task.clone());
                }
            }
        });

        if !self.ai_busy {
            if let Some(hint) = blocking_hint.as_deref() {
                ui.add_space(gap + 4.0);
                ui.add(
                    egui::Label::new(
                        RichText::new(hint)
                            .size(12.0)
                            .color(if dark { pal.text } else { Color32::from_rgb(0x23, 0x29, 0x25) }),
                    )
                    .wrap(),
                );
            }
        }

        if self.ai_busy {
            ui.add_space(gap);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 9.0;
                let (pr, _) = ui.allocate_exact_size(Vec2::new(55.0, 4.0), egui::Sense::hover());
                let track = if dark { Color32::from_rgb(0x31, 0x3A, 0x37) } else { Color32::from_rgb(0xEA, 0xF0, 0xED) };
                ui.painter().rect_filled(pr, CornerRadius::same(2), track);
                let phase = ((ui.input(|i| i.time) as f32 * 0.55).fract()).clamp(0.0, 1.0);
                let pos = 1.0 - (2.0 * phase - 1.0).abs();
                let bar_w = 18.0_f32.min(pr.width());
                let fill_rect = egui::Rect::from_min_size(
                    egui::pos2(pr.left() + (pr.width() - bar_w) * pos, pr.top()),
                    egui::Vec2::new(bar_w, pr.height()),
                );
                ui.painter().rect_filled(fill_rect, CornerRadius::same(2), green);
                ui.label(RichText::new("正在接收结构化结果 · 0 字符").size(9.0).color(soft_text));
            });
            ui.ctx().request_repaint();
        }

        // ---- Result card ----
        if let Some(result) = self.ai_result.clone() {
            ui.add_space(gap);
            let (dr, _) = ui.allocate_exact_size(Vec2::new(cw, 1.0), egui::Sense::hover());
            ui.painter().rect_filled(dr, 0.0, hairline);
            ui.add_space(gap);

            egui::Frame::new()
                .fill(if dark { pal.surface } else { Color32::WHITE })
                .stroke(Stroke::new(1.0_f32, if dark { pal.border } else { Color32::from_rgb(0xDF, 0xE9, 0xE5) }))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::same(12))
                .show(ui, |ui| {
                    let card_inner_w = (cw - 24.0).max(80.0);
                    ui.set_width(card_inner_w);
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 3.0;
                            ui.label(RichText::new("ASSISTANT RESULT").size(8.0).color(if dark { pal.text_muted } else { Color32::from_rgb(0x98, 0xAA, 0xA3) }));
                            let tlabel = task_defs
                                .iter()
                                .find(|t| t.0 == result.task)
                                .map(|t| t.1)
                                .unwrap_or("生成 SQL");
                            ui.label(RichText::new(tlabel).size(11.0).strong().color(if dark { pal.text } else { Color32::from_rgb(0x3E, 0x56, 0x51) }));
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let dialect = engine.map(connection_engine_label).unwrap_or("SQL");
                            egui::Frame::new()
                                .fill(if dark { green_soft } else { Color32::from_rgb(0xE9, 0xF3, 0xEF) })
                                .corner_radius(CornerRadius::same(4))
                                .inner_margin(Margin::symmetric(6, 2))
                                .show(ui, |ui| {
                                    ui.label(RichText::new(dialect).size(8.0).color(green_text));
                                });
                        });
                    });
                    if result.task == "explain-plan" {
                        ui.add_space(4.0);
                        let (bg, border, fg) = if dark {
                            (Color32::from_rgb(0x1C, 0x2A, 0x36), Color32::from_rgb(0x31, 0x52, 0x6E), Color32::from_rgb(0xC9, 0xDE, 0xF2))
                        } else {
                            (Color32::from_rgb(0xE8, 0xF1, 0xF8), Color32::from_rgb(0xBF, 0xD4, 0xE6), Color32::from_rgb(0x1E, 0x3A, 0x52))
                        };
                        egui::Frame::new()
                            .fill(bg)
                            .stroke(Stroke::new(1.0_f32, border))
                            .corner_radius(CornerRadius::same(4))
                            .inner_margin(Margin::symmetric(6, 2))
                            .show(ui, |ui| {
                                ui.label(RichText::new("使用用户提供的执行计划").size(8.0).color(fg));
                            });
                    } else if matches!(result.task.as_str(), "explain" | "optimize") {
                        ui.add_space(4.0);
                        egui::Frame::new()
                            .fill(if dark { Color32::from_rgb(0x36, 0x2E, 0x1A) } else { Color32::from_rgb(0xFB, 0xF3, 0xE6) })
                            .corner_radius(CornerRadius::same(4))
                            .inner_margin(Margin::symmetric(6, 2))
                            .show(ui, |ui| {
                                ui.label(RichText::new("静态 SQL 审核 · 未获取执行计划").size(8.0).color(if dark { Color32::from_rgb(0xE8, 0xC4, 0x7A) } else { Color32::from_rgb(0x8A, 0x5A, 0x08) }));
                            });
                    }
                    if !result.explanation.trim().is_empty() {
                        ui.add_space(10.0);
                        ui.add(
                            egui::Label::new(
                                RichText::new(&result.explanation)
                                    .size(10.0)
                                    .color(if dark { pal.text } else { Color32::from_rgb(0x66, 0x76, 0x71) }),
                            )
                            .wrap(),
                        );
                    }
                    if !result.sql.trim().is_empty() {
                        ui.add_space(10.0);
                        egui::Frame::new()
                            .fill(sql_preview_bg)
                            .stroke(Stroke::new(1.0_f32, Color32::from_rgb(0x26, 0x3C, 0x37)))
                            .corner_radius(CornerRadius::same(6))
                            .inner_margin(Margin::symmetric(11, 10))
                            .show(ui, |ui| {
                                ui.set_width((card_inner_w - 22.0).max(60.0));
                                ScrollArea::vertical()
                                    .id_salt("ai_sql_preview_scroll")
                                    .max_height(250.0)
                                    .show(ui, |ui| {
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(result.sql.clone())
                                                    .monospace()
                                                    .size(10.0)
                                                    .color(sql_preview_fg),
                                            )
                                            .wrap(),
                                        );
                                    });
                            });
                        ui.add_space(10.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                            if ai_action_button(ui, Some(Icon::Copy), "复制", false, false, false, 24.0, 9.0, dark)
                                .on_hover_text("复制 SQL 到剪贴板")
                                .clicked()
                            {
                                copy_sql = Some(result.sql.clone());
                            }
                            if result.task == "repair" {
                                if ai_action_button(ui, Some(Icon::SchemaSync), "比较并应用修复", false, false, false, 24.0, 9.0, dark)
                                    .on_hover_text("查看修复前后差异并应用")
                                    .clicked()
                                {
                                    open_diff = Some((result.original_sql.clone(), result.sql.clone()));
                                }
                            } else if ai_action_button(ui, Some(Icon::Columns), "插入编辑器", true, false, false, 24.0, 9.0, dark)
                                .on_hover_text("将生成的 SQL 追加到当前 SQL 编辑器")
                                .clicked()
                            {
                                insert_sql = Some(result.sql.clone());
                            }
                            if ai_action_button(ui, Some(Icon::Refresh), "重新生成", false, false, false, 24.0, 9.0, dark)
                                .on_hover_text("使用相同任务与输入重新请求模型")
                                .clicked()
                            {
                                rerun_task = Some(result.task.clone());
                            }
                        });
                    }
                });
        } else if !self.ai_busy {
            // Empty state
            ui.add_space(gap);
            egui::Frame::new()
                .inner_margin(Margin::symmetric(10, 28))
                .show(ui, |ui| {
                    ui.set_width((cw - 20.0).max(80.0));
                    ui.vertical_centered(|ui| {
                        ui.spacing_mut().item_spacing.y = 5.0;
                        let (icon_box, _) = ui.allocate_exact_size(Vec2::splat(36.0), egui::Sense::hover());
                        ui.painter().rect_filled(
                            icon_box,
                            CornerRadius::same(10),
                            if dark { pal.subtle } else { Color32::from_rgb(0xF2, 0xF8, 0xF5) },
                        );
                        ui.painter().rect_stroke(
                            icon_box,
                            CornerRadius::same(10),
                            Stroke::new(1.0_f32, if dark { pal.border } else { Color32::from_rgb(0xDE, 0xEB, 0xE5) }),
                            egui::StrokeKind::Inside,
                        );
                        paint_icon(
                            ui.painter(),
                            icon_box.shrink(10.0),
                            Icon::Sparkles,
                            if dark { green } else { Color32::from_rgb(0x5C, 0x93, 0x84) },
                        );
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new("你的查询助手已就位")
                                .size(10.0)
                                .strong()
                                .color(if dark { pal.text } else { Color32::from_rgb(0x5B, 0x70, 0x69) }),
                        );
                        ui.add(
                            egui::Label::new(
                                RichText::new("提交请求后，SQL 和头部信息会显示供你检查是否保留。")
                                    .size(9.0)
                                    .color(if dark { pal.text_muted } else { Color32::from_rgb(0x98, 0xA3, 0x9E) }),
                            )
                            .wrap(),
                        );
                    });
                });
        }

        if schema_limit_warn {
            self.push_toast(ToastKind::Warning, "一次最多选择 16 个 Schema。");
        }

        // ---- Apply deferred actions ----
        if let Some(id) = switch_conn {
            self.active_conn_id = Some(id);
            self.active_db_override = None;
            self.databases.clear();
            self.tables.clear();
            self.schemas.clear();
            self.refresh_schemas_and_tables();
            self.capture_active_tab_context();
            self.ai_result = None;
        }
        if let Some(db) = switch_db {
            self.active_db_override = Some(db.clone());
            self.schemas.clear();
            self.tables.clear();
            self.tables_error = None;
            self.expanded_tables.clear();
            self.expanded_table_subs.clear();
            self.table_indexes_cache.clear();
            self.table_fks_cache.clear();
            self.table_partitions_cache.clear();
            self.refresh_schemas_and_tables();
            self.capture_active_tab_context();
            self.ai_result = None;
            self.status_text = format!("已切换数据库：{db}");
        }
        if clear_records {
            self.ai_input.clear();
            self.ai_execution_plan.clear();
            self.ai_result = None;
        }
        if let Some(sql) = copy_sql {
            ui.ctx().copy_text(sql);
            self.status_text = "SQL 已复制。".into();
            self.push_toast(ToastKind::Success, "SQL 已复制。");
        }
        if let Some(sql) = insert_sql {
            self.insert_ai_sql_into_editor(&sql);
        }
        if let Some((old_sql, new_sql)) = open_diff {
            self.ai_diff_original_sql = old_sql;
            self.ai_diff_sql = Some(new_sql);
            self.ai_diff_open = true;
        }
        if build_index {
            let selected_schemas = self.ai_selected_schemas.clone();
            let selected_tables = self.ai_selected_tables.clone();
            let mut docs: Vec<ai_core::SchemaDoc> = Vec::new();
            let mut seen_schemas: BTreeSet<String> = BTreeSet::new();
            for t in &self.tables {
                let key = format!("{}.{}", t.schema, t.name);
                if !selected_tables.iter().any(|k| k == &key) {
                    continue;
                }
                let columns = if self.selected_table.as_deref() == Some(t.name.as_str()) {
                    self.selected_columns.iter().map(|c| c.name.clone()).collect()
                } else {
                    Vec::new()
                };
                seen_schemas.insert(t.schema.clone());
                docs.push(ai_core::SchemaDoc { schema: t.schema.clone(), table: t.name.clone(), columns });
            }
            let table_count = docs.len();
            self.ai_schema_index = docs;
            let msg = format!(
                "已为 {} 张表（{} 个 Schema）建立 {} 维本机语义索引。",
                table_count,
                seen_schemas.len().max(if selected_schemas.is_empty() { 0 } else { 1 }),
                emb_dims
            );
            self.ai_index_status = Some((AlertKind::Success, msg.clone()));
            self.status_text = msg.clone();
            self.push_toast(ToastKind::Success, msg);
        }
        if clear_index {
            let removed = self.ai_schema_index.len();
            self.ai_schema_index.clear();
            let msg = format!(
                "已清除 {} 个 Schema 的 {} 张表本机向量。",
                self.ai_selected_schemas.len(),
                removed
            );
            self.ai_index_status = Some((AlertKind::Info, msg.clone()));
            self.status_text = msg.clone();
            self.push_toast(ToastKind::Success, msg);
        }
        if open_settings_clicked {
            *open_ai_settings = true;
        }
        if cancel_run {
            self.ai_request_seq = self.ai_request_seq.wrapping_add(1);
            self.ai_busy = false;
            self.status_text = "已取消 AI 请求".into();
            self.push_toast(ToastKind::Info, "已取消 AI 请求");
        }
        if do_run {
            if let Some(hint) = blocking_hint.clone() {
                self.status_text = hint.clone();
                self.push_toast(ToastKind::Warning, hint);
            } else {
                rerun_task = Some(cur_task.clone());
            }
        }
        if let Some(task) = rerun_task {
            if !hard_disabled {
                let task_now = if task_defs.iter().any(|t| t.0 == task.as_str()) { task } else { cur_task.clone() };
                let prompt_trim = self.ai_input.trim().to_string();
                let selected_tables = self.ai_selected_tables.clone();
                let selected_schemas = self.ai_selected_schemas.clone();
                let include_schema = self.ai_include_schema;
                let plan_text = self.ai_execution_plan.trim().to_string();
                let mut settings = self.ai_settings.clone();
                if let Some(m) = self.ai_modal.chat_models.iter().find(|m| m.id == self.ai_selected_model) {
                    settings.base_url = m.base_url.clone();
                    settings.model = m.model.clone();
                    settings.api_key = m.api_key.clone();
                    settings.temperature = m.temperature;
                    settings.max_output_tokens = m.max_output_tokens;
                    settings.timeout_ms = m.timeout_ms;
                }
                let docs: Vec<ai_core::SchemaDoc> = if include_schema {
                    if !self.ai_schema_index.is_empty() {
                        self.ai_schema_index
                            .iter()
                            .filter(|d| {
                                selected_schemas.iter().any(|sc| sc == &d.schema)
                                    && (selected_tables.is_empty()
                                        || selected_tables.iter().any(|k| k == &format!("{}.{}", d.schema, d.table)))
                            })
                            .cloned()
                            .collect()
                    } else {
                        self.tables
                            .iter()
                            .filter(|t| {
                                selected_schemas.iter().any(|sc| sc == &t.schema || sc == &t.name)
                                    && (selected_tables.is_empty()
                                        || selected_tables.iter().any(|k| k == &format!("{}.{}", t.schema, t.name)))
                            })
                            .map(|t| ai_core::SchemaDoc {
                                schema: t.schema.clone(),
                                table: t.name.clone(),
                                columns: if self.selected_table.as_deref() == Some(t.name.as_str()) {
                                    self.selected_columns.iter().map(|c| c.name.clone()).collect()
                                } else {
                                    Vec::new()
                                },
                            })
                            .collect()
                    }
                } else {
                    Vec::new()
                };
                let rag_query = if prompt_trim.is_empty() { task_now.as_str() } else { prompt_trim.as_str() };
                let rag_hits = ai_core::retrieve_relevant_tables(&docs, rag_query, 8);
                let ctx_str = rag_hits
                    .iter()
                    .map(|d| {
                        if d.columns.is_empty() {
                            format!("{}.{}", d.schema, d.table)
                        } else {
                            format!("{}.{}({})", d.schema, d.table, d.columns.join(", "))
                        }
                    })
                    .collect::<Vec<_>>()
                    .join("; ");
                let mut sys = String::from("你是 DB Studio 的 AI SQL 助手。只生成草稿或解释，不会自动执行 SQL。");
                match task_now.as_str() {
                    "generate" => sys.push_str(" 任务：根据需求和提供的表结构生成 SQL。请先简要说明思路，最后输出一个 ```sql 代码块。"),
                    "ask" => sys.push_str(" 任务：自由问答，回答 SQL / 数据库 / GIS 相关问题，无需依赖表结构。"),
                    "repair" => sys.push_str(" 任务：修复最近一次失败的 SQL，保留业务意图并说明修复点，最后输出修复后的 ```sql 代码块。"),
                    "explain" => sys.push_str(" 任务：解释提供的 SQL 的作用、逻辑与潜在风险。"),
                    "optimize" => sys.push_str(" 任务：分析提供的 SQL 并给出优化建议；如有改写请输出 ```sql 代码块。"),
                    "gis" => sys.push_str(" 任务：生成 PostGIS 空间 SQL（使用所选空间表），先说明思路，再输出 ```sql 代码块。"),
                    "explain-plan" => sys.push_str(" 任务：解释用户提供的数据库执行计划，指出瓶颈与改进建议。"),
                    _ => {}
                }
                if include_schema && !ctx_str.is_empty() {
                    sys.push_str(&format!(" 可用 Schema/表结构上下文（仅元数据）：{ctx_str}"));
                }
                if include_schema && !selected_tables.is_empty() {
                    sys.push_str(&format!(" 所选表：{}。", selected_tables.join("、")));
                }
                let mut user_text = String::new();
                if !prompt_trim.is_empty() {
                    user_text.push_str(&format!("需求/问题：{prompt_trim}\n"));
                }
                if needs_sql && !effective_sql.is_empty() {
                    user_text.push_str(&format!("当前 SQL：\n{effective_sql}\n"));
                }
                if task_now == "repair" {
                    if let Some(err) = last_error.as_deref() {
                        user_text.push_str(&format!("最近错误信息：{err}\n"));
                    }
                }
                if task_now == "explain-plan" && !plan_text.is_empty() {
                    user_text.push_str(&format!("执行计划：\n{plan_text}\n"));
                }
                if user_text.trim().is_empty() {
                    user_text = task_label_for_key(&task_now).to_string();
                }
                let msgs = vec![
                    ai_core::ChatMessage { role: "system".into(), content: sys },
                    ai_core::ChatMessage { role: "user".into(), content: user_text },
                ];
                self.ai_request_seq = self.ai_request_seq.wrapping_add(1);
                let seq = self.ai_request_seq;
                self.ai_busy = true;
                self.ai_result = None;
                self.ai_running_task = task_now.clone();
                self.ai_running_original_sql = effective_sql.clone();
                self.ai_refresh_schema = false;
                self.status_text = "正在请求模型生成 SQL 草稿...".into();
                let tx = self.tx.clone();
                self.rt.spawn(async move {
                    let res = ai_core::chat_completion(&settings, &msgs).await.map_err(|e| e.to_string());
                    let _ = tx.send(BgEvent::AiReply { seq, result: res });
                });
            }
        }

        ui.add_space(10.0);

        // ---- Diff modal (repair before/after side-by-side) ----
        if self.ai_diff_open && self.ai_diff_sql.is_some() {
            let proposed = self.ai_diff_sql.clone().unwrap_or_default();
            let original = self.ai_diff_original_sql.clone();
            let mut close_diff = false;
            let mut apply_diff = false;
            let closed = antd_modal_show(
                ui.ctx(),
                "ai_diff_modal",
                1000.0,
                Some(Icon::SchemaSync),
                "修复前后 · 待你对比后应用",
                None,
                dark,
                |ui| {
                    let body_h = (ui.ctx().screen_rect().height() * 0.58).max(200.0);
                    let gap_x = 10.0_f32;
                    let col_w = ((1000.0 - 40.0 - gap_x) * 0.5).max(120.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = gap_x;
                        for (title, text) in [("当前 SQL（修复前）", original.as_str()), ("修复后的 SQL", proposed.as_str())] {
                            ui.vertical(|ui| {
                                ui.set_width(col_w);
                                ui.label(RichText::new(title).size(11.0).strong().color(pal.text));
                                ui.add_space(4.0);
                                egui::Frame::new()
                                    .fill(if dark { pal.subtle } else { Color32::from_rgb(0xFA, 0xFB, 0xF9) })
                                    .stroke(Stroke::new(1.0_f32, pal.border))
                                    .corner_radius(CornerRadius::same(6))
                                    .inner_margin(Margin::same(8))
                                    .show(ui, |ui| {
                                        ui.set_width((col_w - 18.0).max(80.0));
                                        ScrollArea::vertical()
                                            .id_salt(("ai_diff_col", title))
                                            .max_height(body_h)
                                            .min_scrolled_height(body_h)
                                            .auto_shrink([false, false])
                                            .show(ui, |ui| {
                                                let shown = if text.trim().is_empty() { "（空）".to_string() } else { text.to_string() };
                                                ui.add(
                                                    egui::Label::new(RichText::new(shown).monospace().size(10.0).color(pal.text)).wrap(),
                                                );
                                            });
                                    });
                            });
                        }
                    });
                },
                Some(|ui: &mut egui::Ui| {
                    if ai_action_button(ui, None, "应用修复的 SQL", true, false, false, 28.0, 10.0, dark).clicked() {
                        apply_diff = true;
                    }
                    ui.add_space(8.0);
                    if ai_action_button(ui, None, "取消", false, false, false, 28.0, 10.0, dark).clicked() {
                        close_diff = true;
                    }
                }),
            );
            if closed || close_diff {
                self.ai_diff_open = false;
                self.ai_diff_sql = None;
            }
            if apply_diff {
                self.insert_ai_sql_into_editor(&proposed);
                self.ai_diff_open = false;
                self.ai_diff_sql = None;
            }
        }
    }

    fn insert_ai_sql_into_editor(&mut self, sql: &str) {
        let sql_trim = sql.trim();
        if sql_trim.is_empty() {
            return;
        }
        if let Some(tab) = self.tabs.get_mut(self.active_tab_idx) {
            let trimmed = tab.sql.trim_end().to_string();
            tab.sql = if trimmed.is_empty() {
                format!("{sql_trim}\n")
            } else {
                format!("{trimmed}\n{sql_trim}\n")
            };
            self.status_text = "已插入 AI 生成的 SQL 到当前编辑器".into();
            self.push_toast(ToastKind::Success, "已插入 AI 生成的 SQL 到当前编辑器");
        }
    }

    fn render_query_history_body(
        &mut self,
        ui: &mut egui::Ui,
        cw: f32,
        dark: bool,
        open_favorite_from_header: bool,
    ) -> bool {
        let state_id = egui::Id::new("query_history_ui_state");
        let mut st = ui
            .ctx()
            .data(|d| d.get_temp::<HistoryUiState>(state_id))
            .unwrap_or_default();
        let pal = AntPalette::for_theme(dark);
        let mut close_now = false;
        if st.conn_filter != "all"
            && !self
                .connections
                .iter()
                .any(|c| c.id == st.conn_filter)
        {
            st.conn_filter = "all".into();
        }

        let conn_lookup: BTreeMap<String, (String, String)> = self
            .connections
            .iter()
            .map(|c| (c.id.clone(), (c.name.clone(), engine_slug(c.engine).to_string())))
            .collect();
        let connections_list: Vec<(String, String)> = self
            .connections
            .iter()
            .map(|c| (c.id.clone(), c.name.clone()))
            .collect();

        let mut open_fav_source: Option<(String, Option<String>, String, String)> = None;
        if open_favorite_from_header {
            if let Some(p) = self.active_profile().cloned() {
                if let Some(tab) = self.tabs.get(self.active_tab_idx) {
                    if !tab.sql.trim().is_empty() {
                        open_fav_source = Some((
                            tab.sql.clone(),
                            Some(p.id.clone()),
                            p.name.clone(),
                            engine_slug(p.engine).to_string(),
                        ));
                    }
                }
            }
        }
        if let Some((sql, cid, cname, eng)) = open_fav_source {
            st.favorite_sql = sql.clone();
            st.favorite_title = history_default_title(&sql);
            st.favorite_conn_id = cid;
            st.favorite_conn_name = cname;
            st.favorite_engine = eng;
            st.favorite_open = true;
        }

        let search = self.history_filter.trim().to_lowercase();
        let filter_conn = st.conn_filter.clone();
        let history_items: Vec<QueryHistoryEntry> = self
            .history
            .entries
            .iter()
            .rev()
            .filter(|e| {
                if filter_conn != "all" && e.connection_id != filter_conn {
                    return false;
                }
                if search.is_empty() {
                    return true;
                }
                let engine = conn_lookup
                    .get(&e.connection_id)
                    .map(|(_, en)| en.as_str())
                    .unwrap_or("");
                let hay = format!("{}\n{}\n{}", e.connection_name, engine, e.sql).to_lowercase();
                hay.contains(&search)
            })
            .cloned()
            .collect();
        let favorite_items: Vec<(QueryFavorite, String, String)> = self
            .history
            .favorites
            .iter()
            .filter_map(|f| {
                let lookup = f.connection_id.as_deref().and_then(|id| conn_lookup.get(id));
                let conn_name = if !f.connection_name.trim().is_empty() {
                    f.connection_name.clone()
                } else {
                    lookup
                        .map(|(n, _)| n.clone())
                        .unwrap_or_else(|| "未知连接".into())
                };
                let engine = if !f.engine.trim().is_empty() {
                    f.engine.clone()
                } else {
                    lookup.map(|(_, e)| e.clone()).unwrap_or_default()
                };
                if filter_conn != "all" && f.connection_id.as_deref() != Some(filter_conn.as_str()) {
                    return None;
                }
                if !search.is_empty() {
                    let hay = format!("{}\n{}\n{}\n{}", f.name, conn_name, engine, f.sql).to_lowercase();
                    if !hay.contains(&search) {
                        return None;
                    }
                }
                Some((f.clone(), conn_name, engine))
            })
            .collect();

        let text_col = if dark { pal.text } else { Color32::from_rgb(0x23, 0x29, 0x25) };
        let muted_col = if dark { pal.text_muted } else { Color32::from_rgb(0x78, 0x88, 0x82) };
        let heading_col = if dark { pal.text_muted } else { Color32::from_rgb(0x7D, 0x8D, 0x87) };
        let action_col = if dark { Color32::from_rgb(0x9A, 0xBA, 0xB0) } else { Color32::from_rgb(0x6E, 0x89, 0x7F) };
        let disabled_col = if dark { Color32::from_rgb(0x4A, 0x55, 0x51) } else { Color32::from_rgb(0xC0, 0xC8, 0xC4) };
        let sql_bg = if dark { pal.subtle } else { Color32::from_rgb(0xFA, 0xFB, 0xF9) };
        let sql_border = if dark { pal.border } else { Color32::from_rgb(0xE2, 0xE7, 0xE1) };
        let sql_fg = if dark { Color32::from_rgb(0xCC, 0xDA, 0xD4) } else { Color32::from_rgb(0x4E, 0x66, 0x5F) };
        let item_border = if dark { pal.border } else { Color32::from_rgb(0xED, 0xF1, 0xEF) };
        let body_w = cw.max(320.0);
        let has_filters = !search.is_empty() || filter_conn != "all";

        let mut restoration: Option<(String, Option<String>)> = None;
        let mut favorite_from_row: Option<(String, Option<String>, String, String)> = None;
        let mut pending_clear_clicked: Option<String> = None;
        let mut pending_remove_clicked: Option<String> = None;
        let mut retention_clicked = false;
        let mut retention_anchor: Option<egui::Rect> = None;
        let mut clear_anchor: Option<egui::Rect> = None;
        let mut remove_anchor: Option<egui::Rect> = None;
        let mut apply_retention: Option<(usize, Option<u32>)> = None;

        // Controls: search + connection filter
        egui::Frame::new()
            .inner_margin(Margin { left: 18, right: 18, top: 14, bottom: 6 })
            .show(ui, |ui| {
                ui.set_width((body_w - 36.0).max(120.0));
                let inner_w = (body_w - 36.0).max(120.0);
                let conn_w = (inner_w * 0.32).max(100.0).min(220.0);
                let search_w = (inner_w - conn_w - 8.0).max(120.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    antd_search_input_sized(
                        ui,
                        &mut self.history_filter,
                        "搜索 SQL、收藏名称或连接",
                        None,
                        search_w,
                        36.0,
                        14.0,
                        true,
                        dark,
                    );
                    let filter_label = if st.conn_filter == "all" {
                        "全部连接".to_string()
                    } else {
                        connections_list
                            .iter()
                            .find(|(id, _)| id == &st.conn_filter)
                            .map(|(_, n)| n.clone())
                            .unwrap_or_else(|| "全部连接".into())
                    };
                    antd_select_sized(
                        ui,
                        "query_history_conn_filter",
                        &filter_label,
                        conn_w,
                        36.0,
                        dark,
                        |ui| {
                            if ui
                                .selectable_label(st.conn_filter == "all", "全部连接")
                                .clicked()
                            {
                                st.conn_filter = "all".into();
                            }
                            for (id, name) in &connections_list {
                                if ui
                                    .selectable_label(st.conn_filter == *id, name)
                                    .clicked()
                                {
                                    st.conn_filter = id.clone();
                                }
                            }
                        },
                    );
                });
            });

        // Tabs: 最近查询 / 收藏夹
        egui::Frame::new()
            .inner_margin(Margin { left: 18, right: 18, top: 0, bottom: 0 })
            .show(ui, |ui| {
                ui.set_width((body_w - 36.0).max(120.0));
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 32.0;
                    for (idx, label) in ["最近查询", "收藏夹"].iter().enumerate() {
                        let active = st.tab == idx;
                        let col = if active {
                            pal.brand
                        } else if dark {
                            pal.text_muted
                        } else {
                            Color32::from_rgb(0x71, 0x82, 0x7B)
                        };
                        let g = ui
                            .painter()
                            .layout_no_wrap((*label).to_string(), FontId::proportional(12.0), col);
                        let (rect, resp) = ui.allocate_exact_size(
                            Vec2::new(g.size().x + 4.0, 34.0),
                            egui::Sense::click(),
                        );
                        let resp = resp.on_hover_text(format!("切换到{label}"));
                        ui.painter().galley(
                            egui::pos2(rect.left() + 2.0, rect.center().y - g.size().y * 0.5 - 1.0),
                            g,
                            col,
                        );
                        if active {
                            ui.painter().line_segment(
                                [
                                    egui::pos2(rect.left(), rect.bottom() - 1.0),
                                    egui::pos2(rect.right(), rect.bottom() - 1.0),
                                ],
                                Stroke::new(2.0_f32, pal.brand),
                            );
                        }
                        if resp.clicked() {
                            st.tab = idx;
                        }
                    }
                });
                let (line, _) = ui.allocate_exact_size(
                    Vec2::new((body_w - 36.0).max(120.0), 1.0),
                    egui::Sense::hover(),
                );
                ui.painter()
                    .line_segment([line.left_top(), line.right_top()], Stroke::new(1.0_f32, item_border));
            });

        // Tab content: heading + list
        egui::Frame::new()
            .inner_margin(Margin { left: 18, right: 18, top: 0, bottom: 10 })
            .show(ui, |ui| {
                ui.set_width((body_w - 36.0).max(120.0));
                let content_w = (body_w - 36.0).max(120.0);
                ui.allocate_ui_with_layout(
                    Vec2::new(content_w, 34.0),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        ui.set_width(content_w);
                        if st.tab == 0 {
                            ui.label(
                                RichText::new(format!("{} 条记录", history_items.len()))
                                    .size(12.0)
                                    .color(heading_col),
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.spacing_mut().item_spacing.x = 20.0;
                                    let can_clear = self
                                        .history
                                        .entries
                                        .iter()
                                        .any(|e| filter_conn == "all" || e.connection_id == filter_conn);
                                    let clear_resp = ai_link_button_ex(
                                        ui,
                                        Some(Icon::Trash),
                                        "清空",
                                        12.0,
                                        15.0,
                                        8.0,
                                        if can_clear { action_col } else { disabled_col },
                                    )
                                    .on_hover_text(if can_clear {
                                        if filter_conn == "all" {
                                            "清空全部查询历史"
                                        } else {
                                            "清空当前连接的查询历史"
                                        }
                                    } else {
                                        "没有可清空的查询历史"
                                    });
                                    clear_anchor = Some(clear_resp.rect);
                                    if can_clear && clear_resp.clicked() {
                                        pending_clear_clicked = Some(filter_conn.clone());
                                    }
                                    let keep_resp = ai_link_button_ex(
                                        ui,
                                        Some(Icon::Sliders),
                                        "保留设置",
                                        12.0,
                                        15.0,
                                        8.0,
                                        heading_col,
                                    )
                                    .on_hover_text("历史保留设置");
                                    if keep_resp.clicked() {
                                        retention_clicked = true;
                                        if !st.retention_open {
                                            st.draft_entries = self.history.retention_limit.to_string();
                                            st.draft_days = self
                                                .history
                                                .retention_days
                                                .map(|d| d.to_string())
                                                .unwrap_or_default();
                                        }
                                        st.retention_open = !st.retention_open;
                                    }
                                    retention_anchor = Some(keep_resp.rect);
                                },
                            );
                        } else {
                            ui.label(
                                RichText::new(format!("{} 个收藏", favorite_items.len()))
                                    .size(12.0)
                                    .color(heading_col),
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.label(
                                        RichText::new("载入只会替换编辑器内容，不会执行 SQL。")
                                            .size(12.0)
                                            .color(heading_col),
                                    );
                                },
                            );
                        }
                    },
                );
                ui.add_space(2.0);

                let empty = (st.tab == 0 && history_items.is_empty())
                    || (st.tab == 1 && favorite_items.is_empty());
                if empty {
                    let list_h = ui.available_height().max(100.0);
                    let msg = if has_filters {
                        "没有符合当前筛选的查询"
                    } else if st.tab == 0 {
                        "还没有查询记录"
                    } else {
                        "还没有收藏的查询"
                    };
                    ui.allocate_ui_with_layout(
                        Vec2::new(content_w, list_h.min(240.0)),
                        egui::Layout::top_down(egui::Align::Center),
                        |ui| {
                            ui.add_space(46.0);
                            antd_empty_state(ui, msg, 120.0, dark);
                        },
                    );
                } else {
                    let list_h = ui.available_height().max(80.0);
                    let saved_scroll_style = ui.spacing().scroll.clone();
                    let saved_fg_stroke = ui.visuals().widgets.inactive.fg_stroke;
                    let mut hist_scroll = egui::style::ScrollStyle::floating();
                    hist_scroll.foreground_color = true;
                    hist_scroll.bar_width = 6.0;
                    hist_scroll.floating_width = 4.8;
                    hist_scroll.dormant_handle_opacity = 1.0;
                    hist_scroll.active_handle_opacity = 1.0;
                    hist_scroll.interact_handle_opacity = 1.0;
                    hist_scroll.dormant_background_opacity = 0.0;
                    ui.spacing_mut().scroll = hist_scroll;
                    ui.visuals_mut().widgets.inactive.fg_stroke.color = Color32::from_rgb(0xCB, 0xD3, 0xCD);
                    ScrollArea::vertical()
                        .id_salt("query_history_list_scroll")
                        .max_height(list_h)
                        .auto_shrink([false, false])
                        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
                        .show(ui, |ui| {
                            ui.set_width((content_w - 2.0).max(100.0));
                            if st.tab == 0 {
                                for entry in &history_items {
                                    egui::Frame::new()
                                        .inner_margin(Margin {
                                            left: 0,
                                            right: 0,
                                            top: 11,
                                            bottom: 10,
                                        })
                                        .show(ui, |ui| {
                                            ui.set_width((content_w - 12.0).max(100.0));
                                            ui.horizontal(|ui| {
                                                ui.spacing_mut().item_spacing.x = 6.0;
                                                history_tag(
                                                    ui,
                                                    Some(Icon::Database),
                                                    &entry.connection_name,
                                                    HistoryTagKind::Default,
                                                    dark,
                                                );
                                                if entry.status == "success" {
                                                    history_tag(
                                                        ui,
                                                        None,
                                                        "成功",
                                                        HistoryTagKind::Success,
                                                        dark,
                                                    );
                                                } else {
                                                    history_tag(
                                                        ui,
                                                        None,
                                                        "失败",
                                                        HistoryTagKind::Error,
                                                        dark,
                                                    );
                                                }
                                                if let Some(cmd) =
                                                    history_command_from_sql(&entry.sql)
                                                {
                                                    history_tag(
                                                        ui,
                                                        None,
                                                        &cmd,
                                                        HistoryTagKind::Default,
                                                        dark,
                                                    );
                                                }
                                                ui.with_layout(
                                                    egui::Layout::right_to_left(
                                                        egui::Align::Center,
                                                    ),
                                                    |ui| {
                                                        let mut meta = format!(
                                                            "{} · {} ms",
                                                            format_history_time(&entry.executed_at),
                                                            entry.duration_ms
                                                        );
                                                        if entry.status == "success" {
                                                            if let Some(rows) = entry.row_count {
                                                                meta.push_str(&format!(
                                                                    " · {} 行",
                                                                    rows
                                                                ));
                                                            }
                                                        }
                                                        ui.label(
                                                            RichText::new(meta)
                                                                .size(11.5)
                                                                .color(muted_col),
                                                        );
                                                    },
                                                );
                                            });
                                            ui.add_space(7.0);
                                            history_sql_box(
                                                ui,
                                                ("query_history_sql", &entry.id),
                                                &entry.sql,
                                                (content_w - 12.0).max(100.0),
                                                sql_bg,
                                                sql_border,
                                                sql_fg,
                                            );
                                            ui.add_space(6.0);
                                            ui.allocate_ui_with_layout(
                                                Vec2::new((content_w - 12.0 - 17.0).max(100.0), 24.0),
                                                egui::Layout::right_to_left(egui::Align::Center),
                                                |ui| {
                                                    ui.spacing_mut().item_spacing.x = 0.0;
                                                    if ai_link_button_ex(
                                                        ui,
                                                        Some(Icon::Star),
                                                        "收藏",
                                                        12.0,
                                                        15.0,
                                                        8.0,
                                                        action_col,
                                                    )
                                                    .on_hover_text("收藏此查询")
                                                    .clicked()
                                                    {
                                                        let eng = conn_lookup
                                                            .get(&entry.connection_id)
                                                            .map(|(_, e)| e.clone())
                                                            .unwrap_or_default();
                                                        favorite_from_row = Some((
                                                            entry.sql.clone(),
                                                            Some(entry.connection_id.clone()),
                                                            entry.connection_name.clone(),
                                                            eng,
                                                        ));
                                                    }
                                                    ui.add_space(17.0);
                                                    let (split, _) = ui.allocate_exact_size(
                                                        Vec2::new(1.0, 12.0),
                                                        egui::Sense::hover(),
                                                    );
                                                    ui.painter().line_segment(
                                                        [split.center_top(), split.center_bottom()],
                                                        Stroke::new(1.0_f32, item_border),
                                                    );
                                                    ui.add_space(17.0);
                                                    if ai_link_button_ex(
                                                        ui,
                                                        Some(Icon::Download),
                                                        "载入",
                                                        12.0,
                                                        13.0,
                                                        8.0,
                                                        action_col,
                                                    )
                                                    .on_hover_text("载入到当前 SQL 编辑器")
                                                    .clicked()
                                                    {
                                                        restoration = Some((
                                                            entry.sql.clone(),
                                                            Some(entry.connection_id.clone()),
                                                        ));
                                                    }
                                                },
                                            );
                                        });
                                    let (sep, _) = ui.allocate_exact_size(
                                        Vec2::new((content_w - 12.0).max(100.0), 1.0),
                                        egui::Sense::hover(),
                                    );
                                    ui.painter().line_segment(
                                        [sep.left_top(), sep.right_top()],
                                        Stroke::new(1.0_f32, item_border),
                                    );
                                }
                            } else {
                                for (fav, conn_name, _engine) in &favorite_items {
                                    egui::Frame::new()
                                        .inner_margin(Margin {
                                            left: 0,
                                            right: 0,
                                            top: 11,
                                            bottom: 10,
                                        })
                                        .show(ui, |ui| {
                                            ui.set_width((content_w - 12.0).max(100.0));
                                            ui.horizontal(|ui| {
                                                ui.spacing_mut().item_spacing.x = 6.0;
                                                ui.add(
                                                    egui::Label::new(
                                                        RichText::new(&fav.name)
                                                            .strong()
                                                            .size(12.0)
                                                            .color(text_col),
                                                    )
                                                    .truncate(),
                                                );
                                                ui.with_layout(
                                                    egui::Layout::right_to_left(
                                                        egui::Align::Center,
                                                    ),
                                                    |ui| {
                                                        ui.label(
                                                            RichText::new(format!(
                                                                "{} · {}",
                                                                conn_name,
                                                                format_history_time(&fav.updated_at)
                                                            ))
                                                            .size(11.5)
                                                            .color(muted_col),
                                                        );
                                                    },
                                                );
                                            });
                                            ui.add_space(7.0);
                                            history_sql_box(
                                                ui,
                                                ("query_history_fav_sql", &fav.id),
                                                &fav.sql,
                                                (content_w - 12.0).max(100.0),
                                                sql_bg,
                                                sql_border,
                                                sql_fg,
                                            );
                                            ui.add_space(6.0);
                                            ui.allocate_ui_with_layout(
                                                Vec2::new((content_w - 12.0 - 17.0).max(100.0), 24.0),
                                                egui::Layout::right_to_left(egui::Align::Center),
                                                |ui| {
                                                    ui.spacing_mut().item_spacing.x = 0.0;
                                                    let remove_resp = ai_link_button_ex(
                                                        ui,
                                                        Some(Icon::Trash),
                                                        "移除",
                                                        12.0,
                                                        15.0,
                                                        8.0,
                                                        BRAND_DANGER,
                                                    )
                                                    .on_hover_text("移除这个收藏");
                                                    if st.pending_remove_fav.as_deref()
                                                        == Some(fav.id.as_str())
                                                    {
                                                        remove_anchor = Some(remove_resp.rect);
                                                    }
                                                    if remove_resp.clicked() {
                                                        pending_remove_clicked =
                                                            Some(fav.id.clone());
                                                    }
                                                    ui.add_space(17.0);
                                                    let (split, _) = ui.allocate_exact_size(
                                                        Vec2::new(1.0, 12.0),
                                                        egui::Sense::hover(),
                                                    );
                                                    ui.painter().line_segment(
                                                        [split.center_top(), split.center_bottom()],
                                                        Stroke::new(1.0_f32, item_border),
                                                    );
                                                    ui.add_space(17.0);
                                                    if ai_link_button_ex(
                                                        ui,
                                                        Some(Icon::Download),
                                                        "载入",
                                                        12.0,
                                                        13.0,
                                                        8.0,
                                                        action_col,
                                                    )
                                                    .on_hover_text("载入到当前 SQL 编辑器")
                                                    .clicked()
                                                    {
                                                        restoration = Some((
                                                            fav.sql.clone(),
                                                            fav.connection_id.clone(),
                                                        ));
                                                    }
                                                },
                                            );
                                        });
                                    let (sep, _) = ui.allocate_exact_size(
                                        Vec2::new((content_w - 12.0).max(100.0), 1.0),
                                        egui::Sense::hover(),
                                    );
                                    ui.painter().line_segment(
                                        [sep.left_top(), sep.right_top()],
                                        Stroke::new(1.0_f32, item_border),
                                    );
                                }
                            }
                        });
                    ui.spacing_mut().scroll = saved_scroll_style;
                    ui.visuals_mut().widgets.inactive.fg_stroke = saved_fg_stroke;
                }
            });

        if let Some((sql, cid, cname, eng)) = favorite_from_row {
            st.favorite_sql = sql.clone();
            st.favorite_title = history_default_title(&sql);
            st.favorite_conn_id = cid;
            st.favorite_conn_name = cname;
            st.favorite_engine = eng;
            st.favorite_open = true;
        }
        if let Some(sel) = pending_clear_clicked {
            st.pending_clear = Some(sel);
        }
        if let Some(fid) = pending_remove_clicked {
            st.pending_remove_fav = Some(fid);
        }

        // Retention popover
        if st.retention_open {
            if let Some(anchor) = retention_anchor {
                let entries_val = st.draft_entries.trim().parse::<usize>().ok();
                let entries_ok = entries_val.is_some_and(|v| (1..=100_000).contains(&v));
                let days_val = if st.draft_days.trim().is_empty() {
                    None
                } else {
                    st.draft_days.trim().parse::<u32>().ok()
                };
                let days_ok = st.draft_days.trim().is_empty()
                    || days_val.is_some_and(|v| (1..=36_500).contains(&v));
                let draft_limit = entries_val.unwrap_or(self.history.retention_limit).clamp(1, 100_000);
                let draft_days = days_val.map(|d| d.clamp(1, 36_500));
                let dirty = draft_limit != self.history.retention_limit
                    || draft_days != self.history.retention_days;
                let enabled = dirty && entries_ok && days_ok;
                let screen = ui.ctx().screen_rect();
                let pop_w = 254.0_f32;
                let right = (anchor.right() + 9.0).min(screen.right() - 1.0);
                let left = (right - pop_w).max(screen.left() + 8.0);
                let top = anchor.bottom() + 15.0;
                let popup_fill = if dark { Color32::from_rgb(0x26, 0x2D, 0x2A) } else { Color32::WHITE };
                let area = egui::Area::new(egui::Id::new("query_history_retention_popup"))
                    .order(egui::Order::Foreground)
                    .fixed_pos(egui::pos2(left, top))
                    .show(ui.ctx(), |ui| {
                        egui::Frame::new()
                            .fill(popup_fill)
                            .stroke(Stroke::new(1.0_f32, pal.border))
                            .corner_radius(CornerRadius::same(8))
                            .shadow(egui::Shadow {
                                offset: [0, 4],
                                blur: 16,
                                spread: 0,
                                color: Color32::from_black_alpha(if dark { 90 } else { 28 }),
                            })
                            .inner_margin(Margin::same(12))
                            .show(ui, |ui| {
                                ui.set_width(230.0);
                                ui.spacing_mut().item_spacing.y = 10.0;
                                ui.label(
                                    RichText::new("历史保留设置")
                                        .size(14.0)
                                        .strong()
                                        .color(pal.text),
                                );
                                ui.allocate_ui_with_layout(
                                    Vec2::new(230.0, 24.0),
                                    egui::Layout::left_to_right(egui::Align::Center),
                                    |ui| {
                                        ui.set_width(230.0);
                                        ui.label(
                                            RichText::new("最大条数")
                                                .size(14.0)
                                                .color(pal.text),
                                        );
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                antd_input_sized(
                                                    ui,
                                                    &mut st.draft_entries,
                                                    "80",
                                                    96.0,
                                                    24.0,
                                                    12.0,
                                                    7.0,
                                                    false,
                                                    dark,
                                                );
                                            },
                                        );
                                    },
                                );
                                ui.allocate_ui_with_layout(
                                    Vec2::new(230.0, 24.0),
                                    egui::Layout::left_to_right(egui::Align::Center),
                                    |ui| {
                                        ui.set_width(230.0);
                                        ui.label(
                                            RichText::new("保留天数")
                                                .size(14.0)
                                                .color(pal.text),
                                        );
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                antd_input_sized(
                                                    ui,
                                                    &mut st.draft_days,
                                                    "不限",
                                                    96.0,
                                                    24.0,
                                                    12.0,
                                                    7.0,
                                                    false,
                                                    dark,
                                                );
                                            },
                                        );
                                    },
                                );
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(
                                            "留空不限天数。应用后会删除超出范围的历史记录，收藏会保留。",
                                        )
                                        .size(12.0)
                                        .color(pal.text_muted),
                                    )
                                    .wrap(),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ai_action_button(
                                            ui,
                                            None,
                                            "应用",
                                            true,
                                            false,
                                            !enabled,
                                            24.0,
                                            12.0,
                                            dark,
                                        )
                                        .on_hover_text("应用保留设置并清理超出范围的历史记录")
                                        .clicked()
                                            && enabled
                                        {
                                            apply_retention = Some((draft_limit, draft_days));
                                        }
                                    },
                                );
                            });
                    });
                let pop_rect = area.response.rect;
                // Popover caret pointing up near the right edge (subtle white bump like AntD)
                let caret_x = (pop_rect.right() - 22.0)
                    .clamp(pop_rect.left() + 14.0, pop_rect.right() - 14.0);
                let arrow_layer = ui.ctx().layer_painter(egui::LayerId::new(
                    egui::Order::Foreground,
                    egui::Id::new("query_history_retention_arrow"),
                ));
                arrow_layer.add(egui::Shape::convex_polygon(
                    vec![
                        egui::pos2(caret_x - 4.2, pop_rect.top() + 1.0),
                        egui::pos2(caret_x + 4.2, pop_rect.top() + 1.0),
                        egui::pos2(caret_x, pop_rect.top() - 5.0),
                    ],
                    popup_fill,
                    Stroke::NONE,
                ));
                if !retention_clicked && ui.input(|i| i.pointer.any_pressed()) {
                    if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
                        if !pop_rect.contains(pos) && !anchor.contains(pos) {
                            st.retention_open = false;
                        }
                    }
                }
            }
        }

        if let Some((limit, days)) = apply_retention {
            let mut next = self.history.clone();
            next.retention_limit = limit;
            next.retention_days = days;
            if let Some(d) = days {
                let cutoff = Utc::now() - chrono::Duration::days(d as i64);
                next.entries.retain(|e| e.executed_at >= cutoff);
            }
            if next.entries.len() > limit {
                let excess = next.entries.len() - limit;
                next.entries.drain(0..excess);
            }
            match self.store.save_history(&next) {
                Ok(()) => {
                    self.history = next;
                    st.draft_entries = limit.to_string();
                    st.draft_days = days.map(|d| d.to_string()).unwrap_or_default();
                    self.push_toast(ToastKind::Success, "保留设置已更新。");
                }
                Err(_) => {
                    self.push_toast(ToastKind::Error, "无法更新保留设置。");
                }
            }
        }

        // Favorite modal
        if st.favorite_open {
            let mut edit_title = st.favorite_title.clone();
            let (closed, do_save) = history_favorite_modal(ui.ctx(), dark, &mut edit_title);
            if closed {
                st.favorite_open = false;
            } else if do_save {
                let name: String = edit_title.trim().chars().take(120).collect();
                st.favorite_title = edit_title.clone();
                if !name.is_empty() {
                    let fav = QueryFavorite {
                        id: Uuid::new_v4().to_string(),
                        name,
                        sql: st.favorite_sql.clone(),
                        connection_id: st.favorite_conn_id.clone(),
                        connection_name: st.favorite_conn_name.clone(),
                        engine: st.favorite_engine.clone(),
                        tags: Vec::new(),
                        updated_at: Utc::now(),
                    };
                    let mut next = self.history.clone();
                    next.favorites.insert(0, fav);
                    next.favorites.truncate(20);
                    match self.store.save_history(&next) {
                        Ok(()) => {
                            self.history = next;
                            st.favorite_open = false;
                            self.push_toast(ToastKind::Success, "查询已收藏。");
                        }
                        Err(_) => {
                            self.push_toast(ToastKind::Error, "查询收藏保存失败。");
                        }
                    }
                }
            } else {
                st.favorite_title = edit_title;
            }
        }

        // Clear history confirmation (AntD Popconfirm anchored to the 清空 button)
        if let Some(sel) = st.pending_clear.clone() {
            let is_all = sel == "all";
            let confirm_title = if is_all {
                "清空全部查询历史？"
            } else {
                "清空该连接的查询历史？"
            };
            match history_popconfirm(
                ui.ctx(),
                "query_history_clear_confirm",
                clear_anchor,
                200.0,
                confirm_title,
                Some("收藏的查询不会受影响。"),
                "清空",
                dark,
            ) {
                Some(false) => {
                    st.pending_clear = None;
                }
                Some(true) => {
                    let mut next = self.history.clone();
                    if is_all {
                        next.entries.clear();
                    } else {
                        next.entries.retain(|e| e.connection_id != sel);
                    }
                    match self.store.save_history(&next) {
                        Ok(()) => {
                            self.history = next;
                            self.push_toast(
                                ToastKind::Success,
                                if is_all {
                                    "查询历史已清空。"
                                } else {
                                    "该连接的查询历史已清空。"
                                },
                            );
                        }
                        Err(_) => {
                            self.push_toast(ToastKind::Error, "无法清理查询历史。");
                        }
                    }
                    st.pending_clear = None;
                }
                None => {}
            }
        }

        // Remove favorite confirmation (AntD Popconfirm anchored to the row 移除 button)
        if let Some(fid) = st.pending_remove_fav.clone() {
            match history_popconfirm(
                ui.ctx(),
                "query_history_remove_fav_confirm",
                remove_anchor,
                177.0,
                "移除这个收藏？",
                None,
                "移除",
                dark,
            ) {
                Some(false) => {
                    st.pending_remove_fav = None;
                }
                Some(true) => {
                    let mut next = self.history.clone();
                    next.favorites.retain(|f| f.id != fid);
                    match self.store.save_history(&next) {
                        Ok(()) => {
                            self.history = next;
                        }
                        Err(_) => {
                            self.push_toast(ToastKind::Error, "无法移除查询收藏。");
                        }
                    }
                    st.pending_remove_fav = None;
                }
                None => {}
            }
        }

        // Restore query to current tab (and its connection context)
        if let Some((sql, conn_id)) = restoration {
            close_now = true;
            let mut missing_conn = false;
            if let Some(cid) = conn_id {
                if self.connections.iter().any(|c| c.id == cid) {
                    if let Some(tab) = self.tabs.get_mut(self.active_tab_idx) {
                        tab.sql = sql;
                        tab.conn_id = Some(cid);
                        tab.db_override = None;
                        tab.schema.clear();
                        tab.result = None;
                        tab.results.clear();
                        tab.active_result_idx = 0;
                        tab.error = None;
                    }
                    self.workspace = WorkspaceMode::SqlEditor;
                    self.restore_active_tab_context();
                } else {
                    if let Some(tab) = self.tabs.get_mut(self.active_tab_idx) {
                        tab.sql = sql;
                        tab.result = None;
                        tab.results.clear();
                        tab.error = None;
                    }
                    self.workspace = WorkspaceMode::SqlEditor;
                    missing_conn = true;
                }
            } else {
                if let Some(tab) = self.tabs.get_mut(self.active_tab_idx) {
                    tab.sql = sql;
                    tab.result = None;
                    tab.results.clear();
                    tab.error = None;
                }
                self.workspace = WorkspaceMode::SqlEditor;
            }
            if missing_conn {
                self.push_toast(
                    ToastKind::Info,
                    "原连接已不存在；SQL 已载入，请选择其他数据库连接后再执行。",
                );
            }
        }

        ui.ctx().data_mut(|d| d.insert_temp(state_id, st));
        close_now
    }

    fn render_right_drawer(&mut self, ctx: &egui::Context) {
        if self.drawer == RightDrawer::None {
            return;
        }
        // GIS AI Assistant renders as a draggable floating window with maximize/restore.
        if self.drawer == RightDrawer::GisAgent {
            self.render_gis_agent_window(ctx);
            return;
        }
        let full_w = ctx.screen_rect().width().max(800.0);
        let sp_w = if self.spatial_preview_maximized { full_w } else { 1120.0_f32.min(full_w - 24.0) };
        let ai_header_subtitle = match self.active_profile() {
            Some(p) => {
                let db = self
                    .effective_profile()
                    .and_then(|e| e.database)
                    .unwrap_or_default();
                if db.trim().is_empty() {
                    format!("{} · {}", p.name, engine_slug(p.engine))
                } else {
                    format!("{} / {} · {}", p.name, db, engine_slug(p.engine))
                }
            }
            None => "未选择连接 · SQL".to_string(),
        };
        let (title, subtitle, icon, def_w) = match self.drawer {
            RightDrawer::Backup => ("备份 / 恢复", "导出 Schema/数据 SQL 备份或从备份恢复", Icon::Archive, 640.0),
            RightDrawer::DataSync => ("数据同步", "行级分页类型感知跨库数据传输", Icon::DataSync, 820.0),
            RightDrawer::SchemaSync => ("结构同步", "比对源/目标库表结构并生成 DDL", Icon::SchemaSync, 860.0),
            RightDrawer::TableDesigner => ("表设计器", "可视化设计列定义、索引、外键与 DDL", Icon::TableDesign, 920.0),
            RightDrawer::Automation => ("自动化调度", "定时 SQL 任务与执行状态", Icon::Clock, 840.0),
            RightDrawer::BiCharts => ("BI 图表 / 仪表盘", "从查询结果设计图表，保存到仪表盘后可随时刷新查看", Icon::BarChart, 1040.0),
            RightDrawer::AiAssistant => ("AI SQL Assistant", ai_header_subtitle.as_str(), Icon::Bot, 500.0),
            RightDrawer::QueryHistory => ("查询历史与收藏", "", Icon::History, 560.0),
            RightDrawer::IndexDiagnostic => ("空间索引诊断", "只读检查表空间索引状态，不会修改数据库", Icon::ScanSearch, 680.0),
            RightDrawer::LayerHealth => ("图层体检", "检查矢量图层驱动、CRS、要素数、边界范围与无效几何", Icon::Layers, 720.0),
            RightDrawer::SpatialPreview => ("空间结果预览", "原始几何渲染 · 测量 · 导出 GeoJSON · 全屏查看", Icon::Map, sp_w),
            RightDrawer::MongoAi => ("Mongo AI 助手", "自然语言生成 MongoDB Filter / Aggregate Pipeline / 2dsphere 查询", Icon::Sparkles, 480.0),
            RightDrawer::MongoIndexes => ("MongoDB 索引", "查看集合索引并创建 2dsphere 空间索引", Icon::Layers, 380.0),
            RightDrawer::GisAgent => ("GIS AI 助手", "", Icon::Sparkles, 480.0),
            RightDrawer::None => ("", "", Icon::Database, 400.0),
        };
        let drawer_kind = self.drawer;
        let dark = self.dark_mode;
        let pal = AntPalette::for_theme(dark);
        let mut close_now = false;
        let mut open_ai_settings = false;
        let mut repick_layer_health = false;
        let mut rebuild_spatial = false;
        let mut open_gis_agent_from_spatial = false;
        let mut send_sql_to_editor: Option<(String, String)> = None;
        let active_conn_name = self.active_profile().map(|p| p.name.clone()).unwrap_or_else(|| "未选择连接".into());
        let active_engine = self.active_profile().map(|p| p.engine).unwrap_or(DatabaseEngine::Postgres);
        let active_db = self.active_profile().and_then(|p| p.database.clone()).unwrap_or_else(|| "main".into());
        let active_schema = self.current_schema();
        let schema_list: Vec<String> = if self.schemas.is_empty() {
            vec![active_schema.clone()]
        } else {
            self.schemas.clone()
        };
        let table_names: Vec<String> = self.tables.iter().map(|t| t.name.clone()).collect();
        let conn_names: Vec<(String, String)> = self
            .connections
            .iter()
            .map(|c| (c.id.clone(), format!("{} · {}", c.name, c.engine.display_name())))
            .collect();

        // Docked right drawer starting below menu bar (~24px) — matches desktop baseline
        let top_offset = 24.0;
        let show_model_btn = drawer_kind == RightDrawer::AiAssistant;
        let show_history_fav_btn = drawer_kind == RightDrawer::QueryHistory;
        let can_fav_current = self.active_profile().is_some()
            && self
                .tabs
                .get(self.active_tab_idx)
                .map(|t| !t.sql.trim().is_empty())
                .unwrap_or(false);
        let header_model_settings_clicked = std::cell::Cell::new(false);
        let header_history_fav_clicked = std::cell::Cell::new(false);
        let header_tool_color = if dark { pal.text } else { Color32::from_rgb(0x23, 0x29, 0x25) };
        let header_icon = if show_history_fav_btn { None } else { Some(icon) };
        let header_subtitle = if show_history_fav_btn { None } else { Some(subtitle) };
        let closed = antd_drawer_show(
            ctx,
            "right_tool_drawer",
            def_w,
            top_offset,
            header_icon,
            title,
            header_subtitle,
            dark,
            drawer_kind == RightDrawer::AiAssistant,
            show_history_fav_btn,
            if show_model_btn || show_history_fav_btn {
                Some(|ui: &mut egui::Ui| {
                    if show_model_btn {
                        if tool_btn(ui, Icon::Sliders, Some("模型设置"), header_tool_color, false)
                            .on_hover_text("配置 AI 模型与隐私设置")
                            .clicked()
                        {
                            header_model_settings_clicked.set(true);
                        }
                    } else if show_history_fav_btn {
                        if ai_action_button(
                            ui,
                            Some(Icon::Star),
                            "收藏当前 SQL",
                            false,
                            false,
                            !can_fav_current,
                            26.0,
                            12.0,
                            dark,
                        )
                        .on_hover_text(if can_fav_current {
                            "将当前 SQL 保存为收藏"
                        } else {
                            "当前没有可收藏的 SQL"
                        })
                        .clicked()
                        {
                            header_history_fav_clicked.set(true);
                        }
                    }
                })
            } else {
                None
            },
            |ui| {
                let cw = ui.available_width();
                let ctx_id = egui::Id::new("drawer_state");
                match drawer_kind {
                    RightDrawer::LayerHealth => {
                        ui.horizontal(|ui| {
                            if antd_button(ui, "选择矢量文件体检", Some(Icon::FolderOpen), BtnKind::Primary, dark).clicked() {
                                repick_layer_health = true;
                            }
                            if !self.layer_health_path.is_empty() {
                                ui.label(RichText::new(&self.layer_health_path).monospace().size(11.0).color(pal.text_muted));
                            }
                        });
                        if let Some(err) = &self.layer_health_error {
                            antd_alert(ui, AlertKind::Warning, err, dark);
                        } else if let Some(info) = &self.layer_health_inspect {
                            let inv = self.layer_health_invalid.unwrap_or(0);
                            if inv == 0 {
                                antd_alert(ui, AlertKind::Info, &format!("体检通过 · 驱动：{} · 图层数：{} · 无效几何：0", info.driver_short_name, info.layers.len()), dark);
                            } else {
                                antd_alert(ui, AlertKind::Warning, &format!("检测到 {inv} 个无效几何要素 · 驱动：{} · 建议在 GIS 交换中勾选「修复无效几何」", info.driver_short_name), dark);
                            }
                            for layer in &info.layers {
                                egui::Frame::new()
                                    .fill(pal.surface)
                                    .stroke(Stroke::new(1.0_f32, pal.border))
                                    .corner_radius(CornerRadius::same(8))
                                    .inner_margin(Margin::same(12))
                                    .show(ui, |ui| {
                                        ui.set_width(cw - 26.0);
                                        ui.horizontal(|ui| {
                                            ui.label(RichText::new(&layer.name).strong().size(13.0));
                                            let fc_str = layer.feature_count.map(|n| n.to_string()).unwrap_or_else(|| "?".into());
                                            let gt_str = layer.geometry_type.as_deref().unwrap_or("Unknown");
                                            ui.label(RichText::new(format!("{fc_str} 要素 · {gt_str}")).size(11.5).color(pal.text_muted));
                                        });
                                        if let Some(crs) = &layer.crs {
                                            let preview: String = crs.chars().take(120).collect();
                                            ui.label(RichText::new(format!("CRS: {preview}")).monospace().size(10.5).color(pal.text_muted));
                                        } else {
                                            ui.colored_label(BRAND_WARN, RichText::new("CRS: 缺失（未定义坐标系）").size(11.0));
                                        }
                                        if let Some(ext) = &layer.extent {
                                            ui.label(RichText::new(format!("范围: [{:.6}, {:.6}] ~ [{:.6}, {:.6}]", ext.min_x, ext.min_y, ext.max_x, ext.max_y)).monospace().size(10.5).color(pal.text_muted));
                                        }
                                        if !layer.fields.is_empty() {
                                            ui.add_space(4.0);
                                            ui.label(RichText::new(format!("属性字段 ({})", layer.fields.len())).strong().size(11.5));
                                            egui::Grid::new(format!("lh_fields_{}", layer.name)).num_columns(2).spacing([24.0, 3.0]).show(ui, |ui| {
                                                for f in layer.fields.iter().take(40) {
                                                    ui.monospace(RichText::new(&f.name).size(11.0));
                                                    ui.label(RichText::new(&f.field_type).size(11.0).color(pal.text_muted));
                                                    ui.end_row();
                                                }
                                            });
                                        }
                                    });
                            }
                        } else if !self.layer_health_path.is_empty() {
                            antd_empty_state(ui, "正在分析图层元数据与几何有效性...", 180.0, dark);
                        } else {
                            antd_empty_state(ui, "点击上方「选择矢量文件体检」检查 GPKG / SHP / GeoJSON / TAB 等图层健康状态", 200.0, dark);
                        }
                    }
                    RightDrawer::IndexDiagnostic => {
                        let mut diag_tbl = ui.ctx().data_mut(|d| d.get_temp_mut_or_default::<String>(ctx_id.with("idx_tbl")).clone());
                        antd_alert(ui, AlertKind::Info, "只读诊断：检查空间列是否已建立 GiST/R-Tree/Spatial 索引，不会修改任何表或数据。", dark);
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                antd_field_label(ui, "Schema", false, dark);
                                antd_select(ui, "idx_diag_schema", &active_schema, (cw - 12.0) * 0.45, dark, |ui| {
                                    for sc in &schema_list {
                                        if ui.selectable_label(*sc == active_schema, sc).clicked() {
                                            self.active_schema = sc.clone();
                                            self.refresh_tables();
                                        }
                                    }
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
                            if diag_tbl.is_empty() {
                                self.status_text = "请先选择需要诊断的表".into();
                            } else if let Some(profile) = self.active_profile().cloned() {
                                let sql = sql_drafts::build_spatial_index_diagnostic_sql(profile.engine, &active_schema, &diag_tbl);
                                if sql.is_empty() {
                                    self.index_diag_error = Some("当前引擎暂不支持 SQL 索引诊断".into());
                                } else {
                                    self.index_diag_result = None;
                                    self.index_diag_error = None;
                                    self.status_text = format!("正在诊断 {active_schema}.{diag_tbl} 的索引...");
                                    let tx = self.tx.clone();
                                    self.rt.spawn(async move {
                                        let res = db_core::execute_query(&profile, &sql, 200).await.map_err(|e| e.to_string());
                                        let _ = tx.send(BgEvent::IndexDiagDone(res));
                                    });
                                }
                            }
                        }
                        if let Some(err) = &self.index_diag_error {
                            antd_alert(ui, AlertKind::Warning, err, dark);
                        } else if let Some(qr) = &self.index_diag_result {
                            let has_spatial = qr.rows.iter().any(|r| {
                                r.values().any(|v| {
                                    let s = v.to_string().to_ascii_lowercase();
                                    s.contains("gist") || s.contains("spgist") || s.contains("spatial") || s.contains("rtree")
                                })
                            });
                            if has_spatial {
                                antd_alert(ui, AlertKind::Info, &format!("已检测到空间索引（共 {} 条索引）", qr.rows.len()), dark);
                            } else {
                                antd_alert(ui, AlertKind::Warning, &format!("共检测到 {} 条索引，未发现 GiST / Spatial / R-Tree 空间索引", qr.rows.len()), dark);
                            }
                            if qr.rows.is_empty() {
                                antd_empty_state(ui, "该表当前没有任何索引", 140.0, dark);
                            } else {
                                ScrollArea::vertical().id_salt("idx_diag_rows").max_height(360.0).show(ui, |ui| {
                                    for row in &qr.rows {
                                        ui.group(|ui| {
                                            for col in &qr.columns {
                                                let v = sql_drafts::format_cell_text(row.get(col));
                                                ui.horizontal_wrapped(|ui| {
                                                    ui.label(RichText::new(format!("{col}:")).strong().size(11.0));
                                                    ui.monospace(RichText::new(v).size(11.0));
                                                });
                                            }
                                        });
                                    }
                                });
                            }
                        } else {
                            antd_empty_state(ui, "选择表并点击「开始只读诊断」查看结果", 180.0, dark);
                        }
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
                                for sc in &schema_list {
                                    if ui.selectable_label(*sc == active_schema, sc).clicked() {
                                        self.active_schema = sc.clone();
                                        self.refresh_tables();
                                    }
                                }
                            });
                            ui.end_row();
                        });

                        antd_underline_tabs(ui, &["创建备份", "从备份恢复"], &mut btab, dark);

                        if btab == 0 {
                            antd_checkbox(ui, &mut self.backup_include_data, "包含表数据（生成 INSERT 语句）", dark);
                            ui.horizontal(|ui| {
                                if antd_button(ui, "选择路径并备份", Some(Icon::Download), BtnKind::Primary, dark).clicked() {
                                    if let Some(profile) = self.active_profile().cloned() {
                                        if table_names.is_empty() {
                                            self.push_toast(ToastKind::Warning, "当前 Schema 没有可备份的表");
                                        } else if let Some(out) = rfd::FileDialog::new()
                                            .add_filter("SQL", &["sql"])
                                            .set_file_name(format!("{}-backup.sql", active_schema))
                                            .save_file()
                                        {
                                            let tx = self.tx.clone();
                                            let tables = table_names.clone();
                                            let schema = active_schema.clone();
                                            let include_data = self.backup_include_data;
                                            self.export_busy = true;
                                            self.status_text = format!("正在备份 {} 张表（Schema：{}）...", tables.len(), schema);
                                            self.rt.spawn(async move {
                                                let res = db_core::backup::backup_tables_to_file(&profile, &schema, &tables, include_data, &out)
                                                    .await
                                                    .map(|(t, r)| format!("已备份 {t} 张表 / {r} 行 SQL 至 {}", out.display()))
                                                    .map_err(|e| format!("备份失败：{e}"));
                                                let _ = tx.send(BgEvent::ExportDone(res));
                                            });
                                        }
                                    }
                                }
                            });
                            ui.label(RichText::new(format!("将备份当前 Schema（{} 张表）的建表语句、主键/外键{}；恢复时按脚本逐条执行。", table_names.len(), if self.backup_include_data { "与数据 INSERT" } else { "" })).size(11.5).color(pal.text_muted));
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
                            ui.horizontal(|ui| {
                                if antd_button(ui, "载入 SQL 编辑器核对", Some(Icon::Code), BtnKind::Default, dark).clicked() && can_restore {
                                    match std::fs::read_to_string(restore_path.trim()) {
                                        Ok(content) => {
                                            send_sql_to_editor = Some(("恢复脚本".into(), content));
                                            close_now = true;
                                        }
                                        Err(e) => self.status_text = format!("读取备份文件失败：{e}"),
                                    }
                                }
                                if antd_button(ui, "恢复到当前连接", Some(Icon::Upload), if can_restore { BtnKind::Primary } else { BtnKind::Default }, dark).clicked() && can_restore {
                                    if let Some(profile) = self.active_profile().cloned() {
                                        let restore_schema = self.current_schema();
                                        match std::fs::read_to_string(restore_path.trim()) {
                                            Ok(sql_content) => {
                                                let tx = self.tx.clone();
                                                self.status_text = format!("正在恢复 {restore_path} 至 {active_conn_name}...");
                                                self.rt.spawn(async move {
                                                    let res = db_core::backup::restore_backup_script(&profile, &restore_schema, &sql_content)
                                                        .await
                                                        .map(|n| format!("备份恢复完成：执行 {n} 条语句"))
                                                        .map_err(|e| format!("备份恢复失败：{e}"));
                                                    let _ = tx.send(BgEvent::DdlExecDone(res));
                                                });
                                            }
                                            Err(e) => self.status_text = format!("读取备份文件失败：{e}"),
                                        }
                                    }
                                }
                            });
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
                                    for sc in &schema_list {
                                        if ui.selectable_label(*sc == active_schema, sc).clicked() {
                                            self.active_schema = sc.clone();
                                        }
                                    }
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
                                antd_input(ui, &mut self.diff_dst_schema, "目标 Schema（PG 默认 public / MySQL 为库名）", half, false, dark);
                            });
                        });
                        ui.horizontal(|ui| {
                            antd_checkbox(ui, &mut include_drop, "包含删除操作（高风险）", dark);
                            ui.add_space(12.0);
                            if antd_button(ui, "预览差异", Some(Icon::Refresh), BtnKind::Default, dark).clicked() {
                                let src_profile = self.effective_profile();
                                let dst_profile = self.connections.iter().find(|c| c.id == dst_conn).cloned();
                                if let (Some(src_profile), Some(dst_profile)) = (src_profile, dst_profile) {
                                    let src_schema = self.current_schema();
                                    let dst_schema_raw = self.diff_dst_schema.trim().to_string();
                                    let dst_schema = if dst_schema_raw.is_empty() { Self::default_schema(&dst_profile) } else { dst_schema_raw };
                                    let tx = self.tx.clone();
                                    self.diff_result_text.clear();
                                    self.diff_apply_sql.clear();
                                    self.status_text = "正在读取源/目标 Schema 并计算结构差异...".into();
                                    self.rt.spawn(async move {
                                        let res: Result<(String, String), String> = async {
                                            let src = db_core::schema_diff::capture_schema_snapshot(&src_profile, &src_schema)
                                                .await.map_err(|e| format!("读取源结构失败：{e}"))?;
                                            let dst = db_core::schema_diff::capture_schema_snapshot(&dst_profile, &dst_schema)
                                                .await.map_err(|e| format!("读取目标结构失败：{e}"))?;
                                            let diffs = db_core::schema_diff::diff_tables_with_drops(dst_profile.engine, &src, &dst, include_drop);
                                            if diffs.is_empty() {
                                                return Ok(("-- 源与目标结构一致，无差异".into(), String::new()));
                                            }
                                            let display = diffs.iter().map(|d| format!("-- {}\n{}", d.detail, d.ddl)).collect::<Vec<_>>().join("\n\n");
                                            let ddl = diffs.iter().map(|d| d.ddl.clone()).collect::<Vec<_>>().join("\n");
                                            Ok((display, ddl))
                                        }.await;
                                        let _ = tx.send(BgEvent::SchemaDiffDone(res));
                                    });
                                } else {
                                    self.push_toast(ToastKind::Warning, "请选择有效的源连接与目标连接");
                                }
                            }
                        });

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
                            let has_ddl = !self.diff_apply_sql.trim().is_empty();
                            if antd_button(ui, "发送到 SQL 编辑器", Some(Icon::Code), if has_diff { BtnKind::Primary } else { BtnKind::Default }, dark).clicked() && has_diff {
                                send_sql_to_editor = Some(("结构同步 DDL".into(), self.diff_result_text.clone()));
                                close_now = true;
                            }
                            if antd_button(ui, "应用到目标", Some(Icon::Play), if has_ddl { BtnKind::Primary } else { BtnKind::Default }, dark).clicked() && has_ddl {
                                if let Some(dst_profile) = self.connections.iter().find(|c| c.id == dst_conn).cloned() {
                                    let dst_schema_raw = self.diff_dst_schema.trim().to_string();
                                    let dst_schema = if dst_schema_raw.is_empty() { Self::default_schema(&dst_profile) } else { dst_schema_raw };
                                    let ddl = self.diff_apply_sql.clone();
                                    let tx = self.tx.clone();
                                    self.gis_transfer_busy = true;
                                    self.status_text = format!("正在应用结构同步到 {}...", dst_schema);
                                    self.rt.spawn(async move {
                                        let res = db_core::backup::restore_backup_script(&dst_profile, &dst_schema, &ddl)
                                            .await
                                            .map(|n| format!("结构同步已应用：{n} 条 DDL"))
                                            .map_err(|e| format!("结构同步失败：{e}"));
                                        let _ = tx.send(BgEvent::DdlExecDone(res));
                                    });
                                }
                            }
                            ui.add_space(10.0);
                            ui.label(RichText::new(if include_drop { "已包含删除操作，高风险，请逐条核对。" } else { "请逐条核对 SQL；删除类操作需勾选高风险选项。" }).size(11.5).color(pal.text_muted));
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
                                    for sc in &schema_list {
                                        if ui.selectable_label(*sc == active_schema, sc).clicked() {
                                            self.active_schema = sc.clone();
                                        }
                                    }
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
                            if antd_button(ui, "预览差异", Some(Icon::Refresh), BtnKind::Default, dark).clicked() && !src_tbl.is_empty() && !dst_tbl.trim().is_empty() {
                                let src_profile = self.effective_profile();
                                let dst_profile = self.connections.iter().find(|c| c.id == dst_conn).cloned();
                                if let (Some(src_profile), Some(dst_profile)) = (src_profile, dst_profile) {
                                    let src_schema = self.current_schema();
                                    let src_schema_q = if src_schema.is_empty() { Self::default_schema(&src_profile) } else { src_schema };
                                    let src_table = src_tbl.clone();
                                    let dst_spec = dst_tbl.trim().to_string();
                                    let (dst_schema_opt, dst_table) = gis_exchange::split_qualified_name(&dst_spec);
                                    let dst_schema = dst_schema_opt.unwrap_or_else(|| Self::default_schema(&dst_profile));
                                    let tx = self.tx.clone();
                                    self.status_text = "正在统计源/目标表行数...".into();
                                    self.rt.spawn(async move {
                                        let src_sql = gis_exchange::count_rows_sql(src_profile.engine, &src_schema_q, &src_table);
                                        let dst_sql = gis_exchange::count_rows_sql(dst_profile.engine, &dst_schema, &dst_table);
                                        let src_n = db_core::execute_query(&src_profile, &src_sql, 1).await.ok()
                                            .and_then(|qr| qr.rows.first().and_then(|r| json_i64(r.get("n"))));
                                        let dst_n = db_core::execute_query(&dst_profile, &dst_sql, 1).await.ok()
                                            .and_then(|qr| qr.rows.first().and_then(|r| json_i64(r.get("n"))));
                                        let res = Ok(format!(
                                            "数据同步预览：源表 {} 行 -> 目标表 {} 行",
                                            src_n.map(|n| n.to_string()).unwrap_or_else(|| "?".into()),
                                            dst_n.map(|n| n.to_string()).unwrap_or_else(|| "0（表不存在将新建）".into())
                                        ));
                                        let _ = tx.send(BgEvent::GisOpDone(res));
                                    });
                                }
                            }
                        });
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("批大小").size(12.0));
                            ui.add(egui::DragValue::new(&mut self.sync_batch_size).range(1..=5000));
                            ui.add_space(10.0);
                            let can_load = !src_tbl.is_empty() && !dst_tbl.trim().is_empty();
                            if antd_button(ui, "加载字段映射", Some(Icon::Refresh), BtnKind::Default, dark).clicked() && can_load {
                                let src_profile = self.effective_profile();
                                let dst_profile = self.connections.iter().find(|c| c.id == dst_conn).cloned();
                                if let (Some(src_profile), Some(dst_profile)) = (src_profile, dst_profile) {
                                    let src_schema = self.current_schema();
                                    let src_schema_q = if src_schema.is_empty() { Self::default_schema(&src_profile) } else { src_schema };
                                    let src_table = src_tbl.clone();
                                    let dst_spec = dst_tbl.trim().to_string();
                                    let (dst_schema_opt, dst_table) = gis_exchange::split_qualified_name(&dst_spec);
                                    let dst_schema = dst_schema_opt.unwrap_or_else(|| Self::default_schema(&dst_profile));
                                    let pair_key = format!(
                                        "{}:{}:{}|{}",
                                        self.active_conn_id.clone().unwrap_or_default(),
                                        src_schema_q,
                                        src_table,
                                        dst_spec
                                    );
                                    self.sync_mapping_key = pair_key.clone();
                                    self.sync_mappings.clear();
                                    self.sync_progress = Some("正在加载源/目标字段映射…".into());
                                    self.sync_mapping_loading = true;
                                    let tx = self.tx.clone();
                                    self.rt.spawn(async move {
                                        let res = async {
                                            let src_cols = db_core::list_columns(&src_profile, &src_schema_q, &src_table)
                                                .await
                                                .map_err(|e| format!("读取源表字段失败：{e}"))?;
                                            let dst_cols = db_core::list_columns(&dst_profile, &dst_schema, &dst_table)
                                                .await
                                                .unwrap_or_default();
                                            Ok::<_, String>((src_cols, dst_cols))
                                        }
                                        .await;
                                        let _ = tx.send(BgEvent::SyncMappingLoaded { pair_key, result: res });
                                    });
                                } else {
                                    self.push_toast(ToastKind::Warning, "请选择有效的源连接与目标连接");
                                }
                            }
                            if !self.sync_mappings.is_empty()
                                && antd_button(ui, "清空映射（按同名同步）", None, BtnKind::Ghost, dark).clicked()
                            {
                                self.sync_mappings.clear();
                                self.sync_progress = None;
                            }
                        });
                        if !self.sync_mappings.is_empty() {
                            ui.label(RichText::new("字段映射（取消勾选可跳过源列；可修改目标列名）").size(11.5).color(pal.text_muted));
                            ScrollArea::vertical().id_salt("ds_mapping_scroll").max_height(150.0).show(ui, |ui| {
                                for row in self.sync_mappings.iter_mut() {
                                    ui.horizontal(|ui| {
                                        antd_checkbox(ui, &mut row.enabled, &row.source, dark);
                                        ui.label(RichText::new("→").color(pal.text_muted));
                                        ui.add(egui::TextEdit::singleline(&mut row.target).desired_width(180.0));
                                    });
                                }
                            });
                        }
                        if let Some(prog) = &self.sync_progress {
                            ui.label(RichText::new(prog).size(11.5).color(pal.text_muted));
                        }
                        ui.horizontal(|ui| {
                            let ready = !src_tbl.is_empty() && !dst_tbl.trim().is_empty() && !self.gis_transfer_busy;
                            if antd_button(ui, if self.gis_transfer_busy { "正在同步..." } else { "开始同步" }, Some(Icon::Play), if ready { BtnKind::Primary } else { BtnKind::Default }, dark).clicked() && ready {
                                let src_profile = self.effective_profile();
                                let dst_profile = self.connections.iter().find(|c| c.id == dst_conn).cloned();
                                if let (Some(src_profile), Some(dst_profile)) = (src_profile, dst_profile) {
                                    let src_schema = self.current_schema();
                                    let src_table = src_tbl.clone();
                                    let dst_spec = dst_tbl.trim().to_string();
                                    let (dst_schema_opt, dst_table) = gis_exchange::split_qualified_name(&dst_spec);
                                    let dst_schema = dst_schema_opt.unwrap_or_else(|| Self::default_schema(&dst_profile));
                                    let replace = self.sync_mode_replace;
                                    let batch_size = self.sync_batch_size.clamp(1, 5000);
                                    let use_mappings = !self.sync_mappings.is_empty();
                                    let mappings: Vec<(String, String)> = self
                                        .sync_mappings
                                        .iter()
                                        .filter(|m| m.enabled && !m.target.trim().is_empty())
                                        .map(|m| (m.source.clone(), m.target.trim().to_string()))
                                        .collect();
                                    let tx = self.tx.clone();
                                    self.gis_transfer_busy = true;
                                    self.sync_progress = Some(format!("正在同步数据：{src_table} -> {dst_spec}..."));
                                    self.status_text = format!("正在同步数据：{src_table} -> {dst_spec}...");
                                    self.rt.spawn(async move {
                                        let progress_tx = tx.clone();
                                        let src_label = src_table.clone();
                                        let dst_label = dst_spec.clone();
                                        let map_ref = if use_mappings { Some(mappings.as_slice()) } else { None };
                                        let res = db_core::sync_table_with(
                                            &src_profile,
                                            &src_schema,
                                            &src_table,
                                            &dst_profile,
                                            &dst_schema,
                                            &dst_table,
                                            replace,
                                            batch_size,
                                            map_ref,
                                            move |total| {
                                                let _ = progress_tx.send(BgEvent::SyncProgress(format!(
                                                    "已同步 {total} 行：{src_label} -> {dst_label}"
                                                )));
                                            },
                                        )
                                        .await
                                        .map(|n| format!("数据同步完成：{n} 行 -> {dst_spec}（{}模式，批大小 {batch_size}）", if replace { "替换" } else { "追加" }))
                                        .map_err(|e| format!("数据同步失败：{e}"));
                                        let _ = tx.send(BgEvent::GisOpDone(res));
                                    });
                                } else {
                                    self.push_toast(ToastKind::Warning, "请选择源连接与目标连接");
                                }
                            }
                            ui.add_space(10.0);
                            ui.label(RichText::new("替换模式会先清空目标表；支持按字段映射同步，目标表不存在时自动创建。").size(11.5).color(pal.text_muted));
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
                                    for sc in &schema_list {
                                        if ui.selectable_label(*sc == active_schema, sc).clicked() {
                                            self.active_schema = sc.clone();
                                            self.refresh_tables();
                                        }
                                    }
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
                                if is_alter && !table_names.is_empty() {
                                    let sel_t = if self.designer_table_name.is_empty() { "选择已有表".to_string() } else { self.designer_table_name.clone() };
                                    let mut picked: Option<String> = None;
                                    antd_select(ui, "td_existing_tbl", &sel_t, half, dark, |ui| {
                                        for n in &table_names {
                                            if ui.selectable_label(self.designer_table_name == *n, n).clicked() {
                                                picked = Some(n.clone());
                                            }
                                        }
                                    });
                                    if let Some(t) = picked {
                                        self.designer_table_name = t.clone();
                                        self.designer_sync_on_load = true;
                                        self.load_columns(t);
                                    }
                                } else {
                                    antd_input(ui, &mut self.designer_table_name, "新表名", half, false, dark);
                                }
                            });
                        });
                        ui.label(RichText::new("字段").strong().size(12.5));
                        ui.horizontal(|ui| {
                            ui.add_sized([210.0, 20.0], egui::Label::new(RichText::new("字段名").strong().size(11.5)));
                            ui.add_sized([190.0, 20.0], egui::Label::new(RichText::new("类型").strong().size(11.5)));
                            ui.add_sized([170.0, 20.0], egui::Label::new(RichText::new("默认值").strong().size(11.5)));
                            ui.add_sized([54.0, 20.0], egui::Label::new(RichText::new("可空").strong().size(11.5)));
                            ui.add_sized([54.0, 20.0], egui::Label::new(RichText::new("主键").strong().size(11.5)));
                        });
                        let mut remove_idx: Option<usize> = None;
                        for (i, col) in self.designer_cols.iter_mut().enumerate() {
                            ui.horizontal(|ui| {
                                antd_input(ui, &mut col.name, "列名", 210.0, false, dark);
                                antd_input(ui, &mut col.data_type, "INTEGER", 190.0, false, dark);
                                antd_input(ui, &mut col.default_value, "默认值（可选）", 170.0, false, dark);
                                ui.add_space(12.0);
                                antd_checkbox(ui, &mut col.nullable, "", dark);
                                ui.add_space(36.0);
                                antd_checkbox(ui, &mut col.primary_key, "", dark);
                                ui.add_space(20.0);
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

                        // Indexes
                        ui.label(RichText::new("索引").strong().size(12.5));
                        let mut rm_idx_i: Option<usize> = None;
                        for (i, idx) in self.designer_indexes.iter_mut().enumerate() {
                            ui.horizontal(|ui| {
                                antd_input(ui, &mut idx.name, "索引名", 200.0, false, dark);
                                antd_input(ui, &mut idx.columns, "列名（逗号分隔）", 220.0, false, dark);
                                antd_checkbox(ui, &mut idx.unique, "唯一", dark);
                                if antd_trash_btn(ui, dark).on_hover_text("删除索引").clicked() {
                                    rm_idx_i = Some(i);
                                }
                            });
                        }
                        if let Some(i) = rm_idx_i {
                            self.designer_indexes.remove(i);
                        }
                        if antd_button(ui, "添加索引", Some(Icon::Plus), BtnKind::Default, dark).clicked() {
                            let n = self.designer_indexes.len() + 1;
                            self.designer_indexes.push(DesignerIndex {
                                name: format!("idx_{}_{n}", self.designer_table_name.trim()),
                                columns: "id".into(),
                                unique: false,
                            });
                        }

                        // Foreign Keys
                        ui.label(RichText::new("外键").strong().size(12.5));
                        let mut rm_fk_i: Option<usize> = None;
                        for (i, fk) in self.designer_fks.iter_mut().enumerate() {
                            ui.horizontal(|ui| {
                                antd_input(ui, &mut fk.name, "外键名", 160.0, false, dark);
                                antd_input(ui, &mut fk.column, "本表列", 120.0, false, dark);
                                antd_input(ui, &mut fk.ref_table, "关联表", 140.0, false, dark);
                                antd_input(ui, &mut fk.ref_column, "关联列", 120.0, false, dark);
                                if antd_trash_btn(ui, dark).on_hover_text("删除外键").clicked() {
                                    rm_fk_i = Some(i);
                                }
                            });
                        }
                        if let Some(i) = rm_fk_i {
                            self.designer_fks.remove(i);
                        }
                        if antd_button(ui, "添加外键", Some(Icon::Plus), BtnKind::Default, dark).clicked() {
                            let n = self.designer_fks.len() + 1;
                            self.designer_fks.push(DesignerFk {
                                name: format!("fk_{}_{n}", self.designer_table_name.trim()),
                                column: "parent_id".into(),
                                ref_table: "parent_table".into(),
                                ref_column: "id".into(),
                            });
                        }

                        ui.horizontal(|ui| {
                            if antd_button(ui, "预览 DDL", Some(Icon::Refresh), BtnKind::Default, dark).clicked() {
                                let tname = if self.designer_table_name.trim().is_empty() { "new_table" } else { self.designer_table_name.trim() };
                                let q_tbl = sql_drafts::quote_qualified(active_engine, &active_schema, tname);
                                let mut stmts: Vec<String> = Vec::new();
                                if !is_alter {
                                    let mut defs: Vec<String> = self.designer_cols.iter().map(|c| {
                                        let pk = if c.primary_key { " PRIMARY KEY" } else { "" };
                                        let nn = if !c.nullable && !c.primary_key { " NOT NULL" } else { "" };
                                        let df = if c.default_value.trim().is_empty() { String::new() } else { format!(" DEFAULT {}", c.default_value.trim()) };
                                        format!("  {} {}{}{}{}", sql_drafts::quote_ident(active_engine, &c.name), c.data_type, nn, pk, df)
                                    }).collect();
                                    for fk in &self.designer_fks {
                                        if !fk.column.trim().is_empty() && !fk.ref_table.trim().is_empty() {
                                            defs.push(format!(
                                                "  CONSTRAINT {} FOREIGN KEY ({}) REFERENCES {} ({})",
                                                sql_drafts::quote_ident(active_engine, &fk.name),
                                                sql_drafts::quote_ident(active_engine, &fk.column),
                                                sql_drafts::quote_qualified(active_engine, &active_schema, &fk.ref_table),
                                                sql_drafts::quote_ident(active_engine, &fk.ref_column),
                                            ));
                                        }
                                    }
                                    stmts.push(format!("CREATE TABLE {q_tbl} (\n{}\n);", defs.join(",\n")));
                                } else {
                                    for c in &self.designer_cols {
                                        let exists = self.selected_columns.iter().any(|sc| sc.name == c.name);
                                        if !exists && !c.name.trim().is_empty() {
                                            let nn = if !c.nullable { " NOT NULL" } else { "" };
                                            let df = if c.default_value.trim().is_empty() { String::new() } else { format!(" DEFAULT {}", c.default_value.trim()) };
                                            stmts.push(format!("ALTER TABLE {q_tbl} ADD COLUMN {} {}{}{};", sql_drafts::quote_ident(active_engine, &c.name), c.data_type, nn, df));
                                        }
                                    }
                                    for fk in &self.designer_fks {
                                        if !fk.column.trim().is_empty() && !fk.ref_table.trim().is_empty() {
                                            stmts.push(format!(
                                                "ALTER TABLE {q_tbl} ADD CONSTRAINT {} FOREIGN KEY ({}) REFERENCES {} ({});",
                                                sql_drafts::quote_ident(active_engine, &fk.name),
                                                sql_drafts::quote_ident(active_engine, &fk.column),
                                                sql_drafts::quote_qualified(active_engine, &active_schema, &fk.ref_table),
                                                sql_drafts::quote_ident(active_engine, &fk.ref_column),
                                            ));
                                        }
                                    }
                                }
                                for idx in &self.designer_indexes {
                                    if !idx.name.trim().is_empty() && !idx.columns.trim().is_empty() {
                                        let uq = if idx.unique { "UNIQUE " } else { "" };
                                        let cols_q = idx.columns.split(',').map(|s| sql_drafts::quote_ident(active_engine, s.trim())).collect::<Vec<_>>().join(", ");
                                        stmts.push(format!("CREATE {uq}INDEX {} ON {q_tbl} ({cols_q});", sql_drafts::quote_ident(active_engine, &idx.name)));
                                    }
                                }
                                self.designer_ddl = if stmts.is_empty() {
                                    "-- 未检测到需要生成的新增 DDL".into()
                                } else {
                                    stmts.join("\n\n")
                                };
                            }
                            if antd_button(ui, "载入 SQL 编辑器", Some(Icon::Code), BtnKind::Default, dark).clicked() && !self.designer_ddl.trim().is_empty() {
                                send_sql_to_editor = Some((format!("DDL {}", self.designer_table_name), self.designer_ddl.clone()));
                                close_now = true;
                            }
                            if antd_button(ui, "执行 DDL", Some(Icon::Play), BtnKind::Primary, dark).clicked() {
                                if self.designer_ddl.trim().is_empty() {
                                    self.status_text = "请先点击「预览 DDL」生成语句".into();
                                } else if let Some(profile) = self.active_profile().cloned() {
                                    let ddl = self.designer_ddl.clone();
                                    let tx = self.tx.clone();
                                    self.status_text = "正在执行 DDL...".into();
                                    self.rt.spawn(async move {
                                        let res = db_core::backup::execute_sql_script(&profile, &ddl)
                                            .await
                                            .map(|n| format!("DDL 执行成功（{n} 条语句）"))
                                            .map_err(|e| format!("DDL 执行失败：{e}"));
                                        let _ = tx.send(BgEvent::DdlExecDone(res));
                                    });
                                }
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
                        if self.auto_new_conn.trim().is_empty() {
                            self.auto_new_conn = self.active_conn_id.clone().unwrap_or_else(|| conn_names.first().map(|(id, _)| id.clone()).unwrap_or_default());
                        }
                        if !creating {
                            let mut run_id: Option<String> = None;
                            let mut delete_id: Option<String> = None;
                            let mut toggle_persist = false;
                            ui.horizontal(|ui| {
                                if antd_button(ui, "新建任务", Some(Icon::Plus), BtnKind::Default, dark).clicked() {
                                    creating = true;
                                }
                                if antd_button(ui, "刷新", Some(Icon::Refresh), BtnKind::Default, dark).clicked() {
                                    self.status_text = format!("已刷新自动化任务（{} 个）", self.automations.len());
                                }
                                ui.add_space(6.0);
                                ui.label(RichText::new("应用运行时每 30 秒检查一次到期任务，也可点击立即执行。").size(11.5).color(pal.text_muted));
                            });
                            egui::Frame::new().fill(pal.subtle).stroke(Stroke::new(1.0_f32, pal.border)).inner_margin(Margin::symmetric(10, 6)).show(ui, |ui| {
                                ui.set_width(cw - 22.0);
                                ui.horizontal(|ui| {
                                    for (lbl, w) in [("名称", cw * 0.18), ("类型", cw * 0.08), ("间隔", cw * 0.16), ("启用", cw * 0.07), ("上次执行 / 状态", cw * 0.27), ("操作", cw * 0.18)] {
                                        ui.add_sized([w, 18.0], egui::Label::new(RichText::new(lbl).strong().size(12.0)));
                                    }
                                });
                            });
                            if self.automations.is_empty() {
                                antd_empty_state(ui, "No data", 200.0, dark);
                            } else {
                                let ids: Vec<String> = self.automations.iter().map(|t| t.id.clone()).collect();
                                for id in ids {
                                    let Some(task) = self.automations.iter().find(|t| t.id == id).cloned() else { continue };
                                    let running = self.auto_running.contains(&id);
                                    ui.horizontal(|ui| {
                                        ui.add_sized([cw * 0.18, 26.0], egui::Label::new(RichText::new(&task.name).strong()));
                                        ui.add_sized([cw * 0.08, 26.0], egui::Label::new(&task.task_kind));
                                        ui.add_sized([cw * 0.16, 26.0], egui::Label::new(task.schedule_cron.trim_start_matches("*/").split_whitespace().next().map(|n| format!("每 {n} 分钟")).unwrap_or_else(|| task.schedule_cron.clone())));
                                        let mut enabled = task.enabled;
                                        if antd_switch(ui, &mut enabled, "", dark).clicked() && enabled != task.enabled {
                                            if let Some(t) = self.automations.iter_mut().find(|t| t.id == id) {
                                                t.enabled = enabled;
                                            }
                                            toggle_persist = true;
                                        }
                                        let last = task.last_run_at.map(|d| d.with_timezone(&chrono::Local).format("%m-%d %H:%M:%S").to_string()).unwrap_or_else(|| "—".into());
                                        let status = if running { "运行中...".to_string() } else { task.last_status.clone().unwrap_or_else(|| "未执行".into()) };
                                        ui.add_sized([cw * 0.27, 26.0], egui::Label::new(format!("{last} · {status}")).truncate());
                                        ui.allocate_ui_with_layout(
                                            Vec2::new(cw * 0.18, 26.0),
                                            egui::Layout::left_to_right(egui::Align::Center),
                                            |ui| {
                                                if antd_button(ui, if running { "运行中" } else { "立即执行" }, Some(Icon::Play), BtnKind::Default, dark).clicked() && !running {
                                                    run_id = Some(id.clone());
                                                }
                                                if antd_button(ui, "删除", Some(Icon::Trash), BtnKind::Default, dark).clicked() {
                                                    delete_id = Some(id.clone());
                                                }
                                            },
                                        );
                                    });
                                }
                            }
                            if toggle_persist {
                                let _ = self.store.save_automations(&self.automations);
                            }
                            if let Some(id) = run_id {
                                self.trigger_automation(&id);
                            }
                            if let Some(id) = delete_id {
                                self.automations.retain(|t| t.id != id);
                                let _ = self.store.save_automations(&self.automations);
                                self.status_text = "已删除自动化任务".into();
                            }
                        } else {
                            if antd_button(ui, "返回列表", None, BtnKind::Default, dark).clicked() {
                                creating = false;
                            }
                            antd_field_label(ui, "任务名称", true, dark);
                            antd_input(ui, &mut self.auto_new_name, "例如：每日空间表维护", 360.0, false, dark);
                            antd_field_label(ui, "执行连接", true, dark);
                            let conn_lbl = conn_names.iter().find(|(id, _)| id == &self.auto_new_conn).map(|(_, l)| l.clone()).unwrap_or_else(|| "选择连接".into());
                            antd_select(ui, "auto_conn_cb", &conn_lbl, 360.0, dark, |ui| {
                                for (id, lbl) in &conn_names {
                                    if ui.selectable_label(self.auto_new_conn == *id, lbl).clicked() {
                                        self.auto_new_conn = id.clone();
                                    }
                                }
                            });
                            antd_field_label(ui, "执行间隔（分钟）", true, dark);
                            ui.add_sized([140.0, 30.0], egui::DragValue::new(&mut self.auto_new_interval).range(1..=1440).suffix(" 分钟"));
                            antd_field_label(ui, "SQL 脚本（支持多条语句，按分号拆分顺序执行）", true, dark);
                            ui.add(egui::TextEdit::multiline(&mut self.auto_new_sql).code_editor().desired_rows(5).desired_width(cw - 30.0).hint_text("SELECT 1;"));
                            if antd_button(ui, "保存任务", Some(Icon::Save), BtnKind::Primary, dark).clicked() {
                                if self.auto_new_name.trim().is_empty() || self.auto_new_sql.trim().is_empty() || self.auto_new_conn.trim().is_empty() {
                                    self.push_toast(ToastKind::Warning, "请填写任务名称、连接和 SQL");
                                } else {
                                    self.automations.push(AutomationTask {
                                        id: Uuid::new_v4().to_string(),
                                        name: self.auto_new_name.trim().to_string(),
                                        task_kind: "sql".into(),
                                        schedule_cron: format!("*/{} * * * *", self.auto_new_interval),
                                        payload_json: serde_json::json!({
                                            "connectionId": self.auto_new_conn.trim(),
                                            "sql": self.auto_new_sql.trim()
                                        }).to_string(),
                                        enabled: true,
                                        last_run_at: None,
                                        last_status: None,
                                    });
                                    let _ = self.store.save_automations(&self.automations);
                                    self.status_text = format!("已保存自动化任务：{}", self.auto_new_name.trim());
                                    self.auto_new_name.clear();
                                    creating = false;
                                }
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
                                    if antd_button(ui, "执行查询", Some(Icon::Play), BtnKind::Primary, dark).clicked() && !bi_sql.trim().is_empty() {
                                        if let Some(profile) = self.active_profile().cloned() {
                                            let sql = bi_sql.clone();
                                            let tx = self.tx.clone();
                                            self.bi_error = None;
                                            self.status_text = "正在执行 BI 图表查询...".into();
                                            self.rt.spawn(async move {
                                                let res = db_core::execute_query(&profile, &sql, 500).await.map_err(|e| e.to_string());
                                                let _ = tx.send(BgEvent::BiQueryDone(res));
                                            });
                                        }
                                    }
                                });
                                ui.add(egui::TextEdit::multiline(&mut bi_sql).code_editor().desired_rows(3).desired_width(f32::INFINITY));
                                if let Some(err) = &self.bi_error {
                                    ui.colored_label(BRAND_DANGER, err);
                                }
                            });

                            let active_qr_owned: Option<QueryResult> = self.bi_result.clone().or_else(|| {
                                self.tabs.get(self.active_tab_idx).and_then(|t| t.result.clone())
                            });
                            let qr_cols: Vec<String> = active_qr_owned.as_ref().map(|q| q.columns.clone()).unwrap_or_default();

                            egui::Frame::new().fill(pal.surface).stroke(Stroke::new(1.0_f32, pal.border)).corner_radius(CornerRadius::same(8)).inner_margin(Margin::same(14)).show(ui, |ui| {
                                ui.set_width(cw - 30.0);
                                ui.label(RichText::new("字段与图表").strong().size(12.5));
                                ui.horizontal_wrapped(|ui| {
                                    let chart_type_lbl = self.bi_chart_type.clone();
                                    antd_select(ui, "bi_type_cb", &chart_type_lbl, 140.0, dark, |ui| {
                                        for t in ["柱状", "折线", "面积", "饼图", "散点"] {
                                            ui.selectable_value(&mut self.bi_chart_type, t.into(), t);
                                        }
                                    });
                                    let agg_lbl = bi_agg.clone();
                                    antd_select(ui, "bi_agg_cb", &agg_lbl, 150.0, dark, |ui| {
                                        for a in ["原始值", "求和 (SUM)", "平均 (AVG)", "计数 (COUNT)"] {
                                            ui.selectable_value(&mut bi_agg, a.into(), a);
                                        }
                                    });
                                    let x_lbl = if self.bi_x_col.is_empty() { "X 轴字段".into() } else { self.bi_x_col.clone() };
                                    antd_select(ui, "bi_x_cb", &x_lbl, 160.0, dark, |ui| {
                                        for c in &qr_cols {
                                            ui.selectable_value(&mut self.bi_x_col, c.clone(), c);
                                        }
                                    });
                                    let y_lbl = if self.bi_y_col.is_empty() { "Y 轴数值字段".into() } else { self.bi_y_col.clone() };
                                    antd_select(ui, "bi_y_cb", &y_lbl, 160.0, dark, |ui| {
                                        for c in &qr_cols {
                                            ui.selectable_value(&mut self.bi_y_col, c.clone(), c);
                                        }
                                    });
                                });
                            });

                            let active_pts: Vec<bi_chart::ChartPoint> = active_qr_owned.as_ref()
                                .map(|qr| bi_chart::compute_points(qr, &self.bi_x_col, &self.bi_y_col, &bi_agg))
                                .unwrap_or_default();
                            egui::Frame::new().fill(pal.surface).stroke(Stroke::new(1.0_f32, pal.border)).corner_radius(CornerRadius::same(8)).inner_margin(Margin::same(14)).show(ui, |ui| {
                                ui.set_width(cw - 30.0);
                                ui.label(RichText::new("预览").strong().size(12.5));
                                render_bi_chart(ui, &self.bi_chart_type, &active_pts, 240.0);
                            });
                            ui.horizontal(|ui| {
                                antd_input(ui, &mut bi_title, "图表标题", (cw - 160.0).max(200.0), false, dark);
                                if antd_button(ui, "保存到仪表盘", Some(Icon::Save), BtnKind::Primary, dark).clicked() {
                                    let title_val = if bi_title.trim().is_empty() {
                                        format!("图表 {}", self.bi_saved_charts.len() + 1)
                                    } else {
                                        bi_title.trim().to_string()
                                    };
                                    let chart_id = Uuid::new_v4().to_string();
                                    if let Some(qr) = active_qr_owned.clone() {
                                        self.bi_dashboard_results.insert(chart_id.clone(), qr);
                                    }
                                    self.bi_saved_charts.push(SavedBiChart {
                                        id: chart_id,
                                        title: title_val.clone(),
                                        sql: bi_sql.clone(),
                                        chart_type: self.bi_chart_type.clone(),
                                        x_col: self.bi_x_col.clone(),
                                        y_col: self.bi_y_col.clone(),
                                        aggregation: bi_agg.clone(),
                                        connection_id: self.active_conn_id.clone().unwrap_or_default(),
                                        points: active_pts.iter().map(|p| (p.x, p.y)).collect(),
                                    });
                                    self.persist_bi_charts_store();
                                    bi_title.clear();
                                    self.status_text = format!("已保存图表「{title_val}」到仪表盘");
                                    btab = 1;
                                }
                            });
                        } else {
                            ui.horizontal(|ui| {
                                if antd_button(ui, "刷新全部", Some(Icon::Refresh), BtnKind::Default, dark).clicked() && !self.bi_saved_charts.is_empty() {
                                    let charts = self.bi_saved_charts.clone();
                                    let conns = self.connections.clone();
                                    let active_id = self.active_conn_id.clone();
                                    let tx = self.tx.clone();
                                    self.status_text = format!("正在刷新仪表盘图表（共 {} 个）...", charts.len());
                                    self.push_toast(ToastKind::Info, format!("正在刷新 {} 个图表...", charts.len()));
                                    self.rt.spawn(async move {
                                        let mut items = Vec::new();
                                        for c in charts {
                                            let profile = conns.iter().find(|p| p.id == c.connection_id)
                                                .or_else(|| active_id.as_ref().and_then(|id| conns.iter().find(|p| &p.id == id)));
                                            let Some(profile) = profile else {
                                                let _ = tx.send(BgEvent::BiChartsRefreshed(Err(format!("图表「{}」关联的连接不存在", c.title))));
                                                return;
                                            };
                                            match db_core::execute_query(profile, &c.sql, 500).await {
                                                Ok(qr) => items.push((c.id.clone(), qr)),
                                                Err(e) => {
                                                    let _ = tx.send(BgEvent::BiChartsRefreshed(Err(format!("图表「{}」查询失败：{e}", c.title))));
                                                    return;
                                                }
                                            }
                                        }
                                        let _ = tx.send(BgEvent::BiChartsRefreshed(Ok(items)));
                                    });
                                }
                                ui.add_space(10.0);
                                ui.label(RichText::new(format!("共 {} 个图表", self.bi_saved_charts.len())).color(pal.text_muted));
                            });
                            if self.bi_saved_charts.is_empty() {
                                antd_empty_state(ui, "还没有保存的图表，请先在「图表设计」中创建一个。", 240.0, dark);
                            } else {
                                let mut remove_chart: Option<usize> = None;
                                let mut load_chart: Option<SavedBiChart> = None;
                                for (i, c) in self.bi_saved_charts.iter().enumerate() {
                                    ui.group(|ui| {
                                        ui.horizontal(|ui| {
                                            ui.label(RichText::new(&c.title).strong().size(12.5));
                                            ui.label(RichText::new(format!("({} · {})", c.chart_type, if c.aggregation.is_empty() { "原始值" } else { c.aggregation.as_str() })).small().color(pal.text_muted));
                                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                                if antd_trash_btn(ui, dark).on_hover_text("删除图表").clicked() {
                                                    remove_chart = Some(i);
                                                }
                                                if antd_button(ui, "载入设计器", None, BtnKind::Default, dark).clicked() {
                                                    load_chart = Some(c.clone());
                                                }
                                            });
                                        });
                                        if let Some(qr) = self.bi_dashboard_results.get(&c.id) {
                                            let pts = bi_chart::compute_points(qr, &c.x_col, &c.y_col, &c.aggregation);
                                            render_bi_chart(ui, &c.chart_type, &pts, 180.0);
                                        } else {
                                            ui.label(RichText::new("尚未加载数据，点击「刷新全部」执行图表 SQL。").size(11.0).color(pal.text_muted));
                                        }
                                        ui.monospace(RichText::new(&c.sql).small().color(pal.text_muted));
                                    });
                                }
                                if let Some(i) = remove_chart {
                                    self.bi_saved_charts.remove(i);
                                    self.persist_bi_charts_store();
                                    self.status_text = "已删除图表并保存仪表盘".into();
                                }
                                if let Some(c) = load_chart {
                                    bi_sql = c.sql;
                                    self.bi_chart_type = c.chart_type;
                                    self.bi_x_col = c.x_col;
                                    self.bi_y_col = c.y_col;
                                    bi_agg = if c.aggregation.is_empty() { "原始值".into() } else { c.aggregation };
                                    btab = 0;
                                }
                            }
                        }
                        ui.ctx().data_mut(|d| {
                            d.insert_temp(tab_id, btab);
                            d.insert_temp(sql_id, bi_sql);
                            d.insert_temp(title_id, bi_title);
                            d.insert_temp(agg_id, bi_agg);
                        });
                    }
                    RightDrawer::AiAssistant => {
                        self.render_ai_assistant_body(ui, cw, dark, &mut open_ai_settings);
                    }
                    RightDrawer::QueryHistory => {
                        let open_fav = header_history_fav_clicked.replace(false);
                        if self.render_query_history_body(ui, cw, dark, open_fav) {
                            close_now = true;
                        }
                    }
                    RightDrawer::SpatialPreview => {
                        let geom_cols: Vec<String> = self
                            .tabs
                            .get(self.active_tab_idx)
                            .and_then(|t| t.result.as_ref())
                            .map(sql_drafts::find_geometry_columns)
                            .unwrap_or_default();
                        let attr_cols: Vec<String> = self
                            .tabs
                            .get(self.active_tab_idx)
                            .and_then(|t| t.result.as_ref())
                            .map(|qr| qr.columns.iter().filter(|c| !geom_cols.contains(*c)).cloned().collect())
                            .unwrap_or_default();
                        let total_rows = self
                            .tabs
                            .get(self.active_tab_idx)
                            .and_then(|t| t.result.as_ref())
                            .map(|qr| qr.rows.len())
                            .unwrap_or(0);
                        let preview_omitted = self
                            .tabs
                            .get(self.active_tab_idx)
                            .and_then(|t| t.result.as_ref())
                            .map(|qr| {
                                qr.preview
                                    .as_ref()
                                    .map(|p| p.omitted_rows)
                                    .unwrap_or_else(|| qr.row_count.saturating_sub(qr.rows.len()))
                            })
                            .unwrap_or(0);
                        let preview_total = total_rows + preview_omitted;
                        let bm_opts = self.basemap_options();
                        let mut exported_toast: Option<String> = None;
                        let active_layers: &[MapLayer] = if let Some(ref layer) = self.spatial_preview_layer {
                            std::slice::from_ref(layer)
                        } else {
                            &self.map_layers
                        };
                        let feat_count: usize = active_layers.iter().map(|l| l.geometries.len()).sum();

                        // Spatial toolbar matching desktop SpatialResultPanel.tsx
                        egui::Frame::new()
                            .fill(pal.subtle)
                            .stroke(Stroke::new(1.0_f32, pal.border))
                            .corner_radius(CornerRadius::same(6))
                            .inner_margin(Margin::symmetric(10, 6))
                            .show(ui, |ui| {
                                ui.set_width((cw - 22.0).max(200.0));
                                ui.horizontal_wrapped(|ui| {
                                    ui.spacing_mut().item_spacing.x = 6.0;
                                    ui.label(RichText::new("空间字段").size(11.5).color(pal.text_muted));
                                    let col_lbl = if self.spatial_preview_col.is_empty() {
                                        "无可渲染字段".to_string()
                                    } else {
                                        self.spatial_preview_col.clone()
                                    };
                                    antd_select(ui, "sp_geom_col_cb", &col_lbl, 140.0, dark, |ui| {
                                        for c in &geom_cols {
                                            if ui.selectable_label(self.spatial_preview_col == *c, c).clicked() {
                                                self.spatial_preview_col = c.clone();
                                                rebuild_spatial = true;
                                            }
                                        }
                                    });
                                    let rend_lbl = self.spatial_preview_renderer.clone();
                                    antd_select(ui, "sp_renderer_cb", &rend_lbl, 96.0, dark, |ui| {
                                        for r in ["单一符号", "分类渲染", "分级渲染", "热力图"] {
                                            if ui.selectable_label(self.spatial_preview_renderer == r, r).clicked() {
                                                self.spatial_preview_renderer = r.into();
                                                rebuild_spatial = true;
                                            }
                                        }
                                    });
                                    if (self.spatial_preview_renderer == "分类渲染" || self.spatial_preview_renderer == "分级渲染")
                                        && !attr_cols.is_empty()
                                    {
                                        let tc_lbl = if self.spatial_preview_theme_col.is_empty() {
                                            "选择属性列".to_string()
                                        } else {
                                            self.spatial_preview_theme_col.clone()
                                        };
                                        antd_select(ui, "sp_theme_col_cb", &tc_lbl, 120.0, dark, |ui| {
                                            for ac in &attr_cols {
                                                if ui.selectable_label(self.spatial_preview_theme_col == *ac, ac).clicked() {
                                                    self.spatial_preview_theme_col = ac.clone();
                                                    rebuild_spatial = true;
                                                }
                                            }
                                        });
                                    }
                                    let bm_lbl = self.spatial_preview_basemap.clone();
                                    antd_select(ui, "sp_basemap_cb", &bm_lbl, 112.0, dark, |ui| {
                                        ui.selectable_value(&mut self.spatial_preview_basemap, "无底图".into(), "无底图");
                                        for (name, _, _) in &bm_opts {
                                            ui.selectable_value(&mut self.spatial_preview_basemap, name.clone(), name);
                                        }
                                    });
                                    let stats_label = if self.mvt_is_active {
                                        format!("MVT · {feat_count} 要素")
                                    } else if preview_omitted > 0 {
                                        format!("{feat_count} / {preview_total} 行（预览加载 {total_rows} 行）")
                                    } else {
                                        format!("{feat_count} / {total_rows} 行")
                                    };
                                    ui.label(
                                        RichText::new(stats_label)
                                            .size(11.5)
                                            .color(pal.text_muted),
                                    )
                                    .on_hover_text("已渲染要素数 / 当前结果行数");
                                    if antd_button(ui, "导出 GeoJSON", Some(Icon::Download), BtnKind::Default, dark).clicked() && feat_count > 0 {
                                        let features: Vec<serde_json::Value> = active_layers
                                            .iter()
                                            .flat_map(|l| {
                                                l.geometries.iter().enumerate().map(|(idx, g)| {
                                                    let props = l
                                                        .properties
                                                        .get(idx)
                                                        .map(|m| serde_json::Value::Object(m.clone()))
                                                        .unwrap_or_else(|| serde_json::json!({}));
                                                    serde_json::json!({ "type": "Feature", "geometry": g, "properties": props })
                                                })
                                            })
                                            .collect();
                                        let fc = serde_json::json!({ "type": "FeatureCollection", "features": features });
                                        if let Some(p) = rfd::FileDialog::new()
                                            .add_filter("GeoJSON", &["geojson", "json"])
                                            .set_file_name("spatial-result.geojson")
                                            .save_file()
                                        {
                                            if let Ok(s) = serde_json::to_string_pretty(&fc) {
                                                if std::fs::write(&p, s).is_ok() {
                                                    let msg = format!("已导出 GeoJSON 至 {}", p.display());
                                                    self.status_text = msg.clone();
                                                    exported_toast = Some(msg);
                                                }
                                            }
                                        }
                                    }
                                    if antd_button(ui, "发送到 GIS AI 助手", Some(Icon::Sparkles), BtnKind::Default, dark).clicked() {
                                        open_gis_agent_from_spatial = true;
                                    }
                                });
                                ui.add_space(4.0);
                                ui.allocate_ui_with_layout(
                                    Vec2::new((cw - 42.0).max(200.0), 26.0),
                                    egui::Layout::left_to_right(egui::Align::Center),
                                    |ui| {
                                        ui.spacing_mut().item_spacing.x = 4.0;
                                        let is_sel = self.map_state.tool_mode == MapToolMode::Select;
                                        if tool_btn(ui, Icon::Map, Some("点选"), if is_sel { BRAND_SKY } else { pal.text }, is_sel)
                                            .on_hover_text("平移缩放与点选要素查看属性")
                                            .clicked()
                                        {
                                            self.map_state.tool_mode = MapToolMode::Select;
                                            self.map_state.measure_pts.clear();
                                        }
                                        let is_dist = self.map_state.tool_mode == MapToolMode::Distance;
                                        if tool_btn(ui, Icon::Sliders, Some("测距"), if is_dist { BRAND_SKY } else { pal.text }, is_dist)
                                            .on_hover_text("折线距离测量")
                                            .clicked()
                                        {
                                            self.map_state.tool_mode = if is_dist { MapToolMode::Select } else { MapToolMode::Distance };
                                            self.map_state.measure_pts.clear();
                                        }
                                        let is_area = self.map_state.tool_mode == MapToolMode::Area;
                                        if tool_btn(ui, Icon::Sliders, Some("测面"), if is_area { BRAND_SKY } else { pal.text }, is_area)
                                            .on_hover_text("多边形面积测量")
                                            .clicked()
                                        {
                                            self.map_state.tool_mode = if is_area { MapToolMode::Select } else { MapToolMode::Area };
                                            self.map_state.measure_pts.clear();
                                        }
                                        if !self.map_state.measure_pts.is_empty()
                                            && antd_button(ui, "清除", None, BtnKind::Default, dark).on_hover_text("清除测量点").clicked()
                                        {
                                            self.map_state.measure_pts.clear();
                                        }
                                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                            ui.spacing_mut().item_spacing.x = 4.0;
                                            if tool_btn(
                                                ui,
                                                if self.spatial_preview_maximized { Icon::Shrink } else { Icon::Expand },
                                                None,
                                                pal.text,
                                                self.spatial_preview_maximized,
                                            )
                                            .on_hover_text(if self.spatial_preview_maximized { "退出全屏" } else { "全屏查看" })
                                            .clicked()
                                            {
                                                self.spatial_preview_maximized = !self.spatial_preview_maximized;
                                            }
                                            if tool_btn(ui, Icon::Maximize, None, pal.text, false).on_hover_text("缩放至全图").clicked() {
                                                self.map_state.fit_layers(active_layers, Vec2::new((cw - 20.0).max(300.0), 480.0));
                                            }
                                            if antd_button(ui, "−", None, BtnKind::Default, dark).on_hover_text("缩小一级").clicked() {
                                                self.map_state.scale = (self.map_state.scale * 0.5).clamp(1e-6, 1e8);
                                            }
                                            if antd_button(ui, "+", None, BtnKind::Default, dark).on_hover_text("放大一级").clicked() {
                                                self.map_state.scale = (self.map_state.scale * 2.0).clamp(1e-6, 1e8);
                                            }
                                        });
                                    },
                                );
                            });
                        if self.mvt_is_active {
                            ui.add_space(4.0);
                            egui::Frame::new()
                                .fill(pal.subtle)
                                .stroke(Stroke::new(1.0_f32, pal.border))
                                .corner_radius(CornerRadius::same(6))
                                .inner_margin(Margin::symmetric(10, 5))
                                .show(ui, |ui| {
                                    ui.set_width((cw - 22.0).max(200.0));
                                    ui.horizontal_wrapped(|ui| {
                                        ui.spacing_mut().item_spacing.x = 6.0;
                                        ui.label(RichText::new("MVT 图层").size(11.5).color(pal.text_muted));
                                        let lf_lbl = if self.mvt_layer_filter.is_empty() {
                                            format!("全部图层 ({})", self.mvt_layers_available.len())
                                        } else {
                                            self.mvt_layer_filter.clone()
                                        };
                                        antd_select(ui, "sp_mvt_layer_cb", &lf_lbl, 130.0, dark, |ui| {
                                            if ui.selectable_label(self.mvt_layer_filter.is_empty(), "全部图层").clicked() {
                                                self.mvt_layer_filter.clear();
                                                rebuild_spatial = true;
                                            }
                                            for ln in self.mvt_layers_available.clone() {
                                                if ui.selectable_label(self.mvt_layer_filter == ln, &ln).clicked() {
                                                    self.mvt_layer_filter = ln;
                                                    rebuild_spatial = true;
                                                }
                                            }
                                        });
                                        ui.separator();
                                        ui.label(RichText::new("瓦片 Z/X/Y").size(11.5).color(pal.text_muted));
                                        ui.label(RichText::new("Z").size(11.0).color(pal.text_muted));
                                        antd_input(ui, &mut self.mvt_z_input, "z", 54.0, false, dark);
                                        ui.label(RichText::new("X").size(11.0).color(pal.text_muted));
                                        antd_input(ui, &mut self.mvt_x_input, "x", 68.0, false, dark);
                                        ui.label(RichText::new("Y").size(11.0).color(pal.text_muted));
                                        antd_input(ui, &mut self.mvt_y_input, "y", 68.0, false, dark);
                                        if antd_button(ui, "应用", None, BtnKind::Primary, dark).clicked() {
                                            rebuild_spatial = true;
                                        }
                                        if (!self.mvt_z_input.is_empty() || !self.mvt_x_input.is_empty() || !self.mvt_y_input.is_empty())
                                            && antd_button(ui, "清除", None, BtnKind::Default, dark).clicked()
                                        {
                                            self.mvt_z_input.clear();
                                            self.mvt_x_input.clear();
                                            self.mvt_y_input.clear();
                                            rebuild_spatial = true;
                                        }
                                    });
                                });
                        }
                        if preview_omitted > 0 {
                            let loaded_mb = self
                                .tabs
                                .get(self.active_tab_idx)
                                .and_then(|t| t.result.as_ref())
                                .and_then(|qr| qr.preview.as_ref())
                                .map(|p| p.total_bytes as f64 / (1024.0 * 1024.0))
                                .unwrap_or(0.0);
                            ui.add_space(4.0);
                            antd_alert(
                                ui,
                                AlertKind::Warning,
                                &format!(
                                    "源结果共 {preview_total} 行，当前预览仅加载 {total_rows} 行（{loaded_mb:.1} MB）；地图仅渲染已加载的 {feat_count} 个要素，如需完整结果请缩小查询范围或使用「执行并导出」。"
                                ),
                                dark,
                            );
                        }
                        if let Some(notice) = &self.spatial_preview_notice {
                            ui.add_space(4.0);
                            antd_alert(ui, AlertKind::Warning, notice, dark);
                        }
                        if !self.spatial_preview_legend.is_empty() {
                            ui.add_space(4.0);
                            egui::Frame::new()
                                .fill(pal.subtle)
                                .stroke(Stroke::new(1.0_f32, pal.border))
                                .corner_radius(CornerRadius::same(4))
                                .inner_margin(Margin::symmetric(8, 4))
                                .show(ui, |ui| {
                                    ui.set_width((cw - 18.0).max(200.0));
                                    ui.horizontal_wrapped(|ui| {
                                        ui.spacing_mut().item_spacing.x = 10.0;
                                        let title = if self.spatial_preview_renderer == "热力图" {
                                            "热力图例".to_string()
                                        } else {
                                            format!("图例 ({})", self.spatial_preview_theme_col)
                                        };
                                        ui.label(RichText::new(title).size(11.0).strong().color(pal.text_muted));
                                        for (lbl, col) in &self.spatial_preview_legend {
                                            ui.horizontal(|ui| {
                                                ui.spacing_mut().item_spacing.x = 4.0;
                                                let (sw, _) = ui.allocate_exact_size(Vec2::new(10.0, 10.0), egui::Sense::hover());
                                                ui.painter().rect_filled(sw, 2.0, *col);
                                                ui.label(RichText::new(lbl).size(11.0).color(pal.text));
                                            });
                                        }
                                    });
                                });
                        }
                        ui.add_space(6.0);
                        let has_selected = self.map_state.selected_feature.is_some();
                        let inspector_reserve = if has_selected { 164.0 } else { 8.0 };
                        let map_h = (ui.available_height() - inspector_reserve).max(320.0);
                        if active_layers.is_empty() || feat_count == 0 {
                            antd_empty_state(
                                ui,
                                "当前查询结果未检测到可渲染的 WKT / GeoJSON 几何列（可在 SQL 中使用 ST_AsGeoJSON(geom) 或 ST_AsText(geom) 查询）",
                                map_h,
                                dark,
                            );
                        } else {
                            let bm = self.resolve_basemap(&self.spatial_preview_basemap);
                            let bm_spec = bm.as_ref().map(|b| BasemapSpec {
                                url_template: &b.url,
                                subdomains: &b.subdomains,
                                min_zoom: b.min_zoom,
                                max_zoom: b.max_zoom,
                                opacity: b.opacity,
                            });
                            render_map_canvas_with_basemap(
                                ui,
                                &mut self.map_state,
                                active_layers,
                                map_h,
                                bm_spec,
                                &mut self.tile_cache,
                                &self.rt,
                            );
                        }
                        if let Some((li, fi)) = self.map_state.selected_feature {
                            if let Some(layer) = active_layers.get(li) {
                                if let Some(geom) = layer.geometries.get(fi) {
                                    let gtype = geom.get("type").and_then(|v| v.as_str()).unwrap_or("Geometry");
                                    ui.add_space(6.0);
                                    egui::Frame::new()
                                        .fill(pal.subtle)
                                        .stroke(Stroke::new(1.0_f32, pal.border))
                                        .corner_radius(CornerRadius::same(6))
                                        .inner_margin(Margin::symmetric(10, 6))
                                        .show(ui, |ui| {
                                            ui.set_width((cw - 22.0).max(200.0));
                                            ui.horizontal(|ui| {
                                                ui.label(RichText::new(format!("选中要素 #{} · {gtype}", fi + 1)).size(12.0).strong().color(pal.text));
                                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                                    if antd_button(ui, "取消选中", None, BtnKind::Default, dark).clicked() {
                                                        self.map_state.selected_feature = None;
                                                    }
                                                    if antd_button(ui, "缩放到要素", Some(Icon::Maximize), BtnKind::Default, dark).clicked() {
                                                        self.map_state.fit_geometry(geom, Vec2::new((cw - 20.0).max(300.0), map_h));
                                                    }
                                                });
                                            });
                                            ui.add_space(4.0);
                                            ScrollArea::vertical().id_salt("sp_feat_inspector_scroll").max_height(100.0).show(ui, |ui| {
                                                if let Some(props) = layer.properties.get(fi) {
                                                    if props.is_empty() {
                                                        ui.label(RichText::new("该要素无非几何属性字段").size(11.0).color(pal.text_muted));
                                                    } else {
                                                        egui::Grid::new("sp_feat_props_grid")
                                                            .num_columns(2)
                                                            .spacing([12.0, 4.0])
                                                            .striped(true)
                                                            .show(ui, |ui| {
                                                                for (k, v) in props {
                                                                    ui.label(RichText::new(k).size(11.0).strong().color(pal.text_muted));
                                                                    ui.label(RichText::new(sql_drafts::format_cell_text(Some(v))).size(11.0).color(pal.text));
                                                                    ui.end_row();
                                                                }
                                                            });
                                                    }
                                                } else {
                                                    ui.label(RichText::new("该图层未附带属性表").size(11.0).color(pal.text_muted));
                                                }
                                            });
                                        });
                                }
                            }
                        }
                        if let Some(msg) = exported_toast.take() {
                            self.push_toast(ToastKind::Success, msg);
                        }
                    }
                    RightDrawer::MongoIndexes => {
                        let mut do_load = false;
                        let mut do_create = false;
                        ui.label(
                            RichText::new(format!(
                                "集合：{} / {}",
                                self.mongo_db,
                                if self.mongo_coll.trim().is_empty() { "(未指定)" } else { self.mongo_coll.trim() }
                            ))
                            .size(11.5)
                            .color(pal.text_muted),
                        );
                        ui.add_space(6.0);
                        ui.label(RichText::new("GeoJSON 字段路径").size(11.0).color(pal.text_muted));
                        ui.add(
                            egui::TextEdit::singleline(&mut self.mongo_geometry_field)
                                .desired_width((cw - 12.0).max(200.0))
                                .hint_text("geometry 或 location.geom"),
                        );
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            if antd_button(
                                ui,
                                if self.mongo_indexes_loading { "刷新中…" } else { "刷新" },
                                Some(Icon::Refresh),
                                BtnKind::Default,
                                dark,
                            )
                            .on_hover_text("刷新集合索引列表")
                            .clicked()
                            {
                                do_load = true;
                            }
                            if antd_button(ui, "创建 2dsphere", Some(Icon::Play), BtnKind::Primary, dark)
                                .on_hover_text("为 GeoJSON 字段创建 2dsphere 空间索引")
                                .clicked()
                            {
                                do_create = true;
                            }
                        });
                        ui.add_space(6.0);
                        if let Some(err) = &self.mongo_indexes_error {
                            antd_alert(ui, AlertKind::Danger, err, dark);
                            ui.add_space(4.0);
                        }
                        if self.mongo_indexes.is_empty() {
                            if self.mongo_indexes_loading {
                                ui.horizontal(|ui| {
                                    ui.spinner();
                                    ui.label(RichText::new("正在读取索引状态…").size(11.5).color(pal.text_muted));
                                });
                            } else {
                                antd_empty_state(ui, "暂无索引信息，点击刷新读取 listIndexes 结果", 160.0, dark);
                            }
                        } else {
                            ScrollArea::vertical()
                                .id_salt("mongo_indexes_scroll")
                                .max_height((ui.available_height() - 20.0).max(200.0))
                                .show(ui, |ui| {
                                    for idx in &self.mongo_indexes {
                                        let name = idx.get("name").and_then(|v| v.as_str()).unwrap_or("(未命名)");
                                        let key_text = idx.get("key").map(|v| v.to_string()).unwrap_or_else(|| "{}".into());
                                        let two_d = idx.get("twoDSphere").and_then(|v| v.as_bool()).unwrap_or(false);
                                        let unique = idx.get("unique").and_then(|v| v.as_bool()).unwrap_or(false);
                                        let sparse = idx.get("sparse").and_then(|v| v.as_bool()).unwrap_or(false);
                                        egui::Frame::new()
                                            .fill(pal.subtle)
                                            .stroke(Stroke::new(1.0_f32, pal.border))
                                            .corner_radius(CornerRadius::same(6))
                                            .inner_margin(Margin::symmetric(10, 8))
                                            .show(ui, |ui| {
                                                ui.set_width((cw - 34.0).max(200.0));
                                                ui.horizontal(|ui| {
                                                    ui.label(RichText::new(name).strong().size(12.0).color(pal.text));
                                                    if two_d {
                                                        ui.colored_label(pal.brand, RichText::new("2dsphere").strong().size(10.5));
                                                    }
                                                    if unique {
                                                        ui.colored_label(BRAND_EMERALD, RichText::new("唯一").size(10.5));
                                                    }
                                                    if sparse {
                                                        ui.colored_label(pal.text_muted, RichText::new("稀疏").size(10.5));
                                                    }
                                                });
                                                ui.monospace(RichText::new(format!("key: {key_text}")).size(10.5).color(pal.text_muted));
                                                if let Some(exp) = idx.get("expireAfterSeconds") {
                                                    ui.label(RichText::new(format!("TTL: {exp}")).size(10.5).color(pal.text_muted));
                                                }
                                            });
                                        ui.add_space(4.0);
                                    }
                                });
                        }
                        if do_load {
                            self.load_mongo_indexes();
                        }
                        if do_create {
                            let db = self.mongo_db.clone();
                            let coll = self.mongo_coll.trim().to_string();
                            let field = self.mongo_geometry_field.trim().to_string();
                            if coll.is_empty() {
                                self.push_toast(ToastKind::Warning, "请先选择或输入 MongoDB 集合");
                            } else if field.is_empty() {
                                self.push_toast(ToastKind::Warning, "请填写 GeoJSON 字段路径");
                            } else if let Some(profile) = self.mongo_connection(&db) {
                                self.mongo_indexes_loading = true;
                                self.mongo_indexes_error = None;
                                let tx = self.tx.clone();
                                self.rt.spawn(async move {
                                    let res = db_core::mongodb::create_mongo_2dsphere_index(&profile, &db, &coll, &field)
                                        .await
                                        .map_err(|e| e.to_string());
                                    let _ = tx.send(BgEvent::MongoIndexCreated(res));
                                });
                            }
                        }
                    }
                    RightDrawer::MongoAi => {
                        ui.label(RichText::new(format!("当前上下文：{}.{}", self.mongo_db, if self.mongo_coll.is_empty() { "(未指定集合)" } else { &self.mongo_coll })).size(11.5).color(pal.text_muted));
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            for (m_id, m_lbl) in [("find", "Find Filter"), ("aggregate", "Aggregate Pipeline"), ("spatial", "2dsphere 空间查询")] {
                                if ui.selectable_label(self.mongo_ai_mode == m_id, m_lbl).clicked() {
                                    self.mongo_ai_mode = m_id.into();
                                }
                            }
                        });
                        ui.add_space(6.0);
                        ui.horizontal_wrapped(|ui| {
                            for (lbl, q) in [
                                ("按状态分组统计", "按 status 字段分组统计文档数量并降序排列"),
                                ("最近 7 天文档", "筛选 createdAt 在最近 7 天内且 active 为 true 的文档"),
                                ("周边 1km 空间查询", "使用 $near 查询距离 (116.40, 39.90) 1000 米以内的点要素"),
                            ] {
                                if ui.small_button(lbl).on_hover_text(format!("填入示例需求：{q}")).clicked() {
                                    self.mongo_ai_prompt = q.into();
                                }
                            }
                        });
                        ui.add_space(6.0);
                        ui.add(
                            egui::TextEdit::multiline(&mut self.mongo_ai_prompt)
                                .desired_rows(3)
                                .desired_width((cw - 12.0).max(200.0))
                                .hint_text("描述你想查询的 MongoDB 条件或聚合需求…"),
                        );
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            if antd_button(ui, if self.mongo_ai_busy { "生成中…" } else { "生成查询 JSON" }, Some(Icon::Sparkles), BtnKind::Primary, dark)
                                .on_hover_text("调用模型生成 MongoDB 查询 JSON")
                                .clicked()
                                && !self.mongo_ai_busy
                                && !self.mongo_ai_prompt.trim().is_empty()
                            {
                                let prompt = self.mongo_ai_prompt.trim().to_string();
                                let mode = self.mongo_ai_mode.clone();
                                let db = self.mongo_db.clone();
                                let coll = self.mongo_coll.clone();
                                let settings = self.ai_settings.clone();
                                if settings.api_key.trim().is_empty() {
                                    // Offline deterministic JSON template fallback
                                    self.mongo_ai_reply = match mode.as_str() {
                                        "aggregate" => "[\n  { \"$match\": { \"status\": \"active\" } },\n  { \"$group\": { \"_id\": \"$category\", \"count\": { \"$sum\": 1 } } },\n  { \"$sort\": { \"count\": -1 } }\n]".into(),
                                        "spatial" => "{\n  \"location\": {\n    \"$near\": {\n      \"$geometry\": { \"type\": \"Point\", \"coordinates\": [116.404, 39.915] },\n      \"$maxDistance\": 1000\n    }\n  }\n}".into(),
                                        _ => "{\n  \"status\": \"active\"\n}".into(),
                                    };
                                } else {
                                    self.mongo_ai_busy = true;
                                    let tx = self.tx.clone();
                                    self.rt.spawn(async move {
                                        let sys = format!("你是 MongoDB 查询专家。数据库：{db}，集合：{coll}，模式：{mode}。请只输出合法的 JSON（Find 输出 JSON 对象，Aggregate 输出 JSON 数组），不要输出多余解释。");
                                        let msgs = vec![
                                            ai_core::ChatMessage { role: "system".into(), content: sys },
                                            ai_core::ChatMessage { role: "user".into(), content: prompt },
                                        ];
                                        let res = ai_core::chat_completion(&settings, &msgs).await.map_err(|e| e.to_string());
                                        let _ = tx.send(BgEvent::MongoAiReply(res));
                                    });
                                }
                            }
                            if !self.mongo_ai_reply.trim().is_empty()
                                && antd_button(ui, "填入查询框", None, BtnKind::Default, dark)
                                    .on_hover_text("将生成的查询填入上方工作台")
                                    .clicked()
                            {
                                let cleaned = self.mongo_ai_reply.trim().trim_start_matches("```json").trim_start_matches("```").trim_end_matches("```").trim().to_string();
                                if self.mongo_ai_mode == "aggregate" || cleaned.starts_with('[') {
                                    self.mongo_mode_agg = true;
                                    self.mongo_pipeline = cleaned;
                                } else {
                                    self.mongo_mode_agg = false;
                                    self.mongo_filter = cleaned;
                                }
                                self.workspace = WorkspaceMode::MongoDocuments;
                                self.status_text = "已将 Mongo AI 生成的查询填入工作台".into();
                            }
                        });
                        if !self.mongo_ai_reply.is_empty() {
                            ui.add_space(8.0);
                            egui::Frame::new()
                                .fill(pal.subtle)
                                .stroke(Stroke::new(1.0_f32, pal.border))
                                .corner_radius(CornerRadius::same(6))
                                .inner_margin(Margin::same(8))
                                .show(ui, |ui| {
                                    ScrollArea::vertical().id_salt("mongo_ai_reply_scroll").max_height(260.0).show(ui, |ui| {
                                        ui.add(egui::TextEdit::multiline(&mut self.mongo_ai_reply).code_editor().frame(false).desired_width((cw - 32.0).max(200.0)));
                                    });
                                });
                        }
                    }
                    RightDrawer::GisAgent => {}
                    RightDrawer::None => {}
                }
            },
        );
        if rebuild_spatial {
            self.rebuild_spatial_preview_layer();
        }
        if open_gis_agent_from_spatial {
            self.drawer = RightDrawer::GisAgent;
        }
        if repick_layer_health {
            self.open_layer_health_picker();
        }
        if let Some((title, sql)) = send_sql_to_editor {
            self.open_sql_tab_with(title, sql, false);
        }
        if header_model_settings_clicked.get() {
            open_ai_settings = true;
        }
        if open_ai_settings {
            self.modal = ActiveModal::AiSettings;
        }
        if closed || close_now {
            self.drawer = RightDrawer::None;
        }
    }

    fn step_gis_agent_plan(&mut self) {
        if self.agent_model_planning || !self.agent_session.running || self.agent_session.plan.is_empty() {
            return;
        }
        let auto = self.agent_auto_approve;
        let connections = self.connections.clone();
        let auth = self.gis_auth_authorized_db.clone();
        let executor = |tool: &str,
                        args: &serde_json::Map<String, Value>,
                        session: &AgentSession|
         -> Result<gis_agent::DbToolResult, String> {
            execute_gis_db_tool(tool, args, session, &connections, auth.as_ref())
        };
        self.agent_session
            .process_plan_step_with_db(auto, Some(&executor));
        save_agent_state(&self.store, self.agent_auto_approve, &self.agent_session);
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

        let handles_snapshot: Vec<gis_agent::LayerHandle> = self.agent_session.handles.values().cloned().collect();
        let inputs_snapshot: Vec<gis_agent::LayerHandle> = handles_snapshot.iter().filter(|h| !h.is_temp).cloned().collect();
        let outputs_snapshot: Vec<gis_agent::LayerHandle> = handles_snapshot.iter().filter(|h| h.is_temp).cloned().collect();
        let plan_snapshot = self.agent_session.plan.clone();
        let pending_checkpoints: Vec<(usize, gis_agent::ApprovalCheckpoint)> = self
            .agent_session
            .checkpoints
            .iter()
            .cloned()
            .enumerate()
            .filter(|(_, c)| c.approved.is_none())
            .collect();
        let history_snapshot = self.agent_session.history.clone();
        let templates_snapshot = self.agent_session.templates.clone();
        let running = self.agent_session.running;

        let mut do_send = false;
        let mut resolve_cp: Option<(usize, bool)> = None;
        let mut run_template_id: Option<String> = None;
        let mut manual_tool_run: Option<&'static str> = None;
        let mut backfill_history: Option<usize> = None;
        let mut persist_agent_state = false;
        let mut preview_dirty = false;

        // Top controls row (desktop: 自动批准全部 + History + 54 tools / collapse)
        ui.horizontal(|ui| {
            if antd_checkbox(ui, &mut self.agent_auto_approve, "自动批准全部", dark).changed() {
                persist_agent_state = true;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                if ui.small_button("54 工具").on_hover_text("展开受控工具目录").clicked() {
                    self.agent_show_tools_catalog = !self.agent_show_tools_catalog;
                }
                let hist_active = self.agent_history_open;
                if tool_btn(ui, Icon::History, None, if hist_active { accent } else { muted }, hist_active)
                    .on_hover_text("历史记录（可回填文件与指令）")
                    .clicked()
                {
                    self.agent_history_open = !self.agent_history_open;
                }
            });
        });
        ui.add_space(4.0);

        if self.agent_history_open {
            egui::Frame::new()
                .fill(card_bg)
                .stroke(Stroke::new(1.0_f32, border_col))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::same(10))
                .show(ui, |ui| {
                    ui.set_width(dw - 20.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(format!("历史记录  {}", history_snapshot.len())).strong().size(12.0).color(fg));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("关闭").on_hover_text("关闭历史记录面板").clicked() {
                                self.agent_history_open = false;
                            }
                        });
                    });
                    if history_snapshot.is_empty() {
                        ui.label(RichText::new("暂无历史记录。执行指令后会自动记录本次指令与所选文件。").size(11.0).color(muted));
                    } else {
                        ScrollArea::vertical().id_salt("agent_history_scroll").max_height(150.0).show(ui, |ui| {
                            for (idx, entry) in history_snapshot.iter().enumerate().rev().take(12) {
                                ui.horizontal(|ui| {
                                    ui.vertical(|ui| {
                                        ui.label(RichText::new(format!("{} · {} 个文件", short_time_hm(&entry.timestamp), entry.files.len())).size(10.5).color(muted));
                                        ui.add(egui::Label::new(RichText::new(if entry.prompt.is_empty() { "(空指令)" } else { entry.prompt.as_str() }).size(11.5).color(fg)).truncate());
                                    });
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        if ui.small_button("回填").on_hover_text("将该次运行的输入文件与指令回填到当前会话").clicked() {
                                            backfill_history = Some(idx);
                                        }
                                    });
                                });
                                ui.separator();
                            }
                        });
                    }
                });
            ui.add_space(6.0);
        }

        ScrollArea::vertical()
            .id_salt("agent_panel_scroll")
            .max_height((ui.available_height() - 78.0).max(200.0))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                // 1. 当前工作集
                ui.horizontal(|ui| {
                    let (lr, _) = ui.allocate_exact_size(Vec2::new(14.0, 14.0), egui::Sense::hover());
                    paint_icon(ui.painter(), lr, Icon::Layers, accent);
                    ui.label(RichText::new("当前工作集").strong().size(12.5).color(fg));
                    if !inputs_snapshot.is_empty() {
                        egui::Frame::new().fill(soft_bg).corner_radius(CornerRadius::same(9)).inner_margin(Margin::symmetric(6, 1)).show(ui, |ui| {
                            ui.label(RichText::new(format!("{}", inputs_snapshot.len())).size(10.5).color(accent));
                        });
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        if ui.small_button("关联数据库").on_hover_text("选择数据库连接并设置 GIS AI 授权级别").clicked() {
                            if self.gis_auth_conn_id.is_empty() {
                                self.gis_auth_conn_id = self.active_conn_id.clone().or_else(|| self.connections.first().map(|c| c.id.clone())).unwrap_or_default();
                            }
                            self.modal = ActiveModal::GisDbAuth;
                        }
                        if inputs_snapshot.is_empty() && ui.small_button("加载示例").on_hover_text("加载内置示范行政区与路网 GeoJSON，零配置立即体验 GIS AI 助手").clicked() {
                            match self.agent_session.load_sample_workspace() {
                                Ok(hs) => {
                                    if let Some(h) = hs.first() { self.agent_selected_handle = h.id.clone(); }
                                    self.agent_sample_loaded = true;
                                    preview_dirty = true;
                                    let msg = "已加载内置示范空间数据（行政区 L1 + 路网 L2），可点击下方示例指令直接体验！".to_string();
                                    self.status_text = msg.clone();
                                    self.push_toast(ToastKind::Success, msg);
                                }
                                Err(e) => self.push_toast(ToastKind::Error, format!("加载示例失败：{e}")),
                            }
                        }
                        if ui.small_button("选择文件").on_hover_text("选择本地矢量 / 栅格文件加入当前工作集").clicked() {
                            if let Some(paths) = rfd::FileDialog::new()
                                .add_filter("GIS", &["gpkg", "shp", "geojson", "geojsonl", "fgb", "kml", "tab", "tif", "tiff"])
                                .pick_files()
                            {
                                for p in paths {
                                    let ps = p.display().to_string();
                                    let lbl = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| ps.clone());
                                    let h = self.agent_session.register_file(ps, lbl);
                                    self.agent_selected_handle = h.id;
                                    preview_dirty = true;
                                }
                            }
                        }
                    });
                });
                ui.add_space(6.0);

                // Dashed workspace dropzone card
                let (dr, dresp) = ui.allocate_exact_size(Vec2::new(dw, 68.0), egui::Sense::click());
                let dresp = dresp.on_hover_text("点击选择或拖入矢量 / 栅格文件，或关联 PostGIS 数据库");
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
                    if let Some(paths) = rfd::FileDialog::new()
                        .add_filter("GIS", &["gpkg", "shp", "geojson", "geojsonl", "fgb", "kml", "tab", "tif", "tiff"])
                        .pick_files()
                    {
                        for p in paths {
                            let ps = p.display().to_string();
                            let lbl = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| ps.clone());
                            let h = self.agent_session.register_file(ps, lbl);
                            self.agent_selected_handle = h.id;
                            preview_dirty = true;
                        }
                    }
                }
                if !inputs_snapshot.is_empty() {
                    ui.add_space(4.0);
                    for h in &inputs_snapshot {
                        let active = self.agent_selected_handle == h.id;
                        let text = format!("{}: {} · {}", h.id, h.label, h.summary());
                        let resp = egui::Frame::new()
                            .fill(if active { soft_bg } else { Color32::TRANSPARENT })
                            .stroke(Stroke::new(1.0_f32, if active { accent } else { border_col }))
                            .corner_radius(CornerRadius::same(5))
                            .inner_margin(Margin::symmetric(7, 3))
                            .show(ui, |ui| {
                                ui.add(egui::Label::new(RichText::new(text).size(10.5).color(if active { accent } else { fg })).truncate().sense(egui::Sense::click()))
                            })
                            .inner;
                        if resp.clicked() {
                            self.agent_selected_handle = h.id.clone();
                        }
                    }
                }
                if self.agent_sample_loaded && !inputs_snapshot.is_empty() && !running {
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("示例指令：").size(10.5).color(muted));
                        for (title, preset) in gis_agent::sample_prompt_presets() {
                            if ui.small_button(title).on_hover_text(preset).clicked() {
                                self.agent_prompt = preset.to_string();
                            }
                        }
                    });
                }
                if !handles_snapshot.is_empty() {
                    ui.add_space(8.0);
                    egui::Frame::new()
                        .fill(card_bg)
                        .stroke(Stroke::new(1.0_f32, border_col))
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(Margin::same(10))
                        .show(ui, |ui| {
                            ui.set_width(dw - 16.0);
                            ui.horizontal(|ui| {
                                let arrow = if self.agent_preview_open { Icon::ChevronDown } else { Icon::ChevronRight };
                                let _ = tool_btn(ui, arrow, None, muted, false);
                                if ui
                                    .add(egui::Label::new(RichText::new("图层叠加预览").strong().size(12.0).color(fg)).sense(egui::Sense::click()))
                                    .on_hover_text(if self.agent_preview_open { "收起图层叠加预览" } else { "展开图层叠加预览" })
                                    .clicked()
                                {
                                    self.agent_preview_open = !self.agent_preview_open;
                                }
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    ui.label(RichText::new(format!("{} 层", handles_snapshot.len())).size(11.0).color(muted));
                                });
                            });
                            if self.agent_preview_open {
                                ui.add_space(4.0);
                                if self.agent_map_layers.is_empty() {
                                    ui.label(RichText::new("正在加载图层叠加预览…").size(11.0).color(muted));
                                } else {
                                    render_map_canvas_with_basemap(
                                        ui,
                                        &mut self.agent_map_state,
                                        &self.agent_map_layers,
                                        150.0,
                                        None,
                                        &mut self.tile_cache,
                                        &self.rt,
                                    );
                                }
                                ui.add_space(4.0);
                                for layer in self.agent_map_layers.iter_mut() {
                                    ui.horizontal(|ui| {
                                        let (sr, _) = ui.allocate_exact_size(Vec2::new(9.0, 9.0), egui::Sense::hover());
                                        ui.painter().rect_filled(sr, CornerRadius::same(2), layer.color);
                                        let mut vis = layer.visible;
                                        let count = layer.geometries.len();
                                        if antd_checkbox(ui, &mut vis, &format!("{}（{} 要素）", layer.name, count), dark).changed() {
                                            layer.visible = vis;
                                        }
                                    });
                                }
                            }
                        });
                }

                ui.add_space(8.0);

                // 2. Prompt Card
                let locked = inputs_snapshot.is_empty();
                egui::Frame::new()
                    .fill(card_bg)
                    .stroke(Stroke::new(1.0_f32, border_col))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::same(12))
                    .show(ui, |ui| {
                        ui.set_width(dw - 24.0);
                        egui::Frame::new()
                            .fill(subtle_bg)
                            .stroke(Stroke::new(1.0_f32, border_col))
                            .corner_radius(CornerRadius::same(6))
                            .inner_margin(Margin::symmetric(10, 6))
                            .show(ui, |ui| {
                                let hint = if locked {
                                    "未选择文件：当前仅允许纯知识问答，禁止数据处理 Run；请先选择工作集文件。".to_string()
                                } else if self.agent_auto_approve {
                                    "已开启自动批准全部操作：L2/L3 步骤将自动执行并记录日志，可在右上角随时关闭。".to_string()
                                } else {
                                    "仅可操作当前工作集句柄（L1/T1…）；L2 临时步骤默认展示确认卡片，L3 导出/入库必须确认。".to_string()
                                };
                                ui.label(RichText::new(hint).size(10.5).color(muted));
                            });
                        ui.add_space(6.0);
                        egui::Frame::new()
                            .fill(card_bg)
                            .stroke(Stroke::new(1.0_f32, border_col))
                            .corner_radius(CornerRadius::same(6))
                            .inner_margin(Margin::same(8))
                            .show(ui, |ui| {
                                let te = egui::TextEdit::multiline(&mut self.agent_prompt)
                                    .id(egui::Id::new("agent_prompt_input"))
                                    .frame(false)
                                    .desired_rows(3)
                                    .desired_width(f32::INFINITY)
                                    .hint_text(if locked {
                                        "未选择文件时仅可提问 GIS 知识问题；选择文件后可执行裁剪、缓冲、入库等操作..."
                                    } else {
                                        "例如：用行政区裁剪道路，统计长度并导出 CSV"
                                    });
                                let te_resp = ui.add(te);
                                let ctrl_enter = te_resp.has_focus() && ui.input(|i| i.modifiers.ctrl && i.key_pressed(egui::Key::Enter));
                                if ctrl_enter && !self.agent_prompt.trim().is_empty() && !running {
                                    do_send = true;
                                }
                            });
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            let btn_lbl = if locked { "提问" } else { "发送指令" };
                            let send_btn = egui::Button::new(RichText::new(btn_lbl).size(11.5).color(Color32::WHITE))
                                .fill(if self.agent_prompt.trim().is_empty() || running { muted } else { accent })
                                .stroke(Stroke::NONE)
                                .corner_radius(CornerRadius::same(6))
                                .min_size(Vec2::new(76.0, 26.0));
                            if ui
                                .add_enabled(!running && !self.agent_prompt.trim().is_empty(), send_btn)
                                .on_hover_text(if locked {
                                    "提问当前 GIS 问题（未选择工作集文件时仅支持知识问答）"
                                } else {
                                    "发送指令并生成受控执行计划"
                                })
                                .clicked()
                            {
                                do_send = true;
                            }
                            if running {
                                if ui.add(egui::Button::new(RichText::new("停止").size(11.5).color(BRAND_DANGER)).stroke(Stroke::new(1.0_f32, BRAND_DANGER)).corner_radius(CornerRadius::same(6)).min_size(Vec2::new(56.0, 26.0))).on_hover_text("中止当前 GIS AI 运行").clicked() {
                                    self.agent_session.abort_run("用户中止运行");
                                }
                                if ui.add(egui::Button::new(RichText::new("本步结束后暂停").size(11.0).color(fg)).stroke(Stroke::new(1.0_f32, border_strong)).corner_radius(CornerRadius::same(6)).min_size(Vec2::new(116.0, 26.0))).on_hover_text("当前步骤完成后暂停执行计划").clicked() {
                                    self.agent_session.request_pause();
                                }
                            }
                        });
                        if running {
                            ui.add_space(4.0);
                            ui.horizontal(|ui| {
                                ui.add(egui::TextEdit::singleline(&mut self.agent_steer_text).desired_width((dw - 110.0).max(120.0)).hint_text("运行中纠偏指令（如：先只抽样 1000 条测试入库）"));
                                if ui.small_button("纠偏").on_hover_text("向运行中的任务发送纠偏指令").clicked() {
                                    self.agent_session.steer(&self.agent_steer_text);
                                    self.agent_steer_text.clear();
                                }
                            });
                        }
                    });

                ui.add_space(8.0);

                // 3. Pending checkpoint card(s)
                for (cp_idx, cp) in &pending_checkpoints {
                    let kind_label = if cp.option_continue {
                        "暂停确认"
                    } else if cp.risk == RiskLevel::L3 {
                        "L3 写入确认"
                    } else if cp.kind == "ambiguity" {
                        "需人工决策"
                    } else {
                        "执行计划确认"
                    };
                    let kind_col = if cp.risk == RiskLevel::L3 { BRAND_DANGER } else { BRAND_WARN };
                    egui::Frame::new()
                        .fill(if dark { Color32::from_rgb(0x2F, 0x28, 0x1A) } else { Color32::from_rgb(0xFF, 0xFA, 0xEB) })
                        .stroke(Stroke::new(1.0_f32, kind_col))
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(Margin::same(10))
                        .show(ui, |ui| {
                            ui.set_width(dw - 20.0);
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(if cp.title.is_empty() { "等待用户确认" } else { cp.title.as_str() }).strong().size(12.0).color(fg));
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    ui.colored_label(kind_col, RichText::new(format!("[{kind_label}]")).size(10.5));
                                });
                            });
                            ui.add(egui::Label::new(RichText::new(&cp.summary).size(11.0).color(muted)).wrap());
                            for w in &cp.warnings {
                                ui.label(RichText::new(format!("• {w}")).size(10.5).color(BRAND_WARN));
                            }
                            ui.add_space(4.0);
                            ui.horizontal(|ui| {
                                if antd_button(ui, if cp.option_continue { "继续执行" } else { "批准执行" }, Some(Icon::Play), BtnKind::Primary, dark)
                                    .on_hover_text(if cp.option_continue { "继续执行后续步骤" } else { "批准并执行当前等待确认的步骤" })
                                    .clicked()
                                {
                                    resolve_cp = Some((*cp_idx, true));
                                }
                                if antd_button(ui, "拒绝", None, BtnKind::Danger, dark)
                                    .on_hover_text("拒绝并跳过当前等待确认的步骤")
                                    .clicked()
                                {
                                    resolve_cp = Some((*cp_idx, false));
                                }
                            });
                        });
                    ui.add_space(6.0);
                }

                // 4. Flow timeline card
                egui::Frame::new()
                    .fill(card_bg)
                    .stroke(Stroke::new(1.0_f32, border_col))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::same(12))
                    .show(ui, |ui| {
                        ui.set_width(dw - 24.0);
                        ui.horizontal(|ui| {
                            let arrow = if self.agent_timeline_open { Icon::ChevronDown } else { Icon::ChevronRight };
                            let _ = tool_btn(ui, arrow, None, muted, false);
                            if ui
                                .add(egui::Label::new(RichText::new("流程时间线").strong().size(12.0).color(fg)).sense(egui::Sense::click()))
                                .on_hover_text(if self.agent_timeline_open { "收起流程时间线" } else { "展开流程时间线" })
                                .clicked()
                            {
                                self.agent_timeline_open = !self.agent_timeline_open;
                            }
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                ui.label(RichText::new(format!("{} 步", plan_snapshot.len())).size(11.0).color(muted));
                            });
                        });
                        if self.agent_timeline_open {
                            ui.add_space(6.0);
                            if plan_snapshot.is_empty() {
                                let (er, _) = ui.allocate_exact_size(Vec2::new(dw - 24.0, 44.0), egui::Sense::hover());
                                ui.painter().rect_filled(er, CornerRadius::same(6), subtle_bg);
                                draw_dashed_rect(ui.painter(), er, border_col);
                                ui.painter().text(er.center(), egui::Align2::CENTER_CENTER, "执行计划将在 Agent 探测与规划后显示。", FontId::proportional(11.0), muted);
                            } else {
                                for (idx, step) in plan_snapshot.iter().enumerate() {
                                    let status_col = match step.status {
                                        PlanStepStatus::Completed => BRAND_EMERALD,
                                        PlanStepStatus::Running => accent,
                                        PlanStepStatus::WaitingApproval => BRAND_WARN,
                                        PlanStepStatus::Failed => BRAND_DANGER,
                                        _ => muted,
                                    };
                                    let risk_col = match step.risk {
                                        RiskLevel::L1 => BRAND_EMERALD,
                                        RiskLevel::L2 => accent,
                                        RiskLevel::L3 => BRAND_WARN,
                                    };
                                    let risk_lbl = match step.risk { RiskLevel::L1 => "L1", RiskLevel::L2 => "L2", RiskLevel::L3 => "L3" };
                                    egui::Frame::new()
                                        .fill(subtle_bg)
                                        .stroke(Stroke::new(1.0_f32, border_col))
                                        .corner_radius(CornerRadius::same(6))
                                        .inner_margin(Margin::same(8))
                                        .show(ui, |ui| {
                                            ui.set_width(dw - 40.0);
                                            ui.horizontal_wrapped(|ui| {
                                                ui.spacing_mut().item_spacing.x = 5.0;
                                                egui::Frame::new().fill(soft_bg).corner_radius(CornerRadius::same(9)).inner_margin(Margin::symmetric(5, 1)).show(ui, |ui| {
                                                    ui.label(RichText::new(format!("{}", idx + 1)).size(10.0).color(accent));
                                                });
                                                ui.label(RichText::new(&step.title).strong().size(11.5).color(fg));
                                                ui.colored_label(risk_col, RichText::new(risk_lbl).size(10.0));
                                                ui.colored_label(status_col, RichText::new(step.status.label()).size(10.0));
                                                if let Some(ms) = step.duration_ms {
                                                    ui.label(RichText::new(format!("{:.2}s", ms as f64 / 1000.0)).size(10.0).color(muted));
                                                }
                                            });
                                            let inputs = step.input_handles.join(" + ");
                                            let flow = if let Some(out) = &step.output_handle {
                                                format!("{}{}──{}──▶ {out}", inputs, if inputs.is_empty() { "" } else { " " }, step.tool_name.trim_start_matches("gis_"))
                                            } else if !inputs.is_empty() {
                                                format!("{inputs} ──{}", step.tool_name.trim_start_matches("gis_"))
                                            } else {
                                                step.tool_name.clone()
                                            };
                                            ui.horizontal_wrapped(|ui| {
                                                ui.label(RichText::new(&step.tool_name).monospace().size(10.5).color(muted));
                                                ui.label(RichText::new(flow).monospace().size(10.5).color(muted));
                                            });
                                            if let Some(summary) = &step.summary {
                                                ui.add(egui::Label::new(RichText::new(summary).size(11.0).color(if step.status == PlanStepStatus::Failed { BRAND_DANGER } else { fg })).wrap());
                                            }
                                            for w in &step.warnings {
                                                ui.label(RichText::new(format!("⚠ {w}")).size(10.5).color(BRAND_WARN));
                                            }
                                            if step.status == PlanStepStatus::Running {
                                                let p = step.percent.unwrap_or(10.0) / 100.0;
                                                let (pr, _) = ui.allocate_exact_size(Vec2::new((dw - 56.0).max(100.0), 4.0), egui::Sense::hover());
                                                ui.painter().rect_filled(pr, CornerRadius::same(2), border_col);
                                                let fill = egui::Rect::from_min_size(pr.min, Vec2::new(pr.width() * p.clamp(0.0, 1.0), pr.height()));
                                                ui.painter().rect_filled(fill, CornerRadius::same(2), accent);
                                            }
                                        });
                                    ui.add_space(5.0);
                                }
                            }
                        }
                    });

                ui.add_space(8.0);

                // 5. Outputs (temporary layers)
                if !outputs_snapshot.is_empty() {
                    egui::Frame::new()
                        .fill(card_bg)
                        .stroke(Stroke::new(1.0_f32, border_col))
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(Margin::same(12))
                        .show(ui, |ui| {
                            ui.set_width(dw - 24.0);
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("产出（临时图层）").strong().size(12.0).color(fg));
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    ui.label(RichText::new(format!("{} 个", outputs_snapshot.len())).size(11.0).color(muted));
                                });
                            });
                            ui.add_space(4.0);
                            for h in &outputs_snapshot {
                                ui.horizontal_wrapped(|ui| {
                                    ui.colored_label(accent, RichText::new(&h.id).monospace().size(10.5));
                                    ui.label(RichText::new(&h.label).strong().size(11.0).color(fg));
                                    ui.label(RichText::new(h.summary()).size(10.5).color(muted));
                                    if ui.small_button("复制路径").on_hover_text("复制产出文件路径到剪贴板").clicked() {
                                        ui.ctx().copy_text(h.path.clone());
                                    }
                                });
                                ui.add(egui::Label::new(RichText::new(&h.path).monospace().size(10.0).color(muted)).truncate());
                                ui.add_space(3.0);
                            }
                        });
                    ui.add_space(8.0);
                }

                // 6. Pipeline templates card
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
                                ui.label(RichText::new(format!("{} 个", templates_snapshot.len())).size(11.0).color(muted));
                            });
                        });
                        if self.agent_session.plan_all_completed() && !running {
                            ui.add_space(4.0);
                            ui.horizontal(|ui| {
                                ui.add(egui::TextEdit::singleline(&mut self.agent_template_name).desired_width((dw - 130.0).max(100.0)).hint_text("模板名称（保存后可在任意匹配输入的会话复用）"));
                                if ui.small_button("保存为模板").on_hover_text("将本次成功流水线保存为可复用模板").clicked() {
                                    match self.agent_session.save_template(&self.agent_template_name.clone()) {
                                        Ok(()) => {
                                            self.agent_template_name.clear();
                                            persist_agent_state = true;
                                            self.push_toast(ToastKind::Success, "已保存流水线模板");
                                        }
                                        Err(e) => self.push_toast(ToastKind::Warning, e),
                                    }
                                }
                            });
                        }
                        if templates_snapshot.is_empty() {
                            ui.add_space(6.0);
                            let (er, _) = ui.allocate_exact_size(Vec2::new(dw - 24.0, 44.0), egui::Sense::hover());
                            ui.painter().rect_filled(er, CornerRadius::same(6), subtle_bg);
                            draw_dashed_rect(ui.painter(), er, border_col);
                            ui.painter().text(er.center(), egui::Align2::CENTER_CENTER, "暂无已保存模板；成功运行后可一键保存。", FontId::proportional(11.0), muted);
                        } else {
                            ui.add_space(4.0);
                            for tpl in &templates_snapshot {
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new(&tpl.name).strong().size(11.0).color(fg));
                                    ui.label(RichText::new(format!("{} 步", tpl.steps.len())).size(10.5).color(muted));
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        if ui.small_button("运行").on_hover_text("使用该模板重新执行流水线").clicked() {
                                            run_template_id = Some(tpl.id.clone());
                                        }
                                    });
                                });
                            }
                        }
                    });

                // Optional expandable 54-tool catalog
                if self.agent_show_tools_catalog {
                    ui.add_space(8.0);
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
                            for t in all_tool_descriptors() {
                                if let Some(c) = self.agent_category_filter {
                                    if t.category != c { continue; }
                                }
                                if !term.is_empty() && !t.name.contains(&term) && !t.description.to_ascii_lowercase().contains(&term) { continue; }
                                ui.horizontal(|ui| {
                                    let rc = match t.risk { RiskLevel::L1 => BRAND_EMERALD, RiskLevel::L2 => accent, RiskLevel::L3 => BRAND_WARN };
                                    ui.colored_label(rc, RichText::new(format!("[{}]", t.risk.as_str())).size(10.5));
                                    ui.label(RichText::new(t.name).monospace().size(10.5).color(fg));
                                    ui.add(egui::Label::new(RichText::new(t.description).size(10.0).color(muted)).truncate());
                                    if ui
                                        .small_button(if t.risk == RiskLevel::L3 { "审批" } else { "运行" })
                                        .on_hover_text(format!(
                                            "{}工具 {}",
                                            if t.risk == RiskLevel::L3 { "审批并运行 L3 " } else { "立即运行" },
                                            t.name
                                        ))
                                        .clicked()
                                    {
                                        manual_tool_run = Some(t.name);
                                    }
                                });
                            }
                        });
                }
            });

        // 7. Bottom live log console bar (fixed under the scroll area)
        ui.add_space(4.0);
        egui::Frame::new()
            .fill(card_bg)
            .stroke(Stroke::new(1.0_f32, border_col))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::symmetric(10, 6))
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
                        if tool_btn(ui, if self.agent_console_open { Icon::ChevronDown } else { Icon::ChevronUp }, None, muted, false)
                            .on_hover_text(if self.agent_console_open { "收起实时日志控制台" } else { "展开实时日志控制台" })
                            .clicked()
                        {
                            self.agent_console_open = !self.agent_console_open;
                        }
                    });
                });
                if self.agent_console_open && !self.agent_session.logs.is_empty() {
                    ui.separator();
                    ScrollArea::vertical().id_salt("agent_console_logs").max_height(100.0).stick_to_bottom(false).show(ui, |ui| {
                        for l in self.agent_session.logs.iter().rev().take(80) {
                            ui.label(RichText::new(l).monospace().size(10.0).color(muted));
                        }
                    });
                }
            });

        // Apply deferred actions after all UI closures release borrows.
        if let Some(hist_idx) = backfill_history {
            if let Some(entry) = self.agent_session.history.get(hist_idx).cloned() {
                for file in &entry.files {
                    if !self.agent_session.handles.values().any(|h| !h.is_temp && h.path == *file) {
                        let lbl = std::path::Path::new(file).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| file.clone());
                        let h = self.agent_session.register_file(file.clone(), lbl);
                        self.agent_selected_handle = h.id;
                    }
                }
                self.agent_prompt = entry.prompt;
                self.agent_history_open = false;
            }
        }
        if do_send {
            let cmd = self.agent_prompt.trim().to_string();
            preview_dirty = true;
            if !cmd.is_empty() {
                if inputs_snapshot.is_empty() {
                    let ts = chrono::Local::now().format("%H:%M:%S");
                    let reply = format!(
                        "{ts} [AGENT] 未选择工作集文件：仅支持 GIS 知识问答。请在“GIS 数据交换”或“数据库连接”中加载矢量/空间表后再执行数据处理。"
                    );
                    self.agent_session.logs.push(reply);
                    self.agent_session.history.push(gis_agent::AgentHistoryEntry {
                        id: Uuid::new_v4().to_string(),
                        timestamp: chrono::Utc::now().to_rfc3339(),
                        prompt: cmd.clone(),
                        files: Vec::new(),
                    });
                    self.agent_prompt.clear();
                } else {
                    let selected = self.agent_selected_handle.clone();
                    if !self.ai_settings.api_key.trim().is_empty() && !self.agent_model_planning {
                        match self.agent_session.begin_run(&cmd) {
                            Ok(()) => {
                                self.agent_prompt.clear();
                                self.agent_session.logs.push("[AGENT] 正在请求已配置模型生成受控执行计划…".into());
                                self.agent_model_planning = true;
                                self.agent_timeline_open = true;
                                self.agent_console_open = true;
                                let settings = self.ai_settings.clone();
                                let snapshot = self.agent_session.clone();
                                let tx = self.tx.clone();
                                let prompt_c = cmd.clone();
                                let preferred_c = selected.clone();
                                self.rt.spawn(async move {
                                    let result = snapshot.request_model_plan(&settings, &prompt_c).await;
                                    let _ = tx.send(BgEvent::GisAgentModelPlanDone { prompt: prompt_c, preferred: preferred_c, result });
                                });
                            }
                            Err(e) => self.push_toast(ToastKind::Warning, e),
                        }
                    } else {
                        match self.agent_session.start_plan(&cmd, &selected) {
                            Ok(()) => {
                                self.agent_prompt.clear();
                                self.step_gis_agent_plan();
                                self.agent_timeline_open = true;
                                self.agent_console_open = true;
                            }
                            Err(e) => self.push_toast(ToastKind::Warning, e),
                        }
                    }
                }
            }
        }
        if let Some((cp_idx, ok)) = resolve_cp {
            self.agent_session.resolve_checkpoint(cp_idx, ok);
            self.step_gis_agent_plan();
            preview_dirty = true;
        }
        if let Some(tpl_id) = run_template_id.clone() {
            match self.agent_session.run_template(&tpl_id) {
                Ok(()) => {
                    self.step_gis_agent_plan();
                    preview_dirty = true;
                    self.agent_timeline_open = true;
                    self.agent_console_open = true;
                }
                Err(e) => self.push_toast(ToastKind::Warning, e),
            }
        }
        if let Some(tool) = manual_tool_run {
            let hid = self.agent_selected_handle.clone();
            match self.agent_session.run_single_tool(tool, &hid) {
                Ok(()) => {
                    self.step_gis_agent_plan();
                    preview_dirty = true;
                    self.agent_timeline_open = true;
                    self.agent_console_open = true;
                }
                Err(e) => self.push_toast(ToastKind::Warning, e),
            }
        }
        if preview_dirty {
            self.refresh_agent_preview();
        }
        if do_send || persist_agent_state {
            save_agent_state(&self.store, self.agent_auto_approve, &self.agent_session);
        }
        if do_send || resolve_cp.is_some() || run_template_id.is_some() || manual_tool_run.is_some() || backfill_history.is_some() || persist_agent_state || preview_dirty {
            ui.ctx().request_repaint();
        }
    }

    fn persist_bi_charts_store(&self) {
        let configs: Vec<BiChartConfig> = self.bi_saved_charts.iter().map(saved_chart_to_config).collect();
        let _ = self.store.save_bi_charts(&configs);
    }

    fn trigger_automation(&mut self, task_id: &str) {
        if self.auto_running.contains(task_id) {
            return;
        }
        let Some(task) = self.automations.iter().find(|t| t.id == task_id).cloned() else {
            return;
        };
        self.auto_running.insert(task_id.to_string());
        if let Some(t) = self.automations.iter_mut().find(|t| t.id == task_id) {
            t.last_run_at = Some(Utc::now());
            t.last_status = Some("运行中...".into());
        }
        let _ = self.store.save_automations(&self.automations);
        self.status_text = format!("正在执行自动化任务：{}", task.name);
        let tx = self.tx.clone();
        let conns = self.connections.clone();
        let id = task.id.clone();
        self.rt.spawn(async move {
            let result = automation_runtime::run_task_once(&task, &conns).await;
            let _ = tx.send(BgEvent::AutomationDone { task_id: id, result });
        });
    }

    fn tick_automations(&mut self) {
        let now = Utc::now();
        let due: Vec<String> = self
            .automations
            .iter()
            .filter(|t| automation_runtime::task_is_due(t, now) && !self.auto_running.contains(&t.id))
            .map(|t| t.id.clone())
            .collect();
        for id in due {
            self.trigger_automation(&id);
        }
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
                let ssh_enabled = ctx.data_mut(|d| *d.get_temp_mut_or(ssh_id, false));
                let is_edit = self.editing_conn_id.is_some();

                let closed = antd_modal_show(
                    ctx,
                    "connection_form_modal",
                    500.0,
                    Some(Icon::Database),
                    if is_edit { "编辑数据库连接" } else { "新建数据库连接" },
                    Some("PostgreSQL · MySQL · MariaDB · SQLite · SQL Server · MongoDB"),
                    dark,
                    |ui| {
                        let full_w = 460.0_f32;
                        let half_w = 224.0_f32;
                        // AntD vertical Form.Item rhythm (24px item margin) gives the
                        // desktop dialog its ~703px logical height.
                        ui.spacing_mut().item_spacing.y = 15.0;

                        antd_field_label(ui, "连接名称", true, dark);
                        antd_input(ui, &mut self.new_conn_name, "例如：开发数据库", full_w, false, dark);

                        antd_field_label(ui, "数据库类型", true, dark);
                        let engine_label = connection_engine_label(self.new_conn_engine);
                        let prev_engine = self.new_conn_engine;
                        antd_select(ui, "modal_eng_cb", engine_label, full_w, dark, |ui| {
                            for e in [
                                DatabaseEngine::Postgres, DatabaseEngine::Mysql, DatabaseEngine::Mariadb,
                                DatabaseEngine::Sqlserver, DatabaseEngine::Oracle, DatabaseEngine::Mongodb, DatabaseEngine::Sqlite,
                            ] {
                                ui.selectable_value(&mut self.new_conn_engine, e, connection_engine_label(e));
                            }
                        });
                        if self.new_conn_engine != prev_engine {
                            if let Some(port) = self.new_conn_engine.default_port() {
                                self.new_conn_port = port.to_string();
                            }
                            if self.new_conn_engine == DatabaseEngine::Oracle {
                                self.new_conn_db = "FREEPDB1".into();
                            }
                            if matches!(self.new_conn_engine, DatabaseEngine::Sqlite | DatabaseEngine::Mongodb) {
                                self.new_conn_ssh_enabled = false;
                            }
                        }

                        if self.new_conn_engine == DatabaseEngine::Mongodb {
                            antd_field_label(ui, "MongoDB URI", true, dark);
                            let uri_hint = if is_edit {
                                "URI 已加密保存，留空则保持不变"
                            } else {
                                "mongodb://user:password@127.0.0.1:27017/?authSource=admin"
                            };
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                antd_input(ui, &mut self.new_conn_uri, uri_hint, full_w - 36.0, !show_pw, dark);
                                if antd_icon_btn(ui, if show_pw { Icon::EyeOff } else { Icon::Eye }, dark)
                                    .on_hover_text(if show_pw { "隐藏 URI" } else { "显示 URI" })
                                    .clicked()
                                {
                                    show_pw = !show_pw;
                                }
                            });
                            antd_field_label(ui, "默认数据库（可选）", false, dark);
                            antd_input(ui, &mut self.new_conn_db, "也可使用 URI 路径中的数据库名", full_w, false, dark);
                            antd_alert(ui, AlertKind::Info, "MongoDB URI（包含认证信息）由本机系统安全存储加密，解密仅在主进程中进行。", dark);
                        } else if self.new_conn_engine == DatabaseEngine::Sqlite {
                            antd_field_label(ui, "数据库文件", true, dark);
                            antd_input(ui, &mut self.new_conn_path, "C:\\data\\sample.sqlite", full_w, false, dark);
                        } else {
                            let is_pg = self.new_conn_engine == DatabaseEngine::Postgres;
                            let is_ora = self.new_conn_engine == DatabaseEngine::Oracle;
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
                                    antd_field_label(ui, if is_ora { "服务名" } else { "默认数据库" }, is_pg || is_ora, dark);
                                    let db_hint = if is_ora { "FREEPDB1" } else if is_pg { "postgres" } else { "留空以选择数据库" };
                                    antd_input(ui, &mut self.new_conn_db, db_hint, half_w, false, dark);
                                });
                                ui.vertical(|ui| {
                                    antd_field_label(ui, "用户名", true, dark);
                                    let user_hint = if is_pg { "postgres" } else if is_ora { "SYSTEM 或普通用户" } else { "数据库用户" };
                                    antd_input(ui, &mut self.new_conn_user, user_hint, half_w, false, dark);
                                });
                            });
                            antd_field_label(ui, "密码 · 留空保留现有密码", false, dark);
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                let pw_hint = if is_edit { "已安全保存，留空则保持不变" } else { "密码将由系统安全存储加密" };
                                antd_input(ui, &mut self.new_conn_pass, pw_hint, full_w - 36.0, !show_pw, dark);
                                if antd_icon_btn(ui, if show_pw { Icon::EyeOff } else { Icon::Eye }, dark)
                                    .on_hover_text(if show_pw { "隐藏密码" } else { "显示密码" })
                                    .clicked()
                                {
                                    show_pw = !show_pw;
                                }
                            });
                            let supports_tls = matches!(
                                self.new_conn_engine,
                                DatabaseEngine::Postgres | DatabaseEngine::Mysql | DatabaseEngine::Mariadb
                            );
                            if supports_tls {
                                antd_field_label(ui, "TLS 模式", false, dark);
                                let tls_lbl = tls_mode.clone();
                                antd_select(ui, "modal_tls_cb", &tls_lbl, full_w, dark, |ui| {
                                    for m in [
                                        "不使用 TLS（明文）",
                                        "TLS（不校验服务器证书）",
                                        "TLS + 校验证书链",
                                        "TLS + 校验证书链与主机名",
                                    ] {
                                        ui.selectable_value(&mut tls_mode, m.to_string(), m);
                                    }
                                });
                                let help = match tls_mode.as_str() {
                                    "TLS（不校验服务器证书）" => "连接已加密，但不校验服务器证书。自签证书的集群（如托管 Citus）需要此模式。",
                                    "TLS + 校验证书链" => "校验证书链，但校验证书中的主机名。可在下方指定 CA 证书。",
                                    "TLS + 校验证书链与主机名" => "完整校验证书链与主机名。可在下方指定 CA 证书。",
                                    _ => "连接不加密，仅用于本机或受信任内网。",
                                };
                                ui.label(RichText::new(help).size(11.0).color(Color32::from_rgb(0x66, 0x73, 0x6A)));
                                if tls_mode == "TLS（不校验服务器证书）" {
                                    antd_alert(ui, AlertKind::Warning, "TLS 已加密，但不校验服务器证书。适用于使用自签证书的集群（如托管 Citus），无法防止主动中间人攻击。", dark);
                                }
                                if parse_tls_mode(&tls_mode).1 != storage_core::TlsMode::Disable {
                                    antd_field_label(ui, "证书颁发机构 (CA) · PEM", false, dark);
                                    egui::Frame::new()
                                        .fill(if dark { Color32::from_rgb(0x1B, 0x21, 0x1F) } else { Color32::WHITE })
                                        .stroke(Stroke::new(1.0_f32, if dark { Color32::from_rgb(0x3A, 0x44, 0x40) } else { Color32::from_rgb(0xD9, 0xE0, 0xD9) }))
                                        .corner_radius(CornerRadius::same(6))
                                        .inner_margin(Margin::symmetric(8, 6))
                                        .show(ui, |ui| {
                                            ui.set_width(full_w - 16.0);
                                            ScrollArea::vertical().id_salt("conn_tls_ca_scroll").max_height(64.0).show(ui, |ui| {
                                                ui.add(egui::TextEdit::multiline(&mut self.new_conn_tls_ca_pem).code_editor().frame(false).desired_rows(3).desired_width(f32::INFINITY).hint_text("-----BEGIN CERTIFICATE-----"));
                                            });
                                        });
                                    ui.label(RichText::new("粘贴集群使用的 CA 证书（PEM，可包含多张）；留空时使用系统/WebPKI 信任库。").size(10.5).color(Color32::from_rgb(0x66, 0x73, 0x6A)));
                                    egui::CollapsingHeader::new("客户端证书（可选，mTLS）")
                                        .id_salt("conn_tls_client_cert_section")
                                        .default_open(!self.new_conn_tls_client_cert.is_empty() || !self.new_conn_tls_client_key.is_empty())
                                        .show(ui, |ui| {
                                            antd_field_label(ui, "客户端证书 · PEM", false, dark);
                                            ui.add(egui::TextEdit::multiline(&mut self.new_conn_tls_client_cert).code_editor().desired_rows(2).desired_width(full_w).hint_text("-----BEGIN CERTIFICATE-----"));
                                            antd_field_label(ui, "客户端私钥 · PEM", false, dark);
                                            ui.add(egui::TextEdit::multiline(&mut self.new_conn_tls_client_key).code_editor().desired_rows(2).desired_width(full_w).hint_text("-----BEGIN PRIVATE KEY-----"));
                                            antd_field_label(ui, "私钥口令（如有）", false, dark);
                                            antd_input(ui, &mut self.new_conn_tls_client_key_pass, "可留空", full_w, true, dark);
                                        });
                                }
                            }
                            if self.new_conn_engine == DatabaseEngine::Sqlserver {
                                antd_checkbox(ui, &mut self.new_conn_encrypt, "加密连接", dark);
                                antd_checkbox(ui, &mut self.new_conn_trust_cert, "信任服务器证书（适用于本地测试证书）", dark);
                            }
                            if self.new_conn_engine != DatabaseEngine::Mongodb {
                                antd_checkbox(ui, &mut self.new_conn_ssh_enabled, "通过 SSH 隧道连接", dark);
                            }
                            if self.new_conn_ssh_enabled {
                                let _ = ssh_enabled;
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 12.0;
                                    ui.vertical(|ui| {
                                        antd_field_label(ui, "SSH 主机", true, dark);
                                        antd_input(ui, &mut self.new_conn_ssh_host, "bastion.example.com", half_w, false, dark);
                                    });
                                    ui.vertical(|ui| {
                                        antd_field_label(ui, "SSH 端口", true, dark);
                                        antd_input(ui, &mut self.new_conn_ssh_port, "22", half_w, false, dark);
                                    });
                                });
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 12.0;
                                    ui.vertical(|ui| {
                                        antd_field_label(ui, "SSH 用户名", true, dark);
                                        antd_input(ui, &mut self.new_conn_ssh_user, "root", half_w, false, dark);
                                    });
                                    ui.vertical(|ui| {
                                        antd_field_label(ui, "SSH 认证方式", true, dark);
                                        let auth_lbl = if self.new_conn_ssh_auth_mode == "key" { "私钥" } else { "密码" };
                                        antd_select(ui, "modal_ssh_auth_cb", auth_lbl, half_w, dark, |ui| {
                                            ui.selectable_value(&mut self.new_conn_ssh_auth_mode, "password".into(), "密码");
                                            ui.selectable_value(&mut self.new_conn_ssh_auth_mode, "key".into(), "私钥");
                                        });
                                    });
                                });
                                antd_field_label(ui, "SSH 主机指纹（可选，SHA256:…）", false, dark);
                                antd_input(ui, &mut self.new_conn_ssh_fingerprint, "SHA256:xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx", full_w, false, dark);
                                ui.label(RichText::new("填写后将用 ssh-keyscan/ssh-keygen 校验收到的服务器公钥指纹，匹配才建立隧道。").size(10.5).color(Color32::from_rgb(0x66, 0x73, 0x6A)));
                                if self.new_conn_ssh_auth_mode == "key" {
                                    antd_field_label(ui, "SSH 私钥 · 粘贴 OpenSSH/PEM", true, dark);
                                    ScrollArea::vertical().id_salt("conn_ssh_key_scroll").max_height(72.0).show(ui, |ui| {
                                        ui.add(
                                            egui::TextEdit::multiline(&mut self.new_conn_ssh_private_key)
                                                .code_editor()
                                                .desired_rows(3)
                                                .desired_width(full_w)
                                                .hint_text("-----BEGIN OPENSSH PRIVATE KEY-----"),
                                        );
                                    });
                                    ui.horizontal(|ui| {
                                        if antd_button(ui, "选择私钥文件…", Some(Icon::FolderOpen), BtnKind::Default, dark).clicked() {
                                            if let Some(p) = rfd::FileDialog::new().pick_file() {
                                                if let Ok(text) = std::fs::read_to_string(&p) {
                                                    self.new_conn_ssh_private_key = text;
                                                }
                                                self.new_conn_ssh_key_path = p.display().to_string();
                                            }
                                        }
                                        if !self.new_conn_ssh_key_path.trim().is_empty() {
                                            ui.label(RichText::new(format!("文件：{}", self.new_conn_ssh_key_path)).size(10.5).color(Color32::from_rgb(0x66, 0x73, 0x6A)));
                                        }
                                    });
                                    antd_field_label(ui, "私钥口令（如有）", false, dark);
                                    antd_input(ui, &mut self.new_conn_ssh_passphrase, "可留空（建议使用 ssh-agent 管理带口令私钥）", full_w, true, dark);
                                } else {
                                    antd_field_label(ui, "SSH 密码", false, dark);
                                    antd_input(ui, &mut self.new_conn_ssh_pass, if is_edit { "已安全保存，留空则保持不变" } else { "SSH 密码将加密保存在本机" }, full_w, true, dark);
                                }
                            }
                            antd_alert(ui, AlertKind::Info, "连接配置由本机系统安全存储加密后保存在用户目录。", dark);
                        }
                        if let Some((ok, ref msg)) = self.conn_form_test_result {
                            ui.add_space(4.0);
                            let kind = if ok { AlertKind::Success } else { AlertKind::Danger };
                            let prefix = if ok { "连接测试通过：" } else { "连接测试失败：" };
                            antd_alert(ui, kind, &format!("{prefix}{msg}"), dark);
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

                let (parsed_ssl, parsed_tls) = parse_tls_mode(&tls_mode);
                ctx.data_mut(|d| {
                    d.insert_temp(show_pw_id, show_pw);
                    d.insert_temp(tls_id, tls_mode);
                    d.insert_temp(ssh_id, self.new_conn_ssh_enabled);
                });

                let existing_conn = self
                    .editing_conn_id
                    .as_deref()
                    .and_then(|eid| self.connections.iter().find(|c| c.id == eid));
                let existing_pw = existing_conn.and_then(|c| c.password.clone());
                let existing_ssh = existing_conn.and_then(|c| c.ssh.clone());
                let effective_pw = if self.new_conn_pass.is_empty() && is_edit {
                    existing_pw.clone()
                } else {
                    Some(self.new_conn_pass.clone())
                };
                let effective_uri = if self.new_conn_engine == DatabaseEngine::Mongodb {
                    if self.new_conn_uri.trim().is_empty() && is_edit {
                        existing_conn.and_then(|c| c.uri.clone())
                    } else if self.new_conn_uri.trim().is_empty() {
                        None
                    } else {
                        Some(self.new_conn_uri.trim().to_string())
                    }
                } else {
                    None
                };
                let existing_ca = existing_conn.and_then(|c| c.tls_ca_pem.clone());
                let tls_ca_pem = if self.new_conn_tls_ca_pem.trim().is_empty() && is_edit {
                    existing_ca
                } else if self.new_conn_tls_ca_pem.trim().is_empty() {
                    None
                } else {
                    Some(self.new_conn_tls_ca_pem.trim().to_string())
                };
                let existing_cert = existing_conn.and_then(|c| c.tls_client_cert_pem.clone());
                let tls_client_cert_pem = if self.new_conn_tls_client_cert.trim().is_empty() && is_edit {
                    existing_cert
                } else if self.new_conn_tls_client_cert.trim().is_empty() {
                    None
                } else {
                    Some(self.new_conn_tls_client_cert.trim().to_string())
                };
                let existing_key = existing_conn.and_then(|c| c.tls_client_key_pem.clone());
                let tls_client_key_pem = if self.new_conn_tls_client_key.trim().is_empty() && is_edit {
                    existing_key
                } else if self.new_conn_tls_client_key.trim().is_empty() {
                    None
                } else {
                    Some(self.new_conn_tls_client_key.trim().to_string())
                };
                let existing_key_pass = existing_conn.and_then(|c| c.tls_client_key_passphrase.clone());
                let tls_client_key_passphrase = if self.new_conn_tls_client_key_pass.trim().is_empty() && is_edit {
                    existing_key_pass
                } else if self.new_conn_tls_client_key_pass.trim().is_empty() {
                    None
                } else {
                    Some(self.new_conn_tls_client_key_pass.clone())
                };
                let effective_ssh = if self.new_conn_ssh_enabled && !self.new_conn_ssh_host.trim().is_empty() {
                    let ssh_pw = if self.new_conn_ssh_auth_mode == "password" {
                        if self.new_conn_ssh_pass.is_empty() && is_edit {
                            existing_ssh.as_ref().and_then(|s| s.password.clone())
                        } else if self.new_conn_ssh_pass.is_empty() {
                            None
                        } else {
                            Some(self.new_conn_ssh_pass.clone())
                        }
                    } else {
                        None
                    };
                    let ssh_key = if self.new_conn_ssh_auth_mode == "key" && !self.new_conn_ssh_key_path.trim().is_empty() {
                        Some(self.new_conn_ssh_key_path.trim().to_string())
                    } else {
                        None
                    };
                    let ssh_pp = if self.new_conn_ssh_auth_mode == "key" {
                        if self.new_conn_ssh_passphrase.is_empty() && is_edit {
                            existing_ssh.as_ref().and_then(|s| s.passphrase.clone())
                        } else if self.new_conn_ssh_passphrase.is_empty() {
                            None
                        } else {
                            Some(self.new_conn_ssh_passphrase.clone())
                        }
                    } else {
                        None
                    };
                    let ssh_private_key = if self.new_conn_ssh_auth_mode == "key" {
                        if self.new_conn_ssh_private_key.trim().is_empty() && is_edit {
                            existing_ssh.as_ref().and_then(|s| s.private_key.clone())
                        } else if self.new_conn_ssh_private_key.trim().is_empty() {
                            None
                        } else {
                            Some(self.new_conn_ssh_private_key.trim().to_string())
                        }
                    } else {
                        None
                    };
                    let ssh_fp = if self.new_conn_ssh_fingerprint.trim().is_empty() {
                        None
                    } else {
                        Some(self.new_conn_ssh_fingerprint.trim().to_string())
                    };
                    Some(storage_core::SshTunnelConfig {
                        enabled: true,
                        host: self.new_conn_ssh_host.trim().to_string(),
                        port: self.new_conn_ssh_port.trim().parse().unwrap_or(22),
                        username: self.new_conn_ssh_user.trim().to_string(),
                        password: ssh_pw,
                        private_key_path: ssh_key,
                        private_key: ssh_private_key,
                        host_fingerprint: ssh_fp,
                        passphrase: ssh_pp,
                    })
                } else {
                    None
                };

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
                            password: effective_pw.clone(),
                            path: None,
                            uri: effective_uri.clone(),
                            encrypt: if self.new_conn_engine == DatabaseEngine::Sqlserver { Some(self.new_conn_encrypt) } else { None },
                            trust_server_certificate: if self.new_conn_engine == DatabaseEngine::Sqlserver { Some(self.new_conn_trust_cert) } else { None },
                            ssl: parsed_ssl,
                            tls_mode: parsed_tls,
                            tls_ca_pem: tls_ca_pem.clone(),
                            tls_client_cert_pem: tls_client_cert_pem.clone(),
                            tls_client_key_pem: tls_client_key_pem.clone(),
                            tls_client_key_passphrase: tls_client_key_passphrase.clone(),
                            read_only: false,
                            ssh: effective_ssh.clone(),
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
                            Err(e) => BgEvent::ConnectionTested {
                                msg: format!("连接失败：{}", sql_drafts::diagnose_connection_error(&e.to_string(), temp.password.as_deref(), temp.tls_mode)),
                                ok: false,
                            },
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
                            password: effective_pw,
                            path: None,
                            uri: effective_uri,
                            encrypt: if self.new_conn_engine == DatabaseEngine::Sqlserver { Some(self.new_conn_encrypt) } else { None },
                            trust_server_certificate: if self.new_conn_engine == DatabaseEngine::Sqlserver { Some(self.new_conn_trust_cert) } else { None },
                            ssl: parsed_ssl,
                            tls_mode: parsed_tls,
                            tls_ca_pem,
                            tls_client_cert_pem,
                            tls_client_key_pem,
                            tls_client_key_passphrase,
                            read_only: false,
                            ssh: effective_ssh,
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
                            updated.created_at = slot.created_at;
                            *slot = updated;
                            self.active_conn_id = Some(edit_id);
                        } else {
                            self.connections.push(profile);
                        }
                    } else {
                        self.connections.push(profile);
                    }
                    let _ = self.store.save_connections(&self.connections);
                    self.refresh_schemas_and_tables();
                    self.capture_active_tab_context();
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
                    settings_modals::AiModalAction::Test(target) => {
                        let state = self.ai_modal.clone();
                        self.ai_modal.test_msg = Some("正在测试模型连通性…".into());
                        self.status_text = "正在测试 AI 模型连通性…".into();
                        self.ai_testing = true;
                        let tx = self.tx.clone();
                        self.rt.spawn(async move {
                            use settings_modals::AiTestTarget;
                            fn chat_settings(d: &settings_modals::ChatModelDraft) -> storage_core::AiModelSettings {
                                let mut s = storage_core::AiModelSettings::default();
                                s.base_url = d.base_url.clone();
                                s.model = d.model.clone();
                                s.api_key = d.api_key.clone();
                                s.temperature = d.temperature;
                                s.max_output_tokens = d.max_output_tokens;
                                s.timeout_ms = d.timeout_ms;
                                s
                            }
                            async fn run(
                                state: &settings_modals::AiModalState,
                                target: &AiTestTarget,
                            ) -> (bool, String) {
                                let mut ok_msgs: Vec<String> = Vec::new();
                                let mut err_msgs: Vec<String> = Vec::new();
                                match target {
                                    AiTestTarget::Chat(id) => {
                                        let Some(d) = state.chat_models.iter().find(|m| &m.id == id) else {
                                            return (false, "未找到待测试的 Chat 模型".into());
                                        };
                                        match ai_core::test_chat_connection(&chat_settings(d)).await {
                                            Ok(m) => ok_msgs.push(format!("{}：{m}", d.name)),
                                            Err(e) => err_msgs.push(format!("{}：{e}", d.name)),
                                        }
                                    }
                                    AiTestTarget::Embedding => {
                                        let cfg = ai_core::EmbeddingProbeConfig {
                                            provider: state.emb_provider.clone(),
                                            base_url: state.emb_base_url.clone(),
                                            model: state.emb_model.clone(),
                                            api_key: state.emb_api_key.clone(),
                                            dimensions: state.emb_dimensions,
                                            timeout_ms: state.emb_timeout_ms,
                                        };
                                        match ai_core::test_embedding_connection(&cfg).await {
                                            Ok(m) => ok_msgs.push(m),
                                            Err(e) => err_msgs.push(format!("Embedding：{e}")),
                                        }
                                    }
                                    AiTestTarget::Rerank => {
                                        let cfg = ai_core::RerankProbeConfig {
                                            provider: state.rerank_provider.clone(),
                                            base_url: state.rerank_base_url.clone(),
                                            model: state.rerank_model.clone(),
                                            api_key: state.rerank_api_key.clone(),
                                            timeout_ms: state.rerank_timeout_ms,
                                        };
                                        match ai_core::test_rerank_connection(&cfg).await {
                                            Ok(m) => ok_msgs.push(m),
                                            Err(e) => err_msgs.push(format!("Rerank：{e}")),
                                        }
                                    }
                                    AiTestTarget::All => {
                                        let chosen = state
                                            .chat_models
                                            .iter()
                                            .find(|m| m.id == state.default_chat_id)
                                            .or_else(|| state.chat_models.iter().find(|m| m.enabled))
                                            .or_else(|| state.chat_models.first());
                                        if let Some(d) = chosen {
                                            match ai_core::test_chat_connection(&chat_settings(d)).await {
                                                Ok(m) => ok_msgs.push(format!("{}：{m}", d.name)),
                                                Err(e) => err_msgs.push(format!("{}：{e}", d.name)),
                                            }
                                        }
                                        if state.emb_enabled || !state.emb_model.trim().is_empty() {
                                            let cfg = ai_core::EmbeddingProbeConfig {
                                                provider: state.emb_provider.clone(),
                                                base_url: state.emb_base_url.clone(),
                                                model: state.emb_model.clone(),
                                                api_key: state.emb_api_key.clone(),
                                                dimensions: state.emb_dimensions,
                                                timeout_ms: state.emb_timeout_ms,
                                            };
                                            match ai_core::test_embedding_connection(&cfg).await {
                                                Ok(m) => ok_msgs.push(m),
                                                Err(e) => err_msgs.push(format!("Embedding：{e}")),
                                            }
                                        }
                                        if state.rerank_enabled || !state.rerank_model.trim().is_empty() {
                                            let cfg = ai_core::RerankProbeConfig {
                                                provider: state.rerank_provider.clone(),
                                                base_url: state.rerank_base_url.clone(),
                                                model: state.rerank_model.clone(),
                                                api_key: state.rerank_api_key.clone(),
                                                timeout_ms: state.rerank_timeout_ms,
                                            };
                                            match ai_core::test_rerank_connection(&cfg).await {
                                                Ok(m) => ok_msgs.push(m),
                                                Err(e) => err_msgs.push(format!("Rerank：{e}")),
                                            }
                                        }
                                    }
                                }
                                if ok_msgs.is_empty() {
                                    (false, err_msgs.join("；"))
                                } else {
                                    let mut msg = ok_msgs.join("；");
                                    if !err_msgs.is_empty() {
                                        msg.push_str("；未通过：");
                                        msg.push_str(&err_msgs.join("；"));
                                    }
                                    (true, msg)
                                }
                            }
                            let (ok, message) = run(&state, &target).await;
                            let _ = tx.send(BgEvent::AiTestDone { ok, message });
                        });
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
                let mut active_tab = ctx.data_mut(|d| *d.get_temp_mut_or(tab_id, 0usize));
                let audit_count = self.audit_entries.len();
                let audit_tab_label = format!("操作审计日志 ({audit_count})");
                let tab_labels = [audit_tab_label.as_str(), "团队配置分享（脱敏）", "一键诊断包"];
                let closed = antd_modal_show(
                    ctx,
                    "audit_diagnostics_modal",
                    720.0,
                    Some(Icon::ShieldCheck),
                    "安全审计 · 团队配置 · 一键诊断",
                    None,
                    dark,
                    |ui| {
                        antd_underline_tabs(ui, &tab_labels, &mut active_tab, dark);
                        ui.add_space(6.0);
                        let pal = AntPalette::for_theme(dark);
                        match active_tab {
                            0 => {
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new("记录本机 SQL 执行、只读拦截、高危确认取消等操作（最多 500 条）。").size(11.5).color(pal.text_muted));
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        if antd_button(ui, "清空", Some(Icon::Trash), BtnKind::Danger, dark).clicked() {
                                            if self.audit_entries.is_empty() {
                                                self.push_toast(ToastKind::Info, "暂无审计记录可清空");
                                            } else {
                                                let _ = self.store.clear_audit_log();
                                                self.audit_entries.clear();
                                                self.push_toast(ToastKind::Success, "已清空本机审计日志");
                                            }
                                        }
                                        ui.add_space(6.0);
                                        if antd_button(ui, "导出 JSON", Some(Icon::Download), BtnKind::Default, dark).clicked() {
                                            if self.audit_entries.is_empty() {
                                                self.push_toast(ToastKind::Info, "暂无审计记录可导出");
                                            } else {
                                                let text = serde_json::to_string_pretty(&self.audit_entries).unwrap_or_default();
                                                if let Some(p) = rfd::FileDialog::new().add_filter("JSON", &["json"]).set_file_name("db-studio-audit.json").save_file() {
                                                    match std::fs::write(&p, &text) {
                                                        Ok(()) => {
                                                            self.status_text = format!("已导出审计日志至 {}", p.display());
                                                            self.push_toast(ToastKind::Success, "已导出审计日志 JSON");
                                                        }
                                                        Err(e) => self.push_toast(ToastKind::Error, format!("导出审计日志失败：{e}")),
                                                    }
                                                }
                                            }
                                        }
                                    });
                                });
                                ui.add_space(6.0);
                                if self.audit_entries.is_empty() {
                                    antd_empty_state(ui, "暂无操作审计记录。执行 SQL 或触发安全拦截后会自动记录在此。", 200.0, dark);
                                } else {
                                    ScrollArea::vertical().id_salt("audit_log_scroll").max_height(300.0).show(ui, |ui| {
                                        for entry in self.audit_entries.iter().rev().take(100) {
                                            let (badge, color) = match entry.outcome.as_str() {
                                                "success" => ("成功", BRAND_EMERALD),
                                                "blocked" => ("已拦截", BRAND_WARN),
                                                _ => ("失败", BRAND_DANGER),
                                            };
                                            egui::Frame::new()
                                                .fill(pal.subtle)
                                                .stroke(Stroke::new(1.0_f32, pal.border))
                                                .corner_radius(CornerRadius::same(6))
                                                .inner_margin(Margin::symmetric(10, 7))
                                                .show(ui, |ui| {
                                                    ui.set_width(ui.available_width());
                                                    ui.horizontal(|ui| {
                                                        ui.colored_label(color, RichText::new(badge).size(11.0).strong());
                                                        ui.label(RichText::new(&entry.action).strong().size(12.0));
                                                        ui.label(RichText::new(format!("· {}", entry.category)).size(11.0).color(pal.text_muted));
                                                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                                            ui.label(RichText::new(entry.timestamp.format("%Y-%m-%d %H:%M:%S").to_string()).size(10.5).color(pal.text_muted));
                                                        });
                                                    });
                                                    ui.add_space(2.0);
                                                    ui.add(egui::Label::new(RichText::new(&entry.detail).monospace().size(11.0).color(pal.text_muted)).wrap());
                                                });
                                            ui.add_space(4.0);
                                        }
                                    });
                                }
                            }
                            1 => {
                                antd_alert(
                                    ui,
                                    AlertKind::Info,
                                    "分享包自动脱敏，绝不包含任何数据库密码、SSH 私钥、连接 URI 或大模型 API Key。包含：数据库连接端点清单、安全标签（只读/环境）、自定义底图配置以及 GIS AI 流水线模板摘要，适合团队内快速同步工作区规范。",
                                    dark,
                                );
                                ui.add_space(8.0);
                                ui.horizontal(|ui| {
                                    if antd_button(ui, "导出脱敏团队配置包", Some(Icon::Download), BtnKind::Primary, dark).clicked() {
                                        let bundle = team_bundle::build_team_bundle(&self.connections, &self.basemaps, &[]);
                                        let text = serde_json::to_string_pretty(&bundle).unwrap_or_default();
                                        if let Some(p) = rfd::FileDialog::new().add_filter("JSON", &["json"]).set_file_name("db-studio-team-bundle.json").save_file() {
                                            match std::fs::write(&p, &text) {
                                                Ok(()) => {
                                                    let msg = format!("已导出脱敏团队配置包（{} 个连接摘要 + 安全标签 + 底图）", self.connections.len());
                                                    self.status_text = msg.clone();
                                                    self.push_toast(ToastKind::Success, msg);
                                                }
                                                Err(e) => self.push_toast(ToastKind::Error, format!("导出配置包失败：{e}")),
                                            }
                                        }
                                    }
                                    ui.add_space(8.0);
                                    if antd_button(ui, "导入团队配置包", Some(Icon::Upload), BtnKind::Default, dark).clicked() {
                                        if let Some(p) = rfd::FileDialog::new().add_filter("JSON", &["json"]).pick_file() {
                                            let loaded = std::fs::read_to_string(&p).map_err(|e| format!("读取配置包失败：{e}"));
                                            match loaded.and_then(|text| team_bundle::apply_team_bundle(&text, &mut self.connections, &mut self.basemaps)) {
                                                Ok(summary) => {
                                                    let _ = self.store.save_connections(&self.connections);
                                                    let _ = self.store.save_basemaps(&self.basemaps);
                                                    let msg = format!(
                                                        "导入完成：已同步 {} 条连接安全标签{}（含 {} 条连接元数据）",
                                                        summary.imported_safety_count,
                                                        if summary.imported_basemaps { "及底图配置" } else { "" },
                                                        summary.connection_count
                                                    );
                                                    self.status_text = msg.clone();
                                                    self.push_toast(ToastKind::Success, msg);
                                                }
                                                Err(e) => self.push_toast(ToastKind::Error, format!("导入配置包失败：{e}")),
                                            }
                                        }
                                    }
                                });
                                ui.add_space(10.0);
                                let preview = team_bundle::build_team_bundle(&self.connections, &self.basemaps, &[]);
                                let mut preview_text = serde_json::to_string_pretty(&preview).unwrap_or_default();
                                ui.label(RichText::new("脱敏预览（仅端点元数据，无任何密钥）").size(11.5).color(pal.text_muted));
                                ui.add(egui::TextEdit::multiline(&mut preview_text).code_editor().desired_rows(10).desired_width(f32::INFINITY));
                            }
                            _ => {
                                antd_alert(ui, AlertKind::Info, "导出当前运行环境、GDAL / 引擎状态、插件开关与最近审计摘要（全程脱敏）。", dark);
                                ui.add_space(8.0);
                                let recent_audit: Vec<serde_json::Value> = self.audit_entries.iter().rev().take(100)
                                    .map(|e| serde_json::to_value(e).unwrap_or_default())
                                    .collect();
                                let gdal_info = serde_json::json!({
                                    "engine": {
                                        "name": self.engine_info.name,
                                        "version": self.engine_info.version,
                                        "platform": self.engine_info.platform,
                                        "arch": self.engine_info.arch,
                                    },
                                    "gdalDataDir": std::env::var("GDAL_DATA").ok(),
                                    "projDataDir": std::env::var("PROJ_DATA").ok(),
                                });
                                let report = team_bundle::build_diagnostics_report(
                                    self.engine_info.name,
                                    self.engine_info.version,
                                    self.engine_info.rayon_threads,
                                    self.engine_info.platform,
                                    self.engine_info.arch,
                                    self.startup_ms as u64,
                                    self.ai_modal.gis_agent_enabled,
                                    gdal_info,
                                    &self.connections,
                                    &recent_audit,
                                );
                                let mut diag_json = serde_json::to_string_pretty(&report).unwrap_or_default();
                                ui.add(egui::TextEdit::multiline(&mut diag_json).code_editor().desired_rows(12).desired_width(f32::INFINITY));
                                ui.add_space(4.0);
                                if antd_button(ui, "导出脱敏诊断包 (.json)", Some(Icon::Download), BtnKind::Primary, dark).clicked() {
                                    if let Some(p) = rfd::FileDialog::new().add_filter("JSON", &["json"]).set_file_name("db-studio-diagnostics.json").save_file() {
                                        match std::fs::write(&p, &diag_json) {
                                            Ok(()) => {
                                                self.status_text = format!("已导出脱敏诊断包至 {}", p.display());
                                                self.push_toast(ToastKind::Success, "已导出脱敏诊断包，可直接附在 Issue 或运维工单中");
                                            }
                                            Err(e) => self.push_toast(ToastKind::Error, format!("导出诊断包失败：{e}")),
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
            ActiveModal::ObjectSearch => {
                let mut picked_table: Option<String> = None;
                let closed = antd_modal_show(
                    ctx,
                    "object_search_modal",
                    560.0,
                    Some(Icon::Search),
                    "快速查找数据库对象 (Ctrl+P)",
                    Some("输入表名、视图名或 Schema 关键字，点击即可预览前 100 行"),
                    dark,
                    |ui| {
                        let pal = AntPalette::for_theme(dark);
                        antd_input(ui, &mut self.obj_search_query, "搜索表或视图名称...", 520.0, false, dark);
                        ui.add_space(6.0);
                        let q = self.obj_search_query.trim().to_lowercase();
                        let matches: Vec<&TableInfo> = self
                            .tables
                            .iter()
                            .filter(|t| q.is_empty() || t.name.to_lowercase().contains(&q))
                            .take(60)
                            .collect();
                        if matches.is_empty() {
                            antd_empty_state(ui, "未匹配到表或视图", 140.0, dark);
                        } else {
                            ScrollArea::vertical().id_salt("obj_search_scroll").max_height(280.0).show(ui, |ui| {
                                for tbl in matches {
                                    let is_view = tbl.table_type.to_uppercase().contains("VIEW");
                                    ui.horizontal(|ui| {
                                        let kind_lbl = if is_view { "VIEW" } else { "TABLE" };
                                        let resp = ui.selectable_label(false, format!("[{kind_lbl}] {}", tbl.name));
                                        if resp.clicked() {
                                            picked_table = Some(tbl.name.clone());
                                        }
                                        if let Some(rc) = tbl.estimated_rows {
                                            ui.label(RichText::new(format!("{rc} 行")).small().color(pal.text_muted));
                                        }
                                    });
                                }
                            });
                        }
                    },
                    Some(|ui: &mut egui::Ui| {
                        if antd_button(ui, "关闭", None, BtnKind::Default, dark).clicked() {
                            close_now = true;
                        }
                    }),
                );
                if let Some(t) = picked_table {
                    let eng = self.active_profile().map(|p| p.engine).unwrap_or(DatabaseEngine::Postgres);
                    let sc = self.current_schema();
                    let sql = sql_drafts::build_preview_sql(eng, &sc, &t, 100);
                    self.selected_table = Some(t.clone());
                    self.load_columns(t.clone());
                    self.open_sql_tab_with(format!("预览 {t}"), sql, true);
                    close_now = true;
                }
                if closed {
                    close_now = true;
                }
            }
            ActiveModal::TableStructure => {
                let mut open_ddl = false;
                let mut open_designer = false;
                let tname = self.struct_modal_table.clone();
                let sname = self.struct_modal_schema.clone();
                let closed = antd_modal_show(
                    ctx,
                    "table_structure_modal",
                    680.0,
                    Some(Icon::Table),
                    &format!("表字段结构 — {sname}.{tname}"),
                    Some("查看列类型、可空性与主键标识；可一键生成建表 DDL 或进入表设计器"),
                    dark,
                    |ui| {
                        let pal = AntPalette::for_theme(dark);
                        if self.selected_columns.is_empty() {
                            antd_empty_state(ui, "正在加载字段或当前表无列信息", 180.0, dark);
                        } else {
                            ScrollArea::vertical().id_salt("tbl_struct_scroll").max_height(320.0).show(ui, |ui| {
                                egui::Grid::new("tbl_struct_grid")
                                    .striped(true)
                                    .min_col_width(110.0)
                                    .spacing([14.0, 5.0])
                                    .show(ui, |ui| {
                                        ui.label(RichText::new("字段名").strong().size(11.5));
                                        ui.label(RichText::new("数据类型").strong().size(11.5));
                                        ui.label(RichText::new("可空").strong().size(11.5));
                                        ui.label(RichText::new("主键").strong().size(11.5));
                                        ui.end_row();
                                        for c in &self.selected_columns {
                                            ui.monospace(RichText::new(&c.name).size(11.5));
                                            ui.monospace(RichText::new(&c.data_type).size(11.5).color(pal.text_muted));
                                            ui.label(RichText::new(if c.nullable { "YES" } else { "NO" }).size(11.5));
                                            ui.label(RichText::new(if c.primary_key { "PK" } else { "—" }).size(11.5));
                                            ui.end_row();
                                        }
                                    });
                            });
                        }
                    },
                    Some(|ui: &mut egui::Ui| {
                        if antd_button(ui, "导出建表 DDL 草稿", Some(Icon::Code), BtnKind::Default, dark).clicked() {
                            open_ddl = true;
                        }
                        ui.add_space(6.0);
                        if antd_button(ui, "在表设计器中打开", Some(Icon::TableDesign), BtnKind::Primary, dark).clicked() {
                            open_designer = true;
                        }
                        ui.add_space(6.0);
                        if antd_button(ui, "关闭", None, BtnKind::Default, dark).clicked() {
                            close_now = true;
                        }
                    }),
                );
                if open_ddl {
                    let eng = self.active_profile().map(|p| p.engine).unwrap_or(DatabaseEngine::Postgres);
                    let ddl = sql_drafts::build_table_structure_ddl(eng, &sname, &tname, &self.selected_columns);
                    self.open_sql_tab_with(format!("DDL {tname}"), ddl, false);
                    close_now = true;
                }
                if open_designer {
                    self.designer_table_name = tname.clone();
                    self.designer_sync_on_load = true;
                    self.load_columns(tname);
                    self.drawer = RightDrawer::TableDesigner;
                    close_now = true;
                }
                if closed {
                    close_now = true;
                }
            }
            ActiveModal::CellInspector => {
                let mut do_copy = false;
                let (row_no, col_name, mut text_val) = self
                    .cell_inspector
                    .clone()
                    .unwrap_or_else(|| (0, String::new(), String::new()));
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(&text_val) {
                    if let Ok(pretty) = serde_json::to_string_pretty(&v) {
                        text_val = pretty;
                    }
                }
                let copy_buf = text_val.clone();
                let closed = antd_modal_show(
                    ctx,
                    "cell_inspector_modal",
                    640.0,
                    Some(Icon::Braces),
                    &format!("单元格内容查看 — 第 {} 行 · {}", row_no, col_name),
                    Some("支持长文本、GeoJSON / WKT 几何与 JSON 自动格式化预览"),
                    dark,
                    |ui| {
                        ScrollArea::vertical().id_salt("cell_insp_scroll").max_height(340.0).show(ui, |ui| {
                            ui.add(
                                egui::TextEdit::multiline(&mut text_val)
                                    .code_editor()
                                    .desired_rows(16)
                                    .desired_width(f32::INFINITY),
                            );
                        });
                    },
                    Some(|ui: &mut egui::Ui| {
                        if antd_button(ui, "复制完整内容", Some(Icon::Code), BtnKind::Primary, dark).clicked() {
                            do_copy = true;
                        }
                        ui.add_space(8.0);
                        if antd_button(ui, "关闭", None, BtnKind::Default, dark).clicked() {
                            close_now = true;
                        }
                    }),
                );
                if do_copy {
                    ctx.copy_text(copy_buf);
                    let msg = format!("已复制单元格 [{col_name}] 内容");
                    self.status_text = msg.clone();
                    self.push_toast(ToastKind::Success, msg);
                    close_now = true;
                }
                if closed {
                    close_now = true;
                }
            }
            ActiveModal::RenameTab => {
                let mut do_apply = false;
                let closed = antd_modal_show(
                    ctx,
                    "rename_tab_modal",
                    420.0,
                    Some(Icon::Sliders),
                    "重命名 SQL 标签页",
                    None,
                    dark,
                    |ui| {
                        antd_field_label(ui, "新标签页名称", true, dark);
                        antd_input(ui, &mut self.rename_tab_title, "输入标签页名称", 380.0, false, dark);
                    },
                    Some(|ui: &mut egui::Ui| {
                        if antd_button(ui, "确定", None, BtnKind::Primary, dark).clicked() {
                            do_apply = true;
                        }
                        ui.add_space(8.0);
                        if antd_button(ui, "取消", None, BtnKind::Default, dark).clicked() {
                            close_now = true;
                        }
                    }),
                );
                if do_apply {
                    let trimmed = self.rename_tab_title.trim().to_string();
                    if !trimmed.is_empty() {
                        if let Some(idx) = self.rename_tab_idx {
                            if let Some(tab) = self.tabs.get_mut(idx) {
                                tab.title = trimmed;
                            }
                        }
                    }
                    close_now = true;
                }
                if closed {
                    close_now = true;
                }
            }
            ActiveModal::NamedSqlDraft => {
                let mut do_apply = false;
                let title = self.named_draft_title.clone();
                let prompt = self.named_draft_prompt.clone();
                let closed = antd_modal_show(
                    ctx,
                    "named_sql_draft_modal",
                    480.0,
                    Some(Icon::Code),
                    &title,
                    Some("仅生成 SQL 草稿到新查询标签页，不会自动执行"),
                    dark,
                    |ui| {
                        antd_field_label(ui, &prompt, true, dark);
                        antd_input(ui, &mut self.named_draft_value, "请输入名称", 440.0, false, dark);
                    },
                    Some(|ui: &mut egui::Ui| {
                        if antd_button(ui, "生成 SQL 草稿", Some(Icon::Code), BtnKind::Primary, dark).clicked() {
                            do_apply = true;
                        }
                        ui.add_space(8.0);
                        if antd_button(ui, "取消", None, BtnKind::Default, dark).clicked() {
                            close_now = true;
                        }
                    }),
                );
                if do_apply {
                    let val = self.named_draft_value.trim().to_string();
                    if !val.is_empty() {
                        let eng = self.active_profile().map(|p| p.engine).unwrap_or(DatabaseEngine::Postgres);
                        let sc = self.named_draft_schema.clone();
                        let tgt = self.named_draft_target.clone();
                        let sql = match self.named_draft_kind.as_str() {
                            "postgis_table" => sql_drafts::build_postgis_spatial_table_sql(&tgt, &val, "geom", "Geometry", 4326),
                            "add_geom" => sql_drafts::build_postgis_add_geom_sql(&sc, &tgt, &val, "Geometry", 4326),
                            "spatial_idx" => sql_drafts::build_postgis_spatial_index_sql(&sc, &tgt, &val),
                            "add_pk" => sql_drafts::build_postgis_constraint_sql(&sc, &tgt, &val, "primary-key"),
                            "add_uq" => sql_drafts::build_postgis_constraint_sql(&sc, &tgt, &val, "unique"),
                            "grant_table" => sql_drafts::build_grant_sql(eng, &sc, &tgt, &val),
                            "rename_table" => sql_drafts::build_rename_table_sql(eng, &sc, &tgt, &val),
                            "dup_table_data" => sql_drafts::build_duplicate_table_sql(eng, &sc, &tgt, &val, true),
                            "dup_table_schema" => sql_drafts::build_duplicate_table_sql(eng, &sc, &tgt, &val, false),
                            "rename_col" => {
                                let (t, c) = tgt.split_once('.').unwrap_or((&tgt, ""));
                                sql_drafts::build_rename_column_sql(eng, &sc, t, c, &val)
                            }
                            _ => format!("-- 草稿：{val}"),
                        };
                        self.open_sql_tab_with(title, sql, false);
                    }
                    close_now = true;
                }
                if closed {
                    close_now = true;
                }
            }
            ActiveModal::PostgisProcessing => {
                let src_cols: Vec<ColumnInfo> = if self.selected_table.as_deref() == Some(self.pg_proc_table.as_str()) {
                    self.selected_columns.clone()
                } else {
                    Vec::new()
                };
                let geom_cols: Vec<ColumnInfo> = src_cols
                    .iter()
                    .filter(|c| sql_drafts::is_spatial_column_type(&c.data_type))
                    .cloned()
                    .collect();
                if self.pg_proc_geom_col.is_empty() {
                    if let Some(first) = geom_cols.first() {
                        self.pg_proc_geom_col = first.name.clone();
                    }
                }
                let other_tables: Vec<String> = self
                    .tables
                    .iter()
                    .filter(|t| t.name != self.pg_proc_table)
                    .map(|t| t.name.clone())
                    .collect();
                let sec_geom_cols: Vec<ColumnInfo> = self
                    .pg_proc_secondary_cols
                    .iter()
                    .filter(|c| sql_drafts::is_spatial_column_type(&c.data_type))
                    .cloned()
                    .collect();
                let title = format!("PostGIS 空间处理器 · {}.{}", self.pg_proc_schema, self.pg_proc_table);
                let mut do_generate = false;
                let mut load_sec_table: Option<String> = None;
                let closed = antd_modal_show(
                    ctx,
                    "postgis_processing_modal",
                    580.0,
                    Some(Icon::Layers),
                    &title,
                    Some("生成可编辑的 PostGIS 空间分析 SQL 草稿，不会自动执行"),
                    dark,
                    |ui| {
                        let w = ui.available_width();
                        let pal = AntPalette::for_theme(dark);
                        if let Some(err) = &self.pg_proc_error {
                            antd_alert(ui, AlertKind::Warning, err, dark);
                            ui.add_space(4.0);
                        }
                        antd_field_label(ui, "空间分析算子（10 类）", true, dark);
                        antd_select(ui, "pg_proc_op", self.pg_proc_op.label(), w, dark, |ui| {
                            for op in sql_drafts::PostgisOp::ALL {
                                if ui.selectable_label(self.pg_proc_op == op, op.label()).clicked() {
                                    self.pg_proc_op = op;
                                    self.pg_proc_error = None;
                                    if op == sql_drafts::PostgisOp::Transform && self.pg_proc_param == "100" {
                                        self.pg_proc_param = "3857".into();
                                    } else if op == sql_drafts::PostgisOp::Simplify && self.pg_proc_param == "100" {
                                        self.pg_proc_param = "0.0001".into();
                                    }
                                }
                            }
                        });
                        ui.label(RichText::new(self.pg_proc_op.helper()).small().color(pal.text_muted));
                        ui.add_space(6.0);

                        antd_field_label(ui, "源几何字段", true, dark);
                        let glbl = if self.pg_proc_geom_col.is_empty() { "选择空间列".into() } else { self.pg_proc_geom_col.clone() };
                        antd_select(ui, "pg_proc_geom_col", &glbl, w, dark, |ui| {
                            for c in &geom_cols {
                                ui.selectable_value(&mut self.pg_proc_geom_col, c.name.clone(), format!("{} ({})", c.name, c.data_type));
                            }
                        });

                        if let Some(plbl) = self.pg_proc_op.param_label() {
                            ui.add_space(6.0);
                            antd_field_label(ui, plbl, true, dark);
                            antd_input(ui, &mut self.pg_proc_param, "输入数值参数", w, false, dark);
                        }

                        if self.pg_proc_op == sql_drafts::PostgisOp::Dissolve {
                            ui.add_space(6.0);
                            antd_field_label(ui, "分组字段（可选，留空融合整层）", false, dark);
                            let gbl = if self.pg_proc_group_by.is_empty() { "(不分组，融合整张图层)".into() } else { self.pg_proc_group_by.clone() };
                            antd_select(ui, "pg_proc_group_by", &gbl, w, dark, |ui| {
                                ui.selectable_value(&mut self.pg_proc_group_by, String::new(), "(不分组，融合整张图层)");
                                for c in &src_cols {
                                    if !sql_drafts::is_spatial_column_type(&c.data_type) {
                                        ui.selectable_value(&mut self.pg_proc_group_by, c.name.clone(), format!("{} ({})", c.name, c.data_type));
                                    }
                                }
                            });
                        }

                        if self.pg_proc_op.needs_secondary() {
                            ui.add_space(6.0);
                            antd_field_label(ui, "叠加 / 第二图层表", true, dark);
                            let stbl = if self.pg_proc_secondary_table.is_empty() { "选择另一张表".into() } else { self.pg_proc_secondary_table.clone() };
                            antd_select(ui, "pg_proc_sec_tbl", &stbl, w, dark, |ui| {
                                for t in &other_tables {
                                    if ui.selectable_label(self.pg_proc_secondary_table == *t, t).clicked() {
                                        load_sec_table = Some(t.clone());
                                    }
                                }
                            });
                            ui.add_space(4.0);
                            antd_field_label(ui, "第二图层空间字段", true, dark);
                            let sglbl = if self.pg_proc_secondary_geom_col.is_empty() { "选择空间列".into() } else { self.pg_proc_secondary_geom_col.clone() };
                            antd_select(ui, "pg_proc_sec_geom", &sglbl, w, dark, |ui| {
                                for c in &sec_geom_cols {
                                    ui.selectable_value(&mut self.pg_proc_secondary_geom_col, c.name.clone(), format!("{} ({})", c.name, c.data_type));
                                }
                            });
                        }

                        if self.pg_proc_op != sql_drafts::PostgisOp::Validate {
                            ui.add_space(6.0);
                            antd_field_label(ui, "输出几何列名", true, dark);
                            antd_input(ui, &mut self.pg_proc_output_col, "result_geom", w, false, dark);
                        }
                    },
                    Some(|ui: &mut egui::Ui| {
                        if antd_button(ui, "生成 SQL 草稿", Some(Icon::Code), BtnKind::Primary, dark).clicked() {
                            do_generate = true;
                        }
                        ui.add_space(8.0);
                        if antd_button(ui, "取消", None, BtnKind::Default, dark).clicked() {
                            close_now = true;
                        }
                    }),
                );
                if let Some(st) = load_sec_table {
                    self.load_postgis_secondary_cols(st);
                }
                if do_generate {
                    let is_geog = geom_cols
                        .iter()
                        .find(|c| c.name == self.pg_proc_geom_col)
                        .map(|c| c.data_type.eq_ignore_ascii_case("geography"))
                        .unwrap_or(false);
                    let sec_is_geog = sec_geom_cols
                        .iter()
                        .find(|c| c.name == self.pg_proc_secondary_geom_col)
                        .map(|c| c.data_type.eq_ignore_ascii_case("geography"))
                        .unwrap_or(false);
                    let params = sql_drafts::PostgisProcessingParams {
                        schema: &self.pg_proc_schema,
                        table: &self.pg_proc_table,
                        geom_col: &self.pg_proc_geom_col,
                        is_geography: is_geog,
                        columns: &src_cols,
                        output_col: &self.pg_proc_output_col,
                        op: self.pg_proc_op,
                        param_value: &self.pg_proc_param,
                        group_by: &self.pg_proc_group_by,
                        secondary_schema: &self.pg_proc_schema,
                        secondary_table: &self.pg_proc_secondary_table,
                        secondary_geom_col: &self.pg_proc_secondary_geom_col,
                        secondary_is_geography: sec_is_geog,
                        secondary_columns: &self.pg_proc_secondary_cols,
                    };
                    match sql_drafts::build_postgis_processing_sql(&params) {
                        Ok(sql) => {
                            let tab_title = format!("{} · {}", self.pg_proc_op.label(), self.pg_proc_table);
                            self.open_sql_tab_with(tab_title, sql, false);
                            self.pg_proc_error = None;
                            close_now = true;
                        }
                        Err(e) => {
                            self.pg_proc_error = Some(e);
                        }
                    }
                }
                if closed {
                    close_now = true;
                }
            }
            ActiveModal::TableDataEditor => {
                let cols_snap = self.tde_cols.clone();
                let rows_snap = self.tde_rows.clone();
                let pk_names: Vec<String> = cols_snap.iter().filter(|c| c.primary_key).map(|c| c.name.clone()).collect();
                let has_pk = !pk_names.is_empty();
                let pending_count = self.tde_edits.len();
                let mut do_reload = false;
                let mut do_reset = false;
                let mut do_save = false;
                let title = format!("表数据在线编辑 · {}.{}", self.tde_schema, self.tde_table);
                let sub = if has_pk {
                    format!("主键：{} · 前 {} 行 · 待提交修改：{} 个单元格", pk_names.join(", "), rows_snap.len(), pending_count)
                } else {
                    format!("无主键（只读浏览模式）· 前 {} 行", rows_snap.len())
                };
                let closed = antd_modal_show(
                    ctx,
                    "table_data_editor_modal",
                    920.0,
                    Some(Icon::Table),
                    &title,
                    Some(&sub),
                    dark,
                    |ui| {
                        let pal = AntPalette::for_theme(dark);
                        if let Some(err) = &self.tde_error {
                            antd_alert(ui, AlertKind::Warning, err, dark);
                            ui.add_space(4.0);
                        } else if !has_pk && !self.tde_loading {
                            antd_alert(ui, AlertKind::Info, "该表未检测到主键列，为防止误更新多行已锁定为只读浏览。", dark);
                            ui.add_space(4.0);
                        }
                        if self.tde_loading {
                            antd_empty_state(ui, "正在加载表结构与前 100 行数据…", 260.0, dark);
                        } else if rows_snap.is_empty() {
                            antd_empty_state(ui, "当前表暂无数据行", 240.0, dark);
                        } else {
                            ScrollArea::both().id_salt("tde_grid_scroll").max_height(400.0).show(ui, |ui| {
                                egui::Grid::new("tde_edit_grid")
                                    .striped(true)
                                    .spacing([8.0, 4.0])
                                    .show(ui, |ui| {
                                        ui.label(RichText::new("#").strong().size(11.0).color(pal.text_muted));
                                        for c in &cols_snap {
                                            let h = if c.primary_key { format!("🔑 {}", c.name) } else { c.name.clone() };
                                            ui.label(RichText::new(h).strong().size(11.0));
                                        }
                                        ui.end_row();
                                        for (r_idx, row) in rows_snap.iter().enumerate() {
                                            ui.label(RichText::new(format!("{}", r_idx + 1)).small().color(pal.text_muted));
                                            for c in &cols_snap {
                                                let orig_str = sql_drafts::format_cell_text(row.get(&c.name));
                                                if has_pk && sql_drafts::is_editable_column(c) {
                                                    let key = (r_idx, c.name.clone());
                                                    let mut val = self.tde_edits.get(&key).cloned().unwrap_or_else(|| orig_str.clone());
                                                    let edited = self.tde_edits.contains_key(&key);
                                                    let mut te = egui::TextEdit::singleline(&mut val).desired_width(120.0);
                                                    if edited {
                                                        te = te.text_color(BRAND_SKY);
                                                    }
                                                    if ui.add(te).changed() {
                                                        if val == orig_str {
                                                            self.tde_edits.remove(&key);
                                                        } else {
                                                            self.tde_edits.insert(key, val);
                                                        }
                                                    }
                                                } else {
                                                    let short: String = orig_str.chars().take(48).collect();
                                                    ui.label(RichText::new(short).monospace().size(11.0).color(pal.text_muted));
                                                }
                                            }
                                            ui.end_row();
                                        }
                                    });
                            });
                        }
                    },
                    Some(|ui: &mut egui::Ui| {
                        if has_pk && pending_count > 0 && !self.tde_saving {
                            if antd_button(ui, &format!("提交更新 ({pending_count})"), Some(Icon::Save), BtnKind::Primary, dark).clicked() {
                                do_save = true;
                            }
                            ui.add_space(6.0);
                            if antd_button(ui, "重置修改", None, BtnKind::Default, dark).clicked() {
                                do_reset = true;
                            }
                            ui.add_space(6.0);
                        }
                        if antd_button(ui, "刷新", Some(Icon::Refresh), BtnKind::Default, dark).clicked() {
                            do_reload = true;
                        }
                        ui.add_space(8.0);
                        if antd_button(ui, "关闭", None, BtnKind::Default, dark).clicked() {
                            close_now = true;
                        }
                    }),
                );
                if do_reset {
                    self.tde_edits.clear();
                    self.tde_error = None;
                }
                if do_reload {
                    let sc = self.tde_schema.clone();
                    let tb = self.tde_table.clone();
                    self.open_table_data_editor(sc, tb);
                }
                if do_save {
                    if let Some(profile) = self.active_profile().cloned() {
                        if profile.read_only {
                            self.tde_error = Some("当前连接已开启只读保护锁，已拦截表数据提交。".into());
                        } else {
                            let pk_cols: Vec<&ColumnInfo> = cols_snap.iter().filter(|c| c.primary_key).collect();
                            let mut by_row: BTreeMap<usize, Vec<(String, String)>> = BTreeMap::new();
                            for ((r_idx, col_name), new_val) in &self.tde_edits {
                                by_row.entry(*r_idx).or_default().push((col_name.clone(), new_val.clone()));
                            }
                            let mut stmts = Vec::new();
                            let mut build_err = None;
                            for (r_idx, edits) in by_row {
                                if let Some(orig_row) = rows_snap.get(r_idx) {
                                    match sql_drafts::build_table_row_update_sql(
                                        profile.engine,
                                        &self.tde_schema,
                                        &self.tde_table,
                                        &cols_snap,
                                        &pk_cols,
                                        orig_row,
                                        &edits,
                                    ) {
                                        Ok(sql) => stmts.push(sql),
                                        Err(e) => { build_err = Some(e); break; }
                                    }
                                }
                            }
                            if let Some(e) = build_err {
                                self.tde_error = Some(e);
                            } else if !stmts.is_empty() {
                                self.tde_saving = true;
                                self.tde_error = None;
                                let tx = self.tx.clone();
                                let count = stmts.len();
                                self.rt.spawn(async move {
                                    for sql in stmts {
                                        if let Err(e) = db_core::execute_query(&profile, &sql, 1).await {
                                            let _ = tx.send(BgEvent::TableEditorSaved(Err(e.to_string())));
                                            return;
                                        }
                                    }
                                    let _ = tx.send(BgEvent::TableEditorSaved(Ok(count)));
                                });
                            }
                        }
                    }
                }
                if closed {
                    close_now = true;
                }
            }
            ActiveModal::GisDbAuth => {
                let mut do_confirm = false;
                let closed = antd_modal_show(
                    ctx,
                    "gis_db_auth_modal",
                    480.0,
                    Some(Icon::Database),
                    "关联空间数据库授权",
                    Some("为 GIS AI 助手显式授予数据库访问级别与安全边界"),
                    dark,
                    |ui| {
                        let full_w = 440.0_f32;
                        ui.spacing_mut().item_spacing.y = 8.0;
                        antd_field_label(ui, "选择目标数据库连接", true, dark);
                        let sel_name = self
                            .connections
                            .iter()
                            .find(|c| c.id == self.gis_auth_conn_id)
                            .map(|c| format!("{} ({})", c.name, c.engine.display_name()))
                            .unwrap_or_else(|| "请选择连接".into());
                        antd_select(ui, "gis_auth_conn_cb", &sel_name, full_w, dark, |ui| {
                            for c in &self.connections {
                                let lbl = format!("{} ({})", c.name, c.engine.display_name());
                                ui.selectable_value(&mut self.gis_auth_conn_id, c.id.clone(), lbl);
                            }
                        });
                        antd_field_label(ui, "授权访问级别", true, dark);
                        ui.vertical(|ui| {
                            ui.radio_value(&mut self.gis_auth_access_mode, "readonly".into(), "L1 只读查询（仅允许 SELECT、元数据与空间统计）");
                            ui.radio_value(&mut self.gis_auth_access_mode, "readwrite".into(), "L2 读写授权（允许分析结果入库，执行前需逐条确认）");
                        });
                        if self.gis_auth_access_mode == "readwrite" {
                            antd_checkbox(ui, &mut self.gis_auth_allow_ddl, "允许创建空间索引 / 表结构变更（L3 高危，强制二次审批）", dark);
                        }
                        let alert_msg = if self.gis_auth_access_mode == "readonly" {
                            "只读授权下，GIS AI 助手不会执行任何写入或表结构变更语句。"
                        } else {
                            "读写授权下，所有入库与 DDL 操作仍受分级审批门控保护，不会静默修改数据。"
                        };
                        antd_alert(ui, if self.gis_auth_access_mode == "readonly" { AlertKind::Info } else { AlertKind::Warning }, alert_msg, dark);
                    },
                    Some(|ui: &mut egui::Ui| {
                        if antd_button(ui, "确认授权并挂载", Some(Icon::Sparkles), BtnKind::Primary, dark).clicked() {
                            do_confirm = true;
                        }
                        ui.add_space(8.0);
                        if antd_button(ui, "取消", None, BtnKind::Default, dark).clicked() {
                            close_now = true;
                        }
                    }),
                );
                if do_confirm && !self.gis_auth_conn_id.is_empty() {
                    if let Some(c) = self.connections.iter().find(|c| c.id == self.gis_auth_conn_id).cloned() {
                        let mode_tag = if self.gis_auth_access_mode == "readonly" {
                            "L1 只读"
                        } else if self.gis_auth_allow_ddl {
                            "L2/L3 读写+DDL"
                        } else {
                            "L2 读写"
                        };
                        let lbl = format!("{} [{}]", c.name, mode_tag);
                        let h = self.agent_session.register_file(format!("db://{}", c.id), lbl.clone());
                        self.agent_selected_handle = h.id;
                        self.gis_auth_authorized_db = Some((c.id, c.name, mode_tag.into()));
                        self.status_text = format!("已授权 GIS AI 助手挂载数据库：{lbl}");
                        close_now = true;
                    }
                }
                if closed { close_now = true; }
            }
            ActiveModal::ConfirmDangerousSql => {
                let mut do_confirm = false;
                let pending_snapshot = self.pending_dangerous_sql.clone();
                if let Some(pending) = pending_snapshot {
                    let title = if pending.is_prod { "生产环境高危 SQL 确认" } else { "高危 SQL 执行确认" };
                    let closed = antd_modal_show(
                        ctx,
                        "confirm_dangerous_sql_modal",
                        480.0,
                        Some(Icon::AlertTriangle),
                        title,
                        Some(&format!("目标连接：{} · 执行环境：{}", pending.profile.name, self.sql_exec_mode)),
                        dark,
                        |ui| {
                            ui.spacing_mut().item_spacing.y = 8.0;
                            let reasons_text = pending.reasons.join(" ");
                            antd_alert(ui, AlertKind::Warning, &reasons_text, dark);
                            antd_field_label(ui, "即将执行的 SQL 预览", false, dark);
                            let code_bg = if dark { Color32::from_rgb(0x18, 0x1D, 0x1C) } else { Color32::from_rgb(0xFA, 0xFB, 0xF9) };
                            let code_border = if dark { Color32::from_rgb(0x35, 0x3D, 0x39) } else { Color32::from_rgb(0xE2, 0xE7, 0xE1) };
                            egui::Frame::new()
                                .fill(code_bg)
                                .stroke(Stroke::new(1.0_f32, code_border))
                                .corner_radius(CornerRadius::same(6))
                                .inner_margin(Margin::symmetric(10, 8))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.add(egui::Label::new(RichText::new(&pending.preview_sql).monospace().size(11.5)).wrap());
                                });
                        },
                        Some(|ui: &mut egui::Ui| {
                            if antd_button(ui, "确认继续执行", Some(Icon::Play), BtnKind::Danger, dark).clicked() {
                                do_confirm = true;
                            }
                            ui.add_space(8.0);
                            if antd_button(ui, "取消", None, BtnKind::Default, dark).clicked() {
                                close_now = true;
                            }
                        }),
                    );
                    if do_confirm {
                        if let Some(p) = self.pending_dangerous_sql.take() {
                            self.execute_sql_statements_now(p.profile, p.tab_id, p.stmts, p.is_selection);
                        }
                        close_now = true;
                    } else if closed || close_now {
                        self.pending_dangerous_sql = None;
                        close_now = true;
                    }
                } else {
                    close_now = true;
                }
            }
            ActiveModal::ConfirmDeleteConnection => {
                let mut do_delete = false;
                let pending_del = self.pending_delete_conn.clone();
                if let Some((id, name)) = pending_del {
                    let closed = antd_modal_show(
                        ctx,
                        "confirm_delete_conn_modal",
                        420.0,
                        Some(Icon::Trash),
                        "确认删除连接",
                        None,
                        dark,
                        |ui| {
                            antd_alert(
                                ui,
                                AlertKind::Danger,
                                &format!("确定要删除数据库连接「{name}」吗？该操作仅移除本地连接配置，不会影响远端数据库数据。"),
                                dark,
                            );
                        },
                        Some(|ui: &mut egui::Ui| {
                            if antd_button(ui, "确认删除", Some(Icon::Trash), BtnKind::Danger, dark).clicked() {
                                do_delete = true;
                            }
                            ui.add_space(8.0);
                            if antd_button(ui, "取消", None, BtnKind::Default, dark).clicked() {
                                close_now = true;
                            }
                        }),
                    );
                    if do_delete {
                        self.connections.retain(|c| c.id != id);
                        if self.active_conn_id.as_deref() == Some(id.as_str()) {
                            self.active_conn_id = self.connections.first().map(|c| c.id.clone());
                            self.active_db_override = None;
                            self.refresh_schemas_and_tables();
                            self.capture_active_tab_context();
                        }
                        let _ = self.store.save_connections(&self.connections);
                        let msg = format!("已删除连接「{name}」");
                        self.status_text = msg.clone();
                        self.push_toast(ToastKind::Success, msg);
                        self.pending_delete_conn = None;
                        close_now = true;
                    } else if closed || close_now {
                        self.pending_delete_conn = None;
                        close_now = true;
                    }
                } else {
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

fn parse_tls_mode(label: &str) -> (bool, storage_core::TlsMode) {
    if label.contains("主机名") || label.contains("VerifyFull") {
        (true, storage_core::TlsMode::VerifyFull)
    } else if label.contains("证书链") || label.contains("VerifyCA") {
        (true, storage_core::TlsMode::VerifyCa)
    } else if label.contains("不校验服务器证书") || label.contains("Require") {
        (true, storage_core::TlsMode::Require)
    } else {
        (false, storage_core::TlsMode::Disable)
    }
}

fn gis_db_tool_arg<'a>(args: &'a serde_json::Map<String, Value>, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|key| {
        args.get(*key)
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
    })
}

/// Executes approved GIS database L3 tools (K18) from the agent runtime.
/// Requires an explicitly authorized connection: L2 for exports, L3 for imports/DDL.
fn execute_gis_db_tool(
    tool: &str,
    args: &serde_json::Map<String, Value>,
    session: &gis_agent::AgentSession,
    connections: &[ConnectionProfile],
    authorized: Option<&(String, String, String)>,
) -> Result<gis_agent::DbToolResult, String> {
    let Some((auth_id, auth_name, mode)) = authorized else {
        return Err("尚未授权空间数据库：请先在 GIS AI 助手点击「关联数据库」完成授权并挂载连接。".into());
    };
    if !mode.contains("L2") {
        return Err(format!(
            "当前空间数据库授权「{auth_name} / {mode}」为只读，不允许写入或导出；请重新授权为 L2 读写/L3。"
        ));
    }
    let Some(profile) = connections.iter().find(|c| &c.id == auth_id).cloned() else {
        return Err("已授权的数据库连接不存在，请重新通过「关联数据库」授权。".into());
    };

    if matches!(tool, "gis_import_database" | "gis_import_postgis" | "gis_import_sqlite") {
        if !mode.contains("L3") {
            return Err(format!(
                "空间数据库授权「{auth_name} / {mode}」未允许 L3 DDL/表结构变更，无法入库；请勾选「允许创建空间索引/表结构变更」并重新授权。"
            ));
        }
        let handle = if let Some(id) = gis_db_tool_arg(
            args,
            &["sourceHandle", "source_handle", "inputHandle", "source"],
        ) {
            session
                .handles
                .get(id)
                .cloned()
                .ok_or_else(|| format!("未找到源矢量句柄：{id}"))?
        } else {
            session
                .handles
                .values()
                .find(|h| !h.path.starts_with("db://") && !h.is_temp)
                .cloned()
                .ok_or_else(|| "缺少输入矢量图层句柄，请先选择矢量文件".to_string())?
        };
        if handle.path.starts_with("db://") {
            return Err("源句柄是数据库连接，请选择本地矢量文件图层作为入库源。".into());
        }
        let inspect = gis_core::gdal_ffi::gdal_inspect(&gis_core::gdal_ffi::GdalInspectRequest {
            path: handle.path.clone(),
            open_options: Vec::new(),
            gdal_bin: None,
            env: BTreeMap::new(),
        })
        .map_err(|e| format!("读取源图层元数据失败：{e}"))?;
        let layer = inspect
            .layers
            .first()
            .ok_or("源矢量不包含可导入图层")?;
        let source_fields: Vec<String> = layer.fields.iter().map(|f| f.name.clone()).collect();
        let source_string_fields: Vec<String> = layer
            .fields
            .iter()
            .filter(|f| f.field_type.to_ascii_lowercase().contains("string"))
            .map(|f| f.name.clone())
            .collect();
        let stem = std::path::Path::new(&handle.path)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("import");
        let cleaned: String = stem
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '_' })
            .collect();
        let default_table = format!(
            "agent_{}",
            if cleaned.is_empty() { "import".to_string() } else { cleaned }
        );
        let target_table = gis_db_tool_arg(
            args,
            &["targetTable", "table", "target_table", "layerName", "layer"],
        )
        .unwrap_or(&default_table)
        .to_string();
        let import_mode = gis_db_tool_arg(args, &["importMode", "mode"]).unwrap_or("overwrite");
        let geom_col = gis_db_tool_arg(
            args,
            &["geometryColumn", "geomCol", "geometry_column"],
        )
        .unwrap_or("geom")
        .to_string();
        let spec = gis_exchange::ImportSpec {
            profile: profile.clone(),
            input_path: handle.path.clone(),
            layer_name: layer.name.clone(),
            source_fields,
            source_string_fields,
            target_table: target_table.clone(),
            import_mode: import_mode.to_string(),
            geom_col: geom_col.clone(),
            encoding: gis_db_tool_arg(args, &["encoding"]).unwrap_or("").to_string(),
            src_crs: gis_db_tool_arg(args, &["srcCrs", "src_crs"]).unwrap_or("").to_string(),
            dst_crs: gis_db_tool_arg(args, &["dstCrs", "dst_crs"]).unwrap_or("").to_string(),
            field_map: gis_db_tool_arg(args, &["fieldMap", "field_map"]).unwrap_or("").to_string(),
            gdal_options: String::new(),
            extra_args: "--config OGR_SQLITE_SYNCHRONOUS OFF".into(),
            make_valid: args.get("makeValid").and_then(|v| v.as_bool()).unwrap_or(false),
        };
        let request = gis_exchange::build_import_request(&spec)?;
        gis_core::gdal_ffi::gdal_vector_translate(&request)
            .map_err(|e| format!("空间数据库入库失败：{e}"))?;
        return Ok(gis_agent::DbToolResult::ok(format!(
            "已将 {} 入库到 {} · {}（几何列 {}，{} 要素）",
            handle.label,
            profile.name,
            target_table,
            geom_col,
            layer.feature_count.unwrap_or(0)
        )));
    }

    let table_arg = gis_db_tool_arg(
        args,
        &["table", "targetTable", "sourceTable", "tableName", "layerName", "layer"],
    )
    .ok_or("请指定要导出的数据库表（例如 public.roads 或 schema.table）")?;
    let (schema_opt, table_name) = gis_exchange::split_qualified_name(table_arg);
    if table_name.trim().is_empty() {
        return Err("要导出的数据库表名不能为空".into());
    }
    let default_out = format!("{}/gis_db_export.geojson", session.temp_dir);
    let output_path = gis_db_tool_arg(args, &["outputPath", "output_path", "path"])
        .map(|s| s.to_string())
        .unwrap_or(default_out);
    let mut format_ext = std::path::Path::new(&output_path)
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| format!(".{}", s.to_ascii_lowercase()))
        .unwrap_or_default();
    if format_ext.is_empty() {
        let fmt = gis_db_tool_arg(args, &["targetFormat", "format"])
            .unwrap_or("geojson")
            .to_ascii_lowercase();
        format_ext = format!(".{}", fmt.trim_start_matches('.'));
    }
    let geom_col = gis_db_tool_arg(
        args,
        &["geometryColumn", "geomCol", "geometry_column"],
    )
    .unwrap_or("geom")
    .to_string();
    let attributes: Vec<String> = args
        .get("attributes")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect::<Vec<String>>()
        })
        .unwrap_or_default();
    let out_layer =
        gis_db_tool_arg(args, &["outLayer", "layerName", "out_layer"]).unwrap_or(&table_name).to_string();
    let spec = gis_exchange::ExportSpec {
        profile: profile.clone(),
        schema: schema_opt.clone().unwrap_or_default(),
        table: table_name.clone(),
        attributes,
        geometry_column: Some(geom_col),
        output_path: output_path.clone(),
        format_ext,
        out_layer,
        src_crs: gis_db_tool_arg(args, &["srcCrs", "src_crs"]).unwrap_or("").to_string(),
        dst_crs: gis_db_tool_arg(args, &["dstCrs", "dst_crs"]).unwrap_or("").to_string(),
        encoding: gis_db_tool_arg(args, &["encoding"]).unwrap_or("").to_string(),
        field_map: gis_db_tool_arg(args, &["fieldMap", "field_map"]).unwrap_or("").to_string(),
        gdal_options: String::new(),
        extra_args: "--config OGR_SQLITE_SYNCHRONOUS OFF".into(),
    };
    let request = gis_exchange::build_export_request(&spec)?;
    gis_core::gdal_ffi::gdal_vector_translate(&request)
        .map_err(|e| format!("空间数据库导出失败：{e}"))?;
    Ok(gis_agent::DbToolResult::ok(format!(
        "已从 {} 导出 {}{} 到 {}",
        profile.name,
        schema_opt
            .as_deref()
            .map(|s| format!("{s}."))
            .unwrap_or_default(),
        table_name,
        output_path
    )))
}

fn render_bi_chart(ui: &mut egui::Ui, chart_type: &str, pts: &[bi_chart::ChartPoint], height: f32) {
    if pts.is_empty() {
        ui.label(RichText::new("暂无可绘制的数据，请先执行查询。").size(11.5).color(Color32::from_rgb(0x66, 0x73, 0x6A)));
        return;
    }
    if chart_type == "饼图" {
        let w = ui.available_width().max(220.0);
        let (resp, painter) = ui.allocate_painter(Vec2::new(w, height.min(240.0)), egui::Sense::hover());
        let rect = resp.rect;
        let center = egui::pos2(rect.left() + 120.0_f32.min(rect.width() * 0.35), rect.center().y);
        let radius = (rect.height() * 0.36).max(30.0);
        let total: f32 = pts.iter().map(|p| p.y.abs() as f32).sum();
        let total = if total > 0.0 { total } else { 1.0 };
        let palette = [
            Color32::from_rgb(0x1F, 0x88, 0xE5),
            Color32::from_rgb(0x10, 0xB9, 0x81),
            Color32::from_rgb(0xF5, 0x9E, 0x0B),
            Color32::from_rgb(0xEF, 0x44, 0x44),
            Color32::from_rgb(0x8B, 0x5C, 0xF6),
            Color32::from_rgb(0x06, 0xB6, 0xD4),
            Color32::from_rgb(0xEC, 0x48, 0x99),
            Color32::from_rgb(0x84, 0xCC, 0x16),
        ];
        let mut start = -std::f32::consts::FRAC_PI_2;
        for (i, p) in pts.iter().take(16).enumerate() {
            let frac = (p.y.abs() as f32) / total;
            let sweep = frac * std::f32::consts::TAU;
            if sweep <= 0.0 { continue; }
            let mut poly = vec![center];
            let steps = 14usize;
            for k in 0..=steps {
                let ang = start + sweep * (k as f32 / steps as f32);
                poly.push(egui::pos2(center.x + radius * ang.cos(), center.y + radius * ang.sin()));
            }
            painter.add(egui::Shape::convex_polygon(poly, palette[i % palette.len()], Stroke::NONE));
            start += sweep;
        }
        let mut ly = rect.top() + 14.0;
        for (i, p) in pts.iter().take(8).enumerate() {
            let lx = center.x + radius + 24.0;
            if lx + 60.0 > rect.right() { break; }
            painter.circle_filled(egui::pos2(lx, ly), 4.0, palette[i % palette.len()]);
            painter.text(egui::pos2(lx + 10.0, ly), egui::Align2::LEFT_CENTER, format!("{}: {:.2}", p.label, p.y), FontId::proportional(11.0), Color32::from_rgb(0x4B, 0x55, 0x63));
            ly += 20.0;
            if ly > rect.bottom() - 6.0 { break; }
        }
        return;
    }
    let vals: Vec<[f64; 2]> = pts.iter().map(|p| [p.x, p.y]).collect();
    Plot::new("bi_chart_plot").height(height).show(ui, |plot_ui| match chart_type {
        "折线" => {
            plot_ui.line(Line::new(PlotPoints::from_iter(vals.iter().copied())).color(BRAND_SKY));
        }
        "面积" => {
            plot_ui.line(Line::new(PlotPoints::from_iter(vals.iter().copied())).color(BRAND_SKY).fill(0.0_f32));
        }
        "散点" => {
            plot_ui.points(Points::new(PlotPoints::from_iter(vals.iter().copied())).radius(4.0_f32).color(BRAND_SKY));
        }
        _ => {
            let bars: Vec<Bar> = vals.iter().enumerate().map(|(i, v)| Bar::new((i + 1) as f64, v[1])).collect();
            plot_ui.bar_chart(BarChart::new(bars).width(0.6).color(BRAND_SKY));
        }
    });
}

fn json_i64(v: Option<&Value>) -> Option<i64> {
    v.and_then(|v| {
        v.as_i64()
            .or_else(|| v.as_u64().map(|n| n as i64))
            .or_else(|| v.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
    })
}

fn bi_kind_label(kind: ChartKind) -> &'static str {
    match kind {
        ChartKind::Bar => "柱状",
        ChartKind::Line => "折线",
        ChartKind::Area => "面积",
        ChartKind::Scatter => "散点",
        ChartKind::Pie => "饼图",
    }
}

fn bi_kind_from_label(label: &str) -> ChartKind {
    match label.trim().to_ascii_lowercase().as_str() {
        "折线" | "line" => ChartKind::Line,
        "面积" | "area" => ChartKind::Area,
        "散点" | "scatter" => ChartKind::Scatter,
        "饼图" | "pie" => ChartKind::Pie,
        _ => ChartKind::Bar,
    }
}

fn load_bi_saved_charts(store: &LocalStore) -> Vec<SavedBiChart> {
    store
        .load_bi_charts()
        .unwrap_or_default()
        .into_iter()
        .map(|c| SavedBiChart {
            id: c.id,
            title: c.name,
            sql: c.sql,
            chart_type: bi_kind_label(c.chart_kind).to_string(),
            x_col: c.x_column,
            y_col: c.y_column,
            aggregation: c.aggregation.unwrap_or_else(|| "原始值".into()),
            connection_id: c.connection_id,
            points: Vec::new(),
        })
        .collect()
}

fn saved_chart_to_config(c: &SavedBiChart) -> BiChartConfig {
    BiChartConfig {
        id: c.id.clone(),
        name: c.title.clone(),
        connection_id: c.connection_id.clone(),
        sql: c.sql.clone(),
        chart_kind: bi_kind_from_label(&c.chart_type),
        x_column: c.x_col.clone(),
        y_column: c.y_col.clone(),
        aggregation: Some(c.aggregation.clone()),
        created_at: Utc::now(),
    }
}

#[derive(Default)]
struct AgentWindowState {
    panel_pos: Option<(f32, f32)>,
    launcher_pos: Option<(f32, f32)>,
    maximized: bool,
}

fn load_agent_window_state(store: &LocalStore) -> AgentWindowState {
    let path = store.root().join("gis-agent-window.json");
    let Ok(text) = std::fs::read_to_string(path) else { return AgentWindowState::default(); };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else { return AgentWindowState::default(); };
    let to_pair = |key: &str| -> Option<(f32, f32)> {
        let arr = v.get(key)?.as_array()?;
        if arr.len() >= 2 {
            Some((arr[0].as_f64()? as f32, arr[1].as_f64()? as f32))
        } else { None }
    };
    AgentWindowState {
        panel_pos: to_pair("panelPos"),
        launcher_pos: to_pair("launcherPos"),
        maximized: v.get("maximized").and_then(|x| x.as_bool()).unwrap_or(false),
    }
}

fn save_agent_window_state(store: &LocalStore, panel_pos: Option<(f32, f32)>, launcher_pos: Option<(f32, f32)>, maximized: bool) {
    let payload = serde_json::json!({
        "panelPos": panel_pos.map(|(x, y)| vec![x, y]),
        "launcherPos": launcher_pos.map(|(x, y)| vec![x, y]),
        "maximized": maximized,
    });
    if let Ok(text) = serde_json::to_string_pretty(&payload) {
        let _ = std::fs::write(store.root().join("gis-agent-window.json"), text);
    }
}

fn load_agent_state(store: &LocalStore) -> (bool, Vec<gis_agent::PipelineTemplate>, Vec<gis_agent::AgentHistoryEntry>) {
    let path = store.root().join("gis-agent-state.json");
    let Ok(text) = std::fs::read_to_string(path) else {
        return (false, Vec::new(), Vec::new());
    };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else {
        return (false, Vec::new(), Vec::new());
    };
    let auto = v.get("autoApproveAll").and_then(|x| x.as_bool()).unwrap_or(false);
    let templates = v
        .get("templates")
        .cloned()
        .and_then(|x| serde_json::from_value::<Vec<gis_agent::PipelineTemplate>>(x).ok())
        .unwrap_or_default();
    let history = v
        .get("history")
        .cloned()
        .and_then(|x| serde_json::from_value::<Vec<gis_agent::AgentHistoryEntry>>(x).ok())
        .unwrap_or_default();
    (auto, templates, history)
}

fn save_agent_state(store: &LocalStore, auto_approve: bool, session: &AgentSession) {
    let payload = serde_json::json!({
        "autoApproveAll": auto_approve,
        "templates": session.templates,
        "history": session.history,
    });
    if let Ok(text) = serde_json::to_string_pretty(&payload) {
        let _ = std::fs::write(store.root().join("gis-agent-state.json"), text);
    }
}

fn short_time_hm(ts: &str) -> String {
    if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(ts) {
        dt.with_timezone(&chrono::Local).format("%m-%d %H:%M").to_string()
    } else if ts.len() >= 5 {
        ts.chars().rev().take(5).collect::<String>().chars().rev().collect()
    } else {
        ts.to_string()
    }
}

fn format_thousands(n: usize) -> String {
    let raw = n.to_string();
    let mut out = String::with_capacity(raw.len() + raw.len() / 3);
    for (i, ch) in raw.chars().enumerate() {
        if i > 0 && (raw.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

fn engine_slug(engine: DatabaseEngine) -> &'static str {
    match engine {
        DatabaseEngine::Postgres => "postgres",
        DatabaseEngine::Mysql => "mysql",
        DatabaseEngine::Mariadb => "mariadb",
        DatabaseEngine::Sqlite => "sqlite",
        DatabaseEngine::Sqlserver => "sqlserver",
        DatabaseEngine::Oracle => "oracle",
        DatabaseEngine::Mongodb => "mongodb",
    }
}

fn connection_engine_label(engine: DatabaseEngine) -> &'static str {
    match engine {
        DatabaseEngine::Postgres => "PostgreSQL",
        DatabaseEngine::Mysql => "MySQL",
        DatabaseEngine::Mariadb => "MariaDB",
        DatabaseEngine::Sqlite => "SQLite",
        DatabaseEngine::Sqlserver => "SQL Server",
        DatabaseEngine::Oracle => "Oracle",
        DatabaseEngine::Mongodb => "MongoDB",
    }
}


impl eframe::App for DbStudioNextApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_events(ctx);
        if !self.agent_model_planning
            && self.agent_session.running
            && !self.agent_session.plan.is_empty()
            && !self
                .agent_session
                .checkpoints
                .iter()
                .any(|c| c.approved.is_none())
        {
            self.step_gis_agent_plan();
            ctx.request_repaint_after(std::time::Duration::from_millis(120));
        }
        if self.last_auto_tick.elapsed() >= std::time::Duration::from_secs(30) {
            self.last_auto_tick = Instant::now();
            self.tick_automations();
        }

        if ctx.input(|i| i.modifiers.command && i.key_pressed(egui::Key::P)) {
            self.focus_table_filter = true;
        }

        let dark = self.dark_mode;
        let header_bg = if dark { Color32::from_rgb(0x1E, 0x24, 0x22) } else { Color32::from_rgb(0xF4, 0xF6, 0xF2) };
        let toolbar_bg = if dark { Color32::from_rgb(0x26, 0x2D, 0x2A) } else { Color32::from_rgb(0xF7, 0xF8, 0xF6) };
        let surface_bg = if dark { Color32::from_rgb(0x22, 0x28, 0x26) } else { Color32::WHITE };
        let border_col = if dark { Color32::from_rgb(0x35, 0x3D, 0x39) } else { Color32::from_rgb(0xE2, 0xE7, 0xE1) };
        let muted = if dark { Color32::from_rgb(0x9A, 0xAA, 0xBC) } else { Color32::from_rgb(0x66, 0x73, 0x6A) };

        egui::TopBottomPanel::top("menu_bar")
            .frame(egui::Frame::new().fill(header_bg).inner_margin(Margin::ZERO))
            .show_separator_line(false)
            .show(ctx, |ui| {
                self.render_menu_bar(ui, ctx);
            });

        egui::TopBottomPanel::top("top_bar")
            .frame(
                egui::Frame::new()
                    .fill(toolbar_bg)
                    .inner_margin(Margin::symmetric(12, 8)),
            )
            .show_separator_line(true)
            .show(ctx, |ui| {
                self.render_top_bar(ui, ctx);
            });

        // Outer App Status Bar (matches bottom row of original screenshot)
        egui::TopBottomPanel::bottom("outer_status_bar")
            .frame(
                egui::Frame::new()
                    .fill(toolbar_bg)
                    .inner_margin(Margin::symmetric(10, 3)),
            )
            .show_separator_line(true)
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

        let side_resp = egui::SidePanel::left("object_browser")
            .default_width(self.sidebar_width.clamp(220.0, 480.0))
            .min_width(220.0)
            .max_width(480.0)
            .resizable(true)
            .show_separator_line(true)
            .frame(
                egui::Frame::new()
                    .fill(header_bg)
                    .inner_margin(Margin::symmetric(8, 8)),
            )
            .show(ctx, |ui| {
                self.render_sidebar(ui);
            });
        let side_w = side_resp.response.rect.width();
        if (side_w - self.sidebar_width).abs() > 0.5
            && (220.0..=480.0).contains(&side_w)
            && ctx.input(|i| !i.pointer.any_down())
        {
            self.sidebar_width = side_w;
            self.ui_layout_dirty = true;
        }
        if self.ui_layout_dirty && ctx.input(|i| !i.pointer.any_down()) {
            let _ = self.store.save_ui_layout(&storage_core::UiLayoutState {
                sidebar_width: self.sidebar_width,
                sidebar_conn_height: self.sidebar_conn_height,
            });
            self.ui_layout_dirty = false;
        }

        self.render_right_drawer(ctx);

        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(surface_bg).inner_margin(Margin::symmetric(8, 0)))
            .show(ctx, |ui| match self.workspace {
                WorkspaceMode::SqlEditor => self.render_sql_workbench(ui),
                WorkspaceMode::GisExchange => self.render_gis_exchange(ui),
                WorkspaceMode::MongoDocuments => self.render_mongo_documents(ui),
            });

        if self.workspace == WorkspaceMode::GisExchange && self.ai_modal.gis_agent_enabled && self.drawer != RightDrawer::GisAgent {
            self.render_gis_agent_launcher(ctx);
        }
        if !self.auto_running.is_empty() || self.automations.iter().any(|t| t.enabled) {
            ctx.request_repaint_after(std::time::Duration::from_secs(1));
        }
        self.render_modals(ctx);
        self.render_toasts(ctx);

        // Wake the UI while background model/query/GIS/export tasks are running so
        // their completion events paint immediately without requiring mouse input.
        let bg_active = self.tables_loading
            || self.gis_preview_loading
            || self.gis_migrate_busy
            || self.gis_transfer_busy
            || self.export_busy
            || self.mongo_busy
            || self.mongo_io_busy
            || self.mongo_indexes_loading
            || self.mongo_ai_busy
            || self.agent_model_planning
            || self.agent_session.running
            || !self.ai_schema_tables_loading.is_empty()
            || self.ai_busy
            || self.ai_testing
            || self.sync_mapping_loading
            || self.tde_loading
            || self.tabs.iter().any(|t| t.running);
        if bg_active {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }

        // Crisp 1px outer border when window is unmaximized (frameless window)
        let is_max = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        if !is_max {
            let sr = ctx.screen_rect();
            ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::new("frameless_win_border")))
                .rect_stroke(sr, 0.0, Stroke::new(1.0_f32, border_col), egui::StrokeKind::Inside);
        }
    }
}


fn task_label_for_key(key: &str) -> &'static str {
    match key {
        "generate" => "生成 SQL",
        "ask" => "自由问答",
        "repair" => "修复失败 SQL",
        "explain" => "解释 SQL",
        "optimize" => "优化建议",
        "gis" => "空间 SQL",
        "explain-plan" => "解释执行计划",
        _ => "生成 SQL",
    }
}

/// Split an AI reply into (explanation, sql) by extracting the first fenced code block.
fn split_ai_sql_reply(text: &str) -> (String, String) {
    if let Some(start) = text.find("```") {
        let after = &text[start + 3..];
        let body_start = if let Some(rest) = after.strip_prefix("sql") {
            rest
        } else if let Some(rest) = after.strip_prefix("SQL") {
            rest
        } else {
            after
        };
        if let Some((_lang, body)) = body_start.split_once('\n') {
            if let Some(end) = body.find("```") {
                let sql = body[..end].trim().to_string();
                let before = text[..start].trim();
                let after_block = body[end + 3..].trim();
                let mut expl = String::new();
                if !before.is_empty() {
                    expl.push_str(before);
                }
                if !after_block.is_empty() {
                    if !expl.is_empty() {
                        expl.push('\n');
                    }
                    expl.push_str(after_block);
                }
                return (expl.trim().to_string(), sql);
            }
        }
    }
    let trimmed = text.trim();
    let first_word = trimmed
        .split_whitespace()
        .next()
        .unwrap_or("")
        .trim_matches(|c: char| !c.is_ascii_alphabetic())
        .to_ascii_uppercase();
    if matches!(
        first_word.as_str(),
        "SELECT" | "WITH" | "CREATE" | "ALTER" | "DROP" | "UPDATE" | "DELETE" | "INSERT" | "EXPLAIN"
    ) {
        return (String::new(), trimmed.to_string());
    }
    (trimmed.to_string(), String::new())
}

fn ai_alert_colors(kind: AlertKind, dark: bool) -> (Color32, Color32, Color32, Icon) {
    match (kind, dark) {
        (AlertKind::Info, false) => (Color32::from_rgb(0xE8, 0xF1, 0xF8), Color32::from_rgb(0xBF, 0xD4, 0xE6), Color32::from_rgb(0x1E, 0x3A, 0x52), Icon::Info),
        (AlertKind::Info, true) => (Color32::from_rgb(0x1C, 0x2A, 0x36), Color32::from_rgb(0x31, 0x52, 0x6E), Color32::from_rgb(0xC9, 0xDE, 0xF2), Icon::Info),
        (AlertKind::Success, false) => (Color32::from_rgb(0xF6, 0xFF, 0xED), Color32::from_rgb(0xB7, 0xEB, 0x8F), Color32::from_rgb(0x13, 0x52, 0x00), Icon::Check),
        (AlertKind::Success, true) => (Color32::from_rgb(0x16, 0x2B, 0x1E), Color32::from_rgb(0x27, 0x49, 0x33), Color32::from_rgb(0x95, 0xDE, 0x64), Icon::Check),
        (AlertKind::Warning, false) => (Color32::from_rgb(0xFF, 0xF7, 0xE8), Color32::from_rgb(0xFF, 0xD5, 0x91), Color32::from_rgb(0x8A, 0x4B, 0x00), Icon::AlertTriangle),
        (AlertKind::Warning, true) => (Color32::from_rgb(0x36, 0x2A, 0x1A), Color32::from_rgb(0x6E, 0x50, 0x24), Color32::from_rgb(0xFF, 0xD0, 0x8A), Icon::AlertTriangle),
        (AlertKind::Danger, false) => (Color32::from_rgb(0xFF, 0xF1, 0xF0), Color32::from_rgb(0xFF, 0xCC, 0xC7), Color32::from_rgb(0xA8, 0x07, 0x1A), Icon::AlertTriangle),
        (AlertKind::Danger, true) => (Color32::from_rgb(0x3A, 0x1E, 0x1F), Color32::from_rgb(0x6E, 0x31, 0x33), Color32::from_rgb(0xFF, 0xB3, 0xAE), Icon::AlertTriangle),
    }
}

fn ai_alert_card(
    ui: &mut egui::Ui,
    kind: AlertKind,
    title: &str,
    desc: Option<&str>,
    width: f32,
    dark: bool,
) {
    let (bg, border, fg, icon) = ai_alert_colors(kind, dark);
    egui::Frame::new()
        .fill(bg)
        .stroke(Stroke::new(1.0_f32, border))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(10, 7))
        .show(ui, |ui| {
            ui.set_width((width - 20.0).max(60.0));
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 7.0;
                let (ir, _) = ui.allocate_exact_size(Vec2::splat(13.0), egui::Sense::hover());
                paint_icon(ui.painter(), ir, icon, fg);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.add(egui::Label::new(RichText::new(title).size(10.0).color(fg)).wrap());
                    if let Some(d) = desc {
                        ui.add(
                            egui::Label::new(RichText::new(d).size(9.0).color(fg.gamma_multiply(0.86))).wrap(),
                        );
                    }
                });
            });
        });
}

fn ai_compact_combo(
    ui: &mut egui::Ui,
    id_salt: impl std::hash::Hash,
    selected_text: impl Into<egui::WidgetText>,
    width: f32,
    dark: bool,
    close_on_click_outside: bool,
    add_contents: impl FnOnce(&mut egui::Ui),
) {
    let pal = AntPalette::for_theme(dark);
    let width = width.max(80.0);
    let selected_widget: egui::WidgetText = selected_text.into();
    ui.allocate_ui_with_layout(
        egui::vec2(width, 26.0),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.set_width(width);
            ui.spacing_mut().interact_size.y = 26.0;
            let v = ui.visuals_mut();
            v.widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
            v.widgets.inactive.bg_fill = Color32::TRANSPARENT;
            v.widgets.inactive.bg_stroke = Stroke::NONE;
            v.widgets.hovered.weak_bg_fill = Color32::TRANSPARENT;
            v.widgets.hovered.bg_fill = Color32::TRANSPARENT;
            v.widgets.hovered.bg_stroke = Stroke::NONE;
            v.widgets.open.weak_bg_fill = Color32::TRANSPARENT;
            v.widgets.open.bg_fill = Color32::TRANSPARENT;
            v.widgets.open.bg_stroke = Stroke::NONE;
            v.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, pal.text);
            v.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, pal.text);
            v.widgets.open.fg_stroke = Stroke::new(1.0_f32, pal.text);
            let mut cb = egui::ComboBox::from_id_salt(id_salt)
                .width((width - 4.0).max(60.0))
                .height(260.0)
                .selected_text(selected_widget)
                .icon(move |ui, rect, _visuals, is_open, _above| {
                    let icon = if is_open { Icon::ChevronUp } else { Icon::ChevronDown };
                    paint_icon(ui.painter(), rect.shrink(1.0), icon, pal.text_muted);
                });
            if close_on_click_outside {
                cb = cb.close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
            }
            cb.show_ui(ui, add_contents);
        },
    );
}

fn ai_boxed_combo(
    ui: &mut egui::Ui,
    id_salt: impl std::hash::Hash,
    selected_text: &str,
    width: f32,
    dark: bool,
    close_on_click_outside: bool,
    add_contents: impl FnOnce(&mut egui::Ui),
) {
    let pal = AntPalette::for_theme(dark);
    let width = width.max(80.0);
    egui::Frame::new()
        .fill(pal.surface)
        .stroke(Stroke::new(1.0_f32, if dark { pal.border_control } else { Color32::from_rgb(0xCB, 0xD3, 0xCD) }))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(8, 0))
        .show(ui, |ui| {
            ui.set_width((width - 16.0).max(60.0));
            ui.set_min_height(26.0);
            ui.set_max_height(26.0);
            ai_compact_combo(
                ui,
                id_salt,
                egui::RichText::new(selected_text).size(10.5).color(pal.text),
                (width - 18.0).max(60.0),
                dark,
                close_on_click_outside,
                add_contents,
            );
        });
}


fn ai_link_button(
    ui: &mut egui::Ui,
    icon: Option<Icon>,
    label: &str,
    font_size: f32,
    icon_size: f32,
    color: Color32,
) -> egui::Response {
    ai_link_button_ex(ui, icon, label, font_size, icon_size, 4.0, color)
}

fn ai_link_button_ex(
    ui: &mut egui::Ui,
    icon: Option<Icon>,
    label: &str,
    font_size: f32,
    icon_size: f32,
    icon_gap: f32,
    color: Color32,
) -> egui::Response {
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_string(), FontId::proportional(font_size), color);
    let iw = if icon.is_some() { icon_size } else { 0.0 };
    let gap = if icon.is_some() && !label.is_empty() { icon_gap } else { 0.0 };
    let desired = Vec2::new(iw + gap + galley.size().x, (icon_size.max(font_size) + 4.0).max(16.0));
    let (rect, resp) = ui.allocate_exact_size(desired, egui::Sense::click());
    let mut x = rect.left();
    if let Some(ic) = icon {
        let ir = egui::Rect::from_min_size(egui::pos2(x, rect.center().y - icon_size * 0.5), Vec2::splat(icon_size));
        paint_icon(ui.painter(), ir, ic, color);
        x += iw + gap;
    }
    ui.painter().galley(
        egui::pos2(x, rect.center().y - galley.size().y * 0.5),
        galley,
        color,
    );
    resp
}

fn ai_action_button(
    ui: &mut egui::Ui,
    icon: Option<Icon>,
    label: &str,
    primary: bool,
    danger: bool,
    disabled: bool,
    height: f32,
    font_size: f32,
    dark: bool,
) -> egui::Response {
    let pal = AntPalette::for_theme(dark);
    let (fill_base, stroke_base, text_col) = if disabled {
        let fill = if dark { Color32::from_rgb(0x2A, 0x30, 0x2E) } else { Color32::from_rgb(0xF5, 0xF5, 0xF5) };
        let stroke = if dark { pal.border } else { Color32::from_rgb(0xE0, 0xE0, 0xE0) };
        let text = if dark { Color32::from_rgb(0x6B, 0x77, 0x72) } else { Color32::from_rgb(0xBF, 0xBF, 0xBF) };
        (fill, Some(stroke), text)
    } else if primary {
        (pal.brand, None, Color32::WHITE)
    } else if danger {
        (pal.surface, Some(BRAND_DANGER), BRAND_DANGER)
    } else {
        (
            pal.surface,
            Some(if dark { pal.border_control } else { Color32::from_rgb(0xD9, 0xD9, 0xD9) }),
            pal.text,
        )
    };
    let galley = ui.painter().layout_no_wrap(label.to_string(), FontId::proportional(font_size), text_col);
    let icon_w = if icon.is_some() { 13.0 } else { 0.0 };
    let gap = if icon.is_some() && !label.is_empty() { 5.0 } else { 0.0 };
    let pad_x = if primary { 14.0 } else if danger { 11.0 } else { 8.0 };
    let desired = egui::vec2(pad_x * 2.0 + icon_w + gap + galley.size().x, height);
    let sense = if disabled { egui::Sense::hover() } else { egui::Sense::click() };
    let (rect, resp) = ui.allocate_exact_size(desired, sense);
    let hovered = resp.hovered() && !disabled;
    let fill = if disabled {
        fill_base
    } else if primary {
        if hovered {
            if dark { Color32::from_rgb(0x6E, 0x9F, 0xC8) } else { Color32::from_rgb(0x26, 0x4D, 0x72) }
        } else {
            fill_base
        }
    } else if danger && hovered {
        if dark { Color32::from_rgb(0x3A, 0x1E, 0x1F) } else { Color32::from_rgb(0xFF, 0xF1, 0xF0) }
    } else if hovered {
        if dark { Color32::from_rgb(0x31, 0x39, 0x36) } else { Color32::from_rgb(0xED, 0xF1, 0xED) }
    } else {
        fill_base
    };
    let stroke = if primary {
        None
    } else if disabled {
        stroke_base
    } else if hovered && !danger {
        Some(if dark { pal.brand } else { Color32::from_rgb(0x9F, 0xC3, 0xB9) })
    } else {
        stroke_base
    };
    ui.painter().rect_filled(rect, CornerRadius::same(6), fill);
    if let Some(sc) = stroke {
        ui.painter().rect_stroke(rect, CornerRadius::same(6), Stroke::new(1.0_f32, sc), egui::StrokeKind::Inside);
    }
    let mut x = rect.left() + pad_x;
    if let Some(ic) = icon {
        let ir = egui::Rect::from_min_size(egui::pos2(x, rect.center().y - 6.5), Vec2::new(13.0, 13.0));
        paint_icon(ui.painter(), ir, ic, text_col);
        x += icon_w + gap;
    }
    ui.painter().galley(egui::pos2(x, rect.center().y - galley.size().y * 0.5), galley, text_col);
    resp
}


fn history_modal_close_button(ui: &mut egui::Ui, dark: bool) -> egui::Response {
    let pal = AntPalette::for_theme(dark);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(28.0, 28.0), egui::Sense::click());
    let resp = resp.on_hover_text("关闭 (Esc)");
    if resp.hovered() {
        let bg = if dark { Color32::from_rgb(0x32, 0x3B, 0x37) } else { Color32::from_rgb(0xF0, 0xF3, 0xF0) };
        ui.painter().rect_filled(rect, CornerRadius::same(6), bg);
    }
    let col = if resp.hovered() { pal.text } else { pal.text_muted };
    let r = 6.2_f32;
    let c = rect.center();
    let s = Stroke::new(1.6_f32, col);
    ui.painter().line_segment([egui::pos2(c.x - r, c.y - r), egui::pos2(c.x + r, c.y + r)], s);
    ui.painter().line_segment([egui::pos2(c.x + r, c.y - r), egui::pos2(c.x - r, c.y + r)], s);
    resp
}

fn history_favorite_modal(
    ctx: &egui::Context,
    dark: bool,
    title: &mut String,
) -> (bool, bool) {
    let pal = AntPalette::for_theme(dark);
    let backdrop = if dark {
        Color32::from_rgba_unmultiplied(0x00, 0x00, 0x00, 128)
    } else {
        Color32::from_rgba_unmultiplied(0x00, 0x00, 0x00, 72)
    };
    let mut closed = false;
    let mut save = false;
    let mut edit_title = title.clone();
    let modal_area = egui::Modal::default_area(egui::Id::new("query_history_favorite_modal"))
        .anchor(egui::Align2::CENTER_TOP, egui::vec2(0.0, 131.0));
    let modal_resp = egui::Modal::new(egui::Id::new("query_history_favorite_modal"))
        .area(modal_area)
        .backdrop_color(backdrop)
        .frame(antd_modal_frame(dark))
        .show(ctx, |ui| {
            ui.set_width(520.0);
            ui.spacing_mut().item_spacing.y = 0.0;
            // Borderless AntD modal header (24px horizontal padding)
            egui::Frame::new()
                .fill(pal.surface)
                .inner_margin(Margin { left: 24, right: 14, top: 18, bottom: 5 })
                .show(ui, |ui| {
                    ui.set_width(482.0);
                    ui.allocate_ui_with_layout(
                        Vec2::new(482.0, 28.0),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            ui.set_width(482.0);
                            ui.label(
                                RichText::new("收藏查询")
                                    .size(16.0)
                                    .strong()
                                    .color(pal.text),
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if history_modal_close_button(ui, dark).clicked() {
                                        closed = true;
                                    }
                                },
                            );
                        },
                    );
                });
            // Body: 24px side padding, 32px AntD input, secondary note
            egui::Frame::new()
                .fill(pal.surface)
                .inner_margin(Margin { left: 24, right: 24, top: 0, bottom: 20 })
                .show(ui, |ui| {
                    ui.set_width(472.0);
                    antd_input_sized(ui, &mut edit_title, "收藏名称", 472.0, 32.0, 14.0, 11.0, false, dark);
                    if edit_title.chars().count() > 120 {
                        edit_title = edit_title.chars().take(120).collect();
                    }
                    ui.add_space(12.0);
                    ui.add(
                        egui::Label::new(
                            RichText::new("SQL 将由系统安全存储加密后保存在本机。")
                                .size(12.0)
                                .color(pal.text_muted),
                        )
                        .wrap(),
                    );
                    ui.add_space(15.0);
                    let can_save = !edit_title.trim().is_empty();
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if !can_save {
                            ui.add_enabled_ui(false, |ui| {
                                let _ = antd_button_sized(
                                    ui, "保存收藏", None, BtnKind::Primary, 32.0, 14.0, 15.5, dark,
                                );
                            });
                        } else if antd_button_sized(
                            ui, "保存收藏", None, BtnKind::Primary, 32.0, 14.0, 15.5, dark,
                        )
                        .clicked()
                        {
                            save = true;
                        }
                        ui.add_space(8.0);
                        if antd_button_sized(
                            ui, "取消", None, BtnKind::Default, 32.0, 14.0, 18.0, dark,
                        )
                        .clicked()
                        {
                            closed = true;
                        }
                    });
                });
        });
    if modal_resp.should_close() {
        closed = true;
    }
    *title = edit_title;
    (closed, save)
}

fn history_popconfirm(
    ctx: &egui::Context,
    id_salt: &str,
    anchor: Option<egui::Rect>,
    width: f32,
    title: &str,
    description: Option<&str>,
    ok_text: &str,
    dark: bool,
) -> Option<bool> {
    let pal = AntPalette::for_theme(dark);
    let screen = ctx.screen_rect();
    let fill = if dark { Color32::from_rgb(0x26, 0x2D, 0x2A) } else { Color32::WHITE };
    let anchor_rect = anchor.unwrap_or(egui::Rect::from_min_size(
        egui::pos2(screen.right() - 80.0, screen.top() + 120.0),
        egui::vec2(72.0, 28.0),
    ));
    let mut right = anchor_rect.center().x + 48.0;
    right = right.min(screen.right() - 0.8);
    let bottom = anchor_rect.top() - 16.0;
    let mut result: Option<bool> = None;
    let area = egui::Area::new(egui::Id::new(id_salt))
        .order(egui::Order::Foreground)
        .pivot(egui::Align2::RIGHT_BOTTOM)
        .fixed_pos(egui::pos2(right, bottom))
        .show(ctx, |ui| {
            egui::Frame::new()
                .fill(fill)
                .stroke(Stroke::new(1.0_f32, pal.border))
                .corner_radius(CornerRadius::same(8))
                .shadow(egui::Shadow {
                    offset: [0, 6],
                    blur: 16,
                    spread: 0,
                    color: Color32::from_black_alpha(if dark { 100 } else { 32 }),
                })
                .inner_margin(Margin { left: 12, right: 12, top: 12, bottom: 12 })
                .show(ui, |ui| {
                    let content_w = width - 24.0;
                    ui.set_width(content_w);
                    ui.spacing_mut().item_spacing.y = 0.0;
                    let icon_box = egui::vec2(14.4, 20.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        let (icon_rect, _) = ui.allocate_exact_size(icon_box, egui::Sense::hover());
                        let c = icon_rect.center();
                        ui.painter().circle_filled(c, 7.2, Color32::from_rgb(0xFA, 0xAD, 0x14));
                        ui.painter().text(
                            c + egui::vec2(0.0, 0.1),
                            egui::Align2::CENTER_CENTER,
                            "!",
                            FontId::proportional(10.5),
                            Color32::WHITE,
                        );
                        ui.add_space(8.5);
                        ui.add(
                            egui::Label::new(
                                RichText::new(title).size(14.0).strong().color(pal.text),
                            )
                            .wrap(),
                        );
                    });
                    if let Some(desc) = description {
                        ui.add_space(5.0);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 0.0;
                            ui.add_space(14.4 + 8.5);
                            ui.add(
                                egui::Label::new(
                                    RichText::new(desc).size(14.0).color(pal.text),
                                )
                                .wrap(),
                            );
                        });
                    }
                    ui.add_space(12.0);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if antd_button_sized(
                            ui,
                            ok_text,
                            None,
                            BtnKind::Primary,
                            24.0,
                            12.0,
                            11.5,
                            dark,
                        )
                        .clicked()
                        {
                            result = Some(true);
                        }
                        ui.add_space(8.0);
                        if antd_button_sized(
                            ui,
                            "取消",
                            None,
                            BtnKind::Default,
                            24.0,
                            12.0,
                            10.0,
                            dark,
                        )
                        .clicked()
                        {
                            result = Some(false);
                        }
                    });
                });
        });
    let rect = area.response.rect;
    if result.is_none() && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        result = Some(false);
    }
    if result.is_none() && ctx.input(|i| i.pointer.any_click()) {
        if let Some(pos) = ctx.input(|i| i.pointer.interact_pos()) {
            if !rect.contains(pos) && !anchor_rect.contains(pos) {
                result = Some(false);
            }
        }
    }
    let arrow_x = anchor_rect
        .center()
        .x
        .clamp(rect.left() + 12.0, rect.right() - 12.0);
    let arrow_layer = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Foreground,
        egui::Id::new(id_salt).with("arrow"),
    ));
    arrow_layer.add(egui::Shape::convex_polygon(
        vec![
            egui::pos2(arrow_x - 6.0, rect.bottom() - 0.5),
            egui::pos2(arrow_x + 6.0, rect.bottom() - 0.5),
            egui::pos2(arrow_x, rect.bottom() + 6.0),
        ],
        fill,
        Stroke::NONE,
    ));
    result
}

fn history_default_title(sql: &str) -> String {
    let first_line = sql.trim().lines().next().unwrap_or("");
    let collapsed = first_line.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        "未命名查询".into()
    } else {
        collapsed.chars().take(72).collect()
    }
}

fn format_history_time(value: &chrono::DateTime<chrono::Utc>) -> String {
    value.with_timezone(&chrono::Local).format("%Y/%m/%d %H:%M").to_string()
}

fn history_command_from_sql(sql: &str) -> Option<String> {
    for line in sql.lines() {
        let trimmed = line.trim_start();
        if trimmed.is_empty() || trimmed.starts_with("--") {
            continue;
        }
        let word: String = trimmed
            .chars()
            .take_while(|c| c.is_ascii_alphabetic())
            .collect();
        if word.is_empty() {
            return None;
        }
        let upper = word.to_ascii_uppercase();
        return if upper.len() <= 16 { Some(upper) } else { None };
    }
    None
}

fn history_tag(
    ui: &mut egui::Ui,
    icon: Option<Icon>,
    text: &str,
    kind: HistoryTagKind,
    dark: bool,
) {
    let (bg, border, fg) = match (kind, dark) {
        (HistoryTagKind::Default, false) => (
            Color32::from_rgb(0xFA, 0xFA, 0xFA),
            Color32::from_rgb(0xD9, 0xD9, 0xD9),
            Color32::from_rgb(0x4B, 0x5B, 0x54),
        ),
        (HistoryTagKind::Default, true) => (
            Color32::from_rgb(0x2A, 0x31, 0x2E),
            Color32::from_rgb(0x3B, 0x46, 0x42),
            Color32::from_rgb(0xB8, 0xC7, 0xC1),
        ),
        (HistoryTagKind::Success, false) => (
            Color32::from_rgb(0xF6, 0xFF, 0xED),
            Color32::from_rgb(0xB7, 0xEB, 0x8F),
            Color32::from_rgb(0x38, 0x9E, 0x0D),
        ),
        (HistoryTagKind::Success, true) => (
            Color32::from_rgb(0x16, 0x2B, 0x1E),
            Color32::from_rgb(0x27, 0x49, 0x33),
            Color32::from_rgb(0x95, 0xDE, 0x64),
        ),
        (HistoryTagKind::Error, false) => (
            Color32::from_rgb(0xFF, 0xF2, 0xF0),
            Color32::from_rgb(0xFF, 0xCC, 0xC7),
            Color32::from_rgb(0xCF, 0x13, 0x22),
        ),
        (HistoryTagKind::Error, true) => (
            Color32::from_rgb(0x3A, 0x1E, 0x1F),
            Color32::from_rgb(0x6E, 0x31, 0x33),
            Color32::from_rgb(0xFF, 0xB3, 0xAE),
        ),
    };
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_string(), FontId::proportional(12.0), fg);
    let iw = if icon.is_some() { 11.0 } else { 0.0 };
    let gap = if icon.is_some() && !text.is_empty() { 3.0 } else { 0.0 };
    let desired = Vec2::new(galley.size().x + iw + gap + 12.0, 20.0);
    let (rect, resp) = ui.allocate_exact_size(desired, egui::Sense::hover());
    ui.painter().rect_filled(rect, CornerRadius::same(3), bg);
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(3),
        Stroke::new(1.0_f32, border),
        egui::StrokeKind::Inside,
    );
    let mut x = rect.left() + 6.0;
    if let Some(ic) = icon {
        paint_icon(
            ui.painter(),
            egui::Rect::from_min_size(egui::pos2(x, rect.center().y - 5.5), Vec2::splat(11.0)),
            ic,
            fg,
        );
        x += iw + gap;
    }
    ui.painter().galley(
        egui::pos2(x, rect.center().y - galley.size().y * 0.5),
        galley,
        fg,
    );
    let _ = resp;
}

fn history_sql_box(
    ui: &mut egui::Ui,
    id: impl std::hash::Hash,
    sql: &str,
    width: f32,
    bg: Color32,
    border: Color32,
    fg: Color32,
) {
    egui::Frame::new()
        .fill(bg)
        .stroke(Stroke::new(1.0_f32, border))
        .corner_radius(CornerRadius::same(5))
        .inner_margin(Margin::symmetric(9, 9))
        .show(ui, |ui| {
            ui.set_width((width - 18.0).max(80.0));
            ScrollArea::vertical()
                .id_salt(id)
                .max_height(122.0)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.add(
                        egui::Label::new(
                            RichText::new(sql.to_string())
                                .font(FontId::monospace(12.0))
                                .line_height(Some(18.0))
                                .color(fg),
                        )
                        .wrap(),
                    );
                });
        });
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
    std::panic::set_hook(Box::new(|info| {
        let ts = Utc::now().to_rfc3339();
        let msg = format!("[{ts}] PANIC: {info}\n");
        eprint!("{msg}");
        let dir = LocalStore::default_dir();
        let _ = std::fs::create_dir_all(&dir);
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join("crash.log"))
        {
            use std::io::Write;
            let _ = f.write_all(msg.as_bytes());
        }
    }));
    let started_at = Instant::now();
    #[cfg(target_os = "windows")]
    if std::env::var_os("WGPU_BACKEND").is_none() {
        std::env::set_var("WGPU_BACKEND", "gl");
    }

    let mut viewport = egui::ViewportBuilder::default()
        .with_title("DB Studio")
        .with_decorations(false)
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

#[cfg(test)]
mod k18_tests {
    use super::*;
    use serde_json::json;

    fn env_map() -> BTreeMap<String, String> {
        let mut map = BTreeMap::new();
        for path in ["docker/.env", "../docker/.env", "../../docker/.env", "../../../docker/.env"] {
            if let Ok(content) = std::fs::read_to_string(path) {
                for line in content.lines() {
                    let text = line.trim();
                    if text.is_empty() || text.starts_with('#') {
                        continue;
                    }
                    if let Some((key, value)) = text.split_once('=') {
                        map.insert(key.trim().to_string(), value.trim().to_string());
                    }
                }
                break;
            }
        }
        map
    }

    fn pg_profile(env: &BTreeMap<String, String>) -> ConnectionProfile {
        let now = chrono::Utc::now();
        ConnectionProfile {
            id: "live-pg-k18".into(),
            name: "PostgreSQL K18".into(),
            engine: DatabaseEngine::Postgres,
            host: Some("127.0.0.1".into()),
            port: Some(env.get("DBSTUDIO_POSTGIS_PORT").and_then(|v| v.parse().ok()).unwrap_or(25432)),
            database: Some(env.get("DBSTUDIO_PG_DATABASE").cloned().unwrap_or_else(|| "dbstudio_test".into())),
            user: Some(env.get("DBSTUDIO_PG_USER").cloned().unwrap_or_else(|| "dbstudio".into())),
            password: Some(env.get("DBSTUDIO_PG_PASSWORD").cloned().unwrap_or_default()),
            path: None,
            uri: None,
            encrypt: None,
            trust_server_certificate: None,
            ssl: false,
            tls_mode: storage_core::TlsMode::Disable,
            tls_ca_pem: None,
            tls_client_cert_pem: None,
            tls_client_key_pem: None,
            tls_client_key_passphrase: None,
            read_only: false,
            ssh: None,
            service_name: None,
            created_at: now,
            updated_at: now,
        }
    }

    #[test]
    fn k18_authorization_gates_prevent_unauthorized_database_actions() {
        let mut session = AgentSession::new();
        let dummy = ConnectionProfile::new_sqlite("local", ":memory:");
        let args = serde_json::Map::from_iter([
            ("sourceHandle".to_string(), json!("L1")),
            ("table".to_string(), json!("public.roads")),
        ]);
        let err = execute_gis_db_tool("gis_import_database", &args, &session, &[dummy.clone()], None).unwrap_err();
        assert!(err.contains("尚未授权"), "err={err}");

        let readonly = (dummy.id.clone(), dummy.name.clone(), "L1 只读".to_string());
        let err = execute_gis_db_tool("gis_import_database", &args, &session, &[dummy.clone()], Some(&readonly)).unwrap_err();
        assert!(err.contains("只读"), "err={err}");
        let err = execute_gis_db_tool("gis_export_database", &args, &session, &[dummy.clone()], Some(&readonly)).unwrap_err();
        assert!(err.contains("只读"), "err={err}");

        let l2 = (dummy.id.clone(), dummy.name.clone(), "L2 读写".to_string());
        let err = execute_gis_db_tool("gis_import_database", &args, &session, &[dummy.clone()], Some(&l2)).unwrap_err();
        assert!(err.contains("L3"), "err={err}");
        let missing_table = serde_json::Map::new();
        let err = execute_gis_db_tool("gis_export_database", &missing_table, &session, &[dummy], Some(&l2)).unwrap_err();
        assert!(err.contains("指定要导出"), "err={err}");

        session.register_file("dummy.geojson", "dummy");
        assert!(session.handles.contains_key("L1"));
    }

    #[test]
    fn k18_live_import_export_via_approved_agent_flow() {
        let env = env_map();
        if env.is_empty() {
            eprintln!("skip: docker/.env not found");
            return;
        }
        let input = r"F:\temp\city_0125.shp";
        if !std::path::Path::new(input).exists() {
            eprintln!("skip: missing {input}");
            return;
        }
        let pg = pg_profile(&env);
        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        let table_import = "public.k18_agent_import";
        let table_approval = "public.k18_agent_approval";
        rt.block_on(async {
            for t in [table_import, table_approval] {
                let _ = db_core::execute_query(&pg, &format!("DROP TABLE IF EXISTS {t}"), 1).await;
            }
        });

        let auth = (pg.id.clone(), pg.name.clone(), "L2/L3 读写+DDL".to_string());
        let mut session = AgentSession::new();
        let handle = session.register_file(input, "city_0125.shp");

        let import_args = serde_json::Map::from_iter([
            ("sourceHandle".to_string(), json!(handle.id)),
            ("targetTable".to_string(), json!(table_import)),
            ("importMode".to_string(), json!("overwrite")),
        ]);
        let imported = execute_gis_db_tool(
            "gis_import_database",
            &import_args,
            &session,
            std::slice::from_ref(&pg),
            Some(&auth),
        )
        .expect("K18 import through GDAL");
        assert!(imported.summary.contains("入库"), "summary={}", imported.summary);
        let count = rt.block_on(async {
            let q = db_core::execute_query(&pg, &format!("SELECT COUNT(*) AS n FROM {table_import}"), 1)
                .await
                .expect("verify imported table");
            q.rows[0]
                .get("n")
                .and_then(|v| v.as_i64().or_else(|| v.as_str().and_then(|s| s.parse().ok())))
                .unwrap_or(-1)
        });
        assert_eq!(count, 22, "imported feature count");

        let out_path = std::env::temp_dir().join(format!("k18_agent_export_{}.geojson", uuid::Uuid::new_v4()));
        let _ = std::fs::remove_file(&out_path);
        let export_args = serde_json::Map::from_iter([
            ("table".to_string(), json!(table_import)),
            ("outputPath".to_string(), json!(out_path.display().to_string())),
            ("geometryColumn".to_string(), json!("geom")),
        ]);
        let exported = execute_gis_db_tool(
            "gis_export_database",
            &export_args,
            &session,
            std::slice::from_ref(&pg),
            Some(&auth),
        )
        .expect("K18 export through GDAL");
        assert!(exported.summary.contains("已从"), "summary={}", exported.summary);
        let text = std::fs::read_to_string(&out_path).expect("read exported GeoJSON");
        let parsed: Value = serde_json::from_str(&text).expect("parse exported GeoJSON");
        assert_eq!(parsed["type"], "FeatureCollection");
        assert_eq!(parsed["features"].as_array().map(|a| a.len()), Some(22));
        let _ = std::fs::remove_file(&out_path);

        // End-to-end agent L3 approval gate + injected executor.
        session.begin_run("将当前工作集导入空间数据库").unwrap();
        session
            .apply_model_plan(vec![gis_agent::ModelPlanStep {
                title: "导入到关联 PostGIS".into(),
                tool_name: "gis_import_database".into(),
                risk: None,
                args: serde_json::Map::from_iter([
                    ("sourceHandle".to_string(), json!(handle.id)),
                    ("targetTable".to_string(), json!(table_approval)),
                ]),
                input_handles: vec![handle.id.clone()],
                output_handle: None,
                depends_on: Vec::new(),
            }])
            .unwrap();
        let connections = vec![pg.clone()];
        let auth_for_cb = auth.clone();
        let executor = |tool: &str,
                        args: &serde_json::Map<String, Value>,
                        sess: &AgentSession|
         -> Result<gis_agent::DbToolResult, String> {
            execute_gis_db_tool(tool, args, sess, &connections, Some(&auth_for_cb))
        };
        session.process_plan_step_with_db(false, Some(&executor));
        assert_eq!(session.checkpoints.len(), 1);
        assert_eq!(session.checkpoints[0].risk, gis_agent::RiskLevel::L3);
        assert!(!session.plan[0].summary.as_deref().unwrap_or("").contains("入库到"));
        session.resolve_checkpoint(0, true);
        session.process_plan_step_with_db(false, Some(&executor));
        assert_eq!(session.plan[0].status, gis_agent::PlanStepStatus::Completed, "summary={:?}", session.plan[0].summary);
        assert!(session.plan[0].summary.as_deref().unwrap_or("").contains("入库"));
        let count_approval = rt.block_on(async {
            let q = db_core::execute_query(&pg, &format!("SELECT COUNT(*) AS n FROM {table_approval}"), 1)
                .await
                .expect("verify approval-import table");
            q.rows[0]
                .get("n")
                .and_then(|v| v.as_i64().or_else(|| v.as_str().and_then(|s| s.parse().ok())))
                .unwrap_or(-1)
        });
        assert_eq!(count_approval, 22);

        rt.block_on(async {
            for t in [table_import, table_approval] {
                let _ = db_core::execute_query(&pg, &format!("DROP TABLE IF EXISTS {t}"), 1).await;
            }
        });
    }
}

#[cfg(test)]
mod ai_panel_tests {
    use super::*;

    #[test]
    fn split_ai_sql_reply_extracts_fenced_sql() {
        let text = "说明思路\n```sql\nSELECT 1;\n```\n补充说明";
        let (expl, sql) = split_ai_sql_reply(text);
        assert_eq!(sql, "SELECT 1;");
        assert!(expl.contains("说明思路"));
        assert!(expl.contains("补充说明"));
    }

    #[test]
    fn split_ai_sql_reply_handles_plain_sql_and_chat() {
        let (expl, sql) = split_ai_sql_reply("SELECT city FROM users;");
        assert!(expl.is_empty());
        assert_eq!(sql, "SELECT city FROM users;");
        let (expl2, sql2) = split_ai_sql_reply("这是一个概念解释。");
        assert_eq!(expl2, "这是一个概念解释。");
        assert!(sql2.is_empty());
    }

    #[test]
    fn task_labels_match_desktop_order() {
        let labels: Vec<&str> = [
            "generate", "ask", "repair", "explain", "explain-plan", "optimize", "gis",
        ]
        .into_iter()
        .map(task_label_for_key)
        .collect();
        assert_eq!(
            labels,
            vec!["生成 SQL", "自由问答", "修复失败 SQL", "解释 SQL", "解释执行计划", "优化建议", "空间 SQL"]
        );
    }

    #[test]
    fn tool_btn_hover_shows_tooltip_text() {
        use egui::{pos2, Event, RawInput, Rect, Shape};
        fn collect_text(shape: &Shape, out: &mut Vec<String>) {
            match shape {
                Shape::Text(t) => out.push(t.galley.text().to_string()),
                Shape::Vec(v) => {
                    for s in v {
                        collect_text(s, out);
                    }
                }
                _ => {}
            }
        }
        let ctx = egui::Context::default();
        crate::theme::install_cjk_fonts(&ctx);
        let mut raw = RawInput::default();
        raw.screen_rect = Some(Rect::from_min_size(pos2(0.0, 0.0), egui::vec2(420.0, 160.0)));
        raw.time = Some(0.0);
        let draw = |ui: &mut egui::Ui| {
            crate::icons::tool_btn(ui, Icon::Sliders, Some("模型设置"), Color32::BLACK, false)
                .on_hover_text("TOOLTIP_MARKER_MODEL_SETTINGS");
        };
        let _ = ctx.run(raw.clone(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| draw(ui));
        });
        let mut found = false;
        for step in 1..=8 {
            raw.time = Some(step as f64 * 0.25);
            raw.events = vec![Event::PointerMoved(pos2(40.0, 16.0))];
            let out = ctx.run(raw.clone(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| draw(ui));
            });
            let mut texts = Vec::new();
            for cs in &out.shapes {
                collect_text(&cs.shape, &mut texts);
            }
            if texts.iter().any(|t| t.contains("TOOLTIP_MARKER_MODEL_SETTINGS")) {
                found = true;
                break;
            }
        }
        assert!(found, "hover tooltip should render the configured tooltip text");
    }
}

#[cfg(test)]
mod history_panel_tests {
    use super::*;

    #[test]
    fn default_title_and_command_helpers_match_desktop_rules() {
        assert_eq!(history_default_title("   "), "未命名查询");
        assert_eq!(
            history_default_title("  SELECT   *\nFROM demo;"),
            "SELECT *"
        );
        let long = format!("SELECT {}", "x".repeat(100));
        assert_eq!(history_default_title(&long).chars().count(), 72);
        assert_eq!(
            history_command_from_sql("-- comment\n\n  select 1").as_deref(),
            Some("SELECT")
        );
        assert_eq!(history_command_from_sql("   -- only comment"), None);
    }

    #[test]
    fn search_input_clear_button_keeps_horizontal_layout_width() {
        let ctx = egui::Context::default();
        crate::theme::install_cjk_fonts(&ctx);
        let run_with = |text: &str| -> f32 {
            let mut value = text.to_string();
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::pos2(0.0, 0.0),
                    egui::vec2(800.0, 200.0),
                )),
                ..Default::default()
            };
            let mut advance = 0.0_f32;
            let _ = ctx.run(raw, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        let x0 = ui.cursor().min.x;
                        crate::antd_search_input_sized(
                            ui,
                            &mut value,
                            "搜索",
                            None,
                            320.0,
                            36.0,
                            14.0,
                            true,
                            false,
                        );
                        let x1 = ui.cursor().min.x;
                        advance = x1 - x0;
                    });
                });
            });
            advance
        };
        let empty = run_with("");
        let filled = run_with("roundtrip");
        assert!(empty > 320.0 && empty < 340.0, "empty search advance {empty}");
        assert!(
            (filled - empty).abs() < 0.6,
            "clear icon should shrink only the inner input rect, not the layout width: {filled} vs {empty}"
        );
    }

    fn collect_texts(shapes: &[egui::epaint::ClippedShape], out: &mut Vec<String>) {
        fn walk(shape: &egui::Shape, out: &mut Vec<String>) {
            match shape {
                egui::Shape::Text(t) => out.push(t.galley.text().replace('\n', "")),
                egui::Shape::Vec(v) => {
                    for s in v {
                        walk(s, out);
                    }
                }
                _ => {}
            }
        }
        for cs in shapes {
            walk(&cs.shape, out);
        }
    }

    #[test]
    fn search_clear_button_click_clears_text() {
        use egui::{pos2, vec2, Event, PointerButton, RawInput, Rect};
        let ctx = egui::Context::default();
        crate::theme::install_cjk_fonts(&ctx);
        let mut value = "roundtrip".to_string();
        let mut raw = RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 200.0))),
            time: Some(0.0),
            ..Default::default()
        };
        let mut center = None;
        let draw = |ui: &mut egui::Ui, value: &mut String, center: &mut Option<egui::Pos2>| {
            ui.horizontal(|ui| {
                let origin = ui.cursor().min;
                crate::antd_search_input_sized(
                    ui, value, "搜索", None, 320.0, 36.0, 14.0, true, false,
                );
                *center = Some(pos2(origin.x + 320.0 - 17.0, origin.y + 18.0));
            });
        };
        let _ = ctx.run(raw.clone(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| draw(ui, &mut value, &mut center));
        });
        let c = center.expect("search clear button center");
        let events = vec![
            (
                0.1,
                vec![
                    Event::PointerMoved(c),
                    Event::PointerButton {
                        pos: c,
                        button: PointerButton::Primary,
                        pressed: true,
                        modifiers: egui::Modifiers::default(),
                    },
                ],
            ),
            (
                0.2,
                vec![Event::PointerButton {
                    pos: c,
                    button: PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::default(),
                }],
            ),
            (0.3, vec![Event::PointerMoved(c)]),
        ];
        for (t, evs) in events {
            raw.time = Some(t);
            raw.events = evs;
            let _ = ctx.run(raw.clone(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| draw(ui, &mut value, &mut center));
            });
        }
        assert!(value.is_empty(), "clear icon click should clear search text, got {value:?}");
    }

    #[test]
    fn popconfirm_and_favorite_modal_render_desktop_copy() {
        let ctx = egui::Context::default();
        crate::theme::install_cjk_fonts(&ctx);
        let mut raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::pos2(0.0, 0.0),
                egui::vec2(900.0, 700.0),
            )),
            ..Default::default()
        };
        let anchor = egui::Rect::from_min_size(egui::pos2(760.0, 120.0), egui::vec2(70.0, 26.0));
        let mut pop_click = None;
        let mut pop_texts = Vec::new();
        raw.time = Some(0.0);
        let _ = ctx.run(raw.clone(), |ctx| {
            pop_click = history_popconfirm(
                ctx,
                "history_test_confirm",
                Some(anchor),
                200.0,
                "清空全部查询历史？",
                Some("收藏的查询不会受影响。"),
                "清空",
                false,
            );
        });
        raw.time = Some(0.1);
        let out = ctx.run(raw.clone(), |ctx| {
            pop_click = history_popconfirm(
                ctx,
                "history_test_confirm",
                Some(anchor),
                200.0,
                "清空全部查询历史？",
                Some("收藏的查询不会受影响。"),
                "清空",
                false,
            );
        });
        collect_texts(&out.shapes, &mut pop_texts);
        assert!(pop_click.is_none());
        for expect in [
            "清空全部查询历史？",
            "收藏的查询不会受影响。",
            "取消",
            "清空",
        ] {
            assert!(
                pop_texts.iter().any(|t| t == expect),
                "missing popconfirm text: {expect}; got {pop_texts:?}"
            );
        }

        let mut title = "SELECT * FROM demo".to_string();
        let mut modal_result = (false, false);
        let mut modal_texts = Vec::new();
        raw.time = Some(0.2);
        let _ = ctx.run(raw.clone(), |ctx| {
            modal_result = history_favorite_modal(ctx, false, &mut title);
        });
        raw.time = Some(0.3);
        let out2 = ctx.run(raw, |ctx| {
            modal_result = history_favorite_modal(ctx, false, &mut title);
        });
        collect_texts(&out2.shapes, &mut modal_texts);
        assert_eq!(modal_result, (false, false));
        assert_eq!(title, "SELECT * FROM demo");
        for expect in [
            "收藏查询",
            "SQL 将由系统安全存储加密后保存在本机。",
            "取消",
            "保存收藏",
        ] {
            assert!(
                modal_texts.iter().any(|t| t == expect),
                "missing favorite modal text: {expect}; got {modal_texts:?}"
            );
        }
    }
}
