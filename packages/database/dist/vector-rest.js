import { vectorPayloadPoint } from "@db-studio/shared";
import { batchBufferedQueryResult, normalizeTableListLimit, throwIfQueryAborted } from "./adapter.js";
import { readRestJson } from "./rest-json.js";
import { QueryPreview } from "./query-preview.js";
function object(value) {
    return value && typeof value === "object" && !Array.isArray(value) ? value : {};
}
function geometry(payload) {
    return vectorPayloadPoint(payload) ?? Object.values(payload).find(v => typeof v === "string" && /^\s*(?:MULTI)?(?:POINT|LINESTRING|POLYGON)\s*\(/i.test(v));
}
function column(name, dataType, comment, primaryKey = false) {
    return { name, dataType, comment, primaryKey, nullable: !primaryKey, defaultValue: null, ordinalPosition: 0 };
}
function collectionPath(name) {
    if (!name || name === "." || name === ".." || /[/\\\0]/.test(name))
        throw new Error("Invalid collection name");
    return "/collections/" + encodeURIComponent(name);
}
export class VectorRestAdapter {
    config;
    base;
    headers = { "Content-Type": "application/json" };
    qdrant;
    constructor(config) {
        this.config = config;
        this.qdrant = config.engine === "qdrant";
        if (!config.host || /[\s@/?#\\]/.test(config.host))
            throw new Error("Invalid vector database host");
        this.base = new URL((config.ssl ? "https://" : "http://") + config.host + ":" + (config.port ?? (this.qdrant ? 6333 : 19530))).origin;
        if (config.password) {
            if (this.qdrant)
                this.headers["api-key"] = config.password;
            else
                this.headers.Authorization = "Bearer " + (config.user ? config.user + ":" : "") + config.password;
        }
    }
    async request(path, input, signal) {
        const body = this.qdrant ? input : { ...input, dbName: this.config.database || "default" };
        const response = await fetch(this.base + (this.qdrant ? "" : "/v2/vectordb") + path, {
            headers: this.headers, method: body ? "POST" : "GET", body: JSON.stringify(body), redirect: "error", signal,
        });
        if (!response.ok) {
            await response.body?.cancel();
            throw new Error(this.config.engine + " HTTP " + response.status);
        }
        const json = await readRestJson(response, this.config.engine);
        if (this.qdrant ? json?.status !== "ok" : json?.code !== 0) {
            throw new Error(this.config.engine + ": " + (json?.message ?? json?.status?.error ?? "invalid response"));
        }
        const result = this.qdrant ? json.result : json.data;
        if (!result || typeof result !== "object")
            throw new Error("Missing vector database result");
        return result;
    }
    async listTables(schema = "Collections", options = {}) {
        const names = this.qdrant ? (await this.request("/collections")).collections.map((entry) => entry.name)
            : await this.request("/collections/list", {});
        const limit = normalizeTableListLimit(options.limit);
        return names.slice(0, limit || names.length).map(name => ({ schema, name: String(name), type: "table" }));
    }
    async findTable(name, schema = "Collections") {
        return (await this.listTables(schema, { limit: 0 })).find(item => item.name === name);
    }
    async testConnection() {
        await this.listTables();
        return { database: this.config.database || (this.qdrant ? "Collections" : "default"), serverVersion: this.qdrant ? "Qdrant REST" : "Milvus REST v2" };
    }
    async describe(name) {
        const columns = [];
        const indexes = [];
        if (this.qdrant) {
            const info = await this.request(collectionPath(name));
            const vectors = object(info.config?.params?.vectors);
            for (const [key, raw] of Object.entries(typeof vectors.size === "number" ? { "(default)": vectors } : vectors)) {
                const spec = object(raw);
                columns.push(column(key, "vector(" + spec.size + ")", String(spec.distance)));
            }
            const payload = new Map();
            for (const [field, raw] of Object.entries(info.payload_schema ?? {})) {
                const method = String(object(raw).data_type ?? raw);
                payload.set(field, method);
                indexes.push({ name: field, columns: [field], primaryKey: false, unique: false, method });
            }
            // Qdrant exposes only indexed payload keys in the collection schema.
            const sample = await this.request(collectionPath(name) + "/points/scroll", { limit: 8, with_payload: true, with_vector: false }).catch(() => undefined);
            for (const point of sample?.points ?? []) {
                for (const [key, value] of Object.entries(object(point.payload))) {
                    if (!payload.has(key) && value != null)
                        payload.set(key, Array.isArray(value) ? "array" : typeof value);
                }
            }
            for (const [key, type] of payload)
                columns.push(column(key, type, Object.hasOwn(info.payload_schema ?? {}, key) ? "Payload · 索引" : "Payload · 采样前 8 条"));
        }
        else {
            const info = await this.request("/collections/describe", { collectionName: name });
            for (const index of info.indexes ?? []) {
                indexes.push({ name: index.indexName, columns: [index.fieldName], primaryKey: false, unique: false, method: index.indexType ?? index.metricType });
            }
            for (const field of info.fields ?? []) {
                const key = field.name ?? field.fieldName;
                const type = String(field.type ?? field.dataType);
                const params = Array.isArray(field.params)
                    ? field.params.find((p) => p?.key === "dim")?.value
                    : undefined;
                const dim = params ?? field.params?.dim ?? field.typeParams?.dim ?? field.elementTypeParams?.dim ?? /\((\d+)\)/.exec(type)?.[1];
                const metric = info.indexes?.find((idx) => idx.fieldName === key)?.metricType;
                const vector = /^(Float|Float16|BFloat16)Vector/i.test(type);
                columns.push(column(key, vector ? (dim ? "vector(" + dim + ")" : "vector") : type, metric, field.primaryKey ?? field.isPrimary));
            }
        }
        columns.forEach((item, i) => { item.ordinalPosition = i + 1; });
        return { columns, indexes };
    }
    async getTableColumns(table) { return (await this.describe(table)).columns; }
    async getTableIndexes(table) { return (await this.describe(table)).indexes; }
    async listSchemas() { return ["Collections"]; }
    async listDatabases() { return [this.config.database || (this.qdrant ? "Collections" : "default")]; }
    async query(text, parameters = [], options = {}) {
        throwIfQueryAborted(options.signal);
        if (parameters.length)
            throw new Error("Vector REST expects a JSON request");
        const { collection, collectionName, ...input } = JSON.parse(text);
        const name = collection ?? collectionName;
        if (!name || typeof name !== "string")
            throw new Error("Specify a collection");
        const limit = input.limit ?? 25;
        if (!Number.isInteger(limit) || limit < 1 || limit > 10000)
            throw new Error("Invalid limit (1–10000)");
        const result = this.qdrant
            ? await this.request(collectionPath(name) + "/points/query", { with_payload: true, ...input, limit }, options.signal)
            : await this.request(input.data ? "/entities/search" : "/entities/query", { outputFields: ["*"], ...input, collectionName: name, limit }, options.signal);
        const hits = this.qdrant ? result.points : result;
        if (!Array.isArray(hits))
            throw new Error("Invalid search results");
        const rows = [];
        const preview = options.preview ? new QueryPreview(options.deferLargeCells) : undefined;
        const fields = new Set();
        const vectors = new Map();
        for (const hit of hits) {
            const payload = this.qdrant ? object(hit.payload) : hit;
            const row = this.qdrant ? { id: hit.id, score: hit.score, payload } : { ...hit, score: hit.distance ?? hit.score };
            if (this.qdrant && hit.vector != null) {
                if (Array.isArray(hit.vector))
                    row.vector = hit.vector;
                else
                    for (const [key, value] of Object.entries(hit.vector))
                        row["vector." + key] = value;
            }
            const wkt = geometry(payload);
            if (wkt)
                row.geometry = wkt;
            for (const [key, value] of Object.entries(row)) {
                fields.add(key);
                if (Array.isArray(value) && value.length && value.every(Number.isFinite))
                    vectors.set(key, value.length);
            }
            options.rowCollector?.add(row);
            if (preview)
                preview.add(row);
            else
                rows.push(row);
        }
        const columns = Array.from(fields);
        return {
            columns, rows: preview?.rows ?? rows, rowCount: hits.length, preview: preview?.omissions,
            columnMetadata: columns.map(name => ({ name, dataType: vectors.has(name) ? "vector(" + vectors.get(name) + ")" : undefined })),
        };
    }
    readTable(collection) { return this.query(JSON.stringify({ collection, limit: 25 }), [], { preview: true }); }
    async *queryStream(text, parameters = [], options = {}) {
        yield* batchBufferedQueryResult(await this.query(text, parameters, { signal: options.signal }), options);
    }
    async listFunctions() { return []; }
    async listTablePartitions() { return []; }
    async getTableForeignKeys() { return []; }
    async updateRows() { throw new Error("Vector REST is read-only."); }
    async insertRows() { throw new Error("Vector REST is read-only."); }
    async createTable() { throw new Error("Vector REST is read-only."); }
    async readTablePage() { throw new Error("Vector REST table transfer is unsupported."); }
    async close() { }
}
//# sourceMappingURL=vector-rest.js.map