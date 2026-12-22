import { batchBufferedQueryResult, isTableListTruncated, normalizeTableListLimit, throwIfQueryAborted, } from "./adapter.js";
import { uniqueColumns } from "./result-columns.js";
const WEB_PREVIEW_MAX_ROWS = 1_000;
function escapeSqlStr(value) {
    return value.replaceAll("\\", "\\\\").replaceAll("'", "\\'");
}
function quoteIdent(name) {
    return `\`${name.replaceAll("`", "``")}\``;
}
function isResultQuery(sql) {
    const first = sql.trimStart().split(/\s+/, 1)[0]?.toUpperCase() ?? "";
    return ["SELECT", "WITH", "SHOW", "DESCRIBE", "DESC", "EXISTS", "EXPLAIN"].includes(first);
}
function hasExplicitFormat(sql) {
    return /\sFORMAT\s+/i.test(sql);
}
export class ClickHouseAdapter {
    config;
    baseUrl;
    authHeader;
    database;
    constructor(config) {
        this.config = config;
        const scheme = config.ssl ? "https" : "http";
        const port = config.port ?? 8123;
        this.baseUrl = `${scheme}://${config.host}:${port}`;
        const user = config.user?.trim() || "default";
        const password = config.password ?? "";
        this.authHeader = `Basic ${Buffer.from(`${user}:${password}`, "utf8").toString("base64")}`;
        this.database = config.database?.trim() || "default";
    }
    async postSql(sql, opts = {}) {
        const params = new URLSearchParams();
        const db = opts.database?.trim() || this.database;
        if (db)
            params.set("database", db);
        if (opts.queryId)
            params.set("query_id", opts.queryId);
        if (opts.maxResultRows !== undefined) {
            params.set("max_result_rows", String(opts.maxResultRows));
            params.set("result_overflow_mode", "break");
        }
        const resp = await fetch(`${this.baseUrl}/?${params.toString()}`, {
            method: "POST",
            headers: { Authorization: this.authHeader, "Content-Type": "text/plain; charset=utf-8" },
            body: sql,
            signal: opts.signal,
        });
        const text = await resp.text();
        if (!resp.ok) {
            throw new Error(`ClickHouse HTTP ${resp.status}: ${text.trim()}`);
        }
        return text;
    }
    async testConnection() {
        const version = (await this.postSql("SELECT version()")).trim();
        return { database: this.database, serverVersion: `ClickHouse ${version}` };
    }
    async query(sql, _parameters = [], options = {}) {
        throwIfQueryAborted(options.signal);
        const clean = sql.trim().replace(/;+\s*$/, "");
        if (!clean)
            throw new Error("SQL statement is empty.");
        const returnsRows = isResultQuery(clean);
        const requestSql = returnsRows && !hasExplicitFormat(clean) ? `${clean} FORMAT JSONCompact` : clean;
        const cap = options.preview ? WEB_PREVIEW_MAX_ROWS : undefined;
        const started = Date.now();
        const body = await this.postSql(requestSql, {
            maxResultRows: cap !== undefined ? cap + 1 : undefined,
            signal: options.signal,
        });
        if (!returnsRows) {
            return {
                columns: [],
                rows: [],
                rowCount: 0,
                command: "OK",
                metrics: {
                    startTime: new Date(started),
                    endTime: new Date(),
                    duration: Date.now() - started,
                    rowCount: 0,
                    status: "success",
                },
            };
        }
        let parsed;
        try {
            parsed = JSON.parse(body);
        }
        catch {
            return {
                columns: ["result"],
                rows: [{ result: body }],
                rowCount: 1,
                command: "SELECT",
            };
        }
        const columns = uniqueColumns((parsed.meta ?? []).map((m) => m.name));
        const data = Array.isArray(parsed.data) ? parsed.data : [];
        const maxRows = cap ?? data.length;
        const rows = [];
        let hasMore = false;
        let omittedRows = 0;
        for (const item of data) {
            if (rows.length >= maxRows) {
                hasMore = true;
                omittedRows += 1;
                continue;
            }
            const record = {};
            if (Array.isArray(item)) {
                for (let i = 0; i < columns.length; i += 1) {
                    record[columns[i]] = item[i] ?? null;
                }
            }
            else if (item && typeof item === "object") {
                const obj = item;
                for (const col of columns) {
                    record[col] = obj[col] ?? null;
                }
            }
            rows.push(record);
        }
        if ((parsed.rows_before_limit_at_least ?? 0) > rows.length) {
            hasMore = true;
        }
        return {
            columns,
            rows,
            rowCount: rows.length,
            command: `SELECT ${rows.length}`,
            ...(hasMore ? { preview: { hasMore: true, omittedRows, omittedCells: 0 } } : {}),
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
        const qid = queryId.trim();
        if (!qid)
            throw new Error("queryId is required.");
        await this.postSql(`KILL QUERY WHERE query_id = '${escapeSqlStr(qid)}' SYNC`);
    }
    async bulkInsertJsonEachRow(schema, table, rows) {
        if (rows.length === 0)
            return 0;
        const target = schema.trim() ? `${quoteIdent(schema)}.${quoteIdent(table)}` : quoteIdent(table);
        const lines = rows.map((r) => JSON.stringify(r)).join("\n");
        await this.postSql(`INSERT INTO ${target} FORMAT JSONEachRow\n${lines}\n`, { database: schema });
        return rows.length;
    }
    async updateRows(_statements) {
        throw new Error("ClickHouse does not support OLTP row-level UPDATE transactions.");
    }
    async listDatabases() {
        const res = await this.query("SELECT name FROM system.databases ORDER BY name");
        return res.rows.map((r) => String(r.name ?? ""));
    }
    async listSchemas() {
        return this.listDatabases();
    }
    async listTables(schema = this.database, options = {}) {
        const limit = normalizeTableListLimit(options.limit);
        const limClause = limit > 0 ? ` LIMIT ${limit}` : "";
        const res = await this.query(`SELECT name, engine FROM system.tables WHERE database = '${escapeSqlStr(schema)}' ORDER BY name${limClause}`);
        void isTableListTruncated(res.rows.length, limit);
        return res.rows.map((r) => ({
            schema,
            name: String(r.name ?? ""),
            type: String(r.engine ?? "").toLowerCase().includes("view") ? "view" : "table",
        }));
    }
    async findTable(table, schema = this.database) {
        const res = await this.query(`SELECT name, engine FROM system.tables WHERE database = '${escapeSqlStr(schema)}' AND name = '${escapeSqlStr(table)}' LIMIT 1`);
        const row = res.rows[0];
        if (!row)
            return undefined;
        return {
            schema,
            name: String(row.name ?? ""),
            type: String(row.engine ?? "").toLowerCase().includes("view") ? "view" : "table",
        };
    }
    async listTablePartitions() {
        return [];
    }
    async listFunctions() {
        return [];
    }
    async getTableColumns(table, schema = this.database) {
        const res = await this.query(`SELECT name, type, default_expression, is_in_primary_key, position FROM system.columns WHERE database = '${escapeSqlStr(schema)}' AND table = '${escapeSqlStr(table)}' ORDER BY position`);
        return res.rows.map((r, idx) => {
            const dataType = String(r.type ?? "String");
            const def = String(r.default_expression ?? "");
            return {
                name: String(r.name ?? ""),
                dataType,
                nullable: dataType.startsWith("Nullable("),
                defaultValue: def || null,
                primaryKey: Number(r.is_in_primary_key ?? 0) !== 0,
                ordinalPosition: Number(r.position ?? idx + 1),
            };
        });
    }
    async getTableForeignKeys() {
        return [];
    }
    async getTableIndexes() {
        return [];
    }
    async readTable(table, schema = this.database) {
        return this.query(`SELECT * FROM ${quoteIdent(schema)}.${quoteIdent(table)} LIMIT ${WEB_PREVIEW_MAX_ROWS}`, [], {
            preview: true,
        });
    }
    async readTablePage() {
        throw new Error("ClickHouse does not support OLTP keyset table transfer pages.");
    }
    async createTable(table, columns, schema = this.database) {
        const typeMap = {
            text: "String",
            integer: "Int64",
            real: "Float64",
            boolean: "Bool",
            date: "Date",
            time: "String",
            datetime: "DateTime64(3)",
            json: "String",
            binary: "String",
        };
        const defs = columns.map((c) => `${quoteIdent(c.name)} ${typeMap[c.type]}`);
        const orderBy = columns[0] ? quoteIdent(columns[0].name) : "tuple()";
        await this.query(`CREATE TABLE ${quoteIdent(schema)}.${quoteIdent(table)} (${defs.join(", ")}) ENGINE = MergeTree() ORDER BY ${orderBy}`);
    }
    async insertRows(table, columns, rows, schema = this.database) {
        const objects = rows.map((vals) => {
            const obj = {};
            columns.forEach((col, i) => {
                obj[col] = vals[i] ?? null;
            });
            return obj;
        });
        return this.bulkInsertJsonEachRow(schema, table, objects);
    }
    async close() { }
    async importGeoJsonFeatures(schema, table, featureCollection, mode = "wkt", createTable = true) {
        const features = featureCollection.features ?? [];
        if (features.length === 0)
            return 0;
        const toWkt = (geom) => {
            if (!geom)
                return null;
            const ring = (r) => `(${r.map((c) => { const p = c; return `${p[0]} ${p[1]}`; }).join(", ")})`;
            if (geom.type === "Point") {
                const p = geom.coordinates;
                return `POINT(${p[0]} ${p[1]})`;
            }
            if (geom.type === "LineString")
                return `LINESTRING${ring(geom.coordinates)}`;
            if (geom.type === "Polygon")
                return `POLYGON(${geom.coordinates.map(ring).join(", ")})`;
            return null;
        };
        const propKeys = [];
        const rows = [];
        features.forEach((feat, idx) => {
            const row = { id: idx + 1 };
            for (const [k, v] of Object.entries(feat.properties ?? {})) {
                if (k === "id")
                    continue;
                if (!propKeys.includes(k))
                    propKeys.push(k);
                row[k] = v === null || v === undefined ? null : typeof v === "string" ? v : JSON.stringify(v);
            }
            if (mode === "wkt")
                row.geom_wkt = toWkt(feat.geometry) ?? "";
            if (mode === "geojson")
                row.geom_geojson = feat.geometry ? JSON.stringify(feat.geometry) : "";
            if (mode === "lon-lat" && feat.geometry?.type === "Point") {
                const p = feat.geometry.coordinates;
                row.lon = p[0];
                row.lat = p[1];
            }
            rows.push(row);
        });
        if (createTable) {
            const defs = ["`id` UInt64", ...propKeys.map((k) => `${quoteIdent(k)} Nullable(String)`)];
            if (mode === "wkt")
                defs.push("`geom_wkt` String");
            if (mode === "geojson")
                defs.push("`geom_geojson` String");
            if (mode === "lon-lat")
                defs.push("`lon` Float64", "`lat` Float64");
            const target = schema.trim() ? `${quoteIdent(schema)}.${quoteIdent(table)}` : quoteIdent(table);
            await this.postSql(`CREATE TABLE IF NOT EXISTS ${target} (${defs.join(", ")}) ENGINE = MergeTree() ORDER BY \`id\``, { database: schema });
        }
        return this.bulkInsertJsonEachRow(schema, table, rows);
    }
}
//# sourceMappingURL=clickhouse.js.map