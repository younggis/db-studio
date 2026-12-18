import { mkdir, writeFile } from "node:fs/promises";
import path from "node:path";
import { GdalService, PostgisPushdownError, RasterAnalysisService, SpatialAnalysisService, crsUnitOf, detectGisEncoding, findInvalidDbfUtf8Field, } from "@db-studio/gis";
import { ScopeGuard, datasetHandleFromInfo, datasetHandleFromRasterInfo, isRasterHandle } from "../scope.js";
import { sanitizePreviewForModel } from "../context.js";
import { schema, handleSchema, fieldMappingsSchema, requireString, optionalString, optionalNumber, optionalBoolean, stringArray, arrayNumbers, fieldMappings, resolveLocalHandle, handleFromAnalysis, createTempLayer, createTempRasterOutput, createTempVectorOutput, outcomeFromRasterTemp, outcomeFromVectorTemp, resolveRasterLocalHandle, resolveVectorLocalHandle, outcomeFromTemp, operationOptions, resolvePostgresConnection, inspectHandle, PREDICATES, resolvePredicate, aggregationsArg, csvCell, MUTATING_EXTENSIONS, convertFormat, } from "./common.js";
export function appendRasterTools(tools) {
    tools.push({
        name: "gis_raster_terrain",
        description: "本地栅格地形分析（gdaldem）：坡度 slope、坡向 aspect、山体阴影 hillshade、TRI、TPI、roughness，输出临时 GeoTIFF（L2）。地理坐标系栅格结果可能存在单位偏差，建议先投影。",
        risk: "L2",
        inputSchema: schema({
            sourceHandle: handleSchema,
            mode: { type: "string", enum: ["slope", "aspect", "hillshade", "TRI", "TPI", "roughness"] },
            band: { type: "integer", minimum: 1 },
            scale: { type: "number", exclusiveMinimum: 0 },
            percent: { type: "boolean" },
            azimuth: { type: "number", minimum: 0, maximum: 360 },
            altitude: { type: "number", minimum: 0, maximum: 90 },
            verticalExaggeration: { type: "number", exclusiveMinimum: 0 },
            combined: { type: "boolean" },
            multidirectional: { type: "boolean" },
            computeEdges: { type: "boolean" },
            zeroForFlat: { type: "boolean" },
            slopeAlgorithm: { type: "string", enum: ["Horn", "ZevenbergenThorne"] },
        }, ["sourceHandle", "mode"]),
        async execute(args, ctx) {
            const source = resolveRasterLocalHandle(ctx, requireString(args, "sourceHandle"));
            const mode = requireString(args, "mode");
            const raster = new RasterAnalysisService(ctx.gdal);
            const { handle, info } = await createTempRasterOutput(ctx, "gis_raster_terrain", (outputPath) => raster.terrainDerivative(source.filePath, outputPath, {
                mode,
                band: optionalNumber(args, "band"),
                scale: optionalNumber(args, "scale"),
                percent: optionalBoolean(args, "percent"),
                azimuth: optionalNumber(args, "azimuth"),
                altitude: optionalNumber(args, "altitude"),
                verticalExaggeration: optionalNumber(args, "verticalExaggeration"),
                combined: optionalBoolean(args, "combined"),
                multidirectional: optionalBoolean(args, "multidirectional"),
                computeEdges: optionalBoolean(args, "computeEdges"),
                zeroForFlat: optionalBoolean(args, "zeroForFlat"),
                slopeAlgorithm: optionalString(args, "slopeAlgorithm"),
                signal: ctx.signal,
            }));
            const warnings = [];
            if (crsUnitOf(info.crs) === "degree") {
                warnings.push("源栅格使用地理坐标系，地形分析按经纬度单位计算，坡度/面积精度可能受影响；建议先重投影到投影坐标系。");
            }
            return outcomeFromRasterTemp("地形分析", handle, info, { mode }, warnings);
        },
    });
    tools.push({
        name: "gis_raster_contour",
        description: "从栅格生成等高线（gdal_contour），支持固定间隔 interval、base 偏移或固定 levels，输出临时矢量图层（L2）。",
        risk: "L2",
        inputSchema: schema({
            sourceHandle: handleSchema,
            interval: { type: "number", exclusiveMinimum: 0 },
            base: { type: "number" },
            levels: { type: "array", items: { type: "number" } },
            band: { type: "integer", minimum: 1 },
            attributeName: { type: "string" },
            layerName: { type: "string" },
            threeD: { type: "boolean" },
            polygonize: { type: "boolean" },
        }, ["sourceHandle"]),
        async execute(args, ctx) {
            const source = resolveRasterLocalHandle(ctx, requireString(args, "sourceHandle"));
            const raster = new RasterAnalysisService(ctx.gdal);
            const levelArgs = args.levels === undefined ? undefined : arrayNumbers(args, "levels");
            const layerName = optionalString(args, "layerName") ?? "contour";
            const { handle, info } = await createTempVectorOutput(ctx, "gis_raster_contour", ".gpkg", (outputPath) => raster.contour(source.filePath, outputPath, {
                interval: optionalNumber(args, "interval"),
                base: optionalNumber(args, "base"),
                levels: levelArgs,
                band: optionalNumber(args, "band"),
                attributeName: optionalString(args, "attributeName"),
                layerName,
                threeD: optionalBoolean(args, "threeD"),
                polygonize: optionalBoolean(args, "polygonize"),
                signal: ctx.signal,
            }), layerName);
            return outcomeFromVectorTemp("等高线生成", handle, info, layerName);
        },
    });
    tools.push({
        name: "gis_vector_to_raster",
        description: "本地矢量栅格化（gdal_rasterize）：按字段值或常数值烧录到栅格；可指定模板栅格保持相同范围/分辨率/CRS，或在投影矢量上用 cellSizeMeters 生成；输出临时 GeoTIFF（L2）。",
        risk: "L2",
        inputSchema: schema({
            sourceHandle: handleSchema,
            templateRasterHandle: handleSchema,
            cellSizeMeters: { type: "number", exclusiveMinimum: 0 },
            valueField: { type: "string" },
            burnValue: { type: "number" },
            allTouched: { type: "boolean" },
            outputType: { type: "string", enum: ["Byte", "Int16", "UInt16", "Int32", "UInt32", "Float32", "Float64"] },
            nodataValue: { type: "number" },
            targetCrs: { type: "string" },
        }, ["sourceHandle"]),
        async execute(args, ctx) {
            const source = resolveVectorLocalHandle(ctx, requireString(args, "sourceHandle"));
            const templateHandleId = optionalString(args, "templateRasterHandle");
            const templatePath = templateHandleId ? resolveRasterLocalHandle(ctx, templateHandleId).filePath : undefined;
            const raster = new RasterAnalysisService(ctx.gdal);
            let warnings = [];
            const { handle, info } = await createTempRasterOutput(ctx, "gis_vector_to_raster", async (outputPath) => {
                const result = await raster.vectorToRaster(source.filePath, outputPath, {
                    sourceLayer: source.handle.layerName,
                    templateRasterPath: templatePath,
                    cellSizeMeters: optionalNumber(args, "cellSizeMeters"),
                    valueField: optionalString(args, "valueField"),
                    burnValue: optionalNumber(args, "burnValue"),
                    allTouched: optionalBoolean(args, "allTouched"),
                    outputType: optionalString(args, "outputType"),
                    nodataValue: optionalNumber(args, "nodataValue"),
                    targetCrs: optionalString(args, "targetCrs"),
                    signal: ctx.signal,
                });
                warnings = result.warnings;
                return result.info;
            });
            return outcomeFromRasterTemp("矢量转栅格", handle, info, { valueField: optionalString(args, "valueField") ?? null }, warnings);
        },
    });
    tools.push({
        name: "gis_raster_resample",
        description: "本地栅格重采样（gdalwarp），支持指定 width/height 或 xRes/yRes 及 nearest/bilinear/cubic/average/mode 等算法，输出临时 GeoTIFF（L2）。",
        risk: "L2",
        inputSchema: schema({
            sourceHandle: handleSchema,
            width: { type: "integer", minimum: 1 },
            height: { type: "integer", minimum: 1 },
            xRes: { type: "number", exclusiveMinimum: 0 },
            yRes: { type: "number", exclusiveMinimum: 0 },
            resampling: { type: "string", enum: ["nearest", "bilinear", "cubic", "cubicspline", "lanczos", "average", "mode", "max", "min", "med", "q1", "q3"] },
        }, ["sourceHandle"]),
        async execute(args, ctx) {
            const source = resolveRasterLocalHandle(ctx, requireString(args, "sourceHandle"));
            const raster = new RasterAnalysisService(ctx.gdal);
            const resampling = optionalString(args, "resampling");
            const { handle, info } = await createTempRasterOutput(ctx, "gis_raster_resample", (outputPath) => raster.resample(source.filePath, outputPath, {
                width: optionalNumber(args, "width"),
                height: optionalNumber(args, "height"),
                xRes: optionalNumber(args, "xRes"),
                yRes: optionalNumber(args, "yRes"),
                resampling,
                signal: ctx.signal,
            }));
            return outcomeFromRasterTemp("栅格重采样", handle, info, { resampling: resampling ?? "nearest" });
        },
    });
    tools.push({
        name: "gis_raster_mosaic",
        description: "本地栅格镶嵌（gdalbuildvrt + GTiff），合并两个以上栅格；可指定 targetCrs 和 resampling，输出临时 GeoTIFF（L2）。",
        risk: "L2",
        inputSchema: schema({
            sourceHandles: { type: "array", items: handleSchema, minItems: 2 },
            targetCrs: { type: "string" },
            resampling: { type: "string", enum: ["nearest", "bilinear", "cubic", "cubicspline", "lanczos", "average", "mode", "max", "min", "med", "q1", "q3"] },
        }, ["sourceHandles"]),
        async execute(args, ctx) {
            const inputHandles = stringArray(args, "sourceHandles", true);
            if (inputHandles.length < 2)
                throw new Error("Argument 'sourceHandles' requires at least two raster handles.");
            const inputPaths = inputHandles.map((handleId) => resolveRasterLocalHandle(ctx, handleId).filePath);
            const raster = new RasterAnalysisService(ctx.gdal);
            const resampling = optionalString(args, "resampling");
            const { handle, info } = await createTempRasterOutput(ctx, "gis_raster_mosaic", (outputPath) => raster.mosaic(inputPaths, outputPath, {
                targetCrs: optionalString(args, "targetCrs"),
                resampling,
                signal: ctx.signal,
            }));
            return outcomeFromRasterTemp("栅格镶嵌", handle, info, { sourceCount: inputPaths.length, targetCrs: optionalString(args, "targetCrs") ?? info.crs });
        },
    });
    tools.push({
        name: "gis_raster_reclassify",
        description: "本地栅格重分类（基于内存栅格）：rules 为 [{value 或 min/max, newValue}]，先匹配精确 value，再匹配 min <= 值 < max 的区间；输出临时 GeoTIFF（L2，最多约 800 万像素）。",
        risk: "L2",
        inputSchema: schema({
            sourceHandle: handleSchema,
            band: { type: "integer", minimum: 1 },
            rules: {
                type: "array",
                items: {
                    type: "object",
                    properties: {
                        value: { type: "number" },
                        min: { type: "number" },
                        max: { type: "number" },
                        newValue: { type: "number" },
                    },
                    required: ["newValue"],
                    additionalProperties: false,
                },
                minItems: 1,
            },
            nodataValue: { type: "number" },
            unmatchedValue: { type: "number" },
            outputType: { type: "string", enum: ["Float32", "Float64"] },
        }, ["sourceHandle", "rules"]),
        async execute(args, ctx) {
            const source = resolveRasterLocalHandle(ctx, requireString(args, "sourceHandle"));
            if (!Array.isArray(args.rules) || args.rules.length === 0)
                throw new Error("Argument 'rules' must be a non-empty array.");
            const rules = args.rules.map((entry, index) => {
                if (!entry || typeof entry !== "object" || Array.isArray(entry))
                    throw new Error(`Rule ${index + 1} must be an object.`);
                const record = entry;
                const readNumber = (key) => {
                    const value = record[key];
                    if (value === undefined || value === null || value === "")
                        return undefined;
                    const number = Number(value);
                    if (!Number.isFinite(number))
                        throw new Error(`Rule ${index + 1} field '${key}' must be a finite number.`);
                    return number;
                };
                const newValue = readNumber("newValue");
                if (newValue === undefined)
                    throw new Error(`Rule ${index + 1} requires newValue.`);
                return {
                    value: readNumber("value"),
                    min: readNumber("min"),
                    max: readNumber("max"),
                    newValue,
                };
            });
            const raster = new RasterAnalysisService(ctx.gdal);
            const { handle, info } = await createTempRasterOutput(ctx, "gis_raster_reclassify", (outputPath) => raster.reclassify(source.filePath, outputPath, {
                band: optionalNumber(args, "band"),
                rules,
                nodataValue: optionalNumber(args, "nodataValue"),
                unmatchedValue: optionalNumber(args, "unmatchedValue"),
                outputType: optionalString(args, "outputType"),
                signal: ctx.signal,
            }));
            return outcomeFromRasterTemp("栅格重分类", handle, info, { ruleCount: rules.length });
        },
    });
    tools.push({
        name: "gis_raster_to_polygon",
        description: "本地栅格转面（类似 Raster to Polygon）：将相同值的连通像元区域提取为多边形并写入临时 GeoPackage，附带 value 与 cell_count 字段（L2，最多约 800 万像素）。",
        risk: "L2",
        inputSchema: schema({
            sourceHandle: handleSchema,
            band: { type: "integer", minimum: 1 },
            valueField: { type: "string" },
            layerName: { type: "string" },
            connectivity: { type: "integer", enum: [4, 8] },
            minPixels: { type: "integer", minimum: 1 },
        }, ["sourceHandle"]),
        async execute(args, ctx) {
            const source = resolveRasterLocalHandle(ctx, requireString(args, "sourceHandle"));
            const raster = new RasterAnalysisService(ctx.gdal);
            const layerName = optionalString(args, "layerName") ?? "polygons";
            const { handle, info } = await createTempVectorOutput(ctx, "gis_raster_to_polygon", ".gpkg", (outputPath) => raster.rasterToPolygon(source.filePath, outputPath, {
                band: optionalNumber(args, "band"),
                valueField: optionalString(args, "valueField"),
                layerName,
                connectivity: optionalNumber(args, "connectivity") === 8 ? 8 : 4,
                minPixels: optionalNumber(args, "minPixels"),
                signal: ctx.signal,
            }), layerName);
            return outcomeFromVectorTemp("栅格转面", handle, info, layerName);
        },
    });
    tools.push({
        name: "gis_zonal_statistics",
        description: "本地分区统计（类似 Zonal Statistics as Table）：按矢量分区字段统计栅格 count/min/max/sum/mean/stddev，返回统计表（只读 L1，最多约 800 万像素）。",
        risk: "L1",
        inputSchema: schema({
            rasterHandle: handleSchema,
            zoneHandle: handleSchema,
            zoneField: { type: "string" },
            band: { type: "integer", minimum: 1 },
            stats: { type: "array", items: { type: "string", enum: ["count", "min", "max", "sum", "mean", "stddev"] } },
            allTouched: { type: "boolean" },
            maxRows: { type: "integer", minimum: 1, maximum: 50000 },
        }, ["rasterHandle", "zoneHandle", "zoneField"]),
        async execute(args, ctx) {
            const rasterHandle = resolveRasterLocalHandle(ctx, requireString(args, "rasterHandle"));
            const zoneHandle = resolveVectorLocalHandle(ctx, requireString(args, "zoneHandle"));
            const raster = new RasterAnalysisService(ctx.gdal);
            const zoneField = requireString(args, "zoneField");
            const result = await raster.zonalStatistics(rasterHandle.filePath, zoneHandle.filePath, {
                zoneLayer: zoneHandle.handle.layerName,
                zoneField,
                band: optionalNumber(args, "band"),
                stats: args.stats === undefined ? undefined : stringArray(args, "stats"),
                allTouched: optionalBoolean(args, "allTouched"),
                maxRows: optionalNumber(args, "maxRows"),
                signal: ctx.signal,
            });
            return {
                summary: `分区统计完成：${result.zoneCount} 个分区，有效像元 ${result.pixelCount}，字段 ${result.zoneField}（${result.stats.join("/")}）`,
                data: result,
                warnings: result.warnings,
            };
        },
    });
    tools.push({
        name: "gis_extract_raster_values",
        description: "将栅格像元值提取到点图层（Extract Values to Points），输出带提取值字段的临时 GeoPackage 点图层（L2，最多约 5 万点/800 万像素）。",
        risk: "L2",
        inputSchema: schema({
            rasterHandle: handleSchema,
            pointHandle: handleSchema,
            band: { type: "integer", minimum: 1 },
            fieldName: { type: "string" },
            layerName: { type: "string" },
        }, ["rasterHandle", "pointHandle"]),
        async execute(args, ctx) {
            const rasterHandle = resolveRasterLocalHandle(ctx, requireString(args, "rasterHandle"));
            const pointHandle = resolveVectorLocalHandle(ctx, requireString(args, "pointHandle"));
            const raster = new RasterAnalysisService(ctx.gdal);
            const layerName = optionalString(args, "layerName") ?? "extracted_points";
            let extractResult;
            const { handle, info } = await createTempVectorOutput(ctx, "gis_extract_raster_values", ".gpkg", async (outputPath) => {
                extractResult = await raster.extractValues(rasterHandle.filePath, pointHandle.filePath, outputPath, {
                    sourceLayer: pointHandle.handle.layerName,
                    band: optionalNumber(args, "band"),
                    fieldName: optionalString(args, "fieldName"),
                    layerName,
                    signal: ctx.signal,
                });
                return extractResult.info;
            }, layerName);
            if (!extractResult)
                throw new Error("Raster value extraction did not return a result.");
            const outcome = outcomeFromVectorTemp("点提取栅格值", handle, info, layerName, {
                fieldName: extractResult.fieldName,
                totalFeatures: extractResult.totalFeatures,
                extractedFeatures: extractResult.extractedFeatures,
                nodataFeatures: extractResult.nodataFeatures,
                outsideFeatures: extractResult.outsideFeatures,
            }, extractResult.warnings);
            outcome.summary = `点提取栅格值完成：生成 ${handle.handleId}（${extractResult.extractedFeatures}/${extractResult.totalFeatures} 点成功提取，字段 ${extractResult.fieldName}）`;
            return outcome;
        },
    });
    tools.push({
        name: "gis_interpolate_raster",
        description: "本地点插值生成栅格（gdal_grid）：支持 invdist（IDW）/linear/nearest/average；可提供 templateRasterHandle 复用范围/尺寸/CRS，或对投影点图层设置 cellSizeMeters；输出临时 GeoTIFF（L2）。",
        risk: "L2",
        inputSchema: schema({
            sourceHandle: handleSchema,
            zField: { type: "string" },
            algorithm: { type: "string", enum: ["invdist", "linear", "nearest", "average"] },
            templateRasterHandle: handleSchema,
            cellSizeMeters: { type: "number", exclusiveMinimum: 0 },
            power: { type: "number", exclusiveMinimum: 0 },
            smoothing: { type: "number", minimum: 0 },
            radius: { type: "number", exclusiveMinimum: 0 },
            minPoints: { type: "integer", minimum: 1 },
            maxPoints: { type: "integer", minimum: 1 },
        }, ["sourceHandle", "zField", "algorithm"]),
        async execute(args, ctx) {
            const source = resolveVectorLocalHandle(ctx, requireString(args, "sourceHandle"));
            const templateHandleId = optionalString(args, "templateRasterHandle");
            const templatePath = templateHandleId ? resolveRasterLocalHandle(ctx, templateHandleId).filePath : undefined;
            const raster = new RasterAnalysisService(ctx.gdal);
            const algorithm = requireString(args, "algorithm");
            const { handle, info } = await createTempRasterOutput(ctx, "gis_interpolate_raster", (outputPath) => raster.interpolate(source.filePath, outputPath, {
                sourceLayer: source.handle.layerName,
                zField: requireString(args, "zField"),
                algorithm,
                templateRasterPath: templatePath,
                cellSizeMeters: optionalNumber(args, "cellSizeMeters"),
                power: optionalNumber(args, "power"),
                smoothing: optionalNumber(args, "smoothing"),
                radius: optionalNumber(args, "radius"),
                minPoints: optionalNumber(args, "minPoints"),
                maxPoints: optionalNumber(args, "maxPoints"),
                signal: ctx.signal,
            }));
            return outcomeFromRasterTemp("点插值栅格", handle, info, { algorithm });
        },
    });
}
//# sourceMappingURL=descriptors-raster.js.map