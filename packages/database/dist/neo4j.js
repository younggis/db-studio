import { GRAPH_WEB_NODE_LIMIT, normalizeGraphResult, } from "@db-studio/shared";
import { batchBufferedQueryResult, normalizeTableListLimit, throwIfQueryAborted, } from "./adapter.js";
import { readRestJson } from "./rest-json.js";
import { QueryPreview } from "./query-preview.js";
import { uniqueColumns } from "./result-columns.js";
export const NEO4J_CATALOG_GROUPS = ["Labels", "Relationship Types", "Property Keys", "Indexes", "Constraints"];
function object(value) {
    return value && typeof value === "object" && !Array.isArray(value) ? value : {};
}
function stringId(value) {
    if (typeof value === "string")
        return value.trim() || undefined;
    if (typeof value === "number" && Number.isFinite(value))
        return String(value);
    if (typeof value === "bigint")
        return String(value);
    return undefined;
}
/** Backtick-escaped Cypher identifier; safe for labels, relationship types and keys. */
export function escapeCypherIdentifier(name) {
    if (!name || /[\0\r\n]/.test(name) || name.length > 512)
        throw new Error("Invalid Neo4j catalog name.");
    return /^[A-Za-z_][A-Za-z0-9_]*$/.test(name) ? name : "`" + name.replaceAll("`", "``") + "`";
}
function requireCatalogName(name) {
    return escapeCypherIdentifier(name);
}
export function isCypherDestructive(statement) {
    const cleaned = statement
        .replace(/\/\/[^\n]*/g, " ")
        .replace(/\/\*[\s\S]*?\*\//g, " ")
        .replace(/'(?:\\.|''|[^'])*'/g, " '' ")
        .replace(/"(?:\\.|""|[^"])*"/g, ' "" ')
        .replace(/\s+/g, " ")
        .trim()
        .toUpperCase();
    if (/\bDROP\s+(?:DATABASE|INDEX|CONSTRAINT|NODE\s+KEY)\b/.test(cleaned))
        return true;
    if (/\bCALL\s+DBMS\./.test(cleaned)
        && !/\bCALL\s+DBMS\.(?:COMPONENTS|INFO|LISTCONFIG|CLIENTCONFIG|LISTTRANSACTIONS)\b/.test(cleaned))
        return true;
    if (/\b(?:DETACH\s+)?DELETE\b/.test(cleaned) && !/\bWHERE\b/.test(cleaned) && !/\{[^}]*\}/.test(cleaned))
        return true;
    return false;
}
function rowObject(columns, raw) {
    const values = Array.isArray(raw) ? raw : [raw];
    const row = {};
    for (let i = 0; i < columns.length; i += 1) {
        row[columns[i]] = values[i];
    }
    return row;
}
function normalizeGraphPayload(payload, aliases) {
    const raw = object(payload);
    if (!Array.isArray(raw.nodes) && !Array.isArray(raw.relationships) && !Array.isArray(raw.edges))
        return undefined;
    const nodes = (Array.isArray(raw.nodes) ? raw.nodes : []).map((item) => {
        const rec = object(item);
        const elementId = stringId(rec.elementId ?? rec.id ?? rec.nodeId);
        const legacyId = stringId(rec.id);
        if (elementId && legacyId && elementId !== legacyId)
            aliases.set(legacyId, elementId);
        return {
            id: elementId,
            labels: Array.isArray(rec.labels) ? rec.labels : typeof rec.label === "string" ? [rec.label] : [],
            properties: object(rec.properties ?? {}),
        };
    });
    const resolveId = (value) => {
        const id = stringId(value);
        return id ? aliases.get(id) ?? id : undefined;
    };
    const edges = [
        ...(Array.isArray(raw.relationships) ? raw.relationships : []),
        ...(Array.isArray(raw.edges) ? raw.edges : []),
    ].map((item) => {
        const rec = object(item);
        return {
            id: stringId(rec.elementId ?? rec.id ?? rec.relationshipId),
            source: resolveId(rec.startElementId ?? rec.startNodeElementId ?? rec.startNode ?? rec.start ?? rec.startNodeId),
            target: resolveId(rec.endElementId ?? rec.endNodeElementId ?? rec.endNode ?? rec.end ?? rec.endNodeId),
            type: typeof rec.type === "string" ? rec.type : "",
            properties: object(rec.properties ?? {}),
        };
    });
    return normalizeGraphResult({ nodes, edges }, GRAPH_WEB_NODE_LIMIT);
}
/** Extracts nodes and directed relationships from a Cypher `row` result when no `graph` segment exists. */
export function graphFromCypherRows(columns, rows) {
    const aliases = new Map();
    const nodes = [];
    const edges = [];
    const visit = (value) => {
        if (Array.isArray(value)) {
            for (const item of value)
                visit(item);
            return;
        }
        const rec = object(value);
        if (!Object.keys(rec).length)
            return;
        if (typeof rec.type === "string" && (rec.start !== undefined || rec.startNode !== undefined || rec.startNodeId !== undefined
            || rec.startElementId !== undefined || rec.end !== undefined || rec.endNode !== undefined)) {
            const resolveId = (candidate) => {
                const id = stringId(candidate);
                return id ? aliases.get(id) ?? id : undefined;
            };
            edges.push({
                id: stringId(rec.elementId ?? rec.id ?? rec.relationshipId),
                source: resolveId(rec.startElementId ?? rec.startNodeElementId ?? rec.startNode ?? rec.start ?? rec.startNodeId),
                target: resolveId(rec.endElementId ?? rec.endNodeElementId ?? rec.endNode ?? rec.end ?? rec.endNodeId),
                type: rec.type,
                properties: object(rec.properties ?? {}),
            });
            return;
        }
        if (rec.properties && typeof rec.properties === "object" && !Array.isArray(rec.properties)
            && (Array.isArray(rec.labels) || typeof rec.label === "string" || rec.elementId !== undefined || rec.id !== undefined)) {
            const elementId = stringId(rec.elementId ?? rec.id ?? rec.nodeId);
            const legacyId = stringId(rec.id);
            if (elementId && legacyId && elementId !== legacyId)
                aliases.set(legacyId, elementId);
            nodes.push({
                id: elementId,
                labels: Array.isArray(rec.labels) ? rec.labels : typeof rec.label === "string" ? [rec.label] : [],
                properties: object(rec.properties),
            });
            return;
        }
        if (Array.isArray(rec.nodes) || Array.isArray(rec.relationships)) {
            const payload = normalizeGraphPayload(rec, aliases);
            if (payload) {
                nodes.push(...payload.nodes);
                edges.push(...payload.edges);
            }
            return;
        }
        // Paths return `start` / `end` / `segments` or a graph-shaped object.
        if (Array.isArray(rec.segments)) {
            for (const segment of rec.segments) {
                const seg = object(segment);
                visit(seg.start);
                visit(seg.end);
                visit(seg.relationship);
            }
        }
    };
    for (const row of rows) {
        for (const name of columns)
            visit(row[name]);
    }
    return normalizeGraphResult({ nodes, edges }, GRAPH_WEB_NODE_LIMIT);
}
export class Neo4jAdapter {
    config;
    base;
    database;
    auth;
    constructor(config) {
        this.config = config;
        const host = config.host?.trim();
        if (!host || /[\s@/?#\\]/.test(host))
            throw new Error("Invalid Neo4j host.");
        this.database = config.database?.trim() || "neo4j";
        if (this.database === "." || this.database === ".." || /[/\\\0?#]/.test(this.database)) {
            throw new Error("Invalid Neo4j database.");
        }
        this.base = new URL(`${config.ssl ? "https" : "http"}://${host}:${config.port ?? 7474}`).origin;
        this.auth = "Basic " + Buffer.from(`${config.user || "neo4j"}:${config.password ?? ""}`).toString("base64");
    }
    async request(statement, parameters = {}, signal, includeGraph = true) {
        throwIfQueryAborted(signal);
        const text = statement.trim().replace(/;$/, "");
        if (!text)
            throw new Error("Cypher 语句不能为空。");
        if (text.length > 200_000)
            throw new Error("Cypher 语句超过 200,000 字符上限。");
        if (isCypherDestructive(text))
            throw new Error("Neo4j 拒绝执行无条件删除或管理过程；请添加 WHERE 条件或缩小操作范围。");
        const response = await fetch(`${this.base}/db/${encodeURIComponent(this.database)}/tx/commit`, {
            method: "POST",
            redirect: "error",
            signal,
            headers: { Authorization: this.auth, "Content-Type": "application/json" },
            body: JSON.stringify({
                statements: [{
                        statement: text,
                        parameters,
                        resultDataContents: includeGraph ? ["row", "graph"] : ["row"],
                    }],
            }),
        });
        if (!response.ok) {
            await response.body?.cancel();
            throw new Error(`Neo4j HTTP ${response.status}${response.status === 401 ? "（认证失败）" : ""}`);
        }
        const payload = await readRestJson(response, "Neo4j");
        const errors = Array.isArray(payload?.errors) ? payload.errors : [];
        if (errors.length) {
            const first = object(errors[0]);
            const code = typeof first.code === "string" ? first.code : "error";
            const message = typeof first.message === "string" ? first.message.slice(0, 500) : "Cypher 执行失败";
            throw new Error(`Neo4j ${code}: ${message}`);
        }
        const results = Array.isArray(payload?.results) ? payload.results : [];
        const aliases = new Map();
        return results.map((item) => {
            const rec = object(item);
            const columns = Array.isArray(rec.columns) ? rec.columns.filter((name) => typeof name === "string") : [];
            const data = Array.isArray(rec.data) ? rec.data : [];
            const rows = [];
            let graph;
            for (const entry of data) {
                const rowData = object(entry);
                if (Array.isArray(rowData.row))
                    rows.push(rowObject(columns, rowData.row));
                if (!graph && rowData.graph != null)
                    graph = normalizeGraphPayload(rowData.graph, aliases);
            }
            if (!graph && rows.length)
                graph = graphFromCypherRows(columns, rows);
            return { columns: uniqueColumns(columns), rows, graph };
        });
    }
    async query(cypher, parameters = [], options = {}) {
        const bound = {};
        parameters.forEach((value, index) => { bound[String(index + 1)] = value; });
        const parsed = await this.request(cypher, bound, options.signal, true);
        const columns = uniqueColumns(parsed.flatMap((item) => item.columns));
        const preview = options.preview ? new QueryPreview(options.deferLargeCells) : undefined;
        const rows = [];
        let graph;
        for (const item of parsed) {
            if (item.graph) {
                graph = graph
                    ? normalizeGraphResult({
                        nodes: [...graph.nodes, ...item.graph.nodes],
                        edges: [...graph.edges, ...item.graph.edges],
                    }, GRAPH_WEB_NODE_LIMIT)
                    : item.graph;
                if (item.graph.truncated && graph)
                    graph.truncated = true;
            }
            for (const row of item.rows) {
                options.rowCollector?.add(row);
                if (preview)
                    preview.add(row);
                else
                    rows.push(row);
            }
        }
        const command = cypher.trimStart().split(/\s+/, 1)[0]?.toUpperCase();
        return {
            columns,
            rows: preview?.rows ?? rows,
            rowCount: parsed.reduce((sum, item) => sum + item.rows.length, 0),
            command,
            preview: preview?.omissions,
            ...(graph ? { graph } : {}),
        };
    }
    async *queryStream(cypher, parameters = [], options = {}) {
        yield* batchBufferedQueryResult(await this.query(cypher, parameters, { signal: options.signal }), options);
    }
    async rows(statement) {
        const parsed = await this.request(statement, {}, undefined, false);
        return parsed.flatMap((item) => item.rows);
    }
    static columnValue(row, name) {
        if (name && Object.hasOwn(row, name))
            return row[name];
        return Object.values(row)[0];
    }
    async testConnection() {
        const rows = await this.rows("RETURN 1 AS ok");
        if (!rows.length)
            throw new Error("Neo4j 未返回结果。");
        let serverVersion = "Neo4j HTTP Cypher";
        try {
            const versionRows = await this.rows("CALL dbms.components() YIELD versions RETURN versions[0] AS version");
            const version = Neo4jAdapter.columnValue(versionRows[0] ?? {}, "version");
            if (typeof version === "string" && version)
                serverVersion = "Neo4j " + version;
        }
        catch { /* Older or restricted editions may not expose dbms.components(). */ }
        return { database: this.database, serverVersion };
    }
    async listDatabases() {
        try {
            const rows = await this.rows("SHOW DATABASES");
            const names = rows.map((row) => String(Neo4jAdapter.columnValue(row, "name") ?? "")).filter(Boolean);
            if (names.length)
                return names;
        }
        catch { /* Community editions may restrict SHOW DATABASES. */ }
        return [this.database];
    }
    async listSchemas() {
        return [...NEO4J_CATALOG_GROUPS];
    }
    async listLabels() {
        const rows = await this.rows("CALL db.labels() YIELD label RETURN label");
        return rows.map((row) => String(Neo4jAdapter.columnValue(row, "label") ?? "")).filter(Boolean);
    }
    async listRelationshipTypes() {
        const rows = await this.rows("CALL db.relationshipTypes() YIELD relationshipType RETURN relationshipType");
        return rows.map((row) => String(Neo4jAdapter.columnValue(row, "relationshipType") ?? "")).filter(Boolean);
    }
    async listPropertyKeys() {
        const rows = await this.rows("CALL db.propertyKeys() YIELD propertyKey RETURN propertyKey");
        return rows.map((row) => String(Neo4jAdapter.columnValue(row, "propertyKey") ?? "")).filter(Boolean);
    }
    async showIndexes() {
        try {
            return await this.rows("SHOW INDEXES");
        }
        catch {
            try {
                return await this.rows("CALL db.indexes() YIELD name, labelsOrTypes, properties, type, uniqueness RETURN name, labelsOrTypes, properties, type, uniqueness");
            }
            catch {
                return [];
            }
        }
    }
    async showConstraints() {
        try {
            return await this.rows("SHOW CONSTRAINTS");
        }
        catch {
            try {
                return await this.rows("CALL db.constraints() YIELD name, description RETURN name, description");
            }
            catch {
                return [];
            }
        }
    }
    async listIndexes() {
        const rows = await this.showIndexes();
        const indexes = [];
        for (const row of rows) {
            const name = String(Neo4jAdapter.columnValue(row, "name") ?? "");
            if (!name)
                continue;
            const properties = row.properties;
            const columns = Array.isArray(properties)
                ? properties.map(String)
                : typeof row.propertyKey === "string" ? [row.propertyKey] : [];
            const unique = row.uniqueness === "UNIQUE" || row.unique === true;
            const method = typeof row.type === "string" ? row.type : typeof row.indexType === "string" ? row.indexType : undefined;
            const entityType = typeof row.entityType === "string" ? row.entityType.toLowerCase() : "";
            const tokens = Array.isArray(row.labelsOrTypes) ? row.labelsOrTypes.map(String)
                : typeof row.labelsOrTypes === "string" ? [row.labelsOrTypes]
                    : typeof row.label === "string" ? [row.label] : undefined;
            indexes.push({
                name,
                columns,
                unique,
                primaryKey: false,
                ...(tokens?.length ? { labelsOrTypes: tokens } : {}),
                ...(method ? { method: method + (entityType ? ` · ${entityType}` : "") } : {}),
                ...(typeof row.state === "string" ? { comment: row.state } : {}),
            });
        }
        return indexes;
    }
    async listConstraints() {
        const rows = await this.showConstraints();
        return rows.map((row) => {
            const name = String(Neo4jAdapter.columnValue(row, "name") ?? "");
            const type = typeof row.type === "string" ? row.type : "";
            const labelsOrTypes = Array.isArray(row.labelsOrTypes) ? row.labelsOrTypes.map(String).join(", ") : "";
            const properties = Array.isArray(row.properties) ? row.properties.map(String).join(", ") : "";
            return {
                schema: "Constraints",
                name,
                type: "table",
                comment: [type, labelsOrTypes && `${labelsOrTypes}(${properties})`].filter(Boolean).join(" · ") || undefined,
            };
        }).filter((item) => item.name);
    }
    async listTables(schema = "Labels", options = {}) {
        const limit = normalizeTableListLimit(options.limit);
        const group = NEO4J_CATALOG_GROUPS.includes(schema)
            ? schema
            : "Labels";
        let items;
        switch (group) {
            case "Labels":
                items = (await this.listLabels()).map((name) => ({ schema: group, name, type: "table" }));
                break;
            case "Relationship Types":
                items = (await this.listRelationshipTypes()).map((name) => ({ schema: group, name, type: "table" }));
                break;
            case "Property Keys":
                items = (await this.listPropertyKeys()).map((name) => ({ schema: group, name, type: "table" }));
                break;
            case "Indexes":
                items = (await this.listIndexes()).map((index) => ({
                    schema: group,
                    name: index.name,
                    type: "table",
                    comment: [index.method, index.columns.length ? `(${index.columns.join(", ")})` : "", index.unique ? "UNIQUE" : ""].filter(Boolean).join(" · ") || undefined,
                }));
                break;
            case "Constraints":
                items = await this.listConstraints();
                break;
        }
        return limit ? items.slice(0, limit) : items;
    }
    async findTable(name, schema = "Labels") {
        return (await this.listTables(schema, { limit: 0 })).find((item) => item.name === name);
    }
    async getTableColumns(table, schema = "Labels") {
        const name = requireCatalogName(table);
        let statement;
        if (schema === "Relationship Types") {
            statement = `MATCH ()-[r:${name}]->() WITH keys(r) AS keys LIMIT 50 UNWIND keys AS key RETURN DISTINCT key AS name ORDER BY name`;
        }
        else if (schema === "Labels") {
            statement = `MATCH (n:${name}) WITH keys(n) AS keys LIMIT 50 UNWIND keys AS key RETURN DISTINCT key AS name ORDER BY name`;
        }
        else {
            return [];
        }
        const rows = await this.rows(statement);
        return rows.map((row, index) => ({
            name: String(Neo4jAdapter.columnValue(row, "name") ?? ""),
            dataType: "property",
            nullable: true,
            primaryKey: false,
            defaultValue: null,
            ordinalPosition: index + 1,
        })).filter((item) => item.name);
    }
    async getTableIndexes(table, schema = "Labels") {
        if (schema !== "Labels")
            return [];
        const indexes = await this.listIndexes();
        return indexes.filter((index) => !index.labelsOrTypes?.length || index.labelsOrTypes.includes(table));
    }
    readTable(table, schema = "Labels") {
        const label = requireCatalogName(table);
        return this.query(`MATCH (n:${label}) RETURN n LIMIT 25`, [], { preview: true });
    }
    async listFunctions() { return []; }
    async listTablePartitions() { return []; }
    async getTableForeignKeys() { return []; }
    async updateRows() { throw new Error("Neo4j 行级编辑不支持 SQL UPDATE 事务；请使用 Cypher。"); }
    async insertRows() { throw new Error("Neo4j 不支持关系型表插入；请使用 Cypher。"); }
    async createTable() { throw new Error("Neo4j 不支持关系型建表；请使用 Cypher 或索引管理。"); }
    async readTablePage() { throw new Error("Neo4j 表传输分页不支持。"); }
    async close() { }
}
//# sourceMappingURL=neo4j.js.map