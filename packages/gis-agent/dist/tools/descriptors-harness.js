import { createReadStream, createWriteStream } from "node:fs";
import { readFile, stat, unlink, writeFile } from "node:fs/promises";
import path from "node:path";
import readline from "node:readline";
import { createTempVectorOutput } from "./common.js";
import { buildSpatialManifest } from "../harness.js";
import { quoteSqlIdentifier, rewriteSpatialSqlHandleReferences, validateSafeSpatialSql } from "../spatial-sql.js";
import { evaluateMicroOpFeature, validateMicroOpSpec, } from "../micro-op.js";
import { buildAutoStyle, buildPrintJobSpec, renderThematicMapPng, renderThematicMapSvg, } from "../cartography.js";
function ringAreaAndPerimeter(ring) {
    const pts = [];
    for (const p of ring) {
        if (Array.isArray(p) && typeof p[0] === "number" && typeof p[1] === "number") {
            pts.push([p[0], p[1]]);
        }
    }
    if (pts.length < 2)
        return [0, 0, pts.length];
    let area2 = 0;
    let perim = 0;
    for (let i = 0; i < pts.length - 1; i += 1) {
        const [x1, y1] = pts[i];
        const [x2, y2] = pts[i + 1];
        area2 += x1 * y2 - x2 * y1;
        perim += Math.hypot(x2 - x1, y2 - y1);
    }
    return [Math.abs(area2) * 0.5, perim, pts.length];
}
export function computeGeoJsonMetrics(geom) {
    if (!geom || typeof geom !== "object") {
        return { area: 0, perimeter: 0, length: 0, vertexCount: 0 };
    }
    const g = geom;
    const polygonMetrics = (rings) => {
        let area = 0;
        let perimeter = 0;
        let vertexCount = 0;
        rings.forEach((ring, index) => {
            if (!Array.isArray(ring))
                return;
            const [ringArea, ringPerimeter, ringVertices] = ringAreaAndPerimeter(ring);
            // GeometryCollection / Polygon coordinates: first ring is the outer ring,
            // every following ring is a hole that must be subtracted from the area.
            area = index === 0 ? area + ringArea : Math.max(0, area - ringArea);
            perimeter += ringPerimeter;
            vertexCount += ringVertices;
        });
        return { area, perimeter, length: 0, vertexCount };
    };
    const add = (a, b) => ({
        area: a.area + b.area,
        perimeter: a.perimeter + b.perimeter,
        length: a.length + b.length,
        vertexCount: a.vertexCount + b.vertexCount,
    });
    if (g.type === "Polygon" && Array.isArray(g.coordinates)) {
        return polygonMetrics(g.coordinates);
    }
    if (g.type === "MultiPolygon" && Array.isArray(g.coordinates)) {
        let total = { area: 0, perimeter: 0, length: 0, vertexCount: 0 };
        for (const poly of g.coordinates) {
            if (Array.isArray(poly))
                total = add(total, polygonMetrics(poly));
        }
        return total;
    }
    if (g.type === "LineString" && Array.isArray(g.coordinates)) {
        const [, length, vertexCount] = ringAreaAndPerimeter(g.coordinates);
        return { area: 0, perimeter: 0, length, vertexCount };
    }
    if (g.type === "MultiLineString" && Array.isArray(g.coordinates)) {
        let length = 0;
        let vertexCount = 0;
        for (const line of g.coordinates) {
            if (!Array.isArray(line))
                continue;
            const [, lineLength, lineVertices] = ringAreaAndPerimeter(line);
            length += lineLength;
            vertexCount += lineVertices;
        }
        return { area: 0, perimeter: 0, length, vertexCount };
    }
    if (g.type === "Point") {
        return { area: 0, perimeter: 0, length: 0, vertexCount: 1 };
    }
    if (g.type === "MultiPoint" && Array.isArray(g.coordinates)) {
        return { area: 0, perimeter: 0, length: 0, vertexCount: g.coordinates.length };
    }
    if (g.type === "GeometryCollection" && Array.isArray(g.geometries)) {
        let total = { area: 0, perimeter: 0, length: 0, vertexCount: 0 };
        for (const child of g.geometries)
            total = add(total, computeGeoJsonMetrics(child));
        return total;
    }
    return { area: 0, perimeter: 0, length: 0, vertexCount: 0 };
}
/**
 * Spatial Harness Tier 2 (Spatial SQL), Tier 3 (Sandboxed Micro-Op), and
 * #6 Cartography / High-Res Map Export controlled tool descriptors.
 */
