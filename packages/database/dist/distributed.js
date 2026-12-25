import { MySqlAdapter } from "./mysql.js";
import { PostgresAdapter } from "./postgres.js";
import { normalizeTableListLimit } from "./adapter.js";
export class OceanBaseAdapter extends MySqlAdapter {
    // Keep user@tenant#cluster intact in mysql2. A normal tenant may only
    // see itself, and older installations may not expose this view at all.
    async listTenants() {
        return (await this.query("SELECT TENANT_ID AS id, TENANT_NAME AS name FROM oceanbase.DBA_OB_TENANTS ORDER BY TENANT_ID")).rows;
    }
    async testConnection() {
        const info = await super.testConnection();
        const tenants = await this.listTenants().catch(() => []);
        const names = tenants.slice(0, 5).map(row => row.name).join(", ");
        return { ...info, serverVersion: `OceanBase ${info.serverVersion}${names ? " · " + names : ""}` };
    }
}
export class GreenplumAdapter extends PostgresAdapter {
    get legacyCatalog() { return true; }
    async listTables(schema = "public", options = {}) {
        const limit = normalizeTableListLimit(options.limit);
        // information_schema works on GP5 (PG 8.3), where the modern PG
        // privilege predicates and declarative partition catalogs don't exist.
        const { rows } = await this.query(`SELECT table_name, table_type FROM information_schema.tables
       WHERE table_schema = $1 AND table_type IN ('BASE TABLE','VIEW')
       ORDER BY table_name${limit ? " LIMIT " + limit : ""}`, [schema]);
        return this.withDistribution(schema, rows.map(row => ({
            schema, name: String(row.table_name), type: row.table_type === "VIEW" ? "view" : "table",
        })));
    }
    async findTable(table, schema = "public") {
        const item = await super.findTable(table, schema);
        return item && (await this.withDistribution(schema, [item]))[0];
    }
    async withDistribution(schema, tables) {
        const names = tables.filter(item => item.type === "table").map(item => item.name);
        if (!names.length)
            return tables;
        const params = [schema, names];
        const from = `FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace`;
        const where = `WHERE n.nspname = $1 AND c.relname = ANY($2::text[])`;
        const policies = new Map();
        try {
            const modern = await this.query(`SELECT c.relname, pg_catalog.pg_get_table_distributedby(c.oid) AS policy ${from} ${where}`, params);
            for (const row of modern.rows) {
                if (typeof row.policy === "string" && row.policy.trim())
                    policies.set(String(row.relname), row.policy.trim());
            }
        }
        catch {
            // GP5 stores ordered attnums in a nullable smallint[]; only an
            // existing policy record with empty keys means random distribution.
            try {
                const legacy = await this.query(`SELECT c.relname, p.attrnums, a.attnum, a.attname ${from}
           JOIN pg_catalog.gp_distribution_policy p ON p.localoid = c.oid
           LEFT JOIN pg_catalog.pg_attribute a ON a.attrelid = c.oid AND a.attnum = ANY(p.attrnums)
           ${where}`, params);
                const grouped = new Map();
                for (const row of legacy.rows) {
                    const name = String(row.relname);
                    const item = grouped.get(name) ?? {
                        keys: row.attrnums === null ? [] : Array.isArray(row.attrnums) ? row.attrnums.map(Number) : [NaN],
                        columns: new Map(),
                    };
                    if (row.attname != null)
                        item.columns.set(Number(row.attnum), '"' + String(row.attname).replaceAll('"', '""') + '"');
                    grouped.set(name, item);
                }
                for (const [name, { keys, columns }] of grouped) {
                    if (keys.every(key => columns.has(key))) {
                        policies.set(name, keys.length ? `DISTRIBUTED BY (${keys.map(key => columns.get(key)).join(", ")})` : "DISTRIBUTED RANDOMLY");
                    }
                }
            }
            catch {
                // Restricted catalog access must not hide otherwise visible tables.
            }
        }
        return tables.map(item => policies.has(item.name) ? { ...item, distribution: policies.get(item.name) } : item);
    }
    async listFunctions(schema = "public") {
        const result = await this.query(`SELECT p.proname AS name, oidvectortypes(p.proargtypes) AS signature, format_type(p.prorettype, NULL) AS result
       FROM pg_catalog.pg_proc p JOIN pg_catalog.pg_namespace n ON n.oid = p.pronamespace
       WHERE n.nspname = $1 ORDER BY p.proname, signature`, [schema]);
        return result.rows.map(row => ({ schema, name: String(row.name), signature: String(row.signature), returnType: String(row.result) }));
    }
}
//# sourceMappingURL=distributed.js.map