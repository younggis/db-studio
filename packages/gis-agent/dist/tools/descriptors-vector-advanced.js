import { mkdir, writeFile } from "node:fs/promises";
import path from "node:path";
import { GdalService, PostgisPushdownError, RasterAnalysisService, SpatialAnalysisService, crsUnitOf, detectGisEncoding, findInvalidDbfUtf8Field, } from "@db-studio/gis";
import { ScopeGuard, datasetHandleFromInfo, datasetHandleFromRasterInfo, isRasterHandle } from "../scope.js";
import { sanitizePreviewForModel } from "../context.js";
import { schema, handleSchema, fieldMappingsSchema, requireString, optionalString, optionalNumber, optionalBoolean, stringArray, arrayNumbers, fieldMappings, resolveLocalHandle, handleFromAnalysis, createTempLayer, createTempRasterOutput, createTempVectorOutput, outcomeFromRasterTemp, outcomeFromVectorTemp, resolveRasterLocalHandle, resolveVectorLocalHandle, outcomeFromTemp, operationOptions, resolvePostgresConnection, inspectHandle, PREDICATES, resolvePredicate, aggregationsArg, csvCell, MUTATING_EXTENSIONS, convertFormat, } from "./common.js";
export function appendVectorAdvancedTools(tools) {
    tools.push({
        name: "gis_define_projection",
        description: "仅给图层定义源 CRS（-a_srs），不转换坐标值；输出临时图层（L2）。",
        risk: "L2",
        inputSchema: schema({
            sourceHandle: handleSchema,
            crs: { type: "string", description: "要定义的 CRS，如 EPSG:4326" },
        }, ["sourceHandle", "crs"]),
        async execute(args, ctx) {
            const { handle, filePath } = resolveLocalHandle(ctx, requireString(args, "sourceHandle"));
            const crs = requireString(args, "crs");
            const { handle: output, result } = await createTempLayer(ctx, "gis_define_projection", (outputPath) => ctx.analysis.defineProjection(filePath, outputPath, {
                sourceLayer: handle.layerName,
                crs,
                signal: ctx.signal,
                onProgress: (percent) => ctx.onProgress?.(percent),
            }));
            return outcomeFromTemp("定义投影", output, result, { crs });
        },
    });
    tools.push({
        name: "gis_join_attribute",
        description: "按字段将连接图层属性表连接到目标图层（支持 left/inner join），保留目标几何并输出临时图层（L2）。",
        risk: "L2",
        inputSchema: schema({
            targetHandle: handleSchema,
            joinHandle: handleSchema,
            targetField: { type: "string" },
            joinField: { type: "string" },
            joinFields: { type: "array", items: { type: "string" } },
            joinFieldPrefix: { type: "string" },
            joinType: { type: "string", enum: ["left", "inner"] },
        }, ["targetHandle", "joinHandle", "targetField", "joinField"]),
        async execute(args, ctx) {
            const target = resolveLocalHandle(ctx, requireString(args, "targetHandle"));
            const join = resolveLocalHandle(ctx, requireString(args, "joinHandle"));
            const targetField = requireString(args, "targetField");
            const joinField = requireString(args, "joinField");
            const joinFields = args.joinFields === undefined ? undefined : stringArray(args, "joinFields");
            const { handle: output, result } = await createTempLayer(ctx, "gis_join_attribute", (outputPath) => ctx.analysis.attributeJoin(target.filePath, join.filePath, outputPath, {
                sourceLayer: target.handle.layerName,
                joinLayer: join.handle.layerName,
                targetField,
                joinField,
                joinFields,
                joinFieldPrefix: optionalString(args, "joinFieldPrefix"),
                joinType: optionalString(args, "joinType"),
                signal: ctx.signal,
                onProgress: (percent) => ctx.onProgress?.(percent),
            }));
            return outcomeFromTemp("属性连接", output, result, { targetField, joinField });
        },
    });
    tools.push({
        name: "gis_calculate_field",
        description: "计算字段（类似 ArcMap Calculate Field）：支持字段引用、数字/字符串常量、四则运算、比较/AND/OR/NOT、字符串拼接 || 以及 ROUND/ABS/COALESCE/LOWER/UPPER/LENGTH/TRIM/SUBSTR/REPLACE 等函数；输出临时图层（L2）。",
        risk: "L2",
        inputSchema: schema({
            sourceHandle: handleSchema,
            fieldName: { type: "string", description: "新增或覆盖的字段名" },
            expression: { type: "string", description: "安全表达式，例如 \"value\" * 2 或 LOWER(\"name\") || '-' || \"zone\"" },
        }, ["sourceHandle", "fieldName", "expression"]),
        async execute(args, ctx) {
            const { handle, filePath } = resolveLocalHandle(ctx, requireString(args, "sourceHandle"));
            const fieldName = requireString(args, "fieldName");
            const expression = requireString(args, "expression");
            const { handle: output, result } = await createTempLayer(ctx, "gis_calculate_field", (outputPath) => ctx.analysis.calculateField(filePath, outputPath, {
                sourceLayer: handle.layerName,
                fieldName,
                expression,
                signal: ctx.signal,
                onProgress: (percent) => ctx.onProgress?.(percent),
            }));
            return outcomeFromTemp("字段计算", output, result, { fieldName, expression });
        },
    });
    tools.push({
        name: "gis_xy_to_points",
        description: "将图层/CSV 中的 X、Y 字段转换为点图层（类似 XY Table to Point），默认 EPSG:4326；输出临时图层（L2）。",
        risk: "L2",
        inputSchema: schema({
            sourceHandle: handleSchema,
            xField: { type: "string" },
            yField: { type: "string" },
            targetCrs: { type: "string", description: "坐标字段所在 CRS，EPSG:<code>，默认 EPSG:4326" },
        }, ["sourceHandle", "xField", "yField"]),
        async execute(args, ctx) {
            const { handle, filePath } = resolveLocalHandle(ctx, requireString(args, "sourceHandle"));
            const xField = requireString(args, "xField");
            const yField = requireString(args, "yField");
            const targetCrs = optionalString(args, "targetCrs");
            const { handle: output, result } = await createTempLayer(ctx, "gis_xy_to_points", (outputPath) => ctx.analysis.xyToPoints(filePath, outputPath, {
                sourceLayer: handle.layerName,
                xField,
                yField,
                targetCrs,
                signal: ctx.signal,
                onProgress: (percent) => ctx.onProgress?.(percent),
            }));
            return outcomeFromTemp("XY 转点", output, result, { xField, yField, targetCrs: targetCrs ?? "EPSG:4326" });
        },
    });
    tools.push({
        name: "gis_points_along_lines",
        description: "沿投影坐标系下的线要素按指定间隔（米）生成点（类似 Generate Points Along Lines）；默认包含起点和终点，输出临时图层（L2）。",
        risk: "L2",
        inputSchema: schema({
            sourceHandle: handleSchema,
            intervalMeters: { type: "number", exclusiveMinimum: 0 },
            includeEndpoints: { type: "boolean", description: "默认 true：包含起点和终点；false 时仅生成内部等距点" },
            distanceFieldName: { type: "string" },
            indexFieldName: { type: "string" },
        }, ["sourceHandle", "intervalMeters"]),
        async execute(args, ctx) {
            const { handle, filePath } = resolveLocalHandle(ctx, requireString(args, "sourceHandle"));
            const intervalMeters = optionalNumber(args, "intervalMeters");
            if (intervalMeters === undefined)
                throw new Error("Argument 'intervalMeters' is required.");
            const { handle: output, result } = await createTempLayer(ctx, "gis_points_along_lines", (outputPath) => ctx.analysis.pointsAlongLines(filePath, outputPath, {
                sourceLayer: handle.layerName,
                intervalMeters,
                includeEndpoints: optionalBoolean(args, "includeEndpoints"),
                distanceFieldName: optionalString(args, "distanceFieldName"),
                indexFieldName: optionalString(args, "indexFieldName"),
                signal: ctx.signal,
                onProgress: (percent) => ctx.onProgress?.(percent),
            }));
            return outcomeFromTemp("沿线生成点", output, result, { intervalMeters });
        },
    });
    tools.push({
        name: "gis_create_grid",
        description: "在当前图层范围内创建米制规则格网（渔网/Fishnet），可设置正方形或矩形单元尺寸，输出带 row_index/col_index 的临时面图层（L2）。",
        risk: "L2",
        inputSchema: schema({
            sourceHandle: handleSchema,
            cellSizeMeters: { type: "number", exclusiveMinimum: 0 },
            cellWidthMeters: { type: "number", exclusiveMinimum: 0 },
            cellHeightMeters: { type: "number", exclusiveMinimum: 0 },
        }, ["sourceHandle"]),
        async execute(args, ctx) {
            const { handle, filePath } = resolveLocalHandle(ctx, requireString(args, "sourceHandle"));
            const cellSizeMeters = optionalNumber(args, "cellSizeMeters");
            const cellWidthMeters = optionalNumber(args, "cellWidthMeters");
            const cellHeightMeters = optionalNumber(args, "cellHeightMeters");
            const { handle: output, result } = await createTempLayer(ctx, "gis_create_grid", (outputPath) => ctx.analysis.createGrid(filePath, outputPath, {
                sourceLayer: handle.layerName,
                cellSizeMeters,
                cellWidthMeters,
                cellHeightMeters,
                signal: ctx.signal,
                onProgress: (percent) => ctx.onProgress?.(percent),
            }));
            return outcomeFromTemp("创建渔网", output, result);
        },
    });
    tools.push({
        name: "gis_find_duplicates",
        description: "按指定字段查找重复要素并输出重复记录（附带 duplicate_count 字段），只读输入的临时输出（L2）。",
        risk: "L2",
        inputSchema: schema({
            sourceHandle: handleSchema,
            fields: { type: "array", items: { type: "string" }, minItems: 1 },
        }, ["sourceHandle", "fields"]),
        async execute(args, ctx) {
            const { handle, filePath } = resolveLocalHandle(ctx, requireString(args, "sourceHandle"));
            const fields = stringArray(args, "fields", true);
            const { handle: output, result } = await createTempLayer(ctx, "gis_find_duplicates", (outputPath) => ctx.analysis.findDuplicates(filePath, outputPath, {
                sourceLayer: handle.layerName,
                fields,
                signal: ctx.signal,
                onProgress: (percent) => ctx.onProgress?.(percent),
            }));
            return outcomeFromTemp("查找重复要素", output, result, { fields });
        },
    });
    tools.push({
        name: "gis_delete_duplicates",
        description: "按指定字段去重，每组仅保留第一个或最后一个要素（keep=first/last），输出临时图层（L2）。",
        risk: "L2",
        inputSchema: schema({
            sourceHandle: handleSchema,
            fields: { type: "array", items: { type: "string" }, minItems: 1 },
            keep: { type: "string", enum: ["first", "last"] },
        }, ["sourceHandle", "fields"]),
        async execute(args, ctx) {
            const { handle, filePath } = resolveLocalHandle(ctx, requireString(args, "sourceHandle"));
            const fields = stringArray(args, "fields", true);
            const keep = optionalString(args, "keep");
            const { handle: output, result } = await createTempLayer(ctx, "gis_delete_duplicates", (outputPath) => ctx.analysis.deleteDuplicates(filePath, outputPath, {
                sourceLayer: handle.layerName,
                fields,
                keep,
                signal: ctx.signal,
                onProgress: (percent) => ctx.onProgress?.(percent),
            }));
            return outcomeFromTemp("去重", output, result, { fields, keep: keep ?? "first" });
        },
    });
    tools.push({
        name: "gis_topology_check",
        description: "本地矢量拓扑质检：检查空/非法几何、重复几何、指定字段重复属性、要素间重叠、线悬挂端点，返回质检统计报告（只读 L1）。",
        risk: "L1",
        inputSchema: schema({
            sourceHandle: handleSchema,
            rules: {
                type: "array",
                items: { type: "string", enum: ["duplicate_geometry", "duplicate_attributes", "overlap", "dangling"] },
            },
            fields: { type: "array", items: { type: "string" }, description: "duplicate_attributes 使用的字段，默认全部属性字段" },
        }, ["sourceHandle"]),
        async execute(args, ctx) {
            const { handle, filePath } = resolveLocalHandle(ctx, requireString(args, "sourceHandle"));
            const rules = args.rules === undefined
                ? undefined
                : stringArray(args, "rules");
            const fields = args.fields === undefined ? undefined : stringArray(args, "fields");
            const report = await ctx.analysis.topologyCheck(filePath, {
                sourceLayer: handle.layerName,
                rules,
                fields,
                signal: ctx.signal,
                onProgress: (percent) => ctx.onProgress?.(percent),
            });
            const warnings = report.warnings;
            return {
                summary: `拓扑质检 ${handle.handleId}：非法几何 ${report.invalidGeometryIssues}，重复几何 ${report.duplicateGeometryGroups} 组，重叠 ${report.overlappingPairs} 对，悬挂端点 ${report.danglingEndpoints} 个${report.rulesChecked.includes("duplicate_attributes") ? `，重复属性 ${report.duplicateAttributeGroups} 组` : ""}`,
                data: { ...report, handle: handle.handleId },
                warnings,
            };
        },
    });
    tools.push({
        name: "gis_identity",
        description: "Identity 叠置：将输入图层按 Identity 图层边界切分，内部继承 Identity 属性，外部保留输入属性，输出临时图层（L2）。",
        risk: "L2",
        inputSchema: schema({
            inputHandle: handleSchema,
            identityHandle: handleSchema,
            identityFields: { type: "array", items: { type: "string" } },
            joinFieldPrefix: { type: "string" },
        }, ["inputHandle", "identityHandle"]),
        async execute(args, ctx) {
            const input = resolveLocalHandle(ctx, requireString(args, "inputHandle"));
            const identity = resolveLocalHandle(ctx, requireString(args, "identityHandle"));
            const { handle: output, result } = await createTempLayer(ctx, "gis_identity", (outputPath) => ctx.analysis.identity(input.filePath, identity.filePath, outputPath, {
                sourceLayer: input.handle.layerName,
                identityLayer: identity.handle.layerName,
                identityFields: args.identityFields === undefined ? undefined : stringArray(args, "identityFields"),
                joinFieldPrefix: optionalString(args, "joinFieldPrefix"),
                signal: ctx.signal,
                onProgress: (percent) => ctx.onProgress?.(percent),
            }));
            return outcomeFromTemp("Identity 叠置", output, result);
        },
    });
    tools.push({
        name: "gis_sym_difference",
        description: "对称差（Symmetrical Difference）：输出只属于左侧或只属于右侧的几何部分，并保留对应侧属性，输出临时图层（L2）。",
        risk: "L2",
        inputSchema: schema({
            leftHandle: handleSchema,
            rightHandle: handleSchema,
            joinFieldPrefix: { type: "string" },
        }, ["leftHandle", "rightHandle"]),
        async execute(args, ctx) {
            const left = resolveLocalHandle(ctx, requireString(args, "leftHandle"));
            const right = resolveLocalHandle(ctx, requireString(args, "rightHandle"));
            const { handle: output, result } = await createTempLayer(ctx, "gis_sym_difference", (outputPath) => ctx.analysis.symDifference(left.filePath, right.filePath, outputPath, {
                sourceLayer: left.handle.layerName,
                rightLayer: right.handle.layerName,
                joinFieldPrefix: optionalString(args, "joinFieldPrefix"),
                signal: ctx.signal,
                onProgress: (percent) => ctx.onProgress?.(percent),
            }));
            return outcomeFromTemp("对称差", output, result);
        },
    });
    tools.push({
        name: "gis_split_line_at_point",
        description: "在点要素处分割线要素（Split Line at Point），输出被切分后的临时线图层（L2）。",
        risk: "L2",
        inputSchema: schema({
            lineHandle: handleSchema,
            pointHandle: handleSchema,
        }, ["lineHandle", "pointHandle"]),
        async execute(args, ctx) {
            const lines = resolveLocalHandle(ctx, requireString(args, "lineHandle"));
            const points = resolveLocalHandle(ctx, requireString(args, "pointHandle"));
            const { handle: output, result } = await createTempLayer(ctx, "gis_split_line_at_point", (outputPath) => ctx.analysis.splitLineAtPoint(lines.filePath, points.filePath, outputPath, {
                sourceLayer: lines.handle.layerName,
                pointLayer: points.handle.layerName,
                signal: ctx.signal,
                onProgress: (percent) => ctx.onProgress?.(percent),
            }));
            return outcomeFromTemp("线在点处分割", output, result);
        },
    });
    tools.push({
        name: "gis_split_polygon_by_line",
        description: "用线要素分割面要素（Split Polygon by Line），输出分割后的临时面图层（L2）。",
        risk: "L2",
        inputSchema: schema({
            polygonHandle: handleSchema,
            lineHandle: handleSchema,
        }, ["polygonHandle", "lineHandle"]),
        async execute(args, ctx) {
            const polygons = resolveLocalHandle(ctx, requireString(args, "polygonHandle"));
            const lines = resolveLocalHandle(ctx, requireString(args, "lineHandle"));
            const { handle: output, result } = await createTempLayer(ctx, "gis_split_polygon_by_line", (outputPath) => ctx.analysis.splitPolygonByLine(polygons.filePath, lines.filePath, outputPath, {
                sourceLayer: polygons.handle.layerName,
                lineLayer: lines.handle.layerName,
                signal: ctx.signal,
                onProgress: (percent) => ctx.onProgress?.(percent),
            }));
            return outcomeFromTemp("面被线分割", output, result);
        },
    });
    tools.push({
        name: "gis_delaunay_triangulation",
        description: "Delaunay 三角剖分：对源要素质心构建三角网，输出每个三角形作为面要素的临时图层（L2）。",
        risk: "L2",
        inputSchema: schema({ sourceHandle: handleSchema }, ["sourceHandle"]),
        async execute(args, ctx) {
            const source = resolveLocalHandle(ctx, requireString(args, "sourceHandle"));
            const { handle: output, result } = await createTempLayer(ctx, "gis_delaunay_triangulation", (outputPath) => ctx.analysis.delaunayTriangulation(source.filePath, outputPath, {
                sourceLayer: source.handle.layerName,
                signal: ctx.signal,
                onProgress: (percent) => ctx.onProgress?.(percent),
            }));
            return outcomeFromTemp("Delaunay 三角剖分", output, result);
        },
    });
    tools.push({
        name: "gis_polygons_to_lines",
        description: "面转线：提取面要素外环与内环边界，逐环输出线要素并追加 _ring_index 的临时图层（L2）。",
        risk: "L2",
        inputSchema: schema({ sourceHandle: handleSchema }, ["sourceHandle"]),
        async execute(args, ctx) {
            const source = resolveLocalHandle(ctx, requireString(args, "sourceHandle"));
            const { handle: output, result } = await createTempLayer(ctx, "gis_polygons_to_lines", (outputPath) => ctx.analysis.polygonsToLines(source.filePath, outputPath, {
                sourceLayer: source.handle.layerName,
                signal: ctx.signal,
                onProgress: (percent) => ctx.onProgress?.(percent),
            }));
            return outcomeFromTemp("面转线", output, result);
        },
    });
    tools.push({
        name: "gis_lines_to_polygons",
        description: "线转面：将首尾闭合或可闭合的线要素连接成面要素，输出临时面图层（L2）。",
        risk: "L2",
        inputSchema: schema({ sourceHandle: handleSchema }, ["sourceHandle"]),
        async execute(args, ctx) {
            const source = resolveLocalHandle(ctx, requireString(args, "sourceHandle"));
            const { handle: output, result } = await createTempLayer(ctx, "gis_lines_to_polygons", (outputPath) => ctx.analysis.linesToPolygons(source.filePath, outputPath, {
                sourceLayer: source.handle.layerName,
                signal: ctx.signal,
                onProgress: (percent) => ctx.onProgress?.(percent),
            }));
            return outcomeFromTemp("线转面", output, result);
        },
    });
    tools.push({
        name: "gis_minimum_bounding_box",
        description: "最小外接矩形：为每个要素生成轴对齐最小外接矩形，并追加 mb_width / mb_height / mb_area 字段，输出临时面图层（L2）。",
        risk: "L2",
        inputSchema: schema({ sourceHandle: handleSchema }, ["sourceHandle"]),
        async execute(args, ctx) {
            const source = resolveLocalHandle(ctx, requireString(args, "sourceHandle"));
            const { handle: output, result } = await createTempLayer(ctx, "gis_minimum_bounding_box", (outputPath) => ctx.analysis.minimumBoundingBox(source.filePath, outputPath, {
                sourceLayer: source.handle.layerName,
                signal: ctx.signal,
                onProgress: (percent) => ctx.onProgress?.(percent),
            }));
            return outcomeFromTemp("最小外接矩形", output, result);
        },
    });
    // Local raster terrain analysis, conversion and interpolation (no PostGIS required).
}
//# sourceMappingURL=descriptors-vector-advanced.js.map