import { existsSync } from "node:fs";
import { randomUUID } from "node:crypto";
import { mkdir, rm, stat, writeFile } from "node:fs/promises";
import path from "node:path";
import { GdalService, formatGdalCommand, geoPackageFidColumnName, geoPackageGeometryColumnName, loadGisNativeAddon, resolveGisEngineMode, } from "../index.js";
import { pickGdalEnvMap, resolveNativeGdalBin } from "../native.js";
import { crsCodesEqual, crsEpsgCode, crsUnitOf, normalizeCrsCode } from "./crs.js";
import { SqlSafetyError, buildAttributeJoinSql, buildBufferSql, buildCalcGeometrySql, buildCalculateFieldSql, buildCreateGridSql, buildDelaunayTriangulationSql, buildDeleteDuplicatesSql, buildDissolveSql, buildFindDuplicatesSql, buildGroupStatsSql, buildIdentitySql, buildLinesToPolygonsSql, buildMinimumBoundingBoxSql, buildNearestNeighborSql, buildPointsAlongLinesSql, buildPolygonsToLinesSql, buildSpatialFilterSql, buildSpatialJoinSql, buildSplitLineAtPointSql, buildSplitLinesSql, buildSplitPolygonByLineSql, buildSymDifferenceSql, buildXyToPointsSql, quoteSqlIdentifier, spatialPredicateSql, validateWhereClause, } from "./sql.js";
import { TempGpkgWorkspace } from "./workspace.js";
import { compilePostgisOperation } from "./postgis-compiler.js";
import { PostgisPushdownError, } from "./postgis-executor.js";
export class AnalysisError extends Error {
    code;
    constructor(message, code) {
        super(message);
        this.code = code;
        this.name = "AnalysisError";
    }
}
export class AnalysisUnsupportedError extends AnalysisError {
    constructor(message) {
        super(message, "UNSUPPORTED_ANALYSIS");
        this.name = "AnalysisUnsupportedError";
    }
}
const SUPPORTED_BUFFER_METRICS = ["area_m2", "area_km2", "length_m", "perimeter_m"];
function uniqueFieldName(base, fields) {
    const used = new Set(fields.map((field) => field.toLocaleLowerCase("en-US")));
    if (!used.has(base.toLocaleLowerCase("en-US")))
        return base;
    let suffix = 2;
    while (used.has(`${base}_${suffix}`.toLocaleLowerCase("en-US")))
        suffix += 1;
    return `${base}_${suffix}`;
}
function requireExistingFields(fields, available, label) {
    if (!Array.isArray(fields) || fields.length === 0) {
        throw new AnalysisError(`${label} requires at least one field.`, "INVALID_ARGUMENT");
    }
    const availableSet = new Set(available);
    const normalized = [];
    for (const field of fields) {
        if (typeof field !== "string" || !field.trim() || !availableSet.has(field)) {
            throw new AnalysisError(`Field '${String(field)}' does not exist in ${label}.`, "INVALID_ARGUMENT");
        }
        normalized.push(field);
    }
    return normalized;
}
function requireProjectedForMetric(layerInfo, operation) {
    if (crsUnitOf(layerInfo.crs) === "degree") {
        throw new AnalysisError(`${operation} requires a projected (metric) CRS, but layer '${layerInfo.name}' uses ${layerInfo.crs ?? "unknown CRS"}. Reproject first.`, "CRS_REQUIRES_PROJECTION");
    }
}
function validateCrsText(value, label) {
    const text = value?.trim();
    if (!text || text.length > 200 || /[\u0000-\u001f\u007f]/.test(text) || text.startsWith("-")) {
        throw new AnalysisError(`${label} must be a valid CRS identifier such as EPSG:4326.`, "INVALID_ARGUMENT");
    }
    return text;
}
function sanitizeLayerName(value, fallback) {
    const candidate = (value ?? fallback).trim() || fallback;
    if (candidate.length > 128 || /[\u0000-\u001f\u007f]/.test(candidate)) {
        throw new AnalysisError("Output layer name is invalid.", "INVALID_ARGUMENT");
    }
    return candidate;
}
function driverForPath(outputPath) {
    const extension = path.extname(outputPath).toLowerCase();
    const map = {
        ".gpkg": "GPKG",
        ".geojson": "GeoJSON",
        ".json": "GeoJSON",
        ".shp": "ESRI Shapefile",
        ".sqlite": "SQLite",
        ".kml": "KML",
        ".tab": "MapInfo File",
        ".csv": "CSV",
    };
    return map[extension] ?? "GPKG";
}
function validateTolerance(value, label) {
    if (!Number.isFinite(value) || value <= 0) {
        throw new AnalysisError(`${label} must be a positive finite number.`, "INVALID_ARGUMENT");
    }
    return value;
}
function appendGeoPackageLayerOptions(args, outputPath, layer) {
    if (path.extname(outputPath).toLowerCase() !== ".gpkg")
        return;
    const fidColumn = geoPackageFidColumnName([layer]);
    const geometryName = geoPackageGeometryColumnName([layer]);
    if (fidColumn)
        args.push("-lco", `FID=${fidColumn}`);
    if (geometryName)
        args.push("-lco", `GEOMETRY_NAME=${geometryName}`);
}
function appendGeoPackageFieldOptions(args, outputPath, fields) {
    if (path.extname(outputPath).toLowerCase() !== ".gpkg" || !fields?.length)
        return;
    const lower = new Set(fields.map((field) => field.toLocaleLowerCase("en-US")));
    if (lower.has("fid")) {
        let suffix = 2;
        while (lower.has(`fid_${suffix}`))
            suffix += 1;
        args.push("-lco", `FID=fid_${suffix}`);
    }
    if (lower.has("geom")) {
        let suffix = 1;
        let geometryName = "geometry";
        while (lower.has(geometryName)) {
            suffix += 1;
            geometryName = `geometry_${suffix}`;
        }
        args.push("-lco", `GEOMETRY_NAME=${geometryName}`);
    }
}
function geometryFamily(type) {
    if (!type)
        return null;
    const normalized = type.toUpperCase().replace(/^3D\s+/, "").replace(/^2\.5D\s+/, "").replace(/[ZM]+$/g, "").replace(/[^A-Z]/g, "");
    if (normalized.includes("POINT"))
        return "point";
    if (normalized.includes("LINE"))
        return "line";
    if (normalized.includes("POLYGON"))
        return "polygon";
    if (normalized.includes("GEOMETRY"))
        return "any";
    return null;
}
function toSourceLayerOption(sourceLayer) {
    return sourceLayer ? { sourceLayer } : {};
}
function emptyLayerError(sourcePath, layers, requested) {
    return new Error(`Layer '${requested ?? "(default)"}' was not found in ${path.basename(sourcePath)}. ` +
        `Available layers: ${layers.map((layer) => layer.name).join(", ") || "(none)"}.`);
}
function uniqueOutputPathForLayer(outputPath) {
    return outputPath;
}
async function writeFileUtf8(filePath, content) {
    await writeFile(filePath, content, "utf8");
}
export class SpatialAnalysisService {
    gdal;
    tempRoot;
    externalLog;
    inspectCache = new Map();
    constructor(options = {}) {
        this.tempRoot = options.tempRoot;
        this.externalLog = options.onLog;
        this.gdal = options.gdal ?? new GdalService(options.env ?? process.env, {
            onLog: (entry) => this.externalLog?.(entry),
        });
    }
    capabilities() {
        return this.gdal.spatialCapabilities();
    }
    emit(entry) {
        if (!this.externalLog)
            return;
        try {
            this.externalLog({ timestamp: new Date().toISOString(), ...entry });
        }
        catch { /* logging must never break analysis */ }
    }
    emitSql(sql, dialect = "SQLite/SpatiaLite") {
        this.emit({ level: "debug", source: "sql", event: "sql:exec", text: `[${dialect}] ${sql}`, sql });
    }
    async inspectCached(sourcePath) {
        const resolved = path.resolve(sourcePath);
        let signature = "";
        try {
            const stats = await stat(resolved);
            signature = `${stats.mtimeMs}:${stats.size}`;
        }
        catch { /* inspect will report the missing file with the real GDAL error */ }
        const cached = this.inspectCache.get(resolved);
        if (cached && signature && cached.signature === signature)
            return cached.info;
        const info = await this.gdal.inspect(resolved);
        if (signature) {
            if (this.inspectCache.size > 200)
                this.inspectCache.clear();
            this.inspectCache.set(resolved, { signature, info });
        }
        return info;
    }
    async selectLayer(sourcePath, sourceLayer) {
        const info = await this.inspectCached(sourcePath);
        const layer = sourceLayer
            ? info.layers.find((candidate) => candidate.name === sourceLayer)
            : info.layers[0];
        if (!layer)
            throw emptyLayerError(sourcePath, info.layers, sourceLayer);
        return {
            info,
            layer,
            fields: layer.fields.map((field) => field.name),
            geometryColumn: layer.geometryFields?.[0]?.name ?? "geom",
            fidColumn: layer.fidColumnName ?? "fid",
        };
    }
    async withWorkspace(work) {
        const workspace = await TempGpkgWorkspace.create(this.gdal, { parentDir: this.tempRoot });
        try {
            return await work(workspace);
        }
        finally {
            await workspace.dispose();
        }
    }
    async prepareOutput(outputPath) {
        if (!outputPath.trim())
            throw new AnalysisError("Output path cannot be empty.", "INVALID_ARGUMENT");
        const resolved = path.resolve(outputPath);
        await mkdir(path.dirname(resolved), { recursive: true });
        if (existsSync(resolved))
            await rm(resolved, { force: true });
        return resolved;
    }
    async runOgrDirect(args, outputPath) {
        const startedAt = Date.now();
        this.emit({ level: "debug", source: "analysis", event: "ogr2ogr:plan", text: formatGdalCommand("ogr2ogr", args) });
        try {
            await this.gdal.executeOgr2Ogr(args);
        }
        catch (error) {
            if (existsSync(outputPath))
                await rm(outputPath, { force: true }).catch(() => undefined);
            throw error;
        }
        return { startedAt };
    }
    async inspectOutput(outputPath, layerName, startedAt, warnings = []) {
        const info = await this.gdal.inspect(outputPath);
        const layer = info.layers.find((candidate) => candidate.name === layerName) ?? info.layers[0];
        if (!layer)
            throw new Error(`Analysis output layer '${layerName}' was not readable.`);
        return {
            outputPath: path.resolve(outputPath),
            layerName: layer.name,
            featureCount: layer.featureCount,
            geometryType: layer.geometryType,
            crs: layer.crs,
            extent: layer.extent,
            fields: layer.fields,
            warnings: [...warnings, ...(info.warnings ?? [])],
            durationMs: Date.now() - startedAt,
        };
    }
    async runSqlToOutput(workspace, sql, outputPath, layerName, options, outputFields) {
        this.emitSql(sql);
        const resolved = await this.prepareOutput(outputPath);
        const startedAt = Date.now();
        const args = [
            "-f", driverForPath(resolved),
            resolved,
            "-nln", layerName,
            "-dialect", "SQLite",
            "-sql", sql,
            workspace.path,
            "-gt", "unlimited",
            "-progress",
        ];
        if (path.extname(resolved).toLowerCase() === ".gpkg") {
            args.push("-lco", "SPATIAL_INDEX=YES");
            const attributeFields = outputFields?.[0]?.toLocaleLowerCase("en-US") === "geom"
                ? outputFields.slice(1)
                : outputFields;
            appendGeoPackageFieldOptions(args, resolved, attributeFields);
        }
        try {
            await this.gdal.executeOgr2Ogr(args, {
                signal: options.signal,
                onProgress: options.onProgress,
            });
        }
        catch (error) {
            if (existsSync(resolved))
                await rm(resolved, { force: true }).catch(() => undefined);
            throw error;
        }
        return this.inspectOutput(resolved, layerName, startedAt);
    }
    async queryRows(workspace, sql, signal, options = {}) {
        this.emitSql(sql);
        const chunks = [];
        let length = 0;
        const maxBytes = 32 * 1024 * 1024;
        const args = [
            "-f", "GeoJSON", "/vsistdout/",
            "-dialect", "SQLite",
            "-sql", sql,
            workspace.path,
        ];
        try {
            await this.gdal.executeOgr2Ogr(args, { signal }, (chunk) => {
                length += chunk.length;
                if (length > maxBytes)
                    throw new Error("Spatial analysis query output exceeds 32 MiB.");
                chunks.push(chunk);
            });
        }
        catch (error) {
            if (error instanceof SqlSafetyError)
                throw error;
            throw error;
        }
        const text = chunks.join("").trim();
        if (!text)
            return [];
        let parsed;
        try {
            parsed = JSON.parse(text);
        }
        catch {
            throw new Error("Spatial analysis statistic query returned invalid JSON.");
        }
        const rows = (Array.isArray(parsed.features) ? parsed.features : [])
            .map((feature) => {
            const properties = feature.properties;
            return properties && typeof properties === "object" && !Array.isArray(properties)
                ? { ...properties }
                : {};
        });
        return options.rowLimit ? rows.slice(0, options.rowLimit) : rows;
    }
    async reproject(sourcePath, outputPath, options) {
        const targetCrs = options.targetCrs?.trim();
        if (!targetCrs || targetCrs.length > 200 || /[\u0000-\u001f\u007f]/.test(targetCrs) || targetCrs.startsWith("-")) {
            throw new AnalysisError("Target CRS must be a valid CRS identifier such as EPSG:4547.", "INVALID_ARGUMENT");
        }
        const source = await this.selectLayer(sourcePath, options.sourceLayer);
        const resolved = await this.prepareOutput(outputPath);
        const layerName = sanitizeLayerName(options.outputLayerName, source.layer.name);
        const startedAt = Date.now();
        const args = [
            "-f", driverForPath(resolved), resolved, sourcePath,
            ...(options.sourceLayer ? [options.sourceLayer] : []),
            "-nln", layerName,
            "-t_srs", targetCrs,
            ...(options.sourceCrs ? ["-s_srs", options.sourceCrs] : []),
            "-gt", "unlimited",
            "-progress",
        ];
        appendGeoPackageLayerOptions(args, resolved, source.layer);
        try {
            this.emit({ level: "debug", source: "analysis", event: "ogr2ogr:plan", text: formatGdalCommand("ogr2ogr", args) });
            await this.gdal.executeOgr2Ogr(args, { signal: options.signal, onProgress: options.onProgress });
        }
        catch (error) {
            if (existsSync(resolved))
                await rm(resolved, { force: true }).catch(() => undefined);
            throw error;
        }
        return this.inspectOutput(resolved, layerName, startedAt);
    }
    async fixGeometry(sourcePath, outputPath, options = {}) {
        if (options.dropEmpty) {
            return this.withWorkspace(async (workspace) => {
                const source = await workspace.importLayer(sourcePath, {
                    ...toSourceLayerOption(options.sourceLayer),
                    signal: options.signal,
                    onProgress: options.onProgress,
                });
                const layerName = sanitizeLayerName(options.outputLayerName, source.sourceLayer);
                const fields = source.fieldNames.map((field) => quoteSqlIdentifier(field)).join(", ");
                const geom = quoteSqlIdentifier(source.geometryColumn);
                const sql = `SELECT ${fields ? `${fields}, ` : ""}ST_MakeValid(${geom}) AS ${quoteSqlIdentifier("geom")} FROM ${quoteSqlIdentifier(source.alias)} WHERE NOT ST_IsEmpty(ST_MakeValid(${geom}))`;
                return this.runSqlToOutput(workspace, sql, outputPath, layerName, options, source.fieldNames);
            });
        }
        const source = await this.selectLayer(sourcePath, options.sourceLayer);
        const resolved = await this.prepareOutput(outputPath);
        const layerName = sanitizeLayerName(options.outputLayerName, source.layer.name);
        const startedAt = Date.now();
        const runtimeEnv = this.gdal.getRuntimeEnv();
        const native = loadGisNativeAddon(runtimeEnv);
        const nativeGdalBin = native?.geosSingleLayerOpAsync ? resolveNativeGdalBin(runtimeEnv) : null;
        if (native?.geosSingleLayerOpAsync && nativeGdalBin && !options.signal?.aborted && !this.externalLog) {
            try {
                await native.geosSingleLayerOpAsync(JSON.stringify({
                    operation: "fix_geometry",
                    inputPath: path.resolve(sourcePath),
                    outputPath: resolved,
                    driverName: driverForPath(resolved),
                    layerName: source.layer.name,
                    outputLayerName: layerName,
                    gdalBin: nativeGdalBin,
                    env: pickGdalEnvMap(runtimeEnv),
                }));
                options.onProgress?.(100);
                return this.inspectOutput(resolved, layerName, startedAt);
            }
            catch (nativeError) {
                if (resolveGisEngineMode(runtimeEnv) === "rust")
                    throw nativeError;
                if (existsSync(resolved))
                    await rm(resolved, { force: true }).catch(() => undefined);
            }
        }
        const args = [
            "-f", driverForPath(resolved), resolved, sourcePath,
            ...(options.sourceLayer ? [options.sourceLayer] : []),
            "-nln", layerName,
            "-makevalid",
            "-gt", "unlimited",
            "-progress",
        ];
        appendGeoPackageLayerOptions(args, resolved, source.layer);
        try {
            await this.gdal.executeOgr2Ogr(args, { signal: options.signal, onProgress: options.onProgress });
        }
        catch (error) {
            if (existsSync(resolved))
                await rm(resolved, { force: true }).catch(() => undefined);
            throw error;
        }
        return this.inspectOutput(resolved, layerName, startedAt, ["已启用 MakeValid：修复后的几何可能改变类型或变为空几何。"]);
    }
    async simplify(sourcePath, outputPath, options) {
        const tolerance = validateTolerance(options.tolerance, "Simplify tolerance");
        if (options.preserveTopology === false) {
            const source = await this.selectLayer(sourcePath, options.sourceLayer);
            const resolved = await this.prepareOutput(outputPath);
            const layerName = sanitizeLayerName(options.outputLayerName, source.layer.name);
            const startedAt = Date.now();
            const args = [
                "-f", driverForPath(resolved), resolved, sourcePath,
                ...(options.sourceLayer ? [options.sourceLayer] : []),
                "-nln", layerName,
                "-simplify", String(tolerance),
                "-gt", "unlimited",
                "-progress",
            ];
            appendGeoPackageLayerOptions(args, resolved, source.layer);
            try {
                await this.gdal.executeOgr2Ogr(args, { signal: options.signal, onProgress: options.onProgress });
            }
            catch (error) {
                if (existsSync(resolved))
                    await rm(resolved, { force: true }).catch(() => undefined);
                throw error;
            }
            return this.inspectOutput(resolved, layerName, startedAt);
        }
        return this.withWorkspace(async (workspace) => {
            const source = await workspace.importLayer(sourcePath, {
                ...toSourceLayerOption(options.sourceLayer),
                signal: options.signal,
                onProgress: options.onProgress,
            });
            const layerName = sanitizeLayerName(options.outputLayerName, source.sourceLayer);
            const fields = source.fieldNames.map((field) => quoteSqlIdentifier(field)).join(", ");
            const sql = `SELECT ${fields ? `${fields}, ` : ""}ST_SimplifyPreserveTopology(${quoteSqlIdentifier(source.geometryColumn)}, ${tolerance}) AS ${quoteSqlIdentifier("geom")} FROM ${quoteSqlIdentifier(source.alias)}`;
            return this.runSqlToOutput(workspace, sql, outputPath, layerName, options, source.fieldNames);
        });
    }
    async multipartToSinglepart(sourcePath, outputPath, options = {}) {
        const source = await this.selectLayer(sourcePath, options.sourceLayer);
        const resolved = await this.prepareOutput(outputPath);
        const layerName = sanitizeLayerName(options.outputLayerName, source.layer.name);
        const startedAt = Date.now();
        const args = [
            "-f", driverForPath(resolved), resolved, sourcePath,
            ...(options.sourceLayer ? [options.sourceLayer] : []),
            "-nln", layerName,
            "-explodecollections",
            "-gt", "unlimited",
            "-progress",
        ];
        appendGeoPackageLayerOptions(args, resolved, source.layer);
        try {
            await this.gdal.executeOgr2Ogr(args, { signal: options.signal, onProgress: options.onProgress });
        }
        catch (error) {
            if (existsSync(resolved))
                await rm(resolved, { force: true }).catch(() => undefined);
            throw error;
        }
        return this.inspectOutput(resolved, layerName, startedAt);
    }
    async mergeLayers(sources, outputPath, options = {}) {
        if (!Array.isArray(sources) || sources.length < 2) {
            throw new AnalysisError("merge_layers requires at least two input handles.", "INVALID_ARGUMENT");
        }
        const normalizedSources = sources.map((source, index) => {
            if (typeof source === "string")
                return { key: `src${index + 1}`, path: source };
            return { key: `src${index + 1}`, path: source.path, sourceLayer: source.sourceLayer };
        });
        const layers = await Promise.all(normalizedSources.map(async (source) => this.selectLayer(source.path, source.sourceLayer)));
        for (let index = 1; index < layers.length; index += 1) {
            const firstCrs = layers[0].layer.crs;
            const nextCrs = layers[index].layer.crs;
            if (firstCrs && nextCrs && !crsCodesEqual(firstCrs, nextCrs)) {
                throw new AnalysisError(`CRS mismatch: ${firstCrs} vs ${nextCrs}. Reproject all inputs to the same CRS before merging.`, "CRS_MISMATCH");
            }
            const firstFamily = geometryFamily(layers[0].layer.geometryType);
            const nextFamily = geometryFamily(layers[index].layer.geometryType);
            if (firstFamily && nextFamily && firstFamily !== "any" && nextFamily !== "any" && firstFamily !== nextFamily) {
                throw new AnalysisError(`Geometry type mismatch: ${layers[0].layer.geometryType} vs ${layers[index].layer.geometryType}. Convert to a compatible geometry family before merging.`, "GEOMETRY_MISMATCH");
            }
        }
        const fieldLists = layers.map((layer) => layer.fields);
        const mode = options.fieldUnionMode ?? "union";
        let unionFields;
        if (mode === "first")
            unionFields = [...fieldLists[0]];
        else if (mode === "intersection")
            unionFields = fieldLists[0].filter((field) => fieldLists.slice(1).every((list) => list.includes(field)));
        else {
            const seen = new Set();
            unionFields = [];
            for (const list of fieldLists)
                for (const field of list)
                    if (!seen.has(field)) {
                        seen.add(field);
                        unionFields.push(field);
                    }
        }
        return this.withWorkspace(async (workspace) => {
            const staged = [];
            for (const source of normalizedSources) {
                staged.push(await workspace.importLayer(source.path, {
                    ...toSourceLayerOption(source.sourceLayer),
                    alias: source.key,
                    signal: options.signal,
                    onProgress: options.onProgress,
                }));
            }
            const selectColumns = unionFields.map((field) => quoteSqlIdentifier(field)).join(", ");
            const selects = staged.map((layer) => {
                const expressions = unionFields.map((field) => layer.fieldNames.includes(field)
                    ? quoteSqlIdentifier(field)
                    : `NULL AS ${quoteSqlIdentifier(field)}`);
                return `SELECT ${selectColumns ? `${expressions.join(", ")}, ` : ""}${quoteSqlIdentifier(layer.geometryColumn)} AS ${quoteSqlIdentifier("geom")} FROM ${quoteSqlIdentifier(layer.alias)}`;
            });
            const sql = selects.join(" UNION ALL ");
            const layerName = sanitizeLayerName(options.outputLayerName, "merged");
            return this.runSqlToOutput(workspace, sql, outputPath, layerName, options, unionFields);
        });
    }
    async clip(inputPath, maskPath, outputPath, options = {}) {
        return this.withWorkspace(async (workspace) => {
            const input = await workspace.importLayer(inputPath, {
                ...toSourceLayerOption(options.sourceLayer),
                alias: "inp",
                signal: options.signal,
                onProgress: options.onProgress,
            });
            const mask = await workspace.importLayer(maskPath, {
                ...toSourceLayerOption(options.maskLayer),
                alias: "msk",
                signal: options.signal,
                onProgress: options.onProgress,
            });
            const fields = input.fieldNames.map((field) => `a.${quoteSqlIdentifier(field)}`).join(", ");
            const geom = `a.${quoteSqlIdentifier(input.geometryColumn)}`;
            const maskUnion = `(SELECT ST_Union(${quoteSqlIdentifier(mask.geometryColumn)}) AS geom FROM ${quoteSqlIdentifier(mask.alias)})`;
            const intersection = `ST_Intersection(${geom}, m.geom)`;
            const sql = `SELECT ${fields ? `${fields}, ` : ""}${intersection} AS ${quoteSqlIdentifier("geom")} FROM ${quoteSqlIdentifier(input.alias)} a CROSS JOIN ${maskUnion} m WHERE ST_Intersects(${geom}, m.geom) AND NOT ST_IsEmpty(${intersection})`;
            const layerName = sanitizeLayerName(options.outputLayerName, "clipped");
            return this.runSqlToOutput(workspace, sql, outputPath, layerName, options, input.fieldNames);
        });
    }
    async intersect(leftPath, rightPath, outputPath, options = {}) {
        return this.withWorkspace(async (workspace) => {
            const left = await workspace.importLayer(leftPath, {
                ...toSourceLayerOption(options.sourceLayer),
                alias: "lft",
                signal: options.signal,
                onProgress: options.onProgress,
            });
            const right = await workspace.importLayer(rightPath, {
                ...toSourceLayerOption(options.rightLayer),
                alias: "rgt",
                signal: options.signal,
                onProgress: options.onProgress,
            });
            const keep = options.keepFields ? new Set(options.keepFields) : undefined;
            const leftFields = (options.leftFields ?? left.fieldNames).filter((field) => !keep || keep.has(field));
            const rightFields = (options.rightFields ?? right.fieldNames).filter((field) => !keep || keep.has(field));
            const used = new Set(["geom"]);
            const selections = [];
            const outputFieldNames = [];
            for (const field of leftFields) {
                const alias = used.has(field.toLowerCase()) ? `${field}_left` : field;
                used.add(alias.toLowerCase());
                outputFieldNames.push(alias);
                selections.push(`a.${quoteSqlIdentifier(field)} AS ${quoteSqlIdentifier(alias)}`);
            }
            const prefix = options.joinFieldPrefix ?? "";
            for (const field of rightFields) {
                let alias = `${prefix}${field}`;
                let suffix = 1;
                while (used.has(alias.toLowerCase()))
                    alias = `${prefix}${field}_${suffix++}`;
                used.add(alias.toLowerCase());
                outputFieldNames.push(alias);
                selections.push(`b.${quoteSqlIdentifier(field)} AS ${quoteSqlIdentifier(alias)}`);
            }
            const leftGeom = `a.${quoteSqlIdentifier(left.geometryColumn)}`;
            const rightGeom = `b.${quoteSqlIdentifier(right.geometryColumn)}`;
            const intersection = `ST_Intersection(${leftGeom}, ${rightGeom})`;
            const sql = `SELECT ${selections.length ? `${selections.join(", ")}, ` : ""}${intersection} AS ${quoteSqlIdentifier("geom")} FROM ${quoteSqlIdentifier(left.alias)} a JOIN ${quoteSqlIdentifier(right.alias)} b ON ST_Intersects(${leftGeom}, ${rightGeom}) WHERE NOT ST_IsEmpty(${intersection})`;
            const layerName = sanitizeLayerName(options.outputLayerName, "intersected");
            return this.runSqlToOutput(workspace, sql, outputPath, layerName, options, outputFieldNames);
        });
    }
    async difference(inputPath, erasePath, outputPath, options = {}) {
        return this.withWorkspace(async (workspace) => {
            const input = await workspace.importLayer(inputPath, {
                ...toSourceLayerOption(options.sourceLayer),
                alias: "inp",
                signal: options.signal,
                onProgress: options.onProgress,
            });
            const erase = await workspace.importLayer(erasePath, {
                ...toSourceLayerOption(options.eraseLayer),
                alias: "ers",
                signal: options.signal,
                onProgress: options.onProgress,
            });
            const fields = input.fieldNames.map((field) => `a.${quoteSqlIdentifier(field)}`).join(", ");
            const geom = `a.${quoteSqlIdentifier(input.geometryColumn)}`;
            const eraseUnion = `(SELECT ST_Union(${quoteSqlIdentifier(erase.geometryColumn)}) AS geom FROM ${quoteSqlIdentifier(erase.alias)})`;
            const subtracted = `CASE WHEN e.geom IS NULL THEN ${geom} ELSE ST_Difference(${geom}, e.geom) END`;
            const sql = `SELECT ${fields ? `${fields}, ` : ""}${subtracted} AS ${quoteSqlIdentifier("geom")} FROM ${quoteSqlIdentifier(input.alias)} a LEFT JOIN ${eraseUnion} e ON 1 = 1 WHERE e.geom IS NULL OR NOT ST_IsEmpty(ST_Difference(${geom}, e.geom))`;
            const layerName = sanitizeLayerName(options.outputLayerName, "difference");
            return this.runSqlToOutput(workspace, sql, outputPath, layerName, options, input.fieldNames);
        });
    }
    async union(leftPath, rightPath, outputPath, options = {}) {
        return this.withWorkspace(async (workspace) => {
            const left = await workspace.importLayer(leftPath, {
                ...toSourceLayerOption(options.sourceLayer),
                alias: "lft",
                signal: options.signal,
                onProgress: options.onProgress,
            });
            const right = await workspace.importLayer(rightPath, {
                ...toSourceLayerOption(options.rightLayer),
                alias: "rgt",
                signal: options.signal,
                onProgress: options.onProgress,
            });
            const sql = `SELECT ST_Union(geom) AS ${quoteSqlIdentifier("geom")} FROM (SELECT ${quoteSqlIdentifier(left.geometryColumn)} AS geom FROM ${quoteSqlIdentifier(left.alias)} UNION ALL SELECT ${quoteSqlIdentifier(right.geometryColumn)} AS geom FROM ${quoteSqlIdentifier(right.alias)})`;
            const layerName = sanitizeLayerName(options.outputLayerName, "union");
            return this.runSqlToOutput(workspace, sql, outputPath, layerName, options, []);
        });
    }
    async dissolve(sourcePath, outputPath, options = { groupByFields: [] }) {
        return this.withWorkspace(async (workspace) => {
            const source = await workspace.importLayer(sourcePath, {
                ...toSourceLayerOption(options.sourceLayer),
                alias: "src",
                signal: options.signal,
                onProgress: options.onProgress,
            });
            const built = buildDissolveSql({
                layer: source.alias,
                geometry: source.geometryColumn,
                fields: source.fieldNames,
                groupByFields: options.groupByFields ?? [],
                aggregations: options.aggregations,
            });
            const layerName = sanitizeLayerName(options.outputLayerName, "dissolved");
            return this.runSqlToOutput(workspace, built.sql, outputPath, layerName, options, built.outputColumns);
        });
    }
    async buffer(sourcePath, outputPath, options = {}) {
        const info = await this.inspectCached(sourcePath);
        const layer = options.sourceLayer ? info.layers.find((candidate) => candidate.name === options.sourceLayer) : info.layers[0];
        if (!layer)
            throw emptyLayerError(sourcePath, info.layers, options.sourceLayer);
        if (crsUnitOf(layer.crs) === "degree") {
            throw new AnalysisError(`Buffer distance is in meters but layer '${layer.name}' uses geographic coordinates (${layer.crs ?? "unknown CRS"}). Reproject to a projected CRS first (e.g. EPSG:4547).`, "CRS_REQUIRES_PROJECTION");
        }
        if (options.distanceMeters === undefined && !options.distanceField) {
            throw new AnalysisError("Buffer requires distanceMeters or distanceField.", "INVALID_ARGUMENT");
        }
        if (options.distanceField && !layer.fields.some((field) => field.name === options.distanceField)) {
            throw new AnalysisError(`Buffer distance field '${options.distanceField}' does not exist.`, "INVALID_ARGUMENT");
        }
        return this.withWorkspace(async (workspace) => {
            const source = await workspace.importLayer(sourcePath, {
                ...toSourceLayerOption(options.sourceLayer),
                alias: "src",
                signal: options.signal,
                onProgress: options.onProgress,
            });
            const built = buildBufferSql({
                layer: source.alias,
                geometry: source.geometryColumn,
                fields: source.fieldNames,
                distance: options.distanceMeters,
                distanceField: options.distanceField,
                quadSegs: options.quadSegs,
                dissolve: options.dissolve,
                groupByFields: options.groupByFields,
                capStyle: options.capStyle,
            });
            const layerName = sanitizeLayerName(options.outputLayerName, "buffered");
            return this.runSqlToOutput(workspace, built.sql, outputPath, layerName, options, built.outputColumns);
        });
    }
    async splitLinesByLength(sourcePath, outputPath, options) {
        const segmentLength = validateTolerance(options.segmentLengthMeters, "Segment length");
        return this.withWorkspace(async (workspace) => {
            const source = await workspace.importLayer(sourcePath, {
                ...toSourceLayerOption(options.sourceLayer),
                alias: "src",
                signal: options.signal,
                onProgress: options.onProgress,
            });
            if (crsUnitOf(source.layerInfo.crs) === "degree") {
                throw new AnalysisError(`Splitting lines by meter length requires a projected (metric) CRS, but layer '${source.layerInfo.name}' uses ${source.layerInfo.crs ?? "unknown CRS"}. Reproject first.`, "CRS_REQUIRES_PROJECTION");
            }
            const family = geometryFamily(source.layerInfo.geometryType);
            if (family && family !== "line" && family !== "any") {
                throw new AnalysisError("Splitting lines requires line geometry.", "GEOMETRY_MISMATCH");
            }
            const built = buildSplitLinesSql({
                layer: source.alias,
                geometry: source.geometryColumn,
                fields: source.fieldNames,
                fidColumn: source.fidColumn,
                segmentLengthMeters: segmentLength,
            });
            const layerName = sanitizeLayerName(options.outputLayerName, "split_lines");
            return this.runSqlToOutput(workspace, built.sql, outputPath, layerName, options, source.fieldNames);
        });
    }
    async defineProjection(sourcePath, outputPath, options) {
        const crs = validateCrsText(options.crs, "CRS");
        const source = await this.selectLayer(sourcePath, options.sourceLayer);
        const resolved = await this.prepareOutput(outputPath);
        const layerName = sanitizeLayerName(options.outputLayerName, source.layer.name);
        const startedAt = Date.now();
        const args = [
            "-f", driverForPath(resolved), resolved, sourcePath,
            ...(options.sourceLayer ? [options.sourceLayer] : []),
            "-nln", layerName,
            "-a_srs", crs,
            "-gt", "unlimited",
            "-progress",
        ];
        appendGeoPackageLayerOptions(args, resolved, source.layer);
        try {
            this.emit({ level: "debug", source: "analysis", event: "ogr2ogr:plan", text: formatGdalCommand("ogr2ogr", args) });
            await this.gdal.executeOgr2Ogr(args, { signal: options.signal, onProgress: options.onProgress });
        }
        catch (error) {
            if (existsSync(resolved))
                await rm(resolved, { force: true }).catch(() => undefined);
            throw error;
        }
        return this.inspectOutput(resolved, layerName, startedAt, [
            "CRS definition was assigned without transforming coordinate values; verify the assigned CRS matches the source data.",
        ]);
    }
    async attributeJoin(targetPath, joinPath, outputPath, options) {
        if (!options.targetField?.trim() || !options.joinField?.trim()) {
            throw new AnalysisError("Attribute join requires targetField and joinField.", "INVALID_ARGUMENT");
        }
        if (options.joinType !== undefined && !["left", "inner"].includes(options.joinType)) {
            throw new AnalysisError("joinType must be 'left' or 'inner'.", "INVALID_ARGUMENT");
        }
        return this.withWorkspace(async (workspace) => {
            const target = await workspace.importLayer(targetPath, {
                ...toSourceLayerOption(options.sourceLayer),
                alias: "tgt",
                signal: options.signal,
                onProgress: options.onProgress,
            });
            const join = await workspace.importLayer(joinPath, {
                ...toSourceLayerOption(options.joinLayer),
                alias: "jn",
                signal: options.signal,
                onProgress: options.onProgress,
            });
            if (!target.fieldNames.includes(options.targetField)) {
                throw new AnalysisError(`Target join field '${options.targetField}' does not exist.`, "INVALID_ARGUMENT");
            }
            if (!join.fieldNames.includes(options.joinField)) {
                throw new AnalysisError(`Join field '${options.joinField}' does not exist.`, "INVALID_ARGUMENT");
            }
            const joinFields = options.joinFields === undefined
                ? join.fieldNames
                : requireExistingFields(options.joinFields, join.fieldNames, "join layer");
            const built = buildAttributeJoinSql({
                targetLayer: target.alias,
                targetGeometry: target.geometryColumn,
                targetFields: target.fieldNames,
                joinLayer: join.alias,
                joinGeometry: join.geometryColumn,
                joinFields,
                targetField: options.targetField,
                joinField: options.joinField,
                joinFieldPrefix: options.joinFieldPrefix,
                joinType: options.joinType,
            });
            const layerName = sanitizeLayerName(options.outputLayerName, "joined_attributes");
            return this.runSqlToOutput(workspace, built.sql, outputPath, layerName, options, built.outputColumns);
        });
    }
    async calculateField(sourcePath, outputPath, options) {
        if (typeof options.fieldName !== "string" || !options.fieldName.trim()) {
            throw new AnalysisError("Calculated fieldName cannot be empty.", "INVALID_ARGUMENT");
        }
        if (typeof options.expression !== "string" || !options.expression.trim()) {
            throw new AnalysisError("Field expression cannot be empty.", "INVALID_ARGUMENT");
        }
        return this.withWorkspace(async (workspace) => {
            const source = await workspace.importLayer(sourcePath, {
                ...toSourceLayerOption(options.sourceLayer),
                alias: "src",
                signal: options.signal,
                onProgress: options.onProgress,
            });
            const built = buildCalculateFieldSql({
                layer: source.alias,
                geometry: source.geometryColumn,
                fields: source.fieldNames,
                fieldName: options.fieldName,
                expression: options.expression,
            });
            const layerName = sanitizeLayerName(options.outputLayerName, "calculated");
            return this.runSqlToOutput(workspace, built.sql, outputPath, layerName, options, built.outputColumns);
        });
    }
    async xyToPoints(sourcePath, outputPath, options) {
        const crs = validateCrsText(options.targetCrs ?? "EPSG:4326", "Target CRS");
        const epSg = crsEpsgCode(crs);
        if (!epSg)
            throw new AnalysisError("XY to points requires targetCrs as an EPSG:<code> identifier.", "INVALID_ARGUMENT");
        if (!options.xField?.trim() || !options.yField?.trim()) {
            throw new AnalysisError("XY to points requires xField and yField.", "INVALID_ARGUMENT");
        }
        return this.withWorkspace(async (workspace) => {
            const source = await workspace.importLayer(sourcePath, {
                ...toSourceLayerOption(options.sourceLayer),
                alias: "src",
                signal: options.signal,
                onProgress: options.onProgress,
            });
            const built = buildXyToPointsSql({
                layer: source.alias,
                fields: source.fieldNames,
                xField: options.xField,
                yField: options.yField,
                srid: Number(epSg),
            });
            const layerName = sanitizeLayerName(options.outputLayerName, "points");
            return this.runSqlToOutput(workspace, built.sql, outputPath, layerName, options, built.outputColumns);
        });
    }
    async pointsAlongLines(sourcePath, outputPath, options) {
        const interval = validateTolerance(options.intervalMeters, "Point interval");
        return this.withWorkspace(async (workspace) => {
            const source = await workspace.importLayer(sourcePath, {
                ...toSourceLayerOption(options.sourceLayer),
                alias: "src",
                signal: options.signal,
                onProgress: options.onProgress,
            });
            requireProjectedForMetric(source.layerInfo, "Generating points along lines");
            const family = geometryFamily(source.layerInfo.geometryType);
            if (family && family !== "line" && family !== "any") {
                throw new AnalysisError("Generating points along lines requires line geometry.", "GEOMETRY_MISMATCH");
            }
            const distanceFieldName = uniqueFieldName(options.distanceFieldName?.trim() || "distance_m", source.fieldNames);
            const indexFieldName = uniqueFieldName(options.indexFieldName?.trim() || "point_index", [...source.fieldNames, distanceFieldName]);
            const built = buildPointsAlongLinesSql({
                layer: source.alias,
                geometry: source.geometryColumn,
                fields: source.fieldNames,
                fidColumn: source.fidColumn,
                intervalMeters: interval,
                includeEndpoints: options.includeEndpoints,
                distanceFieldName,
                indexFieldName,
            });
            const layerName = sanitizeLayerName(options.outputLayerName, "line_points");
            return this.runSqlToOutput(workspace, built.sql, outputPath, layerName, options, built.outputColumns);
        });
    }
    async createGrid(sourcePath, outputPath, options) {
        const cellWidth = options.cellWidthMeters ?? options.cellSizeMeters;
        const cellHeight = options.cellHeightMeters ?? options.cellSizeMeters;
        if (cellWidth === undefined || cellHeight === undefined) {
            throw new AnalysisError("Grid requires cellSizeMeters or both cellWidthMeters and cellHeightMeters.", "INVALID_ARGUMENT");
        }
        const width = validateTolerance(cellWidth, "Grid cell width");
        const height = validateTolerance(cellHeight, "Grid cell height");
        return this.withWorkspace(async (workspace) => {
            const source = await workspace.importLayer(sourcePath, {
                ...toSourceLayerOption(options.sourceLayer),
                alias: "src",
                signal: options.signal,
                onProgress: options.onProgress,
            });
            requireProjectedForMetric(source.layerInfo, "Creating a metric grid");
            const extent = source.layerInfo.extent;
            if (!extent || ![extent.minX, extent.minY, extent.maxX, extent.maxY].every(Number.isFinite)) {
                throw new AnalysisError("Creating a grid requires a layer with a valid extent.", "INVALID_ARGUMENT");
            }
            const spanX = extent.maxX - extent.minX;
            const spanY = extent.maxY - extent.minY;
            if (spanX <= 0 || spanY <= 0)
                throw new AnalysisError("Layer extent has zero width or height; cannot create grid.", "INVALID_ARGUMENT");
            const columns = Math.max(1, Math.ceil(spanX / width - 1e-9));
            const rows = Math.max(1, Math.ceil(spanY / height - 1e-9));
            if (columns > 10_000 || rows > 10_000 || columns * rows > 100_000) {
                throw new AnalysisError(`Grid would generate ${columns * rows} cells; increase cell size.`, "GRID_TOO_LARGE");
            }
            const sridRows = await this.queryRows(workspace, `SELECT ST_SRID(${quoteSqlIdentifier(source.geometryColumn)}) AS srid FROM ${quoteSqlIdentifier(source.alias)} WHERE ${quoteSqlIdentifier(source.geometryColumn)} IS NOT NULL LIMIT 1`, options.signal);
            let srid = Number(sridRows[0]?.srid);
            if (!Number.isInteger(srid) || srid <= 0) {
                const code = crsEpsgCode(source.layerInfo.crs);
                if (code)
                    srid = Number(code);
            }
            if (!Number.isInteger(srid) || srid <= 0) {
                throw new AnalysisError("Creating a grid requires a source layer with a CRS carrying an EPSG SRID.", "CRS_UNKNOWN");
            }
            const built = buildCreateGridSql({
                rows,
                columns,
                minX: extent.minX,
                minY: extent.minY,
                maxX: extent.maxX,
                maxY: extent.maxY,
                cellWidth: width,
                cellHeight: height,
                srid,
            });
            const layerName = sanitizeLayerName(options.outputLayerName, "grid");
            return this.runSqlToOutput(workspace, built.sql, outputPath, layerName, options, built.outputColumns);
        });
    }
    async findDuplicates(sourcePath, outputPath, options) {
        return this.withWorkspace(async (workspace) => {
            const source = await workspace.importLayer(sourcePath, {
                ...toSourceLayerOption(options.sourceLayer),
                alias: "src",
                signal: options.signal,
                onProgress: options.onProgress,
            });
            const fields = requireExistingFields(options.fields, source.fieldNames, "duplicate check");
            const countField = uniqueFieldName("duplicate_count", source.fieldNames);
            const built = buildFindDuplicatesSql({
                layer: source.alias,
                geometry: source.geometryColumn,
                fields,
                outputFields: source.fieldNames,
                countField,
            });
            const layerName = sanitizeLayerName(options.outputLayerName, "duplicates");
            return this.runSqlToOutput(workspace, built.sql, outputPath, layerName, options, built.outputColumns);
        });
    }
    async deleteDuplicates(sourcePath, outputPath, options) {
        if (options.keep !== undefined && !["first", "last"].includes(options.keep)) {
            throw new AnalysisError("keep must be 'first' or 'last'.", "INVALID_ARGUMENT");
        }
        return this.withWorkspace(async (workspace) => {
            const source = await workspace.importLayer(sourcePath, {
                ...toSourceLayerOption(options.sourceLayer),
                alias: "src",
                signal: options.signal,
                onProgress: options.onProgress,
            });
            const fields = requireExistingFields(options.fields, source.fieldNames, "duplicate removal");
            const built = buildDeleteDuplicatesSql({
                layer: source.alias,
                geometry: source.geometryColumn,
                fields,
                outputFields: source.fieldNames,
                fidColumn: source.fidColumn,
                keep: options.keep,
            });
            const layerName = sanitizeLayerName(options.outputLayerName, "deduplicated");
            return this.runSqlToOutput(workspace, built.sql, outputPath, layerName, options, built.outputColumns);
        });
    }
    async splitLineAtPoint(linePath, pointPath, outputPath, options = {}) {
        return this.withWorkspace(async (workspace) => {
            const lines = await workspace.importLayer(linePath, {
                ...toSourceLayerOption(options.sourceLayer),
                alias: "ln",
                signal: options.signal,
                onProgress: options.onProgress,
            });
            const points = await workspace.importLayer(pointPath, {
                ...toSourceLayerOption(options.pointLayer),
                alias: "pt",
                signal: options.signal,
                onProgress: options.onProgress,
            });
            const family = geometryFamily(lines.layerInfo.geometryType);
            if (family && family !== "line" && family !== "any") {
                throw new AnalysisError("Split line at point requires line geometry for the input layer.", "GEOMETRY_MISMATCH");
            }
            const built = buildSplitLineAtPointSql({
                lineLayer: lines.alias,
                lineGeometry: lines.geometryColumn,
                lineFields: lines.fieldNames,
                pointLayer: points.alias,
                pointGeometry: points.geometryColumn,
            });
            const layerName = sanitizeLayerName(options.outputLayerName, "split_lines");
            return this.runSqlToOutput(workspace, built.sql, outputPath, layerName, options, built.outputColumns);
        });
    }
    async splitPolygonByLine(polygonPath, linePath, outputPath, options = {}) {
        return this.withWorkspace(async (workspace) => {
            const polygons = await workspace.importLayer(polygonPath, {
                ...toSourceLayerOption(options.sourceLayer),
                alias: "pol",
                signal: options.signal,
                onProgress: options.onProgress,
            });
            const lines = await workspace.importLayer(linePath, {
                ...toSourceLayerOption(options.lineLayer),
                alias: "lin",
                signal: options.signal,
                onProgress: options.onProgress,
            });
            const family = geometryFamily(polygons.layerInfo.geometryType);
            if (family && family !== "polygon" && family !== "any") {
                throw new AnalysisError("Split polygon by line requires polygon geometry for the input layer.", "GEOMETRY_MISMATCH");
            }
            const built = buildSplitPolygonByLineSql({
                polygonLayer: polygons.alias,
                polygonGeometry: polygons.geometryColumn,
                polygonFields: polygons.fieldNames,
                lineLayer: lines.alias,
                lineGeometry: lines.geometryColumn,
            });
            const layerName = sanitizeLayerName(options.outputLayerName, "split_polygons");
            return this.runSqlToOutput(workspace, built.sql, outputPath, layerName, options, built.outputColumns);
        });
    }
    async topologyCheck(sourcePath, options = {}) {
        const allowedRules = ["duplicate_geometry", "duplicate_attributes", "overlap", "dangling"];
        const requestedRules = options.rules === undefined
            ? ["duplicate_geometry", "overlap", "dangling"]
            : [...new Set(options.rules)];
        for (const rule of requestedRules) {
            if (!allowedRules.includes(rule))
                throw new AnalysisError(`Unsupported topology rule '${String(rule)}'.`, "INVALID_ARGUMENT");
        }
        const geometryReport = await this.gdal.checkGeometry(sourcePath, {
            sourceLayer: options.sourceLayer,
            sampleLimit: 1,
        });
        return this.withWorkspace(async (workspace) => {
            const source = await workspace.importLayer(sourcePath, {
                ...toSourceLayerOption(options.sourceLayer),
                alias: "src",
                signal: options.signal,
                onProgress: options.onProgress,
            });
            const layerId = quoteSqlIdentifier(source.alias);
            const geometry = quoteSqlIdentifier(source.geometryColumn);
            const fid = quoteSqlIdentifier(source.fidColumn);
            const featureCount = source.layerInfo.featureCount ?? 0;
            const result = {
                layer: source.sourceLayer,
                featureCount,
                invalidGeometryIssues: geometryReport.issueCount,
                duplicateGeometryGroups: 0,
                duplicateGeometryExtra: 0,
                duplicateAttributeGroups: 0,
                duplicateAttributeExtra: 0,
                overlappingPairs: 0,
                danglingEndpoints: 0,
                rulesChecked: [],
                warnings: [],
            };
            const family = geometryFamily(source.layerInfo.geometryType);
            for (const rule of requestedRules) {
                if (rule === "duplicate_geometry") {
                    const rows = await this.queryRows(workspace, `SELECT COUNT(*) AS groups_count, COALESCE(SUM(c - 1), 0) AS extra_count FROM (SELECT COUNT(*) AS c FROM ${layerId} WHERE ${geometry} IS NOT NULL AND NOT ST_IsEmpty(${geometry}) GROUP BY ST_AsBinary(${geometry}) HAVING COUNT(*) > 1)`, options.signal);
                    result.duplicateGeometryGroups = Number(rows[0]?.groups_count ?? 0);
                    result.duplicateGeometryExtra = Number(rows[0]?.extra_count ?? 0);
                }
                else if (rule === "duplicate_attributes") {
                    const fields = options.fields === undefined
                        ? source.fieldNames
                        : requireExistingFields(options.fields, source.fieldNames, "topology check");
                    if (fields.length === 0) {
                        result.warnings.push("duplicate_attributes skipped: layer has no attribute fields.");
                        continue;
                    }
                    const partition = fields.map((field) => quoteSqlIdentifier(field)).join(", ");
                    const rows = await this.queryRows(workspace, `SELECT COUNT(*) AS groups_count, COALESCE(SUM(c - 1), 0) AS extra_count FROM (SELECT COUNT(*) AS c FROM ${layerId} GROUP BY ${partition} HAVING COUNT(*) > 1)`, options.signal);
                    result.duplicateAttributeGroups = Number(rows[0]?.groups_count ?? 0);
                    result.duplicateAttributeExtra = Number(rows[0]?.extra_count ?? 0);
                }
                else if (rule === "overlap") {
                    if (family === "point") {
                        result.rulesChecked.push(rule);
                        continue;
                    }
                    if (featureCount > 5_000) {
                        result.warnings.push(`overlap skipped: feature count ${featureCount} exceeds the local pairwise check limit of 5000.`);
                        continue;
                    }
                    const rows = await this.queryRows(workspace, `WITH __g AS (SELECT ${fid} AS __id, ${geometry} AS __geom, ST_MinX(${geometry}) AS __minx, ST_MaxX(${geometry}) AS __maxx, ST_MinY(${geometry}) AS __miny, ST_MaxY(${geometry}) AS __maxy FROM ${layerId} WHERE ${geometry} IS NOT NULL AND NOT ST_IsEmpty(${geometry})) SELECT COUNT(*) AS pair_count FROM __g a JOIN __g b ON a.__id < b.__id AND a.__minx <= b.__maxx AND a.__maxx >= b.__minx AND a.__miny <= b.__maxy AND a.__maxy >= b.__miny AND ST_Overlaps(a.__geom, b.__geom)`, options.signal);
                    result.overlappingPairs = Number(rows[0]?.pair_count ?? 0);
                }
                else if (rule === "dangling") {
                    if (family === "polygon" || family === "point") {
                        result.warnings.push("dangling skipped: rule applies only to line layers.");
                        continue;
                    }
                    if (featureCount > 5_000) {
                        result.warnings.push(`dangling skipped: feature count ${featureCount} exceeds the local pairwise check limit of 5000.`);
                        continue;
                    }
                    const rows = await this.queryRows(workspace, `WITH __g AS (SELECT ${fid} AS __id, ${geometry} AS __geom, ST_MinX(${geometry}) AS __minx, ST_MaxX(${geometry}) AS __maxx, ST_MinY(${geometry}) AS __miny, ST_MaxY(${geometry}) AS __maxy FROM ${layerId} WHERE ${geometry} IS NOT NULL AND NOT ST_IsEmpty(${geometry}) AND ST_GeometryType(${geometry}) IN ('LINESTRING', 'LINEARRING')), __ends AS (SELECT __id, ST_StartPoint(__geom) AS __pt FROM __g UNION ALL SELECT __id, ST_EndPoint(__geom) AS __pt FROM __g) SELECT COUNT(*) AS end_count FROM __ends e WHERE NOT EXISTS (SELECT 1 FROM __g o WHERE o.__id <> e.__id AND o.__minx <= ST_MinX(e.__pt) AND o.__maxx >= ST_MinX(e.__pt) AND o.__miny <= ST_MinY(e.__pt) AND o.__maxy >= ST_MinY(e.__pt) AND ST_Intersects(o.__geom, e.__pt))`, options.signal);
                    result.danglingEndpoints = Number(rows[0]?.end_count ?? 0);
                }
                result.rulesChecked.push(rule);
            }
            return result;
        });
    }
    async identity(inputPath, identityPath, outputPath, options = {}) {
        return this.withWorkspace(async (workspace) => {
            const input = await workspace.importLayer(inputPath, {
                ...toSourceLayerOption(options.sourceLayer),
                alias: "inp",
                signal: options.signal,
                onProgress: options.onProgress,
            });
            const identity = await workspace.importLayer(identityPath, {
                ...toSourceLayerOption(options.identityLayer),
                alias: "idn",
                signal: options.signal,
                onProgress: options.onProgress,
            });
            const identityFields = options.identityFields === undefined
                ? identity.fieldNames
                : requireExistingFields(options.identityFields, identity.fieldNames, "identity layer");
            const built = buildIdentitySql({
                inputLayer: input.alias,
                inputGeometry: input.geometryColumn,
                inputFields: input.fieldNames,
                identityLayer: identity.alias,
                identityGeometry: identity.geometryColumn,
                identityFields,
                joinFieldPrefix: options.joinFieldPrefix,
            });
            const layerName = sanitizeLayerName(options.outputLayerName, "identity");
            return this.runSqlToOutput(workspace, built.sql, outputPath, layerName, options, built.outputColumns);
        });
    }
    async symDifference(leftPath, rightPath, outputPath, options = {}) {
        return this.withWorkspace(async (workspace) => {
            const left = await workspace.importLayer(leftPath, {
                ...toSourceLayerOption(options.sourceLayer),
                alias: "lft",
                signal: options.signal,
                onProgress: options.onProgress,
            });
            const right = await workspace.importLayer(rightPath, {
                ...toSourceLayerOption(options.rightLayer),
                alias: "rgt",
                signal: options.signal,
                onProgress: options.onProgress,
            });
            const built = buildSymDifferenceSql({
                leftLayer: left.alias,
                leftGeometry: left.geometryColumn,
                leftFields: left.fieldNames,
                rightLayer: right.alias,
                rightGeometry: right.geometryColumn,
                rightFields: right.fieldNames,
                joinFieldPrefix: options.joinFieldPrefix,
            });
            const layerName = sanitizeLayerName(options.outputLayerName, "symmetric_difference");
            return this.runSqlToOutput(workspace, built.sql, outputPath, layerName, options, built.outputColumns);
        });
    }
    async centroid(sourcePath, outputPath, options = {}) {
        return this.withWorkspace(async (workspace) => {
            const source = await workspace.importLayer(sourcePath, {
                ...toSourceLayerOption(options.sourceLayer),
                alias: "src",
                signal: options.signal,
                onProgress: options.onProgress,
            });
            const fields = source.fieldNames.map((field) => quoteSqlIdentifier(field)).join(", ");
            const expression = options.pointOnSurface
                ? `ST_PointOnSurface(${quoteSqlIdentifier(source.geometryColumn)})`
                : `ST_Centroid(${quoteSqlIdentifier(source.geometryColumn)})`;
            const sql = `SELECT ${fields ? `${fields}, ` : ""}${expression} AS ${quoteSqlIdentifier("geom")} FROM ${quoteSqlIdentifier(source.alias)}`;
            const layerName = sanitizeLayerName(options.outputLayerName, "centroids");
            return this.runSqlToOutput(workspace, sql, outputPath, layerName, options, source.fieldNames);
        });
    }
    async convexHull(sourcePath, outputPath, options = {}) {
        return this.withWorkspace(async (workspace) => {
            const source = await workspace.importLayer(sourcePath, {
                ...toSourceLayerOption(options.sourceLayer),
                alias: "src",
                signal: options.signal,
                onProgress: options.onProgress,
            });
            const geom = quoteSqlIdentifier(source.geometryColumn);
            let sql;
            if (options.groupByField) {
                if (!source.fieldNames.includes(options.groupByField)) {
                    throw new AnalysisError(`Convex hull group field '${options.groupByField}' does not exist.`, "INVALID_ARGUMENT");
                }
                const group = quoteSqlIdentifier(options.groupByField);
                sql = `SELECT ${group}, ST_ConvexHull(ST_Collect(${geom})) AS ${quoteSqlIdentifier("geom")} FROM ${quoteSqlIdentifier(source.alias)} GROUP BY ${group}`;
            }
            else {
                sql = `SELECT ST_ConvexHull(ST_Collect(${geom})) AS ${quoteSqlIdentifier("geom")} FROM ${quoteSqlIdentifier(source.alias)}`;
            }
            const layerName = sanitizeLayerName(options.outputLayerName, "convex_hull");
            return this.runSqlToOutput(workspace, sql, outputPath, layerName, options, options.groupByField ? [options.groupByField] : []);
        });
    }
    async delaunayTriangulation(sourcePath, outputPath, options = {}) {
        return this.withWorkspace(async (workspace) => {
            const source = await workspace.importLayer(sourcePath, {
                ...toSourceLayerOption(options.sourceLayer),
                alias: "src",
                signal: options.signal,
                onProgress: options.onProgress,
            });
            const geom = quoteSqlIdentifier(source.geometryColumn);
            const layer = quoteSqlIdentifier(source.alias);
            const countRows = await this.queryRows(workspace, `WITH __uniq AS (
          SELECT DISTINCT ST_AsBinary(ST_Centroid(${geom})) AS __wkb
          FROM ${layer} WHERE ${geom} IS NOT NULL AND NOT ST_IsEmpty(${geom})
        ),
        __tri AS (
          SELECT ST_DelaunayTriangulation(ST_Collect(ST_GeomFromWKB(__wkb))) AS __geom FROM __uniq
        )
        SELECT COALESCE(ST_NumGeometries(__geom), 0) AS n FROM __tri`, options.signal);
            if (Number(countRows[0]?.n ?? 0) < 1) {
                throw new AnalysisError("Delaunay triangulation requires at least 3 non-collinear points.", "INVALID_ARGUMENT");
            }
            const built = buildDelaunayTriangulationSql({
                layer: source.alias,
                geometry: source.geometryColumn,
            });
            const layerName = sanitizeLayerName(options.outputLayerName, "delaunay");
            try {
                return await this.runSqlToOutput(workspace, built.sql, outputPath, layerName, options, built.outputColumns);
            }
            catch (error) {
                const message = error instanceof Error ? error.message : String(error);
                if (/no such function:\s*ST_DelaunayTriangulation/i.test(message)) {
                    throw new AnalysisUnsupportedError("ST_DelaunayTriangulation is not available in the current GDAL/SpatiaLite runtime. Upgrade GEOS to 3.12+.");
                }
                throw error;
            }
        });
    }
    async polygonsToLines(sourcePath, outputPath, options = {}) {
        return this.withWorkspace(async (workspace) => {
            const source = await workspace.importLayer(sourcePath, {
                ...toSourceLayerOption(options.sourceLayer),
                alias: "src",
                signal: options.signal,
                onProgress: options.onProgress,
            });
            const fields = source.fieldNames.filter((field) => field !== "_ring_index");
            const built = buildPolygonsToLinesSql({
                layer: source.alias,
                geometry: source.geometryColumn,
                fields,
            });
            const layerName = sanitizeLayerName(options.outputLayerName, "boundary_lines");
            return this.runSqlToOutput(workspace, built.sql, outputPath, layerName, options, built.outputColumns);
        });
    }
    async linesToPolygons(sourcePath, outputPath, options = {}) {
        return this.withWorkspace(async (workspace) => {
            const source = await workspace.importLayer(sourcePath, {
                ...toSourceLayerOption(options.sourceLayer),
                alias: "src",
                signal: options.signal,
                onProgress: options.onProgress,
            });
            const built = buildLinesToPolygonsSql({
                layer: source.alias,
                geometry: source.geometryColumn,
                fields: source.fieldNames,
            });
            const layerName = sanitizeLayerName(options.outputLayerName, "closed_polygons");
            return this.runSqlToOutput(workspace, built.sql, outputPath, layerName, options, built.outputColumns);
        });
    }
    async minimumBoundingBox(sourcePath, outputPath, options = {}) {
        return this.withWorkspace(async (workspace) => {
            const source = await workspace.importLayer(sourcePath, {
                ...toSourceLayerOption(options.sourceLayer),
                alias: "src",
                signal: options.signal,
                onProgress: options.onProgress,
            });
            const fields = source.fieldNames.filter((field) => !["mb_width", "mb_height", "mb_area"].includes(field));
            const built = buildMinimumBoundingBoxSql({
                layer: source.alias,
                geometry: source.geometryColumn,
                fields,
            });
            const layerName = sanitizeLayerName(options.outputLayerName, "bounding_box");
            return this.runSqlToOutput(workspace, built.sql, outputPath, layerName, options, built.outputColumns);
        });
    }
    async voronoi(sourcePath, outputPath, options = {}) {
        return this.withWorkspace(async (workspace) => {
            const source = await workspace.importLayer(sourcePath, {
                ...toSourceLayerOption(options.sourceLayer),
                alias: "src",
                signal: options.signal,
                onProgress: options.onProgress,
            });
            const geom = quoteSqlIdentifier(source.geometryColumn);
            let voronoiExpr = `ST_VoronoiPolygons(${geom})`;
            if (options.clipExtentPath) {
                const extent = await workspace.importLayer(options.clipExtentPath, {
                    ...toSourceLayerOption(options.clipExtentLayer),
                    alias: "ext",
                    signal: options.signal,
                    onProgress: options.onProgress,
                });
                voronoiExpr = `ST_Intersection(ST_VoronoiPolygons(${geom}), (SELECT ST_Union(${quoteSqlIdentifier(extent.geometryColumn)}) FROM ${quoteSqlIdentifier(extent.alias)}))`;
            }
            const sql = `SELECT ${voronoiExpr} AS ${quoteSqlIdentifier("geom")} FROM ${quoteSqlIdentifier(source.alias)}`;
            const layerName = sanitizeLayerName(options.outputLayerName, "voronoi");
            try {
                return await this.runSqlToOutput(workspace, sql, outputPath, layerName, options, []);
            }
            catch (error) {
                const message = error instanceof Error ? error.message : String(error);
                if (/no such function:\s*ST_VoronoiPolygons/i.test(message)) {
                    throw new AnalysisUnsupportedError("ST_VoronoiPolygons is not available in the current GDAL/SpatiaLite/GEOS runtime. Use the PostGIS pushdown engine or upgrade GEOS to 3.12+.");
                }
                throw error;
            }
        });
    }
    async spatialFilter(targetPath, predicatePath, outputPath, options) {
        const predicate = options.predicate;
        if (predicate === "dwithin" && (options.distanceMeters === undefined || !Number.isFinite(options.distanceMeters) || options.distanceMeters < 0)) {
            throw new AnalysisError("dwithin spatial filter requires a non-negative distanceMeters.", "INVALID_ARGUMENT");
        }
        // Batch 1 fast-path: in-memory STR-tree + multi-core GEOS when both layers share
        // the same CRS and no custom SQL logging is required.
        const runtimeEnv = this.gdal.getRuntimeEnv();
        const native = loadGisNativeAddon(runtimeEnv);
        const nativeGdalBin = native?.geosSpatialFilterAsync ? resolveNativeGdalBin(runtimeEnv) : null;
        if (native?.geosSpatialFilterAsync && nativeGdalBin && !options.signal?.aborted && !this.externalLog) {
            try {
                const targetInfo = await this.selectLayer(targetPath, options.sourceLayer);
                const predInfo = await this.selectLayer(predicatePath, options.predicateLayer);
                if (crsCodesEqual(targetInfo.layer.crs, predInfo.layer.crs)) {
                    const resolved = await this.prepareOutput(outputPath);
                    const layerName = sanitizeLayerName(options.outputLayerName, targetInfo.layer.name);
                    const startedAt = Date.now();
                    try {
                        await native.geosSpatialFilterAsync(JSON.stringify({
                            targetPath: path.resolve(targetPath),
                            targetLayer: targetInfo.layer.name,
                            predicatePath: path.resolve(predicatePath),
                            predicateLayer: predInfo.layer.name,
                            predicate,
                            distance: options.distanceMeters,
                            outputPath: resolved,
                            driverName: driverForPath(resolved),
                            outputLayerName: layerName,
                            gdalBin: nativeGdalBin,
                        }));
                        options.onProgress?.(100);
                        return this.inspectOutput(resolved, layerName, startedAt);
                    }
                    catch (innerError) {
                        if (existsSync(resolved))
                            await rm(resolved, { force: true }).catch(() => undefined);
                        throw innerError;
                    }
                }
            }
            catch (nativeError) {
                if (resolveGisEngineMode(runtimeEnv) === "rust")
                    throw nativeError;
            }
        }
        return this.withWorkspace(async (workspace) => {
            const target = await workspace.importLayer(targetPath, {
                ...toSourceLayerOption(options.sourceLayer),
                alias: "tgt",
                signal: options.signal,
                onProgress: options.onProgress,
            });
            const predicateLayer = await workspace.importLayer(predicatePath, {
                ...toSourceLayerOption(options.predicateLayer),
                alias: "prd",
                signal: options.signal,
                onProgress: options.onProgress,
            });
            const built = buildSpatialFilterSql({
                targetLayer: target.alias,
                targetGeometry: target.geometryColumn,
                targetFields: target.fieldNames,
                predicateLayer: predicateLayer.alias,
                predicateGeometry: predicateLayer.geometryColumn,
                predicate,
                distance: options.distanceMeters,
            });
            const layerName = sanitizeLayerName(options.outputLayerName, "filtered");
            return this.runSqlToOutput(workspace, built.sql, outputPath, layerName, options, built.outputColumns);
        });
    }
    async spatialJoin(targetPath, joinPath, outputPath, options) {
        if (options.predicate === "dwithin" && (options.distanceMeters === undefined || !Number.isFinite(options.distanceMeters) || options.distanceMeters < 0)) {
            throw new AnalysisError("dwithin spatial join requires a non-negative distanceMeters.", "INVALID_ARGUMENT");
        }
        return this.withWorkspace(async (workspace) => {
            const target = await workspace.importLayer(targetPath, {
                ...toSourceLayerOption(options.sourceLayer),
                alias: "tgt",
                signal: options.signal,
                onProgress: options.onProgress,
            });
            const join = await workspace.importLayer(joinPath, {
                ...toSourceLayerOption(options.joinLayer),
                alias: "jn",
                signal: options.signal,
                onProgress: options.onProgress,
            });
            const joinFields = options.joinFields
                ? options.joinFields.filter((field) => {
                    if (!join.fieldNames.includes(field)) {
                        throw new AnalysisError(`Join field '${field}' does not exist.`, "INVALID_ARGUMENT");
                    }
                    return true;
                })
                : join.fieldNames;
            const built = buildSpatialJoinSql({
                targetLayer: target.alias,
                targetGeometry: target.geometryColumn,
                targetFields: target.fieldNames,
                targetFid: target.fidColumn,
                joinLayer: join.alias,
                joinGeometry: join.geometryColumn,
                joinFields,
                joinFid: join.fidColumn,
                joinFieldPrefix: options.joinFieldPrefix ?? "",
                predicate: options.predicate,
                distance: options.distanceMeters,
                joinType: options.joinType ?? "one_to_many",
            });
            const layerName = sanitizeLayerName(options.outputLayerName, "joined");
            return this.runSqlToOutput(workspace, built.sql, outputPath, layerName, options, built.outputColumns);
        });
    }
    async nearestNeighbor(targetPath, nearPath, outputPath, options = {}) {
        const k = options.k ?? 1;
        if (!Number.isInteger(k) || k < 1 || k > 100) {
            throw new AnalysisError("k must be an integer between 1 and 100.", "INVALID_ARGUMENT");
        }
        if (options.maxDistanceMeters !== undefined && (!Number.isFinite(options.maxDistanceMeters) || options.maxDistanceMeters < 0)) {
            throw new AnalysisError("maxDistanceMeters must be a non-negative finite number.", "INVALID_ARGUMENT");
        }
        return this.withWorkspace(async (workspace) => {
            const target = await workspace.importLayer(targetPath, {
                ...toSourceLayerOption(options.sourceLayer),
                alias: "tgt",
                signal: options.signal,
                onProgress: options.onProgress,
            });
            const near = await workspace.importLayer(nearPath, {
                ...toSourceLayerOption(options.nearLayer),
                alias: "near",
                signal: options.signal,
                onProgress: options.onProgress,
            });
            const nearFields = (options.nearFields ?? near.fieldNames).filter((field) => near.fieldNames.includes(field));
            const built = buildNearestNeighborSql({
                targetLayer: target.alias,
                targetGeometry: target.geometryColumn,
                targetFields: target.fieldNames,
                targetFid: target.fidColumn,
                nearLayer: near.alias,
                nearGeometry: near.geometryColumn,
                nearFields,
                nearFid: near.fidColumn,
                k,
                maxDistance: options.maxDistanceMeters,
            });
            const layerName = sanitizeLayerName(options.outputLayerName, "nearest");
            return this.runSqlToOutput(workspace, built.sql, outputPath, layerName, options, built.outputColumns);
        });
    }
    async calcGeometry(sourcePath, outputPath, options) {
        if (!Array.isArray(options.metrics) || options.metrics.length === 0) {
            throw new AnalysisError("At least one geometry metric is required.", "INVALID_ARGUMENT");
        }
        const info = await this.inspectCached(sourcePath);
        const layer = options.sourceLayer ? info.layers.find((candidate) => candidate.name === options.sourceLayer) : info.layers[0];
        if (!layer)
            throw emptyLayerError(sourcePath, info.layers, options.sourceLayer);
        if (crsUnitOf(layer.crs) === "degree") {
            throw new AnalysisError(`Geometry metrics require a projected (metric) CRS, but layer '${layer.name}' uses ${layer.crs ?? "unknown CRS"}. Reproject first (e.g. EPSG:4547).`, "CRS_REQUIRES_PROJECTION");
        }
        return this.withWorkspace(async (workspace) => {
            const source = await workspace.importLayer(sourcePath, {
                ...toSourceLayerOption(options.sourceLayer),
                alias: "src",
                signal: options.signal,
                onProgress: options.onProgress,
            });
            const built = buildCalcGeometrySql({
                layer: source.alias,
                geometry: source.geometryColumn,
                fields: source.fieldNames,
                metrics: options.metrics,
                outputFields: options.outputFields,
            });
            const layerName = sanitizeLayerName(options.outputLayerName, "metrics");
            return this.runSqlToOutput(workspace, built.sql, outputPath, layerName, options, built.outputColumns);
        });
    }
    async attributeFilter(sourcePath, outputPath, options = { whereClause: "" }) {
        const whereClause = validateWhereClause(options.whereClause);
        const source = await this.selectLayer(sourcePath, options.sourceLayer);
        const resolved = await this.prepareOutput(outputPath);
        const layerName = sanitizeLayerName(options.outputLayerName, source.layer.name);
        const startedAt = Date.now();
        const args = [
            "-f", driverForPath(resolved), resolved, sourcePath,
            ...(options.sourceLayer ? [options.sourceLayer] : []),
            "-nln", layerName,
            "-where", whereClause,
            "-gt", "unlimited",
            "-progress",
        ];
        appendGeoPackageLayerOptions(args, resolved, source.layer);
        this.emit({ level: "debug", source: "sql", event: "attribute:where", text: `WHERE ${whereClause}` });
        try {
            await this.gdal.executeOgr2Ogr(args, { signal: options.signal, onProgress: options.onProgress });
        }
        catch (error) {
            if (existsSync(resolved))
                await rm(resolved, { force: true }).catch(() => undefined);
            throw error;
        }
        return this.inspectOutput(resolved, layerName, startedAt);
    }
    /**
     * Executes a spatial analysis operation natively in PostGIS through a
     * credential-bound executor. The compiled SQL is posted to the SQL log; the
     * result is materialized as a new temporary database table or exported to a
     * local GeoPackage/GeoJSON file.
     */
    async executePostgisPushdown(request) {
        if (!request?.executor || typeof request.executor.query !== "function") {
            throw new PostgisPushdownError("PostGIS 下推执行需要宿主注入已绑定凭据的 PostgisQueryExecutor。", "EXECUTOR_REQUIRED");
        }
        if (request.signal?.aborted) {
            const error = new Error("Spatial analysis was cancelled.");
            error.name = "AbortError";
            throw error;
        }
        const startedAt = Date.now();
        const compiled = compilePostgisOperation(request.operation, request.inputs, request.args ?? {});
        this.emitSql(compiled.sql, "PostgreSQL/PostGIS");
        if (request.output.kind === "temp_table") {
            const schema = request.output.schema?.trim() || request.inputs[0]?.schema;
            if (!schema || !/^[A-Za-z_][A-Za-z0-9_$]*$/.test(schema)) {
                throw new PostgisPushdownError("PostGIS 临时表输出需要合法的 schema 标识符。", "INVALID_IDENTIFIER");
            }
            const tableName = request.output.tableName?.trim()
                || `dbstudio_tmp_${Date.now().toString(36)}_${randomUUID().slice(0, 8)}`;
            if (!/^[A-Za-z_][A-Za-z0-9_$]*$/.test(tableName)) {
                throw new PostgisPushdownError("临时表名只能包含字母、数字、下划线和 $，且不能以数字开头。", "INVALID_IDENTIFIER");
            }
            const ddl = `CREATE TABLE ${quoteSqlIdentifier(schema)}.${quoteSqlIdentifier(tableName)} AS ${compiled.sql}`;
            this.emitSql(ddl, "PostgreSQL/PostGIS");
            request.onProgress?.(10);
            await request.executor.query(ddl, { signal: request.signal });
            request.onProgress?.(100);
            return {
                pushdown: true,
                sql: compiled.sql,
                operation: request.operation,
                tempTable: { schema, table: tableName },
                featureCount: null,
                geometryType: null,
                crs: request.crsCode ?? null,
                fields: [],
                durationMs: Date.now() - startedAt,
                warnings: [],
            };
        }
        const rawOutputPath = request.output.outputPath?.trim();
        if (!rawOutputPath)
            throw new PostgisPushdownError("PostGIS 下推本地文件输出缺少 outputPath。", "INVALID_ARGUMENT");
        const resolvedOutput = path.resolve(rawOutputPath);
        await mkdir(path.dirname(resolvedOutput), { recursive: true });
        if (existsSync(resolvedOutput))
            await rm(resolvedOutput, { force: true });
        if (!compiled.geometryColumn) {
            request.onProgress?.(10);
            const result = await request.executor.query(compiled.sql, { signal: request.signal });
            const columns = result.columns?.length ? result.columns : compiled.columns.map((column) => column.name);
            const rows = result.rows ?? [];
            if (path.extname(resolvedOutput).toLowerCase() === ".csv") {
                const cell = (value) => {
                    if (value === null || value === undefined)
                        return "";
                    const text = typeof value === "object" ? JSON.stringify(value) : String(value);
                    return /[",\r\n]/.test(text) ? `"${text.replaceAll('"', '""')}"` : text;
                };
                const csv = [columns.map(cell).join(","), ...rows.map((row) => columns.map((column) => cell(row[column])).join(","))].join("\r\n") + "\r\n";
                await writeFileUtf8(resolvedOutput, `\ufeff${csv}`);
                request.onProgress?.(100);
                return {
                    pushdown: true,
                    sql: compiled.sql,
                    operation: request.operation,
                    outputPath: resolvedOutput,
                    columns,
                    rows,
                    featureCount: rows.length,
                    geometryType: null,
                    crs: null,
                    fields: [],
                    durationMs: Date.now() - startedAt,
                    warnings: ["PostGIS 下推结果已导出为 CSV。"],
                };
            }
            request.onProgress?.(100);
            return {
                pushdown: true,
                sql: compiled.sql,
                operation: request.operation,
                columns,
                rows,
                featureCount: rows.length,
                geometryType: null,
                crs: null,
                fields: [],
                durationMs: Date.now() - startedAt,
                warnings: [],
            };
        }
        const geomColumn = compiled.geometryColumn;
        const nonGeometryColumns = compiled.columns.filter((column) => !column.geometry).map((column) => column.name);
        const wrapperSelect = [
            ...nonGeometryColumns.map((name) => `t.${quoteSqlIdentifier(name)}`),
            `ST_AsGeoJSON(t.${quoteSqlIdentifier(geomColumn)}) AS "__dbstudio_geojson"`,
            `ST_SRID(t.${quoteSqlIdentifier(geomColumn)}) AS "__dbstudio_srid"`,
        ].join(", ");
        const wrapperSql = `SELECT ${wrapperSelect} FROM (${compiled.sql}) AS t`;
        this.emitSql(wrapperSql, "PostgreSQL/PostGIS");
        request.onProgress?.(10);
        const result = await request.executor.query(wrapperSql, { signal: request.signal });
        request.onProgress?.(60);
        const features = [];
        let detectedSrid = null;
        const warnings = [];
        for (const row of result.rows ?? []) {
            let geometry = null;
            const rawGeometry = row.__dbstudio_geojson;
            if (typeof rawGeometry === "string" && rawGeometry.trim()) {
                try {
                    geometry = JSON.parse(rawGeometry);
                }
                catch {
                    throw new PostgisPushdownError("PostGIS ST_AsGeoJSON 返回了无效 JSON 几何。", "INVALID_GEOMETRY_RESPONSE");
                }
            }
            else if (rawGeometry && typeof rawGeometry === "object") {
                geometry = rawGeometry;
            }
            const rawSrid = Number(row.__dbstudio_srid);
            if (Number.isSafeInteger(rawSrid) && rawSrid > 0 && detectedSrid === null)
                detectedSrid = rawSrid;
            const properties = {};
            for (const column of nonGeometryColumns)
                properties[column] = row[column];
            features.push({ type: "Feature", properties, geometry });
        }
        const featureCollection = { type: "FeatureCollection", features };
        const extension = path.extname(resolvedOutput).toLowerCase();
        const layerName = request.output.layerName ?? path.basename(resolvedOutput, extension);
        const sourceCrs = detectedSrid && detectedSrid > 0 ? `EPSG:${detectedSrid}` : request.crsCode ?? undefined;
        if (extension === ".geojson" || extension === ".json") {
            await writeFileUtf8(resolvedOutput, JSON.stringify(featureCollection));
            request.onProgress?.(100);
            const resultOut = await this.inspectOutput(resolvedOutput, layerName, startedAt, warnings);
            return {
                pushdown: true,
                sql: compiled.sql,
                operation: request.operation,
                outputPath: resultOut.outputPath,
                layerName: resultOut.layerName,
                featureCount: resultOut.featureCount ?? features.length,
                geometryType: resultOut.geometryType,
                crs: resultOut.crs ?? sourceCrs ?? null,
                fields: resultOut.fields,
                durationMs: resultOut.durationMs,
                warnings: [...resultOut.warnings, ...warnings],
            };
        }
        const temporaryGeoJson = path.join(path.dirname(resolvedOutput), `.dbstudio-postgis-${randomUUID()}.geojson`);
        await writeFileUtf8(temporaryGeoJson, JSON.stringify(featureCollection));
        try {
            const conversion = await this.gdal.convert(temporaryGeoJson, resolvedOutput, {
                sourceEncoding: "UTF-8",
                ...(sourceCrs ? { sourceCrs } : {}),
                targetLayerName: layerName,
            }, {
                signal: request.signal,
                onProgress: (percent) => request.onProgress?.(60 + Math.round((Math.max(0, Math.min(100, percent)) * 0.4))),
            });
            if (conversion.operationReport?.warnings?.length)
                warnings.push(...conversion.operationReport.warnings);
            request.onProgress?.(100);
            const resultOut = await this.inspectOutput(resolvedOutput, layerName, startedAt, warnings);
            return {
                pushdown: true,
                sql: compiled.sql,
                operation: request.operation,
                outputPath: resultOut.outputPath,
                layerName: resultOut.layerName,
                featureCount: resultOut.featureCount ?? features.length,
                geometryType: resultOut.geometryType,
                crs: resultOut.crs ?? sourceCrs ?? null,
                fields: resultOut.fields,
                durationMs: resultOut.durationMs,
                warnings: [...resultOut.warnings, ...warnings],
            };
        }
        catch (error) {
            if (existsSync(resolvedOutput))
                await rm(resolvedOutput, { force: true }).catch(() => undefined);
            throw error;
        }
        finally {
            await rm(temporaryGeoJson, { force: true }).catch(() => undefined);
        }
    }
    async groupStats(sourcePath, options = { groupByFields: [], metrics: [{ op: "count" }] }) {
        const startedAt = Date.now();
        return this.withWorkspace(async (workspace) => {
            const source = await workspace.importLayer(sourcePath, {
                ...toSourceLayerOption(options.sourceLayer),
                alias: "src",
                signal: options.signal,
                onProgress: options.onProgress,
            });
            const sql = buildGroupStatsSql({
                layer: source.alias,
                fields: source.fieldNames,
                groupByFields: options.groupByFields ?? [],
                metrics: options.metrics ?? [{ op: "count" }],
            });
            const rows = await this.queryRows(workspace, sql, options.signal);
            const columns = rows.length > 0
                ? Object.keys(rows[0])
                : [
                    ...(options.groupByFields ?? []),
                    ...(options.metrics ?? [{ op: "count" }]).map((metric) => metric.alias || (metric.op === "count" && !metric.field ? "count" : `${metric.op}_${metric.field}`)),
                ];
            return { columns, rows, rowCount: rows.length, durationMs: Date.now() - startedAt };
        });
    }
}
export { SUPPORTED_BUFFER_METRICS };
export { crsCodesEqual, crsUnitOf, normalizeCrsCode, spatialPredicateSql };
//# sourceMappingURL=service.js.map