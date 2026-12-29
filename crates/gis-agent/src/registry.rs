//! The registry is immutable. Owned descriptor lists are only needed at API boundaries.
use super::{GisToolDescriptor, RiskLevel, ToolCategory};

pub fn tool_descriptor(name: &str) -> Option<&'static GisToolDescriptor> {
    tool_registry().iter().find(|t| t.name == name)
}

pub fn is_tool_implemented(name: &str) -> bool {
    tool_descriptor(name).is_some()
}

pub fn implemented_tool_descriptors() -> Vec<GisToolDescriptor> {
    tool_registry().to_vec()
}

pub fn all_tool_descriptors() -> Vec<GisToolDescriptor> {
    tool_registry().to_vec()
}

pub fn tool_registry() -> &'static [GisToolDescriptor] {
    use RiskLevel::*;
    use ToolCategory::*;
    &[
        // Core (10)
        GisToolDescriptor {
            name: "gis_inspect",
            category: Core,
            risk: L1,
            description: "检视矢量/栅格元数据、图层、字段、CRS 与范围",
        },
        GisToolDescriptor {
            name: "gis_preview",
            category: Core,
            risk: L1,
            description: "预览属性表与要素几何",
        },
        GisToolDescriptor {
            name: "gis_check_geometry",
            category: Core,
            risk: L1,
            description: "检测自相交、空几何等拓扑合法性问题",
        },
        GisToolDescriptor {
            name: "gis_detect_encoding",
            category: Core,
            risk: L1,
            description: "识别 DBF/GeoJSON/CSV 字符编码",
        },
        GisToolDescriptor {
            name: "gis_reproject",
            category: Core,
            risk: L2,
            description: "坐标系重投影与国内纠偏 (WGS84/GCJ02/BD09)",
        },
        GisToolDescriptor {
            name: "gis_fix_geometry",
            category: Core,
            risk: L2,
            description: "基于 GEOS MakeValid 修复无效几何",
        },
        GisToolDescriptor {
            name: "gis_simplify",
            category: Core,
            risk: L2,
            description: "Douglas-Peucker 几何抽稀",
        },
        GisToolDescriptor {
            name: "gis_split_lines",
            category: Core,
            risk: L2,
            description: "按定长或节点打断线要素",
        },
        GisToolDescriptor {
            name: "gis_multipart_to_singlepart",
            category: Core,
            risk: L2,
            description: "多部件几何炸开为单部件",
        },
        GisToolDescriptor {
            name: "gis_merge_layers",
            category: Core,
            risk: L2,
            description: "合并多个同 CRS 图层",
        },
        // Data & Transfer (9)
        GisToolDescriptor {
            name: "gis_calc_geometry",
            category: Data,
            risk: L2,
            description: "计算面积、长度、周长等几何指标",
        },
        GisToolDescriptor {
            name: "gis_attribute_filter",
            category: Data,
            risk: L2,
            description: "按安全 WHERE 条件筛选属性",
        },
        GisToolDescriptor {
            name: "gis_group_stats",
            category: Data,
            risk: L1,
            description: "按字段分组汇总统计",
        },
        GisToolDescriptor {
            name: "gis_convert",
            category: Data,
            risk: L3,
            description: "16+ 矢量格式互转（含字段映射）",
        },
        GisToolDescriptor {
            name: "gis_import_postgis",
            category: Data,
            risk: L3,
            description: "导入矢量图层至 PostGIS",
        },
        GisToolDescriptor {
            name: "gis_export_postgis",
            category: Data,
            risk: L3,
            description: "从 PostGIS 导出矢量文件",
        },
        GisToolDescriptor {
            name: "gis_import_database",
            category: Data,
            risk: L3,
            description: "导入矢量至任意空间数据库",
        },
        GisToolDescriptor {
            name: "gis_export_database",
            category: Data,
            risk: L3,
            description: "从任意空间数据库导出矢量",
        },
        GisToolDescriptor {
            name: "gis_import_sqlite",
            category: Data,
            risk: L3,
            description: "导入矢量至 SQLite / SpatiaLite",
        },
        // Overlay (12)
        GisToolDescriptor {
            name: "gis_clip",
            category: Overlay,
            risk: L2,
            description: "按掩膜图层裁剪",
        },
        GisToolDescriptor {
            name: "gis_intersect",
            category: Overlay,
            risk: L2,
            description: "图层求交叠加",
        },
        GisToolDescriptor {
            name: "gis_difference",
            category: Overlay,
            risk: L2,
            description: "擦除 / 求差集",
        },
        GisToolDescriptor {
            name: "gis_union",
            category: Overlay,
            risk: L2,
            description: "图层联合叠加",
        },
        GisToolDescriptor {
            name: "gis_dissolve",
            category: Overlay,
            risk: L2,
            description: "按属性融合几何",
        },
        GisToolDescriptor {
            name: "gis_buffer",
            category: Overlay,
            risk: L2,
            description: "米制缓冲区分裂（可选 capStyle=round|flat|square 控制线端点平/圆/方头）",
        },
        GisToolDescriptor {
            name: "gis_centroid",
            category: Overlay,
            risk: L2,
            description: "生成要素质心点",
        },
        GisToolDescriptor {
            name: "gis_convex_hull",
            category: Overlay,
            risk: L2,
            description: "生成凸包多边形",
        },
        GisToolDescriptor {
            name: "gis_voronoi",
            category: Overlay,
            risk: L2,
            description: "生成泰森多边形",
        },
        GisToolDescriptor {
            name: "gis_spatial_filter",
            category: Overlay,
            risk: L2,
            description: "STR-tree + GEOS 空间谓词筛选",
        },
        GisToolDescriptor {
            name: "gis_spatial_join",
            category: Overlay,
            risk: L2,
            description: "空间连接属性挂接",
        },
        GisToolDescriptor {
            name: "gis_nearest_neighbor",
            category: Overlay,
            risk: L2,
            description: "K 近邻空间匹配",
        },
        // Vector Advanced (13)
        GisToolDescriptor {
            name: "gis_define_projection",
            category: VectorAdvanced,
            risk: L2,
            description: "定义/指定图层 CRS",
        },
        GisToolDescriptor {
            name: "gis_join_attribute",
            category: VectorAdvanced,
            risk: L2,
            description: "属性表连接",
        },
        GisToolDescriptor {
            name: "gis_calculate_field",
            category: VectorAdvanced,
            risk: L2,
            description: "安全表达式字段计算",
        },
        GisToolDescriptor {
            name: "gis_xy_to_points",
            category: VectorAdvanced,
            risk: L2,
            description: "经纬度/XY 列转点图层",
        },
        GisToolDescriptor {
            name: "gis_points_along_lines",
            category: VectorAdvanced,
            risk: L2,
            description: "沿线按间距生成点",
        },
        GisToolDescriptor {
            name: "gis_create_grid",
            category: VectorAdvanced,
            risk: L2,
            description: "生成矩形渔网格网",
        },
        GisToolDescriptor {
            name: "gis_find_duplicates",
            category: VectorAdvanced,
            risk: L1,
            description: "查找几何或属性重复要素",
        },
        GisToolDescriptor {
            name: "gis_delete_duplicates",
            category: VectorAdvanced,
            risk: L2,
            description: "去除重复要素",
        },
        GisToolDescriptor {
            name: "gis_topology_check",
            category: VectorAdvanced,
            risk: L1,
            description: "拓扑质检（自相交/非法环/空几何）",
        },
        GisToolDescriptor {
            name: "gis_identity",
            category: VectorAdvanced,
            risk: L2,
            description: "标识叠加分析",
        },
        GisToolDescriptor {
            name: "gis_sym_difference",
            category: VectorAdvanced,
            risk: L2,
            description: "对称差叠加分析",
        },
        GisToolDescriptor {
            name: "gis_split_line_at_point",
            category: VectorAdvanced,
            risk: L2,
            description: "按点位置打断线",
        },
        GisToolDescriptor {
            name: "gis_split_polygon_by_line",
            category: VectorAdvanced,
            risk: L2,
            description: "按线切割面要素",
        },
        GisToolDescriptor {
            name: "gis_delaunay_triangulation",
            category: VectorAdvanced,
            risk: L2,
            description: "Delaunay 三角剖分 / 三角网构建",
        },
        GisToolDescriptor {
            name: "gis_polygons_to_lines",
            category: VectorAdvanced,
            risk: L2,
            description: "面要素提取边界线（面转线）",
        },
        GisToolDescriptor {
            name: "gis_lines_to_polygons",
            category: VectorAdvanced,
            risk: L2,
            description: "闭合折线生成多边形（线转面）",
        },
        GisToolDescriptor {
            name: "gis_minimum_bounding_box",
            category: VectorAdvanced,
            risk: L2,
            description: "生成要素最小外接矩形",
        },
        // Raster (10)
        GisToolDescriptor {
            name: "gis_raster_terrain",
            category: Raster,
            risk: L2,
            description: "坡度/坡向/山体阴影/TRI/TPI/粗糙度",
        },
        GisToolDescriptor {
            name: "gis_raster_contour",
            category: Raster,
            risk: L2,
            description: "DEM 提取等高线",
        },
        GisToolDescriptor {
            name: "gis_vector_to_raster",
            category: Raster,
            risk: L2,
            description: "矢量栅格化",
        },
        GisToolDescriptor {
            name: "gis_raster_resample",
            category: Raster,
            risk: L2,
            description: "栅格重采样",
        },
        GisToolDescriptor {
            name: "gis_raster_mosaic",
            category: Raster,
            risk: L2,
            description: "多幅栅格镶嵌",
        },
        GisToolDescriptor {
            name: "gis_raster_reclassify",
            category: Raster,
            risk: L2,
            description: "流式多核栅格重分类",
        },
        GisToolDescriptor {
            name: "gis_raster_to_polygon",
            category: Raster,
            risk: L2,
            description: "栅格矢量化转多边形",
        },
        GisToolDescriptor {
            name: "gis_zonal_statistics",
            category: Raster,
            risk: L1,
            description: "按矢量分区统计栅格",
        },
        GisToolDescriptor {
            name: "gis_extract_raster_values",
            category: Raster,
            risk: L2,
            description: "点要素提取栅格像元值",
        },
        GisToolDescriptor {
            name: "gis_interpolate_raster",
            category: Raster,
            risk: L2,
            description: "IDW / 线性空间插值",
        },
        // Spatial Harness Tier 2 / Tier 3 / Cartography (5)
        GisToolDescriptor {
            name: "gis_spatial_sql",
            category: Data,
            risk: L2,
            description: "受控只读空间 SQL 查询（本地走嵌入式 SQLite/OGR，有库自动下推 PostGIS）",
        },
        GisToolDescriptor {
            name: "gis_micro_op",
            category: VectorAdvanced,
            risk: L2,
            description: "沙箱化自定义空间微算子（分段衰减打分、几何细长度惩罚、规则筛选）",
        },
        GisToolDescriptor {
            name: "gis_map_auto_style",
            category: Core,
            risk: L1,
            description: "基于空间指纹自动生成专题分级设色与符号化方案",
        },
        GisToolDescriptor {
            name: "gis_map_render_preview",
            category: Core,
            risk: L1,
            description: "生成轻量无头地图预览快照用于视觉质检（Visual-in-the-Loop）",
        },
        GisToolDescriptor {
            name: "gis_map_export_highres",
            category: Core,
            risk: L3,
            description:
                "基于 PrintJobSpec 导出带底图、图例、比例尺与指北针的高清专题图（PNG/PDF/SVG）",
        },
        GisToolDescriptor {
            name: "gis_whitebox_search",
            category: Raster,
            risk: L1,
            description:
                "按需检索 WhiteboxTools 440+ 专业算子（水文/地形/LiDAR/遥感）并查询参数定义",
        },
        GisToolDescriptor {
            name: "gis_whitebox_run",
            category: Raster,
            risk: L2,
            description:
                "在工作集沙箱内受控执行 WhiteboxTools 算子（自动解析图层句柄并产出 T* 临时图层）",
        },
    ]
}

