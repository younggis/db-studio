import { mkdir, writeFile } from "node:fs/promises";
import path from "node:path";
import { GdalService, PostgisPushdownError, RasterAnalysisService, SpatialAnalysisService, crsUnitOf, detectGisEncoding, findInvalidDbfUtf8Field, } from "@db-studio/gis";
import { ScopeGuard, datasetHandleFromInfo, datasetHandleFromRasterInfo, isRasterHandle } from "../scope.js";
import { sanitizePreviewForModel } from "../context.js";
import { schema, handleSchema, fieldMappingsSchema, requireString, optionalString, optionalNumber, optionalBoolean, stringArray, arrayNumbers, fieldMappings, resolveLocalHandle, handleFromAnalysis, createTempLayer, createTempRasterOutput, createTempVectorOutput, outcomeFromRasterTemp, outcomeFromVectorTemp, resolveRasterLocalHandle, resolveVectorLocalHandle, outcomeFromTemp, operationOptions, resolvePostgresConnection, inspectHandle, PREDICATES, resolvePredicate, aggregationsArg, csvCell, MUTATING_EXTENSIONS, convertFormat, } from "./common.js";
export function appendDataTools(tools) {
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
            acceptGarbledText: { type: "boolean" },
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
                acceptGarbledText: optionalBoolean(args, "acceptGarbledText"),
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
            acceptGarbledText: { type: "boolean" },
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
                acceptGarbledText: optionalBoolean(args, "acceptGarbledText"),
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
        name: "gis_import_database",
        description: "将矢量图层导入任意已授权的空间数据库（支持 PostgreSQL/PostGIS、MySQL、MariaDB、SQL Server、Oracle、SQLite/SpatiaLite；L3，需审批）。",
        risk: "L3",
        inputSchema: schema({
            sourceHandle: handleSchema,
            connectionId: { type: "string" },
            schema: { type: "string" },
            tableName: { type: "string" },
            mode: { type: "string", enum: ["create", "append", "overwrite"] },
            targetCrs: { type: "string" },
            sourceEncoding: { type: "string" },
            acceptGarbledText: { type: "boolean" },
            replaceIncompleteUtf8Tails: { type: "boolean" },
            fieldMappings: fieldMappingsSchema,
            makeValid: { type: "boolean" },
            createSpatialIndex: { type: "boolean" },
        }, ["sourceHandle", "connectionId", "tableName"]),
        editableFields: (args) => [
            { key: "schema", label: "目标 Schema / 数据库（可选）", type: "text", value: args.schema ?? "" },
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
            const schemaName = optionalString(args, "schema");
            const tableName = requireString(args, "tableName");
            if (!/^[A-Za-z_][A-Za-z0-9_$]*$/.test(tableName) || (schemaName && !/^[A-Za-z_][A-Za-z0-9_$]*$/.test(schemaName))) {
                throw new Error("schema and tableName must be plain SQL identifiers.");
            }
            ctx.guard.authorizeConnection(connectionId, "read_write", schemaName);
            if (ctx.databaseTransfer) {
                const result = await ctx.databaseTransfer.importToDatabase({
                    connectionId,
                    sourceFile: source.filePath,
                    schema: schemaName,
                    tableName,
                    mode: optionalString(args, "mode"),
                    sourceLayer: source.handle.layerName,
                    sourceEncoding: optionalString(args, "sourceEncoding") ?? source.handle.metadata.encoding,
                    acceptGarbledText: optionalBoolean(args, "acceptGarbledText"),
                    targetCrs: optionalString(args, "targetCrs"),
                    replaceIncompleteUtf8Tails: optionalBoolean(args, "replaceIncompleteUtf8Tails"),
                    fieldMappings: fieldMappings(args),
                    makeValid: optionalBoolean(args, "makeValid"),
                    createSpatialIndex: optionalBoolean(args, "createSpatialIndex"),
                    signal: ctx.signal,
                    onProgress: ctx.onProgress ? (percent) => ctx.onProgress?.(percent) : undefined,
                });
                const warnings = result.warnings ?? [];
                return {
                    summary: `已导入 ${result.engine} 表 ${result.table}：${result.successfulFeatures ?? result.featureCount ?? "?"} 要素（模式 ${optionalString(args, "mode") ?? "create"}）`,
                    data: {
                        connectionId,
                        engine: result.engine,
                        schema: schemaName ?? null,
                        tableName,
                        table: result.table,
                        status: result.status ?? "completed",
                        featureCount: result.featureCount ?? null,
                        successfulFeatures: result.successfulFeatures ?? null,
                        failedFeatures: result.failedFeatures ?? null,
                        warnings,
                    },
                    warnings,
                };
            }
            const pgSchema = schemaName ?? "public";
            const connection = await resolvePostgresConnection(ctx, connectionId, pgSchema);
            const report = await ctx.gdal.importToPostgres(source.filePath, `${pgSchema}.${tableName}`, connection, {
                mode: optionalString(args, "mode"),
                sourceLayer: source.handle.layerName,
                sourceEncoding: optionalString(args, "sourceEncoding") ?? source.handle.metadata.encoding,
                acceptGarbledText: optionalBoolean(args, "acceptGarbledText"),
                targetCrs: optionalString(args, "targetCrs"),
                replaceIncompleteUtf8Tails: optionalBoolean(args, "replaceIncompleteUtf8Tails"),
                fieldMappings: fieldMappings(args),
                makeValid: optionalBoolean(args, "makeValid"),
                createSpatialIndex: optionalBoolean(args, "createSpatialIndex"),
            }, operationOptions(ctx));
            const warnings = report.warnings ?? [];
            return {
                summary: `已导入 PostGIS 表 ${pgSchema}.${tableName}：${report.successfulFeatures ?? report.featureCount ?? "?"} 要素（模式 ${optionalString(args, "mode") ?? "create"}）`,
                data: {
                    connectionId,
                    engine: "postgres",
                    schema: pgSchema,
                    tableName,
                    table: `${pgSchema}.${tableName}`,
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
        name: "gis_export_database",
        description: "从任意已授权的空间数据库（PostgreSQL/PostGIS、MySQL、MariaDB、SQL Server、Oracle、SQLite/SpatiaLite）导出矢量文件到允许输出目录（L3，需审批）。",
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
            { key: "schema", label: "源 Schema / 数据库（可选）", type: "text", value: args.schema ?? "" },
            { key: "table", label: "源表名", type: "text", value: args.table ?? "", required: true },
            { key: "outputFilename", label: "输出文件名", type: "text", value: args.outputFilename ?? "", required: true },
            { key: "targetCrs", label: "目标 CRS", type: "text", value: args.targetCrs ?? "" },
        ],
        async execute(args, ctx) {
            const connectionId = requireString(args, "connectionId");
            const schemaName = optionalString(args, "schema");
            const table = requireString(args, "table");
            if (!/^[A-Za-z_][A-Za-z0-9_$]*$/.test(table) || (schemaName && !/^[A-Za-z_][A-Za-z0-9_$]*$/.test(schemaName))) {
                throw new Error("schema and table must be plain SQL identifiers.");
            }
            ctx.guard.authorizeConnection(connectionId, "read_only", schemaName);
            const { outputFilename } = convertFormat({ outputFilename: requireString(args, "outputFilename"), targetFormat: optionalString(args, "targetFormat") }, "database");
            const outputPath = ctx.guard.resolveExportPath(outputFilename);
            await mkdir(path.dirname(outputPath), { recursive: true });
            if (ctx.databaseTransfer) {
                const result = await ctx.databaseTransfer.exportFromDatabase({
                    connectionId,
                    schema: schemaName,
                    table,
                    outputPath,
                    targetCrs: optionalString(args, "targetCrs"),
                    targetLayerName: optionalString(args, "targetLayerName"),
                    fieldMappings: fieldMappings(args),
                    signal: ctx.signal,
                    onProgress: ctx.onProgress ? (percent) => ctx.onProgress?.(percent) : undefined,
                });
                const warnings = result.warnings ?? [];
                const qualified = schemaName ? `${schemaName}.${table}` : table;
                return {
                    summary: `已从 ${result.engine} 表 ${qualified} 导出 ${path.basename(result.outputPath)}（${result.featureCount ?? "?"} 要素）`,
                    data: {
                        engine: result.engine,
                        outputPath: result.outputPath,
                        outputFilename: path.basename(result.outputPath),
                        featureCount: result.featureCount ?? null,
                        crs: result.crs ?? null,
                        warnings,
                    },
                    warnings,
                    outputPath: result.outputPath,
                };
            }
            const pgSchema = schemaName ?? "public";
            const connection = await ctx.resolveConnection?.(connectionId);
            if (!connection)
                throw new Error("凭据注入器不可用：无法解析数据库连接。");
            const info = await ctx.gdal.exportFromPostgres(`${pgSchema}.${table}`, outputPath, connection, {
                targetCrs: optionalString(args, "targetCrs"),
                targetLayerName: optionalString(args, "targetLayerName"),
                fieldMappings: fieldMappings(args),
            }, operationOptions(ctx));
            const report = info.operationReport;
            const warnings = report?.warnings ?? [];
            return {
                summary: `已从 ${pgSchema}.${table} 导出 ${path.basename(outputPath)}（${report?.successfulFeatures ?? "?"} 要素）`,
                data: {
                    engine: "postgres",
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
            acceptGarbledText: { type: "boolean" },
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
                acceptGarbledText: optionalBoolean(args, "acceptGarbledText"),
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
    // Data management, tabular joins, quality checks and additional local overlays.
}
//# sourceMappingURL=descriptors-data.js.map