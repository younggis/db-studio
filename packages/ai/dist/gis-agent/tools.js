import { mkdir, writeFile } from "node:fs/promises";
import path from "node:path";
import { GdalService, PostgisPushdownError, SpatialAnalysisService, crsUnitOf, detectGisEncoding, findInvalidDbfUtf8Field, } from "@db-studio/gis";
import { ScopeGuard, datasetHandleFromInfo, datasetHandleFromRasterInfo, isRasterHandle } from "./scope.js";
import { sanitizePreviewForModel } from "./context.js";
const schema = (properties, required = []) => ({
    type: "object",
    properties,
    ...(required.length ? { required } : {}),
    additionalProperties: false,
});
const handleSchema = { type: "string", pattern: "^[LT][0-9]+$", description: "Dataset handle ID (e.g. L1 or T1)." };
const fieldMappingsSchema = {
    type: "array",
    items: {
        type: "object",
        properties: {
            source: { type: "string" },
            target: { type: "string" },
            targetType: { type: "string", enum: ["string", "integer", "integer64", "real", "date", "time", "datetime"] },
            include: { type: "boolean" },
        },
        required: ["source", "target"],
        additionalProperties: false,
    },
};
function requireString(args, key) {
    const value = args[key];
    if (typeof value !== "string" || !value.trim())
        throw new Error(`Argument '${key}' must be a non-empty string.`);
    return value.trim();
}
function optionalString(args, key) {
    const value = args[key];
    if (value === undefined || value === null || value === "")
        return undefined;
    if (typeof value !== "string")
        throw new Error(`Argument '${key}' must be a string.`);
    return value.trim();
}
function optionalNumber(args, key) {
    const value = args[key];
    if (value === undefined || value === null || value === "")
        return undefined;
    const number = Number(value);
    if (!Number.isFinite(number))
        throw new Error(`Argument '${key}' must be a finite number.`);
    return number;
}
function optionalBoolean(args, key) {
    const value = args[key];
    if (value === undefined || value === null || value === "")
        return undefined;
    if (typeof value !== "boolean")
        throw new Error(`Argument '${key}' must be a boolean.`);
    return value;
}
function stringArray(args, key, required = false) {
    const value = args[key];
    if (value === undefined || value === null) {
        if (required)
            throw new Error(`Argument '${key}' must be a non-empty string array.`);
        return [];
    }
    if (!Array.isArray(value) || value.some((item) => typeof item !== "string" || !item.trim())) {
        throw new Error(`Argument '${key}' must be a string array.`);
    }
    if (required && value.length === 0)
        throw new Error(`Argument '${key}' must be a non-empty string array.`);
    return value.map((item) => item.trim());
}
function fieldMappings(args) {
    const value = args.fieldMappings;
    if (value === undefined)
        return undefined;
    if (!Array.isArray(value))
        throw new Error("Argument 'fieldMappings' must be an array.");
    return value.map((entry) => {
        if (!entry || typeof entry !== "object")
            throw new Error("Each field mapping must be an object.");
        const record = entry;
        const source = requireString(record, "source");
        const target = requireString(record, "target");
        const targetType = optionalString(record, "targetType");
        const include = optionalBoolean(record, "include");
        return {
            source,
            target,
            ...(targetType ? { targetType } : {}),
            ...(include !== undefined ? { include } : {}),
        };
    });
}
function resolveLocalHandle(ctx, handleId) {
    const handle = ctx.guard.resolveHandle(handleId);
    if (handle.kind !== "local_file" && handle.kind !== "temp_layer") {
        throw new Error(`Handle ${handleId} is not a local file; this tool supports local files and temporary layers only.`);
    }
    const filePath = ctx.guard.resolveLocalPath(handleId);
    return { handle, filePath };
}
function handleFromAnalysis(handleId, outputPath, result) {
    return {
        handleId,
        kind: "temp_layer",
        displayName: path.basename(outputPath),
        resolvedPath: path.resolve(outputPath),
        layerName: result.layerName,
        metadata: {
            driver: path.extname(outputPath).toLowerCase() === ".gpkg" ? "GPKG" : "Unknown",
            geometryType: result.geometryType ?? "Unknown",
            featureCount: result.featureCount ?? 0,
            crsCode: result.crs,
            crsUnit: crsUnitOf(result.crs),
            bbox: result.extent ? [result.extent.minX, result.extent.minY, result.extent.maxX, result.extent.maxY] : null,
            fields: result.fields.map((field) => ({
                name: field.name,
                type: field.type,
                ...(field.width !== undefined ? { width: field.width } : {}),
            })),
        },
    };
}
async function createTempLayer(ctx, toolName, run) {
    const handleId = ctx.guard.nextTempHandleId();
    const short = toolName.replace(/^gis_/, "").replace(/[^a-z0-9_]/gi, "_");
    const outputPath = ctx.guard.resolveTempPath(`${handleId}_${short}.gpkg`);
    const result = await run(outputPath);
    const handle = handleFromAnalysis(handleId, outputPath, result);
    ctx.guard.registerTempLayer(handle);
    return { handle, result };
}
function outcomeFromTemp(toolName, handle, result, extra = {}) {
    return {
        summary: `${toolName} 完成：生成 ${handle.handleId}（${path.basename(handle.resolvedPath)}，${result.featureCount ?? "?"} 要素，CRS ${result.crs ?? "unknown"}）`,
        data: {
            outputHandle: handle.handleId,
            layerName: result.layerName,
            featureCount: result.featureCount,
            geometryType: result.geometryType,
            crs: result.crs,
            bbox: result.extent ? [result.extent.minX, result.extent.minY, result.extent.maxX, result.extent.maxY] : null,
            fields: result.fields.map((field) => ({ name: field.name, type: field.type })),
            warnings: result.warnings,
            ...extra,
        },
        warnings: result.warnings,
        outputHandle: handle.handleId,
    };
}
function operationOptions(ctx) {
    return {
        signal: ctx.signal,
        onProgress: (percent) => ctx.onProgress?.(percent),
    };
}
async function resolvePostgresConnection(ctx, connectionId, schemaName) {
    ctx.guard.authorizeConnection(connectionId, "read_write", schemaName);
    if (!ctx.resolveConnection)
        throw new Error("凭据注入器不可用：Sidecar 未配置加密凭据解析器。");
    const connection = await ctx.resolveConnection(connectionId);
    if (!connection)
        throw new Error(`无法解析已授权连接 '${connectionId}' 的凭据。`);
    return connection;
}
async function inspectHandle(handle, ctx) {
    if (handle.kind === "postgis_table") {
        const connectionId = handle.connectionId;
        if (!connectionId || !handle.tableName)
            throw new Error(`Handle ${handle.handleId} lacks connectionId/tableName.`);
        ctx.guard.authorizeConnection(connectionId, "read_only", handle.schema);
        const connection = await ctx.resolveConnection?.(connectionId);
        if (!connection)
            throw new Error("凭据注入器不可用：无法读取 PostGIS 表元数据。");
        const layer = await ctx.gdal.inspectPostgresTable(`${handle.schema ?? "public"}.${handle.tableName}`, connection);
        return {
            handle: handle.handleId,
            source: "postgis_table",
            table: `${handle.schema ?? "public"}.${handle.tableName}`,
            geometryType: layer.geometryType,
            crs: layer.crs,
            featureCount: layer.featureCount,
            bbox: layer.extent ? [layer.extent.minX, layer.extent.minY, layer.extent.maxX, layer.extent.maxY] : null,
            fields: layer.fields.map((field) => ({ name: field.name, type: field.type, width: field.width })),
        };
    }
    const { filePath } = resolveLocalHandle(ctx, handle.handleId);
    if (isRasterHandle(handle)) {
        const raster = await ctx.gdal.inspectRaster(filePath);
        return {
            handle: handle.handleId,
            source: "raster_file",
            driver: raster.driver,
            format: raster.format,
            width: raster.width,
            height: raster.height,
            bandCount: raster.bandCount,
            bands: raster.bands,
            crs: raster.crs,
            extent: raster.extent,
            bbox: raster.extent ? [raster.extent.minX, raster.extent.minY, raster.extent.maxX, raster.extent.maxY] : null,
            pixelSize: raster.pixelSize,
            fields: [],
            warnings: raster.warnings ?? [],
        };
    }
    const info = await ctx.gdal.inspect(filePath, { sourceEncoding: handle.metadata.encoding });
    const layer = handle.layerName
        ? info.layers.find((candidate) => candidate.name === handle.layerName) ?? info.layers[0]
        : info.layers[0];
    return {
        handle: handle.handleId,
        driver: info.driver,
        format: info.format,
        layer: layer?.name,
        layers: info.layers.map((entry) => entry.name),
        geometryType: layer?.geometryType ?? null,
        crs: layer?.crs ?? null,
        featureCount: layer?.featureCount ?? null,
        bbox: layer?.extent ? [layer.extent.minX, layer.extent.minY, layer.extent.maxX, layer.extent.maxY] : null,
        fields: (layer?.fields ?? []).map((field) => ({ name: field.name, type: field.type, width: field.width })),
        encoding: info.encoding?.detectedEncoding ?? null,
        warnings: info.warnings ?? [],
    };
}
const PREDICATES = ["intersects", "within", "contains", "crosses", "overlaps", "touches", "dwithin"];
function resolvePredicate(args) {
    const value = requireString(args, "predicate");
    if (!PREDICATES.includes(value))
        throw new Error(`predicate must be one of: ${PREDICATES.join(", ")}.`);
    return value;
}
function aggregationsArg(args) {
    const value = args.aggregations ?? args.metrics;
    if (value === undefined)
        return undefined;
    if (!Array.isArray(value))
        throw new Error("aggregations/metrics must be an array.");
    return value.map((entry) => {
        if (!entry || typeof entry !== "object")
            throw new Error("Each aggregation must be an object with op/field/alias.");
        const record = entry;
        const op = requireString(record, "op");
        if (!["count", "sum", "avg", "min", "max"].includes(op))
            throw new Error(`Unsupported aggregation op '${op}'.`);
        const field = optionalString(record, "field");
        const alias = optionalString(record, "alias");
        return { op, ...(field ? { field } : {}), ...(alias ? { alias } : {}) };
    });
}
function csvCell(value) {
    if (value === null || value === undefined)
        return "";
    const text = typeof value === "object" ? JSON.stringify(value) : String(value);
    return /[",\r\n]/.test(text) ? `"${text.replaceAll('"', '""')}"` : text;
}
const MUTATING_EXTENSIONS = new Set([".shp", ".tab", ".kml"]);
function convertFormat(args, sourceHandle) {
    const outputFilename = requireString(args, "outputFilename");
    const targetFormatRaw = optionalString(args, "targetFormat");
    let extension = path.extname(outputFilename).toLowerCase();
    if (targetFormatRaw) {
        const requested = targetFormatRaw.startsWith(".") ? targetFormatRaw.toLowerCase() : `.${targetFormatRaw.toLowerCase()}`;
        if (extension && extension !== requested) {
            throw new Error(`outputFilename extension '${extension}' does not match targetFormat '${requested}'.`);
        }
        extension = requested;
    }
    if (!extension)
        throw new Error(`targetFormat or an outputFilename extension is required for ${sourceHandle}.`);
    if (![".gpkg", ".geojson", ".shp", ".sqlite", ".kml", ".tab", ".csv", ".fgb", ".parquet", ".gml", ".gpx", ".mif", ".json"].includes(extension)) {
        throw new Error(`Unsupported output format '${extension}'.`);
    }
    const finalName = path.extname(outputFilename) ? outputFilename : `${outputFilename}${extension}`;
    return { extension, outputFilename: finalName };
}
export function createGisToolRegistry() {
    return new GisToolRegistry();
}
export class GisToolRegistry {
    tools = new Map();
    constructor() {
        for (const descriptor of buildToolDescriptors())
            this.tools.set(descriptor.name, descriptor);
    }
    list() {
        return [...this.tools.values()];
    }
    get(name) {
        return this.tools.get(name);
    }
    has(name) {
        return this.tools.has(name);
    }
    toOpenAiTools() {
        return this.list().map((tool) => ({
            type: "function",
            function: {
                name: tool.name,
                description: `${tool.description} [risk ${tool.risk}]`,
                parameters: tool.inputSchema,
            },
        }));
    }
    async execute(name, args, ctx) {
        const tool = this.tools.get(name);
        if (!tool)
            throw new Error(`Tool '${name}' is not registered in the controlled GIS toolset.`);
        if (!RASTER_AWARE_TOOLS.has(name)) {
            const refs = [];
            collectHandleRefsFromArgs(args, refs);
            for (const ref of refs) {
                let handle;
                try {
                    handle = ctx.guard.resolveHandle(ref);
                }
                catch {
                    continue;
                }
                if (isRasterHandle(handle)) {
                    throw new Error(`工具 '${name}' 仅支持矢量图层；栅格图层请使用 gis_inspect / gis_preview 查看元数据或使用 gis_clip 进行裁剪。`);
                }
            }
        }
        if (POSTGIS_PUSHDOWN_TOOL_MAP[name]) {
            const pushdown = await maybeExecutePostgisTool(name, args, ctx);
            if (pushdown)
                return pushdown;
        }
        return tool.execute(args, ctx);
    }
}
const RASTER_AWARE_TOOLS = new Set(["gis_inspect", "gis_preview", "gis_clip"]);
const POSTGIS_PUSHDOWN_TOOL_MAP = {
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
const POSTGIS_OUTPUT_SCHEMA_PROPERTIES = {
    outputMode: { type: "string", enum: ["local_file", "temp_table"], description: "PostGIS 下推输出：本地临时文件或数据库临时结果表" },
    outputTable: { type: "string", description: "outputMode=temp_table 时的结果表名" },
    outputSchema: { type: "string", description: "outputMode=temp_table 时的目标 schema（需已授权）" },
};
function collectHandleRefsFromArgs(value, output) {
    if (Array.isArray(value)) {
        for (const item of value)
            collectHandleRefsFromArgs(item, output);
        return;
    }
    if (!value || typeof value !== "object")
        return;
    for (const [key, entry] of Object.entries(value)) {
        if (/handle/i.test(key) && key.toLowerCase() !== "outputhandle") {
            const items = Array.isArray(entry) ? entry : [entry];
            for (const item of items) {
                if (typeof item === "string" && /^[LT]\d+$/.test(item))
                    output.push(item);
            }
        }
        else if (entry && typeof entry === "object" && !Array.isArray(entry)) {
            collectHandleRefsFromArgs(entry, output);
        }
    }
}
function postgisTableRef(handle) {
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
async function maybeExecutePostgisTool(toolName, args, ctx) {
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
async function executePostgisTool(toolName, args, ctx, mapping) {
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
function buildToolDescriptors() {
    const tools = [];
    // A. Read-only inspection (L1, auto-approved)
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
        }, ["handle"]),
        async execute(args, ctx) {
            const handleId = requireString(args, "handle");
            const { handle, filePath } = resolveLocalHandle(ctx, handleId);
            const sampleLimit = Math.min(20, Math.max(1, Math.trunc(optionalNumber(args, "sampleLimit") ?? 5)));
            const report = await ctx.gdal.checkGeometry(filePath, {
                sourceLayer: handle.layerName,
                sourceEncoding: handle.metadata.encoding,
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
    tools.push({
        name: "gis_calc_geometry",
        description: "在投影坐标系下计算面积/长度/周长指标并写入新字段，输出临时图层（L2）。",
        risk: "L2",
        inputSchema: schema({
            sourceHandle: handleSchema,
            metrics: {
                type: "array",
                items: { type: "string", enum: ["area_m2", "area_km2", "length_m", "perimeter_m"] },
                minItems: 1,
            },
            outputFields: { type: "object" },
        }, ["sourceHandle", "metrics"]),
        async execute(args, ctx) {
            const { handle, filePath } = resolveLocalHandle(ctx, requireString(args, "sourceHandle"));
            const metrics = stringArray(args, "metrics", true);
            for (const metric of metrics) {
                if (!["area_m2", "area_km2", "length_m", "perimeter_m"].includes(metric)) {
                    throw new Error(`Unsupported geometry metric '${metric}'.`);
                }
            }
            const outputFields = args.outputFields && typeof args.outputFields === "object" && !Array.isArray(args.outputFields)
                ? args.outputFields
                : undefined;
            const { handle: output, result } = await createTempLayer(ctx, "gis_calc_geometry", (outputPath) => ctx.analysis.calcGeometry(filePath, outputPath, {
                sourceLayer: handle.layerName,
                metrics,
                outputFields,
                signal: ctx.signal,
                onProgress: (percent) => ctx.onProgress?.(percent),
            }));
            return outcomeFromTemp("几何计算", output, result, { metrics });
        },
    });
    tools.push({
        name: "gis_attribute_filter",
        description: "使用受控属性 WHERE 条件筛选要素，输出临时图层（L2）。",
        risk: "L2",
        inputSchema: schema({
            sourceHandle: handleSchema,
            whereClause: { type: "string" },
        }, ["sourceHandle", "whereClause"]),
        async execute(args, ctx) {
            const { handle, filePath } = resolveLocalHandle(ctx, requireString(args, "sourceHandle"));
            const whereClause = requireString(args, "whereClause");
            const { handle: output, result } = await createTempLayer(ctx, "gis_attribute_filter", (outputPath) => ctx.analysis.attributeFilter(filePath, outputPath, {
                sourceLayer: handle.layerName,
                whereClause,
                signal: ctx.signal,
                onProgress: (percent) => ctx.onProgress?.(percent),
            }));
            return outcomeFromTemp("属性筛选", output, result, { whereClause });
        },
    });
    tools.push({
        name: "gis_group_stats",
        description: "按字段分组统计（count/sum/avg/min/max），可返回表格或写入 CSV 到输出目录（导出为 L3）。",
        risk: "L1",
        riskForArgs: (args) => (typeof args.outputCsvFilename === "string" && args.outputCsvFilename.trim() ? "L3" : "L2"),
        inputSchema: schema({
            sourceHandle: handleSchema,
            groupByFields: { type: "array", items: { type: "string" } },
            metrics: {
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
            outputCsvFilename: { type: "string" },
        }, ["sourceHandle", "groupByFields", "metrics"]),
        async execute(args, ctx) {
            const { handle, filePath } = resolveLocalHandle(ctx, requireString(args, "sourceHandle"));
            const groupByFields = stringArray(args, "groupByFields");
            const metrics = aggregationsArg(args);
            if (!metrics || metrics.length === 0)
                throw new Error("Argument 'metrics' must contain at least one statistic.");
            const result = await ctx.analysis.groupStats(filePath, {
                sourceLayer: handle.layerName,
                groupByFields,
                metrics,
                signal: ctx.signal,
                onProgress: (percent) => ctx.onProgress?.(percent),
            });
            let outputPath;
            let exportedName;
            const csvName = optionalString(args, "outputCsvFilename");
            if (csvName) {
                const normalized = path.extname(csvName) ? csvName : `${csvName}.csv`;
                outputPath = ctx.guard.resolveExportPath(normalized);
                await mkdir(path.dirname(outputPath), { recursive: true });
                const header = result.columns.map(csvCell).join(",");
                const lines = result.rows.map((row) => result.columns.map((column) => csvCell(row[column])).join(","));
                await writeFile(outputPath, `\ufeff${[header, ...lines].join("\r\n")}\r\n`, "utf8");
                exportedName = path.basename(outputPath);
            }
            const tableRows = result.rows.slice(0, 100);
            return {
                summary: `分组统计完成：${result.rowCount} 行（${groupByFields.join(", ") || "全局"}）${exportedName ? `，已导出 ${exportedName}` : ""}`,
                data: {
                    columns: result.columns,
                    rows: tableRows,
                    rowCount: result.rowCount,
                    truncated: result.rows.length > tableRows.length,
                    ...(exportedName ? { exportedFile: exportedName } : {}),
                },
                warnings: result.rows.length > tableRows.length ? ["仅前 100 行返回给模型；完整结果请导出 CSV。"] : [],
                ...(outputPath ? { outputPath } : {}),
            };
        },
    });
    // L3 persistent writes: export / convert / database import
    tools.push({
        name: "gis_convert",
        description: "将图层转换/导出到允许输出目录中的指定格式（L3，需审批）。",
        risk: "L3",
        inputSchema: schema({
            sourceHandle: handleSchema,
            targetFormat: { type: "string" },
            outputFilename: { type: "string" },
            targetCrs: { type: "string" },
            targetLayerName: { type: "string" },
            targetEncoding: { type: "string" },
            sourceEncoding: { type: "string" },
            replaceIncompleteUtf8Tails: { type: "boolean" },
            makeValid: { type: "boolean" },
            fieldMappings: fieldMappingsSchema,
        }, ["sourceHandle", "outputFilename"]),
        editableFields: (args) => [
            { key: "outputFilename", label: "输出文件名", type: "text", value: args.outputFilename ?? "", required: true, help: "必须位于允许的输出目录内" },
            { key: "targetFormat", label: "目标格式", type: "text", value: args.targetFormat ?? (path.extname(String(args.outputFilename ?? "")).replace(".", "") || "gpkg") },
            { key: "targetCrs", label: "目标 CRS", type: "text", value: args.targetCrs ?? "", help: "留空则保留源 CRS" },
        ],
        async execute(args, ctx) {
            const source = resolveLocalHandle(ctx, requireString(args, "sourceHandle"));
            const { extension, outputFilename } = convertFormat(args, source.handle.handleId);
            const outputPath = ctx.guard.resolveExportPath(outputFilename);
            await mkdir(path.dirname(outputPath), { recursive: true });
            const info = await ctx.gdal.convert(source.filePath, outputPath, {
                sourceLayer: source.handle.layerName,
                sourceEncoding: optionalString(args, "sourceEncoding") ?? source.handle.metadata.encoding,
                targetCrs: optionalString(args, "targetCrs"),
                targetLayerName: optionalString(args, "targetLayerName"),
                targetEncoding: optionalString(args, "targetEncoding"),
                replaceIncompleteUtf8Tails: optionalBoolean(args, "replaceIncompleteUtf8Tails"),
                makeValid: optionalBoolean(args, "makeValid"),
                fieldMappings: fieldMappings(args),
            }, operationOptions(ctx));
            const report = info.operationReport;
            const warnings = report?.warnings ?? [];
            return {
                summary: `已导出 ${path.basename(outputPath)}（${extension.slice(1)}，${report?.successfulFeatures ?? report?.featureCount ?? "?"} 要素）`,
                data: {
                    outputPath,
                    outputFilename: path.basename(outputPath),
                    format: extension.slice(1),
                    featureCount: report?.successfulFeatures ?? report?.featureCount ?? null,
                    crs: info.layers[0]?.crs ?? null,
                    warnings,
                },
                warnings,
                outputPath,
            };
        },
    });
    tools.push({
        name: "gis_import_postgis",
        description: "将矢量图层导入已授权的 PostGIS 表（L3，需审批）。",
        risk: "L3",
        inputSchema: schema({
            sourceHandle: handleSchema,
            connectionId: { type: "string" },
            schema: { type: "string" },
            tableName: { type: "string" },
            mode: { type: "string", enum: ["create", "append", "overwrite"] },
            targetCrs: { type: "string" },
            sourceEncoding: { type: "string" },
            replaceIncompleteUtf8Tails: { type: "boolean" },
            fieldMappings: fieldMappingsSchema,
            makeValid: { type: "boolean" },
            createSpatialIndex: { type: "boolean" },
        }, ["sourceHandle", "connectionId", "tableName"]),
        editableFields: (args) => [
            { key: "schema", label: "目标 Schema", type: "text", value: args.schema ?? "public" },
            { key: "tableName", label: "目标表名", type: "text", value: args.tableName ?? "", required: true },
            { key: "mode", label: "写入模式", type: "select", value: args.mode ?? "create", options: [
                    { label: "新建表", value: "create" },
                    { label: "追加", value: "append" },
                    { label: "覆盖", value: "overwrite" },
                ] },
        ],
        async execute(args, ctx) {
            const source = resolveLocalHandle(ctx, requireString(args, "sourceHandle"));
            const connectionId = requireString(args, "connectionId");
            const schemaName = optionalString(args, "schema") ?? "public";
            const tableName = requireString(args, "tableName");
            if (!/^[A-Za-z_][A-Za-z0-9_$]*$/.test(tableName) || !/^[A-Za-z_][A-Za-z0-9_$]*$/.test(schemaName)) {
                throw new Error("schema and tableName must be plain SQL identifiers.");
            }
            const connection = await resolvePostgresConnection(ctx, connectionId, schemaName);
            const report = await ctx.gdal.importToPostgres(source.filePath, `${schemaName}.${tableName}`, connection, {
                mode: optionalString(args, "mode"),
                sourceLayer: source.handle.layerName,
                sourceEncoding: optionalString(args, "sourceEncoding") ?? source.handle.metadata.encoding,
                targetCrs: optionalString(args, "targetCrs"),
                replaceIncompleteUtf8Tails: optionalBoolean(args, "replaceIncompleteUtf8Tails"),
                fieldMappings: fieldMappings(args),
                makeValid: optionalBoolean(args, "makeValid"),
                createSpatialIndex: optionalBoolean(args, "createSpatialIndex"),
            }, operationOptions(ctx));
            const warnings = report.warnings ?? [];
            return {
                summary: `已导入 PostGIS 表 ${schemaName}.${tableName}：${report.successfulFeatures ?? report.featureCount ?? "?"} 要素（模式 ${optionalString(args, "mode") ?? "create"}）`,
                data: {
                    connectionId,
                    schema: schemaName,
                    tableName,
                    table: `${schemaName}.${tableName}`,
                    status: report.status,
                    featureCount: report.featureCount,
                    successfulFeatures: report.successfulFeatures,
                    failedFeatures: report.failedFeatures,
                    warnings,
                },
                warnings,
            };
        },
    });
    tools.push({
        name: "gis_export_postgis",
        description: "从已授权的 PostGIS 表导出矢量文件到允许输出目录（L3，需审批）。",
        risk: "L3",
        inputSchema: schema({
            connectionId: { type: "string" },
            schema: { type: "string" },
            table: { type: "string" },
            outputFilename: { type: "string" },
            targetFormat: { type: "string" },
            targetCrs: { type: "string" },
            targetLayerName: { type: "string" },
            fieldMappings: fieldMappingsSchema,
        }, ["connectionId", "table", "outputFilename"]),
        editableFields: (args) => [
            { key: "schema", label: "源 Schema", type: "text", value: args.schema ?? "public" },
            { key: "table", label: "源表名", type: "text", value: args.table ?? "", required: true },
            { key: "outputFilename", label: "输出文件名", type: "text", value: args.outputFilename ?? "", required: true },
            { key: "targetCrs", label: "目标 CRS", type: "text", value: args.targetCrs ?? "" },
        ],
        async execute(args, ctx) {
            const connectionId = requireString(args, "connectionId");
            const schemaName = optionalString(args, "schema") ?? "public";
            const table = requireString(args, "table");
            if (!/^[A-Za-z_][A-Za-z0-9_$]*$/.test(table) || !/^[A-Za-z_][A-Za-z0-9_$]*$/.test(schemaName)) {
                throw new Error("schema and table must be plain SQL identifiers.");
            }
            ctx.guard.authorizeConnection(connectionId, "read_only", schemaName);
            const connection = await ctx.resolveConnection?.(connectionId);
            if (!connection)
                throw new Error("凭据注入器不可用：无法解析 PostGIS 连接。");
            const { outputFilename } = convertFormat({ outputFilename: requireString(args, "outputFilename"), targetFormat: optionalString(args, "targetFormat") }, "postgis");
            const outputPath = ctx.guard.resolveExportPath(outputFilename);
            await mkdir(path.dirname(outputPath), { recursive: true });
            const info = await ctx.gdal.exportFromPostgres(`${schemaName}.${table}`, outputPath, connection, {
                targetCrs: optionalString(args, "targetCrs"),
                targetLayerName: optionalString(args, "targetLayerName"),
                fieldMappings: fieldMappings(args),
            }, operationOptions(ctx));
            const report = info.operationReport;
            const warnings = report?.warnings ?? [];
            return {
                summary: `已从 ${schemaName}.${table} 导出 ${path.basename(outputPath)}（${report?.successfulFeatures ?? "?"} 要素）`,
                data: {
                    outputPath,
                    outputFilename: path.basename(outputPath),
                    featureCount: report?.successfulFeatures ?? null,
                    crs: info.layers[0]?.crs ?? null,
                    warnings,
                },
                warnings,
                outputPath,
            };
        },
    });
    tools.push({
        name: "gis_import_sqlite",
        description: "将矢量图层写入 GeoPackage/SpatiaLite 文件到允许输出目录（L3，需审批）。",
        risk: "L3",
        inputSchema: schema({
            sourceHandle: handleSchema,
            filename: { type: "string" },
            tableName: { type: "string" },
            storage: { type: "string", enum: ["geopackage", "spatialite"] },
            mode: { type: "string", enum: ["create", "append", "overwrite"] },
            sourceEncoding: { type: "string" },
            replaceIncompleteUtf8Tails: { type: "boolean" },
            targetCrs: { type: "string" },
            fieldMappings: fieldMappingsSchema,
            makeValid: { type: "boolean" },
        }, ["sourceHandle", "filename", "tableName"]),
        editableFields: (args) => [
            { key: "filename", label: "目标文件名", type: "text", value: args.filename ?? "", required: true },
            { key: "tableName", label: "目标表/图层名", type: "text", value: args.tableName ?? "", required: true },
            { key: "storage", label: "存储类型", type: "select", value: args.storage ?? "geopackage", options: [
                    { label: "GeoPackage", value: "geopackage" },
                    { label: "SpatiaLite", value: "spatialite" },
                ] },
        ],
        async execute(args, ctx) {
            const source = resolveLocalHandle(ctx, requireString(args, "sourceHandle"));
            const filename = requireString(args, "filename");
            const tableName = requireString(args, "tableName");
            const storage = (optionalString(args, "storage") ?? (filename.toLowerCase().endsWith(".gpkg") ? "geopackage" : "spatialite"));
            if (!["geopackage", "spatialite"].includes(storage))
                throw new Error("storage must be geopackage or spatialite.");
            const extension = storage === "geopackage" ? ".gpkg" : ".sqlite";
            const finalName = path.extname(filename) ? filename : `${filename}${extension}`;
            const outputPath = ctx.guard.resolveExportPath(finalName);
            await mkdir(path.dirname(outputPath), { recursive: true });
            const report = await ctx.gdal.importToSqlite(source.filePath, outputPath, tableName, storage, {
                mode: optionalString(args, "mode"),
                sourceLayer: source.handle.layerName,
                sourceEncoding: optionalString(args, "sourceEncoding") ?? source.handle.metadata.encoding,
                targetCrs: optionalString(args, "targetCrs"),
                replaceIncompleteUtf8Tails: optionalBoolean(args, "replaceIncompleteUtf8Tails"),
                fieldMappings: fieldMappings(args),
                makeValid: optionalBoolean(args, "makeValid"),
                createSpatialIndex: true,
            }, operationOptions(ctx));
            const warnings = report.warnings ?? [];
            return {
                summary: `已写入 ${path.basename(outputPath)}::${tableName}（${report.successfulFeatures ?? report.featureCount ?? "?"} 要素）`,
                data: {
                    outputPath,
                    outputFilename: path.basename(outputPath),
                    tableName,
                    storage,
                    featureCount: report.successfulFeatures ?? report.featureCount ?? null,
                    warnings,
                },
                warnings,
                outputPath,
            };
        },
    });
    const postgisToolNames = new Set(Object.keys(POSTGIS_PUSHDOWN_TOOL_MAP));
    for (const tool of tools) {
        if (!postgisToolNames.has(tool.name))
            continue;
        const existingRisk = tool.riskForArgs;
        const baseRisk = tool.risk;
        tool.riskForArgs = (args) => {
            if (args.outputMode === "temp_table")
                return "L3";
            return existingRisk ? existingRisk(args) : baseRisk;
        };
        const existingProperties = (tool.inputSchema.properties ?? {});
        tool.inputSchema = {
            ...tool.inputSchema,
            properties: { ...existingProperties, ...POSTGIS_OUTPUT_SCHEMA_PROPERTIES },
        };
    }
    return tools;
}
export { handleFromAnalysis as datasetHandleFromAnalysisResult };
//# sourceMappingURL=tools.js.map