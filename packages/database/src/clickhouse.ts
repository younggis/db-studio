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
  isTableListTruncated,
  normalizeTableListLimit,
  throwIfQueryAborted,
  type DatabaseAdapter,
  type ImportTableColumn,
  type QueryExecutionOptions,
} from "./adapter.js";
import { uniqueColumns } from "./result-columns.js";

const WEB_PREVIEW_MAX_ROWS = 1_000;

export interface ClickHouseConnectionConfig {
  host: string;
  port?: number;
  database?: string;
  user?: string;
  password?: string;
  ssl?: boolean;
}

function escapeSqlStr(value: string): string {
  return value.replaceAll("\\", "\\\\").replaceAll("'", "\\'");
}

function quoteIdent(name: string): string {
  return `\`${name.replaceAll("`", "``")}\``;
}

function isResultQuery(sql: string): boolean {
  const first = sql.trimStart().split(/\s+/, 1)[0]?.toUpperCase() ?? "";
  return ["SELECT", "WITH", "SHOW", "DESCRIBE", "DESC", "EXISTS", "EXPLAIN"].includes(first);
}

function hasExplicitFormat(sql: string): boolean {
  return /\sFORMAT\s+/i.test(sql);
}

export class ClickHouseAdapter implements DatabaseAdapter {
  private readonly baseUrl: string;
  private readonly authHeader: string;
  private readonly database: string;

  constructor(private readonly config: ClickHouseConnectionConfig) {
    const scheme = config.ssl ? "https" : "http";
    const port = config.port ?? 8123;
    this.baseUrl = `${scheme}://${config.host}:${port}`;
    const user = config.user?.trim() || "default";
    const password = config.password ?? "";
    this.authHeader = `Basic ${Buffer.from(`${user}:${password}`, "utf8").toString("base64")}`;
    this.database = config.database?.trim() || "default";
  }

