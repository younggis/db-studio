import { uniqueColumns, resultRow } from "./result-columns.js";
import { DatabaseSync } from "node:sqlite";
import { setImmediate } from "node:timers/promises";
import { QueryPreview } from "./query-preview.js";
import { decodeGeoPackageGeometry, decodeSpatiaLiteGeometry, encodeGeoPackageGeometry, encodeSpatiaLiteGeometry, isSpatiaLiteGeometryBlob, isSpatialTransferValue, type ColumnInfo, type DatabaseFunctionInfo, type ParameterizedSqlStatement, type QueryResult, type QueryResultBatch, type QueryStreamOptions, type TableInfo } from "@db-studio/shared";
import { assertSingleRowAffected, buildCreateTableStatement, buildTableTransferPageQuery, groupForeignKeyRows, groupTableIndexRows, normalizeTableListLimit, queryStreamBatchSize, throwIfQueryAborted, throwIfQueryStreamAborted, validateUpdateStatements, type ImportTableColumn, type QueryExecutionOptions, type TableIndexMetadataRow, type TableTransferReadOptions, type TransactionDmlStatement } from "./adapter.js";

function sqliteCommand(sql: string) {
  let depth = 0;
  let cte = false;
  for (const [token] of sql.matchAll(/--[^\n]*|\/\*[\s\S]*?\*\/|'(?:''|[^'])*'|"(?:""|[^"])*"|\[[^\]]*\]|[\x60][^\x60]*[\x60]|[()]|\w+/g)) {
    if (token === "(") depth++;
    else if (token === ")") depth--;
    else if (!depth && /^\w/.test(token)) {
      const word = token.toUpperCase();
      if (word === "WITH") cte = true;
      else if (!cte || /^(SELECT|INSERT|UPDATE|DELETE|REPLACE|VALUES)$/.test(word)) return word;
    }
  }
}

function isMutation(command?: string) {
  return /^(INSERT|UPDATE|DELETE|REPLACE)$/.test(command ?? "");
}

export interface SqliteConnectionConfig {
  path: string;
  readOnly?: boolean;
}

export function sqliteConfigFromEnvironment(
  env: NodeJS.ProcessEnv = process.env,
): SqliteConnectionConfig {
  const path = env.DBSTUDIO_SQLITE_PATH?.trim();
  if (!path) {
    throw new Error("Set DBSTUDIO_SQLITE_PATH to the SQLite database file path.");
  }
  return { path };
}

export class SqliteAdapter {
  private readonly database: DatabaseSync;

  constructor(config: SqliteConnectionConfig) {
    if (!config.path.trim()) throw new Error("SQLite database path cannot be empty.");
    this.database = new DatabaseSync(config.path, { readOnly: config.readOnly ?? false });
  }

  async testConnection(): Promise<{ database: string; serverVersion: string }> {
    const row = this.database.prepare("SELECT sqlite_version() AS version").get() as
      | { version: string }
      | undefined;
    if (!row) throw new Error("SQLite did not return its version.");
    return {
      database: this.database.location() ?? ":memory:",
      serverVersion: row.version,
    };
  }

