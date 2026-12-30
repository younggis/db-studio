import { uniqueColumns, resultRow } from "./result-columns.js";
import { Pool, Query, types as pgTypes, type PoolClient, type PoolConfig, type QueryResult as PgQueryResult } from "pg";
import { isQueryStreamCell, isSpatialTransferValue, type ColumnInfo, type DatabaseFunctionInfo, type ParameterizedSqlStatement, type QueryResult, type QueryResultBatch, type QueryStreamCell, type QueryStreamOptions, type TableInfo, type TlsCaCertificate, type TlsMode } from "@db-studio/shared";
import { assertSingleRowAffected, batchBufferedQueryResult, buildCreateTableStatement, buildTableTransferPageQuery, groupForeignKeyRows, groupTableIndexRows, normalizeTableListLimit, queryStreamBatchSize, throwIfQueryAborted, throwIfQueryStreamAborted, validateUpdateStatements, type DatabaseAdapter, type ImportTableColumn, type QueryExecutionOptions, type TableIndexMetadataRow, type TableTransferReadOptions, type TransactionDmlStatement } from "./adapter.js";
import { QueryPreview } from "./query-preview.js";

// Preserve raw PostgreSQL date/timestamp text (Navicat-style `YYYY-MM-DD HH:mm:ss`)
// instead of parsing into JS Date and serializing to UTC ISO-8601 (`...T16:00:00.000Z`).
pgTypes.setTypeParser(1082, (value: string) => value); // DATE
pgTypes.setTypeParser(1114, (value: string) => value); // TIMESTAMP WITHOUT TIME ZONE
pgTypes.setTypeParser(1184, (value: string) => value); // TIMESTAMP WITH TIME ZONE

export interface PostgresConnectionConfig extends Omit<PoolConfig, "password"> {
  password?: string;
  /** TLS mode; `require` tolerates a self-signed server certificate. */
  tlsMode?: TlsMode;
  /** PEM encoded certificate authorities for `verify-ca` / `verify-full`. */
  tlsCaCertificates?: TlsCaCertificate[];
}

/**
 * Map a TLS mode onto the `ssl` option that `pg` understands.
 *
 * `pg` maps `ssl: true` onto `rejectUnauthorized: true`, which rejects a
 * self-signed server certificate. That is exactly the case a managed Citus
 * deployment presents, so `require` has to spell out
 * `rejectUnauthorized: false` instead.
 */
export function postgresSslOption(
  tlsMode: TlsMode | undefined,
  caCertificates: TlsCaCertificate[] | undefined,
): PoolConfig["ssl"] {
  if (!tlsMode || tlsMode === "disable") return undefined;
  const ca = caCertificates?.map((certificate) => certificate.pem).filter(Boolean);
  if (tlsMode === "require") {
    // Encrypted, but the server certificate is not verified. This protects
    // against passive eavesdropping only.
    return { rejectUnauthorized: false, ...(ca?.length ? { ca } : {}) };
  }
  if (tlsMode === "verify-ca") {
    // The chain is verified against the supplied authorities, but the host
    // name in the certificate is not checked.
    return { rejectUnauthorized: true, ...(ca?.length ? { ca } : {}) };
  }
  // verify-full: pg checks the host name when a connection string is used;
  // with explicit host/port it relies on `checkServerIdentity` defaults.
  return { rejectUnauthorized: true, ...(ca?.length ? { ca } : {}) };
}

export function postgresConfigFromEnvironment(
  env: NodeJS.ProcessEnv = process.env,
): PostgresConnectionConfig {
  const connectionString = env.DBSTUDIO_DATABASE_URL || env.DATABASE_URL;
  const sslMode = (env.PGSSLMODE ?? "").trim().toLowerCase();
  const tlsMode: TlsMode | undefined =
    sslMode === "disable" ? "disable"
      : sslMode === "verify-ca" ? "verify-ca"
        : sslMode === "verify-full" ? "verify-full"
          : sslMode === "require" ? "require"
            : undefined;

  if (connectionString) {
    return { connectionString, connectionTimeoutMillis: 5_000, ...(tlsMode ? { tlsMode } : {}) };
  }

  if (!env.PGDATABASE || !env.PGUSER) {
    throw new Error(
      "Configure PostgreSQL with DATABASE_URL or PGDATABASE and PGUSER (PGHOST and PGPORT are optional).",
    );
  }

  const port = env.PGPORT ? Number(env.PGPORT) : 5432;
  if (!Number.isInteger(port) || port < 1 || port > 65_535) {
    throw new Error("PGPORT must be an integer between 1 and 65535.");
  }

  return {
    host: env.PGHOST || "localhost",
    port,
    database: env.PGDATABASE,
    user: env.PGUSER,
    password: env.PGPASSWORD || undefined,
    ...(tlsMode ? { tlsMode } : {}),
    connectionTimeoutMillis: 5_000,
  };
}

export class PostgresAdapter implements DatabaseAdapter {
  protected get legacyCatalog(): boolean { return false; }
  private readonly pool: Pool;
  private streamCursorSequence = 0;

  constructor(config: PostgresConnectionConfig) {
    // Keep one extra session available for pg_cancel_backend while a query is
    // occupying its checked-out client.
    const ssl = postgresSslOption(config.tlsMode, config.tlsCaCertificates);
    this.pool = new Pool({
      ...config,
      ...(ssl ? { ssl } : {}),
      max: Math.max(config.max ?? 4, 2),
      idleTimeoutMillis: config.idleTimeoutMillis ?? 10_000,
      keepAlive: true,
      keepAliveInitialDelayMillis: 15_000,
    });
    // A remote server may close an idle pooled connection between requests.
    // pg removes that client before emitting the error.
    this.pool.on("error", () => undefined);
  }

