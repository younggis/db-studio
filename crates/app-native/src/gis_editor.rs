//! Full egui GIS Exchange Layer Editor workspace (`[rust-only]`):
//! - Toolbar (New Layer schema builder, Open Vector, Load DB Table/SQL, Tools, Undo/Redo, Diff, Export, Save New, Write Back)
//! - Snapping bar (Endpoint / Vertex / Edge + tolerance)
//! - Interactive Map Canvas (basemap + georeferenced reference image + editable vector layer + snap indicator)
//! - Reference Image & GCP Georeferencing side panel (zoom/pan pixel picking, Affine/Poly2, RMS & residuals)
//! - Attribute Table & Selected Feature Inspector + Geometry Validity / Repair.

use std::collections::BTreeMap;

use db_core::spatial_edit::{
    DeleteFeatureKey, LoadedSpatialLayer, SaveSpatialTableRequest, SpatialEditFeature,
    SpatialEditFieldDef, SpatialFieldType, WriteBackLayerDiffRequest, WriteBackLayerDiffResult,
};
use eframe::egui;
use egui::{pos2, vec2, Color32, CornerRadius, FontId, Margin, Pos2, Rect, RichText, ScrollArea, Sense, Stroke, Vec2};
use gis_core::gdal_ffi::{gdal_inspect, gdal_preview_attributes, GdalInspectRequest, GdalPreviewRequest};
use gis_core::georef::GeorefTransformMode;
use gis_core::layer_edit::{
    coerce_value_for_field, validate_field_schema, EditFeature, EditFieldDef, EditGeometryType,
    EditLayerSession, EditSourceKind, FeatureSyncState, FieldDataType,
};
use serde_json::{Map, Value};
use storage_core::{ConnectionProfile, DatabaseEngine};

use crate::antd_ui::{
    antd_alert, antd_button, antd_checkbox, antd_field_label, antd_input, antd_select,
    antd_select_sized, AlertKind, BtnKind,
};
use crate::icons::Icon;
use crate::map_editor::{
    basemap_crs_warning, EditorToolMode, GisEditorState,
};
use crate::map_view::{
    detect_basemap_crs, render_map_canvas_editor, BasemapSpec, EditorCanvasOverlay, MapCanvasState,
    MapLayer, ReferenceOverlay, TileCache,
};
use crate::theme::{BRAND_DANGER, BRAND_EMERALD, BRAND_SKY, BRAND_SKY_DARK, BRAND_WARN};

pub const RUST_EDIT_ROW_CAP: usize = 100_000;

#[derive(Debug, Clone)]
pub struct NewFieldDraft {
    pub name: String,
    pub data_type: FieldDataType,
    pub nullable: bool,
    pub default_value: String,
    pub width: String,
}

impl Default for NewFieldDraft {
    fn default() -> Self {
        Self {
            name: String::new(),
            data_type: FieldDataType::String,
            nullable: true,
            default_value: String::new(),
            width: String::new(),
        }
    }
}

#[derive(Debug)]
pub struct LoadedEditorData {
    pub session: EditLayerSession,
    pub srid: Option<i32>,
    pub spatial_type: Option<String>,
    pub source_database: Option<String>,
    pub truncated: bool,
    pub omitted_rows: usize,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct VectorLayerChoice {
    pub name: String,
    pub geometry_type: Option<String>,
    pub feature_count: Option<i64>,
}

#[derive(Debug, Clone, Default)]
pub struct LayerPickModalState {
    pub open: bool,
    pub path: String,
    pub layers: Vec<VectorLayerChoice>,
    pub selected_layer: String,
    pub source_encoding: String,
}

#[derive(Debug, Clone, Default)]
pub struct EncodingRecoveryModalState {
    pub open: bool,
    pub path: String,
    pub layer_name: Option<String>,
    pub source_encoding: String,
    pub attempted_encoding: String,
    pub accept_garbled_text: bool,
    pub issue: Option<gis_core::encoding::EncodingIssue>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InspectorBottomTab {
    #[default]
    Attributes,
    Schema,
}

#[derive(Debug, Clone)]
pub enum GisEditorAction {
    None,
    OpenVectorFile {
        source_encoding: Option<String>,
    },
    OpenVectorFolder {
        source_encoding: Option<String>,
    },
    LoadVectorFile {
        path: String,
        layer_name: Option<String>,
        source_encoding: Option<String>,
        accept_garbled_text: bool,
    },
    LoadDbTable {
        schema: String,
        table: String,
        geometry_column: Option<String>,
    },
    LoadDbQuery {
        sql: String,
        geometry_column: Option<String>,
    },
    ExportVectorFile {
        output_path: String,
        target_layer_name: Option<String>,
        target_crs: Option<String>,
        target_encoding: Option<String>,
    },
    SaveAsNewDbTable {
        connection_id: Option<String>,
        database: Option<String>,
        schema: String,
        table: String,
        geometry_column: String,
        srid: i32,
        create_spatial_index: bool,
        overwrite: bool,
    },
    WriteBackDb,
    OpenReferenceImage,
    Toast(bool, String),
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct EditDraftSnapshot {
    pub layer_name: String,
    pub geometry_type: EditGeometryType,
    pub crs: String,
    pub fields: Vec<EditFieldDef>,
    pub features: Vec<EditFeature>,
    pub deleted_features: Vec<EditFeature>,
}

fn edit_draft_path() -> std::path::PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("DBStudio").join("gis-edit-draft.json")
}

fn load_edit_draft_from_disk() -> Option<EditDraftSnapshot> {
    let path = edit_draft_path();
    let raw = std::fs::read_to_string(path).ok()?;
    serde_json::from_str::<EditDraftSnapshot>(&raw).ok()
}

fn save_edit_draft_to_disk(session: &EditLayerSession) -> bool {
    if session.features.len() > 50_000 {
        return false;
    }
    let snap = EditDraftSnapshot {
        layer_name: session.layer_name.clone(),
        geometry_type: session.geometry_type,
        crs: session.crs.clone(),
        fields: session.fields.clone(),
        features: session.features.clone(),
        deleted_features: session.deleted_features.clone(),
    };
    let path = edit_draft_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    match serde_json::to_string(&snap) {
        Ok(json) => std::fs::write(path, json).is_ok(),
        Err(_) => false,
    }
}

pub fn clear_edit_draft_from_disk() {
    let _ = std::fs::remove_file(edit_draft_path());
}

pub struct GisEditorPanelState {
    pub editor: GisEditorState,
    pub map_state: MapCanvasState,
    pub basemap_name: String,
    pub has_active_layer: bool,
    pub busy: bool,
    pub busy_label: String,
    pub show_georef_panel: bool,
    pub show_attr_table: bool,
    pub open_source_encoding: String,

    // Auto-save draft recovery
    pub pending_draft: Option<EditDraftSnapshot>,
    pub last_saved_draft_rev: u64,
    pub draft_saved: bool,

    // Georef micro-nudge step (in map CRS units)
    pub gcp_nudge_step: f64,

    // New Layer dialog
    pub new_layer_modal_open: bool,
    pub new_layer_name: String,
    pub new_layer_geom_type: EditGeometryType,
    pub new_layer_crs: String,
    pub new_layer_fields: Vec<NewFieldDraft>,
    pub new_layer_error: Option<String>,

    // Multi-layer vector picker & encoding recovery dialogs
    pub layer_pick_modal: LayerPickModalState,
    pub encoding_recovery_modal: EncodingRecoveryModalState,

    // Load DB Table / SQL dialog
    pub db_load_modal_open: bool,
    pub db_load_mode_sql: bool,
    pub db_load_table: String,
    pub db_load_geom_col: String,
    pub db_load_sql: String,

    // Export Vector dialog
    pub export_modal_open: bool,
    pub export_format: String,
    pub export_output_path: String,
    pub export_layer_name: String,
    pub export_target_crs: String,
    pub export_encoding: String,

    // Save as New DB Table dialog
    pub save_new_modal_open: bool,
    pub save_new_conn_id: Option<String>,
    pub save_new_database: String,
    pub save_new_schema: String,
    pub save_new_table: String,
    pub save_new_geom_col: String,
    pub save_new_srid: String,
    pub save_new_create_index: bool,
    pub save_new_overwrite: bool,
    pub save_new_db_options: Vec<String>,
    pub save_new_db_loading: bool,
    pub save_new_db_loaded_for: Option<String>,
    pub save_new_db_rx: Option<std::sync::mpsc::Receiver<(String, Result<Vec<String>, String>)>>,
    pub save_new_schema_options: Vec<String>,
    pub save_new_schema_loading: bool,
    pub save_new_schema_loaded_for: Option<(String, String)>,
    pub save_new_schema_rx: Option<std::sync::mpsc::Receiver<((String, String), Result<Vec<String>, String>)>>,

    // Attribute Inspector & Schema Editor draft
    pub inspector_bottom_tab: InspectorBottomTab,
    pub attr_draft: BTreeMap<String, String>,
    pub attr_draft_client_id: Option<String>,
    pub attr_table_page: usize,
    pub schema_draft_fields: Vec<NewFieldDraft>,
    pub schema_draft_revision: u64,
    pub schema_draft_error: Option<String>,
}

impl Default for GisEditorPanelState {
    fn default() -> Self {
        let mut editor = GisEditorState::new_default();
        editor.tool_mode = EditorToolMode::Pan;
        let pending_draft = if cfg!(test) {
            None
        } else {
            load_edit_draft_from_disk()
        };
        Self {
            editor,
            map_state: MapCanvasState::default(),
            basemap_name: "CartoDB 浅色".into(),
            has_active_layer: false,
            busy: false,
            busy_label: String::new(),
            show_georef_panel: false,
            show_attr_table: false,
            open_source_encoding: String::new(),

            pending_draft,
            last_saved_draft_rev: 0,
            draft_saved: false,

            gcp_nudge_step: 0.0005,

            new_layer_modal_open: false,
            new_layer_name: "new_layer".into(),
            new_layer_geom_type: EditGeometryType::Polygon,
            new_layer_crs: "EPSG:4326".into(),
            new_layer_fields: vec![NewFieldDraft {
                name: "name".into(),
                data_type: FieldDataType::String,
                nullable: true,
                default_value: String::new(),
                width: "120".into(),
            }],
            new_layer_error: None,

            layer_pick_modal: LayerPickModalState::default(),
            encoding_recovery_modal: EncodingRecoveryModalState::default(),

            db_load_modal_open: false,
            db_load_mode_sql: false,
            db_load_table: String::new(),
            db_load_geom_col: String::new(),
            db_load_sql: "SELECT * FROM ".into(),

            export_modal_open: false,
            export_format: ".gpkg".into(),
            export_output_path: String::new(),
            export_layer_name: String::new(),
            export_target_crs: String::new(),
            export_encoding: String::new(),

            save_new_modal_open: false,
            save_new_conn_id: None,
            save_new_database: String::new(),
            save_new_schema: String::new(),
            save_new_table: "edited_layer".into(),
            save_new_geom_col: "geom".into(),
            save_new_srid: "4326".into(),
            save_new_create_index: true,
            save_new_overwrite: false,
            save_new_db_options: Vec::new(),
            save_new_db_loading: false,
            save_new_db_loaded_for: None,
            save_new_db_rx: None,
            save_new_schema_options: Vec::new(),
            save_new_schema_loading: false,
            save_new_schema_loaded_for: None,
            save_new_schema_rx: None,

            inspector_bottom_tab: InspectorBottomTab::Attributes,
            attr_draft: BTreeMap::new(),
            attr_draft_client_id: None,
            attr_table_page: 0,
            schema_draft_fields: Vec::new(),
            schema_draft_revision: 0,
            schema_draft_error: None,
        }
    }
}

impl GisEditorPanelState {
    pub fn apply_loaded_data(&mut self, data: LoadedEditorData) {
        let mut next = GisEditorState::from_loaded_session(
            data.session,
            data.srid,
            data.spatial_type,
            data.truncated,
            data.omitted_rows,
            data.warnings,
        );
        next.source_database = data.source_database;
        self.editor.replace_session_keeping_reference(next);
        self.has_active_layer = true;
        self.show_attr_table = true;
        self.inspector_bottom_tab = InspectorBottomTab::Attributes;
        self.attr_draft.clear();
        self.attr_draft_client_id = None;
        self.attr_table_page = 0;
        self.schema_draft_revision = 0;
        self.schema_draft_error = None;
        self.sync_schema_draft_from_session(true);
        self.map_state.invalidate_layer_cache();
        self.busy = false;
        self.busy_label.clear();
    }

    pub fn apply_new_layer_state(&mut self, next: GisEditorState) {
        self.editor.replace_session_keeping_reference(next);
        self.has_active_layer = true;
        self.editor.tool_mode = EditorToolMode::Draw;
        self.attr_draft.clear();
        self.attr_draft_client_id = None;
        self.attr_table_page = 0;
        self.schema_draft_revision = 0;
        self.schema_draft_error = None;
        self.sync_schema_draft_from_session(true);
        self.map_state.invalidate_layer_cache();
        self.new_layer_modal_open = false;
        self.new_layer_error = None;
    }

    pub fn sync_schema_draft_from_session(&mut self, force: bool) {
        if !force && self.schema_draft_revision == self.editor.revision {
            return;
        }
        self.schema_draft_fields = self
            .editor
            .session
            .fields
            .iter()
            .map(|f| NewFieldDraft {
                name: f.name.clone(),
                data_type: f.data_type,
                nullable: f.nullable,
                default_value: format_prop_text(f.default_value.as_ref()),
                width: f.width.map(|w| w.to_string()).unwrap_or_default(),
            })
            .collect();
        self.schema_draft_revision = self.editor.revision;
        self.schema_draft_error = None;
    }

    pub fn apply_field_schema_draft(&mut self) -> Result<(), String> {
        let built_fields: Vec<EditFieldDef> = self
            .schema_draft_fields
            .iter()
            .map(|d| {
                let name = d.name.trim().to_string();
                let existing = self
                    .editor
                    .session
                    .fields
                    .iter()
                    .find(|f| f.name == name);
                let def_val = if d.default_value.trim().is_empty() {
                    None
                } else {
                    Some(Value::String(d.default_value.trim().to_string()))
                };
                EditFieldDef {
                    name,
                    data_type: d.data_type,
                    nullable: d.nullable,
                    default_value: def_val,
                    width: d.width.trim().parse::<u32>().ok(),
                    primary_key: existing.is_some_and(|f| f.primary_key),
                    auto_generated: existing.is_some_and(|f| f.auto_generated),
                }
            })
            .collect();
        match self.editor.update_field_schema(built_fields) {
            Ok(()) => {
                self.schema_draft_revision = 0;
                self.sync_schema_draft_from_session(true);
                self.attr_draft_client_id = None;
                self.map_state.invalidate_layer_cache();
                Ok(())
            }
            Err(e) => {
                self.schema_draft_error = Some(e.clone());
                Err(e)
            }
        }
    }

    pub fn apply_write_back_result(&mut self, res: &WriteBackLayerDiffResult) {
        for rpk in &res.refreshed_primary_keys {
            if let Some(feat) = self
                .editor
                .session
                .features
                .iter_mut()
                .find(|f| f.client_id == rpk.client_id)
            {
                feat.primary_key_values = Some(rpk.primary_key_values.clone());
                for (k, v) in &rpk.primary_key_values {
                    feat.properties.insert(k.clone(), v.clone());
                }
            }
        }
        for feat in &mut self.editor.session.features {
            if feat.state != FeatureSyncState::Deleted {
                feat.state = FeatureSyncState::Unchanged;
            }
        }
        self.editor.session.deleted_features.clear();
        self.editor.session.clear_history();
        self.editor.revision += 1;
        self.last_saved_draft_rev = self.editor.revision;
        self.draft_saved = false;
        self.pending_draft = None;
        if !cfg!(test) {
            clear_edit_draft_from_disk();
        }
        self.attr_draft_client_id = None;
        self.map_state.invalidate_layer_cache();
        self.busy = false;
        self.busy_label.clear();
    }

    pub fn build_save_new_request(
        &self,
        schema: String,
        table: String,
        geometry_column: String,
        srid: i32,
        create_spatial_index: bool,
        overwrite: bool,
    ) -> SaveSpatialTableRequest {
        let fields = self
            .editor
            .session
            .fields
            .iter()
            .map(to_spatial_field_def)
            .collect();
        let features = self
            .editor
            .session
            .features
            .iter()
            .filter(|f| f.state != FeatureSyncState::Deleted)
            .map(to_spatial_feature)
            .collect();
        SaveSpatialTableRequest {
            schema,
            table,
            geometry_column,
            geometry_type: self.editor.session.geometry_type.as_ogr_nlt().to_string(),
            srid,
            spatial_type: Some(self.editor.spatial_type.clone()),
            create_spatial_index,
            overwrite,
            fields,
            features,
        }
    }

