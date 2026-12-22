import type {
  ColumnInfo,
  DatabaseFunctionInfo,
  QueryResult,
  QueryResultBatch,
  QueryStreamOptions,
  TableForeignKeyInfo,
  TableIndexInfo,
  TableInfo,
} from "@db-studio/shared";
import {
  batchBufferedQueryResult,
  throwIfQueryAborted,
  type DatabaseAdapter,
  type ImportTableColumn,
  type QueryExecutionOptions,
} from "./adapter.js";

const WEB_PREVIEW_MAX_ROWS = 1_000;

export interface ElasticsearchConnectionConfig {
  host: string;
  port?: number;
  defaultIndex?: string;
  user?: string;
  password?: string;
  apiKey?: string;
  ssl?: boolean;
}

export class ElasticsearchAdapter implements DatabaseAdapter {
  private readonly baseUrl: string;

  constructor(private readonly config: ElasticsearchConnectionConfig) {
    const scheme = config.ssl ? "https" : "http";
    const port = config.port ?? 9200;
    this.baseUrl = `${scheme}://${config.host}:${port}`;
  }

  private headers(contentType = "application/json"): Record<string, string> {
    const out: Record<string, string> = { "Content-Type": contentType };
    if (this.config.apiKey?.trim()) {
      out.Authorization = `ApiKey ${this.config.apiKey.trim()}`;
    } else if (this.config.user?.trim()) {
      out.Authorization = `Basic ${Buffer.from(`${this.config.user}:${this.config.password ?? ""}`, "utf8").toString("base64")}`;
    }
    return out;
  }

  async testConnection(): Promise<{ database: string; serverVersion: string }> {
    const resp = await fetch(`${this.baseUrl}/`, { headers: this.headers() });
    const text = await resp.text();
    if (!resp.ok) throw new Error(`Elasticsearch HTTP ${resp.status}: ${text}`);
    const parsed = JSON.parse(text) as { version?: { number?: string }; cluster_name?: string };
    return {
      database: parsed.cluster_name ?? "elasticsearch",
      serverVersion: `Elasticsearch ${parsed.version?.number ?? "unknown"}`,
    };
  }

  async query(input: string, _parameters: unknown[] = [], options: QueryExecutionOptions = {}): Promise<QueryResult> {
    throwIfQueryAborted(options.signal);
    const trimmed = input.trim();
    if (!trimmed) throw new Error("Elasticsearch query is empty.");
    const maxRows = options.preview ? WEB_PREVIEW_MAX_ROWS : 10_000;
    if (trimmed.startsWith("{")) {
      return this.executeDsl(trimmed, maxRows, options.signal);
    }
    return this.executeSql(trimmed, maxRows, options.signal);
  }

