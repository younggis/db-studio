//! OpenAI-compatible JSON Schema definitions for all implemented GIS Agent tools.
//! Used by the closed-loop ReAct engine (`react_loop.rs`) for native Function Calling.

use ai_core::ToolFunctionDef;
use serde_json::{json, Value};

use crate::implemented_tool_descriptors;

fn schema_for_tool(name: &str) -> Value {
    match name {
        "gis_inspect" | "gis_check_geometry" | "gis_fix_geometry"
        | "gis_centroid" | "gis_convex_hull" | "gis_multipart_to_singlepart"
        | "gis_polygons_to_lines" | "gis_lines_to_polygons" | "gis_minimum_bounding_box"
        | "gis_voronoi" | "gis_delaunay_triangulation" | "gis_detect_encoding" => json!({
            "type": "object",
            "properties": {
                "sourceHandle": { "type": "string", "description": "图层句柄 ID，如 L1 或 T1" }
            },
            "required": ["sourceHandle"]
        }),
        "gis_calc_geometry" => json!({
            "type": "object",
            "properties": {
                "sourceHandle": { "type": "string", "description": "图层句柄 ID，如 L1 或 T1" },
                "statsOnly": {
                    "type": "boolean",
                    "description": "设为 true 时仅统计全量总面积/总长度，不生成新的临时副本图层（用于验证或回答统计问题，避免图层列表重复）；仅当下游需要按 area_m2/length_m 筛选或用户要求保存含面积字段图层时设为 false。"
                }
            },
            "required": ["sourceHandle"]
        }),
        "gis_preview" => json!({
            "type": "object",
            "properties": {
                "sourceHandle": { "type": "string", "description": "图层句柄 ID，如 L1 或 T1" },
                "limit": { "type": "integer", "description": "预览样本行数（1-20，默认 5）" }
            },
            "required": ["sourceHandle"]
        }),
        "gis_attribute_filter" => json!({
            "type": "object",
            "properties": {
                "sourceHandle": { "type": "string", "description": "输入图层句柄（如 L1、T1）" },
                "where": { "type": "string", "description": "属性过滤表达式（只允许使用真实存在的字段名，如 area_m2 > 500 或 name = '主干道'）" }
            },
            "required": ["sourceHandle", "where"]
        }),
        "gis_buffer" => json!({
            "type": "object",
            "properties": {
                "sourceHandle": { "type": "string", "description": "输入图层句柄" },
                "distanceMeters": { "type": "number", "description": "缓冲距离（单位：米；支持正数外扩或负数内缩）" },
                "capStyle": {
                    "type": "string",
                    "enum": ["round", "flat", "square"],
                    "description": "线端头样式：round(圆端头，默认)、flat(平端头，不外扩端点)、square(方端头)"
                }
            },
            "required": ["sourceHandle", "distanceMeters"]
        }),
        "gis_simplify" => json!({
            "type": "object",
            "properties": {
                "sourceHandle": { "type": "string", "description": "输入图层句柄" },
                "tolerance": { "type": "number", "description": "抽稀容差（米）" }
            },
            "required": ["sourceHandle"]
        }),
        "gis_split_lines" => json!({
            "type": "object",
            "properties": {
                "sourceHandle": { "type": "string", "description": "输入线图层句柄（后台自动投影至米制 UTM 并还原）" },
                "segmentLengthMeters": { "type": "number", "description": "分段长度（米，如 1000 表示按 1km 分段）" }
            },
            "required": ["sourceHandle", "segmentLengthMeters"]
        }),
        "gis_points_along_lines" => json!({
            "type": "object",
            "properties": {
                "sourceHandle": { "type": "string", "description": "输入线图层句柄" },
                "segments": { "type": "integer", "description": "每段折线采样点分段数（1-50）" }
            },
            "required": ["sourceHandle"]
        }),
        "gis_clip" => json!({
            "type": "object",
            "properties": {
                "targetHandle": { "type": "string", "description": "被裁剪的目标图层句柄" },
                "maskHandle": { "type": "string", "description": "裁剪掩膜面图层句柄" }
            },
            "required": ["targetHandle", "maskHandle"]
        }),
        "gis_difference" => json!({
            "type": "object",
            "properties": {
                "sourceHandle": { "type": "string", "description": "被擦除的主图层句柄（如缓冲面 T1）" },
                "maskHandle": { "type": "string", "description": "用于减去/擦除的图层句柄（如原始面 L1）" }
            },
            "required": ["sourceHandle", "maskHandle"]
        }),
        "gis_intersect" | "gis_identity" | "gis_union" | "gis_sym_difference"
        | "gis_spatial_join" | "gis_nearest_neighbor" => json!({
            "type": "object",
            "properties": {
                "leftHandle": { "type": "string", "description": "左/主图层句柄" },
                "rightHandle": { "type": "string", "description": "右/叠加图层句柄" }
            },
            "required": ["leftHandle", "rightHandle"]
        }),
        "gis_spatial_filter" => json!({
            "type": "object",
            "properties": {
                "targetHandle": { "type": "string", "description": "目标图层句柄" },
                "predicateHandle": { "type": "string", "description": "空间筛选参考图层句柄" }
            },
            "required": ["targetHandle", "predicateHandle"]
        }),
        "gis_reproject" | "gis_define_projection" => json!({
            "type": "object",
            "properties": {
                "sourceHandle": { "type": "string", "description": "输入图层句柄" },
                "targetCrs": { "type": "string", "description": "目标坐标系，如 EPSG:4326、EPSG:3857、EPSG:4547" }
            },
            "required": ["sourceHandle", "targetCrs"]
        }),
        "gis_dissolve" | "gis_group_stats" => json!({
            "type": "object",
            "properties": {
                "sourceHandle": { "type": "string", "description": "输入图层句柄" },
                "groupField": { "type": "string", "description": "可选分组字段名" }
            },
            "required": ["sourceHandle"]
        }),
        "gis_spatial_sql" => json!({
            "type": "object",
            "properties": {
                "sourceHandle": { "type": "string", "description": "主输入图层句柄（如 L1、T1）" },
                "sql": { "type": "string", "description": "SQLite/SpatiaLite 只读 SELECT 语句，直接用句柄 ID 作为表名，如 SELECT * FROM L1 WHERE ST_Area(geometry, 1) >= 500" },
                "outputLabel": { "type": "string", "description": "可选输出图层中文名称" }
            },
            "required": ["sourceHandle", "sql"]
        }),
        "gis_micro_op" => json!({
            "type": "object",
            "properties": {
                "sourceHandle": { "type": "string", "description": "输入图层句柄" },
                "spec": { "type": "object", "description": "MicroOpSpec 逐要素评分/筛选规则对象" }
            },
            "required": ["sourceHandle", "spec"]
        }),
        "gis_calculate_field" => json!({
            "type": "object",
            "properties": {
                "sourceHandle": { "type": "string", "description": "输入图层句柄" },
                "fieldName": { "type": "string", "description": "新建或更新的字段名" },
                "expression": { "type": "string", "description": "字段计算表达式" }
            },
            "required": ["sourceHandle", "fieldName", "expression"]
        }),
        "gis_convert" => json!({
            "type": "object",
            "properties": {
                "sourceHandle": { "type": "string", "description": "要导出的图层句柄" },
                "outputPath": { "type": "string", "description": "输出文件完整路径" },
                "targetFormat": { "type": "string", "description": "目标格式：gpkg / geojson / shp / kml / csv" }
            },
            "required": ["sourceHandle", "outputPath", "targetFormat"]
        }),
        "gis_whitebox_search" => json!({
            "type": "object",
            "properties": {
                "keyword": { "type": "string", "description": "英文关键词（如 watershed / breach / flow / slope / curvature / viewshed / lidar）" },
                "toolName": { "type": "string", "description": "精确算子名（如 BreachDepressions），传入后返回该算子的完整参数定义" },
                "limit": { "type": "integer", "description": "最多返回的算子条数（默认 15，最大 40）" }
            }
        }),
        "gis_whitebox_run" => json!({
            "type": "object",
            "properties": {
                "toolName": { "type": "string", "description": "WhiteboxTools 算子名（如 BreachDepressions、D8FlowAccumulation、Viewshed），须先用 gis_whitebox_search 确认" },
                "sourceHandle": { "type": "string", "description": "主输入图层句柄（可选，若 params 中未显式指定 dem/input 则自动填充）" },
                "params": { "type": "object", "description": "算子参数键值对（不带 -- 前缀，值可直接传图层句柄 L1/T1，output 将自动沙箱化为临时图层）" },
                "outputExt": { "type": "string", "description": "可选输出扩展名（tif / shp / las / html，默认按算子自动推断）" }
            },
            "required": ["toolName"]
        }),
        _ => json!({
            "type": "object",
            "properties": {
                "sourceHandle": { "type": "string", "description": "输入图层句柄（如 L1 或 T1）" }
            }
        }),
    }
}

/// Build the OpenAI-compatible function tool list exposed to the ReAct loop.
pub fn react_tool_definitions() -> Vec<ToolFunctionDef> {
    implemented_tool_descriptors()
        .into_iter()
        .map(|desc| ToolFunctionDef {
            name: desc.name.to_string(),
            description: format!("[{}] {}", desc.risk.as_str(), desc.description),
            parameters: schema_for_tool(desc.name),
        })
        .collect()
}
