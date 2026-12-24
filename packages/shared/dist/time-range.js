/** Half-open intervals let adjacent time windows compose without duplicate samples. */
export function buildTimeRangeSql(engine, database, table, timeColumn, start, end, limit = 1000) {
    if (engine !== "tdengine" || !(start.getTime() < end.getTime()))
        throw new Error("Invalid time range");
    if (!Number.isSafeInteger(limit) || limit < 1 || limit > 1000)
        throw new Error("Invalid preview limit");
    const quote = (name) => {
        if (!name.trim() || /[\x00-\x1f`\\]/u.test(name))
            throw new Error("Invalid identifier");
        return "`" + name + "`";
    };
    const ts = timeColumn === "_rowts" ? "_rowts" : quote(timeColumn);
    return "SELECT * FROM " + quote(database) + "." + quote(table)
        + " WHERE " + ts + " >= '" + start.toISOString() + "' AND " + ts + " < '" + end.toISOString()
        + "' ORDER BY " + ts + " DESC LIMIT " + limit;
}
//# sourceMappingURL=time-range.js.map