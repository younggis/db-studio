import { mkdir, writeFile } from "node:fs/promises";
import path from "node:path";
import { GdalService, PostgisPushdownError, RasterAnalysisService, SpatialAnalysisService, crsUnitOf, detectGisEncoding, findInvalidDbfUtf8Field, } from "@db-studio/gis";
import { ScopeGuard, datasetHandleFromInfo, datasetHandleFromRasterInfo, isRasterHandle } from "../scope.js";
import { sanitizePreviewForModel } from "../context.js";
import { schema, handleSchema, fieldMappingsSchema, requireString, optionalString, optionalNumber, optionalBoolean, stringArray, arrayNumbers, fieldMappings, resolveLocalHandle, handleFromAnalysis, createTempLayer, createTempRasterOutput, createTempVectorOutput, outcomeFromRasterTemp, outcomeFromVectorTemp, resolveRasterLocalHandle, resolveVectorLocalHandle, outcomeFromTemp, operationOptions, resolvePostgresConnection, inspectHandle, PREDICATES, resolvePredicate, aggregationsArg, csvCell, MUTATING_EXTENSIONS, convertFormat, } from "./common.js";
export function appendOverlayTools(tools) {
    tools.push({
        name: "gis_clip",
        description: "用矢量掩膜裁剪输入图层（支持矢量与 DEM/GeoTIFF 等栅格图层），输出临时图层（L2）。",
        risk: "L2",
        inputSchema: schema({
            inputHandle: handleSchema,
            maskHandle: handleSchema,
        }, ["inputHandle", "maskHandle"]),
        async execute(args, ctx) {
            const input = resolveLocalHandle(ctx, requireString(args, "inputHandle"));
            const mask = resolveLocalHandle(ctx, requireString(args, "maskHandle"));
            if (isRasterHandle(input.handle)) {
                if (isRasterHandle(mask.handle)) {
                    throw new Error("栅格裁剪需要矢量掩膜图层，暂不支持栅格掩膜。");
                }
                const handleId = ctx.guard.nextTempHandleId();
                const outputPath = ctx.guard.resolveTempPath(`${handleId}_raster_clip.tif`);
                const info = await ctx.gdal.clipRaster(input.filePath, mask.filePath, outputPath, {
                    maskLayer: mask.handle.layerName,
                    signal: ctx.signal,
                });
                const handle = datasetHandleFromRasterInfo(handleId, "temp_layer", outputPath, info);
                ctx.guard.registerTempLayer(handle);
                const warnings = info.warnings ?? [];
                return {
                    summary: `裁剪完成：生成 ${handleId}（${path.basename(outputPath)}，栅格 ${info.width}×${info.height}，${info.bandCount} 波段，CRS ${info.crs ?? "unknown"}）`,
                    data: {
                        outputHandle: handleId,
                        kind: "raster",
                        width: info.width,
                        height: info.height,
                        bandCount: info.bandCount,
                        bands: info.bands,
                        driver: info.driver,
                        format: info.format,
                        crs: info.crs,
                        bbox: info.extent ? [info.extent.minX, info.extent.minY, info.extent.maxX, info.extent.maxY] : null,
                        warnings,
                    },
                    warnings,
                    outputHandle: handleId,
                };
            }
            if (isRasterHandle(mask.handle)) {
                throw new Error("矢量裁剪的掩膜不能是栅格文件。");
            }
            const { handle: output, result } = await createTempLayer(ctx, "gis_clip", (outputPath) => ctx.analysis.clip(input.filePath, mask.filePath, outputPath, {
                sourceLayer: input.handle.layerName,
                maskLayer: mask.handle.layerName,
                signal: ctx.signal,
                onProgress: (percent) => ctx.onProgress?.(percent),
            }));
            return outcomeFromTemp("裁剪", output, result);
        },
    });
    tools.push({
        name: "gis_intersect",
        description: "计算两个图层的几何交集并保留两侧属性，输出临时图层（L2）。",
        risk: "L2",
        inputSchema: schema({
            leftHandle: handleSchema,
            rightHandle: handleSchema,
            keepFields: { type: "array", items: { type: "string" } },
            joinFieldPrefix: { type: "string" },
        }, ["leftHandle", "rightHandle"]),
        async execute(args, ctx) {
            const left = resolveLocalHandle(ctx, requireString(args, "leftHandle"));
            const right = resolveLocalHandle(ctx, requireString(args, "rightHandle"));
            const keepFields = stringArray(args, "keepFields");
            const { handle: output, result } = await createTempLayer(ctx, "gis_intersect", (outputPath) => ctx.analysis.intersect(left.filePath, right.filePath, outputPath, {
                sourceLayer: left.handle.layerName,
                rightLayer: right.handle.layerName,
                keepFields: keepFields.length ? keepFields : undefined,
                joinFieldPrefix: optionalString(args, "joinFieldPrefix"),
                signal: ctx.signal,
                onProgress: (percent) => ctx.onProgress?.(percent),
            }));
            return outcomeFromTemp("相交", output, result);
        },
    });
    tools.push({
        name: "gis_difference",
        description: "从输入图层擦除 erase 图层覆盖部分，输出临时图层（L2）。",
        risk: "L2",
        inputSchema: schema({
            inputHandle: handleSchema,
            eraseHandle: handleSchema,
        }, ["inputHandle", "eraseHandle"]),
        async execute(args, ctx) {
            const input = resolveLocalHandle(ctx, requireString(args, "inputHandle"));
            const erase = resolveLocalHandle(ctx, requireString(args, "eraseHandle"));
            const { handle: output, result } = await createTempLayer(ctx, "gis_difference", (outputPath) => ctx.analysis.difference(input.filePath, erase.filePath, outputPath, {
                sourceLayer: input.handle.layerName,
                eraseLayer: erase.handle.layerName,
                signal: ctx.signal,
                onProgress: (percent) => ctx.onProgress?.(percent),
            }));
            return outcomeFromTemp("擦除（差异）", output, result);
        },
    });
    tools.push({
        name: "gis_union",
        description: "计算两个图层几何的并集，输出临时图层（L2）。",
        risk: "L2",
        inputSchema: schema({
            leftHandle: handleSchema,
            rightHandle: handleSchema,
        }, ["leftHandle", "rightHandle"]),
        async execute(args, ctx) {
            const left = resolveLocalHandle(ctx, requireString(args, "leftHandle"));
            const right = resolveLocalHandle(ctx, requireString(args, "rightHandle"));
            const { handle: output, result } = await createTempLayer(ctx, "gis_union", (outputPath) => ctx.analysis.union(left.filePath, right.filePath, outputPath, {
                sourceLayer: left.handle.layerName,
                rightLayer: right.handle.layerName,
                signal: ctx.signal,
                onProgress: (percent) => ctx.onProgress?.(percent),
            }));
            return outcomeFromTemp("联合", output, result);
        },
    });
    tools.push({
        name: "gis_dissolve",
        description: "按字段分组融合几何并可选聚合统计（ST_Union），输出临时图层（L2）。",
        risk: "L2",
        inputSchema: schema({
            sourceHandle: handleSchema,
            groupByFields: { type: "array", items: { type: "string" } },
            aggregations: {
                type: "array",
                items: {
                    type: "object",
                    properties: {
                        op: { type: "string", enum: ["count", "sum", "avg", "min", "max"] },
                        field: { type: "string" },
                        alias: { type: "string" },
                    },
                    required: ["op"],
                },
            },
        }, ["sourceHandle", "groupByFields"]),
        async execute(args, ctx) {
            const { handle, filePath } = resolveLocalHandle(ctx, requireString(args, "sourceHandle"));
            const groupByFields = stringArray(args, "groupByFields", true);
            const { handle: output, result } = await createTempLayer(ctx, "gis_dissolve", (outputPath) => ctx.analysis.dissolve(filePath, outputPath, {
                sourceLayer: handle.layerName,
                groupByFields,
                aggregations: aggregationsArg(args),
                signal: ctx.signal,
                onProgress: (percent) => ctx.onProgress?.(percent),
            }));
            return outcomeFromTemp("融合", output, result, { groupByFields });
        },
    });
    // D. Neighbourhood / geometry generation (L2)
    tools.push({
        name: "gis_buffer",
        description: "在投影坐标系下按米缓冲几何，可融合输出临时图层（L2）。线要素仅向两侧扩展、两端平齐不额外延伸时设置 capStyle='flat'；需要圆头时用 round，方头用 square。",
        risk: "L2",
        inputSchema: schema({
            sourceHandle: handleSchema,
            distanceMeters: { type: "number", minimum: 0 },
            distanceField: { type: "string" },
            dissolve: { type: "boolean" },
            quadSegs: { type: "integer", minimum: 1, maximum: 64 },
            capStyle: { type: "string", enum: ["round", "flat", "square"], description: "缓冲端头样式；'flat' 表示平端头，不向线段端点外延伸" },
            groupByFields: { type: "array", items: { type: "string" } },
        }, ["sourceHandle"]),
        async execute(args, ctx) {
            const { handle, filePath } = resolveLocalHandle(ctx, requireString(args, "sourceHandle"));
            const capStyle = optionalString(args, "capStyle");
            if (capStyle !== undefined && !["round", "flat", "square"].includes(capStyle)) {
                throw new Error("Argument 'capStyle' must be one of round, flat, square.");
            }
            const { handle: output, result } = await createTempLayer(ctx, "gis_buffer", (outputPath) => ctx.analysis.buffer(filePath, outputPath, {
                sourceLayer: handle.layerName,
                distanceMeters: optionalNumber(args, "distanceMeters"),
                distanceField: optionalString(args, "distanceField"),
                dissolve: optionalBoolean(args, "dissolve"),
                quadSegs: optionalNumber(args, "quadSegs"),
                groupByFields: stringArray(args, "groupByFields"),
                capStyle: capStyle,
                signal: ctx.signal,
                onProgress: (percent) => ctx.onProgress?.(percent),
            }));
            const distance = optionalNumber(args, "distanceMeters");
            const capLabel = capStyle === "flat" ? "平端头" : capStyle === "square" ? "方端头" : "圆端头";
            if (distance !== undefined) {
                output.displayName = `${handle.displayName} · ${distance}m 缓冲（${capLabel}）`;
            }
            else if (typeof args.distanceField === "string" && args.distanceField.trim()) {
                output.displayName = `${handle.displayName} · ${args.distanceField.trim()} 距离缓冲（${capLabel}）`;
            }
            return outcomeFromTemp("缓冲", output, result, capStyle ? { capStyle } : {});
        },
    });
    tools.push({
        name: "gis_centroid",
        description: "生成质心或表面点，输出临时图层（L2）。",
        risk: "L2",
        inputSchema: schema({
            sourceHandle: handleSchema,
            pointOnSurface: { type: "boolean" },
        }, ["sourceHandle"]),
        async execute(args, ctx) {
            const { handle, filePath } = resolveLocalHandle(ctx, requireString(args, "sourceHandle"));
            const { handle: output, result } = await createTempLayer(ctx, "gis_centroid", (outputPath) => ctx.analysis.centroid(filePath, outputPath, {
                sourceLayer: handle.layerName,
                pointOnSurface: optionalBoolean(args, "pointOnSurface"),
                signal: ctx.signal,
                onProgress: (percent) => ctx.onProgress?.(percent),
            }));
            return outcomeFromTemp("质心", output, result);
        },
    });
    tools.push({
        name: "gis_convex_hull",
        description: "生成凸包，可按字段分组，输出临时图层（L2）。",
        risk: "L2",
        inputSchema: schema({
            sourceHandle: handleSchema,
            groupByField: { type: "string" },
        }, ["sourceHandle"]),
        async execute(args, ctx) {
            const { handle, filePath } = resolveLocalHandle(ctx, requireString(args, "sourceHandle"));
            const { handle: output, result } = await createTempLayer(ctx, "gis_convex_hull", (outputPath) => ctx.analysis.convexHull(filePath, outputPath, {
                sourceLayer: handle.layerName,
                groupByField: optionalString(args, "groupByField"),
                signal: ctx.signal,
                onProgress: (percent) => ctx.onProgress?.(percent),
            }));
            return outcomeFromTemp("凸包", output, result);
        },
    });
    tools.push({
        name: "gis_voronoi",
        description: "生成泰森多边形（需 GEOS 3.12+/PostGIS 支持），输出临时图层（L2）。",
        risk: "L2",
        inputSchema: schema({
            sourceHandle: handleSchema,
            clipExtentHandle: handleSchema,
        }, ["sourceHandle"]),
        async execute(args, ctx) {
            const source = resolveLocalHandle(ctx, requireString(args, "sourceHandle"));
            const clipHandleId = optionalString(args, "clipExtentHandle");
            const clip = clipHandleId ? resolveLocalHandle(ctx, clipHandleId) : undefined;
            const { handle: output, result } = await createTempLayer(ctx, "gis_voronoi", (outputPath) => ctx.analysis.voronoi(source.filePath, outputPath, {
                sourceLayer: source.handle.layerName,
                clipExtentPath: clip?.filePath,
                clipExtentLayer: clip?.handle.layerName,
                signal: ctx.signal,
                onProgress: (percent) => ctx.onProgress?.(percent),
            }));
            return outcomeFromTemp("泰森多边形", output, result);
        },
    });
    // E. Spatial query & join (L1/L2)
    tools.push({
        name: "gis_spatial_filter",
        description: "按空间谓词（intersects/within/contains/dwithin 等）筛选目标图层，输出临时图层（L2）。",
        risk: "L2",
        inputSchema: schema({
            targetHandle: handleSchema,
            predicateHandle: handleSchema,
            predicate: { type: "string", enum: PREDICATES },
            distanceMeters: { type: "number", minimum: 0 },
        }, ["targetHandle", "predicateHandle", "predicate"]),
        async execute(args, ctx) {
            const target = resolveLocalHandle(ctx, requireString(args, "targetHandle"));
            const predicateLayer = resolveLocalHandle(ctx, requireString(args, "predicateHandle"));
            const predicate = resolvePredicate(args);
            const { handle: output, result } = await createTempLayer(ctx, "gis_spatial_filter", (outputPath) => ctx.analysis.spatialFilter(target.filePath, predicateLayer.filePath, outputPath, {
                sourceLayer: target.handle.layerName,
                predicateLayer: predicateLayer.handle.layerName,
                predicate,
                distanceMeters: optionalNumber(args, "distanceMeters"),
                signal: ctx.signal,
                onProgress: (percent) => ctx.onProgress?.(percent),
            }));
            return outcomeFromTemp("空间筛选", output, result, { predicate });
        },
    });
    tools.push({
        name: "gis_spatial_join",
        description: "空间连接目标与连接图层，支持 one_to_one/one_to_many 与字段前缀，输出临时图层（L2）。",
        risk: "L2",
        inputSchema: schema({
            targetHandle: handleSchema,
            joinHandle: handleSchema,
            predicate: { type: "string", enum: PREDICATES },
            joinType: { type: "string", enum: ["one_to_one", "one_to_many"] },
            joinFields: { type: "array", items: { type: "string" } },
            joinFieldPrefix: { type: "string" },
            distanceMeters: { type: "number", minimum: 0 },
        }, ["targetHandle", "joinHandle", "predicate"]),
        async execute(args, ctx) {
            const target = resolveLocalHandle(ctx, requireString(args, "targetHandle"));
            const join = resolveLocalHandle(ctx, requireString(args, "joinHandle"));
            const predicate = resolvePredicate(args);
            const joinType = optionalString(args, "joinType");
            if (joinType && !["one_to_one", "one_to_many"].includes(joinType))
                throw new Error("joinType must be one_to_one or one_to_many.");
            const { handle: output, result } = await createTempLayer(ctx, "gis_spatial_join", (outputPath) => ctx.analysis.spatialJoin(target.filePath, join.filePath, outputPath, {
                sourceLayer: target.handle.layerName,
                joinLayer: join.handle.layerName,
                predicate,
                joinType: joinType ?? "one_to_many",
                joinFields: stringArray(args, "joinFields").length ? stringArray(args, "joinFields") : undefined,
                joinFieldPrefix: optionalString(args, "joinFieldPrefix"),
                distanceMeters: optionalNumber(args, "distanceMeters"),
                signal: ctx.signal,
                onProgress: (percent) => ctx.onProgress?.(percent),
            }));
            return outcomeFromTemp("空间连接", output, result, { predicate, joinType: joinType ?? "one_to_many" });
        },
    });
    tools.push({
        name: "gis_nearest_neighbor",
        description: "在投影坐标系下查找每个目标要素最近的 k 个要素，输出临时图层（L2）。",
        risk: "L2",
        inputSchema: schema({
            targetHandle: handleSchema,
            nearHandle: handleSchema,
            k: { type: "integer", minimum: 1, maximum: 100 },
            maxDistanceMeters: { type: "number", minimum: 0 },
        }, ["targetHandle", "nearHandle"]),
        async execute(args, ctx) {
            const target = resolveLocalHandle(ctx, requireString(args, "targetHandle"));
            const near = resolveLocalHandle(ctx, requireString(args, "nearHandle"));
            const { handle: output, result } = await createTempLayer(ctx, "gis_nearest_neighbor", (outputPath) => ctx.analysis.nearestNeighbor(target.filePath, near.filePath, outputPath, {
                sourceLayer: target.handle.layerName,
                nearLayer: near.handle.layerName,
                k: optionalNumber(args, "k") ?? 1,
                maxDistanceMeters: optionalNumber(args, "maxDistanceMeters"),
                signal: ctx.signal,
                onProgress: (percent) => ctx.onProgress?.(percent),
            }));
            return outcomeFromTemp("最近邻", output, result);
        },
    });
    // F. Geometry metrics, attribute filter, group stats (L1/L2)
}
//# sourceMappingURL=descriptors-overlay.js.map