  async testConnection(): Promise<{ database: string; serverVersion: string }> {
    const result = await this.pool.query<{
      database: string;
      server_version: string;
    }>("SELECT current_database() AS database, current_setting('server_version') AS server_version");
    const row = result.rows[0];
    if (!row) throw new Error("PostgreSQL returned no connection details.");
    return { database: row.database, serverVersion: row.server_version };
  }

  async query(sql: string, parameters: unknown[] = [], options: QueryExecutionOptions = {}): Promise<QueryResult> {
    const startTime = new Date();
    let status: 'success' | 'error' = 'success';
    let errorMessage: string | undefined;
    let client: PoolClient | undefined;
    let abortHandler: (() => void) | undefined;

    try {
      const signal = options.signal;
      throwIfQueryAborted(signal);
      client = await this.pool.connect();
      const processIdResult = await client.query<{ pid: number }>("SELECT pg_backend_pid() AS pid");
      const processId = Number(processIdResult.rows[0]?.pid);
      if (!Number.isSafeInteger(processId) || processId <= 0) {
        throw new Error("PostgreSQL did not return the active query process id.");
      }
      abortHandler = () => {
        void this.pool.query("SELECT pg_cancel_backend($1)", [processId]).catch(() => undefined);
      };
      signal?.addEventListener("abort", abortHandler, { once: true });
      throwIfQueryAborted(signal);
      const queryStartTime = new Date();
      const rawResult: unknown = options.preview || options.rowCollector
        ? await this.collectQueryRows(client, sql, parameters, options.rowCollector, options.deferLargeCells)
        : await client.query({text: sql, values: parameters, rowMode: "array"});
      const endTime = new Date();
      // `pg` returns an array of Result objects when executing multi-statement SQL.
      // Pick the last statement that returned fields/rows, or fall back to the final statement.
      let result: (Partial<PgQueryResult> & { preview?: QueryResult["preview"] }) | undefined;
      if (Array.isArray(rawResult)) {
        const list = rawResult as Array<Partial<PgQueryResult> & { preview?: QueryResult["preview"] }>;
        for (let i = list.length - 1; i >= 0; i -= 1) {
          const candidate = list[i];
          if (candidate && ((Array.isArray(candidate.fields) && candidate.fields.length > 0) || (Array.isArray(candidate.rows) && candidate.rows.length > 0))) {
            result = candidate;
            break;
          }
        }
        result ??= list[list.length - 1];
      } else {
        result = rawResult as Partial<PgQueryResult> & { preview?: QueryResult["preview"] };
      }
      const rawRows = Array.isArray(result?.rows) ? result.rows : [];
      const fields = Array.isArray(result?.fields) ? result.fields : [];
      const columns = uniqueColumns(fields.map(field => field.name));
      const rows = rawRows.map(row => resultRow(columns, row));
      const rowCount = result?.rowCount ?? rows.length;

      // Detect geometry columns (heuristic: common geometry column names)
      const columnMetadata: Array<{ name: string; dataType?: string; geometryType?: any; srid?: number | null; coordinateDimension?: 2 | 3 | 4 }> = [];
      const geometryColumnNames = new Set(['geom', 'geometry', 'wkb_geometry', 'the_geom', 'shape']);

      // Extension OIDs are database-local. Only probe user-defined types;
      // text/JSON that happens to resemble an array must remain ordinary data.
      const candidateOids = [...new Set(fields.map(f => f.dataTypeID).filter(oid => oid >= 16384))];
      const vectorOids = new Set<number>();
      if (candidateOids.length && !signal?.aborted) {
        try {
          const types = await client.query(
            "SELECT oid FROM pg_catalog.pg_type WHERE typname = 'vector' AND oid = ANY($1::oid[])",
            [candidateOids],
          );
          for (const type of types.rows) vectorOids.add(Number(type.oid));
        } catch {
          // Preserve successful queries when catalog visibility is restricted.
        }
      }
      for (const [index, name] of columns.entries()) {
        const metadata: any = { name };
        const field = fields[index];
        if (vectorOids.has(field.dataTypeID)) {
          metadata.dataType = field.dataTypeModifier > 0 ? "vector(" + field.dataTypeModifier + ")" : "vector";
        }

        // Check if this looks like a geometry column by name pattern
        const lowerName = name.toLowerCase();
        const isLikelyGeometry = geometryColumnNames.has(lowerName) ||
                                 lowerName.includes('geom') ||
                                 lowerName.includes('geometry');

        if (isLikelyGeometry && rows.length > 0) {
          // Sample the first non-null value to detect geometry type
          const sampleValue = rows.find(row => row[name] != null)?.[name];
          if (sampleValue && Buffer.isBuffer(sampleValue)) {
            try {
              const { getWkbGeometryType } = await import('@db-studio/shared');
              const detectedType = getWkbGeometryType(sampleValue);
              if (detectedType && detectedType !== 'Unknown') {
                metadata.geometryType = detectedType;
                metadata.coordinateDimension = 2; // Default, could be enhanced
              }
            } catch {
              // Silently skip if WKB parsing fails
            }
          }
        }

        columnMetadata.push(metadata);
      }

      return {
        columns,
        rows: rows as Record<string, unknown>[],
        rowCount,
        command: result?.command ?? "",
        ...(result?.preview ? { preview: result.preview } : {}),
        columnMetadata: columnMetadata.some(c => c.geometryType || c.dataType) ? columnMetadata : undefined,
        metrics: {
          startTime: queryStartTime,
          endTime,
          duration: endTime.getTime() - queryStartTime.getTime(),
          rowCount,
          affectedRows: result.command !== 'SELECT' ? rowCount : undefined,
          status: 'success',
        },
      };
    } catch (error) {
      const endTime = new Date();
      status = 'error';
      errorMessage = error instanceof Error ? error.message : 'Unknown error';

      // Re-throw with metrics embedded if possible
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
    } finally {
      if (abortHandler) options.signal?.removeEventListener("abort", abortHandler);
      client?.release();
    }
  }