export function appendSpatialHarnessTools(tools) {
    tools.push({
        name: "gis_spatial_sql",
        risk: "L2",
        description: "执行受控只读空间 SQL（SELECT/CTE）：本地文件走嵌入式 SQLite/OGR 方言（零数据库安装），产出临时图层句柄 T*。",
        inputSchema: {
            type: "object",
            required: ["sourceHandle", "sql"],
            properties: {
                sourceHandle: { type: "string", description: "主输入图层句柄（如 L1、T1）" },
                sql: { type: "string", description: "单条只读 SELECT 或 WITH CTE 空间 SQL" },
                outputLabel: { type: "string", description: "输出临时图层名称" },
            },
            additionalProperties: false,
        },
        async execute(args, ctx) {
            const handle = ctx.guard.resolveHandle(String(args.sourceHandle ?? ""));
            const sql = String(args.sql ?? "");
            const plan = validateSafeSpatialSql(sql, handle.kind === "postgis_table", [handle.handleId]);
            if (!handle.resolvedPath) {
                if (handle.kind === "postgis_table" && handle.connectionId && ctx.resolveConnection && ctx.createPostgisExecutor) {
                    ctx.guard.authorizeConnection(handle.connectionId, "read_only", handle.schema);
                    const conn = await ctx.resolveConnection(handle.connectionId);
                    if (!conn) {
                        throw new Error(`未找到已授权的 PostGIS 连接：${handle.connectionId}`);
                    }
                    const tableName = (handle.tableName ?? handle.layerName ?? handle.handleId).trim();
                    const qualifiedTable = [handle.schema?.trim(), tableName]
                        .filter((part) => Boolean(part))
                        .map(quoteSqlIdentifier)
                        .join(".");
                    const executionSql = rewriteSpatialSqlHandleReferences(plan.normalizedSql, {
                        [handle.handleId]: qualifiedTable,
                    }, { quoteReplacement: false });
                    const executor = await ctx.createPostgisExecutor(conn);
                    try {
                        // PostGIS returns geometry columns as WKB, not GeoJSON. Wrap the
                        // user query so the geometry becomes GeoJSON (same contract as
                        // the existing spatial pushdown executor). Aggregated queries
                        // without a geometry column keep working as plain row results.
                        const geometryColumn = handle.metadata.geometryColumn?.trim() || handle.layerName?.trim() || "geom";
                        const probe = await executor.query(`SELECT * FROM (${executionSql}) AS q LIMIT 0`, { signal: ctx.signal });
                        const probeColumns = Array.isArray(probe.columns) && probe.columns.length > 0
                            ? probe.columns
                            : Object.keys(probe.rows[0] ?? {});
                        const hasGeometry = probeColumns.some((column) => column.toLowerCase() === geometryColumn.toLowerCase());
                        const querySql = hasGeometry
                            ? `SELECT q.*, ST_AsGeoJSON(q.${quoteSqlIdentifier(geometryColumn)}) AS "__dbstudio_geojson", ST_SRID(q.${quoteSqlIdentifier(geometryColumn)}) AS "__dbstudio_srid" FROM (${executionSql}) AS q`
                            : executionSql;
                        const queryRes = await executor.query(querySql, { signal: ctx.signal });
                        const skipColumn = geometryColumn.toLowerCase();
                        const features = queryRes.rows.map((row) => {
                            const props = {};
                            let geometry = null;
                            for (const [k, v] of Object.entries(row)) {
                                if (k === "__dbstudio_geojson" || k === "geojson" || k === "st_asgeojson") {
                                    geometry = typeof v === "string" ? JSON.parse(v) : v;
                                }
                                else if (k !== "__dbstudio_srid" && k.toLowerCase() !== skipColumn) {
                                    props[k] = v;
                                }
                            }
                            return { type: "Feature", properties: props, geometry };
                        });
                        const { handle: outHandle } = await createTempVectorOutput(ctx, "gis_spatial_sql", ".geojson", async (outputPath) => {
                            await writeFile(outputPath, JSON.stringify({ type: "FeatureCollection", features }), "utf8");
                            return ctx.gdal.inspect(outputPath);
                        });
                        return {
                            summary: `PostGIS 空间 SQL 下推执行完成 → ${outHandle.handleId}（${features.length} 要素）`,
                            outputHandle: outHandle.handleId,
                            data: {
                                plan: { ...plan, executionSql },
                                outputHandle: outHandle.handleId,
                                featureCount: features.length,
                                engine: "postgis_pushdown",
                            },
                            warnings: [],
                        };
                    }
                    finally {
                        await executor.close?.();
                    }
                }
                return {
                    summary: `空间 SQL 校验通过（引擎：${plan.engine}，PostGIS 下推就绪）`,
                    data: { plan },
                    warnings: [],
                };
            }
            // ogr2ogr -dialect SQLite only exposes the dataset's real layer name
            // (e.g. `parcels`), not the agent's logical handle id (`L1`). Rewrite
            // handle references into quoted layer identifiers before execution.
            const layerName = handle.layerName?.trim() || path.basename(handle.resolvedPath).replace(/\.[^.]+$/, "");
            const executionSql = rewriteSpatialSqlHandleReferences(plan.normalizedSql, {
                [handle.handleId]: layerName,
            });
            const { handle: outHandle } = await createTempVectorOutput(ctx, "gis_spatial_sql", ".gpkg", async (outputPath) => {
                await ctx.gdal.executeOgr2Ogr(["-f", "GPKG", outputPath, "-dialect", "SQLite", "-sql", executionSql, handle.resolvedPath], { signal: ctx.signal });
                return ctx.gdal.inspect(outputPath);
            });
            return {
                summary: `嵌入式空间 SQL 执行完成（${plan.engine}）→ ${outHandle.handleId}（${outHandle.metadata.featureCount} 要素）`,
                outputHandle: outHandle.handleId,
                data: {
                    plan: { ...plan, executionSql },
                    outputHandle: outHandle.handleId,
                    featureCount: outHandle.metadata.featureCount,
                },
                warnings: [],
            };
        },
    }, {
        name: "gis_micro_op",
        risk: "L2",
        description: "执行沙箱化自定义空间微算子（分段线性衰减打分、几何细长度惩罚、阈值/分类规则与结果过滤），产出临时图层句柄 T*。",
        inputSchema: {
            type: "object",
            required: ["sourceHandle", "spec"],
            properties: {
                sourceHandle: { type: "string", description: "输入图层句柄（如 L1、T1）" },
                spec: { type: "object", description: "MicroOpSpec 规则配置" },
            },
            additionalProperties: false,
        },
        async execute(args, ctx) {
            const handle = ctx.guard.resolveHandle(String(args.sourceHandle ?? ""));
            const spec = args.spec;
            validateMicroOpSpec(spec);
            if (!handle.resolvedPath) {
                return {
                    summary: `微算子「${spec.name}」校验通过（输入 ${handle.handleId}，输出字段 ${spec.outputField}）`,
                    data: { handleId: handle.handleId, spec },
                    warnings: [],
                };
            }
            // Stream feature-by-feature via GeoJSONSeq (NDJSON) directly into a streamed GeoJSON output
            // so large layers (40k–1M+ features) use constant O(1) V8 memory and never trigger V8 OOM.
            const stagingSeq = ctx.guard.resolveTempPath(`micro_in_${Date.now()}.geojsonl`);
            await ctx.gdal.executeOgr2Ogr(["-f", "GeoJSONSeq", stagingSeq, handle.resolvedPath], { signal: ctx.signal });
            let totalCount = 0;
            let keptCount = 0;
            try {
                const { handle: outHandle } = await createTempVectorOutput(ctx, "gis_micro_op", ".geojson", async (outputPath) => {
                    const outStream = createWriteStream(outputPath, { encoding: "utf8" });
                    const writeChunk = async (chunk) => {
                        if (!outStream.write(chunk)) {
                            await new Promise((resolve) => outStream.once("drain", resolve));
                        }
                    };
                    const rl = readline.createInterface({
                        input: createReadStream(stagingSeq, { encoding: "utf8" }),
                        crlfDelay: Infinity,
                    });
                    try {
                        await writeChunk('{"type":"FeatureCollection","features":[');
                        for await (const rawLine of rl) {
                            const cleaned = rawLine.replace(/^\u001e/, "").trim();
                            if (!cleaned)
                                continue;
                            totalCount += 1;
                            let feat;
                            try {
                                feat = JSON.parse(cleaned);
                            }
                            catch {
                                continue;
                            }
                            const props = { ...(feat.properties ?? {}) };
                            const metrics = computeGeoJsonMetrics(feat.geometry);
                            const res = evaluateMicroOpFeature(spec, props, metrics);
                            if (res.keep) {
                                props[spec.outputField] = res.value;
                                const prefix = keptCount === 0 ? "" : ",";
                                keptCount += 1;
                                await writeChunk(`${prefix}${JSON.stringify({ type: "Feature", properties: props, geometry: feat.geometry ?? null })}`);
                            }
                        }
                        await writeChunk("]}");
                    }
                    finally {
                        rl.close();
                        await new Promise((resolve, reject) => {
                            outStream.end((err) => (err ? reject(err) : resolve()));
                        });
                    }
                    return ctx.gdal.inspect(outputPath);
                });
                return {
                    summary: `微算子「${spec.name}」执行完成（字段 ${spec.outputField}）→ ${outHandle.handleId}（保留 ${keptCount}/${totalCount} 要素）`,
                    outputHandle: outHandle.handleId,
                    data: {
                        outputHandle: outHandle.handleId,
                        keptCount,
                        totalCount,
                        outputField: spec.outputField,
                    },
                    warnings: [],
                };
            }
            finally {
                await unlink(stagingSeq).catch(() => undefined);
            }
        },
    }, {
        name: "gis_map_auto_style",
        risk: "L1",
        description: "基于目标图层句柄的 Spatial Manifest 自动生成专题分级设色与符号化方案。",
        inputSchema: {
            type: "object",
            required: ["sourceHandle"],
            properties: {
                sourceHandle: { type: "string", description: "待配图图层句柄" },
                fieldName: { type: "string", description: "可选专题字段名" },
                ramp: { type: "string", enum: ["viridis", "blues", "ylorrd", "rdylgn", "suitability", "heat"] },
            },
            additionalProperties: false,
        },
        async execute(args, ctx) {
            const handle = ctx.guard.resolveHandle(String(args.sourceHandle ?? ""));
            const manifest = buildSpatialManifest(handle);
            const style = buildAutoStyle(manifest, typeof args.fieldName === "string" ? args.fieldName : undefined, typeof args.ramp === "string" ? args.ramp : "viridis");
            return {
                summary: `已为 ${handle.handleId} 生成 ${style.method} 专题样式（字段：${style.fieldName ?? "单一符号"}）`,
                data: { style },
                warnings: [],
            };
        },
    }, {
        name: "gis_map_render_preview",
        risk: "L1",
        description: "生成轻量无头地图预览 PNG（Web 端纯 Node 渲染，96 DPI，含图例/指北针/比例尺）与 PrintJobSpec，用于对话缩略图与 Visual-in-the-Loop 视觉质检。",
        inputSchema: {
            type: "object",
            required: ["sourceHandles"],
            properties: {
                sourceHandles: { type: "array", items: { type: "string" } },
                title: { type: "string" },
                basemap: { type: "string", enum: ["osm_light", "carto_dark", "satellite_hybrid", "none"] },
            },
            additionalProperties: false,
        },
        async execute(args, ctx) {
            const ids = Array.isArray(args.sourceHandles) ? args.sourceHandles.map(String) : [];
            const handles = ids.map((id) => ctx.guard.resolveHandle(id));
            const manifests = handles.map(buildSpatialManifest);
            const styles = manifests.map((m) => buildAutoStyle(m));
            const bbox = manifests.find((m) => m.bbox)?.bbox ?? [116.0, 39.0, 117.0, 40.0];
            const outputPath = path.join(ctx.scope.sessionTempDir, `preview_${Date.now()}.png`);
            const spec = buildPrintJobSpec({
                title: typeof args.title === "string" ? args.title : "Spatial Harness 预览图",
                bbox,
                extentCrs: manifests[0]?.crs.code,
                styles,
                dpi: 96,
                format: "png",
                basemap: args.basemap ?? "osm_light",
                outputPath,
            });
            const renderLayers = [];
            const MAX_WEB_RENDER_FEATURES = 10_000;
            const MAX_WEB_RENDER_BYTES = 24 * 1024 * 1024;
            for (const h of handles) {
                if (!h.resolvedPath)
                    continue;
                let tempJson;
                try {
                    let jsonPath = h.resolvedPath;
                    const info = await stat(h.resolvedPath).catch(() => null);
                    const tooLargeDirect = (info?.size ?? 0) > MAX_WEB_RENDER_BYTES;
                    if (tooLargeDirect || (!jsonPath.toLowerCase().endsWith(".geojson") && !jsonPath.toLowerCase().endsWith(".json"))) {
                        tempJson = ctx.guard.resolveTempPath(`render_${h.handleId}_${Date.now()}.geojson`);
                        jsonPath = tempJson;
                        await ctx.gdal.executeOgr2Ogr(["-f", "GeoJSON", "-limit", String(MAX_WEB_RENDER_FEATURES), jsonPath, h.resolvedPath], { signal: ctx.signal });
                    }
                    const outStat = await stat(jsonPath).catch(() => null);
                    if ((outStat?.size ?? 0) <= MAX_WEB_RENDER_BYTES) {
                        const parsed = JSON.parse(await readFile(jsonPath, "utf8"));
                        renderLayers.push({ handleId: h.handleId, features: Array.isArray(parsed.features) ? parsed.features : [] });
                    }
                }
                catch {
                    // Keep rendering remaining layers even if one layer cannot be converted
                }
                finally {
                    if (tempJson)
                        await unlink(tempJson).catch(() => undefined);
                }
            }
            const pngBuf = renderThematicMapPng(spec, renderLayers);
            await writeFile(outputPath, pngBuf);
            const specPath = `${outputPath}.printjob.json`;
            await writeFile(specPath, JSON.stringify(spec, null, 2), "utf8");
            return {
                summary: `已生成专题地图预览 PNG（${handles.length} 个图层，96 DPI，${pngBuf.byteLength} bytes）`,
                outputPath,
                data: { printJobSpec: spec, outputPath, specPath, rendered: true, bytes: pngBuf.byteLength },
                warnings: [],
            };
        },
    }, {
        name: "gis_map_export_highres",
        risk: "L3",
        description: "导出带标题、图例、比例尺与指北针的高清专题图（L3；Web 端内置纯 Node 渲染 PNG/SVG，PDF 与底图栅格化由 Rust 原生 map-export 生成）。",
        inputSchema: {
            type: "object",
            required: ["sourceHandles", "title", "outputFilename"],
            properties: {
                sourceHandles: { type: "array", items: { type: "string" } },
                title: { type: "string" },
                subtitle: { type: "string" },
                outputFilename: { type: "string" },
                dpi: { type: "number", default: 300 },
                format: { type: "string", enum: ["png", "pdf", "svg"], default: "png" },
                basemap: { type: "string", enum: ["osm_light", "carto_dark", "satellite_hybrid", "none"], default: "osm_light" },
                ramp: { type: "string", default: "suitability" },
            },
            additionalProperties: false,
        },
        async execute(args, ctx) {
            const ids = Array.isArray(args.sourceHandles) ? args.sourceHandles.map(String) : [];
            const handles = ids.map((id) => ctx.guard.resolveHandle(id));
            const manifests = handles.map(buildSpatialManifest);
            const ramp = typeof args.ramp === "string" ? args.ramp : "suitability";
            const styles = manifests.map((m) => buildAutoStyle(m, undefined, ramp));
            const bbox = manifests.find((m) => m.bbox)?.bbox ?? [116.0, 39.0, 117.0, 40.0];
            const filename = path.basename(String(args.outputFilename ?? "thematic_map.png"));
            const outputPath = path.join(ctx.scope.allowedOutputDir, filename);
            const dpi = typeof args.dpi === "number" ? args.dpi : 300;
            const format = (args.format === "pdf" || args.format === "svg" ? args.format : "png");
            const spec = buildPrintJobSpec({
                title: String(args.title ?? "专题地图"),
                subtitle: typeof args.subtitle === "string" ? args.subtitle : "",
                bbox,
                extentCrs: manifests[0]?.crs.code,
                styles,
                dpi,
                format,
                basemap: args.basemap ?? "osm_light",
                outputPath,
            });
            const renderLayers = [];
            const MAX_WEB_EXPORT_FEATURES = 10_000;
            const MAX_WEB_EXPORT_BYTES = 24 * 1024 * 1024;
            for (const h of handles) {
                if (!h.resolvedPath)
                    continue;
                let tempJson;
                try {
                    let jsonPath = h.resolvedPath;
                    const info = await stat(h.resolvedPath).catch(() => null);
                    const tooLargeDirect = (info?.size ?? 0) > MAX_WEB_EXPORT_BYTES;
                    if (tooLargeDirect || (!jsonPath.toLowerCase().endsWith(".geojson") && !jsonPath.toLowerCase().endsWith(".json"))) {
                        tempJson = ctx.guard.resolveTempPath(`export_${h.handleId}_${Date.now()}.geojson`);
                        jsonPath = tempJson;
                        await ctx.gdal.executeOgr2Ogr(["-f", "GeoJSON", "-limit", String(MAX_WEB_EXPORT_FEATURES), jsonPath, h.resolvedPath], { signal: ctx.signal });
                    }
                    const outStat = await stat(jsonPath).catch(() => null);
                    if ((outStat?.size ?? 0) <= MAX_WEB_EXPORT_BYTES) {
                        const parsed = JSON.parse(await readFile(jsonPath, "utf8"));
                        renderLayers.push({ handleId: h.handleId, features: Array.isArray(parsed.features) ? parsed.features : [] });
                    }
                }
                catch {
                    // Keep exporting remaining layers
                }
                finally {
                    if (tempJson)
                        await unlink(tempJson).catch(() => undefined);
                }
            }
            const specPath = `${outputPath}.printjob.json`;
            await writeFile(specPath, JSON.stringify(spec, null, 2), "utf8");
            const warnings = [];
            let bytes = 0;
            let actualOutputPath = outputPath;
            if (format === "svg") {
                const svg = renderThematicMapSvg(spec, renderLayers);
                await writeFile(outputPath, svg, "utf8");
                bytes = Buffer.byteLength(svg, "utf8");
            }
            else {
                const pngBuf = renderThematicMapPng(spec, renderLayers);
                const targetImgPath = format === "pdf" ? `${outputPath}.png` : outputPath;
                await writeFile(targetImgPath, pngBuf);
                bytes = pngBuf.byteLength;
                if (format === "pdf") {
                    actualOutputPath = targetImgPath;
                    warnings.push(`当前 Web 运行时只能生成 PNG 栅格图（${targetImgPath}）与 PrintJobSpec；矢量 PDF 排版由 Rust 原生 map-export 生成。`);
                }
            }
            return {
                summary: format === "pdf"
                    ? `Web 端已生成高清 PNG 栅格图：${path.basename(actualOutputPath)}（${dpi} DPI，${bytes} bytes）；PDF 需由 Rust 原生版生成`
                    : `已导出高清专题地图：${filename}（${dpi} DPI, ${format.toUpperCase()}，${bytes} bytes）`,
                outputPath: actualOutputPath,
                data: { printJobSpec: spec, outputPath: actualOutputPath, specPath, rendered: true, bytes },
                warnings,
            };
        },
    });
}
//# sourceMappingURL=descriptors-harness.js.map