    pub fn build_write_back_request(&self) -> Result<WriteBackLayerDiffRequest, String> {
        let (ok, reason) = self.editor.session.can_write_back();
        if !ok {
            return Err(reason.unwrap_or_else(|| "当前图层不支持写回原表".into()));
        }
        let EditSourceKind::DatabaseTable {
            schema,
            table,
            geometry_column,
            primary_keys,
            srid,
            ..
        } = &self.editor.session.source
        else {
            return Err("当前图层并非数据库表来源".into());
        };
        let fields = self
            .editor
            .session
            .fields
            .iter()
            .map(to_spatial_field_def)
            .collect();
        let mut inserts = Vec::new();
        let mut updates = Vec::new();
        for f in &self.editor.session.features {
            match f.state {
                FeatureSyncState::Inserted => inserts.push(to_spatial_feature(f)),
                FeatureSyncState::Updated => updates.push(to_spatial_feature(f)),
                FeatureSyncState::Unchanged | FeatureSyncState::Deleted => {}
            }
        }
        let deletes = self
            .editor
            .session
            .deleted_features
            .iter()
            .filter_map(|f| {
                f.primary_key_values.clone().map(|pk| DeleteFeatureKey {
                    primary_key_values: pk,
                })
            })
            .collect();

        Ok(WriteBackLayerDiffRequest {
            schema: schema.clone(),
            table: table.clone(),
            geometry_column: geometry_column.clone(),
            srid: srid.unwrap_or(self.editor.srid),
            spatial_type: Some(self.editor.spatial_type.clone()),
            primary_keys: primary_keys.clone(),
            fields,
            inserts,
            updates,
            deletes,
        })
    }
}

fn to_spatial_field_type(dt: FieldDataType) -> SpatialFieldType {
    match dt {
        FieldDataType::String => SpatialFieldType::String,
        FieldDataType::Integer => SpatialFieldType::Integer,
        FieldDataType::Integer64 => SpatialFieldType::Integer64,
        FieldDataType::Real => SpatialFieldType::Real,
        FieldDataType::Boolean => SpatialFieldType::Boolean,
        FieldDataType::Date => SpatialFieldType::Date,
        FieldDataType::DateTime => SpatialFieldType::DateTime,
    }
}

fn from_spatial_field_type(dt: SpatialFieldType) -> FieldDataType {
    match dt {
        SpatialFieldType::String => FieldDataType::String,
        SpatialFieldType::Integer => FieldDataType::Integer,
        SpatialFieldType::Integer64 => FieldDataType::Integer64,
        SpatialFieldType::Real => FieldDataType::Real,
        SpatialFieldType::Boolean => FieldDataType::Boolean,
        SpatialFieldType::Date => FieldDataType::Date,
        SpatialFieldType::DateTime => FieldDataType::DateTime,
    }
}

fn to_spatial_field_def(f: &EditFieldDef) -> SpatialEditFieldDef {
    SpatialEditFieldDef {
        name: f.name.clone(),
        data_type: to_spatial_field_type(f.data_type),
        nullable: f.nullable,
        default_value: f.default_value.clone(),
        width: f.width,
        primary_key: f.primary_key,
        auto_generated: f.auto_generated,
    }
}

fn from_spatial_field_def(f: &SpatialEditFieldDef) -> EditFieldDef {
    EditFieldDef {
        name: f.name.clone(),
        data_type: from_spatial_field_type(f.data_type),
        nullable: f.nullable,
        default_value: f.default_value.clone(),
        width: f.width,
        primary_key: f.primary_key,
        auto_generated: f.auto_generated,
    }
}

fn to_spatial_feature(f: &EditFeature) -> SpatialEditFeature {
    SpatialEditFeature {
        client_id: f.client_id.clone(),
        primary_key_values: f.primary_key_values.clone(),
        geometry: f.geometry.clone(),
        properties: f.properties.clone(),
    }
}

fn map_geom_type_name(raw: &str) -> Option<EditGeometryType> {
    let norm = raw
        .trim()
        .to_ascii_lowercase()
        .replace([' ', '_', '-'], "");
    if norm.contains("multipolygon") {
        Some(EditGeometryType::MultiPolygon)
    } else if norm.contains("polygon") {
        Some(EditGeometryType::Polygon)
    } else if norm.contains("multilinestring") || norm.contains("multiline") {
        Some(EditGeometryType::MultiLineString)
    } else if norm.contains("linestring") || norm == "line" {
        Some(EditGeometryType::LineString)
    } else if norm.contains("multipoint") {
        Some(EditGeometryType::MultiPoint)
    } else if norm.contains("point") {
        Some(EditGeometryType::Point)
    } else {
        None
    }
}

fn infer_geom_type_from_features(features: &[EditFeature]) -> EditGeometryType {
    for f in features {
        if let Some(gt) = f
            .geometry
            .as_ref()
            .and_then(|g| g.get("type"))
            .and_then(|v| v.as_str())
        {
            if let Some(parsed) = map_geom_type_name(gt) {
                return parsed;
            }
        }
    }
    EditGeometryType::Point
}

fn map_ogr_field_type(field_type: &str, sub_type: Option<&str>) -> FieldDataType {
    if sub_type.is_some_and(|s| s.eq_ignore_ascii_case("Boolean")) {
        return FieldDataType::Boolean;
    }
    match field_type.to_ascii_lowercase().as_str() {
        "integer" => FieldDataType::Integer,
        "integer64" => FieldDataType::Integer64,
        "real" => FieldDataType::Real,
        "date" => FieldDataType::Date,
        "datetime" | "timestamp" => FieldDataType::DateTime,
        _ => FieldDataType::String,
    }
}

pub fn load_vector_file_for_editor(
    orig_path: &str,
    gdal_path: &str,
    open_options: Vec<String>,
    env: BTreeMap<String, String>,
    driver_override: Option<String>,
    encoding_override: Option<String>,
    selected_layer: Option<&str>,
    warnings: Vec<String>,
) -> Result<LoadedEditorData, String> {
    let inspect = gdal_inspect(&GdalInspectRequest {
        path: gdal_path.to_string(),
        open_options: open_options.clone(),
        gdal_bin: None,
        env: env.clone(),
    })
    .map_err(|e| format!("读取矢量文件失败: {e}"))?;

    let layer = if let Some(target_name) = selected_layer.map(str::trim).filter(|s| !s.is_empty()) {
        inspect
            .layers
            .iter()
            .find(|l| l.name == target_name)
            .cloned()
            .ok_or_else(|| format!("矢量文件中未找到图层「{target_name}」"))?
    } else {
        inspect
            .layers
            .iter()
            .find(|l| l.geometry_type.is_some())
            .or_else(|| inspect.layers.first())
            .cloned()
            .ok_or_else(|| "矢量文件中未包含任何图层".to_string())?
    };

    let preview = gdal_preview_attributes(&GdalPreviewRequest {
        path: gdal_path.to_string(),
        layer_name: layer.name.clone(),
        limit: RUST_EDIT_ROW_CAP,
        max_bytes: Some(512 * 1024 * 1024),
        open_options,
        gdal_bin: None,
        env,
    })
    .map_err(|e| format!("读取矢量要素失败: {e}"))?;

    let mut fields: Vec<EditFieldDef> = layer
        .fields
        .iter()
        .map(|f| EditFieldDef {
            name: f.name.clone(),
            data_type: map_ogr_field_type(&f.field_type, f.sub_type.as_deref()),
            nullable: f.nullable,
            default_value: None,
            width: f.width.and_then(|w| u32::try_from(w).ok()),
            primary_key: false,
            auto_generated: false,
        })
        .collect();
    // Filter out reserved "geom"/"geometry" collisions if an OGR driver surfaced one
    fields.retain(|f| {
        let low = f.name.trim().to_ascii_lowercase();
        low != "geom" && low != "geometry"
    });

    let mut features = Vec::with_capacity(preview.rows.len());
    for (idx, (props, geom)) in preview
        .rows
        .into_iter()
        .zip(preview.geometries.into_iter())
        .enumerate()
    {
        let mut clean_props = Map::new();
        for f in &fields {
            let val = props.get(&f.name).cloned().unwrap_or(Value::Null);
            clean_props.insert(f.name.clone(), coerce_value_for_field(&val, f));
        }
        features.push(EditFeature {
            client_id: format!("vec_{}", idx + 1),
            fid: Some(idx as i64),
            primary_key_values: None,
            geometry: if geom.is_null() { None } else { Some(geom) },
            properties: clean_props,
            state: FeatureSyncState::Unchanged,
        });
    }

    let geom_type = layer
        .base_geometry_type
        .as_deref()
        .or(layer.geometry_type.as_deref())
        .and_then(map_geom_type_name)
        .unwrap_or_else(|| infer_geom_type_from_features(&features));

    let crs = layer.crs.unwrap_or_else(|| "EPSG:4326".to_string());
    let total_reported = layer.feature_count.and_then(|c| usize::try_from(c).ok());
    let truncated = preview.truncated_by_bytes
        || total_reported.is_some_and(|tot| tot > features.len())
        || features.len() >= RUST_EDIT_ROW_CAP;
    let omitted_rows = total_reported
        .map(|tot| tot.saturating_sub(features.len()))
        .unwrap_or(0);

    let mut all_warnings = warnings;
    if truncated {
        all_warnings.push(format!(
            "矢量文件已按桌面版上限加载 {} 个要素（省略 {} 个）",
            features.len(),
            omitted_rows
        ));
    }

    let session = EditLayerSession::from_loaded(
        layer.name.clone(),
        geom_type,
        crs,
        fields,
        EditSourceKind::VectorFile {
            path: orig_path.to_string(),
            layer_name: layer.name,
            driver: driver_override.unwrap_or(inspect.driver_short_name),
            encoding: encoding_override,
        },
        features,
    )
    .map_err(|e| e.to_string())?;

    let srid = crate::map_editor::parse_epsg_code(&session.crs);
    Ok(LoadedEditorData {
        session,
        srid,
        spatial_type: None,
        source_database: None,
        truncated,
        omitted_rows,
        warnings: all_warnings,
    })
}

pub fn resolve_write_back_profile(
    connections: &[ConnectionProfile],
    session: &EditLayerSession,
    source_database: Option<&str>,
) -> Result<ConnectionProfile, String> {
    let EditSourceKind::DatabaseTable { connection_id, .. } = &session.source else {
        return Err("当前图层并非数据库表来源，无法写回原表".into());
    };
    let mut profile = connections
        .iter()
        .find(|c| c.id == *connection_id)
        .cloned()
        .ok_or_else(|| {
            format!("源数据库连接 ({connection_id}) 已不存在或已被移除，无法写回原表")
        })?;
    if let Some(db) = source_database.map(str::trim).filter(|s| !s.is_empty()) {
        profile.database = Some(db.to_string());
    }
    Ok(profile)
}

pub fn normalize_export_output_path(raw: &str, format_ext: &str, layer_name: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let p = std::path::Path::new(trimmed);
    if format_ext.eq_ignore_ascii_case(".gdb") {
        if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("gdb")) {
            trimmed.to_string()
        } else {
            let safe_name = if layer_name.trim().is_empty() {
                "edited_layer"
            } else {
                layer_name.trim()
            };
            p.join(format!("{safe_name}.gdb")).display().to_string()
        }
    } else if p.extension().is_some() {
        p.with_extension(format_ext.trim_start_matches('.'))
            .display()
            .to_string()
    } else {
        format!("{trimmed}{format_ext}")
    }
}

pub fn load_db_layer_into_editor_data(
    connection_id: &str,
    loaded: LoadedSpatialLayer,
) -> Result<LoadedEditorData, String> {
    let fields: Vec<EditFieldDef> = loaded.fields.iter().map(from_spatial_field_def).collect();
    let features: Vec<EditFeature> = loaded
        .features
        .into_iter()
        .map(|f| EditFeature {
            client_id: f.client_id,
            fid: None,
            primary_key_values: f.primary_key_values,
            geometry: f.geometry,
            properties: f.properties,
            state: FeatureSyncState::Unchanged,
        })
        .collect();

    let geom_type = map_geom_type_name(&loaded.geometry_type)
        .unwrap_or_else(|| infer_geom_type_from_features(&features));
    let crs = if loaded.srid > 0 {
        format!("EPSG:{}", loaded.srid)
    } else {
        "EPSG:4326".to_string()
    };

    let (layer_name, source) = if loaded.source_kind == "database_query" {
        (
            "sql_query_layer".to_string(),
            EditSourceKind::DatabaseQuery {
                connection_id: connection_id.to_string(),
                sql: loaded.sql.unwrap_or_default(),
                geometry_column: loaded.geometry_column,
                srid: (loaded.srid > 0).then_some(loaded.srid),
            },
        )
    } else {
        let tbl = loaded.table.unwrap_or_else(|| "spatial_table".into());
        (
            tbl.clone(),
            EditSourceKind::DatabaseTable {
                connection_id: connection_id.to_string(),
                schema: loaded.schema,
                table: tbl,
                geometry_column: loaded.geometry_column,
                primary_keys: loaded.primary_keys,
                srid: (loaded.srid > 0).then_some(loaded.srid),
            },
        )
    };

    let session =
        EditLayerSession::from_loaded(layer_name, geom_type, crs, fields, source, features)
            .map_err(|e| e.to_string())?;

    Ok(LoadedEditorData {
        session,
        srid: (loaded.srid > 0).then_some(loaded.srid),
        spatial_type: Some(loaded.spatial_type),
        source_database: None,
        truncated: loaded.truncated,
        omitted_rows: loaded.omitted_rows,
        warnings: loaded.warnings,
    })
}

fn field_type_label(dt: FieldDataType) -> &'static str {
    match dt {
        FieldDataType::String => "String",
        FieldDataType::Integer => "Integer",
        FieldDataType::Integer64 => "Integer64",
        FieldDataType::Real => "Real",
        FieldDataType::Boolean => "Boolean",
        FieldDataType::Date => "Date",
        FieldDataType::DateTime => "DateTime",
    }
}

fn geom_type_label(gt: EditGeometryType) -> &'static str {
    match gt {
        EditGeometryType::Point => "Point (点)",
        EditGeometryType::LineString => "LineString (线)",
        EditGeometryType::Polygon => "Polygon (面)",
        EditGeometryType::MultiPoint => "MultiPoint (多点)",
        EditGeometryType::MultiLineString => "MultiLineString (多线)",
        EditGeometryType::MultiPolygon => "MultiPolygon (多面)",
    }
}

fn format_prop_text(val: Option<&Value>) -> String {
    match val {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Bool(b)) => if *b { "true" } else { "false" }.into(),
        Some(Value::Number(n)) => n.to_string(),
        Some(other) => other.to_string(),
    }
}