  private collectQueryRows(
    client: PoolClient, sql: string, parameters: unknown[], collector?: QueryExecutionOptions["rowCollector"], deferLargeCells = false,
  ): Promise<PgQueryResult & { preview?: QueryResult["preview"] }> {
    return new Promise((resolve, reject) => {
      let activeResult: PgQueryResult | undefined;
      let preview = new QueryPreview(deferLargeCells);
      let collectorError: unknown;
      let names: string[] = [];
      const config = { text: sql, values: parameters, rowMode: "array" as const };
      const query = new Query(config);
      // With a row listener and no callback, pg emits each row without also
      // keeping a copy of the complete result in memory.
      query.on("row", (row, result) => {
        if (activeResult !== result) {
          activeResult = result;
          names = uniqueColumns(result?.fields.map(field => field.name) ?? []);
          preview = new QueryPreview(deferLargeCells);
          collector?.reset();
          collectorError = undefined;
        }
        if (collectorError) return;
        try {
          if (collector) collector.add(resultRow(names, row));
          else preview.add(resultRow(names, row));
        } catch (error) {
          // Drain the response before returning the client to its pool.
          collectorError = error;
        }
      });
      query.once("end", (output: PgQueryResult | PgQueryResult[]) => {
        const result = Array.isArray(output) ? output[output.length - 1] : output;
        if (activeResult !== result) collector?.reset();
        else if (collectorError) { reject(collectorError); return; }
        resolve(activeResult === result ? { ...result, rows: preview.rows, preview: preview.omissions } : result);
      });
      query.once("error", reject);
      client.query(query);
    });
  }

  async *queryStream(sql: string, parameters: unknown[] = [], options: QueryStreamOptions = {}): AsyncGenerator<QueryResultBatch> {
    const batchSize = queryStreamBatchSize(options);
    throwIfQueryStreamAborted(options.signal);
    const client = await this.pool.connect();
    const cursor = `dbstudio_stream_${++this.streamCursorSequence}`;
    const quotedCursor = `"${cursor}"`;
    let transactionStarted = false;
    let cursorDeclared = false;
    let cancel: Promise<unknown> | undefined;
    let abortHandler: (() => void) | undefined;
    try {
      if (options.signal) {
        const backend = await client.query<{ pid: number }>("SELECT pg_backend_pid() AS pid");
        const pid = backend.rows[0]?.pid;
        abortHandler = () => {
          cancel = this.pool.query("SELECT pg_cancel_backend($1)", [pid]).catch(() => undefined);
        };
        options.signal.addEventListener("abort", abortHandler, { once: true });
      }
      throwIfQueryStreamAborted(options.signal);
      await client.query("BEGIN");
      transactionStarted = true;
      throwIfQueryStreamAborted(options.signal);
      // The extended protocol rejects multiple statements before executing
      // any of them, even when the exported SELECT has no bind parameters.
      const declaration = {
        text: `DECLARE ${quotedCursor} NO SCROLL CURSOR FOR ${sql}`,
        values: parameters,
        queryMode: "extended",
      };
      await client.query(declaration);
      cursorDeclared = true;
      throwIfQueryStreamAborted(options.signal);
      const header = await client.query(`FETCH FORWARD 0 FROM ${quotedCursor}`);
      const columns = uniqueColumns(header.fields.map((field) => field.name));
      let yielded = false;
      while (true) {
        throwIfQueryStreamAborted(options.signal);
        const result = await client.query({text: `FETCH FORWARD ${batchSize} FROM ${quotedCursor}`, rowMode: "array"});
        const rows = result.rows.map(row => resultRow(columns, row));
        if (rows.length === 0) {
          if (!yielded) yield { columns, rows: [], rowCount: 0, command: "SELECT" };
          break;
        }
        yielded = true;
        yield { columns, rows, rowCount: rows.length, command: "SELECT" };
        if (rows.length < batchSize) break;
      }
      throwIfQueryStreamAborted(options.signal);
      await client.query(`CLOSE ${quotedCursor}`);
      await client.query("COMMIT");
      transactionStarted = false;
    } catch (error) {
      if (cancel) await cancel;
      if (transactionStarted) await client.query("ROLLBACK").catch(() => undefined);
      transactionStarted = false;
      if (cursorDeclared || options.signal?.aborted || options.allowBufferedFallback === false) throw error;
      // A cursor can only wrap a row-producing SELECT. Preserve ordinary CLI
      // query semantics for statements (such as DML or SHOW) that cannot be
      // declared as cursors; the failed declaration was rolled back first.
      yield* batchBufferedQueryResult(await this.query(sql, parameters), options);
    } finally {
      if (abortHandler) options.signal?.removeEventListener("abort", abortHandler);
      if (cancel) await cancel;
      if (transactionStarted) await client.query("ROLLBACK").catch(() => undefined);
      client.release();
    }
  }

  async updateRows(statements: ParameterizedSqlStatement[]): Promise<QueryResult[]> {
    const batch = validateUpdateStatements(statements);
    if (batch.length === 0) return [];
    const client = await this.pool.connect();
    const results: QueryResult[] = [];
    try {
      await client.query("BEGIN");
      for (const statement of batch) {
        const result = await client.query(statement.sql, statement.parameters);
        const rowCount = result.rowCount ?? 0;
        assertSingleRowAffected(rowCount);
        results.push({
          columns: [],
          rows: [],
          rowCount,
          command: result.command,
        });
      }
      await client.query("COMMIT");
      return results;
    } catch (error) {
      await client.query("ROLLBACK").catch(() => undefined);
      throw error;
    } finally {
      client.release();
    }
  }

