export const previewProbe = 1001;
// Limit only single, unadorned reads. Keep procedures, locks, writes,
// user functions, dialect-specific quoting and existing pagination intact.
export function boundedPreviewSql(engine, sql) {
    const text = sql.trim().replace(/;$/, "").trimEnd();
    if (!/^select\s/i.test(text) || /;|--|\/\*|#|\\|@|\$[^0-9]|['\x60]/.test(text))
        return;
    if (/\b(?:into|update|insert|delete|merge|call|lock|for|top|offset|limit|fetch|option|next|nextval|union|except|intersect|procedure|outfile|share|sql_calc_found_rows)\b/i.test(text))
        return;
    const checked = engine === "postgres" ? text.replace(/\bgenerate_series\s*\(/ig, " ")
        : engine === "sqlite" ? text.replace(/\bjson_each\s*\(/ig, " ") : text;
    if (/[\w"\]]\s*\(/.test(checked))
        return;
    if (engine === "sqlserver") {
        if (/^select\s+(distinct|all)\b/i.test(text))
            return;
        return text.replace(/^select/i, "SELECT TOP (" + previewProbe + ")");
    }
    if (engine === "oracle")
        return text + "\nFETCH FIRST " + previewProbe + " ROWS ONLY";
    if (engine && ["sqlite", "postgres", "mysql", "mariadb"].includes(engine))
        return text + "\nLIMIT " + previewProbe;
}
//# sourceMappingURL=preview-query.js.map