//! Shared vector layer editing kernel: schema validation, undo/redo diff state,
//! geometry operations (add/move/delete/vertex/edge), structural & GEOS validity,
//! deterministic GeoJSON serialization, and OGR vector file export.

use std::collections::HashSet;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::gdal_ffi::{gdal_vector_translate, GdalVectorTranslateRequest};
use crate::geos_ffi::{geos, GeosCtx};
use crate::wkb::{geojson_geometry_to_wkb, parse_wkb_bytes};
use crate::{GisCoreError, Result};

const MAX_UNDO_STEPS: usize = 200;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "PascalCase")]
pub enum EditGeometryType {
    Point,
    LineString,
    Polygon,
    MultiPoint,
    MultiLineString,
    MultiPolygon,
}

impl EditGeometryType {
    pub fn as_ogr_nlt(self) -> &'static str {
        match self {
            EditGeometryType::Point => "POINT",
            EditGeometryType::LineString => "LINESTRING",
            EditGeometryType::Polygon => "POLYGON",
            EditGeometryType::MultiPoint => "MULTIPOINT",
            EditGeometryType::MultiLineString => "MULTILINESTRING",
            EditGeometryType::MultiPolygon => "MULTIPOLYGON",
        }
    }

    pub fn is_compatible_geojson_type(self, geojson_type: &str) -> bool {
        match self {
            EditGeometryType::Point | EditGeometryType::MultiPoint => {
                matches!(geojson_type, "Point" | "MultiPoint")
            }
            EditGeometryType::LineString | EditGeometryType::MultiLineString => {
                matches!(geojson_type, "LineString" | "MultiLineString")
            }
            EditGeometryType::Polygon | EditGeometryType::MultiPolygon => {
                matches!(geojson_type, "Polygon" | "MultiPolygon")
            }
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "PascalCase")]
pub enum FieldDataType {
    String,
    Integer,
    Integer64,
    Real,
    Boolean,
    Date,
    DateTime,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct EditFieldDef {
    pub name: String,
    pub data_type: FieldDataType,
    #[serde(default = "default_true")]
    pub nullable: bool,
    #[serde(default)]
    pub default_value: Option<Value>,
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub primary_key: bool,
    #[serde(default)]
    pub auto_generated: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum FeatureSyncState {
    Unchanged,
    Inserted,
    Updated,
    Deleted,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct EditFeature {
    pub client_id: String,
    #[serde(default)]
    pub fid: Option<i64>,
    #[serde(default)]
    pub primary_key_values: Option<Map<String, Value>>,
    #[serde(default)]
    pub geometry: Option<Value>,
    #[serde(default)]
    pub properties: Map<String, Value>,
    pub state: FeatureSyncState,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum EditSourceKind {
    NewLayer,
    VectorFile {
        path: String,
        layer_name: String,
        driver: String,
        #[serde(default)]
        encoding: Option<String>,
    },
    DatabaseTable {
        connection_id: String,
        schema: String,
        table: String,
        geometry_column: String,
        primary_keys: Vec<String>,
        #[serde(default)]
        srid: Option<i32>,
    },
    DatabaseQuery {
        connection_id: String,
        sql: String,
        geometry_column: String,
        #[serde(default)]
        srid: Option<i32>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum UndoCommand {
    AddFeature {
        index: usize,
        feature: EditFeature,
    },
    DeleteFeature {
        index: usize,
        feature: EditFeature,
        was_tombstoned: bool,
    },
    ReplaceFeature {
        index: usize,
        before: EditFeature,
        after: EditFeature,
    },
    ReplaceSchema {
        before_fields: Vec<EditFieldDef>,
        after_fields: Vec<EditFieldDef>,
        before_features: Vec<EditFeature>,
        after_features: Vec<EditFeature>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EditLayerSession {
    pub layer_name: String,
    pub geometry_type: EditGeometryType,
    pub crs: String,
    pub fields: Vec<EditFieldDef>,
    pub source: EditSourceKind,
    pub features: Vec<EditFeature>,
    #[serde(default)]
    pub deleted_features: Vec<EditFeature>,
    #[serde(default)]
    next_client_seq: u64,
    #[serde(default)]
    undo_stack: Vec<UndoCommand>,
    #[serde(default)]
    redo_stack: Vec<UndoCommand>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct EditLayerDiffSummary {
    pub inserted_count: usize,
    pub updated_count: usize,
    pub deleted_count: usize,
    pub total_changes: usize,
}

pub fn validate_field_schema(fields: &[EditFieldDef]) -> Result<()> {
    let mut seen = HashSet::new();
    for field in fields {
        let trimmed = field.name.trim();
        if trimmed.is_empty() {
            return Err(GisCoreError::InvalidArgument(
                "属性字段名称不能为空".into(),
            ));
        }
        let lower = trimmed.to_ascii_lowercase();
        if lower == "geom" || lower == "geometry" {
            return Err(GisCoreError::InvalidArgument(format!(
                "属性字段名称 \"{trimmed}\" 与保留几何列名冲突"
            )));
        }
        if !seen.insert(lower) {
            return Err(GisCoreError::InvalidArgument(format!(
                "属性字段名称 \"{trimmed}\" 重复（不区分大小写）"
            )));
        }
    }
    Ok(())
}

pub fn coerce_value_for_field(val: &Value, field: &EditFieldDef) -> Value {
    if val.is_null() {
        return Value::Null;
    }
    match field.data_type {
        FieldDataType::String | FieldDataType::Date | FieldDataType::DateTime => match val {
            Value::String(s) => Value::String(s.clone()),
            Value::Number(n) => Value::String(n.to_string()),
            Value::Bool(b) => Value::String(if *b { "true" } else { "false" }.to_string()),
            other => Value::String(other.to_string()),
        },
        FieldDataType::Integer => match val {
            Value::Number(n) => n
                .as_i64()
                .map(|i| Value::Number((i.clamp(i32::MIN as i64, i32::MAX as i64)).into()))
                .or_else(|| {
                    n.as_f64().filter(|f| f.is_finite()).map(|f| {
                        Value::Number(((f.trunc() as i64).clamp(i32::MIN as i64, i32::MAX as i64)).into())
                    })
                })
                .unwrap_or(Value::Null),
            Value::String(s) => s
                .trim()
                .parse::<i32>()
                .map(|i| Value::Number(i.into()))
                .unwrap_or(Value::Null),
            Value::Bool(b) => Value::Number((if *b { 1 } else { 0 }).into()),
            _ => Value::Null,
        },
        FieldDataType::Integer64 => match val {
            Value::Number(n) => n
                .as_i64()
                .map(|i| Value::Number(i.into()))
                .or_else(|| {
                    n.as_f64()
                        .filter(|f| f.is_finite())
                        .map(|f| Value::Number((f.trunc() as i64).into()))
                })
                .unwrap_or(Value::Null),
            Value::String(s) => s
                .trim()
                .parse::<i64>()
                .map(|i| Value::Number(i.into()))
                .unwrap_or(Value::Null),
            Value::Bool(b) => Value::Number((if *b { 1 } else { 0 }).into()),
            _ => Value::Null,
        },
        FieldDataType::Real => match val {
            Value::Number(n) => n
                .as_f64()
                .filter(|f| f.is_finite())
                .and_then(serde_json::Number::from_f64)
                .map(Value::Number)
                .unwrap_or(Value::Null),
            Value::String(s) => s
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|f| f.is_finite())
                .and_then(serde_json::Number::from_f64)
                .map(Value::Number)
                .unwrap_or(Value::Null),
            Value::Bool(b) => Value::Number(if *b { 1 } else { 0 }.into()),
            _ => Value::Null,
        },
        FieldDataType::Boolean => match val {
            Value::Bool(b) => Value::Bool(*b),
            Value::Number(n) => Value::Bool(n.as_f64().unwrap_or(0.0) != 0.0),
            Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
                "true" | "1" | "yes" | "t" => Value::Bool(true),
                "false" | "0" | "no" | "f" => Value::Bool(false),
                _ => Value::Null,
            },
            _ => Value::Null,
        },
    }
}

fn is_non_literal_default_expression(raw: &str, data_type: FieldDataType) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "current_timestamp"
            | "current_date"
            | "current_time"
            | "localtime"
            | "localtimestamp"
            | "current_user"
            | "session_user"
            | "user"
            | "sysdate"
            | "systimestamp"
            | "null"
    ) || (lower.starts_with('(') && lower.ends_with(')'))
        || lower.contains("::")
        || (lower.ends_with(')') && lower.contains('('))
    {
        return true;
    }
    match data_type {
        FieldDataType::Date => {
            // Expect YYYY-MM-DD
            let b = trimmed.as_bytes();
            !(b.len() == 10
                && b[0..4].iter().all(|c| c.is_ascii_digit())
                && b[4] == b'-'
                && b[5..7].iter().all(|c| c.is_ascii_digit())
                && b[7] == b'-'
                && b[8..10].iter().all(|c| c.is_ascii_digit()))
        }
        FieldDataType::DateTime => {
            let b = trimmed.as_bytes();
            !(b.len() >= 16
                && b[0..4].iter().all(|c| c.is_ascii_digit())
                && b[4] == b'-'
                && b[5..7].iter().all(|c| c.is_ascii_digit())
                && b[7] == b'-'
                && b[8..10].iter().all(|c| c.is_ascii_digit())
                && (b[10] == b'T' || b[10] == b't' || b[10] == b' ')
                && b[11..13].iter().all(|c| c.is_ascii_digit())
                && b[13] == b':'
                && b[14..16].iter().all(|c| c.is_ascii_digit()))
        }
        _ => false,
    }
}

fn default_value_for_field(field: &EditFieldDef) -> Value {
    if let Some(ref dv) = field.default_value {
        if !dv.is_null() {
            let skip = dv
                .as_str()
                .map(|s| is_non_literal_default_expression(s, field.data_type))
                .unwrap_or(false);
            if !skip {
                let coerced = coerce_value_for_field(dv, field);
                if !coerced.is_null() {
                    return coerced;
                }
            }
        }
    }
    if field.nullable || field.auto_generated {
        return Value::Null;
    }
    match field.data_type {
        FieldDataType::String => Value::String(String::new()),
        FieldDataType::Integer | FieldDataType::Integer64 => Value::Number(0.into()),
        FieldDataType::Real => json!(0.0),
        FieldDataType::Boolean => Value::Bool(false),
        FieldDataType::Date => Value::String("1970-01-01".into()),
        FieldDataType::DateTime => Value::String("1970-01-01T00:00:00Z".into()),
    }
}

impl EditLayerSession {
    pub fn new_layer(
        layer_name: impl Into<String>,
        geometry_type: EditGeometryType,
        crs: impl Into<String>,
        fields: Vec<EditFieldDef>,
    ) -> Result<Self> {
        let name = layer_name.into();
        if name.trim().is_empty() {
            return Err(GisCoreError::InvalidArgument("图层名称不能为空".into()));
        }
        validate_field_schema(&fields)?;
        let crs_str = crs.into();
        Ok(Self {
            layer_name: name.trim().to_string(),
            geometry_type,
            crs: if crs_str.trim().is_empty() {
                "EPSG:4326".to_string()
            } else {
                crs_str.trim().to_string()
            },
            fields,
            source: EditSourceKind::NewLayer,
            features: Vec::new(),
            deleted_features: Vec::new(),
            next_client_seq: 1,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
        })
    }

    pub fn from_loaded(
        layer_name: impl Into<String>,
        geometry_type: EditGeometryType,
        crs: impl Into<String>,
        fields: Vec<EditFieldDef>,
        source: EditSourceKind,
        features: Vec<EditFeature>,
    ) -> Result<Self> {
        let name = layer_name.into();
        if name.trim().is_empty() {
            return Err(GisCoreError::InvalidArgument("图层名称不能为空".into()));
        }
        validate_field_schema(&fields)?;
        let next_client_seq = (features.len() as u64) + 1;
        let crs_str = crs.into();
        Ok(Self {
            layer_name: name.trim().to_string(),
            geometry_type,
            crs: if crs_str.trim().is_empty() {
                "EPSG:4326".to_string()
            } else {
                crs_str.trim().to_string()
            },
            fields,
            source,
            features,
            deleted_features: Vec::new(),
            next_client_seq,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
        })
    }

    pub fn can_write_back(&self) -> (bool, Option<String>) {
        match &self.source {
            EditSourceKind::DatabaseTable {
                primary_keys,
                geometry_column,
                ..
            } => {
                if primary_keys.is_empty() {
                    (
                        false,
                        Some("当前数据库表缺少主键，无法写回原表；请使用「另存为新表」或「导出矢量文件」".into()),
                    )
                } else if geometry_column.trim().is_empty() {
                    (
                        false,
                        Some("未能识别原表几何列名，无法写回原表；请使用「另存为新表」".into()),
                    )
                } else {
                    (true, None)
                }
            }
            EditSourceKind::NewLayer => (
                false,
                Some("新建图层无对应原表，请使用「另存为新表」或「导出矢量文件」".into()),
            ),
            EditSourceKind::VectorFile { .. } => (
                false,
                Some("矢量文件来源不支持直接写回数据库原表，请使用「另存为新表」或「导出矢量文件」".into()),
            ),
            EditSourceKind::DatabaseQuery { .. } => (
                false,
                Some("SQL 查询结果集无单一可写回基表，请使用「另存为新表」或「导出矢量文件」".into()),
            ),
        }
    }

    pub fn diff_summary(&self) -> EditLayerDiffSummary {
        let mut inserted_count = 0usize;
        let mut updated_count = 0usize;
        for f in &self.features {
            match f.state {
                FeatureSyncState::Inserted => inserted_count += 1,
                FeatureSyncState::Updated => updated_count += 1,
                FeatureSyncState::Unchanged | FeatureSyncState::Deleted => {}
            }
        }
        let deleted_count = self.deleted_features.len();
        EditLayerDiffSummary {
            inserted_count,
            updated_count,
            deleted_count,
            total_changes: inserted_count + updated_count + deleted_count,
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    pub fn clear_history(&mut self) {
        self.undo_stack.clear();
        self.redo_stack.clear();
    }

    fn push_undo(&mut self, cmd: UndoCommand) {
        if self.undo_stack.len() >= MAX_UNDO_STEPS {
            self.undo_stack.remove(0);
        }
        self.undo_stack.push(cmd);
        self.redo_stack.clear();
    }

    pub fn undo(&mut self) -> bool {
        let Some(cmd) = self.undo_stack.pop() else {
            return false;
        };
        match &cmd {
            UndoCommand::AddFeature { index, .. } => {
                if *index < self.features.len() {
                    self.features.remove(*index);
                }
            }
            UndoCommand::DeleteFeature {
                index,
                feature,
                was_tombstoned,
            } => {
                if *was_tombstoned {
                    if let Some(pos) = self
                        .deleted_features
                        .iter()
                        .rposition(|f| f.client_id == feature.client_id)
                    {
                        self.deleted_features.remove(pos);
                    }
                }
                let insert_at = (*index).min(self.features.len());
                self.features.insert(insert_at, feature.clone());
            }
            UndoCommand::ReplaceFeature { index, before, .. } => {
                if let Some(slot) = self.features.get_mut(*index) {
                    *slot = before.clone();
                }
            }
            UndoCommand::ReplaceSchema {
                before_fields,
                before_features,
                ..
            } => {
                self.fields = before_fields.clone();
                self.features = before_features.clone();
            }
        }
        self.redo_stack.push(cmd);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(cmd) = self.redo_stack.pop() else {
            return false;
        };
        match &cmd {
            UndoCommand::AddFeature { index, feature } => {
                let insert_at = (*index).min(self.features.len());
                self.features.insert(insert_at, feature.clone());
            }
            UndoCommand::DeleteFeature {
                index,
                feature,
                was_tombstoned,
            } => {
                if *index < self.features.len() {
                    let removed = self.features.remove(*index);
                    if *was_tombstoned {
                        let mut tomb = removed;
                        tomb.state = FeatureSyncState::Deleted;
                        self.deleted_features.push(tomb);
                    }
                } else if *was_tombstoned {
                    let mut tomb = feature.clone();
                    tomb.state = FeatureSyncState::Deleted;
                    self.deleted_features.push(tomb);
                }
            }
            UndoCommand::ReplaceFeature { index, after, .. } => {
                if let Some(slot) = self.features.get_mut(*index) {
                    *slot = after.clone();
                }
            }
            UndoCommand::ReplaceSchema {
                after_fields,
                after_features,
                ..
            } => {
                self.fields = after_fields.clone();
                self.features = after_features.clone();
            }
        }
        self.undo_stack.push(cmd);
        true
    }

    fn alloc_client_id(&mut self) -> String {
        let id = format!("f_{}", self.next_client_seq);
        self.next_client_seq += 1;
        id
    }

    pub fn add_feature(
        &mut self,
        geometry: Value,
        properties: Option<Map<String, Value>>,
    ) -> Result<usize> {
        let validation = validate_edit_geometry(&geometry, Some(self.geometry_type));
        if !validation.valid {
            return Err(GisCoreError::InvalidArgument(format!(
                "新建几何无效: {}",
                validation.reasons.join("; ")
            )));
        }

        let mut props = Map::new();
        let supplied = properties.unwrap_or_default();
        for field in &self.fields {
            let val = match supplied.get(&field.name) {
                Some(v) if !v.is_null() => coerce_value_for_field(v, field),
                _ => default_value_for_field(field),
            };
            props.insert(field.name.clone(), val);
        }

        let feature = EditFeature {
            client_id: self.alloc_client_id(),
            fid: None,
            primary_key_values: None,
            geometry: Some(geometry),
            properties: props,
            state: FeatureSyncState::Inserted,
        };
        let idx = self.features.len();
        self.features.push(feature.clone());
        self.push_undo(UndoCommand::AddFeature {
            index: idx,
            feature,
        });
        Ok(idx)
    }

    pub fn delete_feature(&mut self, feature_index: usize) -> Result<()> {
        if feature_index >= self.features.len() {
            return Err(GisCoreError::InvalidArgument(format!(
                "要素索引 {feature_index} 超出范围"
            )));
        }
        let original = self.features.remove(feature_index);
        let was_tombstoned = original.state != FeatureSyncState::Inserted;
        if was_tombstoned {
            let mut tomb = original.clone();
            tomb.state = FeatureSyncState::Deleted;
            self.deleted_features.push(tomb);
        }
        self.push_undo(UndoCommand::DeleteFeature {
            index: feature_index,
            feature: original,
            was_tombstoned,
        });
        Ok(())
    }

    fn apply_feature_mutation(
        &mut self,
        feature_index: usize,
        mut next_geom: Option<Value>,
        next_props: Option<Map<String, Value>>,
    ) -> Result<()> {
        if feature_index >= self.features.len() {
            return Err(GisCoreError::InvalidArgument(format!(
                "要素索引 {feature_index} 超出范围"
            )));
        }
        if let Some(ref g) = next_geom {
            let validation = validate_edit_geometry(g, Some(self.geometry_type));
            if !validation.valid {
                return Err(GisCoreError::InvalidArgument(format!(
                    "编辑后几何无效: {}",
                    validation.reasons.join("; ")
                )));
            }
        }
        let before = self.features[feature_index].clone();
        let mut after = before.clone();
        if let Some(g) = next_geom.take() {
            after.geometry = Some(g);
        }
        if let Some(p) = next_props {
            after.properties = p;
        }
        if after.state == FeatureSyncState::Unchanged {
            after.state = FeatureSyncState::Updated;
        }
        self.features[feature_index] = after.clone();
        self.push_undo(UndoCommand::ReplaceFeature {
            index: feature_index,
            before,
            after,
        });
        Ok(())
    }

    pub fn move_feature(&mut self, feature_index: usize, dx: f64, dy: f64) -> Result<()> {
        if !dx.is_finite() || !dy.is_finite() {
            return Err(GisCoreError::InvalidArgument("平移量必须为有限数值".into()));
        }
        let geom = self
            .features
            .get(feature_index)
            .and_then(|f| f.geometry.as_ref())
            .ok_or_else(|| GisCoreError::InvalidArgument("目标要素缺少几何".into()))?
            .clone();
        let moved = translate_geojson_geometry(&geom, dx, dy)?;
        self.apply_feature_mutation(feature_index, Some(moved), None)
    }

    pub fn replace_geometry(
        &mut self,
        feature_index: usize,
        new_geometry: Option<Value>,
    ) -> Result<()> {
        match new_geometry {
            Some(g) => self.apply_feature_mutation(feature_index, Some(g), None),
            None => {
                if feature_index >= self.features.len() {
                    return Err(GisCoreError::InvalidArgument(format!(
                        "要素索引 {feature_index} 超出范围"
                    )));
                }
                let before = self.features[feature_index].clone();
                let mut after = before.clone();
                after.geometry = None;
                if after.state == FeatureSyncState::Unchanged {
                    after.state = FeatureSyncState::Updated;
                }
                self.features[feature_index] = after.clone();
                self.push_undo(UndoCommand::ReplaceFeature {
                    index: feature_index,
                    before,
                    after,
                });
                Ok(())
            }
        }
    }

    pub fn move_vertex(
        &mut self,
        feature_index: usize,
        part_index: usize,
        vertex_index: usize,
        new_xy: [f64; 2],
    ) -> Result<()> {
        if !new_xy[0].is_finite() || !new_xy[1].is_finite() {
            return Err(GisCoreError::InvalidArgument("节点坐标必须为有限数值".into()));
        }
        let geom = self
            .features
            .get(feature_index)
            .and_then(|f| f.geometry.as_ref())
            .ok_or_else(|| GisCoreError::InvalidArgument("目标要素缺少几何".into()))?
            .clone();
        let updated = edit_geojson_vertex(&geom, part_index, VertexOp::Move { vertex_index, new_xy })?;
        self.apply_feature_mutation(feature_index, Some(updated), None)
    }

    pub fn insert_vertex(
        &mut self,
        feature_index: usize,
        part_index: usize,
        segment_index: usize,
        new_xy: [f64; 2],
    ) -> Result<()> {
        if !new_xy[0].is_finite() || !new_xy[1].is_finite() {
            return Err(GisCoreError::InvalidArgument("节点坐标必须为有限数值".into()));
        }
        let geom = self
            .features
            .get(feature_index)
            .and_then(|f| f.geometry.as_ref())
            .ok_or_else(|| GisCoreError::InvalidArgument("目标要素缺少几何".into()))?
            .clone();
        let updated = edit_geojson_vertex(&geom, part_index, VertexOp::Insert { segment_index, new_xy })?;
        self.apply_feature_mutation(feature_index, Some(updated), None)
    }

    pub fn delete_vertex(
        &mut self,
        feature_index: usize,
        part_index: usize,
        vertex_index: usize,
    ) -> Result<()> {
        let geom = self
            .features
            .get(feature_index)
            .and_then(|f| f.geometry.as_ref())
            .ok_or_else(|| GisCoreError::InvalidArgument("目标要素缺少几何".into()))?
            .clone();
        let updated = edit_geojson_vertex(&geom, part_index, VertexOp::Delete { vertex_index })?;
        self.apply_feature_mutation(feature_index, Some(updated), None)
    }

    pub fn adjust_edge(
        &mut self,
        feature_index: usize,
        part_index: usize,
        segment_index: usize,
        dx: f64,
        dy: f64,
    ) -> Result<()> {
        if !dx.is_finite() || !dy.is_finite() {
            return Err(GisCoreError::InvalidArgument("边界平移量必须为有限数值".into()));
        }
        let geom = self
            .features
            .get(feature_index)
            .and_then(|f| f.geometry.as_ref())
            .ok_or_else(|| GisCoreError::InvalidArgument("目标要素缺少几何".into()))?
            .clone();
        let updated = edit_geojson_vertex(
            &geom,
            part_index,
            VertexOp::AdjustEdge {
                segment_index,
                dx,
                dy,
            },
        )?;
        self.apply_feature_mutation(feature_index, Some(updated), None)
    }

    pub fn update_attributes(
        &mut self,
        feature_index: usize,
        updates: Map<String, Value>,
    ) -> Result<()> {
        if feature_index >= self.features.len() {
            return Err(GisCoreError::InvalidArgument(format!(
                "要素索引 {feature_index} 超出范围"
            )));
        }
        let mut next_props = self.features[feature_index].properties.clone();
        for (k, v) in updates {
            if let Some(field) = self.fields.iter().find(|f| f.name == k) {
                let coerced = coerce_value_for_field(&v, field);
                if coerced.is_null() && !field.nullable && !field.auto_generated {
                    return Err(GisCoreError::InvalidArgument(format!(
                        "字段 \"{}\" 不能为空",
                        field.name
                    )));
                }
                next_props.insert(k, coerced);
            } else {
                next_props.insert(k, v);
            }
        }
        self.apply_feature_mutation(feature_index, None, Some(next_props))
    }

    pub fn update_field_schema(&mut self, new_fields: Vec<EditFieldDef>) -> Result<()> {
        validate_field_schema(&new_fields)?;
        let before_fields = self.fields.clone();
        let before_features = self.features.clone();
        let mut after_features = Vec::with_capacity(self.features.len());
        for mut feat in self.features.clone() {
            let mut next_props = Map::new();
            for field in &new_fields {
                let val = match feat.properties.get(&field.name) {
                    Some(v) if !v.is_null() => coerce_value_for_field(v, field),
                    _ => default_value_for_field(field),
                };
                next_props.insert(field.name.clone(), val);
            }
            feat.properties = next_props;
            if feat.state == FeatureSyncState::Unchanged {
                feat.state = FeatureSyncState::Updated;
            }
            after_features.push(feat);
        }
        self.fields = new_fields.clone();
        self.features = after_features.clone();
        self.push_undo(UndoCommand::ReplaceSchema {
            before_fields,
            after_fields: new_fields,
            before_features,
            after_features,
        });
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Pure GeoJSON geometry manipulation helpers
// ---------------------------------------------------------------------------

fn translate_coord(coord: &Value, dx: f64, dy: f64) -> Result<Value> {
    let arr = coord
        .as_array()
        .ok_or_else(|| GisCoreError::InvalidArgument("Invalid coordinate".into()))?;
    if arr.len() < 2 {
        return Err(GisCoreError::InvalidArgument("Coordinate < 2D".into()));
    }
    let x = arr[0]
        .as_f64()
        .ok_or_else(|| GisCoreError::InvalidArgument("Non-numeric X".into()))?;
    let y = arr[1]
        .as_f64()
        .ok_or_else(|| GisCoreError::InvalidArgument("Non-numeric Y".into()))?;
    let mut out = vec![json!(x + dx), json!(y + dy)];
    for extra in &arr[2..] {
        out.push(extra.clone());
    }
    Ok(Value::Array(out))
}

fn translate_coord_seq(seq: &Value, dx: f64, dy: f64) -> Result<Value> {
    let arr = seq
        .as_array()
        .ok_or_else(|| GisCoreError::InvalidArgument("Expected coordinate array".into()))?;
    let mut out = Vec::with_capacity(arr.len());
    for c in arr {
        out.push(translate_coord(c, dx, dy)?);
    }
    Ok(Value::Array(out))
}

pub fn translate_geojson_geometry(geom: &Value, dx: f64, dy: f64) -> Result<Value> {
    let gtype = geom
        .get("type")
        .and_then(|v| v.as_str())
        .ok_or_else(|| GisCoreError::InvalidArgument("Missing geometry type".into()))?;
    match gtype {
        "Point" => {
            let coords = geom
                .get("coordinates")
                .ok_or_else(|| GisCoreError::InvalidArgument("Point missing coordinates".into()))?;
            Ok(json!({ "type": "Point", "coordinates": translate_coord(coords, dx, dy)? }))
        }
        "LineString" => {
            let coords = geom
                .get("coordinates")
                .ok_or_else(|| GisCoreError::InvalidArgument("LineString missing coordinates".into()))?;
            Ok(json!({ "type": "LineString", "coordinates": translate_coord_seq(coords, dx, dy)? }))
        }
        "Polygon" => {
            let rings = geom
                .get("coordinates")
                .and_then(|v| v.as_array())
                .ok_or_else(|| GisCoreError::InvalidArgument("Polygon missing coordinates".into()))?;
            let mut out = Vec::with_capacity(rings.len());
            for ring in rings {
                out.push(translate_coord_seq(ring, dx, dy)?);
            }
            Ok(json!({ "type": "Polygon", "coordinates": Value::Array(out) }))
        }
        "MultiPoint" => {
            let coords = geom
                .get("coordinates")
                .ok_or_else(|| GisCoreError::InvalidArgument("MultiPoint missing coordinates".into()))?;
            Ok(json!({ "type": "MultiPoint", "coordinates": translate_coord_seq(coords, dx, dy)? }))
        }
        "MultiLineString" => {
            let lines = geom
                .get("coordinates")
                .and_then(|v| v.as_array())
                .ok_or_else(|| GisCoreError::InvalidArgument("MultiLineString missing coordinates".into()))?;
            let mut out = Vec::with_capacity(lines.len());
            for line in lines {
                out.push(translate_coord_seq(line, dx, dy)?);
            }
            Ok(json!({ "type": "MultiLineString", "coordinates": Value::Array(out) }))
        }
        "MultiPolygon" => {
            let polys = geom
                .get("coordinates")
                .and_then(|v| v.as_array())
                .ok_or_else(|| GisCoreError::InvalidArgument("MultiPolygon missing coordinates".into()))?;
            let mut out_polys = Vec::with_capacity(polys.len());
            for poly in polys {
                let rings = poly
                    .as_array()
                    .ok_or_else(|| GisCoreError::InvalidArgument("Invalid MultiPolygon part".into()))?;
                let mut out_rings = Vec::with_capacity(rings.len());
                for ring in rings {
                    out_rings.push(translate_coord_seq(ring, dx, dy)?);
                }
                out_polys.push(Value::Array(out_rings));
            }
            Ok(json!({ "type": "MultiPolygon", "coordinates": Value::Array(out_polys) }))
        }
        other => Err(GisCoreError::InvalidArgument(format!(
            "Unsupported geometry type for move: {other}"
        ))),
    }
}

enum VertexOp {
    Move { vertex_index: usize, new_xy: [f64; 2] },
    Insert { segment_index: usize, new_xy: [f64; 2] },
    Delete { vertex_index: usize },
    AdjustEdge { segment_index: usize, dx: f64, dy: f64 },
}

fn replace_coord_xy(existing: &Value, new_xy: [f64; 2]) -> Value {
    if let Some(arr) = existing.as_array() {
        if arr.len() > 2 {
            let mut out = vec![json!(new_xy[0]), json!(new_xy[1])];
            for extra in &arr[2..] {
                out.push(extra.clone());
            }
            return Value::Array(out);
        }
    }
    json!([new_xy[0], new_xy[1]])
}

fn mutate_seq(pts: &mut Vec<Value>, is_ring: bool, op: &VertexOp) -> Result<()> {
    match *op {
        VertexOp::Move { vertex_index, new_xy } => {
            if vertex_index >= pts.len() {
                return Err(GisCoreError::InvalidArgument("节点索引超出范围".into()));
            }
            let updated = replace_coord_xy(&pts[vertex_index], new_xy);
            pts[vertex_index] = updated.clone();
            if is_ring && pts.len() >= 2 {
                let last = pts.len() - 1;
                if vertex_index == 0 {
                    pts[last] = updated;
                } else if vertex_index == last {
                    pts[0] = updated;
                }
            }
        }
        VertexOp::Insert { segment_index, new_xy } => {
            if pts.len() < 2 || segment_index >= pts.len() - 1 {
                return Err(GisCoreError::InvalidArgument("线段索引超出范围".into()));
            }
            pts.insert(segment_index + 1, json!([new_xy[0], new_xy[1]]));
        }
        VertexOp::Delete { vertex_index } => {
            let min_pts = if is_ring { 4 } else { 2 };
            if pts.len() <= min_pts {
                return Err(GisCoreError::InvalidArgument(if is_ring {
                    "多边形环至少需要保留 3 个独立顶点（4 个闭合节点）".into()
                } else {
                    "线要素至少需要保留 2 个节点".into()
                }));
            }
            if vertex_index >= pts.len() {
                return Err(GisCoreError::InvalidArgument("节点索引超出范围".into()));
            }
            let last = pts.len() - 1;
            if is_ring && (vertex_index == 0 || vertex_index == last) {
                pts.remove(0);
                let new_first = pts[0].clone();
                let new_last = pts.len() - 1;
                pts[new_last] = new_first;
            } else {
                pts.remove(vertex_index);
            }
        }
        VertexOp::AdjustEdge { segment_index, dx, dy } => {
            if pts.len() < 2 || segment_index >= pts.len() - 1 {
                return Err(GisCoreError::InvalidArgument("边界线段索引超出范围".into()));
            }
            let p0 = translate_coord(&pts[segment_index], dx, dy)?;
            let p1 = translate_coord(&pts[segment_index + 1], dx, dy)?;
            pts[segment_index] = p0.clone();
            pts[segment_index + 1] = p1.clone();
            if is_ring && pts.len() >= 2 {
                let last = pts.len() - 1;
                if segment_index == 0 {
                    pts[last] = p0;
                }
                if segment_index + 1 == last {
                    pts[0] = p1;
                }
            }
        }
    }
    Ok(())
}

fn edit_geojson_vertex(geom: &Value, part_index: usize, op: VertexOp) -> Result<Value> {
    let gtype = geom
        .get("type")
        .and_then(|v| v.as_str())
        .ok_or_else(|| GisCoreError::InvalidArgument("Missing geometry type".into()))?;
    match gtype {
        "Point" => {
            if part_index != 0 {
                return Err(GisCoreError::InvalidArgument("Part index out of range".into()));
            }
            match op {
                VertexOp::Move { vertex_index: 0, new_xy } => {
                    let coords = geom
                        .get("coordinates")
                        .ok_or_else(|| GisCoreError::InvalidArgument("Missing coordinates".into()))?;
                    Ok(json!({ "type": "Point", "coordinates": replace_coord_xy(coords, new_xy) }))
                }
                _ => Err(GisCoreError::InvalidArgument("点要素仅支持移动节点".into())),
            }
        }
        "MultiPoint" => {
            let mut pts = geom
                .get("coordinates")
                .and_then(|v| v.as_array())
                .cloned()
                .ok_or_else(|| GisCoreError::InvalidArgument("Missing MultiPoint coordinates".into()))?;
            if part_index >= pts.len() {
                return Err(GisCoreError::InvalidArgument("Part index out of range".into()));
            }
            match op {
                VertexOp::Move { vertex_index: 0, new_xy } => {
                    pts[part_index] = replace_coord_xy(&pts[part_index], new_xy);
                    Ok(json!({ "type": "MultiPoint", "coordinates": Value::Array(pts) }))
                }
                _ => Err(GisCoreError::InvalidArgument("多点要素仅支持移动节点".into())),
            }
        }
        "LineString" => {
            if part_index != 0 {
                return Err(GisCoreError::InvalidArgument("Part index out of range".into()));
            }
            let mut pts = geom
                .get("coordinates")
                .and_then(|v| v.as_array())
                .cloned()
                .ok_or_else(|| GisCoreError::InvalidArgument("Missing LineString coordinates".into()))?;
            mutate_seq(&mut pts, false, &op)?;
            Ok(json!({ "type": "LineString", "coordinates": Value::Array(pts) }))
        }
        "MultiLineString" => {
            let mut lines = geom
                .get("coordinates")
                .and_then(|v| v.as_array())
                .cloned()
                .ok_or_else(|| GisCoreError::InvalidArgument("Missing MultiLineString coordinates".into()))?;
            if part_index >= lines.len() {
                return Err(GisCoreError::InvalidArgument("Part index out of range".into()));
            }
            let mut pts = lines[part_index]
                .as_array()
                .cloned()
                .ok_or_else(|| GisCoreError::InvalidArgument("Invalid line part".into()))?;
            mutate_seq(&mut pts, false, &op)?;
            lines[part_index] = Value::Array(pts);
            Ok(json!({ "type": "MultiLineString", "coordinates": Value::Array(lines) }))
        }
        "Polygon" => {
            let mut rings = geom
                .get("coordinates")
                .and_then(|v| v.as_array())
                .cloned()
                .ok_or_else(|| GisCoreError::InvalidArgument("Missing Polygon coordinates".into()))?;
            if part_index >= rings.len() {
                return Err(GisCoreError::InvalidArgument("Ring index out of range".into()));
            }
            let mut pts = rings[part_index]
                .as_array()
                .cloned()
                .ok_or_else(|| GisCoreError::InvalidArgument("Invalid polygon ring".into()))?;
            mutate_seq(&mut pts, true, &op)?;
            rings[part_index] = Value::Array(pts);
            Ok(json!({ "type": "Polygon", "coordinates": Value::Array(rings) }))
        }
        "MultiPolygon" => {
            let mut polys = geom
                .get("coordinates")
                .and_then(|v| v.as_array())
                .cloned()
                .ok_or_else(|| GisCoreError::InvalidArgument("Missing MultiPolygon coordinates".into()))?;
            let mut cursor = 0usize;
            for poly in &mut polys {
                let Some(rings) = poly.as_array_mut() else {
                    continue;
                };
                if part_index < cursor + rings.len() {
                    let local_ring = part_index - cursor;
                    let mut pts = rings[local_ring]
                        .as_array()
                        .cloned()
                        .ok_or_else(|| GisCoreError::InvalidArgument("Invalid polygon ring".into()))?;
                    mutate_seq(&mut pts, true, &op)?;
                    rings[local_ring] = Value::Array(pts);
                    return Ok(json!({ "type": "MultiPolygon", "coordinates": Value::Array(polys) }));
                }
                cursor += rings.len();
            }
            Err(GisCoreError::InvalidArgument("Part index out of range".into()))
        }
        other => Err(GisCoreError::InvalidArgument(format!(
            "Unsupported geometry type for vertex edit: {other}"
        ))),
    }
}

// ---------------------------------------------------------------------------
// Structural Geometry Validity + Optional GEOS Check / Repair
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct GeometryValidationResult {
    pub valid: bool,
    pub reasons: Vec<String>,
    pub used_geos: bool,
}

fn parse_xy_vec(coords: &[Value]) -> std::result::Result<Vec<[f64; 2]>, String> {
    let mut out = Vec::with_capacity(coords.len());
    for c in coords {
        let Some(arr) = c.as_array() else {
            return Err("坐标项格式非法".into());
        };
        if arr.len() < 2 {
            return Err("坐标维度不足 2 维".into());
        }
        let Some(x) = arr[0].as_f64() else {
            return Err("X 坐标非数值".into());
        };
        let Some(y) = arr[1].as_f64() else {
            return Err("Y 坐标非数值".into());
        };
        if !x.is_finite() || !y.is_finite() {
            return Err("坐标包含 NaN 或 Infinity".into());
        }
        out.push([x, y]);
    }
    Ok(out)
}

fn orient(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> f64 {
    (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
}

fn on_segment(a: [f64; 2], b: [f64; 2], p: [f64; 2]) -> bool {
    let eps = 1e-12;
    p[0] >= a[0].min(b[0]) - eps
        && p[0] <= a[0].max(b[0]) + eps
        && p[1] >= a[1].min(b[1]) - eps
        && p[1] <= a[1].max(b[1]) + eps
}

fn segments_intersect(a1: [f64; 2], a2: [f64; 2], b1: [f64; 2], b2: [f64; 2]) -> bool {
    if a1[0].max(a2[0]) < b1[0].min(b2[0])
        || b1[0].max(b2[0]) < a1[0].min(a2[0])
        || a1[1].max(a2[1]) < b1[1].min(b2[1])
        || b1[1].max(b2[1]) < a1[1].min(a2[1])
    {
        return false;
    }
    let o1 = orient(a1, a2, b1);
    let o2 = orient(a1, a2, b2);
    let o3 = orient(b1, b2, a1);
    let o4 = orient(b1, b2, a2);
    let eps = 1e-12;

    if ((o1 > eps && o2 < -eps) || (o1 < -eps && o2 > eps))
        && ((o3 > eps && o4 < -eps) || (o3 < -eps && o4 > eps))
    {
        return true;
    }
    if o1.abs() <= eps && on_segment(a1, a2, b1) { return true; }
    if o2.abs() <= eps && on_segment(a1, a2, b2) { return true; }
    if o3.abs() <= eps && on_segment(b1, b2, a1) { return true; }
    if o4.abs() <= eps && on_segment(b1, b2, a2) { return true; }
    false
}

fn validate_ring_pts(pts: &[[f64; 2]], reasons: &mut Vec<String>) {
    if pts.len() < 4 {
        reasons.push(format!("多边形环点数不足（当前 {}，至少需要 4 个闭合点）", pts.len()));
        return;
    }
    let first = pts[0];
    let last = pts[pts.len() - 1];
    if (first[0] - last[0]).abs() > 1e-11 || (first[1] - last[1]).abs() > 1e-11 {
        reasons.push("多边形环首尾未闭合".into());
        return;
    }
    let mut area2 = 0.0f64;
    for i in 0..(pts.len() - 1) {
        area2 += pts[i][0] * pts[i + 1][1] - pts[i + 1][0] * pts[i][1];
    }
    if area2.abs() <= 1e-16 {
        reasons.push("多边形环面积为零（退化环）".into());
    }

    let seg_count = pts.len() - 1;
    // O(N^2) self-intersection check on non-adjacent ring segments (capped at reasonable ring size)
    if seg_count <= 2000 {
        for i in 0..seg_count {
            for j in (i + 1)..seg_count {
                // Skip adjacent edges (including closing wraparound between 0 and seg_count - 1)
                if j == i + 1 || (i == 0 && j == seg_count - 1) {
                    continue;
                }
                if segments_intersect(pts[i], pts[i + 1], pts[j], pts[j + 1]) {
                    reasons.push("多边形边界存在自相交".into());
                    return;
                }
            }
        }
    }
}

fn validate_line_pts(pts: &[[f64; 2]], reasons: &mut Vec<String>) {
    if pts.len() < 2 {
        reasons.push("线要素至少需要 2 个顶点".into());
        return;
    }
    let mut total_len = 0.0f64;
    for i in 0..(pts.len() - 1) {
        total_len += (pts[i + 1][0] - pts[i][0]).hypot(pts[i + 1][1] - pts[i][1]);
    }
    if total_len <= 1e-15 {
        reasons.push("线要素总长度为零".into());
    }
}

pub fn validate_edit_geometry(
    geom: &Value,
    expected_type: Option<EditGeometryType>,
) -> GeometryValidationResult {
    let mut reasons = Vec::new();
    let Some(gtype) = geom.get("type").and_then(|v| v.as_str()) else {
        return GeometryValidationResult {
            valid: false,
            reasons: vec!["几何对象缺少 type 字段".into()],
            used_geos: false,
        };
    };
    if let Some(expected) = expected_type {
        if !expected.is_compatible_geojson_type(gtype) {
            reasons.push(format!(
                "几何类型 {gtype} 与图层类型 {:?} 不匹配",
                expected
            ));
        }
    }

    match gtype {
        "Point" => {
            if let Some(coords) = geom.get("coordinates").and_then(|v| v.as_array()) {
                if let Err(e) = parse_xy_vec(&[Value::Array(coords.clone())]) {
                    reasons.push(e);
                }
            } else {
                reasons.push("Point 缺少 coordinates".into());
            }
        }
        "MultiPoint" => {
            if let Some(coords) = geom.get("coordinates").and_then(|v| v.as_array()) {
                if coords.is_empty() {
                    reasons.push("MultiPoint 不能为空".into());
                } else if let Err(e) = parse_xy_vec(coords) {
                    reasons.push(e);
                }
            } else {
                reasons.push("MultiPoint 缺少 coordinates".into());
            }
        }
        "LineString" => {
            if let Some(coords) = geom.get("coordinates").and_then(|v| v.as_array()) {
                match parse_xy_vec(coords) {
                    Ok(pts) => validate_line_pts(&pts, &mut reasons),
                    Err(e) => reasons.push(e),
                }
            } else {
                reasons.push("LineString 缺少 coordinates".into());
            }
        }
        "MultiLineString" => {
            if let Some(lines) = geom.get("coordinates").and_then(|v| v.as_array()) {
                if lines.is_empty() {
                    reasons.push("MultiLineString 不能为空".into());
                }
                for line in lines {
                    if let Some(coords) = line.as_array() {
                        match parse_xy_vec(coords) {
                            Ok(pts) => validate_line_pts(&pts, &mut reasons),
                            Err(e) => reasons.push(e),
                        }
                    } else {
                        reasons.push("MultiLineString 子线格式非法".into());
                    }
                }
            } else {
                reasons.push("MultiLineString 缺少 coordinates".into());
            }
        }
        "Polygon" => {
            if let Some(rings) = geom.get("coordinates").and_then(|v| v.as_array()) {
                if rings.is_empty() {
                    reasons.push("Polygon 至少需要 1 个外环".into());
                }
                for ring in rings {
                    if let Some(coords) = ring.as_array() {
                        match parse_xy_vec(coords) {
                            Ok(pts) => validate_ring_pts(&pts, &mut reasons),
                            Err(e) => reasons.push(e),
                        }
                    } else {
                        reasons.push("Polygon 环格式非法".into());
                    }
                }
            } else {
                reasons.push("Polygon 缺少 coordinates".into());
            }
        }
        "MultiPolygon" => {
            if let Some(polys) = geom.get("coordinates").and_then(|v| v.as_array()) {
                if polys.is_empty() {
                    reasons.push("MultiPolygon 不能为空".into());
                }
                for poly in polys {
                    if let Some(rings) = poly.as_array() {
                        if rings.is_empty() {
                            reasons.push("MultiPolygon 子多边形缺少外环".into());
                        }
                        for ring in rings {
                            if let Some(coords) = ring.as_array() {
                                match parse_xy_vec(coords) {
                                    Ok(pts) => validate_ring_pts(&pts, &mut reasons),
                                    Err(e) => reasons.push(e),
                                }
                            } else {
                                reasons.push("MultiPolygon 环格式非法".into());
                            }
                        }
                    } else {
                        reasons.push("MultiPolygon 子多边形格式非法".into());
                    }
                }
            } else {
                reasons.push("MultiPolygon 缺少 coordinates".into());
            }
        }
        other => reasons.push(format!("不支持的几何类型: {other}")),
    }

    GeometryValidationResult {
        valid: reasons.is_empty(),
        reasons,
        used_geos: false,
    }
}

pub fn validate_edit_geometry_with_geos(
    geom: &Value,
    expected_type: Option<EditGeometryType>,
    gdal_bin: Option<&str>,
) -> GeometryValidationResult {
    let mut base = validate_edit_geometry(geom, expected_type);
    if !base.valid {
        return base;
    }
    let Ok(wkb) = geojson_geometry_to_wkb(geom) else {
        return base;
    };
    let Ok(geos_lib) = geos(gdal_bin) else {
        return base;
    };
    let Ok(ctx) = GeosCtx::new(geos_lib) else {
        return base;
    };
    let Ok(g) = ctx.from_wkb(&wkb) else {
        return base;
    };
    base.used_geos = true;
    if let Some(reason) = ctx.is_valid_reason(g) {
        base.valid = false;
        base.reasons.push(reason);
    }
    ctx.destroy(g);
    base
}

pub fn make_valid_edit_geometry(geom: &Value, gdal_bin: Option<&str>) -> Result<Value> {
    let wkb = geojson_geometry_to_wkb(geom)?;
    let geos_lib = geos(gdal_bin)?;
    let ctx = GeosCtx::new(geos_lib)?;
    let g = ctx.from_wkb(&wkb)?;
    let fixed = unsafe { (ctx.lib.GEOSMakeValid_r)(ctx.handle, g) };
    ctx.destroy(g);
    if fixed.is_null() {
        return Err(GisCoreError::GeosError("GEOSMakeValid_r 返回空几何".into()));
    }
    let out_wkb = ctx.to_wkb(fixed);
    ctx.destroy(fixed);
    let parsed = parse_wkb_bytes(&out_wkb?, 0.0)?;
    Ok(parsed.geometry)
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ValidateEditGeometryRequest {
    pub geometry: Value,
    #[serde(default)]
    pub expected_type: Option<EditGeometryType>,
    #[serde(default = "default_true")]
    pub use_geos: bool,
    #[serde(default)]
    pub make_valid: bool,
    #[serde(default)]
    pub gdal_bin: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ValidateEditGeometryResponse {
    pub valid: bool,
    pub reasons: Vec<String>,
    pub used_geos: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repaired_geometry: Option<Value>,
}

pub fn validate_edit_geometry_json(request_json: &str) -> Result<String> {
    let req: ValidateEditGeometryRequest = serde_json::from_str(request_json)
        .map_err(|e| GisCoreError::InvalidArgument(format!("Invalid validate request JSON: {e}")))?;
    let mut check = if req.use_geos {
        validate_edit_geometry_with_geos(&req.geometry, req.expected_type, req.gdal_bin.as_deref())
    } else {
        validate_edit_geometry(&req.geometry, req.expected_type)
    };
    let mut repaired_geometry = None;
    if req.make_valid && !check.valid {
        if let Ok(repaired) = make_valid_edit_geometry(&req.geometry, req.gdal_bin.as_deref()) {
            let recheck = if req.use_geos {
                validate_edit_geometry_with_geos(&repaired, req.expected_type, req.gdal_bin.as_deref())
            } else {
                validate_edit_geometry(&repaired, req.expected_type)
            };
            check = recheck;
            repaired_geometry = Some(repaired);
        }
    }
    Ok(serde_json::to_string(&ValidateEditGeometryResponse {
        valid: check.valid,
        reasons: check.reasons,
        used_geos: check.used_geos,
        repaired_geometry,
    })?)
}

// ---------------------------------------------------------------------------
// Deterministic GeoJSON FeatureCollection Serialization & OGR Vector Export
// ---------------------------------------------------------------------------

fn prototype_geometry_for(geom_type: EditGeometryType) -> Value {
    match geom_type {
        EditGeometryType::Point => json!({ "type": "Point", "coordinates": [0.0, 0.0] }),
        EditGeometryType::MultiPoint => json!({ "type": "MultiPoint", "coordinates": [[0.0, 0.0]] }),
        EditGeometryType::LineString => json!({ "type": "LineString", "coordinates": [[0.0, 0.0], [1.0, 1.0]] }),
        EditGeometryType::MultiLineString => json!({ "type": "MultiLineString", "coordinates": [[[0.0, 0.0], [1.0, 1.0]]] }),
        EditGeometryType::Polygon => json!({ "type": "Polygon", "coordinates": [[[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 0.0]]] }),
        EditGeometryType::MultiPolygon => json!({ "type": "MultiPolygon", "coordinates": [[[[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 0.0]]]] }),
    }
}

fn prototype_value_for(field: &EditFieldDef) -> Value {
    match field.data_type {
        FieldDataType::String => json!(""),
        FieldDataType::Integer | FieldDataType::Integer64 => json!(0),
        FieldDataType::Real => json!(0.0),
        FieldDataType::Boolean => json!(false),
        FieldDataType::Date => json!("2000-01-01"),
        FieldDataType::DateTime => json!("2000-01-01T00:00:00Z"),
    }
}

fn build_geojson_crs(crs: &str) -> Option<Value> {
    let trimmed = crs.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(code) = trimmed
        .strip_prefix("EPSG:")
        .or_else(|| trimmed.strip_prefix("epsg:"))
    {
        return Some(json!({
            "type": "name",
            "properties": { "name": format!("urn:ogc:def:crs:EPSG::{code}") }
        }));
    }
    Some(json!({
        "type": "name",
        "properties": { "name": trimmed }
    }))
}

fn serialize_edited_layer_to_geojson_ex(
    session: &EditLayerSession,
    layer_name: &str,
    crs: &str,
    china_shift: Option<(crate::china_crs::ChinaCrsKind, crate::china_crs::ChinaCrsKind)>,
) -> Result<String> {
    let mut features_json = Vec::with_capacity(session.features.len());
    for feat in &session.features {
        if feat.state == FeatureSyncState::Deleted {
            continue;
        }
        let mut props = Map::new();
        for field in &session.fields {
            let val = feat
                .properties
                .get(&field.name)
                .map(|v| coerce_value_for_field(v, field))
                .unwrap_or(Value::Null);
            props.insert(field.name.clone(), val);
        }
        let mut geom = feat.geometry.clone().unwrap_or(Value::Null);
        if let Some((from_kind, to_kind)) = china_shift {
            if from_kind != to_kind && !geom.is_null() {
                crate::china_crs::transform_geojson_geometry_in_place(
                    &mut geom, from_kind, to_kind,
                );
            }
        }
        let mut obj = Map::new();
        obj.insert("type".into(), json!("Feature"));
        if let Some(fid) = feat.fid {
            obj.insert("id".into(), json!(fid));
        }
        obj.insert("properties".into(), Value::Object(props));
        obj.insert("geometry".into(), geom);
        features_json.push(Value::Object(obj));
    }

    let mut fc = Map::new();
    fc.insert("type".into(), json!("FeatureCollection"));
    fc.insert("name".into(), json!(layer_name));
    if let Some(crs_obj) = build_geojson_crs(crs) {
        fc.insert("crs".into(), crs_obj);
    }
    fc.insert("features".into(), Value::Array(features_json));
    Ok(serde_json::to_string_pretty(&Value::Object(fc))?)
}

pub fn serialize_edited_layer_to_geojson(session: &EditLayerSession) -> Result<String> {
    serialize_edited_layer_to_geojson_ex(session, &session.layer_name, &session.crs, None)
}

fn serialize_prototype_geojson_for_empty_ex(
    session: &EditLayerSession,
    layer_name: &str,
    crs: &str,
) -> Result<String> {
    let mut props = Map::new();
    for field in &session.fields {
        props.insert(field.name.clone(), prototype_value_for(field));
    }
    let feat = json!({
        "type": "Feature",
        "properties": Value::Object(props),
        "geometry": prototype_geometry_for(session.geometry_type),
    });
    let mut fc = Map::new();
    fc.insert("type".into(), json!("FeatureCollection"));
    fc.insert("name".into(), json!(layer_name));
    if let Some(crs_obj) = build_geojson_crs(crs) {
        fc.insert("crs".into(), crs_obj);
    }
    fc.insert("features".into(), json!([feat]));
    Ok(serde_json::to_string(&Value::Object(fc))?)
}

fn parse_china_custom_crs(crs: &str) -> Option<crate::china_crs::ChinaCrsKind> {
    let trimmed = crs.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    let stripped = lower.strip_prefix("epsg:").unwrap_or(&lower).trim();
    if matches!(
        stripped,
        "gcj02" | "gcj-02" | "gcj_02" | "gcj 02" | "mars" | "火星" | "火星坐标系"
    ) {
        return Some(crate::china_crs::ChinaCrsKind::GCJ02);
    }
    if matches!(
        stripped,
        "bd09" | "bd-09" | "bd_09" | "bd 09" | "bd09ll" | "bd-09ll" | "bd_09ll" | "bd 09ll"
            | "baidu" | "百度" | "百度坐标系"
    ) {
        return Some(crate::china_crs::ChinaCrsKind::BD09);
    }
    None
}

fn is_wgs84_like_crs(crs: &str) -> bool {
    let lower = crs.trim().to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "epsg:4326"
            | "epsg:4490"
            | "wgs84"
            | "wgs-84"
            | "wgs_84"
            | "wgs 84"
            | "cgcs2000"
            | "cgcs-2000"
            | "cgcs_2000"
            | "cgcs 2000"
            | "crs84"
            | "crs:84"
            | "ogc:crs84"
            | "ogc:crs:84"
    )
}

pub fn gdal_driver_for_output_path(output_path: &Path) -> Option<&'static str> {
    let ext = output_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| format!(".{}", s.to_ascii_lowercase()))?;
    match ext.as_str() {
        ".csv" => Some("CSV"),
        ".shp" => Some("ESRI Shapefile"),
        ".geojson" | ".json" => Some("GeoJSON"),
        ".kml" => Some("KML"),
        ".tab" | ".mif" | ".mid" => Some("MapInfo File"),
        ".gpkg" => Some("GPKG"),
        ".dxf" => Some("DXF"),
        ".sqlite" => Some("SQLite"),
        ".gml" => Some("GML"),
        ".gpx" => Some("GPX"),
        ".fgb" => Some("FlatGeobuf"),
        ".parquet" => Some("Parquet"),
        ".arrow" => Some("Arrow"),
        ".geojsonl" => Some("GeoJSONSeq"),
        ".jsonfg" => Some("JSONFG"),
        ".gdb" => Some("OpenFileGDB"),
        _ => None,
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportEditedLayerResult {
    pub output_path: String,
    pub driver: String,
    pub feature_count: usize,
}

pub fn export_edited_layer_to_file(
    session: &EditLayerSession,
    output_path: &str,
    driver_name: Option<&str>,
    target_layer_name: Option<&str>,
    source_crs: Option<&str>,
    target_crs: Option<&str>,
    target_encoding: Option<&str>,
    gdal_bin: Option<&str>,
) -> Result<ExportEditedLayerResult> {
    let out_path = Path::new(output_path);
    let driver = driver_name
        .filter(|s| !s.trim().is_empty())
        .or_else(|| gdal_driver_for_output_path(out_path))
        .ok_or_else(|| {
            GisCoreError::InvalidArgument(format!("不支持的输出矢量格式: {output_path}"))
        })?;

    if let Some(parent) = out_path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }

    let active_count = session
        .features
        .iter()
        .filter(|f| f.state != FeatureSyncState::Deleted)
        .count();

    let layer_name = target_layer_name
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&session.layer_name);

    let effective_src_crs = source_crs
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&session.crs)
        .trim();
    let effective_target_crs = target_crs.map(str::trim).filter(|s| !s.is_empty());

    let src_custom = parse_china_custom_crs(effective_src_crs);
    let dst_custom = effective_target_crs.and_then(parse_china_custom_crs);
    let china_plan = if src_custom.is_some() || dst_custom.is_some() {
        let from_kind = src_custom.unwrap_or(crate::china_crs::ChinaCrsKind::WGS84);
        let to_kind = dst_custom.unwrap_or_else(|| {
            if effective_target_crs.is_some() {
                crate::china_crs::ChinaCrsKind::WGS84
            } else {
                from_kind
            }
        });
        let pre_reproject_to_wgs84 = src_custom.is_none()
            && !effective_src_crs.is_empty()
            && !is_wgs84_like_crs(effective_src_crs);
        let post_target_crs = if dst_custom.is_some() {
            None
        } else {
            effective_target_crs.filter(|t| !t.eq_ignore_ascii_case("EPSG:4326"))
        };
        Some((from_kind, to_kind, pre_reproject_to_wgs84, post_target_crs))
    } else {
        None
    };

    let has_target_encoding = target_encoding
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .is_some();

    // Direct GeoJSON fast path when no GDAL reprojection or custom encoding is needed
    let can_fast_geojson = driver == "GeoJSON"
        && !has_target_encoding
        && match china_plan {
            Some((_, _, pre_reproject, post_target)) => {
                !pre_reproject && post_target.is_none()
            }
            None => effective_target_crs.is_none(),
        };
    if can_fast_geojson {
        let (geojson_crs, china_shift) = match china_plan {
            Some((from_kind, to_kind, _, _)) => ("EPSG:4326", Some((from_kind, to_kind))),
            None => (effective_src_crs, None),
        };
        let text =
            serialize_edited_layer_to_geojson_ex(session, layer_name, geojson_crs, china_shift)?;
        std::fs::write(out_path, text.as_bytes())?;
        return Ok(ExportEditedLayerResult {
            output_path: output_path.to_string(),
            driver: driver.to_string(),
            feature_count: active_count,
        });
    }

    // Stage into a unique temporary directory (or prototype GeoJSON + `-where 1=0` for 0-feature schema preservation)
    let tmp_dir = std::env::temp_dir().join(format!(
        "dbstudio-edit-export-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&tmp_dir)?;

    let run_export = || -> Result<()> {
        let staged_path = tmp_dir.join("staged.geojson");
        let (input_for_final, final_src_crs, final_target_crs) =
            if let Some((from_kind, to_kind, pre_reproject, post_target)) = china_plan {
                if active_count == 0 {
                    let proto = serialize_prototype_geojson_for_empty_ex(
                        session,
                        layer_name,
                        "EPSG:4326",
                    )?;
                    std::fs::write(&staged_path, proto.as_bytes())?;
                    (staged_path, "EPSG:4326".to_string(), post_target)
                } else if pre_reproject {
                    let raw_payload = serialize_edited_layer_to_geojson_ex(
                        session,
                        layer_name,
                        effective_src_crs,
                        None,
                    )?;
                    std::fs::write(&staged_path, raw_payload.as_bytes())?;
                    let wgs84_seq = tmp_dir.join("wgs84.geojsonl");
                    let shifted_seq = tmp_dir.join("shifted.geojsonl");
                    gdal_vector_translate(&GdalVectorTranslateRequest {
                        input_path: staged_path.to_string_lossy().into_owned(),
                        output_path: wgs84_seq.to_string_lossy().into_owned(),
                        open_options: Vec::new(),
                        args: vec![
                            "-f".to_string(),
                            "GeoJSONSeq".to_string(),
                            "-s_srs".to_string(),
                            effective_src_crs.to_string(),
                            "-t_srs".to_string(),
                            "EPSG:4326".to_string(),
                            "-overwrite".to_string(),
                        ],
                        gdal_bin: gdal_bin.map(str::to_string),
                        env: Default::default(),
                    })?;
                    if from_kind != to_kind {
                        crate::china_crs::transform_geojsonseq_file(
                            &wgs84_seq,
                            &shifted_seq,
                            from_kind,
                            to_kind,
                        )?;
                        (shifted_seq, "EPSG:4326".to_string(), post_target)
                    } else {
                        (wgs84_seq, "EPSG:4326".to_string(), post_target)
                    }
                } else {
                    let payload = serialize_edited_layer_to_geojson_ex(
                        session,
                        layer_name,
                        "EPSG:4326",
                        Some((from_kind, to_kind)),
                    )?;
                    std::fs::write(&staged_path, payload.as_bytes())?;
                    (staged_path, "EPSG:4326".to_string(), post_target)
                }
            } else {
                let geojson_payload = if active_count == 0 {
                    serialize_prototype_geojson_for_empty_ex(
                        session,
                        layer_name,
                        effective_src_crs,
                    )?
                } else {
                    serialize_edited_layer_to_geojson_ex(
                        session,
                        layer_name,
                        effective_src_crs,
                        None,
                    )?
                };
                std::fs::write(&staged_path, geojson_payload.as_bytes())?;
                (staged_path, effective_src_crs.to_string(), effective_target_crs)
            };

        let mut args = vec![
            "-f".to_string(),
            driver.to_string(),
            "-nln".to_string(),
            layer_name.to_string(),
            "-nlt".to_string(),
            session.geometry_type.as_ogr_nlt().to_string(),
            "-overwrite".to_string(),
        ];

        // GDAL forbids passing -a_srs together with -t_srs / -s_srs.
        if let Some(t_crs) = final_target_crs {
            if !final_src_crs.is_empty() {
                args.push("-s_srs".to_string());
                args.push(final_src_crs);
            }
            args.push("-t_srs".to_string());
            args.push(t_crs.to_string());
        } else if !final_src_crs.is_empty() {
            args.push("-a_srs".to_string());
            args.push(final_src_crs);
        }

        if active_count == 0 {
            args.push("-where".to_string());
            args.push("1=0".to_string());
        }
        if let Some(enc) = target_encoding.map(str::trim).filter(|s| !s.is_empty()) {
            if driver == "ESRI Shapefile" {
                args.push("-lco".to_string());
                args.push(format!("ENCODING={enc}"));
            }
        }

        gdal_vector_translate(&GdalVectorTranslateRequest {
            input_path: input_for_final.to_string_lossy().into_owned(),
            output_path: output_path.to_string(),
            open_options: Vec::new(),
            args,
            gdal_bin: gdal_bin.map(str::to_string),
            env: Default::default(),
        })
    };

    let res = run_export();
    let _ = std::fs::remove_dir_all(&tmp_dir);
    res?;

    Ok(ExportEditedLayerResult {
        output_path: output_path.to_string(),
        driver: driver.to_string(),
        feature_count: active_count,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_fields() -> Vec<EditFieldDef> {
        vec![
            EditFieldDef {
                name: "name".into(),
                data_type: FieldDataType::String,
                nullable: false,
                default_value: Some(json!("未命名")),
                width: Some(64),
                primary_key: false,
                auto_generated: false,
            },
            EditFieldDef {
                name: "score".into(),
                data_type: FieldDataType::Real,
                nullable: true,
                default_value: Some(json!(1.5)),
                width: None,
                primary_key: false,
                auto_generated: false,
            },
        ]
    }

    #[test]
    fn validates_field_schema_rules() {
        assert!(validate_field_schema(&sample_fields()).is_ok());

        let empty_name = vec![EditFieldDef {
            name: "  ".into(),
            data_type: FieldDataType::String,
            nullable: true,
            default_value: None,
            width: None,
            primary_key: false,
            auto_generated: false,
        }];
        assert!(validate_field_schema(&empty_name).is_err());

        let dup = vec![
            sample_fields()[0].clone(),
            EditFieldDef {
                name: "NAME".into(),
                ..sample_fields()[0].clone()
            },
        ];
        assert!(validate_field_schema(&dup).is_err());

        let geom_collision = vec![EditFieldDef {
            name: "Geom".into(),
            ..sample_fields()[0].clone()
        }];
        assert!(validate_field_schema(&geom_collision).is_err());
    }

    #[test]
    fn tracks_diff_undo_redo_and_geometry_ops() {
        let loaded = vec![EditFeature {
            client_id: "orig_1".into(),
            fid: Some(10),
            primary_key_values: Some({
                let mut m = Map::new();
                m.insert("id".into(), json!(10));
                m
            }),
            geometry: Some(json!({
                "type": "Polygon",
                "coordinates": [[[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0], [0.0, 0.0]]]
            })),
            properties: {
                let mut m = Map::new();
                m.insert("name".into(), json!("地块A"));
                m.insert("score".into(), json!(9.0));
                m
            },
            state: FeatureSyncState::Unchanged,
        }];
        let mut session = EditLayerSession::from_loaded(
            "parcels",
            EditGeometryType::Polygon,
            "EPSG:4326",
            sample_fields(),
            EditSourceKind::DatabaseTable {
                connection_id: "conn1".into(),
                schema: "public".into(),
                table: "parcels".into(),
                geometry_column: "geom".into(),
                primary_keys: vec!["id".into()],
                srid: Some(4326),
            },
            loaded,
        )
        .unwrap();

        assert!(session.can_write_back().0);

        // Move vertex 0 -> keeps closing vertex 4 synced
        session.move_vertex(0, 0, 0, [1.0, 1.0]).unwrap();
        let ring = session.features[0].geometry.as_ref().unwrap()["coordinates"][0]
            .as_array()
            .unwrap();
        assert_eq!(ring[0], json!([1.0, 1.0]));
        assert_eq!(ring[4], json!([1.0, 1.0]));
        assert_eq!(session.features[0].state, FeatureSyncState::Updated);

        // Insert vertex & adjust edge
        session.insert_vertex(0, 0, 1, [10.0, 5.0]).unwrap();
        assert_eq!(
            session.features[0].geometry.as_ref().unwrap()["coordinates"][0]
                .as_array()
                .unwrap()
                .len(),
            6
        );
        session.adjust_edge(0, 0, 0, 0.0, 1.0).unwrap();
        let ring2 = session.features[0].geometry.as_ref().unwrap()["coordinates"][0]
            .as_array()
            .unwrap();
        assert_eq!(ring2[0], json!([1.0, 2.0]));
        assert_eq!(ring2[5], json!([1.0, 2.0]));

        // Add new feature -> inherits defaults
        let added_idx = session
            .add_feature(
                json!({
                    "type": "Polygon",
                    "coordinates": [[[20.0, 20.0], [25.0, 20.0], [25.0, 25.0], [20.0, 20.0]]]
                }),
                None,
            )
            .unwrap();
        assert_eq!(session.features[added_idx].properties["name"], json!("未命名"));
        assert_eq!(session.features[added_idx].state, FeatureSyncState::Inserted);

        // Delete loaded feature -> tombstoned
        session.delete_feature(0).unwrap();
        assert_eq!(session.deleted_features.len(), 1);
        assert_eq!(session.diff_summary().deleted_count, 1);
        assert_eq!(session.diff_summary().inserted_count, 1);

        // Undo delete restores loaded feature
        assert!(session.undo());
        assert_eq!(session.deleted_features.len(), 0);
        assert_eq!(session.features.len(), 2);

        // Redo delete tombstones again
        assert!(session.redo());
        assert_eq!(session.deleted_features.len(), 1);
        assert_eq!(session.features.len(), 1);

        // replace_geometry participates in undo/redo & sync state
        let replacement = json!({
            "type": "Polygon",
            "coordinates": [[[21.0, 21.0], [26.0, 21.0], [26.0, 26.0], [21.0, 21.0]]]
        });
        session.replace_geometry(0, Some(replacement.clone())).unwrap();
        assert_eq!(session.features[0].geometry, Some(replacement));
        assert!(session.undo());
    }

    #[test]
    fn detects_bowtie_self_intersection_and_unclosed_rings() {
        let bowtie = json!({
            "type": "Polygon",
            "coordinates": [[[0.0, 0.0], [10.0, 10.0], [10.0, 0.0], [0.0, 10.0], [0.0, 0.0]]]
        });
        let res = validate_edit_geometry(&bowtie, Some(EditGeometryType::Polygon));
        assert!(!res.valid);
        assert!(res.reasons.iter().any(|r| r.contains("自相交")));

        let unclosed = json!({
            "type": "Polygon",
            "coordinates": [[[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]]]
        });
        let res2 = validate_edit_geometry(&unclosed, Some(EditGeometryType::Polygon));
        assert!(!res2.valid);
        assert!(res2.reasons.iter().any(|r| r.contains("闭合")));
    }

    #[test]
    fn clear_history_clears_undo_and_redo_without_mutating_state() {
        let loaded = vec![EditFeature {
            client_id: "orig_1".into(),
            fid: Some(1),
            primary_key_values: Some({
                let mut m = Map::new();
                m.insert("id".into(), json!(1));
                m
            }),
            geometry: Some(json!({
                "type": "Point",
                "coordinates": [10.0, 20.0]
            })),
            properties: {
                let mut m = Map::new();
                m.insert("name".into(), json!("点A"));
                m.insert("score".into(), json!(5.0));
                m
            },
            state: FeatureSyncState::Unchanged,
        }];
        let mut session = EditLayerSession::from_loaded(
            "points",
            EditGeometryType::Point,
            "EPSG:4326",
            sample_fields(),
            EditSourceKind::DatabaseTable {
                connection_id: "conn1".into(),
                schema: "public".into(),
                table: "points".into(),
                geometry_column: "geom".into(),
                primary_keys: vec!["id".into()],
                srid: Some(4326),
            },
            loaded,
        )
        .unwrap();

        session.move_feature(0, 1.5, -2.5).unwrap();
        let added_idx = session
            .add_feature(json!({ "type": "Point", "coordinates": [30.0, 40.0] }), None)
            .unwrap();
        assert_eq!(added_idx, 1);
        session.delete_feature(0).unwrap();

        assert!(session.undo());
        assert!(session.can_undo());
        assert!(session.can_redo());

        let expected_features = session.features.clone();
        let expected_fields = session.fields.clone();
        let expected_source = session.source.clone();
        let expected_deleted = session.deleted_features.clone();

        session.clear_history();

        assert!(!session.can_undo());
        assert!(!session.can_redo());
        assert!(!session.undo());
        assert!(!session.redo());
        assert_eq!(session.features, expected_features);
        assert_eq!(session.fields, expected_fields);
        assert_eq!(session.source, expected_source);
        assert_eq!(session.deleted_features, expected_deleted);
    }

    #[test]
    fn export_geojson_fast_path_applies_china_crs_and_target_layer_name() {
        assert_eq!(
            parse_china_custom_crs("EPSG:GCJ02"),
            Some(crate::china_crs::ChinaCrsKind::GCJ02)
        );
        assert_eq!(
            parse_china_custom_crs("bd-09"),
            Some(crate::china_crs::ChinaCrsKind::BD09)
        );
        assert!(is_wgs84_like_crs("EPSG:4490"));

        let mut session = EditLayerSession::new_layer(
            "orig_layer",
            EditGeometryType::Point,
            "EPSG:4326",
            sample_fields(),
        )
        .unwrap();
        session
            .add_feature(
                json!({ "type": "Point", "coordinates": [116.397428, 39.90923] }),
                None,
            )
            .unwrap();

        let tmp_dir = std::env::temp_dir().join(format!(
            "dbstudio-layer-edit-geojson-fast-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&tmp_dir).unwrap();
        let out_path = tmp_dir.join("shifted.geojson");

        let res = export_edited_layer_to_file(
            &session,
            &out_path.to_string_lossy(),
            None,
            Some("renamed_layer"),
            Some("EPSG:4326"),
            Some("EPSG:GCJ02"),
            None,
            None,
        )
        .unwrap();
        assert_eq!(res.feature_count, 1);

        let parsed: Value =
            serde_json::from_str(&std::fs::read_to_string(&out_path).unwrap()).unwrap();
        assert_eq!(parsed["name"], json!("renamed_layer"));
        assert_eq!(
            parsed["crs"]["properties"]["name"],
            json!("urn:ogc:def:crs:EPSG::4326")
        );
        let coords = parsed["features"][0]["geometry"]["coordinates"]
            .as_array()
            .unwrap();
        let (exp_x, exp_y) = crate::china_crs::wgs84_to_gcj02(116.397428, 39.90923);
        assert!((coords[0].as_f64().unwrap() - exp_x).abs() < 1e-9);
        assert!((coords[1].as_f64().unwrap() - exp_y).abs() < 1e-9);

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }
}
