import type {
  ColumnInfo,
  DatabaseFunctionInfo,
  ParameterizedSqlStatement,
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
import { uniqueColumns } from "./result-columns.js";

const WEB_PREVIEW_MAX_ROWS = 1_000;

export interface TrinoConnectionConfig {
  host: string;
  port?: number;
  catalog?: string;
  schema?: string;
  user?: string;
  password?: string;
  ssl?: boolean;
}

interface TrinoPage {
  id?: string;
  nextUri?: string;
  columns?: Array<{ name: string }>;
  data?: unknown[][];
  error?: { message?: string };
}

function quoteIdent(name: string): string {
  return `"${name.replaceAll('"', '""')}"`;
}

export class TrinoAdapter implements DatabaseAdapter {
  private readonly baseUrl: string;
  private readonly user: string;

  constructor(private readonly config: TrinoConnectionConfig) {
    const scheme = config.ssl ? "https" : "http";
    const port = config.port ?? 8080;
    this.baseUrl = `${scheme}://${config.host}:${port}`;
    this.user = config.user?.trim() || "db-studio";
  }

  private headers(): Record<string, string> {
    const out: Record<string, string> = { "X-Trino-User": this.user };
    if (this.config.catalog?.trim()) out["X-Trino-Catalog"] = this.config.catalog.trim();
    if (this.config.schema?.trim()) out["X-Trino-Schema"] = this.config.schema.trim();
    if (this.config.password) {
      out.Authorization = `Basic ${Buffer.from(`${this.user}:${this.config.password}`, "utf8").toString("base64")}`;
    }
    return out;
  }

  async testConnection(): Promise<{ database: string; serverVersion: string }> {
    const resp = await fetch(`${this.baseUrl}/v1/info`, { headers: this.headers() });
    const text = await resp.text();
    if (!resp.ok) throw new Error(`Trino HTTP ${resp.status}: ${text}`);
    const parsed = JSON.parse(text) as { nodeVersion?: { version?: string } };
    return {
      database: this.config.catalog ?? "default",
      serverVersion: `Trino ${parsed.nodeVersion?.version ?? "unknown"}`,
    };
  }

  async query(sql: string, _parameters: unknown[] = [], options: QueryExecutionOptions = {}): Promise<QueryResult> {
    throwIfQueryAborted(options.signal);
    const clean = sql.trim().replace(/;+\s*$/, "");
    if (!clean) throw new Error("SQL statement is empty.");
    const maxRows = options.preview ? WEB_PREVIEW_MAX_ROWS : Number.MAX_SAFE_INTEGER;
    const started = Date.now();

    const firstResp = await fetch(`${this.baseUrl}/v1/statement`, {
      method: "POST",
      headers: this.headers(),
      body: clean,
      signal: options.signal,
    });
    const firstText = await firstResp.text();
    if (!firstResp.ok) throw new Error(`Trino HTTP ${firstResp.status}: ${firstText}`);
    let page = JSON.parse(firstText) as TrinoPage;

    let columns: string[] = [];
    const rows: Record<string, unknown>[] = [];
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
          const rec: Record<string, unknown> = {};
          for (let i = 0; i < columns.length; i += 1) {
            rec[columns[i]!] = item[i] ?? null;
          }
          rows.push(rec);
        }
      }

      if (hasMore) {
        if (page.nextUri) {
          void fetch(page.nextUri, { method: "DELETE", headers: this.headers() }).catch(() => {});
        }
        break;
      }

      if (!page.nextUri) break;
      throwIfQueryAborted(options.signal);
      const nextResp = await fetch(page.nextUri, { headers: this.headers(), signal: options.signal });
      const nextText = await nextResp.text();
      if (!nextResp.ok) throw new Error(`Trino page HTTP ${nextResp.status}: ${nextText}`);
      page = JSON.parse(nextText) as TrinoPage;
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

  async *queryStream(sql: string, parameters: unknown[] = [], options: QueryStreamOptions = {}): AsyncIterable<QueryResultBatch> {
    const result = await this.query(sql, parameters, { signal: options.signal, preview: false });
    yield* batchBufferedQueryResult(result, options);
  }

  async cancelQuery(queryId: string): Promise<void> {
    const resp = await fetch(`${this.baseUrl}/v1/query/${encodeURIComponent(queryId.trim())}`, {
      method: "DELETE",
      headers: this.headers(),
    });
    if (!resp.ok && resp.status !== 404) {
      throw new Error(`Trino cancel failed: HTTP ${resp.status}`);
    }
  }

  async updateRows(): Promise<QueryResult[]> {
    throw new Error("Trino is read-only for row-level edits.");
  }

  async listDatabases(): Promise<string[]> {
    const res = await this.query("SHOW CATALOGS");
    return res.rows.map((r) => String(Object.values(r)[0] ?? ""));
  }

  async listSchemas(): Promise<string[]> {
    const res = await this.query("SHOW SCHEMAS");
    return res.rows.map((r) => String(Object.values(r)[0] ?? ""));
  }

  async listTables(schema = this.config.schema ?? "default"): Promise<TableInfo[]> {
    const res = await this.query(`SHOW TABLES FROM ${quoteIdent(schema)}`);
    return res.rows.map((r) => ({
      schema,
      name: String(Object.values(r)[0] ?? ""),
      type: "table" as const,
    }));
  }

  async findTable(table: string, schema = this.config.schema ?? "default"): Promise<TableInfo | undefined> {
    const tables = await this.listTables(schema);
    return tables.find((t) => t.name === table);
  }

  async listTablePartitions(): Promise<TableInfo[]> {
    return [];
  }

  async listFunctions(): Promise<DatabaseFunctionInfo[]> {
    return [];
  }

  async getTableColumns(table: string, schema = this.config.schema ?? "default"): Promise<ColumnInfo[]> {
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

  async getTableForeignKeys(): Promise<TableForeignKeyInfo[]> {
    return [];
  }

  async getTableIndexes(): Promise<TableIndexInfo[]> {
    return [];
  }

  async readTable(table: string, schema = this.config.schema ?? "default"): Promise<QueryResult> {
    return this.query(`SELECT * FROM ${quoteIdent(schema)}.${quoteIdent(table)} LIMIT ${WEB_PREVIEW_MAX_ROWS}`, [], {
      preview: true,
    });
  }

  async readTablePage(): Promise<QueryResult> {
    throw new Error("Trino does not support OLTP table transfer pages.");
  }

  async createTable(_table: string, _columns: ImportTableColumn[]): Promise<void> {
    throw new Error("Trino DDL creation is not supported via the table importer.");
  }

  async insertRows(): Promise<number> {
    throw new Error("Trino bulk row insertion is not supported via the table importer.");
  }

  async close(): Promise<void> {}
}
