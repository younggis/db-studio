import { getCommercialCapabilities } from "./commercial-capabilities.js";
function quoteIdent(engine, name) {
    if (engine === "mysql" || engine === "mariadb" || engine === "oceanbase" || engine === "tidb") {
        return `\`${name.replaceAll("`", "``")}\``;
    }
    if (engine === "sqlserver")
        return `[${name.replaceAll("]", "]]")}]`;
    return `"${name.replaceAll('"', '""')}"`;
}
export function buildGrantRevokeSql(engine, diff) {
    if (getCommercialCapabilities(engine).rbacLevel !== "full-sql-rbac") {
        throw new Error(`${engine} only supports read-only RBAC review or has no SQL RBAC.`);
    }
    const target = diff.schema.trim()
        ? `${quoteIdent(engine, diff.schema)}.${quoteIdent(engine, diff.table)}`
        : quoteIdent(engine, diff.table);
    const principal = engine === "mysql" || engine === "mariadb" || engine === "oceanbase" || engine === "tidb"
        ? (diff.principal.includes("@") ? diff.principal : `'${diff.principal.replaceAll("'", "''")}'@'%'`)
        : quoteIdent(engine, diff.principal);
    const lines = [];
    if (diff.grants.length > 0)
        lines.push(`GRANT ${diff.grants.join(", ")} ON ${target} TO ${principal};`);
    if (diff.revokes.length > 0)
        lines.push(`REVOKE ${diff.revokes.join(", ")} ON ${target} FROM ${principal};`);
    return lines.join("\n");
}
//# sourceMappingURL=rbac.js.map