  async executeTransactionStatements(statements: TransactionDmlStatement[]): Promise<QueryResult[]> {
    if (statements.length === 0) return [];
    const client = await this.pool.connect();
    const results: QueryResult[] = [];
    try {
      await client.query("BEGIN");
      for (const statement of statements) {
        const result = await client.query({
          text: statement.sql,
          values: statement.parameters,
          rowMode: "array",
        });
        const fields = Array.isArray(result.fields) ? result.fields : [];
        const columns = uniqueColumns(fields.map((field) => field.name));
        const rawRows = Array.isArray(result.rows) ? result.rows : [];
        const rows = rawRows.map((row) => resultRow(columns, row));
        const rowCount = result.rowCount ?? rows.length;
        if (statement.expectedRowCount !== undefined && rowCount !== statement.expectedRowCount) {
          throw new Error(
            `Expected ${statement.expectedRowCount} affected row(s) in transaction, but got ${rowCount}; rolled back.`,
          );
        }
        results.push({
          columns,
          rows: rows as Record<string, unknown>[],
          rowCount,
          command: result.command,
        });
      }
      await client.query("COMMIT");
      return results;
    } catch (error) {
      await client.query("ROLLBACK").catch(() => undefined);
      throw error;
    } finally {
      client.release();
    }
  }

  async listDatabases(): Promise<string[]> {
    const result = await this.pool.query<{ name: string }>(
      "SELECT datname AS name FROM pg_database WHERE datallowconn AND NOT datistemplate ORDER BY datname",
    );
    return result.rows.map((row) => row.name);
  }

  async listSchemas(): Promise<string[]> {
    const result = await this.pool.query<{ name: string }>(
      "SELECT schema_name AS name FROM information_schema.schemata WHERE schema_name NOT LIKE 'pg_%' AND schema_name <> 'information_schema' ORDER BY schema_name",
    );
    return result.rows.map((row) => row.name);
  }

  async listTables(schema = "public", options: { limit?: number; search?: string } = {}): Promise<TableInfo[]> {
    // Keep the catalog query bounded: schemas with heavily partitioned tables
    // can expose thousands of BASE TABLE rows and stall the object browser.
    // When `search` is provided, filter inside PostgreSQL so tables sorted
    // past the default listing ceiling (e.g. `t_*` on a 10k+ schema) remain
    // directly searchable in the object browser, search modal, and GIS pickers.
    const limit = normalizeTableListLimit(options.limit);
    const rawSearch = options.search?.trim() ?? "";
    const hasSearch = rawSearch.length > 0;
    const escapedSearch = rawSearch.replace(/[\\%_]/g, "\\$&");
    const params: unknown[] = [schema, limit || null];
    let searchClause = "";
    if (hasSearch) {
      params.push(`%${escapedSearch}%`);
      searchClause = ` AND c.relname ILIKE $3 ESCAPE '\\'`;
    }
    const result = await this.pool.query<{
      schema: string;
      name: string;
      table_type: string;
      comment: string | null;
      partition_count: number | null;
    }>(
      `SELECT $1::text AS schema, visible.relname AS name,
         CASE WHEN visible.relkind = 'v' THEN 'VIEW' ELSE 'BASE TABLE' END AS table_type,
         obj_description(visible.oid, 'pg_class') AS comment,
         part.partition_count
       FROM (
         SELECT c.oid, c.relname, c.relkind
         FROM pg_catalog.pg_namespace AS n
         JOIN pg_catalog.pg_class AS c ON c.relnamespace = n.oid
         WHERE n.nspname = $1 AND c.relkind IN ('r', 'p', 'v')
           AND NOT pg_catalog.pg_is_other_temp_schema(n.oid)${searchClause}
           AND CASE WHEN NOT EXISTS (
             SELECT 1 FROM pg_catalog.pg_inherits AS inh WHERE inh.inhrelid = c.oid
           ) THEN (
             pg_catalog.pg_has_role(c.relowner, 'USAGE')
             OR pg_catalog.has_table_privilege(c.oid, 'SELECT, INSERT, UPDATE, DELETE, TRUNCATE, REFERENCES, TRIGGER')
             OR pg_catalog.has_any_column_privilege(c.oid, 'SELECT, INSERT, UPDATE, REFERENCES')
           ) ELSE false END
         ORDER BY c.relname
         LIMIT $2
       ) AS visible
       LEFT JOIN (
         SELECT inh.inhparent, COUNT(*)::int AS partition_count
         FROM pg_catalog.pg_inherits AS inh
         GROUP BY inh.inhparent
       ) AS part ON part.inhparent = visible.oid
       ORDER BY visible.relname`,
      params,
    );
    return result.rows.map((row) => ({
      schema: row.schema,
      name: row.name,
      type: row.table_type === "VIEW" ? "view" : "table",
      comment: row.comment,
      ...(row.partition_count ? { partitionCount: row.partition_count } : {}),
    }));
  }

