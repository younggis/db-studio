import { mkdtemp, readFile, rm, stat, writeFile } from "node:fs/promises";
import { existsSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { normalizeWkbForOracleSdo, quoteIdentifier, SqliteAdapter, } from "@db-studio/database";
import { GdalService, } from "@db-studio/gis";
import { decodeGeoPackageGeometry, decodeSpatiaLiteGeometry, encodeGeoPackageGeometry, encodeSpatiaLiteGeometry, isSpatiaLiteGeometryBlob, isSpatialPreviewValue, oracleSdo2dWkbToDimensionalWkb, parseWkbToGeojson, parseWktGeometry, } from "@db-studio/shared";
const SUPPORTED_SPATIAL_ENGINES = new Set([
    "postgres",
    "kingbase",
    "opengauss",
    "sqlite",
    "mysql",
    "mariadb",
    "sqlserver",
    "oracle",
]);
function assertSupportedSpatialEngine(engine) {
    if (!engine || !SUPPORTED_SPATIAL_ENGINES.has(engine)) {
        throw new Error(`数据库引擎 '${engine ?? "unknown"}' 不支持空间图层编辑（仅支持 PostgreSQL/PostGIS/Kingbase/openGauss、SQLite/SpatiaLite/GeoPackage、MySQL/MariaDB、SQL Server、Oracle）。`);
    }
    return engine;
}
function isPgFamily(engine) {
    return engine === "postgres" || engine === "kingbase" || engine === "opengauss";
}
function defaultWebEditLimit(geometryType, requested) {
    if (typeof requested === "number" && Number.isInteger(requested) && requested >= 1) {
        return Math.min(requested, 100_000);
    }
    const lower = String(geometryType).toLowerCase();
    if (lower.includes("point"))
        return 100_000;
    return 10_000;
}
function normalizeEditGeometryType(raw) {
    const s = (raw ?? "").trim().toLowerCase();
    if (s.includes("multipolygon"))
        return "MultiPolygon";
    if (s.includes("multilinestring"))
        return "MultiLineString";
    if (s.includes("multipoint"))
        return "MultiPoint";
    if (s.includes("polygon"))
        return "Polygon";
    if (s.includes("linestring") || s.includes("line"))
        return "LineString";
    if (s.includes("point"))
        return "Point";
    return "Point";
}
function mapOgrFieldType(ogrType) {
    const t = ogrType.trim().toLowerCase();
    if (t === "integer" || t === "int")
        return "integer";
    if (t === "integer64" || t === "int64")
        return "integer64";
    if (t === "real" || t === "float" || t === "double")
        return "real";
    if (t === "boolean" || t === "bool")
        return "boolean";
    if (t === "date")
        return "date";
    if (t === "datetime" || t === "timestamp")
        return "datetime";
    return "string";
}
function mapDbTypeToEditFieldType(dataType) {
    const t = dataType.trim().toLowerCase();
    if (t.includes("bool") || t === "bit")
        return "boolean";
    if (t.includes("bigint") || t === "int8" || t === "int64")
        return "integer64";
    if (t.includes("int") || t.includes("serial"))
        return "integer";
    if (t.includes("real")
        || t.includes("double")
        || t.includes("float")
        || t.includes("numeric")
        || t.includes("decimal")
        || t.includes("number")
        || t.includes("money"))
        return "real";
    if (t === "date")
        return "date";
    if (t.includes("timestamp") || t.includes("datetime"))
        return "datetime";
    return "string";
}
function fieldTypeToSql(engine, ft, width) {
    if (engine === "sqlite") {
        if (ft === "integer" || ft === "integer64" || ft === "boolean")
            return "INTEGER";
        if (ft === "real")
            return "REAL";
        return "TEXT";
    }
    if (isPgFamily(engine)) {
        switch (ft) {
            case "integer": return "INTEGER";
            case "integer64": return "BIGINT";
            case "real": return "DOUBLE PRECISION";
            case "boolean": return "BOOLEAN";
            case "date": return "DATE";
            case "datetime": return "TIMESTAMPTZ";
            default: return width && width > 0 ? `VARCHAR(${width})` : "TEXT";
        }
    }
    if (engine === "mysql" || engine === "mariadb") {
        switch (ft) {
            case "integer": return "INT";
            case "integer64": return "BIGINT";
            case "real": return "DOUBLE";
            case "boolean": return "TINYINT(1)";
            case "date": return "DATE";
            case "datetime": return "DATETIME(3)";
            default: return width && width > 0 && width <= 16_383 ? `VARCHAR(${width})` : "TEXT";
        }
    }
    if (engine === "sqlserver") {
        switch (ft) {
            case "integer": return "INT";
            case "integer64": return "BIGINT";
            case "real": return "FLOAT";
            case "boolean": return "BIT";
            case "date": return "DATE";
            case "datetime": return "DATETIME2(3)";
            default: return width && width > 0 && width <= 4_000 ? `NVARCHAR(${width})` : "NVARCHAR(MAX)";
        }
    }
    // Oracle
    switch (ft) {
        case "integer": return "NUMBER(10)";
        case "integer64": return "NUMBER(19)";
        case "real": return "BINARY_DOUBLE";
        case "boolean": return "NUMBER(1)";
        case "date": return "DATE";
        case "datetime": return "TIMESTAMP(3)";
        default: return width && width > 0 && width <= 4_000 ? `VARCHAR2(${width})` : "VARCHAR2(4000)";
    }
}
function parseSridFromCrs(crs) {
    if (!crs)
        return 4326;
    const match = /EPSG:(\d+)/i.exec(crs);
    if (match) {
        const n = Number.parseInt(match[1], 10);
        if (Number.isSafeInteger(n) && n > 0)
            return n;
    }
    return 4326;
}
// ============================================================================
// GeoJSON -> OGC WKB Encoder & Geometry Decoder
// ============================================================================
function coordHasZ(coord) {
    return Array.isArray(coord) && coord.length >= 3 && typeof coord[2] === "number" && Number.isFinite(coord[2]);
}
function geomHasZ(geom) {
    const type = String(geom.type ?? "");
    const coords = geom.coordinates;
    if (type === "Point")
        return coordHasZ(coords);
    if (type === "LineString" || type === "MultiPoint")
        return Array.isArray(coords) && coordHasZ(coords[0]);
    if (type === "Polygon" || type === "MultiLineString") {
        return Array.isArray(coords) && Array.isArray(coords[0]) && coordHasZ(coords[0][0]);
    }
    if (type === "MultiPolygon") {
        return Array.isArray(coords) && Array.isArray(coords[0]) && Array.isArray(coords[0][0]) && coordHasZ(coords[0][0][0]);
    }
    if (type === "GeometryCollection") {
        const geoms = geom.geometries;
        return Array.isArray(geoms) && geoms.some((g) => Boolean(g && typeof g === "object" && geomHasZ(g)));
    }
    return false;
}
function pushUInt32LE(chunks, value) {
    const buf = Buffer.allocUnsafe(4);
    buf.writeUInt32LE(value >>> 0, 0);
    chunks.push(buf);
}
function pushCoordWkb(chunks, coord, writeZ) {
    if (!Array.isArray(coord) || coord.length < 2) {
        throw new Error("GeoJSON 坐标必须包含至少两个数值分量。");
    }
    const x = Number(coord[0]);
    const y = Number(coord[1]);
    if (!Number.isFinite(x) || !Number.isFinite(y)) {
        throw new Error("GeoJSON 坐标包含非有限数值。");
    }
    const buf = Buffer.allocUnsafe(writeZ ? 24 : 16);
    buf.writeDoubleLE(x, 0);
    buf.writeDoubleLE(y, 8);
    if (writeZ) {
        const z = typeof coord[2] === "number" && Number.isFinite(coord[2]) ? coord[2] : 0;
        buf.writeDoubleLE(z, 16);
    }
    chunks.push(buf);
}
function writeGeoJsonToWkbChunks(chunks, geom) {
    const type = String(geom.type ?? "");
    const hasZ = geomHasZ(geom);
    const zOffset = hasZ ? 1000 : 0;
    chunks.push(Buffer.from([1])); // little endian
    switch (type) {
        case "Point": {
            pushUInt32LE(chunks, 1 + zOffset);
            pushCoordWkb(chunks, geom.coordinates, hasZ);
            break;
        }
        case "LineString": {
            const pts = geom.coordinates;
            if (!Array.isArray(pts))
                throw new Error("LineString 缺少 coordinates 数组。");
            pushUInt32LE(chunks, 2 + zOffset);
            pushUInt32LE(chunks, pts.length);
            for (const pt of pts)
                pushCoordWkb(chunks, pt, hasZ);
            break;
        }
        case "Polygon": {
            const rings = geom.coordinates;
            if (!Array.isArray(rings))
                throw new Error("Polygon 缺少 coordinates 数组。");
            pushUInt32LE(chunks, 3 + zOffset);
            pushUInt32LE(chunks, rings.length);
            for (const ring of rings) {
                if (!Array.isArray(ring))
                    throw new Error("Polygon ring 必须为数组。");
                pushUInt32LE(chunks, ring.length);
                for (const pt of ring)
                    pushCoordWkb(chunks, pt, hasZ);
            }
            break;
        }
        case "MultiPoint": {
            const pts = geom.coordinates;
            if (!Array.isArray(pts))
                throw new Error("MultiPoint 缺少 coordinates 数组。");
            pushUInt32LE(chunks, 4 + zOffset);
            pushUInt32LE(chunks, pts.length);
            for (const pt of pts) {
                chunks.push(Buffer.from([1]));
                pushUInt32LE(chunks, 1 + zOffset);
                pushCoordWkb(chunks, pt, hasZ);
            }
            break;
        }
        case "MultiLineString": {
            const lines = geom.coordinates;
            if (!Array.isArray(lines))
                throw new Error("MultiLineString 缺少 coordinates 数组。");
            pushUInt32LE(chunks, 5 + zOffset);
            pushUInt32LE(chunks, lines.length);
            for (const line of lines) {
                if (!Array.isArray(line))
                    throw new Error("MultiLineString part 必须为数组。");
                chunks.push(Buffer.from([1]));
                pushUInt32LE(chunks, 2 + zOffset);
                pushUInt32LE(chunks, line.length);
                for (const pt of line)
                    pushCoordWkb(chunks, pt, hasZ);
            }
            break;
        }
        case "MultiPolygon": {
            const polys = geom.coordinates;
            if (!Array.isArray(polys))
                throw new Error("MultiPolygon 缺少 coordinates 数组。");
            pushUInt32LE(chunks, 6 + zOffset);
            pushUInt32LE(chunks, polys.length);
            for (const poly of polys) {
                if (!Array.isArray(poly))
                    throw new Error("MultiPolygon part 必须为数组。");
                chunks.push(Buffer.from([1]));
                pushUInt32LE(chunks, 3 + zOffset);
                pushUInt32LE(chunks, poly.length);
                for (const ring of poly) {
                    if (!Array.isArray(ring))
                        throw new Error("Polygon ring 必须为数组。");
                    pushUInt32LE(chunks, ring.length);
                    for (const pt of ring)
                        pushCoordWkb(chunks, pt, hasZ);
                }
            }
            break;
        }
        case "GeometryCollection": {
            const geoms = geom.geometries;
            if (!Array.isArray(geoms))
                throw new Error("GeometryCollection 缺少 geometries 数组。");
            pushUInt32LE(chunks, 7 + zOffset);
            pushUInt32LE(chunks, geoms.length);
            for (const child of geoms) {
                if (!child || typeof child !== "object")
                    throw new Error("GeometryCollection 子元素无效。");
                writeGeoJsonToWkbChunks(chunks, child);
            }
            break;
        }
        default:
            throw new Error(`不支持的 GeoJSON 几何类型：${type}`);
    }
}
export function geojsonToWkb(geom) {
    const chunks = [];
    writeGeoJsonToWkbChunks(chunks, geom);
    return Buffer.concat(chunks);
}
const GEOJSON_TYPES = new Set([
    "Point",
    "LineString",
    "Polygon",
    "MultiPoint",
    "MultiLineString",
    "MultiPolygon",
    "GeometryCollection",
]);
function normalizeGeoJsonGeometry(geom) {
    if (!geom || typeof geom !== "object")
        return null;
    const obj = geom;
    if (obj.type === "Feature" && obj.geometry)
        return normalizeGeoJsonGeometry(obj.geometry);
    if (!GEOJSON_TYPES.has(String(obj.type ?? "")))
        return null;
    if (obj.type === "GeometryCollection") {
        const rawChildren = Array.isArray(obj.geometries) ? obj.geometries : null;
        if (!rawChildren)
            return null;
        const geometries = rawChildren.map(normalizeGeoJsonGeometry).filter(Boolean);
        return geometries.length > 0 ? { type: "GeometryCollection", geometries } : null;
    }
    if (!Array.isArray(obj.coordinates))
        return null;
    return { type: obj.type, coordinates: obj.coordinates };
}
function decodeBufferGeometry(buf) {
    if (buf.length < 5)
        return null;
    try {
        if (buf.length >= 13 && buf[0] === 0x47 && buf[1] === 0x50) {
            const gpkg = decodeGeoPackageGeometry(buf);
            if (gpkg?.wkb) {
                const parsed = parseWkbToGeojson(Buffer.from(gpkg.wkb));
                const geom = normalizeGeoJsonGeometry(parsed.geometry);
                if (geom)
                    return { geometry: geom, srid: gpkg.srid ?? parsed.srid ?? null };
            }
        }
    }
    catch { /* fall through */ }
    try {
        if (isSpatiaLiteGeometryBlob(buf)) {
            const sp = decodeSpatiaLiteGeometry(buf);
            if (sp?.wkb) {
                const parsed = parseWkbToGeojson(Buffer.from(sp.wkb));
                const geom = normalizeGeoJsonGeometry(parsed.geometry);
                if (geom)
                    return { geometry: geom, srid: sp.srid ?? parsed.srid ?? null };
            }
        }
    }
    catch { /* fall through */ }
    try {
        const parsed = parseWkbToGeojson(buf);
        const geom = normalizeGeoJsonGeometry(parsed.geometry);
        if (geom)
            return { geometry: geom, srid: parsed.srid ?? null };
    }
    catch { /* fall through */ }
    // MySQL 4-byte LE SRID + WKB
    if (buf.length >= 9 && (buf[4] === 0 || buf[4] === 1)) {
        try {
            const srid = buf.readInt32LE(0);
            const parsed = parseWkbToGeojson(buf.subarray(4));
            const geom = normalizeGeoJsonGeometry(parsed.geometry);
            if (geom)
                return { geometry: geom, srid: srid > 0 ? srid : parsed.srid ?? null };
        }
        catch { /* fall through */ }
    }
    return null;
}
function decodeSpatialCell(raw) {
    if (raw === null || raw === undefined)
        return null;
    if (isSpatialPreviewValue(raw)) {
        const geom = normalizeGeoJsonGeometry(raw.geometry);
        return geom ? { geometry: geom, srid: raw.srid ?? null } : null;
    }
    if (typeof raw === "object") {
        const obj = raw;
        if (obj.kind === "db-studio-spatial-wkb") {
            if (obj.wkb instanceof Uint8Array) {
                return decodeBufferGeometry(Buffer.from(obj.wkb.buffer, obj.wkb.byteOffset, obj.wkb.byteLength));
            }
            if (obj.wkb && typeof obj.wkb === "object" && obj.wkb.type === "Buffer" && Array.isArray(obj.wkb.data)) {
                return decodeBufferGeometry(Buffer.from(obj.wkb.data));
            }
            if (Array.isArray(obj.wkb)) {
                return decodeBufferGeometry(Buffer.from(obj.wkb));
            }
        }
        if (obj.type === "Buffer" && Array.isArray(obj.data)) {
            return decodeBufferGeometry(Buffer.from(obj.data));
        }
        if (Buffer.isBuffer(raw))
            return decodeBufferGeometry(raw);
        if (raw instanceof Uint8Array)
            return decodeBufferGeometry(Buffer.from(raw.buffer, raw.byteOffset, raw.byteLength));
        const geom = normalizeGeoJsonGeometry(obj);
        return geom ? { geometry: geom, srid: null } : null;
    }
    if (typeof raw === "string") {
        const trimmed = raw.trim();
        if (!trimmed)
            return null;
        if (trimmed.startsWith("{")) {
            try {
                const parsed = JSON.parse(trimmed);
                const geom = normalizeGeoJsonGeometry(parsed);
                if (geom)
                    return { geometry: geom, srid: null };
            }
            catch { /* fall through */ }
        }
        const hex = trimmed.startsWith("0x") || trimmed.startsWith("0X") ? trimmed.slice(2) : trimmed;
        if (hex.length >= 10 && hex.length % 2 === 0 && /^[0-9a-fA-F]+$/.test(hex)) {
            const dec = decodeBufferGeometry(Buffer.from(hex, "hex"));
            if (dec)
                return dec;
        }
        const wkt = parseWktGeometry(trimmed);
        if (wkt) {
            const geom = normalizeGeoJsonGeometry(wkt.geometry);
            if (geom)
                return { geometry: geom, srid: wkt.srid ?? null };
        }
    }
    return null;
}
async function materializeOracleLobValue(val) {
    if (val && typeof val === "object" && typeof val.getData === "function") {
        const lob = val;
        try {
            return await lob.getData();
        }
        finally {
            try {
                lob.destroy?.();
            }
            catch { /* ignore */ }
        }
    }
    return val;
}
async function materializeOracleRowLobs(rows) {
    for (const row of rows) {
        for (const key of Object.keys(row)) {
            const val = row[key];
            if (val && typeof val === "object" && typeof val.getData === "function") {
                row[key] = await materializeOracleLobValue(val);
            }
        }
    }
}
function sanitizeJsonProp(val) {
    if (val === undefined)
        return null;
    if (val === null || typeof val === "string" || typeof val === "number" || typeof val === "boolean")
        return val;
    if (typeof val === "bigint")
        return val.toString();
    if (val instanceof Date)
        return Number.isFinite(val.getTime()) ? val.toISOString() : null;
    if (Buffer.isBuffer(val) || val instanceof Uint8Array)
        return `0x${Buffer.from(val.buffer, val.byteOffset, val.byteLength).toString("hex")}`;
    if (typeof val === "object") {
        const obj = val;
        if (obj.type === "Buffer" && Array.isArray(obj.data)) {
            return `0x${Buffer.from(obj.data).toString("hex")}`;
        }
    }
    return val;
}
function inferEditFieldsFromRows(colNames, geomCol, rows) {
    return colNames
        .filter((c) => c !== geomCol)
        .map((name) => {
        let dataType = "string";
        for (const row of rows) {
            const val = row[name];
            if (val === null || val === undefined)
                continue;
            if (typeof val === "boolean") {
                dataType = "boolean";
                break;
            }
            if (typeof val === "number" && Number.isFinite(val)) {
                dataType = Number.isInteger(val) ? "integer64" : "real";
                if (dataType === "real")
                    break;
                continue;
            }
            if (typeof val === "string") {
                dataType = "string";
                break;
            }
        }
        return { name, dataType, nullable: true };
    });
}
function inferGeometryTypeFromFeatures(features, fallback = "Point") {
    for (const f of features) {
        if (f.geometry && typeof f.geometry.type === "string") {
            return normalizeEditGeometryType(f.geometry.type);
        }
    }
    return fallback;
}
function computeBbox(features) {
    let minX = Infinity;
    let minY = Infinity;
    let maxX = -Infinity;
    let maxY = -Infinity;
    const walk = (v) => {
        if (!Array.isArray(v))
            return;
        if (v.length >= 2 && typeof v[0] === "number" && typeof v[1] === "number") {
            if (Number.isFinite(v[0]) && Number.isFinite(v[1])) {
                minX = Math.min(minX, v[0]);
                minY = Math.min(minY, v[1]);
                maxX = Math.max(maxX, v[0]);
                maxY = Math.max(maxY, v[1]);
            }
        }
        else {
            for (const item of v)
                walk(item);
        }
    };
    for (const f of features) {
        if (!f.geometry)
            continue;
        if (f.geometry.coordinates)
            walk(f.geometry.coordinates);
        else if (Array.isArray(f.geometry.geometries)) {
            for (const g of f.geometry.geometries) {
                if (g && typeof g === "object")
                    walk(g.coordinates);
            }
        }
    }
    return Number.isFinite(minX) ? [minX, minY, maxX, maxY] : null;
}
function decodeOracleProjectedGeometry(row, wkbAlias, sridAlias, gtypeAlias, verticesAlias) {
    const rawWkb = row[wkbAlias];
    const rawWkbBytes = rawWkb instanceof Uint8Array
        ? rawWkb
        : (rawWkb && typeof rawWkb === "object" && rawWkb.type === "Buffer" && Array.isArray(rawWkb.data))
            ? Buffer.from(rawWkb.data)
            : null;
    let decoded = null;
    if (rawWkbBytes) {
        const gtype = Number(row[gtypeAlias] ?? 2001);
        const dim = Math.trunc(gtype / 1000);
        const wkbBuf = dim === 2
            ? Buffer.from(rawWkbBytes)
            : Buffer.from(oracleSdo2dWkbToDimensionalWkb(rawWkbBytes, gtype, String(row[verticesAlias] ?? "[]")));
        decoded = decodeBufferGeometry(wkbBuf);
    }
    else {
        decoded = decodeSpatialCell(rawWkb);
    }
    const rowSrid = row[sridAlias] != null ? Number(row[sridAlias]) : null;
    return { decoded, rowSrid };
}
// ============================================================================
// SQL Read-Only Query Validation & SQL Server ORDER BY Handling
// ============================================================================
function stripLeadingSqlComments(sql) {
    let s = sql;
    while (true) {
        s = s.trimStart();
        if (s.startsWith("--")) {
            const nl = s.indexOf("\n");
            s = nl < 0 ? "" : s.slice(nl + 1);
        }
        else if (s.startsWith("/*")) {
            const end = s.indexOf("*/");
            s = end < 0 ? "" : s.slice(end + 2);
        }
        else {
            return s;
        }
    }
}
function sanitizeColumnDefault(raw, dataType) {
    if (raw === null || raw === undefined)
        return undefined;
    let text = String(raw).trim();
    if (!text || /^null$/i.test(text))
        return undefined;
    // Unwrap repeated outer parentheses from SQL Server / PG defaults like ((0)) or ('abc')
    while (text.startsWith("(") && text.endsWith(")")) {
        const inner = text.slice(1, -1).trim();
        if (!inner)
            break;
        let depth = 0;
        let balanced = true;
        for (let i = 0; i < inner.length; i += 1) {
            if (inner[i] === "(")
                depth += 1;
            else if (inner[i] === ")") {
                depth -= 1;
                if (depth < 0) {
                    balanced = false;
                    break;
                }
            }
        }
        if (!balanced || depth !== 0)
            break;
        text = inner;
    }
    // Drop SQL expression defaults (sequences, functions, timestamps)
    if (/^(?:nextval\s*\(|now\s*\(|current_timestamp\b|current_date\b|current_time\b|getdate\s*\(|sysdatetime\s*\(|sysdate\b|systimestamp\b|uuid_generate|gen_random_uuid|newid\s*\()/i.test(text)) {
        return undefined;
    }
    // Strip PostgreSQL type cast suffix like 'foo'::character varying
    text = text.replace(/::[A-Za-z_][A-Za-z0-9_\s\[\]]*$/g, "").trim();
    // Strip SQL Server N'...' prefix or '...' string literal
    if (/^N'.*'$/s.test(text))
        text = text.slice(2, -1).replaceAll("''", "'");
    else if (/^'.*'$/s.test(text))
        text = text.slice(1, -1).replaceAll("''", "'");
    if (dataType === "boolean") {
        if (/^(?:true|1|t|yes)$/i.test(text))
            return true;
        if (/^(?:false|0|f|no)$/i.test(text))
            return false;
        return undefined;
    }
    if (dataType === "integer" || dataType === "integer64") {
        if (/^[+-]?\d+$/.test(text)) {
            const n = Number(text);
            return Number.isSafeInteger(n) ? n : text;
        }
        return undefined;
    }
    if (dataType === "real") {
        if (/^[+-]?(?:\d+\.?\d*|\.\d+)(?:[eE][+-]?\d+)?$/.test(text)) {
            const n = Number(text);
            return Number.isFinite(n) ? n : undefined;
        }
        return undefined;
    }
    return text;
}
function scanSqlTokens(sql, onToken) {
    let i = 0;
    let depth = 0;
    let lastCodeEnd = 0;
    while (i < sql.length) {
        const ch = sql[i];
        if (/\s/.test(ch)) {
            i += 1;
            continue;
        }
        if (ch === "-" && sql[i + 1] === "-") {
            i += 2;
            while (i < sql.length && sql[i] !== "\n")
                i += 1;
            continue;
        }
        if (ch === "/" && sql[i + 1] === "*") {
            i += 2;
            while (i + 1 < sql.length && !(sql[i] === "*" && sql[i + 1] === "/"))
                i += 1;
            i = Math.min(sql.length, i + 2);
            continue;
        }
        if (ch === "'") {
            i += 1;
            while (i < sql.length) {
                if (sql[i] === "'") {
                    if (sql[i + 1] === "'") {
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                i += 1;
            }
            lastCodeEnd = i;
            continue;
        }
        if (ch === '"') {
            i += 1;
            while (i < sql.length) {
                if (sql[i] === '"') {
                    if (sql[i + 1] === '"') {
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                i += 1;
            }
            lastCodeEnd = i;
            continue;
        }
        if (ch === "`") {
            i += 1;
            while (i < sql.length) {
                if (sql[i] === "`") {
                    if (sql[i + 1] === "`") {
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                i += 1;
            }
            lastCodeEnd = i;
            continue;
        }
        if (ch === "[") {
            i += 1;
            while (i < sql.length) {
                if (sql[i] === "]") {
                    if (sql[i + 1] === "]") {
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                i += 1;
            }
            lastCodeEnd = i;
            continue;
        }
        if (ch === "(") {
            depth += 1;
            i += 1;
            lastCodeEnd = i;
            continue;
        }
        if (ch === ")") {
            depth = Math.max(0, depth - 1);
            i += 1;
            lastCodeEnd = i;
            continue;
        }
        if (ch === ";") {
            lastCodeEnd = i + 1;
            if (onToken(";", depth, i, i + 1) === false)
                return { lastCodeEnd };
            i += 1;
            continue;
        }
        if (/[A-Za-z_]/.test(ch)) {
            const start = i;
            i += 1;
            while (i < sql.length && /[A-Za-z0-9_]/.test(sql[i]))
                i += 1;
            lastCodeEnd = i;
            if (onToken(sql.slice(start, i), depth, start, i) === false)
                return { lastCodeEnd };
            continue;
        }
        i += 1;
        lastCodeEnd = i;
    }
    return { lastCodeEnd };
}
const FORBIDDEN_SPATIAL_QUERY_KEYWORDS = new Set([
    "INSERT",
    "UPDATE",
    "DELETE",
    "DROP",
    "ALTER",
    "CREATE",
    "TRUNCATE",
    "REPLACE",
    "MERGE",
    "UPSERT",
    "GRANT",
    "REVOKE",
    "EXEC",
    "EXECUTE",
    "CALL",
    "PRAGMA",
    "ATTACH",
    "DETACH",
    "VACUUM",
    "COPY",
    "INTO",
]);
function nextNonSpaceChar(sql, from) {
    let i = from;
    while (i < sql.length) {
        const ch = sql[i];
        if (/\s/.test(ch)) {
            i += 1;
            continue;
        }
        if (ch === "-" && sql[i + 1] === "-") {
            i += 2;
            while (i < sql.length && sql[i] !== "\n")
                i += 1;
            continue;
        }
        if (ch === "/" && sql[i + 1] === "*") {
            i += 2;
            while (i + 1 < sql.length && !(sql[i] === "*" && sql[i + 1] === "/"))
                i += 1;
            i = Math.min(sql.length, i + 2);
            continue;
        }
        return ch;
    }
    return undefined;
}
export function validateReadonlySpatialQuery(sql) {
    const semiPositions = [];
    let forbiddenKeyword;
    const { lastCodeEnd } = scanSqlTokens(sql, (token, _depth, start, end) => {
        if (token === ";") {
            semiPositions.push([start, end]);
            return true;
        }
        const upper = token.toUpperCase();
        if (FORBIDDEN_SPATIAL_QUERY_KEYWORDS.has(upper)) {
            if (upper === "REPLACE" && nextNonSpaceChar(sql, end) === "(") {
                return true;
            }
            forbiddenKeyword = upper;
            return false;
        }
        return true;
    });
    if (forbiddenKeyword) {
        throw new Error(`图层加载仅支持只读 SELECT / WITH 查询，禁止包含写操作或 DDL（${forbiddenKeyword}）。`);
    }
    if (semiPositions.length > 1) {
        throw new Error("图层加载仅支持单条 SELECT / WITH 只读查询，不允许包含多条语句。");
    }
    let bodyEnd = lastCodeEnd;
    if (semiPositions.length === 1) {
        const [semiStart, semiEnd] = semiPositions[0];
        if (semiEnd !== lastCodeEnd) {
            throw new Error("图层加载仅支持单条 SELECT / WITH 只读查询，不允许包含多条语句。");
        }
        bodyEnd = scanSqlTokens(sql.slice(0, semiStart), () => true).lastCodeEnd;
    }
    const cleaned = stripLeadingSqlComments(sql.slice(0, bodyEnd)).trim();
    if (!cleaned)
        throw new Error("SQL 查询不能为空。");
    const lead = stripLeadingSqlComments(cleaned).toUpperCase();
    if (!(lead.startsWith("SELECT") || lead.startsWith("WITH") || lead.startsWith("("))) {
        throw new Error("图层加载仅支持 SELECT / WITH 只读查询。");
    }
    return cleaned;
}
function stripSqlServerTopLevelOrderBy(sql) {
    let hasTopOrOffsetOrFor = false;
    let orderPos;
    let prevOrderStart;
    scanSqlTokens(sql, (token, depth, start) => {
        if (depth !== 0)
            return true;
        const up = token.toUpperCase();
        if (up === "TOP" || up === "OFFSET" || up === "FOR")
            hasTopOrOffsetOrFor = true;
        if (up === "ORDER") {
            prevOrderStart = start;
            return true;
        }
        if (prevOrderStart !== undefined && up === "BY") {
            orderPos = prevOrderStart;
        }
        prevOrderStart = undefined;
        return true;
    });
    if (hasTopOrOffsetOrFor || orderPos === undefined)
        return sql;
    return sql.slice(0, orderPos).trimEnd();
}
// ============================================================================
// 1. Load Vector File into Editor Session
// ============================================================================
function isReservedGeometryFieldName(name) {
    const lower = name.trim().toLowerCase();
    return lower === "geom" || lower === "geometry";
}
export async function resolveOracleDefaultSchema(adapter) {
    const configUser = adapter.config?.user;
    if (typeof configUser === "string" && configUser.trim()) {
        return configUser.trim().toUpperCase();
    }
    try {
        const res = await adapter.query(`SELECT SYS_CONTEXT('USERENV', 'CURRENT_SCHEMA') AS "schema" FROM DUAL`);
        const row = res.rows[0];
        const raw = row?.schema ?? row?.SCHEMA ?? (row ? Object.values(row)[0] : undefined);
        if (typeof raw === "string" && raw.trim()) {
            return raw.trim().toUpperCase();
        }
    }
    catch {
        // Fall back to environment or SYSTEM if CURRENT_SCHEMA query is unavailable.
    }
    const envUser = process.env.DBSTUDIO_ORACLE_USER?.trim() || process.env.ORACLE_USER?.trim();
    if (envUser)
        return envUser.toUpperCase();
    return "SYSTEM";
}
export async function editLoadFile(gis, file, options = {}) {
    if (!file.trim())
        throw new Error("矢量文件路径不能为空。");
    const dataset = await gis.inspect(file, { sourceEncoding: options.sourceEncoding });
    if (!dataset.layers.length) {
        throw new Error(`矢量文件 '${file}' 中未检测到有效图层。`);
    }
    const layer = options.sourceLayer
        ? dataset.layers.find((l) => l.name === options.sourceLayer)
        : dataset.layers[0];
    if (!layer) {
        throw new Error(`矢量文件 '${file}' 中未找到图层 '${options.sourceLayer}'。`);
    }
    const geometryType = normalizeEditGeometryType(layer.baseGeometryType ?? layer.geometryType);
    const limit = defaultWebEditLimit(geometryType, options.limit);
    const tempDir = await mkdtemp(path.join(tmpdir(), "dbstudio-gis-edit-load-"));
    const stagedGeoJson = path.join(tempDir, "layer.geojson");
    try {
        await gis.convert(file, stagedGeoJson, {
            sourceLayer: layer.name,
            sourceEncoding: options.sourceEncoding,
            acceptGarbledText: options.acceptGarbledText,
            targetLayerName: layer.name,
        });
        const rawText = await readFile(stagedGeoJson, "utf8");
        const parsed = JSON.parse(rawText);
        const rawFeatures = Array.isArray(parsed.features) ? parsed.features : [];
        const truncated = rawFeatures.length > limit;
        const omittedRows = truncated ? rawFeatures.length - limit : 0;
        const slice = truncated ? rawFeatures.slice(0, limit) : rawFeatures;
        const fields = layer.fields
            .filter((f) => !isReservedGeometryFieldName(f.name))
            .map((f) => ({
            name: f.name,
            dataType: mapOgrFieldType(f.type),
            nullable: f.nullable !== false,
            ...(f.width && f.width > 0 ? { width: f.width } : {}),
        }));
        const features = slice.map((feat, idx) => {
            const fidVal = typeof feat.id === "number" && Number.isSafeInteger(feat.id) ? feat.id : null;
            const geom = normalizeGeoJsonGeometry(feat.geometry);
            const props = {};
            const srcProps = feat.properties ?? {};
            for (const f of fields) {
                props[f.name] = Object.hasOwn(srcProps, f.name) ? srcProps[f.name] : null;
            }
            for (const [k, v] of Object.entries(srcProps)) {
                if (!isReservedGeometryFieldName(k) && !Object.hasOwn(props, k))
                    props[k] = v;
            }
            return {
                clientId: `feat_${idx + 1}`,
                fid: fidVal,
                geometry: geom,
                properties: props,
            };
        });
        const warnings = [...(dataset.warnings ?? [])];
        if (truncated) {
            warnings.push(`图层 '${layer.name}' 要素数超过 Web 端编辑上限 ${limit}，已截断省略 ${omittedRows} 个要素。`);
        }
        return {
            sourceKind: "vector_file",
            name: layer.name,
            geometryType: features.length > 0 ? inferGeometryTypeFromFeatures(features, geometryType) : geometryType,
            crs: layer.crs ?? "EPSG:4326",
            srid: parseSridFromCrs(layer.crs),
            fields,
            features,
            primaryKeys: [],
            driver: dataset.driver,
            encoding: dataset.encoding?.declaredEncoding ?? dataset.encoding?.detectedEncoding ?? undefined,
            truncated,
            omittedRows,
            warnings,
        };
    }
    finally {
        await rm(tempDir, { recursive: true, force: true }).catch(() => undefined);
    }
}
// ============================================================================
// 2. Load Database Table / Query into Editor Session
// ============================================================================
async function detectAutoGeneratedColumns(adapter, engine, schema, table, columns) {
    const auto = new Set();
    try {
        if (isPgFamily(engine)) {
            const res = await adapter.query(`SELECT a.attname AS name
         FROM pg_attribute a
         JOIN pg_class c ON c.oid = a.attrelid
         JOIN pg_namespace n ON n.oid = c.relnamespace
         LEFT JOIN pg_attrdef d ON d.adrelid = a.attrelid AND d.adnum = a.attnum
         WHERE n.nspname = $1 AND c.relname = $2 AND a.attnum > 0 AND NOT a.attisdropped
           AND (a.attidentity IN ('a', 'd') OR COALESCE(pg_get_expr(d.adbin, d.adrelid), '') ILIKE 'nextval(%')`, [schema, table]);
            for (const r of res.rows)
                auto.add(String(r.name));
        }
        else if (engine === "sqlite") {
            const pkCols = columns.filter((c) => c.primaryKey);
            if (pkCols.length === 1 && /^INTEGER$/i.test(pkCols[0].dataType.trim())) {
                auto.add(pkCols[0].name);
            }
        }
        else if (engine === "mysql" || engine === "mariadb") {
            const res = await adapter.query(`SELECT COLUMN_NAME AS name FROM information_schema.COLUMNS
         WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ? AND EXTRA LIKE '%auto_increment%'`, [schema, table]);
            for (const r of res.rows)
                auto.add(String(r.name));
        }
        else if (engine === "sqlserver") {
            const res = await adapter.query(`SELECT c.name AS name FROM sys.columns c
         JOIN sys.tables t ON c.object_id = t.object_id
         JOIN sys.schemas s ON t.schema_id = s.schema_id
         WHERE s.name = @p1 AND t.name = @p2 AND c.is_identity = 1`, [schema, table]);
            for (const r of res.rows)
                auto.add(String(r.name));
        }
        else if (engine === "oracle") {
            for (const c of columns) {
                if (c.defaultValue && /\.NEXTVAL\b/i.test(c.defaultValue))
                    auto.add(c.name);
            }
            const res = await adapter.query(`SELECT column_name AS "name" FROM all_tab_identity_cols WHERE owner = :1 AND table_name = :2`, [schema.toUpperCase(), table.toUpperCase()]);
            for (const r of res.rows)
                auto.add(String(r.name));
        }
    }
    catch {
        // Fallback to defaultValue heuristics
        for (const c of columns) {
            if (c.defaultValue && /(?:nextval|autoincrement|auto_increment|identity|\.nextval)/i.test(c.defaultValue)) {
                auto.add(c.name);
            }
        }
    }
    return auto;
}
async function detectMySqlAxisOrder(adapter, engine) {
    if (engine !== "mysql")
        return false;
    try {
        const res = await adapter.query("SELECT VERSION() AS v");
        const ver = String(res.rows[0]?.v ?? "");
        if (/mariadb/i.test(ver))
            return false;
        const major = Number.parseInt(ver.split(".")[0] ?? "0", 10);
        return Number.isFinite(major) && major >= 8;
    }
    catch {
        return false;
    }
}
export async function editLoadDbTable(adapter, rawEngine, input) {
    const engine = assertSupportedSpatialEngine(rawEngine);
    const schema = input.schema?.trim()
        || (engine === "sqlite"
            ? "main"
            : engine === "sqlserver"
                ? "dbo"
                : isPgFamily(engine)
                    ? "public"
                    : engine === "oracle"
                        ? await resolveOracleDefaultSchema(adapter)
                        : "");
    const table = input.table.trim();
    if (!table)
        throw new Error("表名不能为空。");
    const tableInfo = await adapter.findTable(table, schema || undefined);
    if (!tableInfo) {
        throw new Error(`未找到表 '${schema ? `${schema}.${table}` : table}'。`);
    }
    const resolvedSchema = tableInfo.schema?.trim() || schema;
    const resolvedTable = tableInfo.name?.trim() || table;
    const columns = (await adapter.getTableColumns(resolvedTable, resolvedSchema || undefined))
        .sort((a, b) => a.ordinalPosition - b.ordinalPosition);
    if (columns.length === 0)
        throw new Error(`表 '${resolvedTable}' 未读取到任何字段。`);
    let availableGeomCols = [];
    if (isPgFamily(engine)) {
        availableGeomCols = columns.filter((c) => /^(?:geometry|geography)$/i.test(c.dataType.trim())).map((c) => c.name);
    }
    else if (engine === "mysql" || engine === "mariadb") {
        availableGeomCols = columns.filter((c) => /^(?:geometry|point|linestring|polygon|multipoint|multilinestring|multipolygon|geometrycollection|geomcollection)$/i.test(c.dataType.trim())).map((c) => c.name);
    }
    else if (engine === "sqlserver") {
        availableGeomCols = columns.filter((c) => /^(?:geometry|geography)$/i.test(c.dataType.trim())).map((c) => c.name);
    }
    else if (engine === "oracle") {
        availableGeomCols = columns.filter((c) => /^(?:MDSYS\.)?SDO_GEOMETRY$/i.test(c.dataType.trim())).map((c) => c.name);
    }
    else if (engine === "sqlite") {
        try {
            const gpkgCols = await adapter.query("SELECT column_name FROM gpkg_geometry_columns WHERE lower(table_name) = lower(?)", [resolvedTable]);
            availableGeomCols = gpkgCols.rows.map((r) => String(r.column_name));
        }
        catch { /* ignore */ }
        if (availableGeomCols.length === 0) {
            try {
                const spCols = await adapter.query("SELECT f_geometry_column FROM geometry_columns WHERE lower(f_table_name) = lower(?)", [resolvedTable]);
                availableGeomCols = spCols.rows.map((r) => String(r.f_geometry_column));
            }
            catch { /* ignore */ }
        }
        if (availableGeomCols.length === 0) {
            availableGeomCols = columns
                .filter((c) => /(?:geom|point|line|poly|blob)/i.test(c.dataType) || /^(?:geom|geometry|wkb_geometry|the_geom|shape)$/i.test(c.name))
                .map((c) => c.name);
        }
    }
    if (availableGeomCols.length === 0) {
        throw new Error(`表 '${resolvedTable}' 未检测到空间几何列。`);
    }
    const geomCol = input.geometryColumn
        ? (columns.find((c) => c.name.toLowerCase() === input.geometryColumn.toLowerCase())?.name
            ?? (() => { throw new Error(`表 '${resolvedTable}' 中不存在几何列 '${input.geometryColumn}'。`); })())
        : availableGeomCols[0];
    const geomColDef = columns.find((c) => c.name === geomCol);
    const spatialType = geomColDef.dataType.trim().toLowerCase() === "geography" ? "geography" : "geometry";
    const autoCols = await detectAutoGeneratedColumns(adapter, engine, resolvedSchema, resolvedTable, columns);
    const primaryKeys = columns.filter((c) => c.primaryKey).map((c) => c.name);
    const fields = columns
        .filter((c) => c.name !== geomCol)
        .map((c) => {
        const dataType = mapDbTypeToEditFieldType(c.dataType);
        const cleanDefault = sanitizeColumnDefault(c.defaultValue, dataType);
        return {
            name: c.name,
            dataType,
            nullable: c.nullable,
            ...(cleanDefault !== undefined ? { defaultValue: cleanDefault } : {}),
            primaryKey: c.primaryKey,
            autoGenerated: autoCols.has(c.name),
        };
    });
    // Determine declared geometry type from catalog if available so we cap Polygon/Line at 10,000 and Point at 100,000.
    let declaredGeomType;
    if (engine === "mysql" || engine === "mariadb") {
        if (!/^geometry$/i.test(geomColDef.dataType.trim()))
            declaredGeomType = geomColDef.dataType;
    }
    else if (engine === "sqlite") {
        try {
            const gpkgType = await adapter.query("SELECT geometry_type_name FROM gpkg_geometry_columns WHERE lower(table_name) = lower(?) AND lower(column_name) = lower(?) LIMIT 1", [resolvedTable, geomCol]);
            if (gpkgType.rows[0]?.geometry_type_name)
                declaredGeomType = String(gpkgType.rows[0].geometry_type_name);
        }
        catch { /* ignore */ }
        if (!declaredGeomType) {
            try {
                const spType = await adapter.query("SELECT geometry_type FROM geometry_columns WHERE lower(f_table_name) = lower(?) AND lower(f_geometry_column) = lower(?) LIMIT 1", [resolvedTable, geomCol]);
                const code = Number(spType.rows[0]?.geometry_type);
                if (code === 1 || code === 4)
                    declaredGeomType = "Point";
                else if (code === 2 || code === 3 || code === 5 || code === 6)
                    declaredGeomType = "Polygon";
            }
            catch { /* ignore */ }
        }
    }
    else if (isPgFamily(engine)) {
        try {
            const pgType = await adapter.query("SELECT type FROM geometry_columns WHERE f_table_schema = $1 AND f_table_name = $2 AND f_geometry_column = $3 LIMIT 1", [resolvedSchema, resolvedTable, geomCol]);
            if (pgType.rows[0]?.type && !/^geometry$/i.test(String(pgType.rows[0].type))) {
                declaredGeomType = String(pgType.rows[0].type);
            }
        }
        catch { /* ignore */ }
    }
    const fetchCap = input.limit !== undefined
        ? defaultWebEditLimit(declaredGeomType ?? "Polygon", input.limit)
        : declaredGeomType
            ? defaultWebEditLimit(declaredGeomType)
            : 100_000;
    const attrCols = fields.map((f) => f.name);
    const qualified = resolvedSchema && engine !== "sqlite"
        ? `${quoteIdentifier(engine, resolvedSchema)}.${quoteIdentifier(engine, resolvedTable)}`
        : quoteIdentifier(engine, resolvedTable);
    const axisOrder = engine === "mysql" ? await detectMySqlAxisOrder(adapter, engine) : false;
    const wkbAlias = "__dbstudio_geom_wkb";
    const sridAlias = "__dbstudio_geom_srid";
    const gtypeAlias = "__dbstudio_geom_gtype";
    const verticesAlias = "__dbstudio_geom_vertices";
    let selectSql;
    if (engine === "sqlite") {
        const qCols = [...attrCols, geomCol].map((c) => quoteIdentifier(engine, c)).join(", ");
        selectSql = `SELECT ${qCols} FROM ${qualified} LIMIT ${fetchCap + 1}`;
    }
    else if (isPgFamily(engine)) {
        const qCols = attrCols.map((c) => quoteIdentifier(engine, c));
        const gExpr = spatialType === "geography"
            ? `${quoteIdentifier(engine, geomCol)}::geometry`
            : quoteIdentifier(engine, geomCol);
        qCols.push(`encode(ST_AsBinary(${gExpr}), 'hex') AS ${quoteIdentifier(engine, wkbAlias)}`);
        qCols.push(`ST_SRID(${gExpr})::int AS ${quoteIdentifier(engine, sridAlias)}`);
        selectSql = `SELECT ${qCols.join(", ")} FROM ${qualified} LIMIT ${fetchCap + 1}`;
    }
    else if (engine === "mysql" || engine === "mariadb") {
        const qCols = attrCols.map((c) => quoteIdentifier(engine, c));
        const qG = quoteIdentifier(engine, geomCol);
        const wkbExpr = axisOrder ? `HEX(ST_AsWKB(${qG}, 'axis-order=long-lat'))` : `HEX(ST_AsWKB(${qG}))`;
        qCols.push(`${wkbExpr} AS ${quoteIdentifier(engine, wkbAlias)}`);
        qCols.push(`ST_SRID(${qG}) AS ${quoteIdentifier(engine, sridAlias)}`);
        selectSql = `SELECT ${qCols.join(", ")} FROM ${qualified} LIMIT ${fetchCap + 1}`;
    }
    else if (engine === "sqlserver") {
        const qCols = attrCols.map((c) => quoteIdentifier(engine, c));
        const qG = quoteIdentifier(engine, geomCol);
        qCols.push(`CONVERT(varchar(max), ${qG}.STAsBinary(), 2) AS ${quoteIdentifier(engine, wkbAlias)}`);
        qCols.push(`${qG}.STSrid AS ${quoteIdentifier(engine, sridAlias)}`);
        selectSql = `SELECT TOP (${fetchCap + 1}) ${qCols.join(", ")} FROM ${qualified}`;
    }
    else {
        // Oracle
        const alias = "dbstudio_src";
        const qCols = attrCols.map((c) => `${alias}.${quoteIdentifier(engine, c)}`);
        const srcG = `${alias}.${quoteIdentifier(engine, geomCol)}`;
        qCols.push(`CASE WHEN ${srcG} IS NULL THEN NULL `
            + `WHEN TRUNC(${srcG}.SDO_GTYPE / 1000) = 2 THEN MDSYS.SDO_UTIL.TO_WKBGEOMETRY(${srcG}) `
            + `ELSE MDSYS.SDO_UTIL.TO_WKBGEOMETRY(MDSYS.SDO_CS.MAKE_2D(${srcG})) END AS ${quoteIdentifier(engine, wkbAlias)}`);
        qCols.push(`CASE WHEN ${srcG} IS NULL THEN NULL ELSE ${srcG}.SDO_SRID END AS ${quoteIdentifier(engine, sridAlias)}`);
        qCols.push(`CASE WHEN ${srcG} IS NULL THEN NULL ELSE ${srcG}.SDO_GTYPE END AS ${quoteIdentifier(engine, gtypeAlias)}`);
        qCols.push(`CASE WHEN ${srcG} IS NULL OR TRUNC(${srcG}.SDO_GTYPE / 1000) = 2 THEN NULL ELSE `
            + `(SELECT JSON_ARRAYAGG(JSON_OBJECT('x' VALUE vertex.x, 'y' VALUE vertex.y, 'z' VALUE vertex.z, 'w' VALUE vertex.w) `
            + `ORDER BY vertex.id RETURNING CLOB) FROM TABLE(MDSYS.SDO_UTIL.GETVERTICES(${srcG})) vertex) END AS ${quoteIdentifier(engine, verticesAlias)}`);
        selectSql = `SELECT ${qCols.join(", ")} FROM ${qualified} ${alias} WHERE ROWNUM <= ${fetchCap + 1}`;
    }
    const queryOptions = engine === "oracle" ? { materializeLobs: true } : undefined;
    const res = await adapter.query(selectSql, [], queryOptions);
    if (engine === "oracle") {
        await materializeOracleRowLobs(res.rows);
    }
    let detectedSrid = null;
    const decodedRows = [];
    for (const row of res.rows) {
        const props = {};
        for (const col of attrCols) {
            props[col] = sanitizeJsonProp(row[col]);
        }
        let decoded = null;
        if (engine === "sqlite") {
            decoded = decodeSpatialCell(row[geomCol]);
        }
        else if (engine === "oracle") {
            const projected = decodeOracleProjectedGeometry(row, wkbAlias, sridAlias, gtypeAlias, verticesAlias);
            decoded = projected.decoded;
            if (detectedSrid === null && projected.rowSrid && projected.rowSrid > 0)
                detectedSrid = projected.rowSrid;
        }
        else {
            decoded = decodeSpatialCell(row[wkbAlias]);
            const rowSrid = row[sridAlias] != null ? Number(row[sridAlias]) : null;
            if (detectedSrid === null && rowSrid && rowSrid > 0)
                detectedSrid = rowSrid;
        }
        if (detectedSrid === null && decoded?.srid && decoded.srid > 0) {
            detectedSrid = decoded.srid;
        }
        decodedRows.push({ props, geometry: decoded?.geometry ?? null });
    }
    const firstGeomType = decodedRows.find((r) => r.geometry?.type)?.geometry?.type;
    const effectiveGeomType = normalizeEditGeometryType(declaredGeomType ?? firstGeomType ?? "Point");
    const limit = defaultWebEditLimit(effectiveGeomType, input.limit);
    const truncated = res.rows.length > limit;
    let omittedRows = 0;
    if (truncated) {
        const cntRes = await adapter.query(`SELECT COUNT(*) AS total FROM ${qualified}`, [], queryOptions);
        const total = Number(cntRes.rows[0]?.total ?? cntRes.rows[0]?.TOTAL ?? res.rows.length);
        omittedRows = Math.max(1, total - limit);
    }
    const slice = truncated ? decodedRows.slice(0, limit) : decodedRows;
    const features = slice.map((item, idx) => {
        let pkValues;
        if (primaryKeys.length > 0) {
            pkValues = {};
            for (const pk of primaryKeys)
                pkValues[pk] = item.props[pk];
        }
        return {
            clientId: `feat_${idx + 1}`,
            ...(pkValues ? { primaryKeyValues: pkValues } : {}),
            geometry: item.geometry,
            properties: item.props,
        };
    });
    const srid = detectedSrid ?? 4326;
    const warnings = [];
    if (truncated) {
        warnings.push(`表 '${resolvedTable}' 记录数超过 Web 端编辑上限 ${limit}，已截断省略 ${omittedRows} 行。`);
    }
    return {
        sourceKind: "database_table",
        name: resolvedTable,
        geometryType: inferGeometryTypeFromFeatures(features, effectiveGeomType),
        crs: srid > 0 ? `EPSG:${srid}` : "EPSG:4326",
        srid,
        fields,
        features,
        primaryKeys,
        geometryColumn: geomCol,
        availableGeometryColumns: availableGeomCols,
        spatialType,
        schema: resolvedSchema,
        table: resolvedTable,
        truncated,
        omittedRows,
        warnings,
    };
}
export async function editLoadDbQuery(adapter, rawEngine, input) {
    const engine = assertSupportedSpatialEngine(rawEngine);
    const cleanedSql = validateReadonlySpatialQuery(input.sql);
    const parameters = Array.isArray(input.parameters) ? input.parameters : [];
    const limit = defaultWebEditLimit("Polygon", input.limit);
    const subquery = engine === "sqlserver"
        ? stripSqlServerTopLevelOrderBy(cleanedSql)
        : cleanedSql;
    let wrappedSql;
    if (engine === "sqlserver") {
        wrappedSql = `SELECT TOP (${limit + 1}) * FROM (${subquery}) AS _dbstudio_src`;
    }
    else if (engine === "oracle") {
        wrappedSql = `SELECT * FROM (${subquery}) WHERE ROWNUM <= ${limit + 1}`;
    }
    else {
        wrappedSql = `SELECT * FROM (${subquery}) AS _dbstudio_src LIMIT ${limit + 1}`;
    }
    // Note: for SQL Server, if a query returns raw geometry/geography CLR bytes,
    // try sys.dm_exec_describe_first_result_set first so we project .STAsBinary() cleanly.
    const wkbAlias = "__dbstudio_geom_wkb";
    const sridAlias = "__dbstudio_geom_srid";
    let sqlServerTypedGeomCols = [];
    let sqlServerAllCols = [];
    if (engine === "sqlserver" && parameters.length === 0) {
        try {
            const desc = await adapter.query("SELECT name, system_type_name FROM sys.dm_exec_describe_first_result_set(@p1, NULL, 0) ORDER BY column_ordinal", [subquery]);
            for (const r of desc.rows) {
                const name = String(r.name ?? "");
                const st = String(r.system_type_name ?? "").toLowerCase();
                if (name)
                    sqlServerAllCols.push(name);
                if (st.includes("geometry"))
                    sqlServerTypedGeomCols.push({ name, spatialType: "geometry" });
                else if (st.includes("geography"))
                    sqlServerTypedGeomCols.push({ name, spatialType: "geography" });
            }
        }
        catch { /* fallback to direct query */ }
    }
    if (engine === "sqlserver" && sqlServerTypedGeomCols.length > 0) {
        const geomCol = input.geometryColumn
            ? (sqlServerAllCols.find((c) => c.toLowerCase() === input.geometryColumn.toLowerCase())
                ?? (() => { throw new Error(`查询结果中不存在几何列 '${input.geometryColumn}'。`); })())
            : sqlServerTypedGeomCols[0].name;
        const spatialType = sqlServerTypedGeomCols.find((g) => g.name === geomCol)?.spatialType ?? "geometry";
        const attrCols = sqlServerAllCols.filter((c) => c !== geomCol);
        const exprs = attrCols.map((c) => `_dbstudio_src.${quoteIdentifier(engine, c)}`);
        const gRef = `_dbstudio_src.${quoteIdentifier(engine, geomCol)}`;
        exprs.push(`CONVERT(varchar(max), ${gRef}.STAsBinary(), 2) AS ${quoteIdentifier(engine, wkbAlias)}`);
        exprs.push(`${gRef}.STSrid AS ${quoteIdentifier(engine, sridAlias)}`);
        const projSql = `SELECT TOP (${limit + 1}) ${exprs.join(", ")} FROM (${subquery}) AS _dbstudio_src`;
        const res = await adapter.query(projSql, []);
        const truncated = res.rows.length > limit;
        let omittedRows = 0;
        if (truncated) {
            const cnt = await adapter.query(`SELECT COUNT_BIG(*) AS total FROM (${subquery}) AS _dbstudio_src`, []);
            omittedRows = Math.max(1, Number(cnt.rows[0]?.total ?? res.rows.length) - limit);
        }
        const slice = truncated ? res.rows.slice(0, limit) : res.rows;
        let detectedSrid = null;
        const propRows = [];
        const features = slice.map((row, idx) => {
            const props = {};
            for (const col of attrCols)
                props[col] = sanitizeJsonProp(row[col]);
            propRows.push(props);
            const dec = decodeSpatialCell(row[wkbAlias]);
            const rowSrid = row[sridAlias] != null ? Number(row[sridAlias]) : null;
            if (detectedSrid === null && rowSrid && rowSrid > 0)
                detectedSrid = rowSrid;
            return {
                clientId: `feat_${idx + 1}`,
                geometry: dec?.geometry ?? null,
                properties: props,
            };
        });
        const fields = inferEditFieldsFromRows(sqlServerAllCols, geomCol, propRows);
        const srid = detectedSrid ?? 4326;
        return {
            sourceKind: "database_query",
            name: "query_result",
            geometryType: inferGeometryTypeFromFeatures(features, "Point"),
            crs: `EPSG:${srid}`,
            srid,
            fields,
            features,
            primaryKeys: [],
            geometryColumn: geomCol,
            availableGeometryColumns: sqlServerTypedGeomCols.map((g) => g.name),
            spatialType,
            sql: cleanedSql,
            truncated,
            omittedRows,
            warnings: truncated ? [`查询结果超过 Web 端编辑上限 ${limit}，已截断省略 ${omittedRows} 行。`] : [],
        };
    }
    const queryOptions = engine === "oracle" ? { materializeLobs: true } : undefined;
    const gtypeAlias = "__dbstudio_geom_gtype";
    const verticesAlias = "__dbstudio_geom_vertices";
    if (engine === "oracle") {
        let probe;
        try {
            probe = await adapter.query(`SELECT * FROM (${subquery}) WHERE ROWNUM <= 0`, parameters, queryOptions);
        }
        catch {
            // Fall back to direct query if metadata probe is unsupported
        }
        if (probe && probe.columns.length > 0) {
            const sdoCols = (probe.columnMetadata ?? [])
                .filter((c) => /SDO_GEOMETRY|OBJECT/i.test(String(c.dataType ?? "")))
                .map((c) => c.name);
            const requestedCol = input.geometryColumn
                ? (probe.columns.find((c) => c.toLowerCase() === input.geometryColumn.toLowerCase())
                    ?? (() => { throw new Error(`查询结果中不存在几何列 '${input.geometryColumn}'。`); })())
                : undefined;
            const useSdoProjection = sdoCols.length > 0
                && (!requestedCol || sdoCols.some((c) => c.toLowerCase() === requestedCol.toLowerCase()));
            if (useSdoProjection) {
                const geomCol = requestedCol
                    ? sdoCols.find((c) => c.toLowerCase() === requestedCol.toLowerCase())
                    : sdoCols[0];
                const attrCols = probe.columns.filter((c) => c !== geomCol);
                const alias = "dbstudio_src";
                const exprs = attrCols.map((c) => `${alias}.${quoteIdentifier(engine, c)}`);
                const srcG = `${alias}.${quoteIdentifier(engine, geomCol)}`;
                exprs.push(`CASE WHEN ${srcG} IS NULL THEN NULL `
                    + `WHEN TRUNC(${srcG}.SDO_GTYPE / 1000) = 2 THEN MDSYS.SDO_UTIL.TO_WKBGEOMETRY(${srcG}) `
                    + `ELSE MDSYS.SDO_UTIL.TO_WKBGEOMETRY(MDSYS.SDO_CS.MAKE_2D(${srcG})) END AS ${quoteIdentifier(engine, wkbAlias)}`);
                exprs.push(`CASE WHEN ${srcG} IS NULL THEN NULL ELSE ${srcG}.SDO_SRID END AS ${quoteIdentifier(engine, sridAlias)}`);
                exprs.push(`CASE WHEN ${srcG} IS NULL THEN NULL ELSE ${srcG}.SDO_GTYPE END AS ${quoteIdentifier(engine, gtypeAlias)}`);
                exprs.push(`CASE WHEN ${srcG} IS NULL OR TRUNC(${srcG}.SDO_GTYPE / 1000) = 2 THEN NULL ELSE `
                    + `(SELECT JSON_ARRAYAGG(JSON_OBJECT('x' VALUE vertex.x, 'y' VALUE vertex.y, 'z' VALUE vertex.z, 'w' VALUE vertex.w) `
                    + `ORDER BY vertex.id RETURNING CLOB) FROM TABLE(MDSYS.SDO_UTIL.GETVERTICES(${srcG})) vertex) END AS ${quoteIdentifier(engine, verticesAlias)}`);
                const projSql = `SELECT ${exprs.join(", ")} FROM (${subquery}) ${alias} WHERE ROWNUM <= ${limit + 1}`;
                const res = await adapter.query(projSql, parameters, queryOptions);
                await materializeOracleRowLobs(res.rows);
                const truncated = res.rows.length > limit;
                let omittedRows = 0;
                if (truncated) {
                    try {
                        const cnt = await adapter.query(`SELECT COUNT(*) AS total FROM (${subquery})`, parameters, queryOptions);
                        const total = Number(cnt.rows[0]?.total ?? cnt.rows[0]?.TOTAL ?? res.rows.length);
                        omittedRows = Math.max(1, total - limit);
                    }
                    catch {
                        omittedRows = 1;
                    }
                }
                const slice = truncated ? res.rows.slice(0, limit) : res.rows;
                let detectedSrid = null;
                const propRows = [];
                const features = slice.map((row, idx) => {
                    const props = {};
                    for (const col of attrCols)
                        props[col] = sanitizeJsonProp(row[col]);
                    propRows.push(props);
                    const { decoded, rowSrid } = decodeOracleProjectedGeometry(row, wkbAlias, sridAlias, gtypeAlias, verticesAlias);
                    if (detectedSrid === null && rowSrid && rowSrid > 0)
                        detectedSrid = rowSrid;
                    if (detectedSrid === null && decoded?.srid && decoded.srid > 0)
                        detectedSrid = decoded.srid;
                    return {
                        clientId: `feat_${idx + 1}`,
                        geometry: decoded?.geometry ?? null,
                        properties: props,
                    };
                });
                const fields = inferEditFieldsFromRows(probe.columns, geomCol, propRows);
                const srid = detectedSrid ?? 4326;
                return {
                    sourceKind: "database_query",
                    name: "query_result",
                    geometryType: inferGeometryTypeFromFeatures(features, "Point"),
                    crs: `EPSG:${srid}`,
                    srid,
                    fields,
                    features,
                    primaryKeys: [],
                    geometryColumn: geomCol,
                    availableGeometryColumns: sdoCols,
                    spatialType: "geometry",
                    sql: cleanedSql,
                    truncated,
                    omittedRows,
                    warnings: truncated ? [`查询结果超过 Web 端编辑上限 ${limit}，已截断省略 ${omittedRows} 行。`] : [],
                };
            }
        }
    }
    const res = await adapter.query(wrappedSql, parameters, queryOptions);
    if (res.columns.length === 0)
        throw new Error("SQL 查询未返回任何列。");
    if (engine === "oracle") {
        await materializeOracleRowLobs(res.rows);
    }
    const truncated = res.rows.length > limit;
    let omittedRows = 0;
    if (truncated) {
        try {
            const countWrapper = engine === "oracle"
                ? `SELECT COUNT(*) AS total FROM (${subquery})`
                : `SELECT COUNT(*) AS total FROM (${subquery}) AS _dbstudio_src`;
            const cnt = await adapter.query(countWrapper, parameters, queryOptions);
            const total = Number(cnt.rows[0]?.total ?? cnt.rows[0]?.TOTAL ?? res.rows.length);
            omittedRows = Math.max(1, total - limit);
        }
        catch {
            omittedRows = 1;
        }
    }
    const slice = truncated ? res.rows.slice(0, limit) : res.rows;
    const geomHits = new Map();
    for (const col of res.columns)
        geomHits.set(col, 0);
    const decodedPerRow = [];
    for (const row of slice) {
        const rowDec = {};
        for (const col of res.columns) {
            const dec = decodeSpatialCell(row[col]);
            if (dec)
                geomHits.set(col, (geomHits.get(col) ?? 0) + 1);
            rowDec[col] = dec;
        }
        decodedPerRow.push(rowDec);
    }
    const requestedGeomCol = input.geometryColumn
        ? (res.columns.find((c) => c.toLowerCase() === input.geometryColumn.toLowerCase())
            ?? (() => { throw new Error(`查询结果中不存在几何列 '${input.geometryColumn}'。`); })())
        : undefined;
    let availableGeomCols = res.columns.filter((col) => (geomHits.get(col) ?? 0) > 0);
    if (availableGeomCols.length === 0) {
        availableGeomCols = res.columns.filter((col) => /^(?:geom|geometry|wkb_geometry|the_geom|shape)$/i.test(col) || col.toLowerCase().includes("geom"));
    }
    if (availableGeomCols.length === 0 && requestedGeomCol) {
        availableGeomCols = [requestedGeomCol];
    }
    if (availableGeomCols.length === 0) {
        throw new Error("SQL 查询结果中未检测到有效的空间几何列。");
    }
    const geomCol = requestedGeomCol ?? availableGeomCols[0];
    let detectedSrid = null;
    const propRows = [];
    const features = slice.map((row, idx) => {
        const props = {};
        for (const col of res.columns) {
            if (col === geomCol)
                continue;
            props[col] = sanitizeJsonProp(row[col]);
        }
        propRows.push(props);
        const dec = decodedPerRow[idx]?.[geomCol] ?? null;
        if (detectedSrid === null && dec?.srid && dec.srid > 0)
            detectedSrid = dec.srid;
        return {
            clientId: `feat_${idx + 1}`,
            geometry: dec?.geometry ?? null,
            properties: props,
        };
    });
    const fields = inferEditFieldsFromRows(res.columns, geomCol, propRows);
    const srid = detectedSrid ?? 4326;
    return {
        sourceKind: "database_query",
        name: "query_result",
        geometryType: inferGeometryTypeFromFeatures(features, "Point"),
        crs: `EPSG:${srid}`,
        srid,
        fields,
        features,
        primaryKeys: [],
        geometryColumn: geomCol,
        availableGeometryColumns: availableGeomCols,
        spatialType: "geometry",
        sql: cleanedSql,
        truncated,
        omittedRows,
        warnings: truncated ? [`查询结果超过 Web 端编辑上限 ${limit}，已截断省略 ${omittedRows} 行。`] : [],
    };
}
// ============================================================================
// 3. Export Edited Layer to File via GdalService.convert
// ============================================================================
function validateLayerSchema(layer) {
    if (!layer.name.trim())
        throw new Error("图层名称不能为空。");
    const seen = new Set();
    for (const field of layer.fields) {
        const trimmed = field.name.trim();
        if (!trimmed)
            throw new Error("属性字段名不能为空。");
        const lower = trimmed.toLowerCase();
        if (lower === "geom" || lower === "geometry") {
            throw new Error(`属性字段名 '${field.name}' 与保留几何列冲突。`);
        }
        if (seen.has(lower))
            throw new Error(`属性字段名 '${field.name}' 重复。`);
        seen.add(lower);
    }
}
function coercePropertyForExport(value, field) {
    if (value === undefined || value === null)
        return null;
    switch (field.dataType) {
        case "integer":
        case "integer64": {
            if (typeof value === "number" && Number.isFinite(value))
                return Math.trunc(value);
            const parsed = Number.parseInt(String(value), 10);
            return Number.isFinite(parsed) ? parsed : null;
        }
        case "real": {
            if (typeof value === "number" && Number.isFinite(value))
                return value;
            const parsed = Number(value);
            return Number.isFinite(parsed) ? parsed : null;
        }
        case "boolean": {
            if (typeof value === "boolean")
                return value;
            const s = String(value).trim().toLowerCase();
            if (s === "true" || s === "1" || s === "yes")
                return true;
            if (s === "false" || s === "0" || s === "no")
                return false;
            return Boolean(value);
        }
        default:
            return typeof value === "string" ? value : String(value);
    }
}
async function stageEmptySchemaGeoPackage(gpkgPath, layer, srid) {
    const db = new SqliteAdapter({ path: gpkgPath });
    try {
        await db.query("PRAGMA application_id = 1196444487");
        await db.query("PRAGMA user_version = 10300");
        await db.query(`CREATE TABLE gpkg_spatial_ref_sys (
      srs_name TEXT NOT NULL, srs_id INTEGER NOT NULL PRIMARY KEY,
      organization TEXT NOT NULL, organization_coordsys_id INTEGER NOT NULL,
      definition TEXT NOT NULL, description TEXT
    )`);
        await db.query(`CREATE TABLE gpkg_contents (
      table_name TEXT NOT NULL PRIMARY KEY, data_type TEXT NOT NULL,
      identifier TEXT UNIQUE, description TEXT DEFAULT '',
      last_change DATETIME NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
      min_x DOUBLE, min_y DOUBLE, max_x DOUBLE, max_y DOUBLE,
      srs_id INTEGER, FOREIGN KEY (srs_id) REFERENCES gpkg_spatial_ref_sys (srs_id)
    )`);
        await db.query(`CREATE TABLE gpkg_geometry_columns (
      table_name TEXT NOT NULL, column_name TEXT NOT NULL,
      geometry_type_name TEXT NOT NULL, srs_id INTEGER NOT NULL,
      z TINYINT NOT NULL, m TINYINT NOT NULL,
      PRIMARY KEY (table_name, column_name),
      FOREIGN KEY (table_name) REFERENCES gpkg_contents (table_name),
      FOREIGN KEY (srs_id) REFERENCES gpkg_spatial_ref_sys (srs_id)
    )`);
        for (const row of [
            ["Undefined Cartesian SRS", -1, "NONE", -1, "undefined", "undefined"],
            ["Undefined geographic SRS", 0, "NONE", 0, "undefined", "undefined"],
            ["WGS 84 geodetic", 4326, "EPSG", 4326, "GEOGCS[\"WGS 84\",DATUM[\"WGS_1984\",SPHEROID[\"WGS 84\",6378137,298.257223563]],PRIMEM[\"Greenwich\",0],UNIT[\"degree\",0.0174532925199433]]", "WGS 84"],
            ["WGS 84 / Pseudo-Mercator", 3857, "EPSG", 3857, "PROJCS[\"WGS 84 / Pseudo-Mercator\",GEOGCS[\"WGS 84\",DATUM[\"WGS_1984\",SPHEROID[\"WGS 84\",6378137,298.257223563]],PRIMEM[\"Greenwich\",0],UNIT[\"degree\",0.0174532925199433]],PROJECTION[\"Mercator_1SP\"],PARAMETER[\"central_meridian\",0],PARAMETER[\"scale_factor\",1],PARAMETER[\"false_easting\",0],PARAMETER[\"false_northing\",0],UNIT[\"metre\",1]]", "Web Mercator"],
        ]) {
            await db.query("INSERT OR IGNORE INTO gpkg_spatial_ref_sys (srs_name, srs_id, organization, organization_coordsys_id, definition, description) VALUES (?, ?, ?, ?, ?, ?)", row);
        }
        if (srid > 0 && srid !== 4326 && srid !== 3857) {
            await db.query("INSERT OR IGNORE INTO gpkg_spatial_ref_sys (srs_name, srs_id, organization, organization_coordsys_id, definition, description) VALUES (?, ?, 'EPSG', ?, 'undefined', 'Custom SRS')", [`EPSG:${srid}`, srid, srid]);
        }
        const hasFid = layer.fields.some((f) => f.name.trim().toLowerCase() === "fid");
        const tableName = layer.name;
        const cols = [
            ...(!hasFid ? [`"fid" INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL`] : []),
            `"geom" BLOB`,
            ...layer.fields.map((f) => {
                const quoted = `"${f.name.replaceAll('"', '""')}"`;
                const sqlType = fieldTypeToSql("sqlite", f.dataType, f.width);
                if (f.name.trim().toLowerCase() === "fid" && sqlType === "INTEGER") {
                    return `${quoted} INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL`;
                }
                return `${quoted} ${sqlType}`;
            }),
        ];
        await db.query(`CREATE TABLE "${tableName.replaceAll('"', '""')}" (${cols.join(", ")})`);
        await db.query("INSERT INTO gpkg_contents (table_name, data_type, identifier, description, srs_id) VALUES (?, 'features', ?, '', ?)", [tableName, tableName, srid]);
        await db.query("INSERT INTO gpkg_geometry_columns (table_name, column_name, geometry_type_name, srs_id, z, m) VALUES (?, 'geom', ?, ?, 0, 0)", [tableName, layer.geometryType.toUpperCase(), srid]);
    }
    finally {
        await db.close();
    }
}
export async function editExportFile(gis, input) {
    validateLayerSchema(input.layer);
    if (!input.outputPath.trim())
        throw new Error("输出文件路径不能为空。");
    const tempDir = await mkdtemp(path.join(tmpdir(), "dbstudio-gis-edit-export-"));
    try {
        const effectiveSourceCrs = input.sourceCrs?.trim() || input.layer.crs?.trim() || "EPSG:4326";
        const srid = parseSridFromCrs(effectiveSourceCrs);
        const targetLayerName = input.targetLayerName?.trim() || input.layer.name;
        let stagedPath;
        if (input.layer.features.length === 0) {
            // Preserve 0-feature schema (geometry type, CRS & custom fields) across all OGR formats
            stagedPath = path.join(tempDir, "staged_empty.gpkg");
            await stageEmptySchemaGeoPackage(stagedPath, input.layer, srid);
        }
        else {
            stagedPath = path.join(tempDir, "staged.geojson");
            const features = input.layer.features.map((feat) => {
                const properties = {};
                for (const f of input.layer.fields) {
                    properties[f.name] = coercePropertyForExport(feat.properties[f.name], f);
                }
                return {
                    type: "Feature",
                    ...(feat.fid !== undefined && feat.fid !== null ? { id: feat.fid } : {}),
                    geometry: feat.geometry,
                    properties,
                };
            });
            const collection = {
                type: "FeatureCollection",
                name: input.layer.name,
                crs: {
                    type: "name",
                    properties: { name: effectiveSourceCrs },
                },
                features,
            };
            await writeFile(stagedPath, JSON.stringify(collection), "utf8");
        }
        const dataset = await gis.convert(stagedPath, input.outputPath, {
            sourceLayer: input.layer.name,
            targetLayerName,
            sourceCrs: effectiveSourceCrs,
            ...(input.targetCrs?.trim() ? { targetCrs: input.targetCrs.trim() } : {}),
            ...(input.targetEncoding?.trim() ? { targetEncoding: input.targetEncoding.trim() } : {}),
        });
        return { ok: true, dataset };
    }
    finally {
        await rm(tempDir, { recursive: true, force: true }).catch(() => undefined);
    }
}
// ============================================================================
// 4. Save Edited Layer as New Database Table
// ============================================================================
async function detectSqliteStorageKind(adapter, sqlitePath) {
    try {
        const meta = await adapter.query("SELECT name FROM sqlite_master WHERE type = 'table' AND name IN ('gpkg_geometry_columns', 'geometry_columns')");
        const names = new Set(meta.rows.map((r) => String(r.name).toLowerCase()));
        if (names.has("gpkg_geometry_columns"))
            return "geopackage";
        if (names.has("geometry_columns"))
            return "spatialite";
    }
    catch { /* ignore */ }
    return sqlitePath?.toLowerCase().endsWith(".gpkg") ? "geopackage" : "spatialite";
}
export async function editSaveDbNew(adapter, rawEngine, sqliteDatabasePath, input) {
    const engine = assertSupportedSpatialEngine(rawEngine);
    validateLayerSchema(input.layer);
    if (!adapter.executeTransactionStatements) {
        throw new Error(`数据库适配器 '${engine}' 未实现事务批执行接口。`);
    }
    const schema = input.schema?.trim()
        || (engine === "sqlite"
            ? "main"
            : engine === "sqlserver"
                ? "dbo"
                : isPgFamily(engine)
                    ? "public"
                    : engine === "oracle"
                        ? await resolveOracleDefaultSchema(adapter)
                        : "");
    const table = engine === "oracle" ? input.table.trim().toUpperCase() : input.table.trim();
    const oracleOwner = engine === "oracle" ? schema.toUpperCase() : schema;
    const geomCol = input.geometryColumn?.trim() || "geom";
    const srid = input.srid ?? parseSridFromCrs(input.layer.crs);
    if (!table)
        throw new Error("目标表名不能为空。");
    if (input.layer.fields.some((f) => f.name.toLowerCase() === geomCol.toLowerCase())) {
        throw new Error(`属性字段名不能与几何列 '${geomCol}' 冲突。`);
    }
    const existing = await adapter.findTable(table, oracleOwner || undefined);
    if (existing && !input.overwrite) {
        throw new Error(`目标表 '${oracleOwner ? `${oracleOwner}.${table}` : table}' 已存在；如需覆盖请勾选覆盖选项。`);
    }
    const qualified = oracleOwner && engine !== "sqlite"
        ? `${quoteIdentifier(engine, oracleOwner)}.${quoteIdentifier(engine, table)}`
        : quoteIdentifier(engine, table);
    const qGeom = quoteIdentifier(engine, geomCol);
    const hasPkOrFid = input.layer.fields.some((f) => f.primaryKey || f.name.toLowerCase() === "fid");
    const colDefs = [];
    if (!hasPkOrFid) {
        if (engine === "sqlite")
            colDefs.push(`"fid" INTEGER PRIMARY KEY AUTOINCREMENT`);
        else if (isPgFamily(engine))
            colDefs.push(`"fid" BIGSERIAL PRIMARY KEY`);
        else if (engine === "mysql" || engine === "mariadb")
            colDefs.push("`fid` BIGINT AUTO_INCREMENT PRIMARY KEY");
        else if (engine === "sqlserver")
            colDefs.push(`[fid] BIGINT IDENTITY(1,1) PRIMARY KEY`);
        else if (engine === "oracle")
            colDefs.push(`"FID" NUMBER(19) GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY`);
    }
    const pkFields = input.layer.fields.filter((f) => f.primaryKey);
    const singlePk = pkFields.length === 1;
    for (const f of input.layer.fields) {
        const q = quoteIdentifier(engine, f.name);
        const ty = f.primaryKey && (engine === "mysql" || engine === "mariadb") && f.dataType === "string" && !(f.width && f.width > 0)
            ? "VARCHAR(255)"
            : f.primaryKey && engine === "sqlserver" && f.dataType === "string" && !(f.width && f.width > 0)
                ? "NVARCHAR(255)"
                : fieldTypeToSql(engine, f.dataType, f.width);
        const pk = f.primaryKey && singlePk ? " PRIMARY KEY" : "";
        const nn = f.nullable && !(f.primaryKey && !singlePk) ? "" : " NOT NULL";
        colDefs.push(`${q} ${ty}${pk}${nn}`);
    }
    if (engine === "sqlite")
        colDefs.push(`${qGeom} BLOB`);
    else if (isPgFamily(engine))
        colDefs.push(`${qGeom} geometry(Geometry, ${srid})`);
    else if (engine === "mysql" || engine === "mariadb") {
        if (input.createSpatialIndex && engine === "mysql" && srid > 0)
            colDefs.push(`${qGeom} GEOMETRY NOT NULL SRID ${srid}`);
        else if (input.createSpatialIndex && engine === "mariadb")
            colDefs.push(`${qGeom} GEOMETRY REF_SYSTEM_ID=${srid} NOT NULL`);
        else
            colDefs.push(`${qGeom} GEOMETRY NULL`);
    }
    else if (engine === "sqlserver")
        colDefs.push(`${qGeom} geometry NULL`);
    else if (engine === "oracle")
        colDefs.push(`${qGeom} MDSYS.SDO_GEOMETRY`);
    if (pkFields.length > 1) {
        const pkCols = pkFields.map((f) => quoteIdentifier(engine, f.name)).join(", ");
        colDefs.push(`PRIMARY KEY (${pkCols})`);
    }
    const statements = [];
    const sqliteStorage = engine === "sqlite"
        ? await detectSqliteStorageKind(adapter, sqliteDatabasePath)
        : undefined;
    const axisOrder = engine === "mysql" ? await detectMySqlAxisOrder(adapter, engine) : false;
    if (existing && input.overwrite) {
        if (engine === "oracle") {
            statements.push({ sql: `DROP TABLE ${qualified} PURGE`, parameters: [] });
        }
        else {
            statements.push({ sql: `DROP TABLE IF EXISTS ${qualified}`, parameters: [] });
        }
    }
    if (engine === "sqlite") {
        if (sqliteStorage === "geopackage") {
            statements.push({
                sql: `CREATE TABLE IF NOT EXISTS gpkg_spatial_ref_sys (
          srs_name TEXT NOT NULL, srs_id INTEGER NOT NULL PRIMARY KEY,
          organization TEXT NOT NULL, organization_coordsys_id INTEGER NOT NULL,
          definition TEXT NOT NULL, description TEXT
        )`,
                parameters: [],
            });
            statements.push({
                sql: `CREATE TABLE IF NOT EXISTS gpkg_contents (
          table_name TEXT NOT NULL PRIMARY KEY, data_type TEXT NOT NULL,
          identifier TEXT UNIQUE, description TEXT DEFAULT '',
          last_change DATETIME NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
          min_x DOUBLE, min_y DOUBLE, max_x DOUBLE, max_y DOUBLE,
          srs_id INTEGER, FOREIGN KEY (srs_id) REFERENCES gpkg_spatial_ref_sys (srs_id)
        )`,
                parameters: [],
            });
            statements.push({
                sql: `CREATE TABLE IF NOT EXISTS gpkg_geometry_columns (
          table_name TEXT NOT NULL, column_name TEXT NOT NULL,
          geometry_type_name TEXT NOT NULL, srs_id INTEGER NOT NULL,
          z TINYINT NOT NULL, m TINYINT NOT NULL,
          PRIMARY KEY (table_name, column_name)
        )`,
                parameters: [],
            });
            statements.push({
                sql: "INSERT OR IGNORE INTO gpkg_spatial_ref_sys (srs_name, srs_id, organization, organization_coordsys_id, definition, description) VALUES (?, ?, ?, ?, ?, ?)",
                parameters: [`EPSG:${srid}`, srid, srid > 0 ? "EPSG" : "NONE", srid, "undefined", ""],
            });
            if (existing && input.overwrite) {
                statements.push({ sql: "DELETE FROM gpkg_geometry_columns WHERE lower(table_name) = lower(?)", parameters: [table] });
                statements.push({ sql: "DELETE FROM gpkg_contents WHERE lower(table_name) = lower(?)", parameters: [table] });
            }
        }
        else {
            statements.push({
                sql: `CREATE TABLE IF NOT EXISTS spatial_ref_sys (
          srid INTEGER NOT NULL PRIMARY KEY, auth_name TEXT NOT NULL,
          auth_srid INTEGER NOT NULL, ref_sys_name TEXT NOT NULL DEFAULT 'Unknown',
          proj4text TEXT NOT NULL DEFAULT '', srtext TEXT NOT NULL DEFAULT 'Undefined'
        )`,
                parameters: [],
            });
            statements.push({
                sql: `CREATE TABLE IF NOT EXISTS geometry_columns (
          f_table_name TEXT NOT NULL, f_geometry_column TEXT NOT NULL,
          geometry_type INTEGER NOT NULL, coord_dimension INTEGER NOT NULL,
          srid INTEGER NOT NULL, spatial_index_enabled INTEGER NOT NULL DEFAULT 0,
          PRIMARY KEY (f_table_name, f_geometry_column)
        )`,
                parameters: [],
            });
            statements.push({
                sql: "INSERT OR IGNORE INTO spatial_ref_sys (srid, auth_name, auth_srid, ref_sys_name, proj4text, srtext) VALUES (?, 'EPSG', ?, ?, '', 'Undefined')",
                parameters: [srid, srid, `EPSG:${srid}`],
            });
            if (existing && input.overwrite) {
                statements.push({ sql: "DELETE FROM geometry_columns WHERE lower(f_table_name) = lower(?)", parameters: [table] });
            }
        }
    }
    statements.push({
        sql: `CREATE TABLE ${qualified} (${colDefs.join(", ")})`,
        parameters: [],
    });
    const insertColList = [
        ...input.layer.fields.map((f) => quoteIdentifier(engine, f.name)),
        qGeom,
    ].join(", ");
    for (const feat of input.layer.features) {
        const params = [];
        const phs = [];
        for (const f of input.layer.fields) {
            const val = coercePropertyForExport(feat.properties[f.name], f);
            if (isPgFamily(engine)) {
                params.push(val === null ? null : typeof val === "boolean" ? (val ? "true" : "false") : String(val));
                phs.push(`CAST($${params.length} AS ${fieldTypeToSql(engine, f.dataType, f.width)})`);
            }
            else if (engine === "sqlserver") {
                params.push(val);
                phs.push(`@p${params.length}`);
            }
            else if (engine === "oracle") {
                params.push(typeof val === "boolean" ? (val ? 1 : 0) : val);
                phs.push(`:${params.length}`);
            }
            else {
                params.push(val);
                phs.push("?");
            }
        }
        if (feat.geometry) {
            const wkb = geojsonToWkb(feat.geometry);
            if (engine === "sqlite") {
                const encoded = sqliteStorage === "geopackage"
                    ? encodeGeoPackageGeometry(wkb, srid)
                    : encodeSpatiaLiteGeometry(wkb, srid);
                params.push(encoded);
                phs.push("?");
            }
            else if (isPgFamily(engine)) {
                params.push(wkb);
                const pWkb = `$${params.length}`;
                params.push(srid);
                const pSrid = `$${params.length}`;
                phs.push(`ST_GeomFromWKB(${pWkb}, ${pSrid})`);
            }
            else if (engine === "mysql" || engine === "mariadb") {
                params.push(wkb);
                params.push(srid);
                phs.push(axisOrder && srid > 0 ? "ST_GeomFromWKB(?, ?, 'axis-order=long-lat')" : "ST_GeomFromWKB(?, ?)");
            }
            else if (engine === "sqlserver") {
                params.push(wkb);
                const pWkb = `@p${params.length}`;
                params.push(srid);
                const pSrid = `@p${params.length}`;
                phs.push(`geometry::STGeomFromWKB(${pWkb}, ${pSrid})`);
            }
            else {
                params.push(wkb);
                const pWkb = `:${params.length}`;
                if (srid > 0) {
                    params.push(srid);
                    phs.push(`MDSYS.SDO_UTIL.FROM_WKBGEOMETRY(${pWkb}, :${params.length})`);
                }
                else {
                    phs.push(`MDSYS.SDO_UTIL.FROM_WKBGEOMETRY(${pWkb})`);
                }
            }
        }
        else {
            phs.push(engine === "oracle" ? "CAST(NULL AS MDSYS.SDO_GEOMETRY)" : "NULL");
        }
        statements.push({
            sql: `INSERT INTO ${qualified} (${insertColList}) VALUES (${phs.join(", ")})`,
            parameters: params,
            expectedRowCount: 1,
        });
    }
    if (engine === "sqlite") {
        if (sqliteStorage === "geopackage") {
            const bbox = computeBbox(input.layer.features);
            statements.push({
                sql: "INSERT INTO gpkg_contents (table_name, data_type, identifier, description, min_x, min_y, max_x, max_y, srs_id) VALUES (?, 'features', ?, '', ?, ?, ?, ?, ?)",
                parameters: [table, table, bbox?.[0] ?? null, bbox?.[1] ?? null, bbox?.[2] ?? null, bbox?.[3] ?? null, srid],
            });
            statements.push({
                sql: "INSERT INTO gpkg_geometry_columns (table_name, column_name, geometry_type_name, srs_id, z, m) VALUES (?, ?, ?, ?, 0, 0)",
                parameters: [table, geomCol, input.layer.geometryType.toUpperCase(), srid],
            });
        }
        else {
            const typeCodeMap = {
                Point: 1,
                LineString: 2,
                Polygon: 3,
                MultiPoint: 4,
                MultiLineString: 5,
                MultiPolygon: 6,
            };
            statements.push({
                sql: "INSERT INTO geometry_columns (f_table_name, f_geometry_column, geometry_type, coord_dimension, srid, spatial_index_enabled) VALUES (?, ?, ?, 2, ?, 0)",
                parameters: [table, geomCol, typeCodeMap[input.layer.geometryType] ?? 0, srid],
            });
        }
    }
    else if (input.createSpatialIndex) {
        const idxName = quoteIdentifier(engine, `idx_${table}_${geomCol}`);
        if (isPgFamily(engine)) {
            statements.push({ sql: `CREATE INDEX IF NOT EXISTS ${idxName} ON ${qualified} USING GIST (${qGeom})`, parameters: [] });
        }
        else if (engine === "mysql" || engine === "mariadb") {
            statements.push({ sql: `CREATE SPATIAL INDEX ${idxName} ON ${qualified} (${qGeom})`, parameters: [] });
        }
    }
    // Note: for MySQL/Oracle where DDL auto-commits, if a later INSERT fails, best-effort cleanup drops the newly created table.
    let createdInNonTransactionalDdl = false;
    if (engine === "mysql" || engine === "mariadb" || engine === "oracle") {
        // Run DDL separately, then DML in transaction
        const ddlCount = existing && input.overwrite ? 2 : 1;
        const ddlStmts = statements.slice(0, ddlCount);
        const dmlStmts = statements.slice(ddlCount);
        try {
            for (const ddl of ddlStmts) {
                await adapter.query(ddl.sql, ddl.parameters);
            }
            createdInNonTransactionalDdl = true;
            await adapter.executeTransactionStatements(dmlStmts);
        }
        catch (err) {
            if (createdInNonTransactionalDdl) {
                await adapter.query(engine === "oracle" ? `DROP TABLE ${qualified} PURGE` : `DROP TABLE IF EXISTS ${qualified}`).catch(() => undefined);
            }
            throw err;
        }
    }
    else {
        await adapter.executeTransactionStatements(statements);
    }
    return {
        table: oracleOwner && engine !== "sqlite" ? `${oracleOwner}.${table}` : table,
        insertedRows: input.layer.features.length,
        geometryColumn: geomCol,
        srid,
    };
}
// ============================================================================
// 5. Write-Back Diff to Existing Database Table (Single Transaction)
// ============================================================================
export async function editWriteDbBack(adapter, rawEngine, sqliteDatabasePath, input) {
    const engine = assertSupportedSpatialEngine(rawEngine);
    if (!adapter.executeTransactionStatements) {
        throw new Error(`数据库适配器 '${engine}' 未实现事务批执行接口。`);
    }
    if (!input.primaryKeys.length) {
        throw new Error("该表缺少主键，无法安全执行「写回原表」；请改用「另存为新表」或「导出矢量文件」。");
    }
    if (input.inserts.length === 0 && input.updates.length === 0 && input.deletes.length === 0) {
        return { inserted: 0, updated: 0, deleted: 0, refreshedPrimaryKeys: [] };
    }
    const fieldByName = new Map(input.fields.map((f) => [f.name, f]));
    const pkSet = new Set(input.primaryKeys);
    // Pre-validate PK invariants before touching the DB
    for (const del of input.deletes) {
        for (const pk of input.primaryKeys) {
            if (del.primaryKeyValues[pk] === null || del.primaryKeyValues[pk] === undefined) {
                throw new Error(`删除要素缺少有效的主键值：${pk}`);
            }
        }
    }
    for (const upd of input.updates) {
        for (const pk of input.primaryKeys) {
            const val = upd.primaryKeyValues?.[pk];
            if (val === null || val === undefined) {
                throw new Error(`更新要素缺少有效的主键值：${pk}`);
            }
        }
    }
    for (const ins of input.inserts) {
        for (const pk of input.primaryKeys) {
            const isAuto = fieldByName.get(pk)?.autoGenerated === true;
            if (!isAuto) {
                const supplied = ins.primaryKeyValues?.[pk] ?? ins.properties[pk];
                if (supplied === null || supplied === undefined) {
                    throw new Error(`主键列 ${pk} 为必填项，请先填写主键值`);
                }
            }
        }
    }
    const schema = input.schema.trim()
        || (engine === "sqlite"
            ? "main"
            : engine === "sqlserver"
                ? "dbo"
                : isPgFamily(engine)
                    ? "public"
                    : engine === "oracle"
                        ? await resolveOracleDefaultSchema(adapter)
                        : "");
    const table = input.table.trim();
    const qualified = schema && engine !== "sqlite"
        ? `${quoteIdentifier(engine, schema)}.${quoteIdentifier(engine, table)}`
        : quoteIdentifier(engine, table);
    const qGeom = quoteIdentifier(engine, input.geometryColumn);
    const spatialType = input.spatialType ?? "geometry";
    // Resolve SQLite geometry encoding & PostgreSQL precise column types
    let sqliteGeomKind = "plain";
    if (engine === "sqlite") {
        try {
            const gpkg = await adapter.query("SELECT 1 FROM gpkg_geometry_columns WHERE lower(table_name) = lower(?) LIMIT 1", [table]);
            if (gpkg.rows.length > 0)
                sqliteGeomKind = "geopackage";
            else {
                const spl = await adapter.query("SELECT 1 FROM geometry_columns WHERE lower(f_table_name) = lower(?) LIMIT 1", [table]);
                if (spl.rows.length > 0)
                    sqliteGeomKind = "spatialite";
                else if (sqliteDatabasePath?.toLowerCase().endsWith(".gpkg"))
                    sqliteGeomKind = "geopackage";
            }
        }
        catch { /* fallback plain */ }
    }
    const pgColTypes = new Map();
    if (isPgFamily(engine)) {
        const res = await adapter.query(`SELECT a.attname AS name, pg_catalog.format_type(a.atttypid, a.atttypmod) AS fmt_type
       FROM pg_attribute a
       JOIN pg_class c ON c.oid = a.attrelid
       JOIN pg_namespace n ON n.oid = c.relnamespace
       WHERE n.nspname = $1 AND c.relname = $2 AND a.attnum > 0 AND NOT a.attisdropped`, [schema, table]);
        for (const r of res.rows)
            pgColTypes.set(String(r.name), String(r.fmt_type));
    }
    const axisOrder = engine === "mysql" ? await detectMySqlAxisOrder(adapter, engine) : false;
    const placeholderFor = (idx) => {
        if (isPgFamily(engine))
            return `$${idx}`;
        if (engine === "sqlserver")
            return `@p${idx}`;
        if (engine === "oracle")
            return `:${idx}`;
        return "?";
    };
    const pushScalarParam = (params, colName, value, field) => {
        if (isPgFamily(engine)) {
            const textVal = value === null || value === undefined
                ? null
                : typeof value === "boolean"
                    ? (value ? "true" : "false")
                    : String(value);
            params.push(textVal);
            const castTy = pgColTypes.get(colName) ?? fieldTypeToSql(engine, field?.dataType ?? "string", field?.width);
            return `CAST($${params.length} AS ${castTy})`;
        }
        if (engine === "oracle") {
            params.push(typeof value === "boolean" ? (value ? 1 : 0) : (value ?? null));
            return `:${params.length}`;
        }
        params.push(value ?? null);
        return placeholderFor(params.length);
    };
    const pushGeometryExpr = (params, geometry) => {
        if (!geometry) {
            return engine === "oracle" ? "CAST(NULL AS MDSYS.SDO_GEOMETRY)" : "NULL";
        }
        const wkb = geojsonToWkb(geometry);
        if (engine === "sqlite") {
            if (sqliteGeomKind === "geopackage")
                params.push(encodeGeoPackageGeometry(wkb, input.srid));
            else if (sqliteGeomKind === "spatialite")
                params.push(encodeSpatiaLiteGeometry(wkb, input.srid));
            else
                params.push(JSON.stringify(geometry));
            return "?";
        }
        if (isPgFamily(engine)) {
            params.push(wkb);
            const pWkb = `$${params.length}`;
            params.push(input.srid);
            const pSrid = `$${params.length}`;
            return spatialType === "geography"
                ? `ST_SetSRID(ST_GeomFromWKB(${pWkb}, ${pSrid}), ${pSrid})::geography`
                : `ST_GeomFromWKB(${pWkb}, ${pSrid})`;
        }
        if (engine === "mysql" || engine === "mariadb") {
            params.push(wkb);
            params.push(input.srid);
            return axisOrder && input.srid > 0
                ? "ST_GeomFromWKB(?, ?, 'axis-order=long-lat')"
                : "ST_GeomFromWKB(?, ?)";
        }
        if (engine === "sqlserver") {
            params.push(wkb);
            const pWkb = `@p${params.length}`;
            params.push(input.srid);
            const pSrid = `@p${params.length}`;
            return `${spatialType}::STGeomFromWKB(${pWkb}, ${pSrid})`;
        }
        params.push(wkb);
        const pWkb = `:${params.length}`;
        if (input.srid > 0) {
            params.push(input.srid);
            return `MDSYS.SDO_UTIL.FROM_WKBGEOMETRY(${pWkb}, :${params.length})`;
        }
        return `MDSYS.SDO_UTIL.FROM_WKBGEOMETRY(${pWkb})`;
    };
    const statements = [];
    // 1. Deletes
    for (const del of input.deletes) {
        const params = [];
        const preds = input.primaryKeys.map((pk) => {
            const ph = pushScalarParam(params, pk, del.primaryKeyValues[pk], fieldByName.get(pk));
            return `${quoteIdentifier(engine, pk)} = ${ph}`;
        });
        statements.push({
            sql: `DELETE FROM ${qualified} WHERE ${preds.join(" AND ")}`,
            parameters: params,
            expectedRowCount: 1,
        });
    }
    // 2. Updates
    const nonPkFields = input.fields.filter((f) => !pkSet.has(f.name));
    for (const upd of input.updates) {
        const params = [];
        const sets = nonPkFields.map((f) => {
            const ph = pushScalarParam(params, f.name, upd.properties[f.name], f);
            return `${quoteIdentifier(engine, f.name)} = ${ph}`;
        });
        sets.push(`${qGeom} = ${pushGeometryExpr(params, upd.geometry)}`);
        const preds = input.primaryKeys.map((pk) => {
            const ph = pushScalarParam(params, pk, upd.primaryKeyValues?.[pk], fieldByName.get(pk));
            return `${quoteIdentifier(engine, pk)} = ${ph}`;
        });
        statements.push({
            sql: `UPDATE ${qualified} SET ${sets.join(", ")} WHERE ${preds.join(" AND ")}`,
            parameters: params,
            expectedRowCount: 1,
        });
    }
    const insertTrackings = [];
    for (const ins of input.inserts) {
        const cols = [];
        const params = [];
        const exprs = [];
        const omittedAutoPks = [];
        const suppliedPkValues = {};
        for (const pk of input.primaryKeys) {
            if (!fieldByName.has(pk)) {
                const supplied = ins.primaryKeyValues?.[pk] ?? ins.properties[pk];
                if (supplied !== null && supplied !== undefined) {
                    suppliedPkValues[pk] = supplied;
                    cols.push(quoteIdentifier(engine, pk));
                    exprs.push(pushScalarParam(params, pk, supplied, undefined));
                }
                else {
                    omittedAutoPks.push(pk);
                }
            }
        }
        for (const f of input.fields) {
            if (pkSet.has(f.name)) {
                const supplied = ins.primaryKeyValues?.[f.name] ?? ins.properties[f.name];
                if (f.autoGenerated && (supplied === null || supplied === undefined)) {
                    omittedAutoPks.push(f.name);
                    continue;
                }
                if (supplied !== null && supplied !== undefined)
                    suppliedPkValues[f.name] = supplied;
                cols.push(quoteIdentifier(engine, f.name));
                exprs.push(pushScalarParam(params, f.name, supplied, f));
            }
            else {
                cols.push(quoteIdentifier(engine, f.name));
                exprs.push(pushScalarParam(params, f.name, ins.properties[f.name], f));
            }
        }
        cols.push(qGeom);
        exprs.push(pushGeometryExpr(params, ins.geometry));
        const statementIndex = statements.length;
        if (isPgFamily(engine)) {
            const retCols = input.primaryKeys.map((pk) => quoteIdentifier(engine, pk)).join(", ");
            statements.push({
                sql: `INSERT INTO ${qualified} (${cols.join(", ")}) VALUES (${exprs.join(", ")}) RETURNING ${retCols}`,
                parameters: params,
                expectedRowCount: 1,
                returning: true,
            });
            insertTrackings.push({ clientId: ins.clientId, statementIndex, omittedAutoPks, suppliedPkValues });
        }
        else if (engine === "sqlserver") {
            const outCols = input.primaryKeys.map((pk) => `INSERTED.${quoteIdentifier(engine, pk)}`).join(", ");
            statements.push({
                sql: `INSERT INTO ${qualified} (${cols.join(", ")}) OUTPUT ${outCols} VALUES (${exprs.join(", ")})`,
                parameters: params,
                expectedRowCount: 1,
                returning: true,
            });
            insertTrackings.push({ clientId: ins.clientId, statementIndex, omittedAutoPks, suppliedPkValues });
        }
        else if (engine === "oracle" && omittedAutoPks.length > 0) {
            // Use named binds for Oracle RETURNING ... INTO
            const namedBinds = {};
            const namedExprs = exprs.map((expr) => expr.replace(/:(\d+)/g, (_m, n) => {
                const idx = Number(n) - 1;
                const key = `in_${idx}`;
                namedBinds[key] = params[idx];
                return `:${key}`;
            }));
            const outPhs = omittedAutoPks.map((pk, idx) => {
                const key = `out_${idx}`;
                const ft = fieldByName.get(pk)?.dataType;
                namedBinds[key] = { __oracleBindOut: ft === "string" ? "string" : "number" };
                return `:${key}`;
            });
            const retCols = omittedAutoPks.map((pk) => quoteIdentifier(engine, pk)).join(", ");
            statements.push({
                sql: `INSERT INTO ${qualified} (${cols.join(", ")}) VALUES (${namedExprs.join(", ")}) RETURNING ${retCols} INTO ${outPhs.join(", ")}`,
                parameters: [namedBinds],
                expectedRowCount: 1,
                returning: true,
            });
            insertTrackings.push({ clientId: ins.clientId, statementIndex, omittedAutoPks, suppliedPkValues });
        }
        else {
            statements.push({
                sql: `INSERT INTO ${qualified} (${cols.join(", ")}) VALUES (${exprs.join(", ")})`,
                parameters: params,
                expectedRowCount: 1,
                returning: engine === "mysql" || engine === "mariadb",
            });
            let followUpIndex;
            if (omittedAutoPks.length > 0 && engine === "sqlite") {
                followUpIndex = statements.length;
                statements.push({ sql: "SELECT last_insert_rowid() AS id", parameters: [], returning: true });
            }
            else if (omittedAutoPks.length > 0 && (engine === "mysql" || engine === "mariadb")) {
                followUpIndex = statements.length;
                statements.push({ sql: "SELECT LAST_INSERT_ID() AS id", parameters: [], returning: true });
            }
            insertTrackings.push({ clientId: ins.clientId, statementIndex, followUpIndex, omittedAutoPks, suppliedPkValues });
        }
    }
    const results = await adapter.executeTransactionStatements(statements);
    const refreshedPrimaryKeys = insertTrackings.map((track) => {
        const primaryKeyValues = { ...track.suppliedPkValues };
        const mainRes = results[track.statementIndex];
        if (isPgFamily(engine) || engine === "sqlserver") {
            const row = mainRes?.rows[0];
            if (row) {
                for (const pk of input.primaryKeys) {
                    if (Object.hasOwn(row, pk))
                        primaryKeyValues[pk] = sanitizeJsonProp(row[pk]);
                }
            }
        }
        else if (engine === "oracle" && track.omittedAutoPks.length > 0) {
            const row = mainRes?.rows[0];
            if (row) {
                track.omittedAutoPks.forEach((pk, idx) => {
                    primaryKeyValues[pk] = sanitizeJsonProp(row[`out_${idx}`]);
                });
            }
        }
        else if (track.omittedAutoPks.length > 0) {
            const followRow = track.followUpIndex !== undefined ? results[track.followUpIndex]?.rows[0] : undefined;
            const generatedId = followRow?.id ?? mainRes?.rows[0]?.insertId;
            if (generatedId !== undefined) {
                primaryKeyValues[track.omittedAutoPks[0]] = sanitizeJsonProp(generatedId);
            }
        }
        return { clientId: track.clientId, primaryKeyValues };
    });
    return {
        inserted: input.inserts.length,
        updated: input.updates.length,
        deleted: input.deletes.length,
        refreshedPrimaryKeys,
    };
}
// ============================================================================
// 6. Load Reference Image (PNG / JPEG / WebP / BMP / GeoTIFF)
// ============================================================================
const MAX_REFERENCE_IMAGE_BYTES = 16 * 1024 * 1024;
function parsePngDimensions(buf) {
    if (buf.length < 24 || buf.readUInt32BE(0) !== 0x89504e47 || buf.readUInt32BE(4) !== 0x0d0a1a0a) {
        throw new Error("无效的 PNG 文件头。");
    }
    return { width: buf.readUInt32BE(16), height: buf.readUInt32BE(20) };
}
function parseJpegDimensions(buf) {
    if (buf.length < 4 || buf[0] !== 0xff || buf[1] !== 0xd8) {
        throw new Error("无效的 JPEG 文件头。");
    }
    let offset = 2;
    while (offset + 4 < buf.length) {
        if (buf[offset] !== 0xff) {
            offset += 1;
            continue;
        }
        const marker = buf[offset + 1];
        if (marker === 0xd8 || marker === 0xd9 || (marker >= 0xd0 && marker <= 0xd7) || marker === 0x01) {
            offset += 2;
            continue;
        }
        if (offset + 3 >= buf.length)
            break;
        const len = buf.readUInt16BE(offset + 2);
        if (marker >= 0xc0 && marker <= 0xcf && marker !== 0xc4 && marker !== 0xc8 && marker !== 0xcc) {
            if (offset + 9 <= buf.length) {
                const height = buf.readUInt16BE(offset + 5);
                const width = buf.readUInt16BE(offset + 7);
                return { width, height };
            }
        }
        if (len < 2)
            break;
        offset += 2 + len;
    }
    throw new Error("无法从 JPEG 文件解析图像尺寸。");
}
function parseBmpDimensions(buf) {
    if (buf.length < 26 || buf.toString("ascii", 0, 2) !== "BM") {
        throw new Error("无效的 BMP 文件头。");
    }
    const width = buf.readInt32LE(18);
    const height = Math.abs(buf.readInt32LE(22));
    return { width, height };
}
function parseWebpDimensions(buf) {
    if (buf.length < 30 || buf.toString("ascii", 0, 4) !== "RIFF" || buf.toString("ascii", 8, 12) !== "WEBP") {
        throw new Error("无效的 WebP 文件头。");
    }
    const chunk = buf.toString("ascii", 12, 16);
    if (chunk === "VP8 " && buf.length >= 30) {
        return { width: buf.readUInt16LE(26) & 0x3fff, height: buf.readUInt16LE(28) & 0x3fff };
    }
    if (chunk === "VP8L" && buf.length >= 25) {
        const bits = buf.readUInt32LE(21);
        return { width: (bits & 0x3fff) + 1, height: ((bits >> 14) & 0x3fff) + 1 };
    }
    if (chunk === "VP8X" && buf.length >= 30) {
        const w = 1 + (buf[24] | (buf[25] << 8) | (buf[26] << 16));
        const h = 1 + (buf[27] | (buf[28] << 8) | (buf[29] << 16));
        return { width: w, height: h };
    }
    throw new Error("无法从 WebP 文件解析图像尺寸。");
}
export async function editLoadReferenceImage(gis, filePath, options = {}) {
    if (!filePath.trim())
        throw new Error("参考图片路径不能为空。");
    if (!existsSync(filePath))
        throw new Error(`参考图片文件不存在：${filePath}`);
    const maxDimension = Math.max(64, Math.min(8192, Math.trunc(options.maxDimension ?? 4096)));
    const ext = path.extname(filePath).toLowerCase();
    if (ext === ".tif" || ext === ".tiff") {
        const preview = await gis.renderRasterPreview(filePath, {
            maxSize: Math.min(2048, maxDimension),
        });
        const base64 = preview.dataUrl.replace(/^data:image\/png;base64,/, "");
        const pngBuf = Buffer.from(base64, "base64");
        if (preview.dataUrl.length > MAX_REFERENCE_IMAGE_BYTES) {
            throw new Error("栅格参考图预览数据超过 16 MiB 上限。");
        }
        const dims = parsePngDimensions(pngBuf);
        return {
            path: filePath,
            width: dims.width,
            height: dims.height,
            dataUrl: preview.dataUrl,
            format: "png",
        };
    }
    const formatMap = {
        ".png": "png",
        ".jpg": "jpeg",
        ".jpeg": "jpeg",
        ".webp": "webp",
        ".bmp": "bmp",
    };
    const format = formatMap[ext];
    if (!format) {
        throw new Error(`不支持的参考图片格式 '${ext}'（支持 PNG、JPEG、WebP、BMP、GeoTIFF）。`);
    }
    const info = await stat(filePath);
    if (info.size > MAX_REFERENCE_IMAGE_BYTES) {
        throw new Error(`参考图片文件大小为 ${(info.size / (1024 * 1024)).toFixed(1)} MiB，超过 16 MiB 安全上限。`);
    }
    const buf = await readFile(filePath);
    const dims = format === "png"
        ? parsePngDimensions(buf)
        : format === "jpeg"
            ? parseJpegDimensions(buf)
            : format === "bmp"
                ? parseBmpDimensions(buf)
                : parseWebpDimensions(buf);
    if (dims.width <= 0 || dims.height <= 0) {
        throw new Error("参考图片尺寸无效。");
    }
    if (dims.width > maxDimension || dims.height > maxDimension) {
        throw new Error(`参考图片尺寸 (${dims.width}×${dims.height}) 超过最大限制 ${maxDimension}px。`);
    }
    const dataUrl = `data:image/${format};base64,${buf.toString("base64")}`;
    if (dataUrl.length > MAX_REFERENCE_IMAGE_BYTES) {
        throw new Error("参考图片编码后超过 16 MiB 上限，请压缩图片或使用更低分辨率。");
    }
    return {
        path: filePath,
        width: dims.width,
        height: dims.height,
        dataUrl,
        format,
    };
}
//# sourceMappingURL=gis-edit-service.js.map