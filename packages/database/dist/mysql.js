import { uniqueColumns, resultRow } from "./result-columns.js";
import { createConnection as createRawConnection } from "mysql2";
import { QueryPreview } from "./query-preview.js";
import { isQueryStreamCell, isSpatialTransferValue } from "@db-studio/shared";
import { assertSingleRowAffected, batchBufferedQueryResult, buildCreateTableStatement, buildTableTransferPageQuery, groupForeignKeyRows, groupTableIndexRows, normalizeTableListLimit, queryStreamBatchSize, throwIfQueryAborted, throwIfQueryStreamAborted, validateUpdateStatements } from "./adapter.js";
export function mysqlConfigFromEnvironment(env = process.env) {
    const connectionUrl = env.DBSTUDIO_MYSQL_URL || env.DBSTUDIO_DATABASE_URL || env.DATABASE_URL;
    if (connectionUrl) {
        const url = new URL(connectionUrl);
        if (!new Set(["mysql:", "mysql2:", "mariadb:"]).has(url.protocol)) {
            throw new Error("MySQL connection URL must use the mysql: protocol.");
        }
        const port = url.port ? Number(url.port) : 3306;
        if (!Number.isInteger(port) || port < 1 || port > 65535) {
            throw new Error("MySQL connection URL contains an invalid port.");
        }
        return {
            host: url.hostname || "127.0.0.1",
            port,
            user: decodeURIComponent(url.username),
            password: decodeURIComponent(url.password),
            database: url.pathname.length > 1 ? decodeURIComponent(url.pathname.slice(1)) : undefined,
        };
    }
    const user = env.MYSQL_USER?.trim();
    if (!user)
        throw new Error("Set MYSQL_USER or DBSTUDIO_MYSQL_URL for MySQL connections.");
    const port = env.MYSQL_PORT ? Number(env.MYSQL_PORT) : 3306;
    if (!Number.isInteger(port) || port < 1 || port > 65535) {
        throw new Error("MYSQL_PORT must be an integer between 1 and 65535.");
    }
    const connectTimeout = env.MYSQL_CONNECT_TIMEOUT ? Number(env.MYSQL_CONNECT_TIMEOUT) : 10_000;
    if (!Number.isInteger(connectTimeout) || connectTimeout < 1) {
        throw new Error("MYSQL_CONNECT_TIMEOUT must be a positive integer.");
    }
    return {
        host: env.MYSQL_HOST?.trim() || "127.0.0.1",
        port,
        user,
        password: env.MYSQL_PASSWORD,
        database: env.MYSQL_DATABASE?.trim() || undefined,
        connectTimeout,
    };
}
export function mariaDbConfigFromEnvironment(env = process.env) {
    return mysqlConfigFromEnvironment({
        ...env,
        DBSTUDIO_MYSQL_URL: env.DBSTUDIO_MARIADB_URL || env.DBSTUDIO_MYSQL_URL,
        MYSQL_HOST: env.MARIADB_HOST || env.MYSQL_HOST,
        MYSQL_PORT: env.MARIADB_PORT || env.MYSQL_PORT,
        MYSQL_USER: env.MARIADB_USER || env.MYSQL_USER,
        MYSQL_PASSWORD: env.MARIADB_PASSWORD ?? env.MYSQL_PASSWORD,
        MYSQL_DATABASE: env.MARIADB_DATABASE || env.MYSQL_DATABASE,
        MYSQL_CONNECT_TIMEOUT: env.MARIADB_CONNECT_TIMEOUT || env.MYSQL_CONNECT_TIMEOUT,
    });
}
export class MySqlAdapter {
    config;
    connectionPromise;
    rawConnection;
    constructor(config) {
        this.config = config;
    }
    get tableTransferEngine() {
        return "mysql";
    }
    async testConnection() {
        const result = await this.query("SELECT COALESCE(DATABASE(), '') AS databaseName, VERSION() AS serverVersion");
        const row = result.rows[0];
        if (!row)
            throw new Error("MySQL did not return connection details.");
        return {
            database: String(row.databaseName ?? ""),
            serverVersion: String(row.serverVersion ?? ""),
        };
    }
    async query(sql, parameters = [], options = {}) {
        const startTime = new Date();
        let status = 'success';
        let errorMessage;
        const signal = options.signal;
        let abortHandler;
        try {
            throwIfQueryAborted(signal);
            if (options.preview || options.rowCollector) {
                const result = await this.collectPreparedQuery(sql, parameters, options);
                const endTime = new Date();
                return {
                    ...result,
                    metrics: {
                        startTime, endTime, duration: endTime.getTime() - startTime.getTime(),
                        rowCount: result.rowCount,
                        affectedRows: result.columns.length ? undefined : result.rowCount,
                        status,
                    },
                };
            }
            const connection = await this.getConnection();
            abortHandler = () => {
                this.connectionPromise = undefined;
                this.rawConnection = undefined;
                connection.destroy();
            };
            signal?.addEventListener("abort", abortHandler, { once: true });
            throwIfQueryAborted(signal);
            const [result, fields] = await connection.execute({ sql, rowsAsArray: true }, normalizeParameters(parameters));
            const endTime = new Date();
            const command = sql.trimStart().split(/\s+/, 1)[0]?.toUpperCase();
            if (Array.isArray(result)) {
                const columns = uniqueColumns(fields?.map(field => field.name) ?? Object.keys(result[0] ?? {}));
                const rows = result.map(row => resultRow(columns, row));
                const rowCount = rows.length;
                return {
                    columns,
                    rows,
                    rowCount,
                    command,
                    metrics: {
                        startTime,
                        endTime,
                        duration: endTime.getTime() - startTime.getTime(),
                        rowCount,
                        affectedRows: command !== 'SELECT' ? rowCount : undefined,
                        status: 'success',
                    },
                };
            }
            const resultHeader = result;
            const affectedRows = resultHeader.affectedRows ?? 0;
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
        }
        catch (error) {
            const endTime = new Date();
            status = 'error';
            errorMessage = error instanceof Error ? error.message : 'Unknown error';
            const enhancedError = error;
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
        finally {
            if (abortHandler)
                signal?.removeEventListener("abort", abortHandler);
        }
    }
    async collectPreparedQuery(sql, parameters, options) {
        await this.getConnection();
        const connection = this.rawConnection;
        if (!connection)
            throw new Error("MySQL connection is unavailable.");
        throwIfQueryAborted(options.signal);
        const preview = new QueryPreview(options.deferLargeCells);
        let columns = [];
        let sawFields = false;
        let rowCount = 0;
        let affectedRows = 0;
        let onAbort;
        let onError;
        try {
            await new Promise((resolve, reject) => {
                onAbort = () => {
                    this.rawConnection = undefined;
                    this.connectionPromise = undefined;
                    reject(new Error("SQL query was cancelled."));
                    connection.destroy();
                };
                options.signal?.addEventListener("abort", onAbort, { once: true });
                onError = reject;
                connection.on("error", onError);
                try {
                    throwIfQueryAborted(options.signal);
                    // Callback-free execute uses the same prepared-statement protocol
                    // as ordinary queries, without accumulating each decoded row.
                    const command = connection.execute({ sql, rowsAsArray: true }, normalizeParameters(parameters));
                    command.on("fields", (fields, index) => {
                        if (!sawFields && (index ?? 0) === 0 && Array.isArray(fields)) {
                            sawFields = true;
                            columns = uniqueColumns(fields.map((field) => field.name));
                        }
                    });
                    let collectorError;
                    command.on("result", (value, index) => {
                        if (index !== undefined && index !== 0)
                            return;
                        if (index === undefined && !sawFields && typeof value.affectedRows === "number") {
                            affectedRows = value.affectedRows;
                        }
                        if (!sawFields || index === undefined || collectorError)
                            return;
                        rowCount++;
                        try {
                            if (options.rowCollector)
                                options.rowCollector.add(resultRow(columns, value));
                            else
                                preview.add(resultRow(columns, value));
                        }
                        catch (error) {
                            collectorError = error;
                        }
                    });
                    command.on("error", reject);
                    command.on("end", () => collectorError ? reject(collectorError) : resolve());
                }
                catch (error) {
                    reject(error);
                }
            });
            throwIfQueryAborted(options.signal);
            return {
                columns, rows: preview.rows, rowCount: sawFields ? rowCount : affectedRows,
                command: sql.trimStart().split(/\s+/, 1)[0]?.toUpperCase(),
                ...(preview.omissions ? { preview: preview.omissions } : {}),
            };
        }
        finally {
            if (onAbort)
                options.signal?.removeEventListener("abort", onAbort);
            if (onError)
                connection.removeListener("error", onError);
        }
    }
    async *queryStream(sql, parameters = [], options = {}) {
        const batchSize = queryStreamBatchSize(options);
        throwIfQueryStreamAborted(options.signal);
        const rawConnection = createRawConnection(this.connectionOptions());
        await new Promise((resolve, reject) => {
            rawConnection.connect((error) => error ? reject(error) : resolve());
        });
        try {
            await rawConnection.promise().query("SET SESSION time_zone = '+00:00'");
        }
        catch (error) {
            rawConnection.destroy();
            throw error;
        }
        const query = rawConnection.query({ sql, rowsAsArray: true }, normalizeParameters(parameters));
        let fieldNames = [];
        let affectedRows = 0;
        query.on("fields", (fields) => {
            if (!Array.isArray(fields))
                return;
            fieldNames = uniqueColumns(fields.map(field => field.name));
        });
        query.on("result", (result) => {
            const count = result.affectedRows;
            if (typeof count === "number")
                affectedRows = count;
        });
        const stream = query.stream({ highWaterMark: batchSize, objectMode: true });
        const onAbort = () => stream.destroy(new Error("Query streaming was cancelled."));
        options.signal?.addEventListener("abort", onAbort, { once: true });
        const columns = () => fieldNames;
        const command = sql.trimStart().split(/\s+/, 1)[0]?.toUpperCase();
        let rows = [];
        let yielded = false;
        let completed = false;
        try {
            for await (const value of stream) {
                throwIfQueryStreamAborted(options.signal);
                if (fieldNames.length === 0)
                    continue;
                rows.push(resultRow(fieldNames, value));
                if (rows.length < batchSize)
                    continue;
                yielded = true;
                yield { columns: columns(), rows, rowCount: rows.length, command };
                rows = [];
            }
            completed = true;
            throwIfQueryStreamAborted(options.signal);
            if (fieldNames.length === 0) {
                yield { columns: [], rows: [], rowCount: affectedRows, command };
            }
            else if (rows.length > 0 || !yielded) {
                yield { columns: columns(), rows, rowCount: rows.length, command };
            }
        }
        finally {
            options.signal?.removeEventListener("abort", onAbort);
            if (!completed) {
                stream.destroy();
            }
            if (completed)
                await new Promise((resolve) => rawConnection.end(() => resolve()));
            else
                rawConnection.destroy();
        }
    }
    async updateRows(statements) {
        const batch = validateUpdateStatements(statements);
        if (batch.length === 0)
            return [];
        const connection = await this.getConnection();
        const results = [];
        await connection.beginTransaction();
        try {
            for (const statement of batch) {
                const [result] = await connection.execute(statement.sql, normalizeParameters(statement.parameters));
                const header = result;
                const rowCount = header.affectedRows ?? 0;
                assertSingleRowAffected(rowCount);
                results.push({
                    columns: [],
                    rows: [],
                    rowCount,
                    command: "UPDATE",
                });
            }
            await connection.commit();
            return results;
        }
        catch (error) {
            await connection.rollback().catch(() => undefined);
            throw error;
        }
    }
    async executeTransactionStatements(statements) {
        if (statements.length === 0)
            return [];
        const connection = await this.getConnection();
        const results = [];
        await connection.beginTransaction();
        try {
            for (const statement of statements) {
                const [result, fields] = await connection.execute({ sql: statement.sql, rowsAsArray: true }, normalizeParameters(statement.parameters));
                const command = statement.sql.trimStart().split(/\s+/, 1)[0]?.toUpperCase();
                if (Array.isArray(result)) {
                    const columns = uniqueColumns(fields?.map((field) => field.name) ?? []);
                    const rows = result.map((row) => resultRow(columns, row));
                    const rowCount = rows.length;
                    if (statement.expectedRowCount !== undefined && rowCount !== statement.expectedRowCount) {
                        throw new Error(`Expected ${statement.expectedRowCount} row(s) in MySQL transaction, but got ${rowCount}; rolled back.`);
                    }
                    results.push({ columns, rows, rowCount, command });
                }
                else {
                    const header = result;
                    const rowCount = header.affectedRows ?? 0;
                    if (statement.expectedRowCount !== undefined && rowCount !== statement.expectedRowCount) {
                        throw new Error(`Expected ${statement.expectedRowCount} affected row(s) in MySQL transaction, but got ${rowCount}; rolled back.`);
                    }
                    results.push({
                        columns: statement.returning && header.insertId !== undefined ? ["insertId"] : [],
                        rows: statement.returning && header.insertId !== undefined ? [{ insertId: Number(header.insertId) }] : [],
                        rowCount,
                        command,
                    });
                }
            }
            await connection.commit();
            return results;
        }
        catch (error) {
            await connection.rollback().catch(() => undefined);
            throw error;
        }
    }
    async listDatabases() {
        const result = await this.query("SELECT SCHEMA_NAME AS name FROM information_schema.SCHEMATA ORDER BY SCHEMA_NAME");
        return result.rows.map((row) => String(row.name));
    }
    async listSchemas() {
        return this.listDatabases();
    }
    async listTables(schema = this.config.database, options = {}) {
        if (!schema)
            throw new Error("Choose a MySQL database before listing its tables.");
        // Bound the catalog read: a database with thousands of tables (or a
        // partitioned server exposing one row per partition) would otherwise
        // stall the object browser and the IPC boundary.
        const limit = normalizeTableListLimit(options.limit);
        const result = await this.query("SELECT TABLE_NAME AS name, TABLE_TYPE AS type FROM information_schema.TABLES WHERE TABLE_SCHEMA = ? ORDER BY TABLE_NAME"
            + (limit > 0 ? " LIMIT ?" : ""), limit > 0 ? [schema, limit] : [schema]);
        return result.rows.map((row) => ({
            schema,
            name: String(row.name),
            type: String(row.type).toUpperCase() === "VIEW" ? "view" : "table",
        }));
    }
    async findTable(table, schema = this.config.database) {
        if (!schema)
            throw new Error("Choose a MySQL database before looking up its tables.");
        const result = await this.query("SELECT TABLE_NAME AS name, TABLE_TYPE AS type FROM information_schema.TABLES WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ?", [schema, table]);
        const row = result.rows[0];
        if (!row)
            return undefined;
        return {
            schema,
            name: String(row.name),
            type: String(row.type).toUpperCase() === "VIEW" ? "view" : "table",
        };
    }
    async listTablePartitions(table, schema = this.config.database) {
        if (!schema)
            throw new Error("Choose a MySQL database before listing its table partitions.");
        // MySQL keeps partition definitions inside the parent table rather than
        // as separate catalog rows, so there is nothing to list as child objects.
        void table;
        return [];
    }
    async listFunctions(schema = this.config.database) {
        if (!schema)
            return [];
        const result = await this.query(`SELECT r.ROUTINE_SCHEMA AS schema, r.ROUTINE_NAME AS name,
              COALESCE(GROUP_CONCAT(
                CASE WHEN p.ORDINAL_POSITION > 0 THEN CONCAT(p.PARAMETER_NAME, ' ', p.DTD_IDENTIFIER) END
                ORDER BY p.ORDINAL_POSITION SEPARATOR ', '
              ), '') AS signature,
              MAX(CASE WHEN p.ORDINAL_POSITION = 0 THEN p.DTD_IDENTIFIER END) AS return_type
       FROM information_schema.ROUTINES AS r
       LEFT JOIN information_schema.PARAMETERS AS p
         ON p.SPECIFIC_SCHEMA = r.ROUTINE_SCHEMA AND p.SPECIFIC_NAME = r.SPECIFIC_NAME
       WHERE r.ROUTINE_SCHEMA = ? AND r.ROUTINE_TYPE = 'FUNCTION'
       GROUP BY r.ROUTINE_SCHEMA, r.ROUTINE_NAME, r.SPECIFIC_NAME
       ORDER BY r.ROUTINE_NAME, r.SPECIFIC_NAME`, [schema]);
        return result.rows.map((row) => ({
            schema: String(row.schema ?? schema),
            name: String(row.name),
            signature: String(row.signature ?? ""),
            ...(row.return_type ? { returnType: String(row.return_type) } : {}),
        }));
    }
    async getTableColumns(table, schema = this.config.database) {
        if (!schema)
            throw new Error("Choose a MySQL database before listing its table columns.");
        const result = await this.query(`SELECT COLUMN_NAME AS name, COLUMN_TYPE AS data_type,
              IS_NULLABLE = 'YES' AS nullable, COLUMN_DEFAULT AS default_value,
              COLUMN_KEY = 'PRI' AS primary_key, ORDINAL_POSITION AS ordinal_position
       FROM information_schema.COLUMNS
       WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ?
       ORDER BY ORDINAL_POSITION`, [schema, table]);
        return result.rows.map((row) => ({
            name: String(row.name),
            dataType: String(row.data_type ?? ""),
            nullable: Boolean(row.nullable),
            defaultValue: row.default_value === null || row.default_value === undefined
                ? null
                : String(row.default_value),
            primaryKey: Boolean(row.primary_key),
            ordinalPosition: Number(row.ordinal_position),
        }));
    }
    async getTableForeignKeys(table, schema = this.config.database) {
        if (!schema)
            throw new Error("Choose a MySQL database before listing its foreign keys.");
        const result = await this.query("SELECT CONSTRAINT_NAME AS name, COLUMN_NAME AS column_name, " +
            "REFERENCED_TABLE_SCHEMA AS referenced_schema, REFERENCED_TABLE_NAME AS referenced_table, " +
            "REFERENCED_COLUMN_NAME AS referenced_column " +
            "FROM information_schema.KEY_COLUMN_USAGE " +
            "WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ? AND REFERENCED_TABLE_NAME IS NOT NULL " +
            "ORDER BY CONSTRAINT_NAME, ORDINAL_POSITION", [schema, table]);
        return groupForeignKeyRows(result.rows);
    }
    async getTableIndexes(table, schema = this.config.database) {
        if (!schema)
            throw new Error("Choose a MySQL database before listing its indexes.");
        const result = await this.query("SELECT INDEX_NAME AS name, COLUMN_NAME AS column_name, " +
            "(NON_UNIQUE = 0) AS is_unique, (INDEX_NAME = 'PRIMARY') AS is_primary_key, " +
            "INDEX_TYPE AS method " +
            "FROM information_schema.STATISTICS " +
            "WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ? " +
            "ORDER BY INDEX_NAME, SEQ_IN_INDEX", [schema, table]);
        return groupTableIndexRows(result.rows);
    }
    async readTable(table, schema = this.config.database) {
        if (!schema)
            throw new Error("Choose a MySQL database before reading table rows.");
        return this.query(`SELECT * FROM ${quoteIdentifier(schema)}.${quoteIdentifier(table)}`);
    }
    async readTablePage(table, columns, primaryKeys, cursor, limit, schema = this.config.database, options = {}) {
        if (!schema)
            throw new Error("Choose a MySQL database before reading table rows.");
        const query = buildTableTransferPageQuery(this.tableTransferEngine, schema, table, columns, primaryKeys, cursor, limit, options);
        const connection = await this.getConnection();
        const [records, fields] = await connection.execute(query.sql, normalizeParameters(query.parameters));
        const rows = records;
        // Only TIMESTAMP is converted by the server into the UTC session zone.
        for (const field of fields) {
            if (field.type !== 7)
                continue;
            for (const row of rows) {
                const value = row[field.name];
                if (typeof value === "string")
                    row[field.name] = value.replace(" ", "T") + "Z";
            }
        }
        return { columns: fields.map(field => field.name), rows, rowCount: rows.length };
    }
    async createTable(table, columns, schema = this.config.database) {
        if (!schema)
            throw new Error("Choose a MySQL database before creating a table.");
        await this.query(buildCreateTableStatement("mysql", table, columns, schema));
    }
    async insertRows(table, columns, rows, schema = this.config.database) {
        if (!schema)
            throw new Error("Choose a MySQL database before importing rows.");
        if (columns.length === 0)
            throw new Error("At least one destination column is required.");
        if (rows.length === 0)
            return 0;
        const connection = await this.getConnection();
        const target = `${quoteIdentifier(schema)}.${quoteIdentifier(table)}`;
        const columnList = columns.map(quoteIdentifier).join(", ");
        const maximumParametersPerRow = Math.max(1, ...rows.map((row) => row.reduce((count, value) => count + (isSpatialTransferValue(value) ? 2 : 1), 0)));
        const batchSize = Math.max(1, Math.min(500, Math.floor(60_000 / maximumParametersPerRow)));
        await connection.beginTransaction();
        try {
            for (let offset = 0; offset < rows.length; offset += batchSize) {
                const batch = rows.slice(offset, offset + batchSize);
                const values = [];
                const tuples = batch.map((row) => `(${row.map((value) => {
                    if (isSpatialTransferValue(value)) {
                        if (value.spatialType !== "geometry") {
                            throw new Error("MySQL/MariaDB spatial row transfer supports geometry values only; geography has no matching destination type.");
                        }
                        values.push(Buffer.from(value.wkb), value.srid);
                        return this.tableTransferEngine === "mysql"
                            ? "ST_GeomFromWKB(?, ?, 'axis-order=long-lat')"
                            : "ST_GeomFromWKB(?, ?)";
                    }
                    values.push(value);
                    return "?";
                }).join(", ")})`);
                await connection.execute(`INSERT INTO ${target} (${columnList}) VALUES ${tuples.join(", ")}`, normalizeParameters(values));
            }
            await connection.commit();
            return rows.length;
        }
        catch (error) {
            await connection.rollback().catch(() => undefined);
            throw error;
        }
    }
    async insertRowWithStreamedLobs(table, columns, row, schema = this.config.database) {
        const streamed = row.flatMap((value, index) => isQueryStreamCell(value)
            ? [{ index, column: columns[index], cell: value }]
            : []);
        try {
            if (!schema)
                throw new Error("Choose a MySQL database before importing rows.");
            if (columns.length === 0 || row.length !== columns.length) {
                throw new Error("A streamed transfer row must match its destination columns.");
            }
            if (streamed.length === 0)
                throw new Error("A streamed transfer row must contain at least one LOB stream.");
            const [targetColumns, targetLobMetadata] = await Promise.all([
                this.getTableColumns(table, schema),
                this.query(`SELECT COLUMN_NAME AS name, DATA_TYPE AS data_type, CHARACTER_SET_NAME AS character_set_name
           FROM information_schema.COLUMNS WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ?`, [schema, table]),
            ]);
            const targetColumnsByName = new Map(targetColumns.map((column) => [column.name, column]));
            const targetLobColumnsByName = new Map(targetLobMetadata.rows.map((column) => [String(column.name), {
                    dataType: String(column.data_type ?? "").toLowerCase(),
                    characterSet: column.character_set_name === null || column.character_set_name === undefined
                        ? null
                        : String(column.character_set_name).toLowerCase(),
                }]));
            for (const item of streamed) {
                const targetColumn = targetColumnsByName.get(item.column);
                const targetLobColumn = targetLobColumnsByName.get(item.column);
                const compatible = item.cell.encoding === "buffer"
                    ? targetLobColumn?.dataType === "longblob"
                    : targetLobColumn?.dataType === "longtext" && targetLobColumn.characterSet === "utf8mb4";
                if (!targetColumn || !compatible) {
                    const expected = item.cell.encoding === "buffer" ? "LONGBLOB" : "LONGTEXT CHARACTER SET utf8mb4";
                    throw new Error(`Cannot stream Oracle ${item.cell.encoding === "utf8" ? "text" : "binary"} LOB data into MySQL/MariaDB '${item.column}'; expected ${expected}.`);
                }
            }
            const primaryKeys = targetColumns.filter((column) => column.primaryKey);
            if (primaryKeys.length === 0) {
                throw new Error("MySQL streamed LOB transfer requires a destination primary key to locate the inserted row.");
            }
            const keyIndexes = primaryKeys.map((column) => columns.indexOf(column.name));
            if (keyIndexes.some((index) => index < 0)) {
                throw new Error("MySQL streamed LOB transfer requires every destination primary-key column in the mapped row.");
            }
            const keyValues = keyIndexes.map((index) => row[index]);
            if (keyValues.some((value) => value === null || value === undefined || isQueryStreamCell(value))) {
                throw new Error("MySQL streamed LOB transfer requires non-null scalar destination primary-key values.");
            }
            const connection = await this.getConnection();
            const target = `${quoteIdentifier(schema)}.${quoteIdentifier(table)}`;
            const columnList = columns.map(quoteIdentifier).join(", ");
            const values = row.map((value) => isQueryStreamCell(value)
                ? value.encoding === "utf8" ? "" : Buffer.alloc(0)
                : value);
            const placeholders = values.map(() => "?").join(", ");
            const keyPredicates = primaryKeys.map((column) => `${quoteIdentifier(column.name)} = ?`).join(" AND ");
            await connection.beginTransaction();
            try {
                await connection.execute(`INSERT INTO ${target} (${columnList}) VALUES (${placeholders})`, normalizeParameters(values));
                for (const item of streamed) {
                    const column = quoteIdentifier(item.column);
                    const empty = item.cell.encoding === "utf8" ? "''" : "_binary''";
                    const pendingText = [];
                    const pendingBuffers = [];
                    let pendingBytes = 0;
                    let chunksRead = 0;
                    let bytesRead = 0;
                    const flush = async () => {
                        if (pendingBytes === 0)
                            return;
                        const chunk = item.cell.encoding === "utf8" ? pendingText.join("") : Buffer.concat(pendingBuffers);
                        const [result] = await connection.execute(`UPDATE ${target} SET ${column} = CONCAT(COALESCE(${column}, ${empty}), ?) WHERE ${keyPredicates}`, normalizeParameters([chunk, ...keyValues]));
                        const affectedRows = result.affectedRows ?? 0;
                        if (affectedRows !== 1) {
                            throw new Error(`MySQL affected ${affectedRows} rows while appending streamed LOB column '${item.column}'.`);
                        }
                        pendingText.length = 0;
                        pendingBuffers.length = 0;
                        pendingBytes = 0;
                    };
                    try {
                        for await (const chunk of item.cell.stream) {
                            chunksRead += 1;
                            if (item.cell.encoding === "utf8") {
                                if (typeof chunk !== "string")
                                    throw new Error(`Text LOB stream '${item.column}' emitted non-text data.`);
                                pendingText.push(chunk);
                                const chunkBytes = Buffer.byteLength(chunk, "utf8");
                                pendingBytes += chunkBytes;
                                bytesRead += chunkBytes;
                            }
                            else {
                                if (!(chunk instanceof Uint8Array))
                                    throw new Error(`Binary LOB stream '${item.column}' emitted non-binary data.`);
                                const buffer = Buffer.from(chunk);
                                pendingBuffers.push(buffer);
                                pendingBytes += buffer.byteLength;
                                bytesRead += buffer.byteLength;
                            }
                            if (pendingBytes >= 256 * 1024)
                                await flush();
                        }
                    }
                    catch (error) {
                        const message = error instanceof Error ? error.message : String(error);
                        throw new Error(`Streaming ${item.cell.encoding === "utf8" ? "text" : "binary"} LOB column '${item.column}' failed after ${chunksRead} chunks (${bytesRead} bytes): ${message}`, { cause: error });
                    }
                    await flush();
                }
                await connection.commit();
                return 1;
            }
            catch (error) {
                await connection.rollback().catch(() => undefined);
                throw error;
            }
        }
        finally {
            for (const item of streamed)
                item.cell.destroy();
        }
    }
    async close() {
        if (!this.connectionPromise)
            return;
        const connection = await this.connectionPromise.catch(() => undefined);
        this.connectionPromise = undefined;
        this.rawConnection = undefined;
        if (connection)
            await connection.end();
    }
    connectionOptions() {
        const { tlsMode, tlsCaCertificates, ...options } = this.config;
        return { ...options, timezone: "Z", dateStrings: true, ...mysqlSslOption(this.config) };
    }
    getConnection() {
        if (!this.connectionPromise) {
            const raw = createRawConnection(this.connectionOptions());
            this.rawConnection = raw;
            this.connectionPromise = new Promise((resolve, reject) => {
                raw.connect(error => {
                    if (error)
                        return reject(error);
                    raw.query("SET SESSION time_zone = '+00:00'", zoneError => {
                        if (zoneError) {
                            raw.destroy();
                            reject(zoneError);
                        }
                        else
                            resolve(raw.promise());
                    });
                });
            });
        }
        return this.connectionPromise;
    }
}
/**
 * Map a TLS mode onto the `ssl` option that `mysql2` understands.
 *
 * `mysql2` expects `{ rejectUnauthorized }` for certificate handling. The
 * `require` mode encrypts the connection without verifying the server
 * certificate, which is what a self-signed certificate needs.
 */
export function mysqlSslOption(config) {
    const mode = config.tlsMode ?? "disable";
    if (mode === "disable")
        return {};
    const ca = config.tlsCaCertificates?.map((certificate) => certificate.pem).filter(Boolean);
    if (mode === "require") {
        return { ssl: { rejectUnauthorized: false, ...(ca?.length ? { ca } : {}) } };
    }
    return { ssl: { rejectUnauthorized: true, ...(ca?.length ? { ca } : {}) } };
}
function quoteIdentifier(value) {
    return `\`${value.replaceAll("`", "``")}\``;
}
export class MariaDbAdapter extends MySqlAdapter {
    get tableTransferEngine() {
        return "mariadb";
    }
    async getTableColumns(table, schema = this.config.database) {
        const columns = await super.getTableColumns(table, schema);
        if (!schema)
            return columns;
        const longTextColumns = columns.filter((column) => /^LONGTEXT\b/i.test(column.dataType.trim()));
        if (!longTextColumns.length)
            return columns;
        const result = await this.query(`SELECT cc.CHECK_CLAUSE AS check_clause
       FROM information_schema.TABLE_CONSTRAINTS AS tc
       JOIN information_schema.CHECK_CONSTRAINTS AS cc
         ON cc.CONSTRAINT_SCHEMA = tc.CONSTRAINT_SCHEMA
        AND cc.CONSTRAINT_NAME = tc.CONSTRAINT_NAME
       WHERE tc.TABLE_SCHEMA = ? AND tc.TABLE_NAME = ? AND tc.CONSTRAINT_TYPE = 'CHECK'`, [schema, table]);
        const checkClauses = result.rows.map((row) => normalizeMariaDbCheckClause(row.check_clause));
        const jsonColumns = new Set(longTextColumns
            .filter((column) => {
            const name = normalizeMariaDbCheckClause(column.name);
            return checkClauses.some((clause) => clause.includes(`json_valid(${name})`));
        })
            .map((column) => column.name));
        return columns.map((column) => jsonColumns.has(column.name) ? { ...column, dataType: "JSON" } : column);
    }
}
function normalizeMariaDbCheckClause(value) {
    return String(value ?? "").replace(/[\s`\"]/g, "").toLocaleLowerCase("en-US");
}
function normalizeParameters(parameters) {
    return parameters.map((value) => {
        if (value === undefined || value === null)
            return null;
        if (typeof value === "string" ||
            typeof value === "number" ||
            typeof value === "bigint" ||
            typeof value === "boolean" ||
            value instanceof Date ||
            value instanceof Uint8Array) {
            return value;
        }
        if (ArrayBuffer.isView(value)) {
            return Buffer.from(value.buffer, value.byteOffset, value.byteLength);
        }
        if (value instanceof ArrayBuffer)
            return Buffer.from(value);
        throw new TypeError("MySQL parameters must be scalar values, dates, or binary data.");
    });
}
//# sourceMappingURL=mysql.js.map