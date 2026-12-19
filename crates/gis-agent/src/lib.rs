//! Host-agnostic, controlled GIS AI Agent runtime in pure Rust.
//!
//! Covers all 54 controlled GIS tools from `@db-studio/gis-agent`:
//! - Core inspection & geometry repair (10 tools)
//! - Format conversion & DB import/export (9 tools)
//! - Vector overlay & spatial analysis (12 tools)
//! - Vector advanced & topology checks (13 tools)
//! - Raster terrain, hydrology & statistics (10 tools)

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RiskLevel {
    L1, // Read-only
    L2, // Local temp output
    L3, // Write / export / DB mutation (requires approval)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ToolCategory {
    Core,
    Data,
    Overlay,
    VectorAdvanced,
    Raster,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GisToolDescriptor {
    pub name: &'static str,
    pub category: ToolCategory,
    pub risk: RiskLevel,
    pub description: &'static str,
}

/// Complete registry of all 54 controlled GIS Agent tools.
pub fn all_tool_descriptors() -> Vec<GisToolDescriptor> {
    use RiskLevel::*;
    use ToolCategory::*;
    vec![
        // Core (10)
        GisToolDescriptor { name: "gis_inspect", category: Core, risk: L1, description: "检视矢量/栅格元数据、图层、字段、CRS 与范围" },
        GisToolDescriptor { name: "gis_preview", category: Core, risk: L1, description: "预览属性表与要素几何" },
        GisToolDescriptor { name: "gis_check_geometry", category: Core, risk: L1, description: "检测自相交、空几何等拓扑合法性问题" },
        GisToolDescriptor { name: "gis_detect_encoding", category: Core, risk: L1, description: "识别 DBF/GeoJSON/CSV 字符编码" },
        GisToolDescriptor { name: "gis_reproject", category: Core, risk: L2, description: "坐标系重投影与国内纠偏 (WGS84/GCJ02/BD09)" },
        GisToolDescriptor { name: "gis_fix_geometry", category: Core, risk: L2, description: "基于 GEOS MakeValid 修复无效几何" },
        GisToolDescriptor { name: "gis_simplify", category: Core, risk: L2, description: "Douglas-Peucker 几何抽稀" },
        GisToolDescriptor { name: "gis_split_lines", category: Core, risk: L2, description: "按定长或节点打断线要素" },
        GisToolDescriptor { name: "gis_multipart_to_singlepart", category: Core, risk: L2, description: "多部件几何炸开为单部件" },
        GisToolDescriptor { name: "gis_merge_layers", category: Core, risk: L2, description: "合并多个同 CRS 图层" },
        // Data & Transfer (9)
        GisToolDescriptor { name: "gis_calc_geometry", category: Data, risk: L2, description: "计算面积、长度、周长等几何指标" },
        GisToolDescriptor { name: "gis_attribute_filter", category: Data, risk: L2, description: "按安全 WHERE 条件筛选属性" },
        GisToolDescriptor { name: "gis_group_stats", category: Data, risk: L1, description: "按字段分组汇总统计" },
        GisToolDescriptor { name: "gis_convert", category: Data, risk: L3, description: "16+ 矢量格式互转（含字段映射）" },
        GisToolDescriptor { name: "gis_import_postgis", category: Data, risk: L3, description: "导入矢量图层至 PostGIS" },
        GisToolDescriptor { name: "gis_export_postgis", category: Data, risk: L3, description: "从 PostGIS 导出矢量文件" },
        GisToolDescriptor { name: "gis_import_database", category: Data, risk: L3, description: "导入矢量至任意空间数据库" },
        GisToolDescriptor { name: "gis_export_database", category: Data, risk: L3, description: "从任意空间数据库导出矢量" },
        GisToolDescriptor { name: "gis_import_sqlite", category: Data, risk: L3, description: "导入矢量至 SQLite / SpatiaLite" },
        // Overlay (12)
        GisToolDescriptor { name: "gis_clip", category: Overlay, risk: L2, description: "按掩膜图层裁剪" },
        GisToolDescriptor { name: "gis_intersect", category: Overlay, risk: L2, description: "图层求交叠加" },
        GisToolDescriptor { name: "gis_difference", category: Overlay, risk: L2, description: "擦除 / 求差集" },
        GisToolDescriptor { name: "gis_union", category: Overlay, risk: L2, description: "图层联合叠加" },
        GisToolDescriptor { name: "gis_dissolve", category: Overlay, risk: L2, description: "按属性融合几何" },
        GisToolDescriptor { name: "gis_buffer", category: Overlay, risk: L2, description: "米制缓冲区分析" },
        GisToolDescriptor { name: "gis_centroid", category: Overlay, risk: L2, description: "生成要素质心点" },
        GisToolDescriptor { name: "gis_convex_hull", category: Overlay, risk: L2, description: "生成凸包多边形" },
        GisToolDescriptor { name: "gis_voronoi", category: Overlay, risk: L2, description: "生成泰森多边形" },
        GisToolDescriptor { name: "gis_spatial_filter", category: Overlay, risk: L2, description: "STR-tree + GEOS 空间谓词筛选" },
        GisToolDescriptor { name: "gis_spatial_join", category: Overlay, risk: L2, description: "空间连接属性挂接" },
        GisToolDescriptor { name: "gis_nearest_neighbor", category: Overlay, risk: L2, description: "K 近邻空间匹配" },
        // Vector Advanced (13)
        GisToolDescriptor { name: "gis_define_projection", category: VectorAdvanced, risk: L2, description: "定义/指定图层 CRS" },
        GisToolDescriptor { name: "gis_join_attribute", category: VectorAdvanced, risk: L2, description: "属性表连接" },
        GisToolDescriptor { name: "gis_calculate_field", category: VectorAdvanced, risk: L2, description: "安全表达式字段计算" },
        GisToolDescriptor { name: "gis_xy_to_points", category: VectorAdvanced, risk: L2, description: "经纬度/XY 列转点图层" },
        GisToolDescriptor { name: "gis_points_along_lines", category: VectorAdvanced, risk: L2, description: "沿线按间距生成点" },
        GisToolDescriptor { name: "gis_create_grid", category: VectorAdvanced, risk: L2, description: "生成矩形渔网格网" },
        GisToolDescriptor { name: "gis_find_duplicates", category: VectorAdvanced, risk: L1, description: "查找几何或属性重复要素" },
        GisToolDescriptor { name: "gis_delete_duplicates", category: VectorAdvanced, risk: L2, description: "去除重复要素" },
        GisToolDescriptor { name: "gis_topology_check", category: VectorAdvanced, risk: L1, description: "拓扑质检（重叠/悬挂/重复/非法）" },
        GisToolDescriptor { name: "gis_identity", category: VectorAdvanced, risk: L2, description: "标识叠加分析" },
        GisToolDescriptor { name: "gis_sym_difference", category: VectorAdvanced, risk: L2, description: "对称差叠加分析" },
        GisToolDescriptor { name: "gis_split_line_at_point", category: VectorAdvanced, risk: L2, description: "按点位置打断线" },
        GisToolDescriptor { name: "gis_split_polygon_by_line", category: VectorAdvanced, risk: L2, description: "按线切割面要素" },
        // Raster (10)
        GisToolDescriptor { name: "gis_raster_terrain", category: Raster, risk: L2, description: "坡度/坡向/山体阴影/TRI/TPI/粗糙度" },
        GisToolDescriptor { name: "gis_raster_contour", category: Raster, risk: L2, description: "DEM 提取等高线" },
        GisToolDescriptor { name: "gis_vector_to_raster", category: Raster, risk: L2, description: "矢量栅格化" },
        GisToolDescriptor { name: "gis_raster_resample", category: Raster, risk: L2, description: "栅格重采样" },
        GisToolDescriptor { name: "gis_raster_mosaic", category: Raster, risk: L2, description: "多幅栅格镶嵌" },
        GisToolDescriptor { name: "gis_raster_reclassify", category: Raster, risk: L2, description: "流式多核栅格重分类" },
        GisToolDescriptor { name: "gis_raster_to_polygon", category: Raster, risk: L2, description: "栅格矢量化转多边形" },
        GisToolDescriptor { name: "gis_zonal_statistics", category: Raster, risk: L1, description: "按矢量分区统计栅格" },
        GisToolDescriptor { name: "gis_extract_raster_values", category: Raster, risk: L2, description: "点要素提取栅格像元值" },
        GisToolDescriptor { name: "gis_interpolate_raster", category: Raster, risk: L2, description: "IDW / 线性空间插值" },
    ]
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LayerHandle {
    pub id: String,
    pub path: String,
    pub label: String,
    pub is_temp: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalCheckpoint {
    pub id: String,
    pub tool_name: String,
    pub risk: RiskLevel,
    pub summary: String,
    pub approved: Option<bool>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentSession {
    pub id: String,
    pub handles: BTreeMap<String, LayerHandle>,
    pub checkpoints: Vec<ApprovalCheckpoint>,
    pub logs: Vec<String>,
}

impl AgentSession {
    pub fn new() -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            handles: BTreeMap::new(),
            checkpoints: Vec::new(),
            logs: Vec::new(),
        }
    }

    pub fn register_file(&mut self, path: impl Into<String>, label: impl Into<String>) -> LayerHandle {
        let idx = self.handles.len() + 1;
        let id = format!("L{idx}");
        let handle = LayerHandle {
            id: id.clone(),
            path: path.into(),
            label: label.into(),
            is_temp: false,
        };
        self.handles.insert(id, handle.clone());
        self.logs.push(format!("[scope] registered handle {} -> {}", handle.id, handle.label));
        handle
    }

    pub fn execute_core_tool(&mut self, tool_name: &str, handle_id: &str) -> Result<String, String> {
        let handle = self
            .handles
            .get(handle_id)
            .ok_or_else(|| format!("Unknown handle: {handle_id}"))?
            .clone();

        match tool_name {
            "gis_inspect" => {
                let info = gis_core::gdal_ffi::gdal_inspect(&gis_core::gdal_ffi::GdalInspectRequest {
                    path: handle.path,
                    open_options: Vec::new(),
                    gdal_bin: None,
                    env: BTreeMap::new(),
                })
                .map_err(|e| e.to_string())?;
                let summary = format!(
                    "Driver={} | Layers={} | First={}",
                    info.driver_short_name,
                    info.layers.len(),
                    info.layers.first().map(|l| l.name.as_str()).unwrap_or("-")
                );
                self.logs.push(format!("[gis_inspect] {summary}"));
                Ok(summary)
            }
            "gis_check_geometry" => {
                let res = gis_core::spatial_ops::geos_single_layer_op(
                    &gis_core::spatial_ops::GeosSingleLayerOpRequest {
                        operation: "check_geometry".into(),
                        input_path: handle.path,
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
                    },
                )
                .map_err(|e| e.to_string())?;
                let summary = format!(
                    "Checked {} features: {} invalid",
                    res.feature_count, res.invalid_count
                );
                self.logs.push(format!("[gis_check_geometry] {summary}"));
                Ok(summary)
            }
            other => {
                let desc = all_tool_descriptors()
                    .into_iter()
                    .find(|t| t.name == other)
                    .ok_or_else(|| format!("Unknown GIS tool: {other}"))?;
                if desc.risk == RiskLevel::L3 {
                    let cp = ApprovalCheckpoint {
                        id: Uuid::new_v4().to_string(),
                        tool_name: other.into(),
                        risk: RiskLevel::L3,
                        summary: format!("{} on {} ({})", desc.description, handle.id, handle.label),
                        approved: None,
                    };
                    let msg = format!("Queued L3 approval checkpoint for {other}");
                    self.checkpoints.push(cp);
                    self.logs.push(format!("[approval] {msg}"));
                    Ok(msg)
                } else {
                    Err(format!("Tool '{other}' is registered ({:?}) and ready for parameter binding.", desc.category))
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registers_all_54_gis_agent_tools() {
        let tools = all_tool_descriptors();
        assert_eq!(tools.len(), 54);
        assert!(tools.iter().any(|t| t.name == "gis_inspect"));
        assert!(tools.iter().any(|t| t.name == "gis_convert" && t.risk == RiskLevel::L3));
        assert!(tools.iter().any(|t| t.name == "gis_raster_reclassify"));
    }
}
