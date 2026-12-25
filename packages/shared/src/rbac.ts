import type { DatabaseEngine } from "./index.js";
import { getCommercialCapabilities } from "./commercial-capabilities.js";

export interface PrivilegeDiff {
  principal: string;
  schema: string;
  table: string;
  grants: string[];
  revokes: string[];
}

function quoteIdent(engine: DatabaseEngine, name: string): string {
  if (engine === "mysql" || engine === "mariadb" || engine === "oceanbase" || engine === "tidb") {
    return `\`${name.replaceAll("`", "``")}\``;
  }
  if (engine === "sqlserver") return `[${name.replaceAll("]", "]]")}]`;
  return `"${name.replaceAll('"', '""')}"`;
}

export function buildGrantRevokeSql(engine: DatabaseEngine, diff: PrivilegeDiff): string {
  if (getCommercialCapabilities(engine).rbacLevel !== "full-sql-rbac") {
    throw new Error(`${engine} only supports read-only RBAC review or has no SQL RBAC.`);
  }
  const target = diff.schema.trim()
    ? `${quoteIdent(engine, diff.schema)}.${quoteIdent(engine, diff.table)}`
    : quoteIdent(engine, diff.table);
  const principal = engine === "mysql" || engine === "mariadb" || engine === "oceanbase" || engine === "tidb"
    ? (diff.principal.includes("@") ? diff.principal : `'${diff.principal.replaceAll("'", "''")}'@'%'`)
    : quoteIdent(engine, diff.principal);
  const lines: string[] = [];
  if (diff.grants.length > 0) lines.push(`GRANT ${diff.grants.join(", ")} ON ${target} TO ${principal};`);
  if (diff.revokes.length > 0) lines.push(`REVOKE ${diff.revokes.join(", ")} ON ${target} FROM ${principal};`);
  return lines.join("\n");
}
