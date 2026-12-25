import { mkdir, writeFile } from "node:fs/promises";
import path from "node:path";
import { GdalService, PostgisPushdownError, RasterAnalysisService, SpatialAnalysisService, crsUnitOf, detectGisEncoding, findInvalidDbfUtf8Field, } from "@db-studio/gis";
import { ScopeGuard, datasetHandleFromInfo, datasetHandleFromRasterInfo, isRasterHandle } from "../scope.js";
import { sanitizePreviewForModel } from "../context.js";
import { schema, handleSchema, fieldMappingsSchema, requireString, optionalString, optionalNumber, optionalBoolean, stringArray, arrayNumbers, fieldMappings, resolveLocalHandle, handleFromAnalysis, createTempLayer, createTempRasterOutput, createTempVectorOutput, outcomeFromRasterTemp, outcomeFromVectorTemp, resolveRasterLocalHandle, resolveVectorLocalHandle, outcomeFromTemp, operationOptions, resolvePostgresConnection, inspectHandle, PREDICATES, resolvePredicate, aggregationsArg, csvCell, MUTATING_EXTENSIONS, convertFormat, } from "./common.js";
export function appendCoreTools(tools) {
    tools.push({
        name: "gis_inspect",
        description: "读取图层、字段、CRS、要素数、bbox 与编码元数据（只读）。",
        risk: "L1",
        inputSchema: schema({ handle: handleSchema }, ["handle"]),
        async execute(args, ctx) {
            const handle = ctx.guard.resolveHandle(requireString(args, "handle"));
            const data = await inspectHandle(handle, ctx);
            const warnings = Array.isArray(data.warnings) ? data.warnings.map(String) : [];
            const summary = data.source === "raster_file"
                ? `检查 ${handle.handleId}：栅格 ${String(data.width ?? "?")}×${String(data.height ?? "?")}，${String(data.bandCount ?? "?")} 波段，CRS ${String(data.crs ?? "unknown")}`
                : `检查 ${handle.handleId}：${String(data.geometryType ?? "Unknown")}，${String(data.featureCount ?? "?")} 要素，CRS ${String(data.crs ?? "unknown")}`;
            return {
                summary,
                data,
                warnings,
            };
        },
    });
    tools.push({
        name: "gis_preview",
        description: "预览图层前 N 行属性样本（最多 10 行，自动剥离几何坐标）。",
        risk: "L1",
        inputSchema: schema({
            handle: handleSchema,
            limit: { type: "integer", minimum: 1, maximum: 10 },
            acceptGarbledText: { type: "boolean" },
        }, ["handle"]),
        async execute(args, ctx) {
            const handleId = requireString(args, "handle");
            const { handle, filePath } = resolveLocalHandle(ctx, handleId);
            if (handle.kind === "postgis_table")
                throw new Error("gis_preview currently supports local files and temporary layers.");
            if (isRasterHandle(handle)) {
                const raster = await ctx.gdal.inspectRaster(filePath);
                const data = {
                    handle: handle.handleId,
                    kind: "raster",
                    driver: raster.driver,
                    format: raster.format,
                    width: raster.width,
                    height: raster.height,
                    bandCount: raster.bandCount,
                    bands: raster.bands,
                    crs: raster.crs,
                    bbox: raster.extent ? [raster.extent.minX, raster.extent.minY, raster.extent.maxX, raster.extent.maxY] : null,
                    fields: [],
                    warnings: raster.warnings ?? [],
                };
                return {
                    summary: `预览 ${handle.handleId}：栅格 ${raster.width}×${raster.height}，${raster.bandCount} 波段，CRS ${raster.crs ?? "unknown"}`,
                    data,
                    warnings: raster.warnings ?? [],
                };
            }
            const limit = Math.min(10, Math.max(1, Math.trunc(optionalNumber(args, "limit") ?? 5)));
            const preview = await ctx.gdal.previewAttributes(filePath, {
                limit,
                sourceLayer: handle.layerName,
                sourceEncoding: args.sourceEncoding ?? handle.metadata.encoding,
                acceptGarbledText: optionalBoolean(args, "acceptGarbledText"),
            });
            const data = sanitizePreviewForModel(preview, limit);
            return {
                summary: `预览 ${handle.handleId}：${limit} 行样本，字段 ${preview.fields.length} 个`,
                data,
                warnings: preview.warnings ?? [],
            };
        },
    });
    tools.push({
        name: "gis_check_geometry",
        description: "检查几何拓扑合法性并返回错误分类与样例（只读）。",
        risk: "L1",
        inputSchema: schema({
            handle: handleSchema,
            sampleLimit: { type: "integer", minimum: 1, maximum: 20 },
            acceptGarbledText: { type: "boolean" },
        }, ["handle"]),
        async execute(args, ctx) {
            const handleId = requireString(args, "handle");
            const { handle, filePath } = resolveLocalHandle(ctx, handleId);
            const sampleLimit = Math.min(20, Math.max(1, Math.trunc(optionalNumber(args, "sampleLimit") ?? 5)));
            const report = await ctx.gdal.checkGeometry(filePath, {
                sourceLayer: handle.layerName,
                sourceEncoding: handle.metadata.encoding,
                acceptGarbledText: optionalBoolean(args, "acceptGarbledText"),
                sampleLimit,
            });
            return {
                summary: `几何检查 ${handle.handleId}：${report.issueCount} 处非法几何`,
                data: {
                    handle: handle.handleId,
                    layer: report.layer,
                    featureCount: report.featureCount,
                    issueCount: report.issueCount,
                    geometryCounts: report.geometryCounts,
                    issues: report.issues.slice(0, sampleLimit).map((issue) => ({ reason: issue.reason.slice(0, 300), locations: issue.locations.slice(0, 5) })),
                    issuesTruncated: report.issuesTruncated || report.issues.length > sampleLimit,
                    warnings: report.warnings,
                },
                warnings: report.warnings ?? [],
            };
        },
    });
    tools.push({
        name: "gis_detect_encoding",
        description: "探测矢量文件字符编码并报告 DBF UTF-8 异常字段（只读）。",
        risk: "L1",
        inputSchema: schema({ handle: handleSchema }, ["handle"]),
        async execute(args, ctx) {
            const handleId = requireString(args, "handle");
            const { handle, filePath } = resolveLocalHandle(ctx, handleId);
            const encoding = await detectGisEncoding(filePath, handle.metadata.encoding);
            const invalidField = await findInvalidDbfUtf8Field(filePath).catch(() => undefined);
            const warnings = [
                ...(encoding.warnings ?? []),
                ...(invalidField ? [`DBF 字段 '${invalidField.fieldName}' 第 ${invalidField.recordNumber} 条记录包含非法 UTF-8 字节，建议修复编码后重试。`] : []),
            ];
            return {
                summary: `编码探测 ${handle.handleId}：${encoding.detectedEncoding ?? "unknown"}（${encoding.source}）${invalidField ? "，发现 DBF UTF-8 异常" : ""}`,
                data: {
                    handle: handle.handleId,
                    detectedEncoding: encoding.detectedEncoding,
                    declaredEncoding: encoding.declaredEncoding,
                    source: encoding.source,
                    confidence: encoding.confidence,
                    invalidDbfField: invalidField ?? null,
                    warnings,
                },
                warnings,
            };
        },
    });
    // B. Preprocessing (L2 temp)
    tools.push({
        name: "gis_reproject",
        description: "将图层重投影到目标 CRS，输出会话临时图层（L2）。",
        risk: "L2",
        inputSchema: schema({
            sourceHandle: handleSchema,
            targetCrs: { type: "string" },
            sourceCrs: { type: "string" },
        }, ["sourceHandle", "targetCrs"]),
        async execute(args, ctx) {
            const { handle, filePath } = resolveLocalHandle(ctx, requireString(args, "sourceHandle"));
            const targetCrs = requireString(args, "targetCrs");
            const { handle: output, result } = await createTempLayer(ctx, "gis_reproject", (outputPath) => ctx.analysis.reproject(filePath, outputPath, {
                targetCrs,
                sourceCrs: optionalString(args, "sourceCrs"),
                sourceLayer: handle.layerName,
                signal: ctx.signal,
                onProgress: (percent) => ctx.onProgress?.(percent),
            }));
            output.displayName = `${handle.displayName} · 重投影 ${targetCrs}`;
            return outcomeFromTemp("重投影", output, result, { targetCrs });
        },
    });
    tools.push({
        name: "gis_fix_geometry",
        description: "使用 MakeValid 修复非法几何，输出会话临时图层（L2）。",
        risk: "L2",
        inputSchema: schema({
            sourceHandle: handleSchema,
            dropEmpty: { type: "boolean" },
        }, ["sourceHandle"]),
        async execute(args, ctx) {
            const { handle, filePath } = resolveLocalHandle(ctx, requireString(args, "sourceHandle"));
            const { handle: output, result } = await createTempLayer(ctx, "gis_fix_geometry", (outputPath) => ctx.analysis.fixGeometry(filePath, outputPath, {
                sourceLayer: handle.layerName,
                dropEmpty: optionalBoolean(args, "dropEmpty"),
                signal: ctx.signal,
                onProgress: (percent) => ctx.onProgress?.(percent),
            }));
            return outcomeFromTemp("几何修复", output, result);
        },
    });
    tools.push({
        name: "gis_simplify",
        description: "按容差简化几何，可保留拓扑，输出临时图层（L2）。",
        risk: "L2",
        inputSchema: schema({
            sourceHandle: handleSchema,
            tolerance: { type: "number", exclusiveMinimum: 0 },
            preserveTopology: { type: "boolean" },
        }, ["sourceHandle", "tolerance"]),
        async execute(args, ctx) {
            const { handle, filePath } = resolveLocalHandle(ctx, requireString(args, "sourceHandle"));
            const tolerance = optionalNumber(args, "tolerance");
            if (tolerance === undefined)
                throw new Error("Argument 'tolerance' is required.");
            const { handle: output, result } = await createTempLayer(ctx, "gis_simplify", (outputPath) => ctx.analysis.simplify(filePath, outputPath, {
                sourceLayer: handle.layerName,
                tolerance,
                preserveTopology: optionalBoolean(args, "preserveTopology"),
                signal: ctx.signal,
                onProgress: (percent) => ctx.onProgress?.(percent),
            }));
            return outcomeFromTemp("几何简化", output, result, { tolerance });
        },
    });
    tools.push({
        name: "gis_split_lines",
        description: "按指定长度（米）将线要素切分为多段，每段不超过 segmentLengthMeters，末段保留余长；需要投影坐标系（地理坐标系会自动重投影），输出会话临时图层（L2）。",
        risk: "L2",
        inputSchema: schema({
            sourceHandle: handleSchema,
            segmentLengthMeters: { type: "number", exclusiveMinimum: 0, description: "每段最大长度（米），例如 1000 表示按 1km 分段" },
        }, ["sourceHandle", "segmentLengthMeters"]),
        async execute(args, ctx) {
            const { handle, filePath } = resolveLocalHandle(ctx, requireString(args, "sourceHandle"));
            const segmentLengthMeters = optionalNumber(args, "segmentLengthMeters");
            if (segmentLengthMeters === undefined)
                throw new Error("Argument 'segmentLengthMeters' is required.");
            const { handle: output, result } = await createTempLayer(ctx, "gis_split_lines", (outputPath) => ctx.analysis.splitLinesByLength(filePath, outputPath, {
                sourceLayer: handle.layerName,
                segmentLengthMeters,
                signal: ctx.signal,
                onProgress: (percent) => ctx.onProgress?.(percent),
            }));
            output.displayName = `${handle.displayName} · 按 ${segmentLengthMeters}m 分段`;
            return outcomeFromTemp("按长度分段", output, result, { segmentLengthMeters });
        },
    });
    tools.push({
        name: "gis_multipart_to_singlepart",
        description: "将多部件几何拆分为单部件要素，输出临时图层（L2）。",
        risk: "L2",
        inputSchema: schema({ sourceHandle: handleSchema }, ["sourceHandle"]),
        async execute(args, ctx) {
            const { handle, filePath } = resolveLocalHandle(ctx, requireString(args, "sourceHandle"));
            const { handle: output, result } = await createTempLayer(ctx, "gis_multipart_to_singlepart", (outputPath) => ctx.analysis.multipartToSinglepart(filePath, outputPath, {
                sourceLayer: handle.layerName,
                signal: ctx.signal,
                onProgress: (percent) => ctx.onProgress?.(percent),
            }));
            return outcomeFromTemp("多部件拆分", output, result);
        },
    });
    tools.push({
        name: "gis_merge_layers",
        description: "合并多个同 CRS 兼容图层，字段并集/交集可配置，输出临时图层（L2）。",
        risk: "L2",
        inputSchema: schema({
            sourceHandles: { type: "array", items: handleSchema, minItems: 2 },
            fieldUnionMode: { type: "string", enum: ["union", "intersection", "first"] },
        }, ["sourceHandles"]),
        async execute(args, ctx) {
            const handles = stringArray(args, "sourceHandles", true).map((id) => resolveLocalHandle(ctx, id));
            const mode = optionalString(args, "fieldUnionMode");
            if (mode && !["union", "intersection", "first"].includes(mode))
                throw new Error("fieldUnionMode must be union, intersection or first.");
            const { handle: output, result } = await createTempLayer(ctx, "gis_merge_layers", (outputPath) => ctx.analysis.mergeLayers(handles.map(({ handle, filePath }) => ({ path: filePath, sourceLayer: handle.layerName })), outputPath, {
                fieldUnionMode: mode ?? "union",
                signal: ctx.signal,
                onProgress: (percent) => ctx.onProgress?.(percent),
            }));
            return outcomeFromTemp("图层合并", output, result, { sourceHandles: handles.map(({ handle }) => handle.handleId) });
        },
    });
    // C. Overlay analysis (L2)
}
//# sourceMappingURL=descriptors-core.js.map