pub fn tool_produces_output(tool: &str) -> bool {
    matches!(
        tool,
        "gis_buffer"
            | "gis_simplify"
            | "gis_fix_geometry"
            | "gis_centroid"
            | "gis_convex_hull"
            | "gis_clip"
            | "gis_attribute_filter"
            | "gis_spatial_filter"
            | "gis_reproject"
            | "gis_merge_layers"
            | "gis_intersect"
            | "gis_difference"
            | "gis_union"
            | "gis_dissolve"
            | "gis_voronoi"
            | "gis_spatial_join"
            | "gis_identity"
            | "gis_sym_difference"
            | "gis_define_projection"
            | "gis_join_attribute"
            | "gis_calculate_field"
            | "gis_xy_to_points"
            | "gis_points_along_lines"
            | "gis_create_grid"
            | "gis_delete_duplicates"
            | "gis_split_line_at_point"
            | "gis_split_polygon_by_line"
            | "gis_split_lines"
            | "gis_multipart_to_singlepart"
            | "gis_raster_reclassify"
            | "gis_raster_terrain"
            | "gis_whitebox_run"
            | "gis_raster_contour"
            | "gis_vector_to_raster"
            | "gis_raster_resample"
            | "gis_raster_mosaic"
            | "gis_raster_to_polygon"
            | "gis_interpolate_raster"
            | "gis_calc_geometry"
            | "gis_nearest_neighbor"
            | "gis_delaunay_triangulation"
            | "gis_polygons_to_lines"
            | "gis_lines_to_polygons"
            | "gis_minimum_bounding_box"
            | "gis_spatial_sql"
            | "gis_micro_op"
    )
}
