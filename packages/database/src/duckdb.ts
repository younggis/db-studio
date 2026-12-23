import { existsSync } from "node:fs";
import { DuckDBInstance, type DuckDBConnection } from "@duckdb/node-api";
import {
  type ColumnInfo,
  type DatabaseFunctionInfo,
  type ParameterizedSqlStatement,
  type QueryResult,
  type QueryResultBatch,
  type QueryStreamOptions,
  type TableForeignKeyInfo,
  type TableIndexInfo,
  type TableInfo,
} from "@db-studio/shared";
import {
  batchBufferedQueryResult,
  normalizeTableListLimit,
  throwIfQueryAborted,
  type DatabaseAdapter,
  type ImportTableColumn,
  type QueryExecutionOptions,
  type TableTransferReadOptions,
} from "./adapter.js";
import { QueryPreview } from "./query-preview.js";
import { resultRow, uniqueColumns } from "./result-columns.js";

export interface DuckDbConnectionConfig {
  /** Database file path or ":memory:". */
  path: string;
  /** Open the database file in read-only mode (ignored for ":memory:"). */
  readOnly?: boolean;
}

export function duckdbConfigFromEnvironment(
  env: NodeJS.ProcessEnv = process.env,
): DuckDbConnectionConfig {
  const path = env.DBSTUDIO_DUCKDB_PATH?.trim();
  if (!path) {
    throw new Error("Set DBSTUDIO_DUCKDB_PATH to the DuckDB database file path (or ':memory:').");
  }
  const readOnlyRaw = env.DBSTUDIO_DUCKDB_READ_ONLY?.trim().toLowerCase();
  const readOnly = readOnlyRaw === "1" || readOnlyRaw === "true" || readOnlyRaw === "yes";
  return { path, readOnly };
}

function sqlLiteral(value: unknown): string {
  if (value === null || value === undefined) return "NULL";
  if (typeof value === "boolean") return value ? "TRUE" : "FALSE";
  if (typeof value === "number") {
    if (!Number.isFinite(value)) throw new Error("DuckDB parameter must be a finite number.");
    return String(value);
  }
  if (typeof value === "bigint") return String(value);
  if (value instanceof Date) return `'${value.toISOString().replaceAll("'", "''")}'`;
  if (value instanceof Uint8Array) {
    const hex = Buffer.from(value).toString("hex");
    return `decode('${hex}')::BLOB`;
  }
  return `'${String(value).replaceAll("'", "''")}'`;
}

/**
 * Safely interpolates positional `?` placeholders outside SQL string literals,
 * quoted identifiers, and comments.
 */
export function interpolateDuckDbParameters(sql: string, parameters: unknown[] = []): string {
  if (parameters.length === 0) return sql;
  let paramIndex = 0;
  const output = sql.replace(
    /--[^\n]*|\/\*[\s\S]*?\*\/|'(?:''|[^'])*'|"(?:""|[^"])*"|\?/g,
    (token) => {
      if (token !== "?") return token;
      if (paramIndex >= parameters.length) {
        throw new Error(`Missing DuckDB parameter for placeholder #${paramIndex + 1}.`);
      }
      return sqlLiteral(parameters[paramIndex++]);
    },
  );
  if (paramIndex < parameters.length) {
    throw new Error(`Too many DuckDB parameters: expected ${paramIndex}, got ${parameters.length}.`);
  }
  return output;
}

function duckDbCommand(sql: string): string | undefined {
  let depth = 0;
  let cte = false;
  for (const [token] of sql.matchAll(/--[^\n]*|\/\*[\s\S]*?\*\/|'(?:''|[^'])*'|"(?:""|[^"])*"|[()]|\w+/g)) {
    if (token === "(") depth++;
    else if (token === ")") depth--;
    else if (!depth && /^\w/.test(token)) {
      const word = token.toUpperCase();
      if (word === "WITH") cte = true;
      else if (!cte || /^(SELECT|INSERT|UPDATE|DELETE|COPY|CREATE|DROP|ALTER|SUMMARIZE|DESCRIBE|SHOW|PRAGMA|EXPLAIN)$/.test(word)) {
        return word;
      }
    }
  }
  return undefined;
}

function quoteIdent(name: string): string {
  return `"${name.replaceAll('"', '""')}"`;
}

function quoteString(value: string): string {
  return `'${value.replaceAll("'", "''")}'`;
}

function isMemoryPath(path: string): boolean {
  return path.trim() === ":memory:";
}

function isMutation(command?: string): boolean {
  return /^(INSERT|UPDATE|DELETE)$/.test(command ?? "");
}