  async listTablePartitions(table: string, schema = "public"): Promise<TableInfo[]> {
    // Partition children are excluded from listTables so a Citus cluster (one
    // child row per shard) or a heavily partitioned schema does not flood the
    // object browser. They are fetched on demand instead.
    const result = await this.pool.query<{
      schema: string;
      name: string;
      parent_name: string;
    }>(
      `SELECT child_ns.nspname AS schema, child.relname AS name, parent_ns.nspname || '.' || parent.relname AS parent_name
       FROM pg_catalog.pg_inherits AS inh
       JOIN pg_catalog.pg_class AS child ON child.oid = inh.inhrelid
       JOIN pg_catalog.pg_class AS parent ON parent.oid = inh.inhparent
       JOIN pg_catalog.pg_namespace AS child_ns ON child_ns.oid = child.relnamespace
       JOIN pg_catalog.pg_namespace AS parent_ns ON parent_ns.oid = parent.relnamespace
       WHERE parent_ns.nspname = $1 AND parent.relname = $2
       ORDER BY child.relname`,
      [schema, table],
    );
    return result.rows.map((row) => ({
      schema: row.schema,
      name: row.name,
      type: "table" as const,
      parentName: row.parent_name,
    }));
  }

  async findTable(table: string, schema = "public"): Promise<TableInfo | undefined> {
    // Exact single-object lookup. Must not be derived from a truncated
    // listTables result: on a schema with more tables than the listing
    // ceiling, a truncated list would drop the table being checked and
    // wrongly report it as missing.
    const result = await this.pool.query<{
      schema: string;
      name: string;
      table_type: string;
    }>(
      `SELECT t.table_schema AS schema, t.table_name AS name, t.table_type
       FROM information_schema.tables AS t
       WHERE t.table_schema = $1 AND t.table_name = $2
         AND t.table_type IN ('BASE TABLE', 'VIEW')`,
      [schema, table],
    );
    const row = result.rows[0];
    if (!row) return undefined;
    return {
      schema: row.schema,
      name: row.name,
      type: row.table_type === "VIEW" ? "view" : "table",
    };
  }

  async listFunctions(schema = "public"): Promise<DatabaseFunctionInfo[]> {
    const result = await this.pool.query<{
      name: string;
      signature: string;
      return_type: string | null;
    }>(
      `SELECT p.proname AS name,
              pg_get_function_identity_arguments(p.oid) AS signature,
              pg_get_function_result(p.oid) AS return_type
       FROM pg_catalog.pg_proc AS p
       JOIN pg_catalog.pg_namespace AS n ON n.oid = p.pronamespace
       WHERE n.nspname = $1 AND pg_get_function_result(p.oid) IS NOT NULL
       ORDER BY p.proname, signature`,
      [schema],
    );
    return result.rows.map((row) => ({
      schema,
      name: row.name,
      signature: row.signature,
      ...(row.return_type ? { returnType: row.return_type } : {}),
    }));
  }

  async getTableColumns(table: string, schema = "public") {
    return (await this.batchColumns([table], schema)).get(table) ?? [];
  }

  private async batchColumns(tables: string[], schema: string, precise = false) {
    const result = await this.pool.query<{ table_name: string;
      name: string;
      data_type: string;
      nullable: boolean;
      default_value: string | null;
      primary_key: boolean;
      ordinal_position: number;
      comment: string | null;
    }>(
      `SELECT
         c.relname AS table_name, a.attname AS name,
         CASE
           WHEN NOT $3 AND lower(t.typname) IN ('geometry', 'geography') THEN lower(t.typname)
           ELSE pg_catalog.format_type(a.atttypid, a.atttypmod)
         END AS data_type,
         NOT a.attnotnull AS nullable,
         pg_catalog.pg_get_expr(ad.adbin, ad.adrelid) AS default_value,
         EXISTS (
           SELECT 1
           FROM pg_catalog.pg_constraint AS con
           WHERE con.conrelid = c.oid
             AND con.contype = 'p'
             AND a.attnum = ANY(con.conkey)
         ) AS primary_key,
         a.attnum AS ordinal_position,
         pg_catalog.col_description(c.oid, a.attnum) AS comment
       FROM pg_catalog.pg_namespace AS n
       JOIN pg_catalog.pg_class AS c ON c.relnamespace = n.oid
       JOIN pg_catalog.pg_attribute AS a ON a.attrelid = c.oid
       JOIN pg_catalog.pg_type AS t ON t.oid = a.atttypid
       LEFT JOIN pg_catalog.pg_attrdef AS ad ON ad.adrelid = a.attrelid AND ad.adnum = a.attnum
       WHERE n.nspname = $1
         AND c.relname = ANY($2::text[])
         AND a.attnum > 0
         AND NOT a.attisdropped
       ORDER BY a.attnum`,
      [schema, tables, precise],
    );
    return groupByTable(result.rows, rows => rows.map((row) => ({
      name: row.name,
      dataType: row.data_type,
      nullable: row.nullable,
      defaultValue: row.default_value,
      primaryKey: row.primary_key,
      ordinalPosition: Number(row.ordinal_position),
      comment: row.comment,
    })));
  }

  async getTableForeignKeys(table: string, schema = "public") {
    return (await this.batchForeignKeys([table], schema)).get(table) ?? [];
  }

