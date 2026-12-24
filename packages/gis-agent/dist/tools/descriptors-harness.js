import { readFile, writeFile } from "node:fs/promises";
import path from "node:path";
import { createTempVectorOutput } from "./common.js";
import { buildSpatialManifest } from "../harness.js";
import { rewriteSpatialSqlHandleReferences, validateSafeSpatialSql } from "../spatial-sql.js";
import { evaluateMicroOpFeature, validateMicroOpSpec, } from "../micro-op.js";
import { buildAutoStyle, buildPrintJobSpec } from "../cartography.js";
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
            const stagingJson = ctx.guard.resolveTempPath(`micro_in_${Date.now()}.geojson`);
            await ctx.gdal.executeOgr2Ogr(["-f", "GeoJSON", stagingJson, handle.resolvedPath], { signal: ctx.signal });
            const raw = JSON.parse(await readFile(stagingJson, "utf8"));
            const sourceFeatures = Array.isArray(raw.features) ? raw.features : [];
            const keptFeatures = [];
            for (const feat of sourceFeatures) {
                const props = { ...(feat.properties ?? {}) };
                const metrics = computeGeoJsonMetrics(feat.geometry);
                const res = evaluateMicroOpFeature(spec, props, metrics);
                if (res.keep) {
                    props[spec.outputField] = res.value;
                    keptFeatures.push({ type: "Feature", properties: props, geometry: feat.geometry ?? null });
                }
            }
            const { handle: outHandle } = await createTempVectorOutput(ctx, "gis_micro_op", ".geojson", async (outputPath) => {
                await writeFile(outputPath, JSON.stringify({
                    type: "FeatureCollection",
                    ...(raw.crs ? { crs: raw.crs } : {}),
                    features: keptFeatures,
                }), "utf8");
                return ctx.gdal.inspect(outputPath);
            });
            return {
                summary: `微算子「${spec.name}」执行完成（字段 ${spec.outputField}）→ ${outHandle.handleId}（保留 ${keptFeatures.length}/${sourceFeatures.length} 要素）`,
                outputHandle: outHandle.handleId,
                data: {
                    outputHandle: outHandle.handleId,
                    keptCount: keptFeatures.length,
                    totalCount: sourceFeatures.length,
                    outputField: spec.outputField,
                },
                warnings: [],
            };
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
        description: "生成轻量无头地图预览 PrintJobSpec（Web 版仅出规格，原生 Rust 版可栅格化成图），用于对话缩略图与 Visual-in-the-Loop 视觉质检。",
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
            // This TypeScript runtime has no native rasterizer (see the SSOT status
            // matrix: web = buildAutoStyle + harness hooks). Persist the spec as a
            // real artifact and say so explicitly instead of promising a PNG that
            // never gets written.
            const specPath = `${outputPath}.printjob.json`;
            await writeFile(specPath, JSON.stringify(spec, null, 2), "utf8");
            const warning = "当前 Web 运行时仅生成 PrintJobSpec 并写入 " +
                specPath +
                "；PNG/PDF/SVG 栅格化出图由 Rust 原生工作台（map-export）执行。";
            return {
                summary: `已生成预览出图规格（${handles.length} 个图层，96 DPI，Web 版仅出规格）`,
                data: { printJobSpec: spec, outputPath, specPath, rendered: false },
                warnings: [warning],
            };
        },
    }, {
        name: "gis_map_export_highres",
        risk: "L3",
        description: "生成带底图、标题、图例、比例尺与指北针的高清专题图 PrintJobSpec（L3；Web 版仅出规格，原生 Rust 版可栅格化 PNG/PDF）。",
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
            const specPath = `${outputPath}.printjob.json`;
            await writeFile(specPath, JSON.stringify(spec, null, 2), "utf8");
            const warning = "当前 Web 运行时仅生成高清出图 PrintJobSpec 并写入 " +
                specPath +
                "；实际 PNG/PDF 栅格化由 Rust 原生工作台（map-export）执行。";
            return {
                summary: `已生成高清专题出图规格：${filename}（${dpi} DPI, ${format.toUpperCase()}，Web 版仅出规格）`,
                data: { printJobSpec: spec, outputPath, specPath, rendered: false },
                warnings: [warning],
            };
        },
    });
}
//# sourceMappingURL=descriptors-harness.js.map