function normalizeValue(value: unknown): unknown {
  if (typeof value === "bigint") {
    const asNum = Number(value);
    return Number.isSafeInteger(asNum) ? asNum : value.toString();
  }
  if (value instanceof Uint8Array) {
    return `0x${Buffer.from(value).toString("hex")}`;
  }
  if (Array.isArray(value)) return value.map(normalizeValue);
  if (value && typeof value === "object" && !(value instanceof Date)) {
    const out: Record<string, unknown> = {};
    for (const [k, v] of Object.entries(value)) out[k] = normalizeValue(v);
    return out;
  }
  return value;
}

/**
 * In-process embedded DuckDB adapter backed by `@duckdb/node-api`.
 * Zero external CLI required; `:memory:` sessions persist across queries on the
 * same adapter instance.
 */
export class DuckDbAdapter implements DatabaseAdapter {
  private readonly config: DuckDbConnectionConfig;
  private instancePromise?: Promise<DuckDBInstance>;
  private connectionPromise?: Promise<DuckDBConnection>;

  constructor(config: DuckDbConnectionConfig) {
    if (!config.path?.trim()) {
      throw new Error("DuckDB database path cannot be empty (use a file path or ':memory:').");
    }
    this.config = { ...config, path: config.path.trim() };
  }

  private async getConnection(): Promise<DuckDBConnection> {
    if (!this.instancePromise) {
      const target = this.config.path;
      const memory = isMemoryPath(target);
      if (!memory && this.config.readOnly && !existsSync(target)) {
        throw new Error(`DuckDB database file does not exist: ${target}`);
      }
      const options = !memory && this.config.readOnly ? { access_mode: "READ_ONLY" } : undefined;
      this.instancePromise = DuckDBInstance.create(target, options);
    }
    if (!this.connectionPromise) {
      this.connectionPromise = this.instancePromise.then((inst) => inst.connect());
    }
    return this.connectionPromise;
  }

  private async runRows(sql: string, signal?: AbortSignal): Promise<{ columns: string[]; rows: unknown[][] }> {
    throwIfQueryAborted(signal);
    const conn = await this.getConnection();
    throwIfQueryAborted(signal);
    const reader = await conn.runAndReadAll(sql);
    throwIfQueryAborted(signal);
    const columns = reader.columnNames();
    const rawRows = reader.getRowsJS();
    const rows = rawRows.map((r) => r.map(normalizeValue));
    return { columns, rows };
  }

  async testConnection(): Promise<{ database: string; serverVersion: string }> {
    const { rows } = await this.runRows("SELECT current_database() AS database, version() AS version;");
    const first = rows[0];
    if (!first) throw new Error("DuckDB did not return connection version metadata.");
    return {
      database: String(first[0] ?? (isMemoryPath(this.config.path) ? ":memory:" : this.config.path)),
      serverVersion: String(first[1] ?? "DuckDB"),
    };
  }

  async query(
    sql: string,
    parameters: unknown[] = [],
    options: QueryExecutionOptions = {},
  ): Promise<QueryResult> {
    const startTime = new Date();
    throwIfQueryAborted(options.signal);
    const effectiveSql = interpolateDuckDbParameters(sql, parameters);
    const command = duckDbCommand(effectiveSql);

    try {
      const { columns: rawColumns, rows: rawRows } = await this.runRows(effectiveSql, options.signal);
      const columns = uniqueColumns(rawColumns);
      let rows: Record<string, unknown>[];
      let rowCount: number;
      let preview: QueryResult["preview"];

      if (options.preview || options.rowCollector) {
        const bounded = new QueryPreview(options.deferLargeCells);
        rowCount = 0;
        for (const raw of rawRows) {
          const row = resultRow(columns, raw);
          if (options.rowCollector) options.rowCollector.add(row);
          else bounded.add(row);
          rowCount++;
        }
        rows = bounded.rows;
        preview = bounded.omissions;
      } else {
        rows = rawRows.map((raw) => resultRow(columns, raw));
        rowCount = rows.length;
      }

      const endTime = new Date();
      return {
        columns,
        rows,
        rowCount,
        command,
        ...(preview ? { preview } : {}),
        metrics: {
          startTime,
          endTime,
          duration: endTime.getTime() - startTime.getTime(),
          rowCount,
          affectedRows: isMutation(command) ? rowCount : undefined,
          status: "success",
        },
      };
    } catch (error) {
      const message = error instanceof Error ? error.message : String(error);
      throw new Error(message, { cause: error });
    }
  }

  async *queryStream(
    sql: string,
    parameters: unknown[] = [],
    options: QueryStreamOptions = {},
  ): AsyncIterable<QueryResultBatch> {
    const result = await this.query(sql, parameters, { signal: options.signal });
    yield* batchBufferedQueryResult(result, options);
  }

  async updateRows(_statements: ParameterizedSqlStatement[]): Promise<QueryResult[]> {
    throw new Error("DuckDB adapter does not support transactional row-level editing yet.");
  }

