export function isSpatialPreviewValue(value) {
    if (!value || typeof value !== "object")
        return false;
    const candidate = value;
    return candidate.__dbStudioSpatialPreview === true
        && typeof candidate.geometryType === "string"
        && Boolean(candidate.geometry && typeof candidate.geometry === "object" && typeof candidate.geometry.type === "string");
}
const WKT_HEADER_RE = /^\s*(?:SRID\s*=\s*(-?\d+)\s*;\s*)?(POINT|LINESTRING|POLYGON|MULTIPOINT|MULTILINESTRING|MULTIPOLYGON|GEOMETRYCOLLECTION)\b/i;
export function looksLikeWkt(value) {
    if (typeof value !== "string" || value.length < 7)
        return false;
    return WKT_HEADER_RE.test(value.slice(0, 80));
}
function toBytes(value) {
    if (typeof value === "string") {
        const trimmed = value.trim();
        const text = trimmed.startsWith("0x") || trimmed.startsWith("0X") ? trimmed.slice(2) : trimmed;
        if (text.length < 18 || text.length % 2 !== 0)
            return undefined;
        // Fast prefix check before scanning the full hex string.
        const head = text.slice(0, 2);
        if (head !== "00" && head !== "01")
            return undefined;
        if (!/^[0-9a-fA-F]+$/.test(text.slice(0, 18)))
            return undefined;
        const bytes = new Uint8Array(text.length / 2);
        for (let index = 0; index < bytes.length; index += 1) {
            const byte = Number.parseInt(text.slice(index * 2, index * 2 + 2), 16);
            if (Number.isNaN(byte))
                return undefined;
            bytes[index] = byte;
        }
        return bytes;
    }
    if (value instanceof Uint8Array) {
        if (value.byteLength < 9 || (value[0] !== 0 && value[0] !== 1))
            return undefined;
        return value;
    }
    const wrapped = value;
    if (wrapped && wrapped.type === "Buffer" && Array.isArray(wrapped.data)) {
        if (wrapped.data.length < 9 || (wrapped.data[0] !== 0 && wrapped.data[0] !== 1))
            return undefined;
        return Uint8Array.from(wrapped.data);
    }
    return undefined;
}
function evenlySampledIndexes(total, selected) {
    if (selected >= total)
        return new Set(Array.from({ length: total }, (_, index) => index));
    if (selected <= 0)
        return new Set();
    if (selected === 1)
        return new Set([Math.floor((total - 1) / 2)]);
    return new Set(Array.from({ length: selected }, (_, index) => Math.round((index * (total - 1)) / (selected - 1))));
}
function samplePointList(points, maxPoints, closedRing = false) {
    if (points.length <= maxPoints)
        return { points, truncated: false };
    if (maxPoints <= 0)
        return { points: [], truncated: true };
    if (closedRing) {
        const minRing = Math.min(4, points.length);
        const target = Math.max(minRing, maxPoints);
        if (points.length <= target)
            return { points, truncated: false };
        const sampled = [];
        const interior = target - 1;
        for (let i = 0; i < interior; i += 1) {
            const idx = interior <= 1 ? 0 : Math.round((i * (points.length - 2)) / (interior - 1));
            sampled.push(points[idx]);
        }
        sampled.push(sampled[0]);
        return { points: sampled, truncated: true };
    }
    const sampled = [];
    for (let i = 0; i < maxPoints; i += 1) {
        const idx = maxPoints === 1 ? Math.floor((points.length - 1) / 2) : Math.round((i * (points.length - 1)) / (maxPoints - 1));
        sampled.push(points[idx]);
    }
    return { points: sampled, truncated: true };
}
/** Browser- and Node-safe OGC WKB / PostGIS EWKB parser with hard vertex budget. */
export function parseWkbDataView(value, options = {}) {
    const bytes = toBytes(value);
    if (!bytes || bytes.byteLength < 9)
        return undefined;
    const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
    let offset = 0;
    let topSrid;
    const vertexBudget = {
        remaining: options.maxVertices === undefined ? Number.MAX_SAFE_INTEGER : Math.max(0, Math.floor(options.maxVertices)),
        truncated: false,
    };
    function readPoint(little, dimension) {
        const byteLength = dimension * 8;
        if (offset + byteLength > view.byteLength)
            throw new Error("WKB coordinate is truncated");
        if (vertexBudget.remaining <= 0) {
            offset += byteLength;
            vertexBudget.truncated = true;
            return undefined;
        }
        const point = [];
        for (let index = 0; index < dimension; index += 1) {
            point.push(view.getFloat64(offset, little));
            offset += 8;
        }
        vertexBudget.remaining -= 1;
        return point.slice(0, 2);
    }
    function readCoordinateSequence(count, little, dimension, minimumPoints, maximumPoints = Number.MAX_SAFE_INTEGER) {
        const start = offset;
        const coordinateBytes = dimension * 8;
        const totalBytes = count * coordinateBytes;
        if (!Number.isSafeInteger(totalBytes) || offset + totalBytes > view.byteLength) {
            throw new Error("WKB coordinate sequence is truncated");
        }
        const selectedCount = Math.min(count, vertexBudget.remaining, maximumPoints);
        if (selectedCount < count)
            vertexBudget.truncated = true;
        offset = start + totalBytes;
        if (selectedCount === 0 || selectedCount < minimumPoints)
            return [];
        const points = [];
        for (let index = 0; index < selectedCount; index += 1) {
            const sampleIndex = selectedCount === count
                ? index
                : selectedCount === 1
                    ? Math.floor((count - 1) / 2)
                    : Math.round((index * (count - 1)) / (selectedCount - 1));
            const pointOffset = start + sampleIndex * coordinateBytes;
            const x = view.getFloat64(pointOffset, little);
            const y = view.getFloat64(pointOffset + 8, little);
            points.push([x, y]);
        }
        vertexBudget.remaining -= points.length;
        return points;
    }
    function readCount(little) {
        const count = view.getUint32(offset, little);
        offset += 4;
        return count;
    }
    function readGeometryBody(depth) {
        if (depth > 24 || offset + 5 > view.byteLength)
            throw new Error("WKB too deep or truncated");
        const byteOrder = view.getUint8(offset++);
        if (byteOrder !== 0 && byteOrder !== 1)
            throw new Error("Invalid WKB byte order");
        const little = byteOrder === 1;
        const rawType = view.getUint32(offset, little);
        offset += 4;
        let hasZ = (rawType & 0x80000000) !== 0;
        let hasM = (rawType & 0x40000000) !== 0;
        const hasSrid = (rawType & 0x20000000) !== 0;
        let type = rawType & 0x1fffffff;
        if (!hasZ && !hasM) {
            if (type >= 3000 && type < 4000) {
                hasZ = true;
                hasM = true;
                type -= 3000;
            }
            else if (type >= 2000 && type < 3000) {
                hasM = true;
                type -= 2000;
            }
            else if (type >= 1000 && type < 2000) {
                hasZ = true;
                type -= 1000;
            }
        }
        const dimension = 2 + (hasZ ? 1 : 0) + (hasM ? 1 : 0);
        if (hasSrid) {
            const srid = view.getInt32(offset, little);
            offset += 4;
            if (topSrid === undefined)
                topSrid = srid;
        }
        switch (type) {
            case 1: {
                const pt = readPoint(little, dimension);
                return pt ? { type: "Point", coordinates: pt } : undefined;
            }
            case 2: {
                const count = readCount(little);
                const coordinates = readCoordinateSequence(count, little, dimension, Math.min(2, count));
                return coordinates.length ? { type: "LineString", coordinates } : undefined;
            }
            case 3: {
                const rings = readCount(little);
                const ringCounts = [];
                const ringOffsets = [];
                for (let ring = 0; ring < rings; ring += 1) {
                    const count = readCount(little);
                    const byteLength = count * dimension * 8;
                    if (!Number.isSafeInteger(byteLength) || offset + byteLength > view.byteLength) {
                        throw new Error("WKB polygon ring is truncated");
                    }
                    ringCounts.push(count);
                    ringOffsets.push(offset);
                    offset += byteLength;
                }
                const polygonEnd = offset;
                const coordinates = [];
                const ringMinimumSuffix = new Array(ringCounts.length + 1).fill(0);
                for (let ring = ringCounts.length - 1; ring >= 0; ring -= 1) {
                    ringMinimumSuffix[ring] = ringMinimumSuffix[ring + 1] + Math.min(4, ringCounts[ring]);
                }
                for (let ring = 0; ring < ringCounts.length; ring += 1) {
                    const count = ringCounts[ring];
                    const minimumPoints = Math.min(4, count);
                    const canKeepAllRings = vertexBudget.remaining >= ringMinimumSuffix[ring];
                    const futureMinimum = canKeepAllRings ? ringMinimumSuffix[ring + 1] : 0;
                    const maximumPoints = Math.max(0, vertexBudget.remaining - futureMinimum);
                    offset = ringOffsets[ring];
                    const points = readCoordinateSequence(count, little, dimension, minimumPoints, maximumPoints);
                    if (points.length > 0)
                        coordinates.push(points);
                }
                offset = polygonEnd;
                return coordinates.length ? { type: "Polygon", coordinates } : undefined;
            }
            case 4: {
                const count = readCount(little);
                const coordinates = [];
                const selectedIndexes = evenlySampledIndexes(count, Math.min(count, vertexBudget.remaining));
                let selectedRemaining = selectedIndexes.size;
                for (let index = 0; index < count; index += 1) {
                    const selected = selectedIndexes.has(index);
                    const childLimit = selected ? Math.max(1, Math.floor(vertexBudget.remaining / selectedRemaining)) : 0;
                    const child = readGeometry(depth + 1, childLimit);
                    if (child?.type === "Point" && Array.isArray(child.coordinates) && child.coordinates.length >= 2) {
                        coordinates.push(child.coordinates);
                    }
                    if (selected)
                        selectedRemaining -= 1;
                }
                if (count > coordinates.length)
                    vertexBudget.truncated = true;
                return coordinates.length ? { type: "MultiPoint", coordinates } : undefined;
            }
            case 5: {
                const count = readCount(little);
                const coordinates = [];
                const selectedCount = Math.min(count, Math.floor(vertexBudget.remaining / 2));
                const selectedIndexes = evenlySampledIndexes(count, selectedCount);
                let selectedRemaining = selectedIndexes.size;
                for (let index = 0; index < count; index += 1) {
                    const selected = selectedIndexes.has(index);
                    const childLimit = selected ? Math.max(2, Math.floor(vertexBudget.remaining / selectedRemaining)) : 0;
                    const child = readGeometry(depth + 1, childLimit);
                    if (child?.type === "LineString")
                        coordinates.push(child.coordinates);
                    if (selected)
                        selectedRemaining -= 1;
                }
                if (count > coordinates.length)
                    vertexBudget.truncated = true;
                return coordinates.length ? { type: "MultiLineString", coordinates } : undefined;
            }
            case 6: {
                const count = readCount(little);
                const coordinates = [];
                const selectedCount = Math.min(count, Math.floor(vertexBudget.remaining / 4));
                const selectedIndexes = evenlySampledIndexes(count, selectedCount);
                let selectedRemaining = selectedIndexes.size;
                for (let index = 0; index < count; index += 1) {
                    const selected = selectedIndexes.has(index);
                    const childLimit = selected ? Math.max(4, Math.floor(vertexBudget.remaining / selectedRemaining)) : 0;
                    const child = readGeometry(depth + 1, childLimit);
                    if (child?.type === "Polygon")
                        coordinates.push(child.coordinates);
                    if (selected)
                        selectedRemaining -= 1;
                }
                if (count > coordinates.length)
                    vertexBudget.truncated = true;
                return coordinates.length ? { type: "MultiPolygon", coordinates } : undefined;
            }
            case 7: {
                const count = readCount(little);
                const geometries = [];
                const selectedCount = Math.min(count, Math.floor(vertexBudget.remaining / 4));
                const selectedIndexes = evenlySampledIndexes(count, selectedCount);
                let selectedRemaining = selectedIndexes.size;
                for (let index = 0; index < count; index += 1) {
                    const selected = selectedIndexes.has(index);
                    const childLimit = selected ? Math.max(4, Math.floor(vertexBudget.remaining / selectedRemaining)) : 0;
                    const child = readGeometry(depth + 1, childLimit);
                    if (child)
                        geometries.push(child);
                    if (selected)
                        selectedRemaining -= 1;
                }
                if (count > geometries.length)
                    vertexBudget.truncated = true;
                return geometries.length ? { type: "GeometryCollection", coordinates: geometries } : undefined;
            }
            default:
                throw new Error(`Unsupported WKB type ${type}`);
        }
    }
    function readGeometry(depth, maxVertices = vertexBudget.remaining) {
        const available = vertexBudget.remaining;
        const allocated = Math.min(available, Math.max(0, Math.floor(maxVertices)));
        vertexBudget.remaining = allocated;
        try {
            return readGeometryBody(depth);
        }
        finally {
            const consumed = allocated - vertexBudget.remaining;
            vertexBudget.remaining = available - consumed;
        }
    }
    try {
        const geometry = readGeometry(0);
        if (!geometry)
            return undefined;
        return { geometry, srid: topSrid, truncated: vertexBudget.truncated, sourceFormat: "wkb" };
    }
    catch {
        return undefined;
    }
}
/** Linear-time OGC WKT / PostGIS EWKT parser with optional vertex downsampling. */
export function parseWktGeometry(value, options = {}) {
    if (!looksLikeWkt(value))
        return undefined;
    const text = value;
    let pos = 0;
    const len = text.length;
    let srid;
    let truncated = false;
    const maxVertices = options.maxVertices === undefined ? Number.MAX_SAFE_INTEGER : Math.max(4, Math.floor(options.maxVertices));
    function skipWs() {
        while (pos < len) {
            const code = text.charCodeAt(pos);
            if (code === 32 || code === 9 || code === 10 || code === 13)
                pos += 1;
            else
                break;
        }
    }
    function readWord() {
        skipWs();
        const start = pos;
        while (pos < len) {
            const code = text.charCodeAt(pos);
            if ((code >= 65 && code <= 90) || (code >= 97 && code <= 122))
                pos += 1;
            else
                break;
        }
        return text.slice(start, pos).toUpperCase();
    }
    function readNumber() {
        skipWs();
        const start = pos;
        while (pos < len) {
            const code = text.charCodeAt(pos);
            if ((code >= 48 && code <= 57) || code === 45 || code === 43 || code === 46
                || code === 101 || code === 69) {
                pos += 1;
            }
            else {
                break;
            }
        }
        if (pos === start)
            throw new Error("Expected number in WKT");
        const num = Number(text.slice(start, pos));
        if (!Number.isFinite(num))
            throw new Error("Invalid number in WKT");
        return num;
    }
    function consume(ch) {
        skipWs();
        if (pos < len && text[pos] === ch) {
            pos += 1;
            return true;
        }
        return false;
    }
    function expect(ch) {
        if (!consume(ch))
            throw new Error(`Expected '${ch}' in WKT`);
    }
    function readPosition() {
        const x = readNumber();
        const y = readNumber();
        // Skip optional Z / M ordinates.
        skipWs();
        while (pos < len) {
            const code = text.charCodeAt(pos);
            if ((code >= 48 && code <= 57) || code === 45 || code === 43 || code === 46) {
                readNumber();
                skipWs();
            }
            else {
                break;
            }
        }
        return [x, y];
    }
    function readCoordList() {
        expect("(");
        const pts = [];
        if (consume(")"))
            return pts;
        do {
            pts.push(readPosition());
        } while (consume(","));
        expect(")");
        return pts;
    }
    function readPolygonRings() {
        expect("(");
        const rings = [];
        if (consume(")"))
            return rings;
        do {
            rings.push(readCoordList());
        } while (consume(","));
        expect(")");
        return rings;
    }
    function parseBody(depth) {
        if (depth > 24)
            throw new Error("WKT nesting too deep");
        let word = readWord();
        if (word === "SRID") {
            expect("=");
            srid = readNumber();
            expect(";");
            word = readWord();
        }
        // Optional Z / M / ZM dimension tag
        const saved = pos;
        const mod = readWord();
        if (mod === "EMPTY")
            return undefined;
        if (mod !== "Z" && mod !== "M" && mod !== "ZM") {
            pos = saved;
        }
        else {
            const afterMod = pos;
            if (readWord() === "EMPTY")
                return undefined;
            pos = afterMod;
        }
        switch (word) {
            case "POINT": {
                expect("(");
                const pt = readPosition();
                expect(")");
                return { type: "Point", coordinates: pt };
            }
            case "LINESTRING": {
                const pts = readCoordList();
                return pts.length ? { type: "LineString", coordinates: pts } : undefined;
            }
            case "POLYGON": {
                const rings = readPolygonRings();
                return rings.length ? { type: "Polygon", coordinates: rings } : undefined;
            }
            case "MULTIPOINT": {
                expect("(");
                const pts = [];
                if (!consume(")")) {
                    do {
                        if (consume("(")) {
                            pts.push(readPosition());
                            expect(")");
                        }
                        else {
                            pts.push(readPosition());
                        }
                    } while (consume(","));
                    expect(")");
                }
                return pts.length ? { type: "MultiPoint", coordinates: pts } : undefined;
            }
            case "MULTILINESTRING": {
                const lines = readPolygonRings();
                return lines.length ? { type: "MultiLineString", coordinates: lines } : undefined;
            }
            case "MULTIPOLYGON": {
                expect("(");
                const polys = [];
                if (!consume(")")) {
                    do {
                        polys.push(readPolygonRings());
                    } while (consume(","));
                    expect(")");
                }
                return polys.length ? { type: "MultiPolygon", coordinates: polys } : undefined;
            }
            case "GEOMETRYCOLLECTION": {
                expect("(");
                const geoms = [];
                if (!consume(")")) {
                    do {
                        const child = parseBody(depth + 1);
                        if (child)
                            geoms.push(child);
                    } while (consume(","));
                    expect(")");
                }
                return geoms.length ? { type: "GeometryCollection", coordinates: geoms } : undefined;
            }
            default:
                return undefined;
        }
    }
    function downsampleGeometry(geometry, budget) {
        switch (geometry.type) {
            case "Point":
                return geometry;
            case "LineString": {
                const sampled = samplePointList(geometry.coordinates, Math.max(2, budget), false);
                if (sampled.truncated)
                    truncated = true;
                return sampled.points.length ? { type: "LineString", coordinates: sampled.points } : undefined;
            }
            case "Polygon": {
                const rings = geometry.coordinates;
                if (!rings.length)
                    return undefined;
                const perRing = Math.max(4, Math.floor(budget / rings.length));
                const out = [];
                for (const ring of rings) {
                    const sampled = samplePointList(ring, perRing, true);
                    if (sampled.truncated)
                        truncated = true;
                    if (sampled.points.length)
                        out.push(sampled.points);
                }
                return out.length ? { type: "Polygon", coordinates: out } : undefined;
            }
            case "MultiPoint": {
                const sampled = samplePointList(geometry.coordinates, Math.max(1, budget), false);
                if (sampled.truncated)
                    truncated = true;
                return sampled.points.length ? { type: "MultiPoint", coordinates: sampled.points } : undefined;
            }
            case "MultiLineString": {
                const lines = geometry.coordinates;
                const maxLines = Math.min(lines.length, Math.max(1, Math.floor(budget / 2)));
                const keep = evenlySampledIndexes(lines.length, maxLines);
                if (keep.size < lines.length)
                    truncated = true;
                const perLine = Math.max(2, Math.floor(budget / Math.max(1, keep.size)));
                const out = [];
                for (let i = 0; i < lines.length; i += 1) {
                    if (!keep.has(i))
                        continue;
                    const sampled = samplePointList(lines[i], perLine, false);
                    if (sampled.truncated)
                        truncated = true;
                    if (sampled.points.length)
                        out.push(sampled.points);
                }
                return out.length ? { type: "MultiLineString", coordinates: out } : undefined;
            }
            case "MultiPolygon": {
                const polys = geometry.coordinates;
                const maxPolys = Math.min(polys.length, Math.max(1, Math.floor(budget / 4)));
                const keep = evenlySampledIndexes(polys.length, maxPolys);
                if (keep.size < polys.length)
                    truncated = true;
                const perPoly = Math.max(4, Math.floor(budget / Math.max(1, keep.size)));
                const out = [];
                for (let i = 0; i < polys.length; i += 1) {
                    if (!keep.has(i))
                        continue;
                    const rings = polys[i];
                    const perRing = Math.max(4, Math.floor(perPoly / Math.max(1, rings.length)));
                    const sampledRings = [];
                    for (const ring of rings) {
                        const sampled = samplePointList(ring, perRing, true);
                        if (sampled.truncated)
                            truncated = true;
                        if (sampled.points.length)
                            sampledRings.push(sampled.points);
                    }
                    if (sampledRings.length)
                        out.push(sampledRings);
                }
                return out.length ? { type: "MultiPolygon", coordinates: out } : undefined;
            }
            case "GeometryCollection": {
                const children = geometry.coordinates ?? [];
                const perChild = Math.max(4, Math.floor(budget / Math.max(1, children.length)));
                const out = [];
                for (const child of children) {
                    const sampled = downsampleGeometry(child, perChild);
                    if (sampled)
                        out.push(sampled);
                }
                return out.length ? { type: "GeometryCollection", coordinates: out } : undefined;
            }
            default:
                return geometry;
        }
    }
    try {
        const raw = parseBody(0);
        if (!raw)
            return undefined;
        const geometry = maxVertices < Number.MAX_SAFE_INTEGER ? downsampleGeometry(raw, maxVertices) : raw;
        if (!geometry)
            return undefined;
        return { geometry, srid, truncated, sourceFormat: "wkt" };
    }
    catch {
        return undefined;
    }
}
export function createSpatialPreviewValue(value, maxVertices = 256) {
    if (isSpatialPreviewValue(value))
        return value;
    const originalLength = typeof value === "string"
        ? value.length
        : value instanceof Uint8Array
            ? value.byteLength
            : 0;
    if (typeof value === "string" && looksLikeWkt(value)) {
        const parsed = parseWktGeometry(value, { maxVertices });
        if (!parsed)
            return undefined;
        const trimmed = value.trim();
        const wktExcerpt = trimmed.length > 160 ? `${trimmed.slice(0, 160)}…` : trimmed;
        return {
            __dbStudioSpatialPreview: true,
            geometryType: parsed.geometry.type,
            geometry: parsed.geometry,
            ...(parsed.srid !== undefined ? { srid: parsed.srid } : {}),
            sourceFormat: "wkt",
            wktExcerpt,
            originalLength,
            truncated: true,
        };
    }
    const parsedWkb = parseWkbDataView(value, { maxVertices });
    if (parsedWkb) {
        const sridTag = parsedWkb.srid != null ? `SRID=${parsedWkb.srid};` : "";
        return {
            __dbStudioSpatialPreview: true,
            geometryType: parsedWkb.geometry.type,
            geometry: parsedWkb.geometry,
            ...(parsedWkb.srid !== undefined ? { srid: parsedWkb.srid } : {}),
            sourceFormat: "wkb",
            wktExcerpt: `${sridTag}${parsedWkb.geometry.type.toUpperCase()} (...)`,
            originalLength,
            truncated: true,
        };
    }
    return undefined;
}
//# sourceMappingURL=spatial-preview.js.map