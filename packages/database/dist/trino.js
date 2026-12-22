import { batchBufferedQueryResult, throwIfQueryAborted, } from "./adapter.js";
import { uniqueColumns } from "./result-columns.js";
const WEB_PREVIEW_MAX_ROWS = 1_000;
function quoteIdent(name) {
    return `"${name.replaceAll('"', '""')}"`;
}
export class TrinoAdapter {
    config;
    baseUrl;
    user;
    constructor(config) {
        this.config = config;
        const scheme = config.ssl ? "https" : "http";
        const port = config.port ?? 8080;
        this.baseUrl = `${scheme}://${config.host}:${port}`;
        this.user = config.user?.trim() || "db-studio";
    }
    headers() {
        const out = { "X-Trino-User": this.user };
        if (this.config.catalog?.trim())
            out["X-Trino-Catalog"] = this.config.catalog.trim();
        if (this.config.schema?.trim())
            out["X-Trino-Schema"] = this.config.schema.trim();
        if (this.config.password) {
            out.Authorization = `Basic ${Buffer.from(`${this.user}:${this.config.password}`, "utf8").toString("base64")}`;
        }
        return out;
    }
    async testConnection() {
        const resp = await fetch(`${this.baseUrl}/v1/info`, { headers: this.headers() });
        const text = await resp.text();
        if (!resp.ok)
            throw new Error(`Trino HTTP ${resp.status}: ${text}`);
        const parsed = JSON.parse(text);
        return {
            database: this.config.catalog ?? "default",
            serverVersion: `Trino ${parsed.nodeVersion?.version ?? "unknown"}`,
        };
    }
    async query(sql, _parameters = [], options = {}) {
        throwIfQueryAborted(options.signal);
        const clean = sql.trim().replace(/;+\s*$/, "");
        if (!clean)
            throw new Error("SQL statement is empty.");
        const maxRows = options.preview ? WEB_PREVIEW_MAX_ROWS : Number.MAX_SAFE_INTEGER;
        const started = Date.now();
        const firstResp = await fetch(`${this.baseUrl}/v1/statement`, {
            method: "POST",
            headers: this.headers(),
            body: clean,
            signal: options.signal,
        });
        const firstText = await firstResp.text();
        if (!firstResp.ok)
            throw new Error(`Trino HTTP ${firstResp.status}: ${firstText}`);
        let page = JSON.parse(firstText);
        let columns = [];
        const rows = [];
        let hasMore = false;
        while (true) {
            if (page.error) {
                throw new Error(page.error.message ?? "Trino query failed.");
            }
            if (columns.length === 0 && page.columns) {
                columns = uniqueColumns(page.columns.map((c) => c.name));
            }
            if (Array.isArray(page.data)) {
                for (const item of page.data) {
                    if (rows.length >= maxRows) {
                        hasMore = true;
                        break;
                    }
                    const rec = {};
                    for (let i = 0; i < columns.length; i += 1) {
                        rec[columns[i]] = item[i] ?? null;
                    }
                    rows.push(rec);
                }
            }
            if (hasMore) {
                if (page.nextUri) {
                    void fetch(page.nextUri, { method: "DELETE", headers: this.headers() }).catch(() => { });
                }
                break;
            }
            if (!page.nextUri)
                break;
            throwIfQueryAborted(options.signal);
            const nextResp = await fetch(page.nextUri, { headers: this.headers(), signal: options.signal });
            const nextText = await nextResp.text();
            if (!nextResp.ok)
                throw new Error(`Trino page HTTP ${nextResp.status}: ${nextText}`);
            page = JSON.parse(nextText);
        }
        return {
            columns,
            rows,
            rowCount: rows.length,
            command: `SELECT ${rows.length}`,
            ...(hasMore ? { preview: { hasMore: true, omittedRows: 0, omittedCells: 0 } } : {}),
            metrics: {
                startTime: new Date(started),
                endTime: new Date(),
                duration: Date.now() - started,
                rowCount: rows.length,
                status: "success",
            },
        };
    }
    async *queryStream(sql, parameters = [], options = {}) {
        const result = await this.query(sql, parameters, { signal: options.signal, preview: false });
        yield* batchBufferedQueryResult(result, options);
    }
    async cancelQuery(queryId) {
        const resp = await fetch(`${this.baseUrl}/v1/query/${encodeURIComponent(queryId.trim())}`, {
            method: "DELETE",
            headers: this.headers(),
        });
        if (!resp.ok && resp.status !== 404) {
            throw new Error(`Trino cancel failed: HTTP ${resp.status}`);
        }
    }
    async updateRows() {
        throw new Error("Trino is read-only for row-level edits.");
    }
    async listDatabases() {
        const res = await this.query("SHOW CATALOGS");
        return res.rows.map((r) => String(Object.values(r)[0] ?? ""));
    }
    async listSchemas() {
        const res = await this.query("SHOW SCHEMAS");
        return res.rows.map((r) => String(Object.values(r)[0] ?? ""));
    }
    async listTables(schema = this.config.schema ?? "default") {
        const res = await this.query(`SHOW TABLES FROM ${quoteIdent(schema)}`);
        return res.rows.map((r) => ({
            schema,
            name: String(Object.values(r)[0] ?? ""),
            type: "table",
        }));
    }
    async findTable(table, schema = this.config.schema ?? "default") {
        const tables = await this.listTables(schema);
        return tables.find((t) => t.name === table);
    }
    async listTablePartitions() {
        return [];
    }
    async listFunctions() {
        return [];
    }
    async getTableColumns(table, schema = this.config.schema ?? "default") {
        const res = await this.query(`DESCRIBE ${quoteIdent(schema)}.${quoteIdent(table)}`);
        return res.rows.map((r, idx) => ({
            name: String(r.Column ?? ""),
            dataType: String(r.Type ?? "varchar"),
            nullable: true,
            defaultValue: null,
            primaryKey: false,
            ordinalPosition: idx + 1,
        }));
    }
    async getTableForeignKeys() {
        return [];
    }
    async getTableIndexes() {
        return [];
    }
    async readTable(table, schema = this.config.schema ?? "default") {
        return this.query(`SELECT * FROM ${quoteIdent(schema)}.${quoteIdent(table)} LIMIT ${WEB_PREVIEW_MAX_ROWS}`, [], {
            preview: true,
        });
    }
    async readTablePage() {
        throw new Error("Trino does not support OLTP table transfer pages.");
    }
    async createTable(_table, _columns) {
        throw new Error("Trino DDL creation is not supported via the table importer.");
    }
    async insertRows() {
        throw new Error("Trino bulk row insertion is not supported via the table importer.");
    }
    async close() { }
}
//# sourceMappingURL=trino.js.map