  async listDatabases(): Promise<string[]> {
    const { rows } = await this.runRows(
      "SELECT DISTINCT catalog_name AS name FROM information_schema.schemata ORDER BY 1;",
    );
    return rows.map((row) => String(row[0] ?? "")).filter(Boolean);
  }

  async listSchemas(): Promise<string[]> {
    const { rows } = await this.runRows(
      "SELECT schema_name AS name FROM information_schema.schemata WHERE catalog_name = current_database() ORDER BY 1;",
    );
    const schemas = rows.map((row) => String(row[0] ?? "")).filter(Boolean);
    return schemas.length > 0 ? schemas : ["main"];
  }

  async listTables(schema = "main", options: { limit?: number } = {}): Promise<TableInfo[]> {
    const limit = normalizeTableListLimit(options.limit);
    const limitClause = limit > 0 ? ` LIMIT ${limit}` : "";
    const { rows } = await this.runRows(
      `SELECT table_schema, table_name, table_type ` +
        `FROM information_schema.tables ` +
        `WHERE table_schema = ${quoteString(schema)} ` +
        `ORDER BY table_type, table_name${limitClause};`,
    );
    return rows.map((row) => ({
      schema: String(row[0] ?? schema),
      name: String(row[1] ?? ""),
      type: String(row[2] ?? "BASE TABLE").toUpperCase().includes("VIEW") ? "view" : "table",
    }));
  }

  async findTable(table: string, schema = "main"): Promise<TableInfo | undefined> {
    const { rows } = await this.runRows(
      `SELECT table_schema, table_name, table_type ` +
        `FROM information_schema.tables ` +
        `WHERE table_schema = ${quoteString(schema)} AND table_name = ${quoteString(table)} LIMIT 1;`,
    );
    const row = rows[0];
    if (!row) return undefined;
    return {
      schema: String(row[0] ?? schema),
      name: String(row[1] ?? table),
      type: String(row[2] ?? "BASE TABLE").toUpperCase().includes("VIEW") ? "view" : "table",
    };
  }

  async listTablePartitions(_table: string, _schema?: string): Promise<TableInfo[]> {
    return [];
  }

  async listFunctions(_schema?: string): Promise<DatabaseFunctionInfo[]> {
    return [];
  }

  async getTableColumns(table: string, schema = "main"): Promise<ColumnInfo[]> {
    const { rows } = await this.runRows(
      `SELECT column_name, data_type, is_nullable, column_default ` +
        `FROM information_schema.columns ` +
        `WHERE table_schema = ${quoteString(schema)} AND table_name = ${quoteString(table)} ` +
        `ORDER BY ordinal_position;`,
    );
    return rows.map((row, index) => ({
      name: String(row[0] ?? ""),
      dataType: String(row[1] ?? "ANY"),
      nullable: String(row[2] ?? "YES").toUpperCase() === "YES",
      primaryKey: false,
      defaultValue: row[3] == null ? null : String(row[3]),
      ordinalPosition: index + 1,
    }));
  }

  async getTableForeignKeys(_table: string, _schema?: string): Promise<TableForeignKeyInfo[]> {
    return [];
  }

  async getTableIndexes(_table: string, _schema?: string): Promise<TableIndexInfo[]> {
    return [];
  }

  async readTable(table: string, schema = "main"): Promise<QueryResult> {
    return this.query(`SELECT * FROM ${quoteIdent(schema)}.${quoteIdent(table)} LIMIT 1000;`);
  }

  async readTablePage(
    table: string,
    columns: string[],
    _primaryKeys: string[],
    _cursor: unknown[] | undefined,
    limit: number,
    schema = "main",
    _options?: TableTransferReadOptions,
  ): Promise<QueryResult> {
    const projection = columns.length > 0 ? columns.map(quoteIdent).join(", ") : "*";
    const safeLimit = Math.max(1, Math.min(100_000, Math.floor(limit)));
    return this.query(
      `SELECT ${projection} FROM ${quoteIdent(schema)}.${quoteIdent(table)} LIMIT ${safeLimit};`,
    );
  }

  async createTable(_table: string, _columns: ImportTableColumn[], _schema?: string): Promise<void> {
    throw new Error("DuckDB adapter does not support the relational table importer yet.");
  }

  async insertRows(_table: string, _columns: string[], _rows: unknown[][], _schema?: string): Promise<number> {
    throw new Error("DuckDB adapter does not support relational batch row insertion yet.");
  }

  async close(): Promise<void> {
    if (this.connectionPromise) {
      const conn = await this.connectionPromise.catch(() => undefined);
      conn?.closeSync();
      this.connectionPromise = undefined;
    }
    if (this.instancePromise) {
      const inst = await this.instancePromise.catch(() => undefined);
      inst?.closeSync();
      this.instancePromise = undefined;
    }
  }
}
