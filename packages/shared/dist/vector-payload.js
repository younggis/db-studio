function coordinate(value) {
    if (typeof value !== "number" && (typeof value !== "string" || !value.trim()))
        return undefined;
    const number = Number(value);
    return Number.isFinite(number) ? number : undefined;
}
function point(lon, lat) {
    const x = coordinate(lon);
    const y = coordinate(lat);
    return x !== undefined && y !== undefined && Math.abs(x) <= 180 && Math.abs(y) <= 90
        ? "POINT(" + x + " " + y + ")" : undefined;
}
function objectPoint(value) {
    if (Array.isArray(value) && value.length === 2)
        return point(value[0], value[1]);
    if (!value || typeof value !== "object")
        return undefined;
    const location = value;
    if (location.type === "Point" && Array.isArray(location.coordinates)) {
        return point(location.coordinates[0], location.coordinates[1]);
    }
    return point(location.lon ?? location.lng ?? location.longitude, location.lat ?? location.latitude);
}
/** Normalizes WGS84 point payloads for the existing WKT map preview. */
export function vectorPayloadPoint(payload) {
    const direct = objectPoint(payload);
    if (direct)
        return direct;
    for (const field of ["location", "geo", "geometry", "wkt", "geom"]) {
        const value = payload[field];
        const nested = objectPoint(value);
        if (nested)
            return nested;
        if (typeof value !== "string")
            continue;
        const match = /^(?:SRID=4326;\s*)?POINT\s*\(\s*([-+.\deE]+)\s+([-+.\deE]+)\s*\)$/i.exec(value.trim());
        if (match) {
            const wkt = point(match[1], match[2]);
            if (wkt)
                return wkt;
        }
    }
    return undefined;
}
//# sourceMappingURL=vector-payload.js.map