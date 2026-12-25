/**
 * Tier 2 Declarative Spatial SQL validator & routing layer.
 * Aligned 1-to-1 with `crates/gis-agent/src/spatial_sql.rs`.
 */
const FORBIDDEN_KEYWORDS = new Set([
    "DROP",
    "DELETE",
    "INSERT",
    "UPDATE",
    "ALTER",
    "TRUNCATE",
    "CREATE",
    "REPLACE",
    "ATTACH",
    "DETACH",
    "PRAGMA",
    "VACUUM",
    "COPY",
    "GRANT",
    "REVOKE",
    "EXEC",
    "EXECUTE",
    "CALL",
    "LOAD_EXTENSION",
]);
function extractUnquotedUpperTokens(sql) {
    const tokens = [];
    let current = "";
    let inSingleQuote = false;
    for (let i = 0; i < sql.length; i += 1) {
        const ch = sql[i];
        if (ch === "'") {
            if (inSingleQuote && sql[i + 1] === "'") {
                i += 1;
            }
            else {
                inSingleQuote = !inSingleQuote;
            }
            if (current) {
                tokens.push(current.toUpperCase());
                current = "";
            }
            continue;
        }
        if (inSingleQuote)
            continue;
        if (/[A-Za-z0-9_]/.test(ch)) {
            current += ch;
        }
        else if (current) {
            tokens.push(current.toUpperCase());
            current = "";
        }
    }
    if (current)
        tokens.push(current.toUpperCase());
    return tokens;
}
/**
 * Quotes a SQL / OGR SQLite-dialect identifier, escaping embedded double quotes.
 */
export function quoteSqlIdentifier(name) {
    return `"${name.replace(/"/g, '""')}"`;
}
function readQuotedSqlToken(sql, start, quote) {
    let content = "";
    let i = start + 1;
    while (i < sql.length) {
        const ch = sql[i];
        if (ch === quote) {
            if (sql[i + 1] === quote) {
                content += quote;
                i += 2;
                continue;
            }
            return { content, end: i + 1 };
        }
        content += ch;
        i += 1;
    }
    return { content, end: sql.length };
}
/**
 * Rewrites logical handle ids (e.g. `L1`, `T1`) used as table references in a
 * Spatial SQL statement into the real layer names inside the source dataset.
 *
 * `ogr2ogr -dialect SQLite -sql` exposes layers only by their **layer name**
 * (`parcels`), never by the agent's logical handle id (`L1`). Without this
 * mapping an LLM-authored `SELECT ... FROM L1` fails with `no such table: L1`.
 *
 * Only bare identifiers (and `"quoted"` / `[bracketed]` / `` `backticked` ``
 * identifiers) are replaced; single-quoted string literals are copied verbatim
 * so data values such as 'L1' are never touched.
 */
export function rewriteSpatialSqlHandleReferences(sql, handleToLayerName, options = {}) {
    const quoteReplacement = options.quoteReplacement !== false;
    const aliases = new Map();
    for (const [handleId, layerName] of Object.entries(handleToLayerName)) {
        const key = handleId.trim().toUpperCase();
        const value = layerName.trim();
        if (key && value)
            aliases.set(key, value);
    }
    if (aliases.size === 0)
        return sql;
    let out = "";
    let i = 0;
    while (i < sql.length) {
        const ch = sql[i];
        if (ch === "'") {
            const token = readQuotedSqlToken(sql, i, "'");
            out += `'${token.content.replace(/'/g, "''")}'`;
            i = token.end;
            continue;
        }
        if (ch === '"' || ch === "`") {
            const token = readQuotedSqlToken(sql, i, ch);
            const mapped = aliases.get(token.content.trim().toUpperCase());
            out += mapped ? (quoteReplacement ? quoteSqlIdentifier(mapped) : mapped) : sql.slice(i, token.end);
            i = token.end;
            continue;
        }
        if (ch === "[") {
            const closing = sql.indexOf("]", i + 1);
            const end = closing === -1 ? sql.length : closing + 1;
            const content = sql.slice(i + 1, closing === -1 ? sql.length : closing);
            const mapped = aliases.get(content.trim().toUpperCase());
            out += mapped ? (quoteReplacement ? quoteSqlIdentifier(mapped) : mapped) : sql.slice(i, end);
            i = end;
            continue;
        }
        if (/[A-Za-z_]/.test(ch)) {
            let j = i + 1;
            while (j < sql.length && /[A-Za-z0-9_$]/.test(sql[j]))
                j += 1;
            const bare = sql.slice(i, j);
            const mapped = aliases.get(bare.toUpperCase());
            out += mapped ? (quoteReplacement ? quoteSqlIdentifier(mapped) : mapped) : bare;
            i = j;
            continue;
        }
        out += ch;
        i += 1;
    }
    return out;
}
export function validateSafeSpatialSql(rawSql, hasPostgisSource, referencedHandles) {
    const trimmed = rawSql.trim().replace(/;+\s*$/, "").trim();
    if (!trimmed) {
        throw new Error("空间 SQL 不能为空。");
    }
    if (trimmed.length > 16_000) {
        throw new Error("空间 SQL 超过 16,000 字符安全上限。");
    }
    if (trimmed.includes(";")) {
        throw new Error("空间 SQL 仅允许单条只读查询语句，禁止包含分号多语句。");
    }
    if (trimmed.includes("--") || trimmed.includes("/*") || trimmed.includes("*/")) {
        throw new Error("空间 SQL 禁止包含注释符号（-- 或 /* */），请提交干净的查询语句。");
    }
    const upper = trimmed.toUpperCase();
    const usesCte = /^WITH[\s\n\t]/.test(upper);
    const startsSelect = /^SELECT[\s\n\t]/.test(upper);
    if (!usesCte && !startsSelect) {
        throw new Error("空间 SQL 必须以 SELECT 或 WITH (CTE) 开头。");
    }
    for (const token of extractUnquotedUpperTokens(trimmed)) {
        if (FORBIDDEN_KEYWORDS.has(token)) {
            throw new Error(`空间 SQL 沙箱拦截：禁止使用写操作或管理关键字 \`${token}\`。`);
        }
    }
    return {
        normalizedSql: trimmed,
        engine: hasPostgisSource ? "postgis_pushdown" : "local_ogr_sqlite",
        usesCte,
        referencedHandles,
    };
}
//# sourceMappingURL=spatial-sql.js.map