  private async postSql(
    sql: string,
    opts: { queryId?: string; database?: string; maxResultRows?: number; signal?: AbortSignal } = {},
  ): Promise<string> {
    const params = new URLSearchParams();
    const db = opts.database?.trim() || this.database;
    if (db) params.set("database", db);
    if (opts.queryId) params.set("query_id", opts.queryId);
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

  async testConnection(): Promise<{ database: string; serverVersion: string }> {
    const version = (await this.postSql("SELECT version()")).trim();
    return { database: this.database, serverVersion: `ClickHouse ${version}` };
  }

  async query(sql: string, _parameters: unknown[] = [], options: QueryExecutionOptions = {}): Promise<QueryResult> {
    throwIfQueryAborted(options.signal);
    const clean = sql.trim().replace(/;+\s*$/, "");
    if (!clean) throw new Error("SQL statement is empty.");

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

    let parsed: { meta?: Array<{ name: string }>; data?: unknown[]; rows_before_limit_at_least?: number };
    try {
      parsed = JSON.parse(body);
    } catch {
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
    const rows: Record<string, unknown>[] = [];
    let hasMore = false;
    let omittedRows = 0;

    for (const item of data) {
      if (rows.length >= maxRows) {
        hasMore = true;
        omittedRows += 1;
        continue;
      }
      const record: Record<string, unknown> = {};
      if (Array.isArray(item)) {
        for (let i = 0; i < columns.length; i += 1) {
          record[columns[i]!] = item[i] ?? null;
        }
      } else if (item && typeof item === "object") {
        const obj = item as Record<string, unknown>;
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

  async *queryStream(sql: string, parameters: unknown[] = [], options: QueryStreamOptions = {}): AsyncIterable<QueryResultBatch> {
    const result = await this.query(sql, parameters, { signal: options.signal, preview: false });
    yield* batchBufferedQueryResult(result, options);
  }

  async cancelQuery(queryId: string): Promise<void> {
    const qid = queryId.trim();
    if (!qid) throw new Error("queryId is required.");
    await this.postSql(`KILL QUERY WHERE query_id = '${escapeSqlStr(qid)}' SYNC`);
  }

  async bulkInsertJsonEachRow(schema: string, table: string, rows: Record<string, unknown>[]): Promise<number> {
    if (rows.length === 0) return 0;
    const target = schema.trim() ? `${quoteIdent(schema)}.${quoteIdent(table)}` : quoteIdent(table);
    const lines = rows.map((r) => JSON.stringify(r)).join("\n");
    await this.postSql(`INSERT INTO ${target} FORMAT JSONEachRow\n${lines}\n`, { database: schema });
    return rows.length;
  }

  async updateRows(_statements: ParameterizedSqlStatement[]): Promise<QueryResult[]> {
    throw new Error("ClickHouse does not support OLTP row-level UPDATE transactions.");
  }

  async listDatabases(): Promise<string[]> {
    const res = await this.query("SELECT name FROM system.databases ORDER BY name");
    return res.rows.map((r) => String(r.name ?? ""));
  }

  async listSchemas(): Promise<string[]> {
    return this.listDatabases();
  }

  async listTables(schema = this.database, options: { limit?: number } = {}): Promise<TableInfo[]> {
    const limit = normalizeTableListLimit(options.limit);
    const limClause = limit > 0 ? ` LIMIT ${limit}` : "";
    const res = await this.query(
      `SELECT name, engine FROM system.tables WHERE database = '${escapeSqlStr(schema)}' ORDER BY name${limClause}`,
    );
    void isTableListTruncated(res.rows.length, limit);
    return res.rows.map((r) => ({
      schema,
      name: String(r.name ?? ""),
      type: String(r.engine ?? "").toLowerCase().includes("view") ? "view" : "table",
    }));
  }

  async findTable(table: string, schema = this.database): Promise<TableInfo | undefined> {
    const res = await this.query(
      `SELECT name, engine FROM system.tables WHERE database = '${escapeSqlStr(schema)}' AND name = '${escapeSqlStr(table)}' LIMIT 1`,
    );
    const row = res.rows[0];
    if (!row) return undefined;
    return {
      schema,
      name: String(row.name ?? ""),
      type: String(row.engine ?? "").toLowerCase().includes("view") ? "view" : "table",
    };
  }

  async listTablePartitions(): Promise<TableInfo[]> {
    return [];
  }

  async listFunctions(): Promise<DatabaseFunctionInfo[]> {
    return [];
  }

  async getTableColumns(table: string, schema = this.database): Promise<ColumnInfo[]> {
    const res = await this.query(
      `SELECT name, type, default_expression, is_in_primary_key, position FROM system.columns WHERE database = '${escapeSqlStr(schema)}' AND table = '${escapeSqlStr(table)}' ORDER BY position`,
    );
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

  async getTableForeignKeys(): Promise<TableForeignKeyInfo[]> {
    return [];
  }

  async getTableIndexes(): Promise<TableIndexInfo[]> {
    return [];
  }

  async readTable(table: string, schema = this.database): Promise<QueryResult> {
    return this.query(`SELECT * FROM ${quoteIdent(schema)}.${quoteIdent(table)} LIMIT ${WEB_PREVIEW_MAX_ROWS}`, [], {
      preview: true,
    });
  }

  async readTablePage(): Promise<QueryResult> {
    throw new Error("ClickHouse does not support OLTP keyset table transfer pages.");
  }

  async createTable(table: string, columns: ImportTableColumn[], schema = this.database): Promise<void> {
    const typeMap: Record<ImportTableColumn["type"], string> = {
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

  async insertRows(table: string, columns: string[], rows: unknown[][], schema = this.database): Promise<number> {
    const objects = rows.map((vals) => {
      const obj: Record<string, unknown> = {};
      columns.forEach((col, i) => {
        obj[col] = vals[i] ?? null;
      });
      return obj;
    });
    return this.bulkInsertJsonEachRow(schema, table, objects);
  }

  async close(): Promise<void> {}

  async importGeoJsonFeatures(
    schema: string,
    table: string,
    featureCollection: { features?: Array<{ properties?: Record<string, unknown>; geometry?: { type: string; coordinates: unknown } }> },
    mode: "wkt" | "geojson" | "lon-lat" = "wkt",
    createTable = true,
  ): Promise<number> {
    const features = featureCollection.features ?? [];
    if (features.length === 0) return 0;

    const toWkt = (geom?: { type: string; coordinates: unknown }): string | null => {
      if (!geom) return null;
      const ring = (r: unknown[]) => `(${r.map((c) => { const p = c as number[]; return `${p[0]} ${p[1]}`; }).join(", ")})`;
      if (geom.type === "Point") {
        const p = geom.coordinates as number[];
        return `POINT(${p[0]} ${p[1]})`;
      }
      if (geom.type === "LineString") return `LINESTRING${ring(geom.coordinates as unknown[])}`;
      if (geom.type === "Polygon") return `POLYGON(${(geom.coordinates as unknown[][]).map(ring).join(", ")})`;
      return null;
    };

    const propKeys: string[] = [];
    const rows: Record<string, unknown>[] = [];
    features.forEach((feat, idx) => {
      const row: Record<string, unknown> = { id: idx + 1 };
      for (const [k, v] of Object.entries(feat.properties ?? {})) {
        if (k === "id") continue;
        if (!propKeys.includes(k)) propKeys.push(k);
        row[k] = v === null || v === undefined ? null : typeof v === "string" ? v : JSON.stringify(v);
      }
      if (mode === "wkt") row.geom_wkt = toWkt(feat.geometry) ?? "";
      if (mode === "geojson") row.geom_geojson = feat.geometry ? JSON.stringify(feat.geometry) : "";
      if (mode === "lon-lat" && feat.geometry?.type === "Point") {
        const p = feat.geometry.coordinates as number[];
        row.lon = p[0];
        row.lat = p[1];
      }
      rows.push(row);
    });

    if (createTable) {
      const defs = ["`id` UInt64", ...propKeys.map((k) => `${quoteIdent(k)} Nullable(String)`)];
      if (mode === "wkt") defs.push("`geom_wkt` String");
      if (mode === "geojson") defs.push("`geom_geojson` String");
      if (mode === "lon-lat") defs.push("`lon` Float64", "`lat` Float64");
      const target = schema.trim() ? `${quoteIdent(schema)}.${quoteIdent(table)}` : quoteIdent(table);
      await this.postSql(`CREATE TABLE IF NOT EXISTS ${target} (${defs.join(", ")}) ENGINE = MergeTree() ORDER BY \`id\``, { database: schema });
    }

    return this.bulkInsertJsonEachRow(schema, table, rows);
  }
}
