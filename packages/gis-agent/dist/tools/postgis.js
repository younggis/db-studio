import { mkdir, writeFile } from "node:fs/promises";
import path from "node:path";
import { GdalService, PostgisPushdownError, RasterAnalysisService, SpatialAnalysisService, crsUnitOf, detectGisEncoding, findInvalidDbfUtf8Field, } from "@db-studio/gis";
import { ScopeGuard, datasetHandleFromInfo, datasetHandleFromRasterInfo, isRasterHandle } from "../scope.js";
import { sanitizePreviewForModel } from "../context.js";
import { collectHandleRefsFromArgs, schema, handleSchema, fieldMappingsSchema, requireString, optionalString, optionalNumber, optionalBoolean, stringArray, arrayNumbers, fieldMappings, resolveLocalHandle, handleFromAnalysis, createTempLayer, createTempRasterOutput, createTempVectorOutput, outcomeFromRasterTemp, outcomeFromVectorTemp, resolveRasterLocalHandle, resolveVectorLocalHandle, outcomeFromTemp, operationOptions, resolvePostgresConnection, inspectHandle, PREDICATES, resolvePredicate, aggregationsArg, csvCell, MUTATING_EXTENSIONS, convertFormat, } from "./common.js";
export const POSTGIS_PUSHDOWN_TOOL_MAP = {
    gis_clip: {
        operation: "clip",
        handleIds: (args) => [requireString(args, "inputHandle"), requireString(args, "maskHandle")],
        compileArgs: () => ({}),
    },
    gis_intersect: {
        operation: "intersect",
        handleIds: (args) => [requireString(args, "leftHandle"), requireString(args, "rightHandle")],
        compileArgs: (args) => ({
            ...(args.keepFields !== undefined ? { keepFields: args.keepFields } : {}),
            ...(args.joinFieldPrefix !== undefined ? { joinFieldPrefix: args.joinFieldPrefix } : {}),
        }),
    },
    gis_difference: {
        operation: "difference",
        handleIds: (args) => [requireString(args, "inputHandle"), requireString(args, "eraseHandle")],
        compileArgs: () => ({}),
    },
    gis_union: {
        operation: "union",
        handleIds: (args) => [requireString(args, "leftHandle"), requireString(args, "rightHandle")],
        compileArgs: () => ({}),
    },
    gis_dissolve: {
        operation: "dissolve",
        handleIds: (args) => [requireString(args, "sourceHandle")],
        compileArgs: (args) => ({
            groupByFields: stringArray(args, "groupByFields"),
            ...(args.aggregations !== undefined ? { aggregations: args.aggregations } : {}),
        }),
    },
    gis_buffer: {
        operation: "buffer",
        handleIds: (args) => [requireString(args, "sourceHandle")],
        compileArgs: (args) => ({
            ...(args.distanceMeters !== undefined ? { distanceMeters: args.distanceMeters } : {}),
            ...(args.distanceField !== undefined ? { distanceField: args.distanceField } : {}),
            ...(args.dissolve !== undefined ? { dissolve: args.dissolve } : {}),
            ...(args.quadSegs !== undefined ? { quadSegs: args.quadSegs } : {}),
            ...(args.groupByFields !== undefined ? { groupByFields: args.groupByFields } : {}),
        }),
    },
    gis_centroid: {
        operation: "centroid",
        handleIds: (args) => [requireString(args, "sourceHandle")],
        compileArgs: (args) => (args.pointOnSurface !== undefined ? { pointOnSurface: args.pointOnSurface } : {}),
    },
    gis_convex_hull: {
        operation: "convex_hull",
        handleIds: (args) => [requireString(args, "sourceHandle")],
        compileArgs: (args) => (args.groupByField !== undefined ? { groupByField: args.groupByField } : {}),
    },
    gis_calc_geometry: {
        operation: "calc_geometry",
        handleIds: (args) => [requireString(args, "sourceHandle")],
        compileArgs: (args) => ({
            metrics: stringArray(args, "metrics", true),
            ...(args.outputFields !== undefined ? { outputFields: args.outputFields } : {}),
        }),
    },
    gis_attribute_filter: {
        operation: "attribute_filter",
        handleIds: (args) => [requireString(args, "sourceHandle")],
        compileArgs: (args) => ({ whereClause: requireString(args, "whereClause") }),
    },
    gis_spatial_filter: {
        operation: "spatial_filter",
        handleIds: (args) => [requireString(args, "targetHandle"), requireString(args, "predicateHandle")],
        compileArgs: (args) => ({
            predicate: resolvePredicate(args),
            ...(args.distanceMeters !== undefined ? { distanceMeters: args.distanceMeters } : {}),
        }),
    },
    gis_spatial_join: {
        operation: "spatial_join",
        handleIds: (args) => [requireString(args, "targetHandle"), requireString(args, "joinHandle")],
        compileArgs: (args) => ({
            predicate: resolvePredicate(args),
            ...(args.joinType !== undefined ? { joinType: args.joinType } : {}),
            ...(args.joinFields !== undefined ? { joinFields: args.joinFields } : {}),
            ...(args.joinFieldPrefix !== undefined ? { joinFieldPrefix: args.joinFieldPrefix } : {}),
            ...(args.distanceMeters !== undefined ? { distanceMeters: args.distanceMeters } : {}),
        }),
    },
    gis_nearest_neighbor: {
        operation: "nearest_neighbor",
        handleIds: (args) => [requireString(args, "targetHandle"), requireString(args, "nearHandle")],
        compileArgs: (args) => ({
            ...(args.k !== undefined ? { k: args.k } : {}),
            ...(args.maxDistanceMeters !== undefined ? { maxDistanceMeters: args.maxDistanceMeters } : {}),
            ...(args.nearFields !== undefined ? { nearFields: args.nearFields } : {}),
        }),
    },
    gis_group_stats: {
        operation: "group_stats",
        handleIds: (args) => [requireString(args, "sourceHandle")],
        compileArgs: (args) => ({
            groupByFields: stringArray(args, "groupByFields"),
            metrics: aggregationsArg(args) ?? [],
        }),
    },
    gis_merge_layers: {
        operation: "merge_layers",
        handleIds: (args) => stringArray(args, "sourceHandles", true),
        compileArgs: (args) => ({
            ...(args.fieldUnionMode !== undefined ? { fieldUnionMode: args.fieldUnionMode } : {}),
        }),
    },
};
export const POSTGIS_OUTPUT_SCHEMA_PROPERTIES = {
    outputMode: { type: "string", enum: ["local_file", "temp_table"], description: "PostGIS 下推输出：本地临时文件或数据库临时结果表" },
    outputTable: { type: "string", description: "outputMode=temp_table 时的结果表名" },
    outputSchema: { type: "string", description: "outputMode=temp_table 时的目标 schema（需已授权）" },
};
export function postgisTableRef(handle) {
    if (handle.kind !== "postgis_table") {
        throw new PostgisPushdownError(`句柄 ${handle.handleId} 不是 PostGIS 表句柄。`, "NOT_POSTGIS_HANDLE");
    }
    const schema = handle.schema?.trim() || "public";
    const table = handle.tableName?.trim();
    if (!table)
        throw new PostgisPushdownError(`PostGIS 句柄 ${handle.handleId} 缺少 tableName。`, "INVALID_HANDLE");
    if (!/^[A-Za-z_][A-Za-z0-9_$]*$/.test(schema) || !/^[A-Za-z_][A-Za-z0-9_$]*$/.test(table)) {
        throw new PostgisPushdownError("PostGIS schema/table 必须是合法 SQL 标识符。", "INVALID_IDENTIFIER");
    }
    const geometryColumn = handle.metadata.geometryColumn?.trim() || handle.layerName?.trim() || "geom";
    return {
        schema,
        table,
        geometryColumn,
        fields: handle.metadata.fields.map((field) => field.name),
    };
}
export async function maybeExecutePostgisTool(toolName, args, ctx) {
    const rawRefs = [];
    collectHandleRefsFromArgs(args, rawRefs);
    if (rawRefs.length === 0)
        return undefined;
    const resolvedRefs = rawRefs.map((handleId) => {
        try {
            return ctx.guard.resolveHandle(handleId);
        }
        catch {
            return undefined;
        }
    }).filter((handle) => Boolean(handle));
    if (!resolvedRefs.some((handle) => handle.kind === "postgis_table"))
        return undefined;
    const mapping = POSTGIS_PUSHDOWN_TOOL_MAP[toolName];
    return executePostgisTool(toolName, args, ctx, mapping);
}
export async function executePostgisTool(toolName, args, ctx, mapping) {
    if (!ctx.createPostgisExecutor) {
        throw new PostgisPushdownError("PostGIS 下推执行器未配置：需要由 Sidecar/宿主注入凭据解析与 PostGIS 查询执行器。", "EXECUTOR_NOT_CONFIGURED");
    }
    const orderedHandles = mapping.handleIds(args).map((handleId) => ctx.guard.resolveHandle(handleId));
    if (orderedHandles.some((handle) => handle.kind !== "postgis_table")) {
        throw new PostgisPushdownError("PostGIS 下推要求所有参与分析的句柄均为 PostGIS 表；混用本地文件/临时图层时请先统一导出或全部改为同一连接的表句柄。", "MIXED_SOURCE");
    }
    const connectionIds = new Set(orderedHandles.map((handle) => handle.connectionId));
    if (connectionIds.size !== 1 || !orderedHandles[0]?.connectionId) {
        throw new PostgisPushdownError("PostGIS 下推要求所有表句柄来自同一个已授权连接。", "CONNECTION_MISMATCH");
    }
    const connectionId = orderedHandles[0].connectionId;
    const schemas = new Set(orderedHandles.map((handle) => handle.schema?.trim() || "public"));
    if (schemas.size !== 1) {
        throw new PostgisPushdownError("PostGIS 下推要求所有表句柄位于同一 schema。", "SCHEMA_MISMATCH");
    }
    const schema = orderedHandles[0].schema?.trim() || "public";
    const outputModeRaw = optionalString(args, "outputMode") ?? "local_file";
    if (outputModeRaw !== "local_file" && outputModeRaw !== "temp_table") {
        throw new PostgisPushdownError("outputMode 必须是 local_file 或 temp_table。", "INVALID_ARGUMENT");
    }
    const outputMode = outputModeRaw;
    const targetSchema = outputMode === "temp_table"
        ? (optionalString(args, "outputSchema") ?? schema)
        : schema;
    if (!/^[A-Za-z_][A-Za-z0-9_$]*$/.test(targetSchema)) {
        throw new PostgisPushdownError("PostGIS 目标 schema 标识符无效。", "INVALID_IDENTIFIER");
    }
    ctx.guard.authorizeConnection(connectionId, outputMode === "temp_table" ? "read_write" : "read_only", schema);
    if (targetSchema !== schema) {
        ctx.guard.authorizeConnection(connectionId, "read_write", targetSchema);
    }
    if (!ctx.resolveConnection) {
        throw new Error("凭据注入器不可用：Sidecar 未配置加密凭据解析器。");
    }
    const connection = await ctx.resolveConnection(connectionId);
    if (!connection)
        throw new Error(`无法解析已授权连接 '${connectionId}' 的 PostGIS 凭据。`);
    const tableRefs = orderedHandles.map(postgisTableRef);
    const compileArgs = mapping.compileArgs(args);
    const executor = await ctx.createPostgisExecutor(connection);
    const startedAt = Date.now();
    try {
        if (outputMode === "temp_table") {
            const result = await ctx.analysis.executePostgisPushdown({
                operation: mapping.operation,
                inputs: tableRefs,
                args: compileArgs,
                output: {
                    kind: "temp_table",
                    schema: targetSchema,
                    ...(optionalString(args, "outputTable") ? { tableName: optionalString(args, "outputTable") } : {}),
                },
                executor,
                signal: ctx.signal,
                onProgress: (percent) => ctx.onProgress?.(percent),
                crsCode: orderedHandles[0]?.metadata.crsCode ?? null,
            });
            const tableRef = result.tempTable;
            return {
                summary: `PostGIS 下推 ${mapping.operation} 完成：已在 ${tableRef.schema}.${tableRef.table} 生成临时结果表`,
                data: {
                    pushdown: true,
                    operation: mapping.operation,
                    sql: result.sql,
                    tempTable: tableRef,
                    outputMode,
                    durationMs: result.durationMs,
                    warnings: result.warnings,
                },
                warnings: result.warnings,
            };
        }
        if (mapping.operation === "group_stats") {
            const result = await ctx.analysis.executePostgisPushdown({
                operation: mapping.operation,
                inputs: tableRefs,
                args: compileArgs,
                output: {
                    kind: "local_file",
                    outputPath: path.join(ctx.scope.sessionTempDir, `.postgis_${toolName}_${Date.now()}_${Math.random().toString(36).slice(2, 8)}.json`),
                    layerName: toolName.replace(/^gis_/, "postgis_"),
                },
                executor,
                signal: ctx.signal,
                onProgress: (percent) => ctx.onProgress?.(percent),
                crsCode: orderedHandles[0]?.metadata.crsCode ?? null,
            });
            const rows = result.rows ?? [];
            const columns = result.columns ?? (rows[0] ? Object.keys(rows[0]) : []);
            let outputPath;
            let exportedName;
            const csvName = optionalString(args, "outputCsvFilename");
            if (csvName) {
                const normalized = path.extname(csvName) ? csvName : `${csvName}.csv`;
                outputPath = ctx.guard.resolveExportPath(normalized);
                await mkdir(path.dirname(outputPath), { recursive: true });
                const header = columns.map(csvCell).join(",");
                const lines = rows.map((row) => columns.map((column) => csvCell(row[column])).join(","));
                await writeFile(outputPath, `\ufeff${[header, ...lines].join("\r\n")}\r\n`, "utf8");
                exportedName = path.basename(outputPath);
            }
            const tableRows = rows.slice(0, 100);
            return {
                summary: `PostGIS 下推分组统计完成：${rows.length} 行${exportedName ? `，已导出 ${exportedName}` : ""}`,
                data: {
                    pushdown: true,
                    operation: mapping.operation,
                    sql: result.sql,
                    columns,
                    rows: tableRows,
                    rowCount: rows.length,
                    truncated: rows.length > tableRows.length,
                    ...(exportedName ? { exportedFile: exportedName } : {}),
                },
                warnings: rows.length > tableRows.length ? ["仅前 100 行返回给模型；完整结果请导出 CSV。"] : [],
                ...(outputPath ? { outputPath } : {}),
            };
        }
        const handleId = ctx.guard.nextTempHandleId();
        const short = toolName.replace(/^gis_/, "").replace(/[^a-z0-9_]/gi, "_");
        const outputPath = ctx.guard.resolveTempPath(`${handleId}_postgis_${short}.gpkg`);
        const layerName = `${short}_${handleId}`;
        const pushed = await ctx.analysis.executePostgisPushdown({
            operation: mapping.operation,
            inputs: tableRefs,
            args: compileArgs,
            output: { kind: "local_file", outputPath, layerName },
            executor,
            signal: ctx.signal,
            onProgress: (percent) => ctx.onProgress?.(percent),
            crsCode: orderedHandles[0]?.metadata.crsCode ?? null,
        });
        const info = await ctx.gdal.inspect(outputPath);
        const handle = datasetHandleFromInfo(handleId, "temp_layer", outputPath, info, pushed.layerName ?? layerName);
        ctx.guard.registerTempLayer(handle);
        const warnings = [...pushed.warnings];
        const layer = info.layers.find((candidate) => candidate.name === handle.layerName) ?? info.layers[0];
        const featureCount = layer?.featureCount ?? pushed.featureCount;
        return {
            summary: `PostGIS 下推 ${mapping.operation} 完成：生成 ${handleId}（${featureCount ?? "?"} 要素，SQL 在数据库内执行）`,
            data: {
                pushdown: true,
                operation: mapping.operation,
                sql: pushed.sql,
                outputHandle: handleId,
                layerName: layer?.name ?? layerName,
                featureCount,
                geometryType: layer?.geometryType ?? null,
                crs: layer?.crs ?? pushed.crs,
                bbox: layer?.extent ? [layer.extent.minX, layer.extent.minY, layer.extent.maxX, layer.extent.maxY] : null,
                fields: (layer?.fields ?? []).map((field) => ({ name: field.name, type: field.type })),
                durationMs: Date.now() - startedAt,
                warnings,
            },
            warnings,
            outputHandle: handleId,
        };
    }
    finally {
        await executor.close?.().catch(() => undefined);
    }
}
//# sourceMappingURL=postgis.js.map