  private async batchForeignKeys(tables: string[], schema: string) {
    const result = await this.pool.query<{ table_name: string;
      name: string;
      column_name: string;
      referenced_schema: string;
      referenced_table: string;
      referenced_column: string;
    }>(
      "SELECT source_table.relname AS table_name, con.conname AS name, source_column.attname AS column_name, " +
      "referenced_namespace.nspname AS referenced_schema, referenced_table.relname AS referenced_table, " +
      "target_column.attname AS referenced_column " +
      "FROM pg_constraint AS con " +
      "JOIN pg_class AS source_table ON source_table.oid = con.conrelid " +
      "JOIN pg_namespace AS source_namespace ON source_namespace.oid = source_table.relnamespace " +
      "JOIN pg_class AS referenced_table ON referenced_table.oid = con.confrelid " +
      "JOIN pg_namespace AS referenced_namespace ON referenced_namespace.oid = referenced_table.relnamespace " +
      (this.legacyCatalog
        ? "JOIN generate_series(1, 32) AS source_key(ordinality) ON source_key.ordinality <= array_upper(con.conkey, 1) " +
          "JOIN pg_attribute AS source_column ON source_column.attrelid = source_table.oid AND source_column.attnum = con.conkey[source_key.ordinality] " +
          "JOIN pg_attribute AS target_column ON target_column.attrelid = referenced_table.oid AND target_column.attnum = con.confkey[source_key.ordinality] "
        : "JOIN LATERAL unnest(con.conkey) WITH ORDINALITY AS source_key(attnum, ordinality) ON true " +
          "JOIN LATERAL unnest(con.confkey) WITH ORDINALITY AS target_key(attnum, ordinality) ON target_key.ordinality = source_key.ordinality " +
          "JOIN pg_attribute AS source_column ON source_column.attrelid = source_table.oid AND source_column.attnum = source_key.attnum " +
          "JOIN pg_attribute AS target_column ON target_column.attrelid = referenced_table.oid AND target_column.attnum = target_key.attnum ") +
      "WHERE con.contype = 'f' AND source_namespace.nspname = $1 AND source_table.relname = ANY($2::text[]) " +
      "ORDER BY con.conname, source_key.ordinality",
      [schema, tables],
    );
    return groupByTable(result.rows, groupForeignKeyRows);
  }

  async getTableIndexes(table: string, schema = "public") {
    return (await this.batchIndexes([table], schema)).get(table) ?? [];
  }

  private async batchIndexes(tables: string[], schema: string) {
    const result = await this.pool.query<TableIndexMetadataRow & {table_name: string}>(
      "SELECT table_class.relname AS table_name, index_class.relname AS name, " +
      "pg_catalog.pg_get_indexdef(index_data.indexrelid, index_key.ordinality::integer, true) AS column_name, " +
      "index_data.indisunique AS is_unique, index_data.indisprimary AS is_primary_key, " +
      "access_method.amname AS method " +
      "FROM pg_catalog.pg_class AS table_class " +
      "JOIN pg_catalog.pg_namespace AS namespace ON namespace.oid = table_class.relnamespace " +
      "JOIN pg_catalog.pg_index AS index_data ON index_data.indrelid = table_class.oid " +
      "JOIN pg_catalog.pg_class AS index_class ON index_class.oid = index_data.indexrelid " +
      "JOIN pg_catalog.pg_am AS access_method ON access_method.oid = index_class.relam " +
      (this.legacyCatalog
        ? "JOIN generate_series(1, 32) AS index_key(ordinality) ON index_key.ordinality <= index_data.indnatts "
        : "JOIN LATERAL generate_series(1, index_data.indnatts) WITH ORDINALITY AS index_key(position, ordinality) ON true ") +
      "WHERE namespace.nspname = $1 AND table_class.relname = ANY($2::text[]) " +
      "ORDER BY index_class.relname, index_key.ordinality",
      [schema, tables],
    );
    return groupByTable(result.rows, groupTableIndexRows);
  }
  async schemaMetadata(schema: string, tables: string[]) {
    const [columns, foreignKeys, indexes] = await Promise.all([
      this.batchColumns(tables, schema, true),
      this.batchForeignKeys(tables, schema),
      this.batchIndexes(tables, schema),
    ]);
    return { columns, foreignKeys, indexes };
  }


  async readTable(table: string, schema = "public"): Promise<QueryResult> {
    return this.query(`SELECT * FROM ${quoteIdentifier(schema)}.${quoteIdentifier(table)}`);
  }

  async readTablePage(
    table: string,
    columns: string[],
    primaryKeys: string[],
    cursor: unknown[] | undefined,
    limit: number,
    schema = "public",
    options: TableTransferReadOptions = {},
  ): Promise<QueryResult> {
    const streamColumns = Object.entries(options.streamLobColumns ?? {});
    if (streamColumns.length) {
      return this.readTablePageWithStreamedLobs(table, columns, primaryKeys, cursor, limit, schema, streamColumns, options.jsonTextColumns ?? []);
    }
    const query = buildTableTransferPageQuery("postgres", schema, table, columns, primaryKeys, cursor, limit, {
      jsonTextColumns: options.jsonTextColumns,
      spatialWkbColumns: options.spatialWkbColumns,
    });
    return this.query(query.sql, query.parameters);
  }

  private async readTablePageWithStreamedLobs(
    table: string,
    columns: string[],
    primaryKeys: string[],
    cursor: unknown[] | undefined,
    limit: number,
    schema: string,
    streamColumns: Array<[string, "utf8" | "buffer"]>,
    jsonTextColumns: string[],
  ): Promise<QueryResult> {
    const source = `${quoteIdentifier(schema)}.${quoteIdentifier(table)}`;
    const baseColumns = columns.filter((column) => !streamColumns.some(([name]) => name === column));
    const page = buildTableTransferPageQuery("postgres", schema, table, baseColumns, primaryKeys, cursor, limit, {
      jsonTextColumns: jsonTextColumns.filter((column) => baseColumns.includes(column)),
    });
    const flags = streamColumns.map((_, index) => `__dbstudio_lob_present_${index}`);
    const joins = primaryKeys.map((key) => `page.${quoteIdentifier(key)} = source.${quoteIdentifier(key)}`).join(" AND ");
    const flagSelect = streamColumns.map(([column], index) =>
      `source.${quoteIdentifier(column)} IS NOT NULL AS ${quoteIdentifier(flags[index]!)}`,
    ).join(", ");
    const result = await this.pool.query(
      `SELECT page.*, ${flagSelect} FROM (${page.sql}) AS page ` +
      `JOIN ${source} AS source ON ${joins}`,
      page.parameters,
    );
    const rows = result.rows as Array<Record<string, unknown>>;
    return {
      columns: [...baseColumns, ...streamColumns.map(([column]) => column)],
      rows: rows.map((row) => {
        const output = { ...row };
        streamColumns.forEach(([column, encoding], index) => {
          const present = output[flags[index]!];
          delete output[flags[index]!];
          output[column] = present === true
            ? this.createPostgresLobCell(table, schema, column, primaryKeys, primaryKeys.map((key) => output[key]), encoding)
            : null;
        });
        return output;
      }),
      rowCount: result.rowCount ?? rows.length,
      command: result.command,
    };
  }

