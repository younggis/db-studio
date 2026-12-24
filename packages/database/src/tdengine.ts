import type { ColumnInfo, QueryResult, QueryStreamOptions, TableInfo } from "@db-studio/shared";
import {
  batchBufferedQueryResult, normalizeTableListLimit, quoteIdentifier, throwIfQueryAborted,
  type DatabaseAdapter, type QueryExecutionOptions,
} from "./adapter.js";
import { QueryPreview } from "./query-preview.js";
import { resultRow, uniqueColumns } from "./result-columns.js";

export interface TdengineConnectionConfig {
  host: string;
  port?: number;
  database?: string;
  user?: string;
  password?: string;
  ssl?: boolean;
}

function literal(name: string) {
  if (!name || /[\0\\']/.test(name)) throw new Error("Invalid TDengine catalog name.");
  return "'" + name + "'";
}

function qualified(schema: string, table: string) {
  return [schema, table].map(name => quoteIdentifier("tdengine", name)).join(".");
}

// taosAdapter sends one JSON document per statement. Limit decoded bytes
// before JSON.parse even if the server omits Content-Length or compresses it.
async function readBody(response: Response) {
  const reader = response.body?.getReader();
  if (!reader) throw new Error("TDengine returned an empty response.");
  const chunks: Uint8Array[] = [];
  let bytes = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    bytes += value.byteLength;
    if (bytes > 32 * 1024 * 1024) {
      await reader.cancel();
      throw new Error("TDengine response exceeds 32 MiB. Narrow the time range or add LIMIT.");
    }
    chunks.push(value);
  }
  return JSON.parse(Buffer.concat(chunks).toString("utf8"));
}

export class TdengineAdapter implements DatabaseAdapter {
  private readonly url: string;
  private readonly database: string;
  private readonly auth: string;

  constructor(config: TdengineConnectionConfig) {
    const host = config.host.trim();
    if (!host || /[\s@/?#\\]/.test(host)) throw new Error("Invalid TDengine host.");
    this.database = config.database?.trim() ?? "";
    if ([".", ".."].includes(this.database)) throw new Error("Invalid TDengine database.");
    const suffix = this.database ? "/" + encodeURIComponent(this.database) : "";
    this.url = new URL(`${config.ssl ? "https" : "http"}://${host}:${config.port ?? 6041}/rest/sql${suffix}`).href;
    this.auth = "Basic " + Buffer.from(`${config.user || "root"}:${config.password ?? ""}`).toString("base64");
  }

  async query(sql: string, parameters: unknown[] = [], options: QueryExecutionOptions = {}): Promise<QueryResult> {
    throwIfQueryAborted(options.signal);
    if (parameters.length) throw new Error("TDengine REST does not support bound parameters.");
    if (!sql.trim()) throw new Error("SQL statement is empty.");
    const response = await fetch(this.url, {
      method: "POST", body: sql, redirect: "error", signal: options.signal,
      headers: { Authorization: this.auth, "Content-Type": "text/plain; charset=utf-8" },
    });
    if (!response.ok) {
      await response.body?.cancel();
      throw new Error(`TDengine HTTP ${response.status}`);
    }
    const payload = await readBody(response);
    if (payload?.code !== 0 && !(payload?.status === "succ" && payload?.code === undefined)) {
      throw new Error(`TDengine ${payload?.code ?? "error"}: ${payload?.desc ?? "invalid response"}`);
    }
    const names = Array.isArray(payload.column_meta)
      ? payload.column_meta.map((entry: unknown) => Array.isArray(entry) && entry[0])
      : payload.head;
    if (!Array.isArray(names) || names.some(name => typeof name !== "string") || !Array.isArray(payload.data)) {
      throw new Error("Invalid TDengine result metadata.");
    }
    const columns = uniqueColumns(names);
    const preview = options.preview ? new QueryPreview(options.deferLargeCells) : undefined;
    const rows: QueryResult["rows"] = [];
    for (const raw of payload.data) {
      if (!Array.isArray(raw) || raw.length !== columns.length) throw new Error("Invalid TDengine result row.");
      const row = resultRow(columns, raw);
      options.rowCollector?.add(row);
      if (preview) preview.add(row);
      else rows.push(row);
    }
    return {
      columns, rows: preview?.rows ?? rows, rowCount: payload.data.length,
      command: sql.trimStart().split(/\s+/, 1)[0].toUpperCase(), preview: preview?.omissions,
    };
  }

  async *queryStream(sql: string, parameters: unknown[] = [], options: QueryStreamOptions = {}) {
    yield* batchBufferedQueryResult(await this.query(sql, parameters, { signal: options.signal }), options);
  }

  async testConnection() {
    const { rows } = await this.query("SELECT SERVER_VERSION()");
    const version = Object.values(rows[0] ?? {})[0];
    if (!version) throw new Error("Missing TDengine version.");
    return { database: this.database, serverVersion: "TDengine " + version };
  }

  async listDatabases() {
    const result = await this.query("SHOW DATABASES");
    return result.rows.map(row => String(row[result.columns[0]]));
  }

  listSchemas() { return this.listDatabases(); }

  private async catalog(schema: string, limit: number, name?: string): Promise<TableInfo[]> {
    const filter = " WHERE db_name = " + literal(schema);
    const bound = limit ? " LIMIT " + limit : "";
    const stables = await this.query("SELECT stable_name FROM information_schema.ins_stables" +
      filter + (name ? " AND stable_name = " + literal(name) : "") + " ORDER BY stable_name" + bound);
    const tables: TableInfo[] = stables.rows.map(row => ({
      schema, name: String(row.stable_name), type: "table", timeSeriesKind: "stable",
    }));
    if (limit && tables.length >= limit) return tables.slice(0, limit);
    const children = await this.query("SELECT table_name, stable_name FROM information_schema.ins_tables" +
      filter + (name ? " AND table_name = " + literal(name) : "") + " ORDER BY table_name" +
      (limit ? " LIMIT " + (limit - tables.length) : ""));
    for (const row of children.rows) {
      tables.push({
        schema, name: String(row.table_name), type: "table",
        ...row.stable_name ? { timeSeriesKind: "child", stableName: String(row.stable_name) } : { timeSeriesKind: "normal" },
      });
    }
    return tables;
  }

  listTables(schema = this.database, options: { limit?: number } = {}) {
    return this.catalog(schema, normalizeTableListLimit(options.limit));
  }

  async findTable(table: string, schema = this.database) {
    return (await this.catalog(schema, 1, table))[0];
  }

  async getTableColumns(table: string, schema = this.database): Promise<ColumnInfo[]> {
    const result = await this.query("DESCRIBE " + qualified(schema, table));
    return result.rows.map((row, i) => ({
      name: String(row[result.columns[0]]), dataType: String(row[result.columns[1]]),
      nullable: i !== 0, primaryKey: i === 0, defaultValue: null, ordinalPosition: i + 1,
      comment: String(row[result.columns[3]] ?? ""),
    }));
  }

  readTable(table: string, schema = this.database) {
    return this.query("SELECT * FROM " + qualified(schema, table) + " LIMIT 1001", [], { preview: true });
  }

  async listFunctions() { return []; }
  async listTablePartitions() { return []; }
  async getTableForeignKeys() { return []; }
  async getTableIndexes() { return []; }
  async updateRows(): Promise<never> { throw new Error("Use TDengine SQL for writes."); }
  async insertRows(): Promise<never> { throw new Error("Use TDengine SQL for writes."); }
  async createTable(): Promise<never> { throw new Error("Use TDengine SQL for DDL."); }
  async readTablePage(): Promise<never> { throw new Error("TDengine table transfer is unsupported."); }
  async close() { /* Stateless HTTP. */ }
}