  private async executeDsl(dslJson: string, maxRows: number, signal?: AbortSignal): Promise<QueryResult> {
    const started = Date.now();
    const body = JSON.parse(dslJson) as Record<string, unknown>;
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
    if (!resp.ok) throw new Error(`Elasticsearch _search HTTP ${resp.status}: ${text}`);
    const parsed = JSON.parse(text) as {
      hits?: {
        total?: number | { value?: number };
        hits?: Array<{ _id?: string; _source?: Record<string, unknown> }>;
      };
    };
    const total = typeof parsed.hits?.total === "number"
      ? parsed.hits.total
      : parsed.hits?.total?.value ?? 0;
    const hits = parsed.hits?.hits ?? [];
    const columns: string[] = ["_id"];
    const rows: Record<string, unknown>[] = [];
    for (const hit of hits.slice(0, maxRows)) {
      const row: Record<string, unknown> = { _id: hit._id ?? null };
      if (hit._source && typeof hit._source === "object") {
        for (const [k, v] of Object.entries(hit._source)) {
          if (!columns.includes(k)) columns.push(k);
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

  private async executeSql(sql: string, maxRows: number, signal?: AbortSignal): Promise<QueryResult> {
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
    if (!resp.ok) throw new Error(`Elasticsearch _sql HTTP ${resp.status}: ${text}`);
    const parsed = JSON.parse(text) as {
      columns?: Array<{ name: string }>;
      rows?: unknown[][];
      cursor?: string;
    };
    const columns = (parsed.columns ?? []).map((c) => c.name);
    const rawRows = parsed.rows ?? [];
    const rows = rawRows.slice(0, maxRows).map((arr) => {
      const rec: Record<string, unknown> = {};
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

  async bulkIndex(index: string, docs: Record<string, unknown>[], refresh = false): Promise<number> {
    if (docs.length === 0) return 0;
    const lines: string[] = [];
    for (const doc of docs) {
      const action: Record<string, unknown> = {};
      if (typeof doc._id === "string" && doc._id) action._id = doc._id;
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
    if (!resp.ok) throw new Error(`Elasticsearch _bulk HTTP ${resp.status}: ${text}`);
    const parsed = JSON.parse(text) as { errors?: boolean; items?: Array<{ index?: { error?: { reason?: string } } }> };
    if (parsed.errors) {
      const reason = parsed.items?.find((it) => it.index?.error?.reason)?.index?.error?.reason ?? "Bulk indexing failed";
      throw new Error(`Elasticsearch _bulk error: ${reason}`);
    }
    return docs.length;
  }

  async *queryStream(sql: string, parameters: unknown[] = [], options: QueryStreamOptions = {}): AsyncIterable<QueryResultBatch> {
    const result = await this.query(sql, parameters, { signal: options.signal, preview: false });
    yield* batchBufferedQueryResult(result, options);
  }

  async updateRows(): Promise<QueryResult[]> {
    throw new Error("Elasticsearch does not support SQL row-level UPDATE transactions.");
  }

  async listDatabases(): Promise<string[]> {
    return ["indices"];
  }

  async listSchemas(): Promise<string[]> {
    return ["indices"];
  }

  async listTables(): Promise<TableInfo[]> {
    const resp = await fetch(`${this.baseUrl}/_cat/indices?format=json&h=index,docs.count`, { headers: this.headers() });
    const text = await resp.text();
    if (!resp.ok) throw new Error(`Elasticsearch _cat/indices HTTP ${resp.status}: ${text}`);
    const items = JSON.parse(text) as Array<{ index?: string }>;
    return items
      .filter((it) => it.index && !it.index.startsWith("."))
      .map((it) => ({ schema: "indices", name: it.index!, type: "table" as const }))
      .sort((a, b) => a.name.localeCompare(b.name));
  }

  async findTable(index: string): Promise<TableInfo | undefined> {
    const list = await this.listTables();
    return list.find((t) => t.name === index);
  }

  async listTablePartitions(): Promise<TableInfo[]> {
    return [];
  }

  async listFunctions(): Promise<DatabaseFunctionInfo[]> {
    return [];
  }

  async getTableColumns(index: string): Promise<ColumnInfo[]> {
    const resp = await fetch(`${this.baseUrl}/${encodeURIComponent(index)}/_mapping`, { headers: this.headers() });
    const text = await resp.text();
    if (!resp.ok) throw new Error(`Elasticsearch _mapping HTTP ${resp.status}: ${text}`);
    const parsed = JSON.parse(text) as Record<string, { mappings?: { properties?: Record<string, unknown> } }>;
    const cols: ColumnInfo[] = [{
      name: "_id",
      dataType: "keyword",
      nullable: false,
      defaultValue: null,
      primaryKey: true,
      ordinalPosition: 1,
    }];
    const walk = (prefix: string, props: Record<string, unknown>) => {
      for (const [key, spec] of Object.entries(props)) {
        const full = prefix ? `${prefix}.${key}` : key;
        const s = spec as { type?: string; properties?: Record<string, unknown> };
        if (s.properties && typeof s.properties === "object") {
          walk(full, s.properties);
        } else {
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
      if (val.mappings?.properties) walk("", val.mappings.properties);
    }
    return cols;
  }

  async getTableForeignKeys(): Promise<TableForeignKeyInfo[]> {
    return [];
  }

  async getTableIndexes(): Promise<TableIndexInfo[]> {
    return [];
  }

  async readTable(index: string): Promise<QueryResult> {
    return this.executeDsl(JSON.stringify({ index, query: { match_all: {} }, size: WEB_PREVIEW_MAX_ROWS }), WEB_PREVIEW_MAX_ROWS);
  }

  async readTablePage(): Promise<QueryResult> {
    throw new Error("Elasticsearch does not support OLTP table transfer pages.");
  }

  async createTable(): Promise<void> {
    throw new Error("Use bulkIndex() to create and populate Elasticsearch indices.");
  }

  async insertRows(index: string, columns: string[], rows: unknown[][]): Promise<number> {
    const docs = rows.map((vals) => {
      const doc: Record<string, unknown> = {};
      columns.forEach((col, i) => {
        doc[col] = vals[i] ?? null;
      });
      return doc;
    });
    return this.bulkIndex(index, docs, true);
  }

  async close(): Promise<void> {}

  async importGeoJsonFeatures(
    index: string,
    featureCollection: { features?: Array<{ id?: string | number; properties?: Record<string, unknown>; geometry?: { type: string; coordinates: unknown } }> },
    geoField = "geometry",
    geoType: "geo_point" | "geo_shape" = "geo_shape",
    createMapping = true,
    refresh = true,
  ): Promise<number> {
    const features = featureCollection.features ?? [];
    if (features.length === 0) return 0;

    if (createMapping) {
      const head = await fetch(`${this.baseUrl}/${encodeURIComponent(index)}`, { method: "HEAD", headers: this.headers() });
      if (!head.ok) {
        const put = await fetch(`${this.baseUrl}/${encodeURIComponent(index)}`, {
          method: "PUT",
          headers: this.headers(),
          body: JSON.stringify({ mappings: { properties: { [geoField]: { type: geoType } } } }),
        });
        if (!put.ok) throw new Error(`Elasticsearch create mapping HTTP ${put.status}: ${await put.text()}`);
      }
    }

    const docs: Record<string, unknown>[] = features.map((feat, idx) => {
      const doc: Record<string, unknown> = {
        _id: feat.id !== undefined ? String(feat.id) : `feat-${idx + 1}`,
        ...(feat.properties ?? {}),
      };
      if (feat.geometry) {
        if (geoType === "geo_point") {
          if (feat.geometry.type !== "Point") {
            throw new Error(`geo_point only supports Point geometry, got: ${feat.geometry.type}`);
          }
          const [lon, lat] = feat.geometry.coordinates as number[];
          doc[geoField] = { lat, lon };
        } else {
          if (feat.geometry.type === "Polygon") {
            const rings = feat.geometry.coordinates as number[][][];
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