  async query(sql: string, parameters: unknown[] = [], options: QueryExecutionOptions = {}): Promise<QueryResult> {
    const startTime = new Date();
    let status: 'success' | 'error' = 'success';
    let errorMessage: string | undefined;

    try {
      throwIfQueryAborted(options.signal);
      const statement = this.database.prepare(sql);
      const bindings = normalizeParameters(parameters);
      const columns = uniqueColumns(statement.columns().map((column) => column.name));
      if (columns.length) statement.setReturnArrays(true);
      const command = sqliteCommand(sql);
      if (columns.length > 0) {
        const { rowCollector } = options;
        let rows: Record<string, unknown>[];
        let rowCount: number;
        let preview: QueryResult["preview"];
        if (options.preview || rowCollector) {
          const bounded = new QueryPreview(options.deferLargeCells);
          rowCount = 0;
          for (const raw of statement.iterate(...bindings)) {
            const row = resultRow(columns, raw);
            if (rowCollector) rowCollector.add(row);
            else bounded.add(row);
            if (++rowCount % 128 === 0) {
              // Return control between batches so Node can service other IPC.
              await setImmediate();
              throwIfQueryAborted(options.signal);
            }
          }
          rows = bounded.rows;
          preview = bounded.omissions;
        } else {
          rows = statement.all(...bindings).map(row => resultRow(columns, row));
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
            status: 'success',
          },
        };
      }

      const result = statement.run(...bindings);
      const endTime = new Date();
      const affectedRows = isMutation(command) ? Number(result.changes) : 0;
      return {
        columns: [],
        rows: [],
        rowCount: affectedRows,
        command,
        metrics: {
          startTime,
          endTime,
          duration: endTime.getTime() - startTime.getTime(),
          rowCount: affectedRows,
          affectedRows,
          status: 'success',
        },
      };
    } catch (error) {
      const endTime = new Date();
      status = 'error';
      errorMessage = error instanceof Error ? error.message : 'Unknown error';

      const enhancedError = error as any;
      enhancedError.metrics = {
        startTime,
        endTime,
        duration: endTime.getTime() - startTime.getTime(),
        rowCount: 0,
        status,
        errorMessage,
      };
      throw enhancedError;
    }
  }

  async *queryStream(sql: string, parameters: unknown[] = [], options: QueryStreamOptions = {}): AsyncGenerator<QueryResultBatch> {
    throwIfQueryStreamAborted(options.signal);
    const statement = this.database.prepare(sql);
    const bindings = normalizeParameters(parameters);
    const columns = uniqueColumns(statement.columns().map((column) => column.name));
    if (columns.length) statement.setReturnArrays(true);
    const command = sqliteCommand(sql);
    if (columns.length === 0) {
      const result = statement.run(...bindings);
      yield { columns: [], rows: [], rowCount: isMutation(command) ? Number(result.changes) : 0, command };
      return;
    }

    const batchSize = queryStreamBatchSize(options);
    let rows: Record<string, unknown>[] = [];
    let yielded = false;
    for (const raw of statement.iterate(...bindings)) {
      const row = resultRow(columns, raw);
      throwIfQueryStreamAborted(options.signal);
      rows.push(row);
      if (rows.length < batchSize) continue;
      yielded = true;
      yield { columns, rows, rowCount: rows.length, command };
      rows = [];
      await setImmediate();
    }
    throwIfQueryStreamAborted(options.signal);
    if (rows.length > 0 || !yielded) yield { columns, rows, rowCount: rows.length, command };
  }

  async updateRows(statements: ParameterizedSqlStatement[]): Promise<QueryResult[]> {
    const batch = validateUpdateStatements(statements);
    if (batch.length === 0) return [];
    this.database.exec("BEGIN IMMEDIATE");
    const results: QueryResult[] = [];
    try {
      for (const statement of batch) {
        const result = this.database.prepare(statement.sql).run(...normalizeParameters(statement.parameters));
        const rowCount = Number(result.changes);
        assertSingleRowAffected(rowCount);
        results.push({
          columns: [],
          rows: [],
          rowCount,
          command: "UPDATE",
        });
      }
      this.database.exec("COMMIT");
      return results;
    } catch (error) {
      try { this.database.exec("ROLLBACK"); } catch { /* Preserve the update error if rollback itself fails. */ }
      throw error;
    }
  }

  async executeTransactionStatements(statements: TransactionDmlStatement[]): Promise<QueryResult[]> {
    if (statements.length === 0) return [];
    this.database.exec("BEGIN IMMEDIATE");
    const results: QueryResult[] = [];
    try {
      for (const statement of statements) {
        const prepared = this.database.prepare(statement.sql);
        const bindings = normalizeParameters(statement.parameters);
        const columns = uniqueColumns(prepared.columns().map((column) => column.name));
        const command = sqliteCommand(statement.sql);
        if (columns.length > 0) {
          prepared.setReturnArrays(true);
          const rows = prepared.all(...bindings).map((row) => resultRow(columns, row));
          const rowCount = rows.length;
          if (statement.expectedRowCount !== undefined && rowCount !== statement.expectedRowCount) {
            throw new Error(
              `Expected ${statement.expectedRowCount} row(s) in SQLite transaction, but got ${rowCount}; rolled back.`,
            );
          }
          results.push({ columns, rows, rowCount, command });
        } else {
          const result = prepared.run(...bindings);
          const rowCount = Number(result.changes);
          if (statement.expectedRowCount !== undefined && rowCount !== statement.expectedRowCount) {
            throw new Error(
              `Expected ${statement.expectedRowCount} affected row(s) in SQLite transaction, but got ${rowCount}; rolled back.`,
            );
          }
          results.push({ columns: [], rows: [], rowCount, command });
        }
      }
      this.database.exec("COMMIT");
      return results;
    } catch (error) {
      try { this.database.exec("ROLLBACK"); } catch { /* Preserve the transaction error. */ }
      throw error;
    }
  }

  async listDatabases(): Promise<string[]> {
    const rows = this.database.prepare("PRAGMA database_list").all() as Array<{ name: string }>;
    return rows.map((row) => row.name);
  }

  async listSchemas(): Promise<string[]> {
    const databases = await this.listDatabases();
    return [...new Set([...databases, "temp"])];
  }

  async listTables(schema = "main", options: { limit?: number } = {}): Promise<TableInfo[]> {
    const databaseNames = await this.listDatabases();
    if (schema !== "temp" && !databaseNames.includes(schema)) {
      throw new Error(`SQLite schema '${schema}' is not attached to this connection.`);
    }
    const identifier = `"${schema.replaceAll('"', '""')}"`;
    // Bound the catalog read so a database with thousands of tables cannot
    // stall the object browser.
    const limit = normalizeTableListLimit(options.limit);
    const rows = this.database
      .prepare(
        `SELECT name, type FROM ${identifier}.sqlite_master WHERE type IN ('table', 'view') AND name NOT LIKE 'sqlite_%' ORDER BY name`
          + (limit > 0 ? ` LIMIT ${limit}` : ""),
      )
      .all() as Array<{ name: string; type: string }>;
    return rows.map((row) => ({
      schema,
      name: row.name,
      type: row.type === "view" ? "view" : "table",
    }));
  }

  async findTable(table: string, schema = "main"): Promise<TableInfo | undefined> {
    // Exact single-object lookup, unaffected by the listTables ceiling.
    const databaseNames = await this.listDatabases();
    if (schema !== "temp" && !databaseNames.includes(schema)) {
      throw new Error(`SQLite schema '${schema}' is not attached to this connection.`);
    }
    const identifier = `"${schema.replaceAll('"', '""')}"`;
    const row = this.database
      .prepare(
        `SELECT name, type FROM ${identifier}.sqlite_master WHERE type IN ('table', 'view') AND name = ?`,
      )
      .get(table) as { name: string; type: string } | undefined;
    if (!row) return undefined;
    return {
      schema,
      name: row.name,
      type: row.type === "view" ? "view" : "table",
    };
  }

  async listTablePartitions(table: string, schema = "main"): Promise<TableInfo[]> {
    // SQLite has no partitioned tables; there is nothing to list.
    void table;
    void schema;
    return [];
  }

  async listFunctions(_schema = "main"): Promise<DatabaseFunctionInfo[]> {
    // SQLite functions are registered by the current connection and are not
    // persistent schema objects, so there is nothing to show in the browser.
    return [];
  }

  async getTableColumns(table: string, schema = "main"): Promise<ColumnInfo[]> {
    const databaseNames = await this.listDatabases();
    if (schema !== "temp" && !databaseNames.includes(schema)) {
      throw new Error(`SQLite schema '${schema}' is not attached to this connection.`);
    }
    const quotedSchema = `"${schema.replaceAll('"', '""')}"`;
    const quotedTable = `"${table.replaceAll('"', '""')}"`;
    const rows = this.database
      .prepare(`PRAGMA ${quotedSchema}.table_xinfo(${quotedTable})`)
      .all() as Array<{
      cid: number;
      name: string;
      type: string;
      notnull: number;
      dflt_value: unknown;
      pk: number;
      hidden: number;
    }>;
    if (rows.length === 0) {
      throw new Error(`SQLite table or view '${schema}.${table}' was not found.`);
    }
    return rows.filter((row) => row.hidden !== 1).map((row) => ({
      name: row.name,
      dataType: row.type,
      nullable: row.notnull === 0 && row.pk === 0,
      defaultValue: row.dflt_value === null || row.dflt_value === undefined
        ? null
        : String(row.dflt_value),
      primaryKey: row.pk > 0,
      ordinalPosition: Number(row.cid) + 1,
    }));
  }

  async getTableForeignKeys(table: string, schema = "main") {
    const databaseNames = await this.listDatabases();
    if (schema !== "temp" && !databaseNames.includes(schema)) throw new Error("SQLite schema '" + schema + "' is not attached to this connection.");
    const quotedSchema = "\"" + schema.replaceAll("\"", "\"\"") + "\"";
    const quotedTable = "\"" + table.replaceAll("\"", "\"\"") + "\"";
    const sql = "PRAGMA " + quotedSchema + ".foreign_key_list(" + quotedTable + ")";
    const rows = this.database.prepare(sql).all() as Array<{ id: number; seq: number; table: string; from: string; to: string }>;
    return groupForeignKeyRows(rows.sort((a, b) => a.id - b.id || a.seq - b.seq).map((row) => ({
      name: "fk_" + row.id,
      column_name: row.from,
      referenced_schema: schema,
      referenced_table: row.table,
      referenced_column: row.to,
    })));
  }

  async getTableIndexes(table: string, schema = "main") {
    const databaseNames = await this.listDatabases();
    if (schema !== "temp" && !databaseNames.includes(schema)) {
      throw new Error(`SQLite schema '${schema}' is not attached to this connection.`);
    }
    const quotedSchema = `"${schema.replaceAll('"', '""')}"`;
    const quotedTable = `"${table.replaceAll('"', '""')}"`;
    const indexes = this.database
      .prepare(`PRAGMA ${quotedSchema}.index_list(${quotedTable})`)
      .all() as Array<{ name: string; unique: number; origin: string }>;
    const rows: TableIndexMetadataRow[] = [];
    for (const index of indexes) {
      const quotedIndex = `"${index.name.replaceAll('"', '""')}"`;
      const columns = this.database
        .prepare(`PRAGMA ${quotedSchema}.index_info(${quotedIndex})`)
        .all() as Array<{ seqno: number; name: string | null }>;
      for (const column of columns) {
        rows.push({
          name: index.name,
          column_name: column.name ?? `[expression ${column.seqno + 1}]`,
          is_unique: index.unique,
          is_primary_key: index.origin === "pk",
        });
      }
      if (columns.length === 0) {
        rows.push({
          name: index.name,
          is_unique: index.unique,
          is_primary_key: index.origin === "pk",
        });
      }
    }
    return groupTableIndexRows(rows);
  }

  async readTable(table: string, schema = "main"): Promise<QueryResult> {
    const quotedSchema = quoteIdentifier(schema);
    const quotedTable = quoteIdentifier(table);
    return this.query(`SELECT * FROM ${quotedSchema}.${quotedTable}`);
  }

  async readTablePage(table: string, columns: string[], primaryKeys: string[], cursor: unknown[] | undefined, limit: number, schema = "main", options: TableTransferReadOptions = {}): Promise<QueryResult> {
    const query = buildTableTransferPageQuery("sqlite", schema, table, columns, primaryKeys, cursor, limit, options);
    const result = await this.query(query.sql, query.parameters);
    const spatialColumns = options.spatialWkbColumns ?? [];
    if (!spatialColumns.length) return result;
    const rows = result.rows.map((row) => {
      const normalized: Record<string, unknown> = { ...row };
      for (const column of spatialColumns) {
        const key = Object.keys(normalized).find((candidate) =>
          candidate.toLocaleUpperCase("en-US") === column.toLocaleUpperCase("en-US")) ?? column;
        const value = normalized[key];
        if (value === null || value === undefined) {
          normalized[key] = null;
          continue;
        }
        const geometry = isSpatiaLiteGeometryBlob(value)
          ? decodeSpatiaLiteGeometry(value)
          : decodeGeoPackageGeometry(value);
        if (geometry === null) throw new Error(`SQLite spatial column '${column}' returned an empty geometry value.`);
        normalized[key] = geometry;
      }
      return normalized;
    });
    return { ...result, rows };
  }

  async createTable(table: string, columns: ImportTableColumn[], schema = "main"): Promise<void> {
    this.database.exec(buildCreateTableStatement("sqlite", table, columns, schema));
  }

  async insertRows(table: string, columns: string[], rows: unknown[][], schema = "main"): Promise<number> {
    if (columns.length === 0) throw new Error("At least one destination column is required.");
    if (rows.length === 0) return 0;
    let spatialiteTarget = false;
    if (rows.some((row) => row.some(isSpatialTransferValue))) {
      try {
        spatialiteTarget = Boolean(this.database.prepare(
          "SELECT 1 FROM geometry_columns WHERE lower(f_table_name) = lower(?) LIMIT 1",
        ).get(table));
      } catch {
        // No SpatiaLite metadata table — this is a GeoPackage/plain SQLite database.
      }
    }
    const target = `${quoteIdentifier(schema)}.${quoteIdentifier(table)}`;
    const columnList = columns.map(quoteIdentifier).join(", ");
    const placeholders = columns.map(() => "?").join(", ");
    const statement = this.database.prepare(
      `INSERT INTO ${target} (${columnList}) VALUES (${placeholders})`,
    );
    this.database.exec("BEGIN");
    try {
      for (const row of rows) {
        const values = row.map((value) => {
          if (!isSpatialTransferValue(value)) return value;
          return spatialiteTarget
            ? encodeSpatiaLiteGeometry(value.wkb, value.srid ?? 0)
            : encodeGeoPackageGeometry(value.wkb, value.srid ?? 0);
        });
        statement.run(...normalizeParameters(values));
      }
      this.database.exec("COMMIT");
      return rows.length;
    } catch (error) {
      this.database.exec("ROLLBACK");
      throw error;
    }
  }

  async close(): Promise<void> {
    if (this.database.isOpen) this.database.close();
  }
}

function quoteIdentifier(value: string): string {
  return `"${value.replaceAll('"', '""')}"`;
}

type SqliteBinding = null | string | number | bigint | Uint8Array;

function normalizeParameters(parameters: unknown[]): SqliteBinding[] {
  return parameters.map((value) => {
    if (value === undefined || value === null) return null;
    if (typeof value === "boolean") return value ? 1 : 0;
    if (value instanceof Date) {
      if (Number.isNaN(value.getTime())) throw new TypeError("SQLite date parameters must be valid dates.");
      return value.toISOString();
    }
    if (
      typeof value === "string" ||
      typeof value === "number" ||
      typeof value === "bigint" ||
      ArrayBuffer.isView(value)
    ) {
      if (ArrayBuffer.isView(value)) {
        return new Uint8Array(value.buffer, value.byteOffset, value.byteLength);
      }
      return value;
    }
    if (value instanceof ArrayBuffer) return new Uint8Array(value);
    throw new TypeError("SQLite parameters must be scalar values or binary data.");
  });
}
