import { getCommercialCapabilities } from "./commercial-capabilities.js";
function quoteIdent(engine, name) {
    if (engine === "mysql"
        || engine === "mariadb"
        || engine === "doris"
        || engine === "starrocks"
        || engine === "oceanbase" || engine === "tidb"
        || engine === "clickhouse")
        return `\`${name.replaceAll("`", "``")}\``;
    if (engine === "sqlserver")
        return `[${name.replaceAll("]", "]]")}]`;
    return `"${name.replaceAll('"', '""')}"`;
}
function sqlLiteral(engine, val) {
    if (val === null || val === undefined)
        return "NULL";
    if (typeof val === "boolean") {
        if (engine === "sqlite" || engine === "oracle" || engine === "dm8")
            return val ? "1" : "0";
        return val ? "TRUE" : "FALSE";
    }
    if (typeof val === "number")
        return Number.isFinite(val) ? String(val) : "NULL";
    if (typeof val === "string")
        return `'${val.replaceAll("'", "''")}'`;
    return `'${JSON.stringify(val).replaceAll("'", "''")}'`;
}
export function exportSqlInserts(engine, schema, table, result, batchSize = 50) {
    if (!getCommercialCapabilities(engine).supportsSqlInsertExport) {
        throw new Error(`${engine} does not support SQL INSERT export; use NDJSON/JSON instead.`);
    }
    if (result.columns.length === 0 || result.rows.length === 0)
        return "";
    const target = !schema.trim() || engine === "sqlite" || engine === "elasticsearch"
        ? quoteIdent(engine, table)
        : `${quoteIdent(engine, schema)}.${quoteIdent(engine, table)}`;
    const cols = result.columns.map((c) => quoteIdent(engine, c)).join(", ");
    const singleRow = engine === "oracle" || engine === "dm8";
    const step = singleRow ? 1 : Math.min(Math.max(1, batchSize), 500);
    const chunks = [];
    for (let i = 0; i < result.rows.length; i += step) {
        const slice = result.rows.slice(i, i + step);
        if (singleRow) {
            for (const row of slice) {
                const vals = result.columns.map((c) => sqlLiteral(engine, row[c])).join(", ");
                chunks.push(`INSERT INTO ${target} (${cols}) VALUES (${vals});\n`);
            }
        }
        else {
            const tuples = slice.map((row) => `(${result.columns.map((c) => sqlLiteral(engine, row[c])).join(", ")})`);
            chunks.push(`INSERT INTO ${target} (${cols}) VALUES\n  ${tuples.join(",\n  ")};\n`);
        }
    }
    return chunks.join("");
}
export function exportNdjson(result) {
    return result.rows.map((row) => JSON.stringify(row)).join("\n") + (result.rows.length ? "\n" : "");
}
export function exportMarkdown(result) {
    if (result.columns.length === 0)
        return "";
    const esc = (s) => s.replaceAll("|", "\\|").replaceAll("\n", " ");
    const head = `| ${result.columns.map(esc).join(" | ")} |`;
    const sep = `| ${result.columns.map(() => "---").join(" | ")} |`;
    const body = result.rows.map((row) => {
        const cells = result.columns.map((c) => {
            const v = row[c];
            if (v === null || v === undefined)
                return "NULL";
            return esc(typeof v === "string" ? v : JSON.stringify(v));
        });
        return `| ${cells.join(" | ")} |`;
    });
    return `${[head, sep, ...body].join("\n")}\n`;
}
//# sourceMappingURL=result-export.js.map