  private createPostgresLobCell(
    table: string,
    schema: string,
    column: string,
    primaryKeys: string[],
    keyValues: unknown[],
    encoding: "utf8" | "buffer",
  ): QueryStreamCell {
    const controller = new AbortController();
    const target = `${quoteIdentifier(schema)}.${quoteIdentifier(table)}`;
    const keyFilter = primaryKeys.map((key, index) => `${quoteIdentifier(key)} = $${index + 2}`).join(" AND ");
    const cell = {
      __dbStudioQueryStreamCell: true as const,
      encoding,
      stream: (async function* (adapter: PostgresAdapter): AsyncGenerator<string | Uint8Array> {
        const client = await adapter.pool.connect();
        let transactionStarted = false;
        try {
          await client.query("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY");
          transactionStarted = true;
          let offset = 1;
          while (!controller.signal.aborted) {
            const chunkSize = encoding === "buffer" ? 256 * 1024 : 64 * 1024;
            const result = await client.query<{ value: string | Buffer | null }>(
              `SELECT substring(${quoteIdentifier(column)} FROM $1::integer FOR $${keyValues.length + 2}::integer) AS value ` +
              `FROM ${target} WHERE ${keyFilter}`,
              [offset, ...keyValues, chunkSize],
            );
            const value = result.rows[0]?.value;
            if (value === null || value === undefined || value.length === 0) break;
            yield value;
            if (encoding === "buffer") offset += (value as Buffer).byteLength;
            else {
              let characters = 0;
              for (const _character of value as string) characters += 1;
              offset += characters;
            }
          }
          if (controller.signal.aborted) throw new Error(`PostgreSQL LOB stream '${column}' was cancelled.`);
          await client.query("COMMIT");
          transactionStarted = false;
        } catch (error) {
          if (transactionStarted) await client.query("ROLLBACK").catch(() => undefined);
          transactionStarted = false;
          throw error;
        } finally {
          client.release();
        }
      })(this),
      destroy() {
        controller.abort();
      },
    };
    return cell;
  }

  async createTable(table: string, columns: ImportTableColumn[], schema = "public"): Promise<void> {
    await this.query(buildCreateTableStatement("postgres", table, columns, schema));
  }

  async insertRows(table: string, columns: string[], rows: unknown[][], schema = "public"): Promise<number> {
    if (columns.length === 0) throw new Error("At least one destination column is required.");
    if (rows.length === 0) return 0;
    const client = await this.pool.connect();
    const target = `${quoteIdentifier(schema)}.${quoteIdentifier(table)}`;
    const columnList = columns.map(quoteIdentifier).join(", ");
    const maxParametersPerRow = rows.reduce<number>((maximum, row) => Math.max(
      maximum,
      row.reduce<number>((count, value) => count + (isSpatialTransferValue(value) ? 2 : 1), 0),
    ), columns.length);
    const batchSize = Math.max(1, Math.min(500, Math.floor(60_000 / maxParametersPerRow)));
    try {
      await client.query("BEGIN");
      for (let offset = 0; offset < rows.length; offset += batchSize) {
        const batch = rows.slice(offset, offset + batchSize);
        const values: unknown[] = [];
        const tuples = batch.map((row) => `(${row.map((value) => {
          if (isSpatialTransferValue(value)) {
            values.push(Buffer.from(value.wkb));
            const wkb = `$${values.length}`;
            values.push(value.srid);
            const srid = `$${values.length}`;
            const geometry = `ST_GeomFromWKB(${wkb}, ${srid})`;
            return value.spatialType === "geography"
              ? `ST_SetSRID(${geometry}, ${srid})::geography`
              : geometry;
          }
          values.push(value);
          return `$${values.length}`;
        }).join(", ")})`);
        await client.query(
          `INSERT INTO ${target} (${columnList}) VALUES ${tuples.join(", ")}`,
          values,
        );
      }
      await client.query("COMMIT");
      return rows.length;
    } catch (error) {
      await client.query("ROLLBACK").catch(() => undefined);
      throw error;
    } finally {
      client.release();
    }
  }

