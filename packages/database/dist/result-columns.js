// Reserve explicit aliases before assigning suffixes to duplicate labels.
export function uniqueColumns(names) {
    const used = new Set(names);
    const next = new Map();
    return names.map(name => {
        let suffix = next.get(name);
        if (suffix === undefined) {
            next.set(name, 1);
            return name;
        }
        while (used.has(name + "_" + suffix))
            suffix++;
        const alias = name + "_" + suffix;
        used.add(alias);
        next.set(name, suffix + 1);
        return alias;
    });
}
export function resultRow(columns, raw) {
    if (!Array.isArray(raw))
        return raw;
    const row = Object.create(null);
    for (let i = 0; i < columns.length; i++)
        row[columns[i]] = raw[i];
    return row;
}
//# sourceMappingURL=result-columns.js.map