pub fn render_gis_editor_workspace(
    ui: &mut egui::Ui,
    ctx: &egui::Context,
    state: &mut GisEditorPanelState,
    connections: &[ConnectionProfile],
    active_profile: Option<&ConnectionProfile>,
    active_schema: &str,
    table_names: &[String],
    basemap_options: &[(String, String, u8)],
    basemap_resolver: impl Fn(&str) -> Option<(String, String, u8, u8, f32)>,
    tile_cache: &mut TileCache,
    rt: &tokio::runtime::Runtime,
    dark: bool,
) -> GisEditorAction {
    let mut action = GisEditorAction::None;
    let accent = if dark { BRAND_SKY_DARK } else { BRAND_SKY };
    let fg = if dark {
        Color32::from_rgb(0xEE, 0xF3, 0xF8)
    } else {
        Color32::from_rgb(0x23, 0x29, 0x25)
    };
    let muted = if dark {
        Color32::from_rgb(0x9A, 0xAA, 0xBC)
    } else {
        Color32::from_rgb(0x66, 0x73, 0x6A)
    };
    let border_col = if dark {
        Color32::from_rgb(0x35, 0x3D, 0x39)
    } else {
        Color32::from_rgb(0xE2, 0xE7, 0xE1)
    };
    let card_bg = if dark {
        Color32::from_rgb(0x22, 0x28, 0x26)
    } else {
        Color32::WHITE
    };
    let subtle_bg = if dark {
        Color32::from_rgb(0x26, 0x2D, 0x2A)
    } else {
        Color32::from_rgb(0xFA, 0xFB, 0xF9)
    };

    let total_w = (ui.available_width() - 4.0).max(560.0);
    let has_layer = state.has_active_layer;
    let db_enabled = active_profile.is_some();

    // Ensure tool mode stays safe when no layer is active
    if !has_layer && !matches!(state.editor.tool_mode, EditorToolMode::Pan | EditorToolMode::PickGcp) {
        state.editor.tool_mode = EditorToolMode::Pan;
    }

    // Helper styling for centered inline separator inside horizontal bars
    let bar_sep = |ui: &mut egui::Ui| {
        let (r, _) = ui.allocate_exact_size(vec2(9.0, 18.0), Sense::hover());
        ui.painter().line_segment(
            [pos2(r.center().x, r.top() + 1.0), pos2(r.center().x, r.bottom() - 1.0)],
            Stroke::new(1.0_f32, border_col),
        );
    };

    // -------------------------------------------------------------------------
    // 1. Slim Single-Row Workspace Action Bar (Sources | Layer Badge | Output & Panels)
    // -------------------------------------------------------------------------
    egui::Frame::new()
        .fill(card_bg)
        .stroke(Stroke::new(1.0_f32, border_col))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(12, 8))
        .show(ui, |ui| {
            let row_w = (total_w - 26.0).max(500.0);
            ui.set_width(row_w);
            ui.allocate_ui_with_layout(
                vec2(row_w, 28.0),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    ui.spacing_mut().item_spacing = vec2(6.0, 0.0);
                    ui.spacing_mut().interact_size.y = 26.0;

                    if antd_button(ui, "新建图层", Some(Icon::Plus), BtnKind::Primary, dark).clicked() {
                        state.new_layer_modal_open = true;
                        state.new_layer_error = None;
                    }
                    let open_enc_opt = (!state.open_source_encoding.trim().is_empty())
                        .then(|| state.open_source_encoding.trim().to_string());
                    if ui
                        .add_enabled_ui(!state.busy, |ui| {
                            antd_button(ui, "打开矢量", Some(Icon::FolderOpen), BtnKind::Default, dark)
                        })
                        .inner
                        .clicked()
                    {
                        action = GisEditorAction::OpenVectorFile {
                            source_encoding: open_enc_opt.clone(),
                        };
                    }
                    if ui
                        .add_enabled_ui(!state.busy, |ui| {
                            antd_button(ui, "打开 .gdb", Some(Icon::Folder), BtnKind::Default, dark)
                        })
                        .inner
                        .clicked()
                    {
                        action = GisEditorAction::OpenVectorFolder {
                            source_encoding: open_enc_opt,
                        };
                    }
                    if ui
                        .add_enabled_ui(db_enabled, |ui| {
                            antd_button(ui, "加载库表/SQL", Some(Icon::Database), BtnKind::Default, dark)
                        })
                        .inner
                        .on_disabled_hover_text("请先在左侧选择数据库连接")
                        .clicked()
                    {
                        if state.db_load_table.is_empty() {
                            if let Some(first) = table_names.first() {
                                state.db_load_table = first.clone();
                            }
                        }
                        state.db_load_modal_open = true;
                    }

                    bar_sep(ui);

                    // Auto-save unsaved edits to local draft for crash recovery
                    let diff = state.editor.session.diff_summary();
                    if has_layer && diff.total_changes > 0 && state.last_saved_draft_rev != state.editor.revision {
                        if !cfg!(test) {
                            state.draft_saved = save_edit_draft_to_disk(&state.editor.session);
                        }
                        state.last_saved_draft_rev = state.editor.revision;
                    } else if has_layer && diff.total_changes == 0 && state.draft_saved {
                        state.draft_saved = false;
                        if !cfg!(test) {
                            clear_edit_draft_from_disk();
                        }
                    }

                    // Compact Layer Status Pill
                    let status_text = if has_layer {
                        let draft_tag = if state.draft_saved { " · 草稿已暂存" } else { "" };
                        format!(
                            "{} · {:?} · {} 要素  (+{} ~{} -{}){}",
                            state.editor.session.layer_name,
                            state.editor.session.geometry_type,
                            state.editor.session.features.len(),
                            diff.inserted_count,
                            diff.updated_count,
                            diff.deleted_count,
                            draft_tag
                        )
                    } else {
                        "未指定图层 · 请先新建或打开".to_string()
                    };
                    let pill_bg = if has_layer {
                        if dark {
                            Color32::from_rgba_unmultiplied(0x8C, 0xB6, 0xDB, 36)
                        } else {
                            Color32::from_rgb(0xE8, 0xEF, 0xF6)
                        }
                    } else {
                        subtle_bg
                    };
                    let pill_fg = if has_layer { accent } else { muted };
                    egui::Frame::new()
                        .fill(pill_bg)
                        .stroke(Stroke::new(1.0_f32, if has_layer { accent.linear_multiply(0.35) } else { border_col }))
                        .corner_radius(CornerRadius::same(13))
                        .inner_margin(Margin::symmetric(10, 3))
                        .show(ui, |ui| {
                            ui.label(RichText::new(status_text).size(11.5).color(pill_fg));
                        });

                    // Right side: Output actions + Dockable Panel toggles
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing = vec2(6.0, 0.0);

                        if antd_button(
                            ui,
                            &format!("字段 ({})", state.editor.session.fields.len()),
                            None,
                            if state.show_attr_table
                                && state.inspector_bottom_tab == InspectorBottomTab::Schema
                            {
                                BtnKind::Primary
                            } else {
                                BtnKind::Default
                            },
                            dark,
                        )
                        .clicked()
                        {
                            if state.show_attr_table
                                && state.inspector_bottom_tab == InspectorBottomTab::Schema
                            {
                                state.show_attr_table = false;
                            } else {
                                state.show_attr_table = true;
                                state.inspector_bottom_tab = InspectorBottomTab::Schema;
                                state.sync_schema_draft_from_session(false);
                            }
                        }

                        if antd_button(
                            ui,
                            "属性表",
                            Some(Icon::Table),
                            if state.show_attr_table
                                && state.inspector_bottom_tab == InspectorBottomTab::Attributes
                            {
                                BtnKind::Primary
                            } else {
                                BtnKind::Default
                            },
                            dark,
                        )
                        .clicked()
                        {
                            if state.show_attr_table
                                && state.inspector_bottom_tab == InspectorBottomTab::Attributes
                            {
                                state.show_attr_table = false;
                            } else {
                                state.show_attr_table = true;
                                state.inspector_bottom_tab = InspectorBottomTab::Attributes;
                            }
                        }

                        let georef_lbl = if state.editor.gcps.is_empty() {
                            "配准".to_string()
                        } else {
                            format!("配准 ({})", state.editor.gcps.len())
                        };
                        if antd_button(
                            ui,
                            &georef_lbl,
                            Some(Icon::Layers),
                            if state.show_georef_panel {
                                BtnKind::Primary
                            } else {
                                BtnKind::Default
                            },
                            dark,
                        )
                        .clicked()
                        {
                            state.show_georef_panel = !state.show_georef_panel;
                        }

                        bar_sep(ui);

                        let (can_wb, wb_reason) = state.editor.session.can_write_back();
                        let source_conn_info = match &state.editor.session.source {
                            EditSourceKind::DatabaseTable {
                                connection_id,
                                schema,
                                table,
                                ..
                            } => {
                                let found = connections.iter().find(|c| c.id == *connection_id).cloned();
                                Some((connection_id.clone(), schema.clone(), table.clone(), found))
                            }
                            _ => None,
                        };
                        let wb_enabled = has_layer && can_wb && diff.total_changes > 0 && !state.busy;
                        let wb_resp = ui
                            .add_enabled_ui(wb_enabled, |ui| {
                                antd_button(ui, "写回原表", Some(Icon::Upload), BtnKind::Primary, dark)
                            })
                            .inner;
                        if !has_layer {
                            wb_resp.on_disabled_hover_text("请先新建图层或加载数据库表");
                        } else if let Some(reason) = wb_reason {
                            wb_resp.on_disabled_hover_text(reason);
                        } else if let Some((cid, sch, tbl, found)) = &source_conn_info {
                            let target_hint = if let Some(prof) = found {
                                let db_lbl = state
                                    .editor
                                    .source_database
                                    .as_deref()
                                    .or(prof.database.as_deref())
                                    .unwrap_or("");
                                if db_lbl.is_empty() {
                                    format!("写回目标: {} · {sch}.{tbl}", prof.name)
                                } else {
                                    format!("写回目标: {} ({db_lbl}) · {sch}.{tbl}", prof.name)
                                }
                            } else {
                                format!("源连接 ({cid}) 已不在连接列表中，点击将报错提示")
                            };
                            if diff.total_changes == 0 {
                                wb_resp.clone().on_disabled_hover_text(format!("{target_hint}（当前无未保存变更）"));
                            } else {
                                wb_resp.clone().on_hover_text(target_hint);
                            }
                            if wb_resp.clicked() {
                                action = GisEditorAction::WriteBackDb;
                            }
                        } else if diff.total_changes == 0 {
                            wb_resp.on_disabled_hover_text("当前无未保存变更");
                        } else if wb_resp.clicked() {
                            action = GisEditorAction::WriteBackDb;
                        }

                        if ui
                            .add_enabled_ui(has_layer && !connections.is_empty() && !state.busy, |ui| {
                                antd_button(ui, "另存新表", Some(Icon::Save), BtnKind::Default, dark)
                            })
                            .inner
                            .on_disabled_hover_text(if !has_layer {
                                "请先新建或打开图层"
                            } else {
                                "请先在左侧添加数据库连接"
                            })
                            .clicked()
                        {
                            let initial_prof = active_profile.or_else(|| connections.first());
                            if state.save_new_conn_id.is_none()
                                || !connections
                                    .iter()
                                    .any(|c| Some(&c.id) == state.save_new_conn_id.as_ref())
                            {
                                state.save_new_conn_id = initial_prof.map(|p| p.id.clone());
                            }
                            let sel_prof = connections
                                .iter()
                                .find(|c| Some(&c.id) == state.save_new_conn_id.as_ref())
                                .or(initial_prof);
                            if state.save_new_database.is_empty() {
                                state.save_new_database = sel_prof
                                    .and_then(|p| p.database.clone())
                                    .unwrap_or_default();
                            }
                            if state.save_new_schema.is_empty() {
                                state.save_new_schema = active_schema.to_string();
                            }
                            state.save_new_table = format!("{}_copy", state.editor.session.layer_name);
                            state.save_new_srid = state.editor.srid.to_string();
                            state.save_new_modal_open = true;
                        }

                        if ui
                            .add_enabled_ui(has_layer && !state.busy, |ui| {
                                antd_button(ui, "导出", Some(Icon::Download), BtnKind::Default, dark)
                            })
                            .inner
                            .on_disabled_hover_text("请先新建或打开图层")
                            .clicked()
                        {
                            if state.export_layer_name.trim().is_empty() {
                                state.export_layer_name = state.editor.session.layer_name.clone();
                            }
                            state.export_modal_open = true;
                        }

                        if state.busy {
                            ui.label(RichText::new(&state.busy_label).size(11.0).color(accent));
                            ui.spinner();
                        }
                    });
                },
            );
        });

    // -------------------------------------------------------------------------
    // Auto-saved Draft Recovery Banner (only when no active layer yet)
    // -------------------------------------------------------------------------
    if !has_layer {
        if let Some(draft_preview) = state.pending_draft.clone() {
            ui.add_space(6.0);
            egui::Frame::new()
                .fill(if dark {
                    Color32::from_rgba_unmultiplied(0x31, 0x5E, 0x87, 46)
                } else {
                    Color32::from_rgb(0xE8, 0xF3, 0xFF)
                })
                .stroke(Stroke::new(1.0_f32, accent.linear_multiply(0.45)))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::symmetric(12, 6))
                .show(ui, |ui| {
                    let bw = (total_w - 26.0).max(400.0);
                    ui.allocate_ui_with_layout(
                        vec2(bw, 26.0),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            ui.label(
                                RichText::new(format!(
                                    "检测到上次未保存的编辑草稿：「{}」（{:?} · {} 个要素），是否恢复？",
                                    draft_preview.layer_name,
                                    draft_preview.geometry_type,
                                    draft_preview.features.len()
                                ))
                                .size(11.5)
                                .color(fg),
                            );
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                if antd_button(ui, "丢弃草稿", None, BtnKind::Ghost, dark).clicked() {
                                    state.pending_draft = None;
                                    state.draft_saved = false;
                                    clear_edit_draft_from_disk();
                                }
                                if antd_button(ui, "恢复草稿", Some(Icon::Refresh), BtnKind::Primary, dark).clicked() {
                                    if let Ok(mut session) = EditLayerSession::from_loaded(
                                        draft_preview.layer_name.clone(),
                                        draft_preview.geometry_type,
                                        draft_preview.crs.clone(),
                                        draft_preview.fields.clone(),
                                        EditSourceKind::NewLayer,
                                        draft_preview.features.clone(),
                                    ) {
                                        session.deleted_features = draft_preview.deleted_features.clone();
                                        let srid = crate::map_editor::parse_epsg_code(&session.crs);
                                        let next = GisEditorState::from_loaded_session(
                                            session,
                                            srid,
                                            None,
                                            false,
                                            0,
                                            Vec::new(),
                                        );
                                        state.apply_new_layer_state(next);
                                        state.pending_draft = None;
                                        state.draft_saved = true;
                                        state.last_saved_draft_rev = state.editor.revision;
                                        action = GisEditorAction::Toast(false, "已恢复上次未保存的草稿".into());
                                    } else {
                                        state.pending_draft = None;
                                        clear_edit_draft_from_disk();
                                        action = GisEditorAction::Toast(true, "草稿数据已损坏，已跳过".into());
                                    }
                                }
                            });
                        },
                    );
                });
        }
    }

    // -------------------------------------------------------------------------
    // Non-blocking Banners (CRS warning, Source Connection, Truncation, Error)
    // -------------------------------------------------------------------------
    if let EditSourceKind::DatabaseTable {
        connection_id,
        schema,
        table,
        ..
    } = &state.editor.session.source
    {
        if let Some(src_prof) = connections.iter().find(|c| c.id == *connection_id) {
            if active_profile.is_none_or(|ap| ap.id != *connection_id) {
                let db_lbl = state
                    .editor
                    .source_database
                    .as_deref()
                    .or(src_prof.database.as_deref())
                    .unwrap_or("");
                let db_part = if db_lbl.is_empty() {
                    String::new()
                } else {
                    format!(" [库: {db_lbl}]")
                };
                ui.add_space(6.0);
                antd_alert(
                    ui,
                    AlertKind::Info,
                    &format!(
                        "写回原表已绑定至源连接「{}」{} ({}.{})，不随左侧当前连接切换。",
                        src_prof.name, db_part, schema, table
                    ),
                    dark,
                );
            }
        } else {
            ui.add_space(6.0);
            antd_alert(
                ui,
                AlertKind::Warning,
                &format!(
                    "当前图层来自库表 {schema}.{table}，但源连接 ({connection_id}) 已不在连接列表中，无法写回原表。"
                ),
                dark,
            );
        }
    }
    if let Some(crs_warn) = basemap_crs_warning(&state.editor.session.crs) {
        ui.add_space(6.0);
        antd_alert(ui, AlertKind::Warning, crs_warn, dark);
    }
    if state.editor.truncated {
        ui.add_space(6.0);
        let msg = if state.editor.omitted_rows > 0 {
            format!(
                "结果集已按桌面版上限（{} 行）加载，已省略 {} 行。",
                RUST_EDIT_ROW_CAP, state.editor.omitted_rows
            )
        } else {
            format!("结果集已达桌面版 {} 行预览/编辑上限，部分行可能已省略。", RUST_EDIT_ROW_CAP)
        };
        antd_alert(ui, AlertKind::Warning, &msg, dark);
    }
    if !state.editor.load_warnings.is_empty() {
        ui.add_space(6.0);
        let joined = state.editor.load_warnings.join("；");
        antd_alert(ui, AlertKind::Warning, &joined, dark);
    }
    if let Some(ref err) = state.editor.last_error.clone() {
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            antd_alert(ui, AlertKind::Danger, err, dark);
            if antd_button(ui, "关闭", None, BtnKind::Ghost, dark).clicked() {
                state.editor.last_error = None;
            }
        });
    }

    ui.add_space(8.0);

    // -------------------------------------------------------------------------
    // 3. Main Canvas + Collapsible Georeferencing Side Panel
    // -------------------------------------------------------------------------
    // Exact viewport-aware height so the entire editor fits inside one plane with ZERO scrollbar.
    let screen_h = ctx.screen_rect().height();
    let cur_top = ui.cursor().top();
    let status_bar_reserve = 32.0_f32;
    let remaining_h = (screen_h - cur_top - status_bar_reserve).max(260.0);
    let drawer_h = if state.show_attr_table {
        (remaining_h * 0.30).clamp(180.0, 250.0)
    } else {
        0.0
    };
    let drawer_gap = if state.show_attr_table { 10.0 } else { 0.0 };
    // Map chrome: 38px topbar + 32px footer + 2 hairlines + 2 frame borders + safety slack = 82px
    let map_card_chrome_h = 82.0_f32;
    let map_card_total_h = (remaining_h - drawer_h - drawer_gap).max(220.0);
    let canvas_h = (map_card_total_h - map_card_chrome_h).max(160.0);

    let georef_panel_w = if state.show_georef_panel { 430.0_f32 } else { 0.0_f32 };
    let canvas_w = if state.show_georef_panel {
        (total_w - georef_panel_w - 14.0).max(300.0)
    } else {
        total_w
    };
    let canvas_inner_w = (canvas_w - 2.0).max(280.0);

    // Apply pending viewport fit BEFORE rendering frame
    if let Some(bounds) = state.editor.pending_viewport_fit.take() {
        state.map_state.fit_bounds(bounds, vec2(canvas_inner_w, canvas_h));
    }

    // Build single active MapLayer from EditLayerSession (empty when no layer active)
    let active_geoms: Vec<Value> = if has_layer {
        state
            .editor
            .session
            .features
            .iter()
            .map(|f| {
                if f.state == FeatureSyncState::Deleted {
                    Value::Null
                } else {
                    f.geometry.clone().unwrap_or(Value::Null)
                }
            })
            .collect()
    } else {
        Vec::new()
    };
    let active_props: Vec<Map<String, Value>> = if has_layer {
        state
            .editor
            .session
            .features
            .iter()
            .map(|f| f.properties.clone())
            .collect()
    } else {
        Vec::new()
    };
    let layers = vec![MapLayer {
        name: state.editor.session.layer_name.clone(),
        geometries: active_geoms,
        properties: active_props,
        feature_colors: Vec::new(),
        heatmap: false,
        color: state.editor.active_color,
        visible: has_layer,
    }];

    // Prepare ReferenceOverlay if texture & solution exist
    let ref_tex_id = state
        .editor
        .reference_image
        .as_mut()
        .filter(|r| r.visible)
        .and_then(|r| r.ensure_texture(ctx));

    let basemap_crs = detect_basemap_crs(&state.editor.session.crs);
    let resolved_bm = if basemap_crs == crate::map_view::BasemapCrs::Disabled {
        None
    } else {
        basemap_resolver(&state.basemap_name)
    };
    let bm_spec = resolved_bm.as_ref().map(|(url, sub, min_z, max_z, op)| BasemapSpec {
        url_template: url.as_str(),
        subdomains: sub.as_str(),
        min_zoom: *min_z,
        max_zoom: *max_z,
        opacity: *op,
    });

    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 12.0;

        // Map Card (Slim Tool/Basemap Header + Dominant Canvas + Slim Snap/CRS Footer)
        egui::Frame::new()
            .fill(card_bg)
            .stroke(Stroke::new(1.0_f32, border_col))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::ZERO)
            .show(ui, |ui| {
                ui.vertical(|ui| {
                    ui.set_width(canvas_inner_w);
                    ui.spacing_mut().item_spacing = Vec2::ZERO;

                    // --- Map Top Bar: Edit Tools (left) + Prominent Basemap & Zoom (right) ---
                    egui::Frame::new()
                        .fill(subtle_bg)
                        .corner_radius(CornerRadius { nw: 8, ne: 8, sw: 0, se: 0 })
                        .inner_margin(Margin::symmetric(10, 5))
                        .show(ui, |ui| {
                            let bar_w = (canvas_inner_w - 20.0).max(260.0);
                            ui.allocate_ui_with_layout(
                                vec2(bar_w, 28.0),
                                egui::Layout::left_to_right(egui::Align::Center),
                                |ui| {
                                    ui.spacing_mut().item_spacing = vec2(5.0, 0.0);
                                    ui.spacing_mut().interact_size.y = 26.0;

                                    let tool_modes = [
                                        (EditorToolMode::Select, "选择/移动"),
                                        (EditorToolMode::Pan, "平移"),
                                        (EditorToolMode::Draw, "绘制"),
                                        (EditorToolMode::EditVertices, "节点"),
                                        (EditorToolMode::AdjustEdge, "边界"),
                                        (EditorToolMode::PickGcp, "拾取GCP"),
                                    ];
                                    for (mode, short_lbl) in tool_modes {
                                        let allowed = match mode {
                                            EditorToolMode::Pan => true,
                                            EditorToolMode::PickGcp => state.editor.reference_image.is_some(),
                                            _ => has_layer,
                                        };
                                        let active = state.editor.tool_mode == mode;
                                        let kind = if active { BtnKind::Primary } else { BtnKind::Default };
                                        let resp = ui
                                            .add_enabled_ui(allowed, |ui| {
                                                antd_button(ui, short_lbl, None, kind, dark)
                                            })
                                            .inner;
                                        if !allowed {
                                            let hint = if mode == EditorToolMode::PickGcp {
                                                "请先打开「配准」面板并加载参考图"
                                            } else {
                                                "请先新建图层或打开矢量/库表"
                                            };
                                            resp.on_disabled_hover_text(hint);
                                        } else if resp.clicked() {
                                            state.editor.tool_mode = mode;
                                            if mode != EditorToolMode::Draw {
                                                state.editor.cancel_sketch();
                                            }
                                        }
                                    }

                                    if has_layer
                                        && state.editor.tool_mode == EditorToolMode::Draw
                                        && !state.editor.sketch_points.is_empty()
                                    {
                                        bar_sep(ui);
                                        if antd_button(ui, "完成", Some(Icon::Check), BtnKind::Primary, dark).clicked() {
                                            if let Err(e) = state.editor.finish_sketch() {
                                                action = GisEditorAction::Toast(true, e);
                                            }
                                        }
                                        if antd_button(ui, "退点", None, BtnKind::Default, dark).clicked() {
                                            state.editor.pop_sketch_point();
                                        }
                                        if antd_button(ui, "取消", Some(Icon::X), BtnKind::Default, dark).clicked() {
                                            state.editor.cancel_sketch();
                                        }
                                    }

                                    bar_sep(ui);

                                    if ui
                                        .add_enabled_ui(has_layer && state.editor.session.can_undo(), |ui| {
                                            antd_button(ui, "撤销", None, BtnKind::Default, dark)
                                        })
                                        .inner
                                        .clicked()
                                    {
                                        state.editor.undo();
                                        state.attr_draft_client_id = None;
                                    }
                                    if ui
                                        .add_enabled_ui(has_layer && state.editor.session.can_redo(), |ui| {
                                            antd_button(ui, "重做", None, BtnKind::Default, dark)
                                        })
                                        .inner
                                        .clicked()
                                    {
                                        state.editor.redo();
                                        state.attr_draft_client_id = None;
                                    }
                                    if ui
                                        .add_enabled_ui(has_layer && state.editor.selected_feature_idx.is_some(), |ui| {
                                            antd_button(ui, "删除", Some(Icon::Trash), BtnKind::Danger, dark)
                                        })
                                        .inner
                                        .clicked()
                                    {
                                        if let Err(e) = state.editor.delete_selected_feature() {
                                            action = GisEditorAction::Toast(true, e);
                                        } else {
                                            state.attr_draft_client_id = None;
                                        }
                                    }

                                    // Right side: Prominent Basemap Switcher + Zoom Controls
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        ui.spacing_mut().item_spacing = vec2(6.0, 0.0);

                                        if ui
                                            .add_enabled_ui(state.editor.georef_solution.is_some(), |ui| {
                                                antd_button(ui, "参考图", None, BtnKind::Default, dark)
                                            })
                                            .inner
                                            .on_disabled_hover_text("配准解算后可缩放至参考图")
                                            .clicked()
                                        {
                                            state.editor.request_zoom_to_reference();
                                        }
                                        if ui
                                            .add_enabled_ui(has_layer, |ui| {
                                                antd_button(ui, "全图", None, BtnKind::Default, dark)
                                            })
                                            .inner
                                            .clicked()
                                        {
                                            state.editor.request_zoom_to_layer();
                                        }

                                        bar_sep(ui);

                                        let cur_bm = state.basemap_name.clone();
                                        antd_select(ui, "gis_ed_basemap_sel", &cur_bm, 146.0, dark, |ui| {
                                            if ui.selectable_label(cur_bm == "无底图", "无底图").clicked() {
                                                state.basemap_name = "无底图".into();
                                            }
                                            for (bname, _, _) in basemap_options {
                                                if ui.selectable_label(&cur_bm == bname, bname).clicked() {
                                                    state.basemap_name = bname.clone();
                                                }
                                            }
                                        });
                                        ui.label(RichText::new("底图").strong().size(12.0).color(accent));
                                    });
                                },
                            );
                        });

                    // Hairline divider under top bar
                    let (hr1, _) = ui.allocate_exact_size(vec2(canvas_inner_w, 1.0), Sense::hover());
                    ui.painter().line_segment([hr1.left_top(), hr1.right_top()], Stroke::new(1.0_f32, border_col));

                    // --- Interactive Map Canvas (occupies the dominant area) ---
                    let canvas_top_pos = ui.cursor().min;
                    let show_vertices = has_layer
                        && matches!(
                            state.editor.tool_mode,
                            EditorToolMode::EditVertices | EditorToolMode::AdjustEdge
                        );
                    let show_midpoints = has_layer && state.editor.tool_mode == EditorToolMode::EditVertices;
                    let allow_left_drag_pan = !has_layer
                        || matches!(
                            state.editor.tool_mode,
                            EditorToolMode::Pan | EditorToolMode::Select
                        );
                    let drag_captured = has_layer && state.editor.drag_state.is_some();
                    let drag_preview = state
                        .editor
                        .drag_state
                        .as_ref()
                        .and_then(|d| d.preview_geometry.as_ref());

                    let editor_imm = &state.editor;
                    let ref_overlay = match (
                        ref_tex_id,
                        editor_imm.reference_image.as_ref(),
                        editor_imm.georef_solution.as_ref(),
                    ) {
                        (Some(tex_id), Some(img), Some(sol)) if img.visible => Some(ReferenceOverlay {
                            texture_id: tex_id,
                            image_width: img.width as f64,
                            image_height: img.height as f64,
                            solution: sol,
                            opacity: img.opacity,
                        }),
                        _ => None,
                    };
                    let overlay = EditorCanvasOverlay {
                        edit_revision: editor_imm.revision,
                        selected_feature_idx: if has_layer { editor_imm.selected_feature_idx } else { None },
                        selected_vertex: if has_layer { editor_imm.selected_vertex } else { None },
                        show_vertices,
                        show_midpoints,
                        sketch_points: if has_layer { &editor_imm.sketch_points } else { &[] },
                        is_polygon: editor_imm.is_polygon_mode(),
                        drag_preview_geometry: if has_layer { drag_preview } else { None },
                        gcps: &editor_imm.gcps,
                        last_snap: if has_layer { editor_imm.last_snap.as_ref() } else { None },
                        allow_left_drag_pan,
                        drag_captured,
                    };
                    let mut captured_start: Option<([f64; 2], f64)> = None;
                    let events = render_map_canvas_editor(
                        ui,
                        &mut state.map_state,
                        &layers,
                        canvas_h,
                        bm_spec,
                        basemap_crs,
                        tile_cache,
                        rt,
                        ref_overlay,
                        overlay,
                        |start_w, sc| {
                            if !has_layer {
                                return false;
                            }
                            let hit = editor_imm.hit_test_feature(start_w, sc).is_some()
                                || (editor_imm.tool_mode == EditorToolMode::EditVertices
                                    && editor_imm.selected_feature_idx.is_some_and(|fi| {
                                        editor_imm.hit_test_vertex(fi, start_w, sc).is_some()
                                    }))
                                || (editor_imm.tool_mode == EditorToolMode::AdjustEdge
                                    && editor_imm.selected_feature_idx.is_some_and(|fi| {
                                        editor_imm.hit_test_edge(fi, start_w, sc).is_some()
                                    }));
                            let should_capture = match editor_imm.tool_mode {
                                EditorToolMode::Select
                                | EditorToolMode::EditVertices
                                | EditorToolMode::AdjustEdge => hit,
                                _ => false,
                            };
                            if should_capture {
                                captured_start = Some((start_w, sc));
                            }
                            should_capture
                        },
                    );
                    if let Some((sw, sc)) = captured_start {
                        state.editor.on_canvas_drag_start(sw, sc);
                    }

                    // Process canvas events (gate edits when no active layer)
                    if let Some(w) = events.hover_world {
                        state.editor.on_canvas_hover(w, events.scale_px_per_world);
                    }
                    if has_layer {
                        if let Some(w) = events.dragged_world {
                            state.editor.on_canvas_drag_update(w, events.scale_px_per_world);
                        }
                        if let Some(w) = events.drag_stopped_world {
                            state.editor.on_canvas_drag_end(w, events.scale_px_per_world);
                            state.attr_draft_client_id = None;
                        }
                        if events.double_clicked {
                            state.editor.on_canvas_double_click();
                        } else if let Some(w) = events.clicked_world {
                            state.editor.on_canvas_click(w, events.scale_px_per_world);
                        }
                        if let Some(w) = events.secondary_clicked_world {
                            state
                                .editor
                                .on_canvas_secondary_click(w, events.scale_px_per_world);
                        }
                    } else if state.editor.tool_mode == EditorToolMode::PickGcp {
                        if let Some(w) = events.clicked_world {
                            state.editor.on_canvas_click(w, events.scale_px_per_world);
                        }
                    }

                    // Empty-layer onboarding floating banner (only when no layer loaded & not picking GCP)
                    if !has_layer && state.editor.tool_mode != EditorToolMode::PickGcp {
                        let card_w = 390.0_f32;
                        let card_h = 92.0_f32;
                        let center = pos2(
                            canvas_top_pos.x + canvas_inner_w * 0.5,
                            canvas_top_pos.y + canvas_h * 0.5,
                        );
                        let overlay_rect = Rect::from_center_size(center, vec2(card_w, card_h));
                        let mut child = ui.new_child(
                            egui::UiBuilder::new()
                                .max_rect(overlay_rect)
                                .layout(egui::Layout::top_down(egui::Align::Center)),
                        );
                        let bg_alpha = if dark {
                            Color32::from_rgba_unmultiplied(0x1E, 0x24, 0x22, 232)
                        } else {
                            Color32::from_rgba_unmultiplied(0xFF, 0xFF, 0xFF, 236)
                        };
                        egui::Frame::new()
                            .fill(bg_alpha)
                            .stroke(Stroke::new(1.0_f32, border_col))
                            .corner_radius(CornerRadius::same(10))
                            .inner_margin(Margin::symmetric(18, 14))
                            .show(&mut child, |ui| {
                                ui.vertical_centered(|ui| {
                                    ui.label(
                                        RichText::new("请先新建图层或加载矢量 / 库表后再开始编辑")
                                            .strong()
                                            .size(12.5)
                                            .color(fg),
                                    );
                                    ui.add_space(10.0);
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 8.0;
                                        if antd_button(ui, "新建图层", Some(Icon::Plus), BtnKind::Primary, dark).clicked() {
                                            state.new_layer_modal_open = true;
                                            state.new_layer_error = None;
                                        }
                                        if antd_button(ui, "打开矢量", Some(Icon::FolderOpen), BtnKind::Default, dark).clicked() {
                                            let open_enc_opt = (!state.open_source_encoding.trim().is_empty())
                                                .then(|| state.open_source_encoding.trim().to_string());
                                            action = GisEditorAction::OpenVectorFile {
                                                source_encoding: open_enc_opt,
                                            };
                                        }
                                        if ui
                                            .add_enabled_ui(db_enabled, |ui| {
                                                antd_button(ui, "加载库表/SQL", Some(Icon::Database), BtnKind::Default, dark)
                                            })
                                            .inner
                                            .clicked()
                                        {
                                            if state.db_load_table.is_empty() {
                                                if let Some(first) = table_names.first() {
                                                    state.db_load_table = first.clone();
                                                }
                                            }
                                            state.db_load_modal_open = true;
                                        }
                                    });
                                });
                            });
                    }

                    // Hairline divider above footer bar
                    let (hr2, _) = ui.allocate_exact_size(vec2(canvas_inner_w, 1.0), Sense::hover());
                    ui.painter().line_segment([hr2.left_top(), hr2.right_top()], Stroke::new(1.0_f32, border_col));

                    // --- Map Footer Bar: Snapping (left) + CRS & Encoding (right) ---
                    egui::Frame::new()
                        .fill(subtle_bg)
                        .corner_radius(CornerRadius { nw: 0, ne: 0, sw: 8, se: 8 })
                        .inner_margin(Margin::symmetric(10, 3))
                        .show(ui, |ui| {
                            let bar_w = (canvas_inner_w - 20.0).max(260.0);
                            ui.allocate_ui_with_layout(
                                vec2(bar_w, 26.0),
                                egui::Layout::left_to_right(egui::Align::Center),
                                |ui| {
                                    ui.spacing_mut().item_spacing = vec2(8.0, 0.0);
                                    ui.spacing_mut().interact_size.y = 24.0;

                                    antd_checkbox(ui, &mut state.editor.snap_config.enabled, "捕捉", dark);
                                    ui.add_enabled_ui(state.editor.snap_config.enabled, |ui| {
                                        antd_checkbox(ui, &mut state.editor.snap_config.endpoint, "端点", dark);
                                        antd_checkbox(ui, &mut state.editor.snap_config.vertex, "顶点", dark);
                                        antd_checkbox(ui, &mut state.editor.snap_config.edge, "边", dark);
                                        ui.label(RichText::new("容差(px)").size(11.0).color(muted));
                                        let mut tol = state.editor.snap_config.tolerance_px as f32;
                                        if ui
                                            .add(egui::DragValue::new(&mut tol).range(1.0..=100.0).speed(0.5))
                                            .changed()
                                        {
                                            state.editor.snap_config.tolerance_px = tol as f64;
                                        }
                                    });

                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        ui.spacing_mut().item_spacing = vec2(6.0, 0.0);

                                        let cur_open_enc = if state.open_source_encoding.trim().is_empty() {
                                            "自动识别".to_string()
                                        } else {
                                            state.open_source_encoding.clone()
                                        };
                                        antd_select_sized(ui, "gis_ed_open_enc_sel", &cur_open_enc, 90.0, 24.0, dark, |ui| {
                                            if ui
                                                .selectable_label(state.open_source_encoding.trim().is_empty(), "自动识别")
                                                .clicked()
                                            {
                                                state.open_source_encoding.clear();
                                            }
                                            for enc in [
                                                "UTF-8",
                                                "GBK",
                                                "GB18030",
                                                "CP936",
                                                "BIG5",
                                                "Shift_JIS",
                                                "EUC-KR",
                                                "ISO-8859-1",
                                            ] {
                                                if ui
                                                    .selectable_label(state.open_source_encoding == enc, enc)
                                                    .clicked()
                                                {
                                                    state.open_source_encoding = enc.to_string();
                                                }
                                            }
                                        });
                                        ui.label(RichText::new("打开编码").size(11.0).color(muted));

                                        bar_sep(ui);

                                        let cur_crs = state.editor.session.crs.clone();
                                        antd_select_sized(ui, "gis_ed_crs_sel", &cur_crs, 108.0, 24.0, dark, |ui| {
                                            for preset in ["EPSG:4326", "EPSG:3857", "EPSG:4490", "EPSG:32650"] {
                                                if ui.selectable_label(cur_crs == preset, preset).clicked() {
                                                    state.editor.set_crs(preset);
                                                    state.map_state.invalidate_layer_cache();
                                                }
                                            }
                                        });
                                        ui.label(RichText::new("CRS").size(11.0).color(muted));
                                    });
                                },
                            );
                        });
                });
            });

        // Keyboard shortcuts when no text field owns focus
        if has_layer && !ctx.wants_keyboard_input() {
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                state.editor.cancel_sketch();
            }
            if ui.input(|i| i.key_pressed(egui::Key::Enter))
                && state.editor.tool_mode == EditorToolMode::Draw
                && !state.editor.is_point_mode()
                && !state.editor.sketch_points.is_empty()
            {
                if let Err(e) = state.editor.finish_sketch() {
                    action = GisEditorAction::Toast(true, e);
                }
            }
            if ui.input(|i| i.key_pressed(egui::Key::Backspace))
                && state.editor.tool_mode == EditorToolMode::Draw
            {
                state.editor.pop_sketch_point();
            }
            if ui.input(|i| i.key_pressed(egui::Key::Delete)) {
                if state.editor.tool_mode == EditorToolMode::EditVertices {
                    if let (Some(fi), Some((pi, vi))) = (
                        state.editor.selected_feature_idx,
                        state.editor.selected_vertex,
                    ) {
                        if let Err(e) = state.editor.delete_vertex(fi, pi, vi) {
                            action = GisEditorAction::Toast(true, e);
                        }
                    }
                } else if state.editor.selected_feature_idx.is_some() {
                    if state.editor.delete_selected_feature().is_ok() {
                        state.attr_draft_client_id = None;
                    }
                }
            }
        }

        // ---------------------------------------------------------------------
        // Reference Image & GCP Georeferencing Side Panel
        // ---------------------------------------------------------------------
        if state.show_georef_panel {
            ui.add_space(10.0);
            egui::Frame::new()
                .fill(card_bg)
                .stroke(Stroke::new(1.0_f32, border_col))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::same(12))
                .show(ui, |ui| {
                    ui.vertical(|ui| {
                        ui.set_width((georef_panel_w - 26.0).max(260.0));
                        ui.set_min_height((map_card_total_h - 24.0).max(260.0));

                        ui.allocate_ui_with_layout(
                            vec2((georef_panel_w - 26.0).max(260.0), 28.0),
                            egui::Layout::left_to_right(egui::Align::Center),
                            |ui| {
                                ui.label(RichText::new("参考图配准 (GCP)").strong().size(13.0).color(fg));
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    if state.editor.reference_image.is_some()
                                        && antd_button(ui, "清除", None, BtnKind::Ghost, dark).clicked()
                                    {
                                        state.editor.clear_reference_image();
                                    }
                                    if antd_button(ui, "加载参考图", Some(Icon::FolderOpen), BtnKind::Default, dark)
                                        .clicked()
                                    {
                                        action = GisEditorAction::OpenReferenceImage;
                                    }
                                });
                            },
                        );
                        ui.add_space(6.0);

                    if let Some(tex_id) = state
                        .editor
                        .reference_image
                        .as_mut()
                        .and_then(|img| img.ensure_texture(ctx))
                    {
                        if let Some(ref mut img) = state.editor.reference_image {
                            ui.horizontal(|ui| {
                                antd_checkbox(ui, &mut img.visible, "显示", dark);
                                ui.label(RichText::new("透明度").size(11.0).color(muted));
                                ui.add(egui::Slider::new(&mut img.opacity, 0.05..=1.0).show_value(false));
                                ui.label(RichText::new(format!("{:.0}%", img.opacity * 100.0)).size(11.0).color(muted));
                            });
                        }
                        ui.horizontal(|ui| {
                            let is_affine = state.editor.georef_mode == GeorefTransformMode::Affine;
                            if antd_button(
                                ui,
                                "仿射 (>=3)",
                                None,
                                if is_affine { BtnKind::Primary } else { BtnKind::Default },
                                dark,
                            )
                            .clicked()
                            {
                                state.editor.georef_mode = GeorefTransformMode::Affine;
                                state.editor.solve_georef();
                            }
                            if antd_button(
                                ui,
                                "二阶多项式 (>=6)",
                                None,
                                if !is_affine { BtnKind::Primary } else { BtnKind::Default },
                                dark,
                            )
                            .clicked()
                            {
                                state.editor.georef_mode = GeorefTransformMode::Polynomial2;
                                state.editor.solve_georef();
                            }
                        });
                        ui.add_space(4.0);

                        // Interactive Zoomable Reference Image Preview Pane
                        let pane_w = ui.available_width().max(220.0);
                        let pane_h = 150.0_f32;
                        let (pane_rect, pane_resp) =
                            ui.allocate_exact_size(vec2(pane_w, pane_h), Sense::click_and_drag());
                        let p = ui.painter_at(pane_rect);
                        p.rect_filled(pane_rect, CornerRadius::same(4), subtle_bg);

                        // Zoom/pan inside preview pane
                        if pane_resp.hovered() {
                            let scroll = ui.input_mut(|i| {
                                let dy = i.smooth_scroll_delta.y;
                                if dy != 0.0 || i.raw_scroll_delta.y != 0.0 {
                                    i.smooth_scroll_delta = Vec2::ZERO;
                                    i.raw_scroll_delta = Vec2::ZERO;
                                }
                                dy
                            });
                            if scroll != 0.0 {
                                if let Some(ref mut img) = state.editor.reference_image {
                                    let factor = (1.0 + scroll * 0.0025).clamp(0.7, 1.4);
                                    img.preview_zoom = (img.preview_zoom * factor).clamp(0.5, 16.0);
                                }
                            }
                        }
                        if pane_resp.dragged_by(egui::PointerButton::Middle)
                            || pane_resp.dragged_by(egui::PointerButton::Secondary)
                        {
                            let d = pane_resp.drag_delta();
                            if let Some(ref mut img) = state.editor.reference_image {
                                img.preview_pan[0] += d.x;
                                img.preview_pan[1] += d.y;
                            }
                        }

                        let (iw, ih, orig_w, orig_h, preview_zoom, preview_pan) = {
                            let img = state.editor.reference_image.as_ref().unwrap();
                            (
                                img.width as f32,
                                img.height as f32,
                                img.original_width,
                                img.original_height,
                                img.preview_zoom,
                                img.preview_pan,
                            )
                        };
                        let base_scale = (pane_rect.width() / iw).min(pane_rect.height() / ih) * 0.95;
                        let disp_scale = base_scale * preview_zoom;
                        let disp_w = iw * disp_scale;
                        let disp_h = ih * disp_scale;
                        let img_rect = Rect::from_center_size(
                            pane_rect.center() + vec2(preview_pan[0], preview_pan[1]),
                            vec2(disp_w, disp_h),
                        );

                        p.image(
                            tex_id,
                            img_rect,
                            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                            Color32::WHITE,
                        );

                        // Draw GCP markers in preview pane
                        for gcp in &state.editor.gcps {
                            let sx = img_rect.left() + (gcp.pixel_x as f32 / iw) * img_rect.width();
                            let sy = img_rect.top() + (gcp.pixel_y as f32 / ih) * img_rect.height();
                            let sp = pos2(sx, sy);
                            let col = if state.editor.active_gcp_id.as_deref() == Some(gcp.id.as_str()) {
                                Color32::from_rgb(0xF5, 0x9E, 0x0B)
                            } else {
                                Color32::from_rgb(0x10, 0xB9, 0x81)
                            };
                            p.circle_stroke(sp, 5.0, Stroke::new(1.6_f32, col));
                            p.line_segment([sp - vec2(6.0, 0.0), sp + vec2(6.0, 0.0)], Stroke::new(1.2_f32, col));
                            p.line_segment([sp - vec2(0.0, 6.0), sp + vec2(0.0, 6.0)], Stroke::new(1.2_f32, col));
                            p.text(sp + vec2(6.0, -6.0), egui::Align2::LEFT_BOTTOM, &gcp.id, FontId::proportional(9.5), col);
                        }

                        let mut picked_px: Option<[f64; 2]> = None;
                        if let Some(pending) = state.editor.pending_pixel_xy {
                            let sx = img_rect.left() + (pending[0] as f32 / iw) * img_rect.width();
                            let sy = img_rect.top() + (pending[1] as f32 / ih) * img_rect.height();
                            let sp = pos2(sx, sy);
                            p.circle_stroke(sp, 6.0, Stroke::new(1.8_f32, Color32::from_rgb(0x06, 0xB6, 0xD4)));
                        }
                        if pane_resp.clicked() {
                            if let Some(click) = pane_resp.interact_pointer_pos() {
                                if img_rect.contains(click) {
                                    let px = ((click.x - img_rect.left()) / img_rect.width()) as f64 * iw as f64;
                                    let py = ((click.y - img_rect.top()) / img_rect.height()) as f64 * ih as f64;
                                    picked_px = Some([px.clamp(0.0, iw as f64), py.clamp(0.0, ih as f64)]);
                                }
                            }
                        }
                        p.rect_stroke(pane_rect, CornerRadius::same(4), Stroke::new(1.0_f32, border_col), egui::StrokeKind::Inside);

                        if let Some([px, py]) = picked_px {
                            state.editor.pick_image_gcp(px, py);
                            state.editor.tool_mode = EditorToolMode::PickGcp;
                        }

                        ui.label(
                            RichText::new(if let Some([px, py]) = state.editor.pending_pixel_xy {
                                format!("已拾取像素 ({px:.1}, {py:.1})，请在左侧地图点击对应控制点位置")
                            } else if orig_w != iw as u32 || orig_h != ih as u32 {
                                format!(
                                    "参考图已从 {}×{} 降采样至 {}×{}；左键拾取像素，滚轮缩放",
                                    orig_w, orig_h, iw as u32, ih as u32
                                )
                            } else {
                                "左键点击参考图拾取像素坐标，滚轮缩放，中/右键拖拽平移".into()
                            })
                            .size(10.5)
                            .color(muted),
                        );
                    } else {
                        ui.add(
                            egui::Label::new(
                                RichText::new("尚未加载参考图。支持 PNG / JPEG / BMP / WebP / GeoTIFF。")
                                    .size(11.0)
                                    .color(muted),
                            )
                            .wrap(),
                        );
                    }

                    ui.add_space(6.0);
                    // Exact GCP manual add + micro-nudge fine-tuning controls
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        if antd_button(ui, "手动添加点", Some(Icon::Plus), BtnKind::Default, dark).clicked() {
                            let next_idx = state.editor.gcps.len() + 1;
                            let id = format!("gcp_{next_idx}");
                            let center = [state.map_state.center_x, state.map_state.center_y];
                            state.editor.gcps.push(gis_core::georef::GroundControlPoint {
                                id,
                                pixel_x: 0.0,
                                pixel_y: 0.0,
                                map_x: center[0],
                                map_y: center[1],
                                enabled: true,
                            });
                            state.editor.solve_georef();
                        }
                        if !state.editor.gcps.is_empty() {
                            ui.label(RichText::new("微调步长").size(10.5).color(muted));
                            ui.add(
                                egui::DragValue::new(&mut state.gcp_nudge_step)
                                    .range(0.000001..=100000.0)
                                    .speed(0.0001)
                                    .max_decimals(6),
                            );
                        }
                    });
                    if !state.editor.gcps.is_empty() {
                        ui.add_space(4.0);
                        let step = state.gcp_nudge_step;
                        let mut nudge: Option<(f64, f64)> = None;
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            ui.label(RichText::new("平移微调:").size(10.5).color(muted));
                            if antd_button(ui, "←", None, BtnKind::Default, dark).on_hover_text("整体左移").clicked() {
                                nudge = Some((-step, 0.0));
                            }
                            if antd_button(ui, "→", None, BtnKind::Default, dark).on_hover_text("整体右移").clicked() {
                                nudge = Some((step, 0.0));
                            }
                            if antd_button(ui, "↑", None, BtnKind::Default, dark).on_hover_text("整体上移").clicked() {
                                nudge = Some((0.0, step));
                            }
                            if antd_button(ui, "↓", None, BtnKind::Default, dark).on_hover_text("整体下移").clicked() {
                                nudge = Some((0.0, -step));
                            }
                        });
                        if let Some((dx, dy)) = nudge {
                            for gcp in &mut state.editor.gcps {
                                if gcp.enabled {
                                    gcp.map_x += dx;
                                    gcp.map_y += dy;
                                }
                            }
                            state.editor.solve_georef();
                        }
                    }

                    ui.add_space(6.0);
                    if let Some(ref sol) = state.editor.georef_solution {
                        ui.label(
                            RichText::new(format!(
                                "配准已解算 ({} 点) · RMS 误差: {:.6}",
                                sol.enabled_count, sol.rms_error
                            ))
                            .size(11.0)
                            .color(BRAND_EMERALD),
                        );
                    } else if let Some(ref gerr) = state.editor.georef_error {
                        ui.label(RichText::new(gerr).size(11.0).color(BRAND_WARN));
                    }

                    // GCP Table (directly editable pixel & geographic coordinates)
                    let mut remove_id: Option<String> = None;
                    let mut gcp_changed = false;
                    let coord_speed = if crate::map_editor::detect_editor_crs_kind(&state.editor.session.crs)
                        == crate::map_editor::EditorCrsKind::Geographic4326
                    {
                        0.0001
                    } else {
                        1.0
                    };
                    ScrollArea::both()
                        .id_salt("gis_ed_gcp_scroll")
                        .max_height((map_card_total_h - 300.0).clamp(130.0, 260.0))
                        .show(ui, |ui| {
                            egui::Grid::new("gis_ed_gcp_grid")
                                .striped(true)
                                .spacing([4.0, 4.0])
                                .show(ui, |ui| {
                                    ui.label(RichText::new("✓").size(10.5).strong().color(muted));
                                    ui.label(RichText::new("ID").size(10.5).strong().color(muted));
                                    ui.label(RichText::new("像素X").size(10.5).strong().color(muted));
                                    ui.label(RichText::new("像素Y").size(10.5).strong().color(muted));
                                    ui.label(RichText::new("经度/X").size(10.5).strong().color(muted));
                                    ui.label(RichText::new("纬度/Y").size(10.5).strong().color(muted));
                                    ui.label(RichText::new("残差").size(10.5).strong().color(muted));
                                    ui.label(RichText::new("").size(10.5).color(muted));
                                    ui.end_row();

                                    let residuals = state
                                        .editor
                                        .georef_solution
                                        .as_ref()
                                        .map(|s| s.residuals.clone())
                                        .unwrap_or_default();
                                    for gcp in &mut state.editor.gcps {
                                        if ui.checkbox(&mut gcp.enabled, "").changed() {
                                            gcp_changed = true;
                                        }
                                        let is_act = state.editor.active_gcp_id.as_deref() == Some(gcp.id.as_str());
                                        if ui
                                            .selectable_label(is_act, RichText::new(&gcp.id).size(10.0))
                                            .clicked()
                                        {
                                            state.editor.active_gcp_id = if is_act {
                                                None
                                            } else {
                                                Some(gcp.id.clone())
                                            };
                                        }
                                        if ui
                                            .add(egui::DragValue::new(&mut gcp.pixel_x).speed(0.5).max_decimals(1))
                                            .changed()
                                        {
                                            gcp_changed = true;
                                        }
                                        if ui
                                            .add(egui::DragValue::new(&mut gcp.pixel_y).speed(0.5).max_decimals(1))
                                            .changed()
                                        {
                                            gcp_changed = true;
                                        }
                                        if ui
                                            .add(egui::DragValue::new(&mut gcp.map_x).speed(coord_speed).max_decimals(6))
                                            .changed()
                                        {
                                            gcp_changed = true;
                                        }
                                        if ui
                                            .add(egui::DragValue::new(&mut gcp.map_y).speed(coord_speed).max_decimals(6))
                                            .changed()
                                        {
                                            gcp_changed = true;
                                        }
                                        let err_txt = residuals
                                            .iter()
                                            .find(|r| r.id == gcp.id)
                                            .map(|r| format!("{:.4}", r.error_dist))
                                            .unwrap_or_else(|| "—".into());
                                        ui.label(RichText::new(err_txt).size(10.0).color(muted));
                                        if ui.small_button("删").clicked() {
                                            remove_id = Some(gcp.id.clone());
                                        }
                                        ui.end_row();
                                    }
                                });
                        });
                    if let Some(id) = remove_id {
                        state.editor.remove_gcp(&id);
                    } else if gcp_changed {
                        state.editor.solve_georef();
                    }
                    });
                });
        }
    });

    // -------------------------------------------------------------------------
    // 4. Attribute Table & Selected Feature Inspector + Geometry Validity
    // -------------------------------------------------------------------------
    if state.show_attr_table {
        ui.add_space(10.0);
        let left_w = ((total_w - 14.0) * 0.58).max(320.0);
        let right_w = ((total_w - 14.0) * 0.42).max(280.0);
        let tbl_scroll_h = (drawer_h - 68.0).clamp(130.0, 220.0);

        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;

            // Left: Attribute Table
            egui::Frame::new()
                .fill(card_bg)
                .stroke(Stroke::new(1.0_f32, border_col))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::same(12))
                .show(ui, |ui| {
                    let inner_lw = (left_w - 26.0).max(260.0);
                    ui.vertical(|ui| {
                        ui.set_width(inner_lw);
                        ui.set_min_height((drawer_h - 24.0).max(170.0));
                        let total_rows = if has_layer {
                            state.editor.session.features.len()
                        } else {
                            0
                        };
                        let page_size = 50usize;
                        let total_pages = total_rows.div_ceil(page_size).max(1);
                        if state.attr_table_page >= total_pages {
                            state.attr_table_page = total_pages - 1;
                        }
                        ui.allocate_ui_with_layout(
                            vec2(inner_lw, 28.0),
                            egui::Layout::left_to_right(egui::Align::Center),
                            |ui| {
                                ui.label(RichText::new(format!("属性表 ({total_rows})")).strong().size(12.5).color(fg));
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    ui.spacing_mut().item_spacing = vec2(6.0, 0.0);
                                    if antd_button(ui, "下一页", None, BtnKind::Default, dark).clicked()
                                        && state.attr_table_page + 1 < total_pages
                                    {
                                        state.attr_table_page += 1;
                                    }
                                    ui.label(
                                        RichText::new(format!("{}/{}", state.attr_table_page + 1, total_pages))
                                            .size(11.0)
                                            .color(muted),
                                    );
                                    if antd_button(ui, "上一页", None, BtnKind::Default, dark).clicked()
                                        && state.attr_table_page > 0
                                    {
                                        state.attr_table_page -= 1;
                                    }
                                });
                            },
                        );
                        ui.add_space(6.0);
                        let (hsep, _) = ui.allocate_exact_size(vec2(inner_lw, 1.0), Sense::hover());
                        ui.painter().line_segment([hsep.left_top(), hsep.right_top()], Stroke::new(1.0_f32, border_col));
                        ui.add_space(6.0);

                        if !has_layer {
                            ui.label(
                                RichText::new("尚未指定图层。请先新建图层或加载矢量 / 库表。")
                                    .size(11.5)
                                    .color(muted),
                            );
                        } else if total_rows == 0 {
                            ui.label(
                                RichText::new("当前图层暂无要素。使用地图顶部「绘制」工具添加要素。")
                                    .size(11.5)
                                    .color(muted),
                            );
                        } else {
                            let mut clicked_feat: Option<usize> = None;
                            let start = state.attr_table_page * page_size;
                            ScrollArea::both()
                                .id_salt("gis_ed_attr_table_scroll")
                                .max_height(tbl_scroll_h)
                                .min_scrolled_height(tbl_scroll_h.min(130.0))
                                .show(ui, |ui| {
                                    egui::Grid::new("gis_ed_attr_table_grid")
                                        .striped(true)
                                        .spacing([14.0, 5.0])
                                        .show(ui, |ui| {
                                            ui.label(RichText::new("#").strong().size(11.0).color(muted));
                                            ui.label(RichText::new("状态").strong().size(11.0).color(muted));
                                            for f in &state.editor.session.fields {
                                                ui.label(RichText::new(&f.name).strong().size(11.0).color(fg));
                                            }
                                            ui.end_row();

                                            for (idx, feat) in state
                                                .editor
                                                .session
                                                .features
                                                .iter()
                                                .enumerate()
                                                .skip(start)
                                                .take(page_size)
                                            {
                                                let is_sel = state.editor.selected_feature_idx == Some(idx);
                                                if ui
                                                    .selectable_label(is_sel, RichText::new(format!("{}", idx + 1)).size(11.0))
                                                    .clicked()
                                                {
                                                    clicked_feat = Some(idx);
                                                }
                                                let (st_txt, st_col) = match feat.state {
                                                    FeatureSyncState::Unchanged => ("未改", muted),
                                                    FeatureSyncState::Inserted => ("新增", BRAND_EMERALD),
                                                    FeatureSyncState::Updated => ("修改", BRAND_WARN),
                                                    FeatureSyncState::Deleted => ("已删", BRAND_DANGER),
                                                };
                                                ui.label(RichText::new(st_txt).size(11.0).color(st_col));
                                                for field in &state.editor.session.fields {
                                                    let txt = format_prop_text(feat.properties.get(&field.name));
                                                    let shown = if txt.is_empty() { "NULL".into() } else { txt };
                                                    if ui
                                                        .add(
                                                            egui::Label::new(
                                                                RichText::new(shown)
                                                                    .size(11.0)
                                                                    .color(if is_sel { accent } else { fg }),
                                                            )
                                                            .sense(Sense::click()),
                                                        )
                                                        .clicked()
                                                    {
                                                        clicked_feat = Some(idx);
                                                    }
                                                }
                                                ui.end_row();
                                            }
                                        });
                                });
                            if let Some(idx) = clicked_feat {
                                state.editor.select_feature(Some(idx));
                                if let Some(ref geom) = state.editor.session.features[idx].geometry {
                                    state.map_state.fit_geometry(geom, vec2(canvas_inner_w, canvas_h));
                                }
                            }
                        }
                    });
                });

            // Right: Selected Feature Inspector & Geometry Validity / Field Schema Tab
            egui::Frame::new()
                .fill(card_bg)
                .stroke(Stroke::new(1.0_f32, border_col))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::same(12))
                .show(ui, |ui| {
                    let inner_rw = (right_w - 26.0).max(240.0);
                    ui.vertical(|ui| {
                        ui.set_width(inner_rw);
                        ui.set_min_height((drawer_h - 24.0).max(170.0));
                        ui.allocate_ui_with_layout(
                            vec2(inner_rw, 28.0),
                            egui::Layout::left_to_right(egui::Align::Center),
                            |ui| {
                                ui.spacing_mut().item_spacing = vec2(6.0, 0.0);
                                let is_attr = state.inspector_bottom_tab == InspectorBottomTab::Attributes;
                                if antd_button(
                                    ui,
                                    "要素属性与检查",
                                    None,
                                    if is_attr { BtnKind::Primary } else { BtnKind::Default },
                                    dark,
                                )
                                .clicked()
                                {
                                    state.inspector_bottom_tab = InspectorBottomTab::Attributes;
                                }
                                if antd_button(
                                    ui,
                                    &format!("字段架构 ({})", state.editor.session.fields.len()),
                                    None,
                                    if !is_attr { BtnKind::Primary } else { BtnKind::Default },
                                    dark,
                                )
                                .clicked()
                                {
                                    state.inspector_bottom_tab = InspectorBottomTab::Schema;
                                    state.sync_schema_draft_from_session(false);
                                }
                            },
                        );
                        ui.add_space(6.0);
                        let (rsep, _) = ui.allocate_exact_size(vec2(inner_rw, 1.0), Sense::hover());
                        ui.painter().line_segment([rsep.left_top(), rsep.right_top()], Stroke::new(1.0_f32, border_col));
                        ui.add_space(6.0);

                    if state.inspector_bottom_tab == InspectorBottomTab::Schema {
                        state.sync_schema_draft_from_session(false);
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("修改图层属性字段（添加、重命名、改类型或删除）")
                                    .size(11.0)
                                    .color(muted),
                            );
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if antd_button(ui, "添加字段", Some(Icon::Plus), BtnKind::Default, dark)
                                    .clicked()
                                {
                                    let idx = state.schema_draft_fields.len() + 1;
                                    state.schema_draft_fields.push(NewFieldDraft {
                                        name: format!("field_{idx}"),
                                        ..NewFieldDraft::default()
                                    });
                                }
                            });
                        });
                        ui.add_space(4.0);
                        let mut remove_schema_idx: Option<usize> = None;
                        ScrollArea::vertical()
                            .id_salt("gis_ed_schema_scroll")
                            .max_height(130.0)
                            .show(ui, |ui| {
                                for (fi, fld) in state.schema_draft_fields.iter_mut().enumerate() {
                                    ui.horizontal(|ui| {
                                        antd_input(ui, &mut fld.name, "字段名", 105.0, false, dark);
                                        antd_select(
                                            ui,
                                            ("schema_fld_type", fi),
                                            field_type_label(fld.data_type),
                                            88.0,
                                            dark,
                                            |ui| {
                                                for dt in [
                                                    FieldDataType::String,
                                                    FieldDataType::Integer,
                                                    FieldDataType::Integer64,
                                                    FieldDataType::Real,
                                                    FieldDataType::Boolean,
                                                    FieldDataType::Date,
                                                    FieldDataType::DateTime,
                                                ] {
                                                    if ui
                                                        .selectable_label(
                                                            fld.data_type == dt,
                                                            field_type_label(dt),
                                                        )
                                                        .clicked()
                                                    {
                                                        fld.data_type = dt;
                                                    }
                                                }
                                            },
                                        );
                                        antd_checkbox(ui, &mut fld.nullable, "可空", dark);
                                        antd_input(
                                            ui,
                                            &mut fld.default_value,
                                            "默认值",
                                            70.0,
                                            false,
                                            dark,
                                        );
                                        if ui.small_button("删").clicked() {
                                            remove_schema_idx = Some(fi);
                                        }
                                    });
                                }
                            });
                        if let Some(idx) = remove_schema_idx {
                            state.schema_draft_fields.remove(idx);
                        }
                        if let Some(ref err) = state.schema_draft_error {
                            ui.add_space(4.0);
                            antd_alert(ui, AlertKind::Danger, err, dark);
                        }
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            if antd_button(ui, "应用字段架构", Some(Icon::Check), BtnKind::Primary, dark)
                                .clicked()
                            {
                                match state.apply_field_schema_draft() {
                                    Ok(()) => {
                                        action = GisEditorAction::Toast(false, "图层字段架构已更新".into());
                                    }
                                    Err(e) => {
                                        action = GisEditorAction::Toast(true, e);
                                    }
                                }
                            }
                            if antd_button(ui, "重置", None, BtnKind::Default, dark).clicked() {
                                state.sync_schema_draft_from_session(true);
                            }
                        });
                    } else if let Some(sel_idx) = state.editor.selected_feature_idx {
                        if let Some(feat) = state.editor.session.features.get(sel_idx).cloned() {
                            if state.attr_draft_client_id.as_deref() != Some(feat.client_id.as_str()) {
                                state.attr_draft.clear();
                                for f in &state.editor.session.fields {
                                    state.attr_draft.insert(
                                        f.name.clone(),
                                        format_prop_text(feat.properties.get(&f.name)),
                                    );
                                }
                                state.attr_draft_client_id = Some(feat.client_id.clone());
                            }

                            // Geometry validity banner + repair button
                            if let Some(val_res) = state.editor.validation_status.clone() {
                                if val_res.valid {
                                    ui.label(
                                        RichText::new(format!(
                                            "✔ 几何有效{}",
                                            if val_res.used_geos { " (GEOS)" } else { "" }
                                        ))
                                        .size(11.0)
                                        .color(BRAND_EMERALD),
                                    );
                                } else {
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new(format!(
                                                "⚠ 几何无效: {}",
                                                val_res.reasons.join("; ")
                                            ))
                                            .size(11.0)
                                            .color(BRAND_DANGER),
                                        );
                                        if antd_button(ui, "修复几何", None, BtnKind::Primary, dark).clicked() {
                                            match state.editor.repair_selected_geometry() {
                                                Ok(_) => {
                                                    action = GisEditorAction::Toast(false, "已修复选中要素几何".into());
                                                }
                                                Err(e) => {
                                                    action = GisEditorAction::Toast(true, e);
                                                }
                                            }
                                        }
                                    });
                                }
                            }
                            ui.add_space(6.0);

                            ScrollArea::vertical()
                                .id_salt("gis_ed_inspector_scroll")
                                .max_height(130.0)
                                .show(ui, |ui| {
                                    let field_w = (ui.available_width() - 120.0).max(110.0);
                                    for field in &state.editor.session.fields {
                                        ui.horizontal(|ui| {
                                            ui.set_min_width(90.0);
                                            ui.label(
                                                RichText::new(format!(
                                                    "{} ({})",
                                                    field.name,
                                                    field_type_label(field.data_type)
                                                ))
                                                .size(11.0)
                                                .color(muted),
                                            );
                                            let entry = state
                                                .attr_draft
                                                .entry(field.name.clone())
                                                .or_default();
                                            if field.data_type == FieldDataType::Boolean {
                                                let mut b = matches!(
                                                    entry.trim().to_ascii_lowercase().as_str(),
                                                    "true" | "1" | "yes" | "t"
                                                );
                                                if antd_checkbox(ui, &mut b, "", dark).changed() {
                                                    *entry = if b { "true" } else { "false" }.into();
                                                }
                                            } else {
                                                antd_input(ui, entry, "NULL", field_w, false, dark);
                                            }
                                        });
                                    }
                                });
                            ui.add_space(6.0);
                            ui.horizontal(|ui| {
                                if antd_button(ui, "应用属性", Some(Icon::Check), BtnKind::Primary, dark)
                                    .clicked()
                                {
                                    let mut updates = Map::new();
                                    for field in &state.editor.session.fields {
                                        let raw = state
                                            .attr_draft
                                            .get(&field.name)
                                            .map(String::as_str)
                                            .unwrap_or("");
                                        let v = if raw.trim().is_empty() {
                                            Value::Null
                                        } else {
                                            Value::String(raw.to_string())
                                        };
                                        updates.insert(field.name.clone(), v);
                                    }
                                    match state.editor.update_selected_attributes(updates) {
                                        Ok(()) => {
                                            action = GisEditorAction::Toast(false, "已更新要素属性".into());
                                        }
                                        Err(e) => {
                                            action = GisEditorAction::Toast(true, e);
                                        }
                                    }
                                }
                            });
                        }
                    } else if !has_layer {
                        ui.label(
                            RichText::new("尚未指定图层。新建或加载图层后可编辑要素属性与字段架构。")
                                .size(11.0)
                                .color(muted),
                        );
                    } else {
                        ui.label(
                            RichText::new("请在地图或左侧属性表中点击选择一个要素以查看或修改属性。")
                                .size(11.0)
                                .color(muted),
                        );
                    }
                    });
                });
        });
    }

    // -------------------------------------------------------------------------
    // Modals: 1) New Layer Dialog  2) Load DB Table/SQL  3) Save as New Table
    // -------------------------------------------------------------------------
    if state.new_layer_modal_open {
        let mut open = state.new_layer_modal_open;
        egui::Window::new("新建矢量编辑图层")
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_width(520.0)
            .show(ctx, |ui| {
                antd_field_label(ui, "图层名称", true, dark);
                antd_input(ui, &mut state.new_layer_name, "new_layer", 260.0, false, dark);
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        antd_field_label(ui, "几何类型", true, dark);
                        antd_select(
                            ui,
                            "new_layer_geom_sel",
                            geom_type_label(state.new_layer_geom_type),
                            180.0,
                            dark,
                            |ui| {
                                for gt in [
                                    EditGeometryType::Point,
                                    EditGeometryType::LineString,
                                    EditGeometryType::Polygon,
                                ] {
                                    if ui
                                        .selectable_label(
                                            state.new_layer_geom_type == gt,
                                            geom_type_label(gt),
                                        )
                                        .clicked()
                                    {
                                        state.new_layer_geom_type = gt;
                                    }
                                }
                            },
                        );
                    });
                    ui.add_space(12.0);
                    ui.vertical(|ui| {
                        antd_field_label(ui, "坐标系 (CRS)", false, dark);
                        antd_input(ui, &mut state.new_layer_crs, "EPSG:4326", 180.0, false, dark);
                    });
                });
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("自定义属性字段").strong().size(12.0).color(fg));
                    if antd_button(ui, "添加字段", Some(Icon::Plus), BtnKind::Default, dark).clicked() {
                        state.new_layer_fields.push(NewFieldDraft::default());
                    }
                });
                ui.add_space(4.0);
                let mut remove_field_idx: Option<usize> = None;
                ScrollArea::vertical().max_height(180.0).show(ui, |ui| {
                    for (fi, fld) in state.new_layer_fields.iter_mut().enumerate() {
                        ui.horizontal(|ui| {
                            antd_input(ui, &mut fld.name, "字段名", 110.0, false, dark);
                            antd_select(
                                ui,
                                ("new_fld_type", fi),
                                field_type_label(fld.data_type),
                                95.0,
                                dark,
                                |ui| {
                                    for dt in [
                                        FieldDataType::String,
                                        FieldDataType::Integer,
                                        FieldDataType::Integer64,
                                        FieldDataType::Real,
                                        FieldDataType::Boolean,
                                        FieldDataType::Date,
                                        FieldDataType::DateTime,
                                    ] {
                                        if ui
                                            .selectable_label(fld.data_type == dt, field_type_label(dt))
                                            .clicked()
                                        {
                                            fld.data_type = dt;
                                        }
                                    }
                                },
                            );
                            antd_checkbox(ui, &mut fld.nullable, "可空", dark);
                            antd_input(ui, &mut fld.default_value, "默认值", 85.0, false, dark);
                            if ui.small_button("删").clicked() {
                                remove_field_idx = Some(fi);
                            }
                        });
                    }
                });
                if let Some(idx) = remove_field_idx {
                    state.new_layer_fields.remove(idx);
                }
                if let Some(ref err) = state.new_layer_error {
                    ui.add_space(6.0);
                    antd_alert(ui, AlertKind::Danger, err, dark);
                }
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if antd_button(ui, "创建并开始绘制", Some(Icon::Check), BtnKind::Primary, dark)
                        .clicked()
                    {
                        let built_fields: Vec<EditFieldDef> = state
                            .new_layer_fields
                            .iter()
                            .map(|d| {
                                let def_val = if d.default_value.trim().is_empty() {
                                    None
                                } else {
                                    Some(Value::String(d.default_value.trim().to_string()))
                                };
                                EditFieldDef {
                                    name: d.name.trim().to_string(),
                                    data_type: d.data_type,
                                    nullable: d.nullable,
                                    default_value: def_val,
                                    width: d.width.trim().parse::<u32>().ok(),
                                    primary_key: false,
                                    auto_generated: false,
                                }
                            })
                            .collect();
                        match validate_field_schema(&built_fields).and_then(|_| {
                            GisEditorState::new_empty(
                                state.new_layer_name.trim(),
                                state.new_layer_geom_type,
                                state.new_layer_crs.trim(),
                                built_fields,
                            )
                            .map_err(|e| gis_core::GisCoreError::InvalidArgument(e))
                        }) {
                            Ok(next) => {
                                state.apply_new_layer_state(next);
                                action = GisEditorAction::Toast(false, "已创建新编辑图层".into());
                            }
                            Err(e) => {
                                state.new_layer_error = Some(e.to_string());
                            }
                        }
                    }
                    if antd_button(ui, "取消", None, BtnKind::Default, dark).clicked() {
                        state.new_layer_modal_open = false;
                    }
                });
            });
        if !open {
            state.new_layer_modal_open = false;
        }
    }

    if state.db_load_modal_open {
        let mut open = state.db_load_modal_open;
        egui::Window::new("从数据库加载图层")
            .open(&mut open)
            .collapsible(false)
            .default_width(480.0)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if antd_button(
                        ui,
                        "数据表",
                        None,
                        if !state.db_load_mode_sql { BtnKind::Primary } else { BtnKind::Default },
                        dark,
                    )
                    .clicked()
                    {
                        state.db_load_mode_sql = false;
                    }
                    if antd_button(
                        ui,
                        "SQL 查询",
                        None,
                        if state.db_load_mode_sql { BtnKind::Primary } else { BtnKind::Default },
                        dark,
                    )
                    .clicked()
                    {
                        state.db_load_mode_sql = true;
                    }
                });
                ui.add_space(8.0);
                if !state.db_load_mode_sql {
                    antd_field_label(ui, "选择表", true, dark);
                    let tbl_label = if state.db_load_table.is_empty() {
                        "选择空间表".into()
                    } else {
                        state.db_load_table.clone()
                    };
                    antd_select(ui, "db_load_tbl_sel", &tbl_label, 340.0, dark, |ui| {
                        for t in table_names {
                            if ui.selectable_label(&state.db_load_table == t, t).clicked() {
                                state.db_load_table = t.clone();
                            }
                        }
                    });
                } else {
                    antd_field_label(ui, "SELECT / WITH 只读 SQL", true, dark);
                    ui.add(
                        egui::TextEdit::multiline(&mut state.db_load_sql)
                            .desired_rows(4)
                            .desired_width(440.0),
                    );
                }
                ui.add_space(6.0);
                antd_field_label(ui, "几何列名（可选，留空自动识别）", false, dark);
                antd_input(ui, &mut state.db_load_geom_col, "自动识别", 240.0, false, dark);
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if antd_button(ui, "加载进入编辑", Some(Icon::Check), BtnKind::Primary, dark)
                        .clicked()
                    {
                        let geom_opt = (!state.db_load_geom_col.trim().is_empty())
                            .then(|| state.db_load_geom_col.trim().to_string());
                        if !state.db_load_mode_sql {
                            if !state.db_load_table.trim().is_empty() {
                                action = GisEditorAction::LoadDbTable {
                                    schema: active_schema.to_string(),
                                    table: state.db_load_table.trim().to_string(),
                                    geometry_column: geom_opt,
                                };
                                state.db_load_modal_open = false;
                            }
                        } else if !state.db_load_sql.trim().is_empty() {
                            action = GisEditorAction::LoadDbQuery {
                                sql: state.db_load_sql.trim().to_string(),
                                geometry_column: geom_opt,
                            };
                            state.db_load_modal_open = false;
                        }
                    }
                    if antd_button(ui, "取消", None, BtnKind::Default, dark).clicked() {
                        state.db_load_modal_open = false;
                    }
                });
            });
        if !open {
            state.db_load_modal_open = false;
        }
    }

    if state.save_new_modal_open {
        let mut open = state.save_new_modal_open;
        if state.save_new_conn_id.is_none()
            || !connections
                .iter()
                .any(|c| Some(&c.id) == state.save_new_conn_id.as_ref())
        {
            state.save_new_conn_id = active_profile
                .or_else(|| connections.first())
                .map(|p| p.id.clone());
        }
        let target_prof = connections
            .iter()
            .find(|c| Some(&c.id) == state.save_new_conn_id.as_ref())
            .cloned();
        let is_sqlite = target_prof
            .as_ref()
            .is_some_and(|p| p.engine == DatabaseEngine::Sqlite);

        // Drain async DB & schema list results
        if let Some(rx) = state.save_new_db_rx.take() {
            match rx.try_recv() {
                Ok((cid, res)) => {
                    state.save_new_db_loading = false;
                    if state.save_new_conn_id.as_deref() == Some(cid.as_str()) {
                        state.save_new_db_loaded_for = Some(cid);
                        if let Ok(list) = res {
                            state.save_new_db_options = list;
                            if state.save_new_database.trim().is_empty() {
                                if let Some(first) = state.save_new_db_options.first() {
                                    state.save_new_database = first.clone();
                                }
                            }
                        }
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    state.save_new_db_rx = Some(rx);
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    state.save_new_db_loading = false;
                }
            }
        }
        if let Some(rx) = state.save_new_schema_rx.take() {
            match rx.try_recv() {
                Ok((key, res)) => {
                    state.save_new_schema_loading = false;
                    let cur_db = state.save_new_database.trim().to_string();
                    if state.save_new_conn_id.as_deref() == Some(key.0.as_str()) && cur_db == key.1 {
                        state.save_new_schema_loaded_for = Some(key);
                        if let Ok(list) = res {
                            state.save_new_schema_options = list;
                            if state.save_new_schema.trim().is_empty() {
                                if let Some(first) = state.save_new_schema_options.first() {
                                    state.save_new_schema = first.clone();
                                }
                            }
                        }
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    state.save_new_schema_rx = Some(rx);
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    state.save_new_schema_loading = false;
                }
            }
        }

        // Trigger async database list fetch when connection changes
        if let Some(ref prof) = target_prof {
            if !is_sqlite
                && !state.save_new_db_loading
                && state.save_new_db_loaded_for.as_deref() != Some(prof.id.as_str())
            {
                if let Some(sql) = crate::sql_drafts::build_list_databases_sql(prof.engine) {
                    let (tx, rx) = std::sync::mpsc::channel();
                    state.save_new_db_rx = Some(rx);
                    state.save_new_db_loading = true;
                    state.save_new_db_options.clear();
                    let p_clone = prof.clone();
                    let cid = prof.id.clone();
                    let ctx_repaint = ctx.clone();
                    rt.spawn(async move {
                        let res = db_core::execute_query(&p_clone, &sql, 200)
                            .await
                            .map(|qr| {
                                let mut names: Vec<String> = qr
                                    .rows
                                    .iter()
                                    .filter_map(|r| r.values().next().and_then(|v| v.as_str()).map(str::to_owned))
                                    .collect();
                                names.sort_unstable();
                                names.dedup();
                                names
                            })
                            .map_err(|e| e.to_string());
                        let _ = tx.send((cid, res));
                        ctx_repaint.request_repaint();
                    });
                } else {
                    state.save_new_db_loaded_for = Some(prof.id.clone());
                }
            }

            // Trigger async schema list fetch when (connection, database) changes
            let db_key = state.save_new_database.trim().to_string();
            let schema_key = (prof.id.clone(), db_key.clone());
            if !is_sqlite
                && !state.save_new_schema_loading
                && state.save_new_schema_loaded_for.as_ref() != Some(&schema_key)
            {
                let (tx, rx) = std::sync::mpsc::channel();
                state.save_new_schema_rx = Some(rx);
                state.save_new_schema_loading = true;
                state.save_new_schema_options.clear();
                let mut p_clone = prof.clone();
                if !db_key.is_empty() {
                    p_clone.database = Some(db_key);
                }
                let ctx_repaint = ctx.clone();
                rt.spawn(async move {
                    let res = db_core::list_schemas(&p_clone)
                        .await
                        .map_err(|e| e.to_string());
                    let _ = tx.send((schema_key, res));
                    ctx_repaint.request_repaint();
                });
            }
        }

        egui::Window::new("另存为新空间表")
            .open(&mut open)
            .collapsible(false)
            .default_width(440.0)
            .show(ctx, |ui| {
                antd_field_label(ui, "目标数据库连接", true, dark);
                let conn_lbl = target_prof
                    .as_ref()
                    .map(|p| format!("{} · {}", p.name, p.engine.display_name()))
                    .unwrap_or_else(|| "请选择数据库连接".into());
                let mut picked_conn: Option<(String, Option<String>, DatabaseEngine)> = None;
                antd_select(ui, "gis_ed_save_new_conn", &conn_lbl, 340.0, dark, |ui| {
                    for c in connections {
                        let is_sel = state.save_new_conn_id.as_deref() == Some(c.id.as_str());
                        if ui
                            .selectable_label(is_sel, format!("{} · {}", c.name, c.engine.display_name()))
                            .clicked()
                        {
                            picked_conn = Some((c.id.clone(), c.database.clone(), c.engine));
                        }
                    }
                });
                if let Some((cid, cdb, eng)) = picked_conn {
                    state.save_new_conn_id = Some(cid);
                    state.save_new_database = cdb.unwrap_or_default();
                    state.save_new_db_loaded_for = None;
                    state.save_new_db_loading = false;
                    state.save_new_db_options.clear();
                    state.save_new_schema_loaded_for = None;
                    state.save_new_schema_loading = false;
                    state.save_new_schema_options.clear();
                    state.save_new_schema = if eng == DatabaseEngine::Sqlite {
                        "main".into()
                    } else if eng == DatabaseEngine::Postgres {
                        "public".into()
                    } else {
                        String::new()
                    };
                }
                ui.add_space(6.0);

                if !is_sqlite {
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            antd_field_label(ui, "目标数据库", false, dark);
                            let db_lbl = if state.save_new_db_loading {
                                "加载中…".to_string()
                            } else if !state.save_new_database.trim().is_empty() {
                                state.save_new_database.clone()
                            } else {
                                "选择数据库".to_string()
                            };
                            let mut picked_db: Option<String> = None;
                            antd_select(ui, "gis_ed_save_new_db", &db_lbl, 165.0, dark, |ui| {
                                if state.save_new_db_options.is_empty() {
                                    ui.label(
                                        RichText::new(if state.save_new_db_loading {
                                            "正在加载数据库列表…"
                                        } else {
                                            "无可用列表"
                                        })
                                        .size(11.0)
                                        .color(muted),
                                    );
                                } else {
                                    for d in &state.save_new_db_options {
                                        if ui
                                            .selectable_label(state.save_new_database == *d, d)
                                            .clicked()
                                        {
                                            picked_db = Some(d.clone());
                                        }
                                    }
                                }
                            });
                            if let Some(d) = picked_db {
                                state.save_new_database = d;
                                state.save_new_schema_loaded_for = None;
                                state.save_new_schema_loading = false;
                                state.save_new_schema_options.clear();
                            }
                        });
                        ui.add_space(10.0);
                        ui.vertical(|ui| {
                            antd_field_label(ui, "目标 Schema", false, dark);
                            let sch_lbl = if state.save_new_schema_loading {
                                "加载中…".to_string()
                            } else if !state.save_new_schema.trim().is_empty() {
                                state.save_new_schema.clone()
                            } else {
                                "选择 Schema".to_string()
                            };
                            antd_select(ui, "gis_ed_save_new_schema", &sch_lbl, 165.0, dark, |ui| {
                                if state.save_new_schema_options.is_empty() {
                                    ui.label(
                                        RichText::new(if state.save_new_schema_loading {
                                            "正在加载 Schema…"
                                        } else {
                                            "无可用列表"
                                        })
                                        .size(11.0)
                                        .color(muted),
                                    );
                                } else {
                                    for s in &state.save_new_schema_options {
                                        if ui
                                            .selectable_label(state.save_new_schema == *s, s)
                                            .clicked()
                                        {
                                            state.save_new_schema = s.clone();
                                        }
                                    }
                                }
                            });
                        });
                    });
                    ui.add_space(6.0);
                }
                antd_field_label(ui, "目标表名", true, dark);
                antd_input(ui, &mut state.save_new_table, "new_spatial_table", 340.0, false, dark);
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        antd_field_label(ui, "几何列名", true, dark);
                        antd_input(ui, &mut state.save_new_geom_col, "geom", 210.0, false, dark);
                    });
                    ui.add_space(10.0);
                    ui.vertical(|ui| {
                        antd_field_label(ui, "SRID", false, dark);
                        antd_input(ui, &mut state.save_new_srid, "4326", 120.0, false, dark);
                    });
                });
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    antd_checkbox(ui, &mut state.save_new_create_index, "创建空间索引", dark);
                    antd_checkbox(ui, &mut state.save_new_overwrite, "覆盖同名表", dark);
                });
                ui.add_space(6.0);
                let target_summary = if let Some(ref p) = target_prof {
                    let db_disp = if state.save_new_database.trim().is_empty() {
                        p.database.as_deref().unwrap_or("默认库")
                    } else {
                        state.save_new_database.trim()
                    };
                    let sch_disp = if is_sqlite {
                        "main"
                    } else {
                        state.save_new_schema.trim()
                    };
                    format!(
                        "将写入：{} ({db_disp}) · {}.{}",
                        p.name,
                        if sch_disp.is_empty() { "默认" } else { sch_disp },
                        state.save_new_table.trim()
                    )
                } else {
                    "请先选择目标数据库连接".into()
                };
                ui.label(RichText::new(target_summary).size(11.0).color(muted));
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let can_save = target_prof.is_some() && !state.save_new_table.trim().is_empty();
                    if ui
                        .add_enabled_ui(can_save, |ui| {
                            antd_button(ui, "确认写入新表", Some(Icon::Save), BtnKind::Primary, dark)
                        })
                        .inner
                        .clicked()
                    {
                        let srid = state.save_new_srid.trim().parse::<i32>().unwrap_or(4326);
                        let db_opt = (!state.save_new_database.trim().is_empty())
                            .then(|| state.save_new_database.trim().to_string());
                        action = GisEditorAction::SaveAsNewDbTable {
                            connection_id: state.save_new_conn_id.clone(),
                            database: db_opt,
                            schema: if is_sqlite {
                                "main".into()
                            } else {
                                state.save_new_schema.trim().to_string()
                            },
                            table: state.save_new_table.trim().to_string(),
                            geometry_column: state.save_new_geom_col.trim().to_string(),
                            srid,
                            create_spatial_index: state.save_new_create_index,
                            overwrite: state.save_new_overwrite,
                        };
                        state.save_new_modal_open = false;
                    }
                    if antd_button(ui, "取消", None, BtnKind::Default, dark).clicked() {
                        state.save_new_modal_open = false;
                    }
                });
            });
        if !open {
            state.save_new_modal_open = false;
        }
    }

    // -------------------------------------------------------------------------
    // Modal 4: Export Vector File (15 formats incl. .gdb, CRS, encoding, layer)
    // -------------------------------------------------------------------------
    if state.export_modal_open {
        let mut open = state.export_modal_open;
        let export_formats: [(&str, &str); 15] = [
            (".gpkg", "GeoPackage"),
            (".geojson", "GeoJSON"),
            (".shp", "Shapefile"),
            (".kml", "KML"),
            (".tab", "MapInfo TAB"),
            (".mif", "MapInfo MIF"),
            (".sqlite", "SpatiaLite"),
            (".gml", "GML"),
            (".gpx", "GPX"),
            (".fgb", "FlatGeobuf"),
            (".parquet", "GeoParquet"),
            (".arrow", "GeoArrow"),
            (".geojsonl", "GeoJSON Lines"),
            (".jsonfg", "OGC JSON-FG"),
            (".gdb", "FileGDB (.gdb)"),
        ];
        egui::Window::new("导出编辑图层为矢量文件")
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_width(560.0)
            .show(ctx, |ui| {
                antd_field_label(ui, "输出格式（支持全部 15 种矢量格式）", true, dark);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                    for (ext, label) in export_formats {
                        let active = state.export_format == ext;
                        let kind = if active { BtnKind::Primary } else { BtnKind::Default };
                        if antd_button(ui, label, None, kind, dark).clicked() {
                            state.export_format = ext.to_string();
                            if !state.export_output_path.trim().is_empty() {
                                state.export_output_path = normalize_export_output_path(
                                    &state.export_output_path,
                                    ext,
                                    &state.export_layer_name,
                                );
                            }
                        }
                    }
                });
                ui.add_space(8.0);
                let is_gdb = state.export_format.eq_ignore_ascii_case(".gdb");
                antd_field_label(
                    ui,
                    if is_gdb { "输出 .gdb 目录路径" } else { "输出文件路径" },
                    true,
                    dark,
                );
                ui.horizontal(|ui| {
                    antd_input(
                        ui,
                        &mut state.export_output_path,
                        if is_gdb {
                            "选择输出目录或输入 *.gdb 路径"
                        } else {
                            "选择保存文件路径"
                        },
                        360.0,
                        false,
                        dark,
                    );
                    if is_gdb {
                        if antd_button(ui, "选择 .gdb 目录", Some(Icon::FolderOpen), BtnKind::Default, dark)
                            .clicked()
                        {
                            if let Some(d) = rfd::FileDialog::new().pick_folder() {
                                let layer_hint = if state.export_layer_name.trim().is_empty() {
                                    state.editor.session.layer_name.clone()
                                } else {
                                    state.export_layer_name.trim().to_string()
                                };
                                state.export_output_path = normalize_export_output_path(
                                    &d.display().to_string(),
                                    ".gdb",
                                    &layer_hint,
                                );
                            }
                        }
                    } else if antd_button(ui, "选择文件", Some(Icon::FolderOpen), BtnKind::Default, dark)
                        .clicked()
                    {
                        let layer_hint = if state.export_layer_name.trim().is_empty() {
                            state.editor.session.layer_name.clone()
                        } else {
                            state.export_layer_name.trim().to_string()
                        };
                        if let Some(p) = rfd::FileDialog::new()
                            .add_filter("GeoPackage", &["gpkg"])
                            .add_filter("GeoJSON", &["geojson", "json"])
                            .add_filter("Shapefile", &["shp"])
                            .add_filter("KML", &["kml"])
                            .add_filter("MapInfo TAB", &["tab"])
                            .add_filter("MapInfo MIF", &["mif"])
                            .add_filter("SQLite", &["sqlite"])
                            .add_filter("GML", &["gml"])
                            .add_filter("GPX", &["gpx"])
                            .add_filter("FlatGeobuf", &["fgb"])
                            .add_filter("GeoParquet", &["parquet"])
                            .add_filter("GeoArrow", &["arrow"])
                            .add_filter("GeoJSONSeq", &["geojsonl"])
                            .add_filter("OGC JSON-FG", &["jsonfg"])
                            .set_file_name(format!("{layer_hint}{}", state.export_format))
                            .save_file()
                        {
                            state.export_output_path = normalize_export_output_path(
                                &p.display().to_string(),
                                &state.export_format,
                                &layer_hint,
                            );
                        }
                    }
                });
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        antd_field_label(ui, "输出图层名", false, dark);
                        antd_input(
                            ui,
                            &mut state.export_layer_name,
                            &state.editor.session.layer_name,
                            180.0,
                            false,
                            dark,
                        );
                    });
                    ui.add_space(10.0);
                    ui.vertical(|ui| {
                        antd_field_label(ui, "目标 CRS（可选）", false, dark);
                        ui.horizontal(|ui| {
                            antd_input(
                                ui,
                                &mut state.export_target_crs,
                                "留空保持原 CRS",
                                150.0,
                                false,
                                dark,
                            );
                            antd_select(ui, "gis_ed_exp_crs_preset", "预设", 76.0, dark, |ui| {
                                if ui.selectable_label(state.export_target_crs.is_empty(), "保持原 CRS").clicked() {
                                    state.export_target_crs.clear();
                                }
                                for crs in ["EPSG:4326", "EPSG:4490", "EPSG:3857", "EPSG:32650", "GCJ02", "BD09"] {
                                    if ui.selectable_label(state.export_target_crs == crs, crs).clicked() {
                                        state.export_target_crs = crs.to_string();
                                    }
                                }
                            });
                        });
                    });
                });
                ui.add_space(6.0);
                antd_field_label(ui, "目标编码（可选，如 UTF-8 / CP936 / GBK）", false, dark);
                ui.horizontal(|ui| {
                    antd_input(
                        ui,
                        &mut state.export_encoding,
                        "留空使用驱动默认编码",
                        220.0,
                        false,
                        dark,
                    );
                    antd_select(ui, "gis_ed_exp_enc_preset", "常用编码", 96.0, dark, |ui| {
                        if ui.selectable_label(state.export_encoding.is_empty(), "默认").clicked() {
                            state.export_encoding.clear();
                        }
                        for enc in ["UTF-8", "CP936", "GBK", "GB18030"] {
                            if ui.selectable_label(state.export_encoding == enc, enc).clicked() {
                                state.export_encoding = enc.to_string();
                            }
                        }
                    });
                });
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    let can_export = !state.export_output_path.trim().is_empty() && !state.busy;
                    if ui
                        .add_enabled_ui(can_export, |ui| {
                            antd_button(ui, "开始导出", Some(Icon::Download), BtnKind::Primary, dark)
                        })
                        .inner
                        .clicked()
                    {
                        let layer_name_opt = (!state.export_layer_name.trim().is_empty())
                            .then(|| state.export_layer_name.trim().to_string());
                        let final_path = normalize_export_output_path(
                            &state.export_output_path,
                            &state.export_format,
                            layer_name_opt
                                .as_deref()
                                .unwrap_or(&state.editor.session.layer_name),
                        );
                        state.export_output_path = final_path.clone();
                        action = GisEditorAction::ExportVectorFile {
                            output_path: final_path,
                            target_layer_name: layer_name_opt,
                            target_crs: (!state.export_target_crs.trim().is_empty())
                                .then(|| state.export_target_crs.trim().to_string()),
                            target_encoding: (!state.export_encoding.trim().is_empty())
                                .then(|| state.export_encoding.trim().to_string()),
                        };
                        state.export_modal_open = false;
                    }
                    if antd_button(ui, "取消", None, BtnKind::Default, dark).clicked() {
                        state.export_modal_open = false;
                    }
                });
            });
        if !open {
            state.export_modal_open = false;
        }
    }

    // -------------------------------------------------------------------------
    // Modal 5: Multi-Layer Vector File Picker
    // -------------------------------------------------------------------------
    if state.layer_pick_modal.open {
        let mut open = state.layer_pick_modal.open;
        egui::Window::new("选择矢量文件中的图层")
            .open(&mut open)
            .collapsible(false)
            .default_width(460.0)
            .show(ctx, |ui| {
                ui.label(
                    RichText::new(format!("文件: {}", state.layer_pick_modal.path))
                        .size(11.0)
                        .color(muted),
                );
                ui.add_space(6.0);
                antd_field_label(ui, "选择要加载编辑的图层", true, dark);
                let sel_display = state
                    .layer_pick_modal
                    .layers
                    .iter()
                    .find(|l| l.name == state.layer_pick_modal.selected_layer)
                    .map(|l| {
                        format!(
                            "{} ({}{})",
                            l.name,
                            l.geometry_type.as_deref().unwrap_or("无几何"),
                            l.feature_count
                                .map(|c| format!(" · {c} 要素"))
                                .unwrap_or_default()
                        )
                    })
                    .unwrap_or_else(|| state.layer_pick_modal.selected_layer.clone());
                antd_select(ui, "gis_ed_layer_pick_sel", &sel_display, 420.0, dark, |ui| {
                    for l in &state.layer_pick_modal.layers {
                        let lbl = format!(
                            "{} ({}{})",
                            l.name,
                            l.geometry_type.as_deref().unwrap_or("无几何"),
                            l.feature_count
                                .map(|c| format!(" · {c} 要素"))
                                .unwrap_or_default()
                        );
                        if ui
                            .selectable_label(state.layer_pick_modal.selected_layer == l.name, lbl)
                            .clicked()
                        {
                            state.layer_pick_modal.selected_layer = l.name.clone();
                        }
                    }
                });
                ui.add_space(8.0);
                antd_field_label(ui, "源文本编码（可选，留空自动识别）", false, dark);
                ui.horizontal(|ui| {
                    antd_input(
                        ui,
                        &mut state.layer_pick_modal.source_encoding,
                        "例如 UTF-8 / GBK / GB18030 / CP936",
                        260.0,
                        false,
                        dark,
                    );
                    antd_select(ui, "gis_ed_layer_pick_enc", "预设", 96.0, dark, |ui| {
                        if ui
                            .selectable_label(
                                state.layer_pick_modal.source_encoding.trim().is_empty(),
                                "自动识别",
                            )
                            .clicked()
                        {
                            state.layer_pick_modal.source_encoding.clear();
                        }
                        for enc in [
                            "UTF-8",
                            "GBK",
                            "GB18030",
                            "CP936",
                            "BIG5",
                            "Shift_JIS",
                            "ISO-8859-1",
                        ] {
                            if ui
                                .selectable_label(state.layer_pick_modal.source_encoding == enc, enc)
                                .clicked()
                            {
                                state.layer_pick_modal.source_encoding = enc.to_string();
                            }
                        }
                    });
                });
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    let can_load = !state.layer_pick_modal.selected_layer.trim().is_empty() && !state.busy;
                    if ui
                        .add_enabled_ui(can_load, |ui| {
                            antd_button(ui, "加载图层", Some(Icon::Check), BtnKind::Primary, dark)
                        })
                        .inner
                        .clicked()
                    {
                        let enc_opt = (!state.layer_pick_modal.source_encoding.trim().is_empty())
                            .then(|| state.layer_pick_modal.source_encoding.trim().to_string());
                        action = GisEditorAction::LoadVectorFile {
                            path: state.layer_pick_modal.path.clone(),
                            layer_name: Some(state.layer_pick_modal.selected_layer.clone()),
                            source_encoding: enc_opt,
                            accept_garbled_text: false,
                        };
                        state.layer_pick_modal.open = false;
                    }
                    if antd_button(ui, "取消", None, BtnKind::Default, dark).clicked() {
                        state.layer_pick_modal.open = false;
                    }
                });
            });
        if !open {
            state.layer_pick_modal.open = false;
        }
    }

    // -------------------------------------------------------------------------
    // Modal 6: Encoding Blocked / Recovery Dialog
    // -------------------------------------------------------------------------
    if state.encoding_recovery_modal.open {
        let mut open = state.encoding_recovery_modal.open;
        egui::Window::new("矢量文件编码确认 / 恢复")
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_width(520.0)
            .show(ctx, |ui| {
                ui.label(
                    RichText::new(format!("文件: {}", state.encoding_recovery_modal.path))
                        .size(11.0)
                        .color(muted),
                );
                if let Some(ref lyr) = state.encoding_recovery_modal.layer_name {
                    ui.label(RichText::new(format!("图层: {lyr}")).size(11.0).color(muted));
                }
                ui.add_space(6.0);
                for warn in &state.encoding_recovery_modal.warnings {
                    antd_alert(ui, AlertKind::Warning, warn, dark);
                    ui.add_space(4.0);
                }
                if let Some(ref issue) = state.encoding_recovery_modal.issue {
                    let kind = if issue.status == "irrecoverable" {
                        AlertKind::Danger
                    } else {
                        AlertKind::Warning
                    };
                    antd_alert(ui, kind, &issue.message, dark);
                    if !issue.fields.is_empty() {
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(format!("受影响字段: {}", issue.fields.join(", ")))
                                .size(11.0)
                                .color(muted),
                        );
                    }
                    if !issue.samples.is_empty() {
                        ui.add_space(4.0);
                        for sample in issue.samples.iter().take(3) {
                            ui.label(
                                RichText::new(format!(
                                    "示例 [{}]: {}",
                                    sample.field.as_deref().unwrap_or("文本"),
                                    sample.before
                                ))
                                .size(10.5)
                                .color(muted),
                            );
                        }
                    }
                }
                ui.add_space(8.0);
                antd_field_label(ui, "指定源编码重试（或手动输入编码名）", false, dark);
                ui.horizontal(|ui| {
                    antd_input(
                        ui,
                        &mut state.encoding_recovery_modal.source_encoding,
                        "留空自动识别，如 UTF-8 / GBK / GB18030",
                        260.0,
                        false,
                        dark,
                    );
                    antd_select(ui, "gis_ed_rec_enc_sel", "选择编码", 105.0, dark, |ui| {
                        if ui
                            .selectable_label(
                                state.encoding_recovery_modal.source_encoding.trim().is_empty(),
                                "自动识别",
                            )
                            .clicked()
                        {
                            state.encoding_recovery_modal.source_encoding.clear();
                        }
                        for enc in [
                            "UTF-8",
                            "GBK",
                            "GB18030",
                            "CP936",
                            "BIG5",
                            "Shift_JIS",
                            "EUC-KR",
                            "ISO-8859-1",
                            "Windows-1252",
                        ] {
                            if ui
                                .selectable_label(
                                    state.encoding_recovery_modal.source_encoding == enc,
                                    enc,
                                )
                                .clicked()
                            {
                                state.encoding_recovery_modal.source_encoding = enc.to_string();
                            }
                        }
                    });
                });
                ui.add_space(6.0);
                antd_checkbox(
                    ui,
                    &mut state.encoding_recovery_modal.accept_garbled_text,
                    "按原样继续加载（确认保留无法自动恢复的乱码文本）",
                    dark,
                );
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    let changed_enc = state.encoding_recovery_modal.source_encoding.trim()
                        != state.encoding_recovery_modal.attempted_encoding.trim();
                    let can_retry = (state.encoding_recovery_modal.accept_garbled_text || changed_enc)
                        && !state.busy;
                    if ui
                        .add_enabled_ui(can_retry, |ui| {
                            antd_button(ui, "重试加载", Some(Icon::Refresh), BtnKind::Primary, dark)
                        })
                        .inner
                        .clicked()
                    {
                        let enc_opt = (!state.encoding_recovery_modal.source_encoding.trim().is_empty())
                            .then(|| state.encoding_recovery_modal.source_encoding.trim().to_string());
                        action = GisEditorAction::LoadVectorFile {
                            path: state.encoding_recovery_modal.path.clone(),
                            layer_name: state.encoding_recovery_modal.layer_name.clone(),
                            source_encoding: enc_opt,
                            accept_garbled_text: state.encoding_recovery_modal.accept_garbled_text,
                        };
                        state.encoding_recovery_modal.open = false;
                    }
                    if antd_button(ui, "取消", None, BtnKind::Default, dark).clicked() {
                        state.encoding_recovery_modal.open = false;
                    }
                });
            });
        if !open {
            state.encoding_recovery_modal.open = false;
        }
    }

    action
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn builds_save_new_and_write_back_requests_from_session() {
        let mut panel = GisEditorPanelState::default();
        let fields = vec![
            EditFieldDef {
                name: "id".into(),
                data_type: FieldDataType::Integer64,
                nullable: false,
                default_value: None,
                width: None,
                primary_key: true,
                auto_generated: true,
            },
            EditFieldDef {
                name: "name".into(),
                data_type: FieldDataType::String,
                nullable: true,
                default_value: Some(json!("A")),
                width: Some(64),
                primary_key: false,
                auto_generated: false,
            },
        ];
        let mut props = Map::new();
        props.insert("id".into(), json!(1));
        props.insert("name".into(), json!("orig"));
        let mut pks = Map::new();
        pks.insert("id".into(), json!(1));

        let mut pks2 = Map::new();
        pks2.insert("id".into(), json!(10));
        let mut props2 = Map::new();
        props2.insert("id".into(), json!(10));
        props2.insert("name".into(), json!("to_delete"));

        let session = EditLayerSession::from_loaded(
            "roads",
            EditGeometryType::LineString,
            "EPSG:4326",
            fields,
            EditSourceKind::DatabaseTable {
                connection_id: "c1".into(),
                schema: "public".into(),
                table: "roads".into(),
                geometry_column: "geom".into(),
                primary_keys: vec!["id".into()],
                srid: Some(4326),
            },
            vec![
                EditFeature {
                    client_id: "f_1".into(),
                    fid: None,
                    primary_key_values: Some(pks),
                    geometry: Some(json!({ "type": "LineString", "coordinates": [[0.0, 0.0], [1.0, 1.0]] })),
                    properties: props,
                    state: FeatureSyncState::Unchanged,
                },
                EditFeature {
                    client_id: "f_2".into(),
                    fid: None,
                    primary_key_values: Some(pks2),
                    geometry: Some(json!({ "type": "LineString", "coordinates": [[4.0, 4.0], [5.0, 5.0]] })),
                    properties: props2,
                    state: FeatureSyncState::Unchanged,
                },
            ],
        )
        .unwrap();

        panel.apply_loaded_data(LoadedEditorData {
            session,
            srid: Some(4326),
            spatial_type: Some("geometry".into()),
            source_database: Some("gis_prod".into()),
            truncated: false,
            omitted_rows: 0,
            warnings: Vec::new(),
        });

        // Insert 1 feature + update feature 0 + delete feature 1 -> build write-back request
        panel
            .editor
            .session
            .add_feature(
                json!({ "type": "LineString", "coordinates": [[2.0, 2.0], [3.0, 3.0]] }),
                None,
            )
            .unwrap();
        panel.editor.session.move_vertex(0, 0, 1, [1.5, 1.5]).unwrap();
        panel.editor.session.delete_feature(1).unwrap();
        assert!(panel.editor.session.can_undo());
        // Exercise undo+redo once so redo stack was also populated prior to further edits
        assert!(panel.editor.session.undo());
        assert!(panel.editor.session.can_redo());
        assert!(panel.editor.session.redo());

        let wb_req = panel.build_write_back_request().unwrap();
        assert_eq!(wb_req.inserts.len(), 1);
        assert_eq!(wb_req.updates.len(), 1);
        assert_eq!(wb_req.deletes.len(), 1);
        assert_eq!(wb_req.table, "roads");

        let save_req = panel.build_save_new_request(
            "public".into(),
            "roads_copy".into(),
            "geom".into(),
            4326,
            true,
            false,
        );
        assert_eq!(save_req.features.len(), 2);
        assert_eq!(save_req.geometry_type, "LINESTRING");

        // Apply refreshed PKs after simulated write-back
        let mut new_pks = Map::new();
        new_pks.insert("id".into(), json!(2));
        panel.apply_write_back_result(&WriteBackLayerDiffResult {
            inserted: 1,
            updated: 1,
            deleted: 1,
            refreshed_primary_keys: vec![db_core::spatial_edit::RefreshedPrimaryKey {
                client_id: panel.editor.session.features[1].client_id.clone(),
                primary_key_values: new_pks,
            }],
        });
        assert_eq!(panel.editor.session.diff_summary().total_changes, 0);
        assert!(panel.editor.session.deleted_features.is_empty());
        assert!(!panel.editor.session.can_undo());
        assert!(!panel.editor.session.can_redo());
        assert_eq!(panel.editor.session.features.len(), 2);
        assert!(panel
            .editor
            .session
            .features
            .iter()
            .all(|f| f.state == FeatureSyncState::Unchanged));
        assert_eq!(
            panel.editor.session.features[1].properties.get("id"),
            Some(&json!(2))
        );
    }

    #[test]
    fn resolve_write_back_profile_uses_source_connection_and_db_override() {
        let mut p1 = ConnectionProfile::new_sqlite("PrimaryPG", "");
        p1.engine = DatabaseEngine::Postgres;
        p1.path = None;
        p1.id = "conn_src".into();
        p1.database = Some("default_db".into());
        let mut p2 = ConnectionProfile::new_sqlite("OtherPG", "");
        p2.engine = DatabaseEngine::Postgres;
        p2.path = None;
        p2.id = "conn_other".into();
        p2.database = Some("other_db".into());

        let session = EditLayerSession::from_loaded(
            "roads",
            EditGeometryType::Point,
            "EPSG:4326",
            vec![],
            EditSourceKind::DatabaseTable {
                connection_id: "conn_src".into(),
                schema: "public".into(),
                table: "roads".into(),
                geometry_column: "geom".into(),
                primary_keys: vec!["id".into()],
                srid: Some(4326),
            },
            vec![],
        )
        .unwrap();

        // Even when only p2 is selected elsewhere, write-back resolves conn_src with loaded DB override
        let resolved =
            resolve_write_back_profile(&[p1.clone(), p2.clone()], &session, Some("scoped_gis"))
                .unwrap();
        assert_eq!(resolved.id, "conn_src");
        assert_eq!(resolved.database.as_deref(), Some("scoped_gis"));

        // When source connection is removed from connections list, fail loudly
        let err = resolve_write_back_profile(&[p2], &session, Some("scoped_gis")).unwrap_err();
        assert!(err.contains("conn_src"));
    }

    #[test]
    fn schema_editor_adds_renames_and_removes_fields_with_undo_redo() {
        let mut panel = GisEditorPanelState::default();
        panel
            .editor
            .session
            .add_feature(
                json!({ "type": "Polygon", "coordinates": [[[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 0.0]]] }),
                Some(Map::from_iter([("name".to_string(), json!("parcel_a"))])),
            )
            .unwrap();
        panel.editor.revision += 1;
        panel.sync_schema_draft_from_session(true);
        assert_eq!(panel.schema_draft_fields.len(), 1);
        assert_eq!(panel.schema_draft_fields[0].name, "name");

        // Remove "name", add "code" (Integer) and "label" (String with default)
        panel.schema_draft_fields = vec![
            NewFieldDraft {
                name: "code".into(),
                data_type: FieldDataType::Integer,
                nullable: false,
                default_value: "42".into(),
                width: String::new(),
            },
            NewFieldDraft {
                name: "label".into(),
                data_type: FieldDataType::String,
                nullable: true,
                default_value: "renamed".into(),
                width: "80".into(),
            },
        ];
        panel.apply_field_schema_draft().unwrap();
        assert_eq!(panel.editor.session.fields.len(), 2);
        assert_eq!(panel.editor.session.features[0].properties.get("code"), Some(&json!(42)));
        assert_eq!(
            panel.editor.session.features[0].properties.get("label"),
            Some(&json!("renamed"))
        );
        assert!(!panel.editor.session.features[0].properties.contains_key("name"));

        // Reserved field name is rejected cleanly
        panel.schema_draft_fields.push(NewFieldDraft {
            name: "geom".into(),
            ..NewFieldDraft::default()
        });
        assert!(panel.apply_field_schema_draft().is_err());
        assert!(panel.schema_draft_error.is_some());

        // Undo restores original schema and property value
        assert!(panel.editor.undo());
        assert_eq!(panel.editor.session.fields.len(), 1);
        assert_eq!(panel.editor.session.fields[0].name, "name");
        assert_eq!(
            panel.editor.session.features[0].properties.get("name"),
            Some(&json!("parcel_a"))
        );
    }

    #[test]
    fn normalize_export_output_path_handles_files_and_gdb_dirs() {
        assert_eq!(
            normalize_export_output_path("C:\\out\\roads.shp", ".gpkg", "roads"),
            "C:\\out\\roads.gpkg"
        );
        assert_eq!(
            normalize_export_output_path("C:\\out\\existing.gdb", ".gdb", "roads"),
            "C:\\out\\existing.gdb"
        );
        assert_eq!(
            normalize_export_output_path("C:\\out", ".gdb", "roads"),
            std::path::Path::new("C:\\out")
                .join("roads.gdb")
                .display()
                .to_string()
        );
    }

    #[test]
    fn empty_generic_geometry_db_layer_falls_back_to_point() {
        let loaded = LoadedSpatialLayer {
            source_kind: "database_table".into(),
            engine: DatabaseEngine::Postgres,
            schema: "public".into(),
            table: Some("empty_geom_tbl".into()),
            sql: None,
            geometry_column: "geom".into(),
            available_geometry_columns: vec!["geom".into()],
            geometry_type: "Geometry".into(),
            srid: 4326,
            spatial_type: "geometry".into(),
            primary_keys: vec!["id".into()],
            fields: vec![],
            features: vec![],
            truncated: false,
            omitted_rows: 0,
            warnings: vec![],
        };
        let data = load_db_layer_into_editor_data("c1", loaded).unwrap();
        assert_eq!(data.session.geometry_type, EditGeometryType::Point);
    }

    #[test]
    fn new_layer_resets_schema_draft_even_when_prior_revision_was_one() {
        let mut panel = GisEditorPanelState::default();
        assert_eq!(panel.editor.revision, 1);
        panel.sync_schema_draft_from_session(false);
        assert_eq!(panel.schema_draft_revision, 1);
        assert_eq!(panel.schema_draft_fields.len(), 1);
        assert_eq!(panel.schema_draft_fields[0].name, "name");

        // Mutate draft without applying and set a prior schema validation error
        panel.schema_draft_fields.push(NewFieldDraft {
            name: "stale_col".into(),
            ..NewFieldDraft::default()
        });
        panel.schema_draft_error = Some("stale error".into());
        panel.attr_draft_client_id = Some("old_feat".into());

        let next = GisEditorState::new_empty(
            "fresh_layer",
            EditGeometryType::Point,
            "EPSG:4326",
            vec![
                EditFieldDef {
                    name: "title".into(),
                    data_type: FieldDataType::String,
                    nullable: true,
                    default_value: None,
                    width: Some(64),
                    primary_key: false,
                    auto_generated: false,
                },
                EditFieldDef {
                    name: "priority".into(),
                    data_type: FieldDataType::Integer,
                    nullable: false,
                    default_value: Some(json!(1)),
                    width: None,
                    primary_key: false,
                    auto_generated: false,
                },
            ],
        )
        .unwrap();
        assert_eq!(next.revision, 1);

        panel.apply_new_layer_state(next);
        assert_eq!(panel.schema_draft_revision, 1);
        assert!(panel.schema_draft_error.is_none());
        assert!(panel.attr_draft_client_id.is_none());
        assert_eq!(panel.schema_draft_fields.len(), 2);
        assert_eq!(panel.schema_draft_fields[0].name, "title");
        assert_eq!(panel.schema_draft_fields[1].name, "priority");
    }
}