  async insertRowWithStreamedLobs(table: string, columns: string[], row: unknown[], schema = "public"): Promise<number> {
    if (columns.length === 0 || row.length !== columns.length) {
      throw new Error("A streamed transfer row must match its destination columns.");
    }
    const streamed = row.flatMap((value, index) => isQueryStreamCell(value)
      ? [{ index, column: columns[index]!, cell: value }]
      : []);
    if (streamed.length === 0) throw new Error("A streamed transfer row must contain at least one LOB stream.");

    const targetColumns = new Map((await this.getTableColumns(table, schema)).map((column) => [column.name, column]));
    for (const item of streamed) {
      const targetColumn = targetColumns.get(item.column);
      const dataType = targetColumn?.dataType.trim().toUpperCase();
      if (!targetColumn) throw new Error(`Destination column '${item.column}' was not found.`);
      if (item.cell.encoding === "utf8" && !isPostgresTextDataType(dataType ?? "")) {
        throw new Error(`Cannot stream Oracle text LOB data into PostgreSQL ${dataType || "unknown"} column '${item.column}'.`);
      }
      if (item.cell.encoding === "buffer" && dataType !== "BYTEA") {
        throw new Error(`Cannot stream Oracle binary LOB data into PostgreSQL ${dataType || "unknown"} column '${item.column}'.`);
      }
    }

    const client = await this.pool.connect();
    const target = `${quoteIdentifier(schema)}.${quoteIdentifier(table)}`;
    const targetAlias = "__dbstudio_target";
    const columnList = columns.map(quoteIdentifier).join(", ");
    const values = row.map((value) => isQueryStreamCell(value)
      ? value.encoding === "utf8" ? "" : Buffer.alloc(0)
      : value);
    const placeholders = values.map((_, index) => `$${index + 1}`).join(", ");
    let location: { tableoid: string; ctid: string } | undefined;
    try {
      await client.query("BEGIN");
      const inserted = await client.query(
        `INSERT INTO ${target} AS ${quoteIdentifier(targetAlias)} (${columnList}) VALUES (${placeholders}) ` +
        `RETURNING ${targetAlias}.tableoid::text AS "__dbstudio_tableoid", ${targetAlias}.ctid::text AS "__dbstudio_ctid"`,
        values,
      );
      const insertedLocation = inserted.rows[0] as Record<string, unknown> | undefined;
      if (inserted.rowCount !== 1 || !insertedLocation) {
        throw new Error("PostgreSQL did not return the inserted row location for streamed LOB transfer.");
      }
      location = {
        tableoid: String(insertedLocation.__dbstudio_tableoid),
        ctid: String(insertedLocation.__dbstudio_ctid),
      };

      for (const item of streamed) {
        let pendingText: string[] = [];
        let pendingBuffers: Buffer[] = [];
        let pendingBytes = 0;
        let chunksRead = 0;
        let bytesRead = 0;
        const expression = item.cell.encoding === "utf8" ? "|| $1::text" : "|| $1::bytea";
        const flush = async () => {
          if (pendingBytes === 0 || !location) return;
          const chunk = item.cell.encoding === "utf8" ? pendingText.join("") : Buffer.concat(pendingBuffers);
          const result = await client.query(
            `UPDATE ${target} AS ${quoteIdentifier(targetAlias)} ` +
            `SET ${quoteIdentifier(item.column)} = ${quoteIdentifier(targetAlias)}.${quoteIdentifier(item.column)} ${expression} ` +
            `WHERE ${quoteIdentifier(targetAlias)}.tableoid = $2::oid AND ${quoteIdentifier(targetAlias)}.ctid = $3::tid ` +
            `RETURNING ${quoteIdentifier(targetAlias)}.tableoid::text AS "__dbstudio_tableoid", ` +
            `${quoteIdentifier(targetAlias)}.ctid::text AS "__dbstudio_ctid"`,
            [chunk, location.tableoid, location.ctid],
          );
          const updatedLocation = result.rows[0] as Record<string, unknown> | undefined;
          if (result.rowCount !== 1 || !updatedLocation) {
            throw new Error(`PostgreSQL lost the target row while appending streamed LOB column '${item.column}'.`);
          }
          location = {
            tableoid: String(updatedLocation.__dbstudio_tableoid),
            ctid: String(updatedLocation.__dbstudio_ctid),
          };
          pendingText = [];
          pendingBuffers = [];
          pendingBytes = 0;
        };

        try {
          for await (const value of item.cell.stream) {
            chunksRead += 1;
            if (item.cell.encoding === "utf8") {
              if (typeof value !== "string") throw new Error(`Text LOB stream '${item.column}' emitted non-text data.`);
              pendingText.push(value);
              const chunkBytes = Buffer.byteLength(value, "utf8");
              pendingBytes += chunkBytes;
              bytesRead += chunkBytes;
            } else {
              if (!(value instanceof Uint8Array)) throw new Error(`Binary LOB stream '${item.column}' emitted non-binary data.`);
              const buffer = Buffer.from(value);
              pendingBuffers.push(buffer);
              pendingBytes += buffer.byteLength;
              bytesRead += buffer.byteLength;
            }
            if (pendingBytes >= 256 * 1024) await flush();
          }
        } catch (error) {
          const message = error instanceof Error ? error.message : String(error);
          throw new Error(`Reading streamed ${item.cell.encoding === "utf8" ? "text" : "binary"} LOB column '${item.column}' failed after ${chunksRead} chunks (${bytesRead} bytes): ${message}`, { cause: error });
        }
        await flush();
        item.cell.destroy();
      }

      await client.query("COMMIT");
      return 1;
    } catch (error) {
      await client.query("ROLLBACK").catch(() => undefined);
      for (const item of streamed) item.cell.destroy();
      throw error;
    } finally {
      client.release();
    }
  }

  async close(): Promise<void> {
    await this.pool.end();
  }
}

function quoteIdentifier(value: string): string {
  return `"${value.replaceAll('"', '""')}"`;
}

function isPostgresTextDataType(dataType: string): boolean {
  return /^(?:TEXT|CHARACTER VARYING|VARCHAR|CHARACTER|CHAR|BPCHAR)(?:\s*\(\s*\d+\s*\))?$/.test(dataType);
}

function groupByTable<T extends {table_name: string}, R>(rows: T[], convert: (group: T[]) => R) {
  const groups = new Map<string, T[]>();
  for (const row of rows) {
    const group = groups.get(row.table_name);
    if (group) group.push(row);
    else groups.set(row.table_name, [row]);
  }
  return new Map([...groups].map(([table, group]) => [table, convert(group)] as const));
}
