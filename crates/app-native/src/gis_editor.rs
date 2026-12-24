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
    antd_alert, antd_button, antd_checkbox, antd_field_label, antd_input, antd_select, AlertKind,
    BtnKind,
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
    pub truncated: bool,
    pub omitted_rows: usize,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone)]
pub enum GisEditorAction {
    None,
    OpenVectorFile,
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
        target_crs: Option<String>,
        target_encoding: Option<String>,
    },
    SaveAsNewDbTable {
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

pub struct GisEditorPanelState {
    pub editor: GisEditorState,
    pub map_state: MapCanvasState,
    pub basemap_name: String,
    pub busy: bool,
    pub busy_label: String,
    pub show_georef_panel: bool,
    pub show_attr_table: bool,

    // New Layer dialog
    pub new_layer_modal_open: bool,
    pub new_layer_name: String,
    pub new_layer_geom_type: EditGeometryType,
    pub new_layer_crs: String,
    pub new_layer_fields: Vec<NewFieldDraft>,
    pub new_layer_error: Option<String>,

    // Load DB Table / SQL dialog
    pub db_load_modal_open: bool,
    pub db_load_mode_sql: bool,
    pub db_load_table: String,
    pub db_load_geom_col: String,
    pub db_load_sql: String,

    // Save as New DB Table dialog
    pub save_new_modal_open: bool,
    pub save_new_schema: String,
    pub save_new_table: String,
    pub save_new_geom_col: String,
    pub save_new_srid: String,
    pub save_new_create_index: bool,
    pub save_new_overwrite: bool,

    // Attribute Inspector draft
    pub attr_draft: BTreeMap<String, String>,
    pub attr_draft_client_id: Option<String>,
    pub attr_table_page: usize,
    pub export_target_crs: String,
    pub export_encoding: String,
}

impl Default for GisEditorPanelState {
    fn default() -> Self {
        Self {
            editor: GisEditorState::new_default(),
            map_state: MapCanvasState::default(),
            basemap_name: "CartoDB 浅色".into(),
            busy: false,
            busy_label: String::new(),
            show_georef_panel: true,
            show_attr_table: true,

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

            db_load_modal_open: false,
            db_load_mode_sql: false,
            db_load_table: String::new(),
            db_load_geom_col: String::new(),
            db_load_sql: "SELECT * FROM ".into(),

            save_new_modal_open: false,
            save_new_schema: String::new(),
            save_new_table: "edited_layer".into(),
            save_new_geom_col: "geom".into(),
            save_new_srid: "4326".into(),
            save_new_create_index: true,
            save_new_overwrite: false,

            attr_draft: BTreeMap::new(),
            attr_draft_client_id: None,
            attr_table_page: 0,
            export_target_crs: String::new(),
            export_encoding: String::new(),
        }
    }
}

impl GisEditorPanelState {
    pub fn apply_loaded_data(&mut self, data: LoadedEditorData) {
        let next = GisEditorState::from_loaded_session(
            data.session,
            data.srid,
            data.spatial_type,
            data.truncated,
            data.omitted_rows,
            data.warnings,
        );
        self.editor.replace_session_keeping_reference(next);
        self.attr_draft.clear();
        self.attr_draft_client_id = None;
        self.attr_table_page = 0;
        self.map_state.invalidate_layer_cache();
        self.busy = false;
        self.busy_label.clear();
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
        self.editor.revision += 1;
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
    warnings: Vec<String>,
) -> Result<LoadedEditorData, String> {
    let inspect = gdal_inspect(&GdalInspectRequest {
        path: gdal_path.to_string(),
        open_options: open_options.clone(),
        gdal_bin: None,
        env: env.clone(),
    })
    .map_err(|e| format!("读取矢量文件失败: {e}"))?;

    let layer = inspect
        .layers
        .iter()
        .find(|l| l.geometry_type.is_some())
        .or_else(|| inspect.layers.first())
        .cloned()
        .ok_or_else(|| "矢量文件中未包含任何图层".to_string())?;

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
        truncated,
        omitted_rows,
        warnings: all_warnings,
    })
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

    let total_w = (ui.available_width() - 16.0).max(520.0);

    // -------------------------------------------------------------------------
    // 1. Primary Editor Toolbar
    // -------------------------------------------------------------------------
    egui::Frame::new()
        .fill(card_bg)
        .stroke(Stroke::new(1.0_f32, border_col))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_width((total_w - 26.0).max(480.0));
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(6.0, 6.0);

                if antd_button(ui, "新建图层", Some(Icon::Plus), BtnKind::Primary, dark).clicked() {
                    state.new_layer_modal_open = true;
                    state.new_layer_error = None;
                }
                if antd_button(ui, "打开矢量", Some(Icon::FolderOpen), BtnKind::Default, dark).clicked() {
                    action = GisEditorAction::OpenVectorFile;
                }
                let db_enabled = active_profile.is_some();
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

                ui.separator();

                let tool_modes = [
                    EditorToolMode::Select,
                    EditorToolMode::Pan,
                    EditorToolMode::Draw,
                    EditorToolMode::EditVertices,
                    EditorToolMode::AdjustEdge,
                    EditorToolMode::PickGcp,
                ];
                for mode in tool_modes {
                    let active = state.editor.tool_mode == mode;
                    let kind = if active { BtnKind::Primary } else { BtnKind::Default };
                    if antd_button(ui, mode.label(), None, kind, dark).clicked() {
                        state.editor.tool_mode = mode;
                        if mode != EditorToolMode::Draw {
                            state.editor.cancel_sketch();
                        }
                    }
                }

                if state.editor.tool_mode == EditorToolMode::Draw
                    && !state.editor.sketch_points.is_empty()
                {
                    if antd_button(ui, "完成绘制", Some(Icon::Check), BtnKind::Primary, dark).clicked()
                    {
                        if let Err(e) = state.editor.finish_sketch() {
                            action = GisEditorAction::Toast(true, e);
                        }
                    }
                    if antd_button(ui, "撤销点", None, BtnKind::Default, dark).clicked() {
                        state.editor.pop_sketch_point();
                    }
                    if antd_button(ui, "取消", Some(Icon::X), BtnKind::Default, dark).clicked() {
                        state.editor.cancel_sketch();
                    }
                }

                ui.separator();

                if ui
                    .add_enabled_ui(state.editor.session.can_undo(), |ui| {
                        antd_button(ui, "撤销", None, BtnKind::Default, dark)
                    })
                    .inner
                    .clicked()
                {
                    state.editor.undo();
                    state.attr_draft_client_id = None;
                }
                if ui
                    .add_enabled_ui(state.editor.session.can_redo(), |ui| {
                        antd_button(ui, "重做", None, BtnKind::Default, dark)
                    })
                    .inner
                    .clicked()
                {
                    state.editor.redo();
                    state.attr_draft_client_id = None;
                }
                if ui
                    .add_enabled_ui(state.editor.selected_feature_idx.is_some(), |ui| {
                        antd_button(ui, "删除要素", Some(Icon::Trash), BtnKind::Danger, dark)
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

                ui.separator();

                let diff = state.editor.session.diff_summary();
                ui.label(
                    RichText::new(format!(
                        "图层: {} ({:?} · {}) | 要素: {} | 变更: +{} ~{} -{}",
                        state.editor.session.layer_name,
                        state.editor.session.geometry_type,
                        state.editor.session.crs,
                        state.editor.session.features.len(),
                        diff.inserted_count,
                        diff.updated_count,
                        diff.deleted_count
                    ))
                    .size(11.0)
                    .color(muted),
                );

                ui.separator();

                if ui
                    .add_enabled_ui(!state.busy, |ui| {
                        antd_button(ui, "导出文件", Some(Icon::Download), BtnKind::Default, dark)
                    })
                    .inner
                    .clicked()
                {
                    if let Some(p) = rfd::FileDialog::new()
                        .add_filter("GeoPackage", &["gpkg"])
                        .add_filter("GeoJSON", &["geojson", "json"])
                        .add_filter("Shapefile", &["shp"])
                        .add_filter("FlatGeobuf", &["fgb"])
                        .add_filter("KML", &["kml"])
                        .add_filter("MapInfo", &["tab", "mif"])
                        .add_filter("SQLite", &["sqlite"])
                        .add_filter("GML / GPX", &["gml", "gpx"])
                        .add_filter("GeoParquet / GeoArrow", &["parquet", "arrow"])
                        .add_filter("GeoJSONSeq / JSON-FG", &["geojsonl", "jsonfg"])
                        .set_file_name(format!("{}.gpkg", state.editor.session.layer_name))
                        .save_file()
                    {
                        action = GisEditorAction::ExportVectorFile {
                            output_path: p.display().to_string(),
                            target_crs: (!state.export_target_crs.trim().is_empty())
                                .then(|| state.export_target_crs.trim().to_string()),
                            target_encoding: (!state.export_encoding.trim().is_empty())
                                .then(|| state.export_encoding.trim().to_string()),
                        };
                    }
                }

                if ui
                    .add_enabled_ui(db_enabled && !state.busy, |ui| {
                        antd_button(ui, "另存为新表", Some(Icon::Save), BtnKind::Default, dark)
                    })
                    .inner
                    .on_disabled_hover_text("请先选择数据库连接")
                    .clicked()
                {
                    if state.save_new_schema.is_empty() {
                        state.save_new_schema = active_schema.to_string();
                    }
                    state.save_new_table = format!("{}_copy", state.editor.session.layer_name);
                    state.save_new_srid = state.editor.srid.to_string();
                    state.save_new_modal_open = true;
                }

                let (can_wb, wb_reason) = state.editor.session.can_write_back();
                let wb_enabled = db_enabled && can_wb && diff.total_changes > 0 && !state.busy;
                let wb_resp = ui
                    .add_enabled_ui(wb_enabled, |ui| {
                        antd_button(ui, "写回原表", Some(Icon::Upload), BtnKind::Primary, dark)
                    })
                    .inner;
                if let Some(reason) = wb_reason {
                    wb_resp.on_disabled_hover_text(reason);
                } else if diff.total_changes == 0 {
                    wb_resp.on_disabled_hover_text("当前无未保存变更");
                } else if wb_resp.clicked() {
                    action = GisEditorAction::WriteBackDb;
                }
            });

            ui.add_space(6.0);
            // -----------------------------------------------------------------
            // 2. Snapping & View Bar
            // -----------------------------------------------------------------
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 4.0);
                antd_checkbox(ui, &mut state.editor.snap_config.enabled, "启用捕捉", dark);
                ui.add_enabled_ui(state.editor.snap_config.enabled, |ui| {
                    ui.horizontal(|ui| {
                        antd_checkbox(ui, &mut state.editor.snap_config.endpoint, "端点", dark);
                        antd_checkbox(ui, &mut state.editor.snap_config.vertex, "顶点", dark);
                        antd_checkbox(ui, &mut state.editor.snap_config.edge, "边", dark);
                        ui.label(RichText::new("容差(px)").size(11.5).color(muted));
                        let mut tol = state.editor.snap_config.tolerance_px as f32;
                        if ui
                            .add(egui::DragValue::new(&mut tol).range(1.0..=100.0).speed(0.5))
                            .changed()
                        {
                            state.editor.snap_config.tolerance_px = tol as f64;
                        }
                    });
                });

                ui.separator();

                ui.label(RichText::new("底图").size(11.5).color(muted));
                let cur_bm = state.basemap_name.clone();
                antd_select(ui, "gis_ed_basemap_sel", &cur_bm, 130.0, dark, |ui| {
                    if ui.selectable_label(cur_bm == "无底图", "无底图").clicked() {
                        state.basemap_name = "无底图".into();
                    }
                    for (bname, _, _) in basemap_options {
                        if ui.selectable_label(&cur_bm == bname, bname).clicked() {
                            state.basemap_name = bname.clone();
                        }
                    }
                });

                if antd_button(ui, "缩放至图层", None, BtnKind::Default, dark).clicked() {
                    state.editor.request_zoom_to_layer();
                }
                if ui
                    .add_enabled_ui(state.editor.georef_solution.is_some(), |ui| {
                        antd_button(ui, "缩放至参考图", None, BtnKind::Default, dark)
                    })
                    .inner
                    .clicked()
                {
                    state.editor.request_zoom_to_reference();
                }

                ui.separator();
                ui.label(RichText::new("坐标系").size(11.5).color(muted));
                let cur_crs = state.editor.session.crs.clone();
                antd_select(ui, "gis_ed_crs_sel", &cur_crs, 118.0, dark, |ui| {
                    for preset in ["EPSG:4326", "EPSG:3857", "EPSG:4490", "EPSG:32650"] {
                        if ui.selectable_label(cur_crs == preset, preset).clicked() {
                            state.editor.set_crs(preset);
                            state.map_state.invalidate_layer_cache();
                        }
                    }
                });

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    antd_checkbox(ui, &mut state.show_attr_table, "属性表/检查", dark);
                    antd_checkbox(ui, &mut state.show_georef_panel, "参考图配准", dark);
                    if state.busy {
                        ui.spinner();
                        ui.label(RichText::new(&state.busy_label).size(11.0).color(accent));
                    }
                });
            });
        });

    // -------------------------------------------------------------------------
    // Non-blocking Banners (CRS warning, Truncation warning, Last Error)
    // -------------------------------------------------------------------------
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
    // 3. Main Canvas + Georeferencing Side Panel
    // -------------------------------------------------------------------------
    let georef_panel_w = if state.show_georef_panel { 360.0_f32 } else { 0.0_f32 };
    let canvas_w = if state.show_georef_panel {
        (total_w - georef_panel_w - 16.0).max(320.0)
    } else {
        total_w
    };
    let canvas_h = if state.show_attr_table { 360.0_f32 } else { 540.0_f32 };

    // Apply pending viewport fit BEFORE rendering frame
    if let Some(bounds) = state.editor.pending_viewport_fit.take() {
        state.map_state.fit_bounds(bounds, vec2(canvas_w, canvas_h));
    }

    // Build single active MapLayer from EditLayerSession
    let active_geoms: Vec<Value> = state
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
        .collect();
    let active_props: Vec<Map<String, Value>> = state
        .editor
        .session
        .features
        .iter()
        .map(|f| f.properties.clone())
        .collect();
    let layers = vec![MapLayer {
        name: state.editor.session.layer_name.clone(),
        geometries: active_geoms,
        properties: active_props,
        feature_colors: Vec::new(),
        heatmap: false,
        color: state.editor.active_color,
        visible: true,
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
        ui.vertical(|ui| {
            ui.set_width(canvas_w);
            let show_vertices = matches!(
                state.editor.tool_mode,
                EditorToolMode::EditVertices | EditorToolMode::AdjustEdge
            );
            let show_midpoints = state.editor.tool_mode == EditorToolMode::EditVertices;
            let allow_left_drag_pan = matches!(
                state.editor.tool_mode,
                EditorToolMode::Pan | EditorToolMode::Select
            );
            let drag_captured = state.editor.drag_state.is_some();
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
                selected_feature_idx: editor_imm.selected_feature_idx,
                selected_vertex: editor_imm.selected_vertex,
                show_vertices,
                show_midpoints,
                sketch_points: &editor_imm.sketch_points,
                is_polygon: editor_imm.is_polygon_mode(),
                drag_preview_geometry: drag_preview,
                gcps: &editor_imm.gcps,
                last_snap: editor_imm.last_snap.as_ref(),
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

            // Process canvas events
            if let Some(w) = events.hover_world {
                state.editor.on_canvas_hover(w, events.scale_px_per_world);
            }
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

            // Keyboard shortcuts when no text field owns focus
            if !ctx.wants_keyboard_input() {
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
                        let _ = state.editor.delete_selected_feature();
                    }
                }
            }
        });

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
                    ui.set_width((georef_panel_w - 26.0).max(260.0));
                    ui.set_min_height((canvas_h - 24.0).max(220.0));

                    ui.horizontal(|ui| {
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
                    });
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
                        ui.label(
                            RichText::new("尚未加载参考图。支持 PNG / JPEG / BMP / WebP / GeoTIFF。")
                                .size(11.0)
                                .color(muted),
                        );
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

                    // GCP Table
                    let mut remove_id: Option<String> = None;
                    let mut gcp_changed = false;
                    ScrollArea::vertical()
                        .id_salt("gis_ed_gcp_scroll")
                        .max_height(130.0)
                        .show(ui, |ui| {
                            egui::Grid::new("gis_ed_gcp_grid")
                                .striped(true)
                                .spacing([6.0, 4.0])
                                .show(ui, |ui| {
                                    ui.label(RichText::new("启用").size(10.5).strong().color(muted));
                                    ui.label(RichText::new("ID").size(10.5).strong().color(muted));
                                    ui.label(RichText::new("像素").size(10.5).strong().color(muted));
                                    ui.label(RichText::new("地理坐标").size(10.5).strong().color(muted));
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
                                            .selectable_label(is_act, RichText::new(&gcp.id).size(10.5))
                                            .clicked()
                                        {
                                            state.editor.active_gcp_id = if is_act {
                                                None
                                            } else {
                                                Some(gcp.id.clone())
                                            };
                                        }
                                        ui.label(
                                            RichText::new(format!("{:.0},{:.0}", gcp.pixel_x, gcp.pixel_y))
                                                .size(10.5)
                                                .color(fg),
                                        );
                                        ui.label(
                                            RichText::new(format!("{:.4},{:.4}", gcp.map_x, gcp.map_y))
                                                .size(10.5)
                                                .color(fg),
                                        );
                                        let err_txt = residuals
                                            .iter()
                                            .find(|r| r.id == gcp.id)
                                            .map(|r| format!("{:.4}", r.error_dist))
                                            .unwrap_or_else(|| "—".into());
                                        ui.label(RichText::new(err_txt).size(10.5).color(muted));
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
        }
    });

    // -------------------------------------------------------------------------
    // 4. Attribute Table & Selected Feature Inspector + Geometry Validity
    // -------------------------------------------------------------------------
    if state.show_attr_table {
        ui.add_space(10.0);
        let left_w = ((total_w - 28.0) * 0.56).max(260.0);
        let right_w = ((total_w - 28.0) * 0.44).max(240.0);

        ui.horizontal_top(|ui| {
            // Left: Attribute Table
            egui::Frame::new()
                .fill(card_bg)
                .stroke(Stroke::new(1.0_f32, border_col))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::same(12))
                .show(ui, |ui| {
                    ui.set_width((left_w - 26.0).max(220.0));
                    let total_rows = state.editor.session.features.len();
                    let page_size = 50usize;
                    let total_pages = total_rows.div_ceil(page_size).max(1);
                    if state.attr_table_page >= total_pages {
                        state.attr_table_page = total_pages - 1;
                    }
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(format!("属性表 ({total_rows})")).strong().size(12.5).color(fg));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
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
                    });
                    ui.add_space(6.0);

                    let mut clicked_feat: Option<usize> = None;
                    let start = state.attr_table_page * page_size;
                    ScrollArea::both()
                        .id_salt("gis_ed_attr_table_scroll")
                        .max_height(180.0)
                        .min_scrolled_height(150.0)
                        .show(ui, |ui| {
                            egui::Grid::new("gis_ed_attr_table_grid")
                                .striped(true)
                                .spacing([12.0, 4.0])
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
                            state.map_state.fit_geometry(geom, vec2(canvas_w, canvas_h));
                        }
                    }
                });

            ui.add_space(10.0);

            // Right: Selected Feature Inspector & Geometry Validity
            egui::Frame::new()
                .fill(card_bg)
                .stroke(Stroke::new(1.0_f32, border_col))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::same(12))
                .show(ui, |ui| {
                    ui.set_width((right_w - 26.0).max(200.0));
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("要素属性检查与几何有效性").strong().size(12.5).color(fg));
                    });
                    ui.add_space(6.0);

                    if let Some(sel_idx) = state.editor.selected_feature_idx {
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
                    } else {
                        ui.label(
                            RichText::new("请在地图或左侧属性表中点击选择一个要素以查看或修改属性。")
                                .size(11.0)
                                .color(muted),
                        );
                    }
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
                                state.editor.replace_session_keeping_reference(next);
                                state.attr_draft.clear();
                                state.attr_draft_client_id = None;
                                state.map_state.invalidate_layer_cache();
                                state.new_layer_modal_open = false;
                                state.new_layer_error = None;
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
        let is_sqlite = active_profile.is_some_and(|p| p.engine == DatabaseEngine::Sqlite);
        egui::Window::new("另存为新空间表")
            .open(&mut open)
            .collapsible(false)
            .default_width(420.0)
            .show(ctx, |ui| {
                if !is_sqlite {
                    antd_field_label(ui, "目标 Schema", false, dark);
                    antd_input(ui, &mut state.save_new_schema, active_schema, 260.0, false, dark);
                    ui.add_space(6.0);
                }
                antd_field_label(ui, "目标表名", true, dark);
                antd_input(ui, &mut state.save_new_table, "new_spatial_table", 260.0, false, dark);
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        antd_field_label(ui, "几何列名", true, dark);
                        antd_input(ui, &mut state.save_new_geom_col, "geom", 160.0, false, dark);
                    });
                    ui.add_space(10.0);
                    ui.vertical(|ui| {
                        antd_field_label(ui, "SRID", false, dark);
                        antd_input(ui, &mut state.save_new_srid, "4326", 100.0, false, dark);
                    });
                });
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    antd_checkbox(ui, &mut state.save_new_create_index, "创建空间索引", dark);
                    antd_checkbox(ui, &mut state.save_new_overwrite, "覆盖同名表", dark);
                });
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if antd_button(ui, "确认写入新表", Some(Icon::Save), BtnKind::Primary, dark)
                        .clicked()
                    {
                        if !state.save_new_table.trim().is_empty() {
                            let srid = state.save_new_srid.trim().parse::<i32>().unwrap_or(4326);
                            action = GisEditorAction::SaveAsNewDbTable {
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
            vec![EditFeature {
                client_id: "f_1".into(),
                fid: None,
                primary_key_values: Some(pks),
                geometry: Some(json!({ "type": "LineString", "coordinates": [[0.0, 0.0], [1.0, 1.0]] })),
                properties: props,
                state: FeatureSyncState::Unchanged,
            }],
        )
        .unwrap();

        panel.apply_loaded_data(LoadedEditorData {
            session,
            srid: Some(4326),
            spatial_type: Some("geometry".into()),
            truncated: false,
            omitted_rows: 0,
            warnings: Vec::new(),
        });

        // Insert 1 feature + update 1 feature -> build write-back request
        panel
            .editor
            .session
            .add_feature(
                json!({ "type": "LineString", "coordinates": [[2.0, 2.0], [3.0, 3.0]] }),
                None,
            )
            .unwrap();
        panel.editor.session.move_vertex(0, 0, 1, [1.5, 1.5]).unwrap();

        let wb_req = panel.build_write_back_request().unwrap();
        assert_eq!(wb_req.inserts.len(), 1);
        assert_eq!(wb_req.updates.len(), 1);
        assert_eq!(wb_req.deletes.len(), 0);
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
            deleted: 0,
            refreshed_primary_keys: vec![db_core::spatial_edit::RefreshedPrimaryKey {
                client_id: panel.editor.session.features[1].client_id.clone(),
                primary_key_values: new_pks,
            }],
        });
        assert_eq!(panel.editor.session.diff_summary().total_changes, 0);
        assert_eq!(
            panel.editor.session.features[1].properties.get("id"),
            Some(&json!(2))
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
}
