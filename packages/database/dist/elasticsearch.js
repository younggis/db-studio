import { batchBufferedQueryResult, throwIfQueryAborted, } from "./adapter.js";
const WEB_PREVIEW_MAX_ROWS = 1_000;
export class ElasticsearchAdapter {
    config;
    baseUrl;
    constructor(config) {
        this.config = config;
        const scheme = config.ssl ? "https" : "http";
        const port = config.port ?? 9200;
        this.baseUrl = `${scheme}://${config.host}:${port}`;
    }
    headers(contentType = "application/json") {
        const out = { "Content-Type": contentType };
        if (this.config.apiKey?.trim()) {
            out.Authorization = `ApiKey ${this.config.apiKey.trim()}`;
        }
        else if (this.config.user?.trim()) {
            out.Authorization = `Basic ${Buffer.from(`${this.config.user}:${this.config.password ?? ""}`, "utf8").toString("base64")}`;
        }
        return out;
    }
    async testConnection() {
        const resp = await fetch(`${this.baseUrl}/`, { headers: this.headers() });
        const text = await resp.text();
        if (!resp.ok)
            throw new Error(`Elasticsearch HTTP ${resp.status}: ${text}`);
        const parsed = JSON.parse(text);
        return {
            database: parsed.cluster_name ?? "elasticsearch",
            serverVersion: `Elasticsearch ${parsed.version?.number ?? "unknown"}`,
        };
    }
    async query(input, _parameters = [], options = {}) {
        throwIfQueryAborted(options.signal);
        const trimmed = input.trim();
        if (!trimmed)
            throw new Error("Elasticsearch query is empty.");
        const maxRows = options.preview ? WEB_PREVIEW_MAX_ROWS : 10_000;
        if (trimmed.startsWith("{")) {
            return this.executeDsl(trimmed, maxRows, options.signal);
        }
        return this.executeSql(trimmed, maxRows, options.signal);
    }
    async executeDsl(dslJson, maxRows, signal) {
        const started = Date.now();
        const body = JSON.parse(dslJson);
        const index = typeof body.index === "string" && body.index.trim()
            ? body.index.trim()
            : this.config.defaultIndex?.trim() || "_all";
        delete body.index;
        const requestedSize = typeof body.size === "number" ? body.size : maxRows;
        body.size = Math.min(Math.max(1, requestedSize), maxRows);
        const resp = await fetch(`${this.baseUrl}/${encodeURIComponent(index)}/_search`, {
            method: "POST",
            headers: this.headers(),
            body: JSON.stringify(body),
            signal,
        });
        const text = await resp.text();
        if (!resp.ok)
            throw new Error(`Elasticsearch _search HTTP ${resp.status}: ${text}`);
        const parsed = JSON.parse(text);
        const total = typeof parsed.hits?.total === "number"
            ? parsed.hits.total
            : parsed.hits?.total?.value ?? 0;
        const hits = parsed.hits?.hits ?? [];
        const columns = ["_id"];
        const rows = [];
        for (const hit of hits.slice(0, maxRows)) {
            const row = { _id: hit._id ?? null };
            if (hit._source && typeof hit._source === "object") {
                for (const [k, v] of Object.entries(hit._source)) {
                    if (!columns.includes(k))
                        columns.push(k);
                    row[k] = v;
                }
            }
            rows.push(row);
        }
        const hasMore = total > rows.length;
        return {
            columns,
            rows,
            rowCount: rows.length,
            command: `ES SEARCH ${rows.length}`,
            ...(hasMore ? { preview: { hasMore: true, omittedRows: total - rows.length, omittedCells: 0 } } : {}),
            metrics: {
                startTime: new Date(started),
                endTime: new Date(),
                duration: Date.now() - started,
                rowCount: rows.length,
                status: "success",
            },
        };
    }
    async executeSql(sql, maxRows, signal) {
        const started = Date.now();
        const resp = await fetch(`${this.baseUrl}/_sql?format=json`, {
            method: "POST",
            headers: this.headers(),
            body: JSON.stringify({
                query: sql.replace(/;+\s*$/, ""),
                fetch_size: Math.min(Math.max(1, maxRows), 10_000),
            }),
            signal,
        });
        const text = await resp.text();
        if (!resp.ok)
            throw new Error(`Elasticsearch _sql HTTP ${resp.status}: ${text}`);
        const parsed = JSON.parse(text);
        const columns = (parsed.columns ?? []).map((c) => c.name);
        const rawRows = parsed.rows ?? [];
        const rows = rawRows.slice(0, maxRows).map((arr) => {
            const rec = {};
            columns.forEach((col, i) => {
                rec[col] = arr[i] ?? null;
            });
            return rec;
        });
        const hasMore = Boolean(parsed.cursor) || rawRows.length > maxRows;
        return {
            columns,
            rows,
            rowCount: rows.length,
            command: `ES SQL ${rows.length}`,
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
    async bulkIndex(index, docs, refresh = false) {
        if (docs.length === 0)
            return 0;
        const lines = [];
        for (const doc of docs) {
            const action = {};
            if (typeof doc._id === "string" && doc._id)
                action._id = doc._id;
            lines.push(JSON.stringify({ index: action }));
            const copy = { ...doc };
            delete copy._id;
            lines.push(JSON.stringify(copy));
        }
        const qs = refresh ? "?refresh=true" : "";
        const resp = await fetch(`${this.baseUrl}/${encodeURIComponent(index)}/_bulk${qs}`, {
            method: "POST",
            headers: this.headers("application/x-ndjson"),
            body: `${lines.join("\n")}\n`,
        });
        const text = await resp.text();
        if (!resp.ok)
            throw new Error(`Elasticsearch _bulk HTTP ${resp.status}: ${text}`);
        const parsed = JSON.parse(text);
        if (parsed.errors) {
            const reason = parsed.items?.find((it) => it.index?.error?.reason)?.index?.error?.reason ?? "Bulk indexing failed";
            throw new Error(`Elasticsearch _bulk error: ${reason}`);
        }
        return docs.length;
    }
    async *queryStream(sql, parameters = [], options = {}) {
        const result = await this.query(sql, parameters, { signal: options.signal, preview: false });
        yield* batchBufferedQueryResult(result, options);
    }
    async updateRows() {
        throw new Error("Elasticsearch does not support SQL row-level UPDATE transactions.");
    }
    async listDatabases() {
        return ["indices"];
    }
    async listSchemas() {
        return ["indices"];
    }
    async listTables() {
        const resp = await fetch(`${this.baseUrl}/_cat/indices?format=json&h=index,docs.count`, { headers: this.headers() });
        const text = await resp.text();
        if (!resp.ok)
            throw new Error(`Elasticsearch _cat/indices HTTP ${resp.status}: ${text}`);
        const items = JSON.parse(text);
        return items
            .filter((it) => it.index && !it.index.startsWith("."))
            .map((it) => ({ schema: "indices", name: it.index, type: "table" }))
            .sort((a, b) => a.name.localeCompare(b.name));
    }
    async findTable(index) {
        const list = await this.listTables();
        return list.find((t) => t.name === index);
    }
    async listTablePartitions() {
        return [];
    }
    async listFunctions() {
        return [];
    }
    async getTableColumns(index) {
        const resp = await fetch(`${this.baseUrl}/${encodeURIComponent(index)}/_mapping`, { headers: this.headers() });
        const text = await resp.text();
        if (!resp.ok)
            throw new Error(`Elasticsearch _mapping HTTP ${resp.status}: ${text}`);
        const parsed = JSON.parse(text);
        const cols = [{
                name: "_id",
                dataType: "keyword",
                nullable: false,
                defaultValue: null,
                primaryKey: true,
                ordinalPosition: 1,
            }];
        const walk = (prefix, props) => {
            for (const [key, spec] of Object.entries(props)) {
                const full = prefix ? `${prefix}.${key}` : key;
                const s = spec;
                if (s.properties && typeof s.properties === "object") {
                    walk(full, s.properties);
                }
                else {
                    cols.push({
                        name: full,
                        dataType: s.type ?? "object",
                        nullable: true,
                        defaultValue: null,
                        primaryKey: false,
                        ordinalPosition: cols.length + 1,
                    });
                }
            }
        };
        for (const val of Object.values(parsed)) {
            if (val.mappings?.properties)
                walk("", val.mappings.properties);
        }
        return cols;
    }
    async getTableForeignKeys() {
        return [];
    }
    async getTableIndexes() {
        return [];
    }
    async readTable(index) {
        return this.executeDsl(JSON.stringify({ index, query: { match_all: {} }, size: WEB_PREVIEW_MAX_ROWS }), WEB_PREVIEW_MAX_ROWS);
    }
    async readTablePage() {
        throw new Error("Elasticsearch does not support OLTP table transfer pages.");
    }
    async createTable() {
        throw new Error("Use bulkIndex() to create and populate Elasticsearch indices.");
    }
    async insertRows(index, columns, rows) {
        const docs = rows.map((vals) => {
            const doc = {};
            columns.forEach((col, i) => {
                doc[col] = vals[i] ?? null;
            });
            return doc;
        });
        return this.bulkIndex(index, docs, true);
    }
    async close() { }
    async importGeoJsonFeatures(index, featureCollection, geoField = "geometry", geoType = "geo_shape", createMapping = true, refresh = true) {
        const features = featureCollection.features ?? [];
        if (features.length === 0)
            return 0;
        if (createMapping) {
            const head = await fetch(`${this.baseUrl}/${encodeURIComponent(index)}`, { method: "HEAD", headers: this.headers() });
            if (!head.ok) {
                const put = await fetch(`${this.baseUrl}/${encodeURIComponent(index)}`, {
                    method: "PUT",
                    headers: this.headers(),
                    body: JSON.stringify({ mappings: { properties: { [geoField]: { type: geoType } } } }),
                });
                if (!put.ok)
                    throw new Error(`Elasticsearch create mapping HTTP ${put.status}: ${await put.text()}`);
            }
        }
        const docs = features.map((feat, idx) => {
            const doc = {
                _id: feat.id !== undefined ? String(feat.id) : `feat-${idx + 1}`,
                ...(feat.properties ?? {}),
            };
            if (feat.geometry) {
                if (geoType === "geo_point") {
                    if (feat.geometry.type !== "Point") {
                        throw new Error(`geo_point only supports Point geometry, got: ${feat.geometry.type}`);
                    }
                    const [lon, lat] = feat.geometry.coordinates;
                    doc[geoField] = { lat, lon };
                }
                else {
                    if (feat.geometry.type === "Polygon") {
                        const rings = feat.geometry.coordinates;
                        for (const ring of rings) {
                            const first = ring[0];
                            const last = ring[ring.length - 1];
                            if (ring.length < 4 || !first || !last || first[0] !== last[0] || first[1] !== last[1]) {
                                throw new Error("Polygon linear ring must be closed with at least 4 vertices.");
                            }
                        }
                    }
                    doc[geoField] = feat.geometry;
                }
            }
            return doc;
        });
        return this.bulkIndex(index, docs, refresh);
    }
}
//# sourceMappingURL=elasticsearch.js.map