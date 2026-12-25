import oracledb from "oracledb";
import { OMIT_QUERY_VALUE, QueryPreview } from "./query-preview.js";
import { once } from "node:events";
import { finished } from "node:stream/promises";
import { isQueryStreamCell, isSpatialTransferValue, oracleSdo2dWkbToDimensionalWkb } from "@db-studio/shared";
import { assertSingleRowAffected, batchBufferedQueryResult, buildCreateTableStatement, buildTableTransferPageQuery, groupForeignKeyRows, groupTableIndexRows, normalizeTableListLimit, queryStreamBatchSize, throwIfQueryAborted, throwIfQueryStreamAborted, validateUpdateStatements } from "./adapter.js";
/**
 * Build the Oracle connect string for the requested TLS mode.
 *
 * The thin driver selects TLS through the `tcps` protocol and matches the
 * server certificate through `SSL_SERVER_DN_MATCH`. Switching the protocol
 * in an existing connect string has to replace the `tcp` scheme rather than
 * append a second one, otherwise the driver sees a malformed descriptor.
 *
 * Limitation: the thin driver validates the certificate chain only against
 * an Oracle wallet (`walletLocation`). Without a wallet it cannot verify the
 * chain at all, so `verify-ca` cannot be honoured here and behaves like
 * `require`. `verify-full` still enforces the host name check, which is the
 * part the thin driver can do on its own.
 */
export function oracleConnectStringWithTls(config) {
    const mode = config.tlsMode ?? "disable";
    if (mode === "disable")
        return config.connectString;
    // A connect string may already carry query parameters; keep them.
    const [descriptor, query = ""] = config.connectString.split("?");
    const secureDescriptor = descriptor.startsWith("//")
        ? `tcps:${descriptor}`
        : descriptor.replace(/^tcp:/i, "tcps:");
    const parameters = new URLSearchParams(query);
    parameters.set("SSL_SERVER_DN_MATCH", mode === "verify-full" ? "true" : "false");
    const serialized = parameters.toString();
    return serialized ? `${secureDescriptor}?${serialized}` : secureDescriptor;
}
export function oracleConfigFromEnvironment(env = process.env) {
    const user = env.ORACLE_USER?.trim();
    if (!user)
        throw new Error("Set ORACLE_USER for Oracle Database connections.");
    const password = env.ORACLE_PASSWORD;
    if (!password)
        throw new Error("Set ORACLE_PASSWORD for Oracle Database connections.");
    const configuredConnectString = env.DBSTUDIO_ORACLE_CONNECT_STRING?.trim() || env.ORACLE_CONNECT_STRING?.trim();
    const host = env.ORACLE_HOST?.trim();
    const service = env.ORACLE_SERVICE_NAME?.trim();
    const port = positiveInteger(env.ORACLE_PORT, 1521, "ORACLE_PORT");
    if (port > 65_535)
        throw new Error("ORACLE_PORT must be between 1 and 65535.");
    const connectString = configuredConnectString || (host && service ? `//${host}:${port}/${service}` : undefined);
    if (!connectString) {
        throw new Error("Set ORACLE_CONNECT_STRING or both ORACLE_HOST and ORACLE_SERVICE_NAME for Oracle Database connections.");
    }
    return {
        user,
        password,
        connectString,
        connectTimeout: positiveInteger(env.ORACLE_CONNECT_TIMEOUT, 10, "ORACLE_CONNECT_TIMEOUT"),
        callTimeout: positiveInteger(env.ORACLE_CALL_TIMEOUT, 30_000, "ORACLE_CALL_TIMEOUT"),
    };
}
/** Normalize OGC/ISO WKB dimensional type codes to the EWKB variant accepted by Oracle SDO_UTIL. */
export function normalizeWkbForOracleSdo(wkb, expectedSrid) {
    const input = Buffer.from(wkb.buffer, wkb.byteOffset, wkb.byteLength);
    if (input.length === 0)
        throw new Error("Oracle spatial import received an empty WKB value.");
    if (expectedSrid !== null && (!Number.isSafeInteger(expectedSrid) || expectedSrid < 0)) {
        throw new Error("Oracle spatial import received an invalid SRID.");
    }
    let embeddedSrid = null;
    const readUInt32 = (offset, littleEndian, label) => {
        if (offset < 0 || offset + 4 > input.length)
            throw new Error(`Oracle spatial import received truncated WKB ${label}.`);
        return littleEndian ? input.readUInt32LE(offset) : input.readUInt32BE(offset);
    };
    const assertCountFits = (count, offset, bytesPerItem, label) => {
        if (!Number.isSafeInteger(count) || count < 0 || count > Math.floor((input.length - offset) / bytesPerItem)) {
            throw new Error(`Oracle spatial import received an invalid or truncated WKB ${label} count.`);
        }
    };
    const parseGeometry = (start, depth) => {
        if (depth > 32)
            throw new Error("Oracle spatial import received a WKB geometry nested too deeply.");
        if (start < 0 || start + 5 > input.length)
            throw new Error("Oracle spatial import received truncated WKB geometry header.");
        const byteOrder = input[start];
        if (byteOrder !== 0 && byteOrder !== 1)
            throw new Error("Oracle spatial import received an invalid WKB byte order.");
        const littleEndian = byteOrder === 1;
        const rawType = readUInt32(start + 1, littleEndian, "type");
        const hasZFlag = (rawType & 0x8000_0000) !== 0;
        const hasMFlag = (rawType & 0x4000_0000) !== 0;
        const hasSridFlag = (rawType & 0x2000_0000) !== 0;
        let baseType = rawType & 0x1fff_ffff;
        let hasZ = hasZFlag;
        let hasM = hasMFlag;
        if (!hasZFlag && !hasMFlag) {
            if (baseType >= 3_000 && baseType < 4_000) {
                hasZ = true;
                hasM = true;
                baseType -= 3_000;
            }
            else if (baseType >= 2_000 && baseType < 3_000) {
                hasM = true;
                baseType -= 2_000;
            }
            else if (baseType >= 1_000 && baseType < 2_000) {
                hasZ = true;
                baseType -= 1_000;
            }
        }
        if (baseType < 1 || baseType > 7) {
            throw new Error(`Oracle spatial import does not support WKB geometry type ${baseType}.`);
        }
        const dimensions = (2 + Number(hasZ) + Number(hasM));
        const ewkbType = baseType | (hasZ ? 0x8000_0000 : 0) | (hasM ? 0x4000_0000 : 0);
        const header = Buffer.alloc(5);
        header[0] = byteOrder;
        if (littleEndian)
            header.writeUInt32LE(ewkbType >>> 0, 1);
        else
            header.writeUInt32BE(ewkbType >>> 0, 1);
        let offset = start + 5;
        if (hasSridFlag) {
            const currentSrid = readUInt32(offset, littleEndian, "SRID");
            offset += 4;
            if (embeddedSrid !== null && embeddedSrid !== currentSrid) {
                throw new Error("Oracle spatial import received conflicting embedded WKB SRIDs.");
            }
            embeddedSrid = currentSrid;
        }
        const chunks = [header];
        if (baseType === 1) {
            const coordinateBytes = dimensions * 8;
            if (offset + coordinateBytes > input.length)
                throw new Error("Oracle spatial import received truncated WKB point coordinates.");
            chunks.push(input.subarray(offset, offset + coordinateBytes));
            offset += coordinateBytes;
        }
        else if (baseType === 2) {
            const count = readUInt32(offset, littleEndian, "point");
            assertCountFits(count, offset + 4, dimensions * 8, "point");
            const end = offset + 4 + count * dimensions * 8;
            chunks.push(input.subarray(offset, end));
            offset = end;
        }
        else if (baseType === 3) {
            const ringCount = readUInt32(offset, littleEndian, "ring");
            assertCountFits(ringCount, offset + 4, 4, "ring");
            let cursor = offset + 4;
            for (let ring = 0; ring < ringCount; ring += 1) {
                const pointCount = readUInt32(cursor, littleEndian, "ring point");
                assertCountFits(pointCount, cursor + 4, dimensions * 8, "ring point");
                cursor += 4 + pointCount * dimensions * 8;
            }
            chunks.push(input.subarray(offset, cursor));
            offset = cursor;
        }
        else {
            const childCount = readUInt32(offset, littleEndian, "child geometry");
            assertCountFits(childCount, offset + 4, 9, "child geometry");
            const expectedChildType = baseType === 4 ? 1 : baseType === 5 ? 2 : baseType === 6 ? 3 : undefined;
            const childChunks = [input.subarray(offset, offset + 4)];
            let cursor = offset + 4;
            for (let child = 0; child < childCount; child += 1) {
                const parsedChild = parseGeometry(cursor, depth + 1);
                if (parsedChild.dimensions !== dimensions || (expectedChildType !== undefined && parsedChild.baseType !== expectedChildType)) {
                    throw new Error("Oracle SDO_GEOMETRY import requires consistent dimensions and child types in multi-geometries.");
                }
                childChunks.push(parsedChild.bytes);
                cursor = parsedChild.end;
            }
            chunks.push(Buffer.concat(childChunks));
            offset = cursor;
        }
        return { end: offset, bytes: Buffer.concat(chunks), baseType, dimensions };
    };
    const parsed = parseGeometry(0, 0);
    if (parsed.end !== input.length)
        throw new Error("Oracle spatial import received trailing bytes after the WKB geometry.");
    if (embeddedSrid !== null && expectedSrid !== null && embeddedSrid !== expectedSrid) {
        throw new Error(`Oracle spatial import received embedded SRID ${embeddedSrid}, expected ${expectedSrid}.`);
    }
    return {
        wkb: parsed.bytes,
        srid: expectedSrid ?? (embeddedSrid === null || embeddedSrid === 0 ? null : embeddedSrid),
        dimensions: parsed.dimensions,
    };
}
export class OracleAdapter {
    config;
    connection;
    constructor(config) {
        this.config = config;
    }
    async testConnection() {
        const connection = await this.connect();
        const result = await connection.execute(`SELECT SYS_CONTEXT('USERENV', 'DB_NAME') AS "database" FROM dual`, [], { outFormat: oracledb.OUT_FORMAT_OBJECT });
        const row = result.rows?.[0];
        if (!row)
            throw new Error("Oracle Database returned no connection details.");
        return {
            database: String(row.database ?? ""),
            serverVersion: connection.oracleServerVersionString,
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
            const statement = removeTrailingSemicolon(sql);
            if (!statement)
                throw new Error("SQL statement cannot be empty.");
            const connection = await this.connect();
            abortHandler = () => {
                try {
                    void Promise.resolve(connection.break()).catch(() => undefined);
                }
                catch { /* the query result reports cancellation */ }
            };
            signal?.addEventListener("abort", abortHandler, { once: true });
            throwIfQueryAborted(signal);
            const executeOptions = options.fetchTypeHandler
                ? { fetchTypeHandler: options.fetchTypeHandler }
                : options.materializeLobs
                    ? { fetchTypeHandler: oracleTransferFetchTypeHandler }
                    : {};
            const collect = options.preview || options.rowCollector;
            const fetchRows = options.preview && !options.rowCollector ? 256 : 32;
            const result = await connection.execute(statement, parameters, {
                outFormat: oracledb.OUT_FORMAT_OBJECT,
                autoCommit: true,
                ...executeOptions,
                ...(collect ? { resultSet: true, fetchArraySize: fetchRows, prefetchRows: fetchRows } : {}),
            });
            const preview = new QueryPreview(options.deferLargeCells);
            let streamedRows = 0;
            let columns = result.metaData?.map((column) => column.name);
            const resultSet = result.resultSet;
            if (resultSet) {
                try {
                    const metadata = resultSet.metaData;
                    columns = metadata.map((column) => column.name);
                    const lobNames = metadata.filter((column) => column.dbType === oracledb.DB_TYPE_CLOB
                        || column.dbType === oracledb.DB_TYPE_NCLOB || column.dbType === oracledb.DB_TYPE_BLOB)
                        .map((column) => column.name);
                    const collectorFields = options.rowCollector?.fields;
                    const fields = collectorFields ? new Set(collectorFields) : undefined;
                    while (true) {
                        throwIfQueryAborted(signal);
                        const batch = await resultSet.getRows(lobNames.length || metadata.length > 64 ? 32 : fetchRows);
                        if (!batch.length)
                            break;
                        try {
                            for (const row of batch) {
                                for (const name of lobNames) {
                                    const value = row[name];
                                    if (typeof value?.getData !== "function")
                                        continue;
                                    const needed = options.rowCollector ? (!fields || fields.has(name)) : preview.acceptingRows;
                                    if (needed && options.rowCollector && value.length > 10_000) {
                                        throw new Error("图表字段中的 Oracle LOB 过大，请在查询中提取所需值。");
                                    }
                                    row[name] = needed && value.length <= 10_000 ? await value.getData() : OMIT_QUERY_VALUE;
                                    value.destroy();
                                }
                                if (options.rowCollector)
                                    options.rowCollector.add(row);
                                else
                                    preview.add(row);
                                streamedRows++;
                            }
                        }
                        finally {
                            // If fetching or computing a chart fails, release unread locators.
                            for (const row of batch) {
                                for (const name of lobNames) {
                                    const value = row[name];
                                    if (typeof value?.getData === "function")
                                        value.destroy();
                                }
                            }
                        }
                    }
                }
                finally {
                    await resultSet.close();
                }
            }
            const endTime = new Date();
            const rows = resultSet ? preview.rows : (result.rows ?? []);
            const rowCount = result.rowsAffected ?? (resultSet ? streamedRows : rows.length);
            const command = statement.trimStart().split(/\s+/, 1)[0]?.toUpperCase();
            const affectedRows = result.rowsAffected !== undefined && rows.length === 0 ? result.rowsAffected : undefined;
            const columnMetadata = !resultSet && result.metaData?.some((col) => col.dbType === oracledb.DB_TYPE_OBJECT || /SDO_GEOMETRY/i.test(String(col.dbTypeName ?? "")))
                ? result.metaData.map((col) => ({
                    name: col.name,
                    dataType: col.dbTypeName ? String(col.dbTypeName) : col.dbType === oracledb.DB_TYPE_OBJECT ? "SDO_GEOMETRY" : undefined,
                }))
                : undefined;
            return {
                columns: columns ?? Object.keys(rows[0] ?? {}),
                rows,
                rowCount,
                command,
                ...(columnMetadata ? { columnMetadata } : {}),
                ...(preview.omissions ? { preview: preview.omissions } : {}),
                metrics: {
                    startTime,
                    endTime,
                    duration: endTime.getTime() - startTime.getTime(),
                    rowCount,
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
    async *queryStream(sql, parameters = [], options = {}) {
        const batchSize = queryStreamBatchSize(options);
        throwIfQueryStreamAborted(options.signal);
        const statement = removeTrailingSemicolon(sql);
        if (!statement)
            throw new Error("SQL statement cannot be empty.");
        const connection = await this.connect();
        const cancel = () => {
            try {
                void Promise.resolve(connection.break()).catch(() => undefined);
            }
            catch { /* The driver reports cancellation. */ }
        };
        options.signal?.addEventListener("abort", cancel, { once: true });
        try {
            throwIfQueryStreamAborted(options.signal);
            const result = await connection.execute(statement, parameters, {
                outFormat: oracledb.OUT_FORMAT_OBJECT,
                resultSet: true,
                fetchArraySize: batchSize,
                autoCommit: true,
                ...(options.fetchTypeHandler ? { fetchTypeHandler: options.fetchTypeHandler } : {}),
            });
            const resultSet = result.resultSet;
            if (!resultSet) {
                yield* batchBufferedQueryResult({
                    columns: result.metaData?.map((column) => column.name) ?? [],
                    rows: (result.rows ?? []),
                    rowCount: result.rowsAffected ?? result.rows?.length ?? 0,
                    command: statement.trimStart().split(/\s+/, 1)[0]?.toUpperCase(),
                }, options);
                return;
            }
            const metadata = result.metaData ?? [];
            const columns = metadata.map((column) => column.name);
            const command = statement.trimStart().split(/\s+/, 1)[0]?.toUpperCase();
            let yielded = false;
            try {
                while (true) {
                    throwIfQueryStreamAborted(options.signal);
                    const rows = await resultSet.getRows(batchSize);
                    if (rows.length === 0) {
                        if (!yielded)
                            yield { columns, rows: [], rowCount: 0, command };
                        break;
                    }
                    yielded = true;
                    yield {
                        columns,
                        rows: rows.map((row) => streamOracleLobCells(row, metadata, true)),
                        rowCount: rows.length,
                        command,
                    };
                    if (rows.length < batchSize)
                        break;
                }
            }
            finally {
                await resultSet.close();
            }
        }
        finally {
            options.signal?.removeEventListener("abort", cancel);
        }
    }
    async updateRows(statements) {
        const batch = validateUpdateStatements(statements);
        if (batch.length === 0)
            return [];
        const connection = await this.connect();
        const results = [];
        try {
            for (const statement of batch) {
                const sql = removeTrailingSemicolon(statement.sql);
                const result = await connection.execute(sql, statement.parameters, {
                    outFormat: oracledb.OUT_FORMAT_OBJECT,
                    autoCommit: false,
                });
                const rows = (result.rows ?? []);
                const rowCount = result.rowsAffected ?? rows.length;
                assertSingleRowAffected(rowCount);
                results.push({
                    columns: result.metaData?.map((column) => column.name) ?? Object.keys(rows[0] ?? {}),
                    rows,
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
        const connection = await this.connect();
        const results = [];
        try {
            for (const statement of statements) {
                const sqlText = removeTrailingSemicolon(statement.sql);
                const rawParams = statement.parameters;
                const binds = (rawParams.length === 1
                    && rawParams[0] !== null
                    && typeof rawParams[0] === "object"
                    && !Array.isArray(rawParams[0])
                    && !(rawParams[0] instanceof Uint8Array)
                    && !(rawParams[0] instanceof Date)
                    ? Object.fromEntries(Object.entries(rawParams[0]).map(([k, v]) => {
                        if (v && typeof v === "object" && "__oracleBindOut" in v) {
                            const kind = v.__oracleBindOut;
                            return [k, { dir: oracledb.BIND_OUT, type: kind === "string" ? oracledb.STRING : oracledb.NUMBER }];
                        }
                        if (v instanceof Uint8Array && !Buffer.isBuffer(v)) {
                            return [k, Buffer.from(v)];
                        }
                        return [k, v];
                    }))
                    : rawParams.map((v) => {
                        if (v && typeof v === "object" && "__oracleBindOut" in v) {
                            const kind = v.__oracleBindOut;
                            return { dir: oracledb.BIND_OUT, type: kind === "string" ? oracledb.STRING : oracledb.NUMBER };
                        }
                        if (v instanceof Uint8Array && !Buffer.isBuffer(v)) {
                            return Buffer.from(v);
                        }
                        return v;
                    }));
                const result = await connection.execute(sqlText, binds, {
                    outFormat: oracledb.OUT_FORMAT_OBJECT,
                    autoCommit: false,
                });
                let rows = (result.rows ?? []);
                if (rows.length === 0 && result.outBinds) {
                    const outBinds = result.outBinds;
                    if (Array.isArray(outBinds)) {
                        const obj = {};
                        outBinds.forEach((val, idx) => {
                            obj[`out_${idx}`] = Array.isArray(val) ? val[0] : val;
                        });
                        rows = [obj];
                    }
                    else {
                        const obj = {};
                        for (const [k, val] of Object.entries(outBinds)) {
                            obj[k] = Array.isArray(val) ? val[0] : val;
                        }
                        rows = [obj];
                    }
                }
                const rowCount = result.rowsAffected ?? rows.length;
                if (statement.expectedRowCount !== undefined && rowCount !== statement.expectedRowCount) {
                    throw new Error(`Expected ${statement.expectedRowCount} affected row(s) in Oracle transaction, but got ${rowCount}; rolled back.`);
                }
                results.push({
                    columns: result.metaData?.map((column) => column.name) ?? Object.keys(rows[0] ?? {}),
                    rows,
                    rowCount,
                    command: sqlText.trimStart().split(/\s+/, 1)[0]?.toUpperCase(),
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
    async listDatabases() {
        const result = await this.query(`SELECT SYS_CONTEXT('USERENV', 'DB_NAME') AS "name" FROM dual`);
        return result.rows.map((row) => String(row.name));
    }
    async listSchemas() {
        const result = await this.query(`SELECT username AS "name" FROM all_users ORDER BY username`);
        return result.rows.map((row) => String(row.name));
    }
    async listTables(schema = this.defaultSchema(), options = {}) {
        const owner = schema.toUpperCase();
        // Bound the catalog read: a schema with thousands of tables (including
        // partitioned and nested-table children) would otherwise stall the object
        // browser and the IPC boundary. ROWNUM is used instead of FETCH FIRST so
        // the query keeps working on pre-12c Oracle.
        const limit = normalizeTableListLimit(options.limit);
        const inner = `SELECT owner AS "schema", table_name AS "name", 'table' AS "type"
       FROM all_tables WHERE owner = :1
       UNION ALL
       SELECT owner AS "schema", view_name AS "name", 'view' AS "type"
       FROM all_views WHERE owner = :1
       ORDER BY "name"`;
        // oracledb binds by position: a name repeated in the SQL consumes one
        // bind value per occurrence, so the inner query needs two entries for the
        // two ":1" references. The ROWNUM guard adds a third placeholder, and it
        // must only be bound when that variant is actually used.
        const result = await this.query(limit > 0 ? `SELECT * FROM (${inner}) WHERE ROWNUM <= :3` : inner, limit > 0 ? [owner, owner, limit] : [owner, owner]);
        return result.rows.map((row) => ({
            schema: String(row.schema),
            name: String(row.name),
            type: String(row.type) === "view" ? "view" : "table",
        }));
    }
    async findTable(table, schema = this.defaultSchema()) {
        // Exact single-object lookup, unaffected by the listTables ceiling.
        const owner = schema.toUpperCase();
        const name = table;
        const result = await this.query(`SELECT owner AS "schema", table_name AS "name", 'table' AS "type"
       FROM all_tables WHERE owner = :1 AND table_name = :2
       UNION ALL
       SELECT owner AS "schema", view_name AS "name", 'view' AS "type"
       FROM all_views WHERE owner = :1 AND view_name = :2`, [owner, name, owner, name]);
        const row = result.rows[0];
        if (!row && table !== table.toUpperCase())
            return this.findTable(table.toUpperCase(), schema);
        if (!row)
            return undefined;
        return {
            schema: String(row.schema),
            name: String(row.name),
            type: String(row.type) === "view" ? "view" : "table",
        };
    }
    async listTablePartitions(table, schema = this.defaultSchema()) {
        // Oracle stores partition definitions in the parent's ALL_PARTITIONS
        // view rather than as separate catalog tables, so there is nothing to
        // list as child objects.
        void table;
        void schema;
        return [];
    }
    async listFunctions(schema = this.defaultSchema()) {
        const owner = schema.toUpperCase();
        const result = await this.query(`SELECT p.owner AS "schema", p.object_name AS "object_name",
              p.procedure_name AS "procedure_name", p.object_type AS "object_type",
              p.subprogram_id AS "subprogram_id", a.position AS "position",
              a.argument_name AS "argument_name", a.data_type AS "data_type"
       FROM all_procedures p
       LEFT JOIN all_arguments a
         ON a.owner = p.owner
        AND a.object_name = NVL(p.procedure_name, p.object_name)
        AND ((p.object_type = 'PACKAGE' AND a.package_name = p.object_name)
          OR (p.object_type = 'FUNCTION' AND a.package_name IS NULL))
       WHERE p.owner = :1
         AND (p.object_type = 'FUNCTION' OR (p.object_type = 'PACKAGE' AND EXISTS (
           SELECT 1 FROM all_arguments r
           WHERE r.owner = p.owner AND r.package_name = p.object_name
             AND r.object_name = p.procedure_name AND r.position = 0
         )))
       ORDER BY p.object_name, p.procedure_name, p.subprogram_id, a.position`, [owner]);
        const functions = new Map();
        for (const row of result.rows) {
            const objectType = String(row.object_type ?? "");
            const packageName = objectType === "PACKAGE" ? String(row.object_name ?? "") : undefined;
            const name = String(row.procedure_name ?? row.object_name ?? "");
            const subprogramId = Number(row.subprogram_id ?? 0);
            const key = `${packageName ?? ""}:${name}:${subprogramId}`;
            let fn = functions.get(key);
            if (!fn) {
                fn = {
                    schema: owner,
                    name,
                    signature: "",
                    ...(packageName ? { packageName } : {}),
                    parameters: [],
                    subprogramId,
                };
                functions.set(key, fn);
            }
            const position = Number(row.position ?? -1);
            const dataType = row.data_type == null ? "" : String(row.data_type);
            if (position === 0 && dataType)
                fn.returnType = dataType;
            else if (position > 0 && dataType) {
                const argumentName = row.argument_name == null ? "" : String(row.argument_name);
                fn.parameters.push(argumentName ? `${argumentName} ${dataType}` : dataType);
            }
        }
        return [...functions.values()]
            .map(({ parameters, subprogramId: _subprogramId, ...fn }) => ({ ...fn, signature: parameters.join(", ") }));
    }
    async getTableColumns(table, schema = this.defaultSchema()) {
        const result = await this.query(`SELECT c.column_name AS "name",
              c.data_type AS "data_type",
              CASE WHEN c.nullable = 'Y' THEN 1 ELSE 0 END AS "nullable",
              c.data_default AS "default_value",
              CASE WHEN EXISTS (
                SELECT 1
                FROM all_constraints pk
                JOIN all_cons_columns pkc
                  ON pkc.owner = pk.owner AND pkc.constraint_name = pk.constraint_name
                 AND pkc.table_name = pk.table_name
                WHERE pk.constraint_type = 'P'
                  AND pk.owner = c.owner AND pk.table_name = c.table_name
                  AND pkc.column_name = c.column_name
              ) THEN 1 ELSE 0 END AS "primary_key",
              c.column_id AS "ordinal_position"
       FROM all_tab_columns c
       WHERE c.owner = :1 AND c.table_name = :2
       ORDER BY c.column_id`, [schema.toUpperCase(), table]);
        return result.rows.map((row) => ({
            name: String(row.name),
            dataType: String(row.data_type ?? ""),
            nullable: Number(row.nullable) === 1,
            defaultValue: row.default_value === null || row.default_value === undefined
                ? null
                : String(row.default_value),
            primaryKey: Number(row.primary_key) === 1,
            ordinalPosition: Number(row.ordinal_position),
        }));
    }
    async getTableForeignKeys(table, schema = this.defaultSchema()) {
        const result = await this.query("SELECT fk.constraint_name AS name, fkc.column_name AS column_name, " +
            "pk.owner AS referenced_schema, pk.table_name AS referenced_table, pkc.column_name AS referenced_column " +
            "FROM all_constraints fk " +
            "JOIN all_cons_columns fkc ON fkc.owner = fk.owner AND fkc.constraint_name = fk.constraint_name " +
            "JOIN all_constraints pk ON pk.owner = fk.r_owner AND pk.constraint_name = fk.r_constraint_name " +
            "AND pk.constraint_type IN ('P', 'U') " +
            "JOIN all_cons_columns pkc ON pkc.owner = pk.owner AND pkc.constraint_name = pk.constraint_name " +
            "AND pkc.position = fkc.position " +
            "WHERE fk.constraint_type = 'R' AND fk.owner = :1 AND fk.table_name = :2 " +
            "ORDER BY fk.constraint_name, fkc.position", [schema.toUpperCase(), table]);
        return groupForeignKeyRows(result.rows);
    }
    async getTableIndexes(table, schema = this.defaultSchema()) {
        const result = await this.query("SELECT i.index_name AS name, c.column_name AS column_name, " +
            "CASE WHEN i.uniqueness = 'UNIQUE' THEN 1 ELSE 0 END AS is_unique, " +
            "CASE WHEN EXISTS (SELECT 1 FROM all_constraints pk " +
            "WHERE pk.owner = i.table_owner AND pk.table_name = i.table_name " +
            "AND pk.index_name = i.index_name AND pk.constraint_type = 'P') THEN 1 ELSE 0 END AS is_primary_key, " +
            "i.index_type AS method " +
            "FROM all_indexes i LEFT JOIN all_ind_columns c " +
            "ON c.index_owner = i.owner AND c.index_name = i.index_name " +
            "AND c.table_owner = i.table_owner AND c.table_name = i.table_name " +
            "WHERE i.table_owner = :1 AND i.table_name = :2 " +
            "ORDER BY i.index_name, c.column_position", [schema.toUpperCase(), table]);
        return groupTableIndexRows(result.rows);
    }
    async readTable(table, schema = this.defaultSchema()) {
        return this.query(`SELECT * FROM ${quoteIdentifier(schema)}.${quoteIdentifier(table)}`);
    }
    async readTablePage(table, columns, primaryKeys, cursor, limit, schema = this.defaultSchema(), options = {}) {
        const query = buildTableTransferPageQuery("oracle", schema, table, columns, primaryKeys, cursor, limit, options);
        if (options.streamLobs) {
            const result = await (await this.connect()).execute(query.sql, query.parameters, {
                outFormat: oracledb.OUT_FORMAT_OBJECT,
                autoCommit: true,
            });
            const metadata = result.metaData ?? [];
            const rows = (result.rows ?? [])
                .map((row) => streamOracleLobCells(row, metadata, true));
            const spatial = normalizeOracleSpatialRows(rows, options.spatialWkbColumns ?? [], query.spatialSridAliases, query.spatialGtypeAliases, query.spatialVerticesAliases);
            const hiddenAliases = new Set([...Object.values(query.spatialSridAliases ?? {}), ...Object.values(query.spatialGtypeAliases ?? {}), ...Object.values(query.spatialVerticesAliases ?? {})]
                .map((alias) => alias.toLocaleUpperCase("en-US")));
            return {
                columns: metadata.map((column) => column.name).filter((name) => !hiddenAliases.has(name.toLocaleUpperCase("en-US"))),
                rows: spatial,
                rowCount: result.rowsAffected ?? spatial.length,
                command: "SELECT",
            };
        }
        const result = await this.query(query.sql, query.parameters, { fetchTypeHandler: oracleTransferFetchTypeHandler });
        if (!query.spatialSridAliases)
            return result;
        const hiddenAliases = new Set([...Object.values(query.spatialSridAliases), ...Object.values(query.spatialGtypeAliases ?? {}), ...Object.values(query.spatialVerticesAliases ?? {})]
            .map((alias) => alias.toLocaleUpperCase("en-US")));
        return {
            ...result,
            columns: result.columns.filter((name) => !hiddenAliases.has(name.toLocaleUpperCase("en-US"))),
            rows: normalizeOracleSpatialRows(result.rows, options.spatialWkbColumns ?? [], query.spatialSridAliases, query.spatialGtypeAliases, query.spatialVerticesAliases),
        };
    }
    async createTable(table, columns, schema = this.defaultSchema()) {
        await this.query(buildCreateTableStatement("oracle", table, columns, schema));
    }
    async insertRows(table, columns, rows, schema = this.defaultSchema()) {
        if (columns.length === 0)
            throw new Error("At least one destination column is required.");
        if (rows.some((row) => row.length !== columns.length)) {
            throw new Error("Every imported row must match the destination column count.");
        }
        if (rows.length === 0)
            return 0;
        const connection = await this.connect();
        const target = `${quoteIdentifier(schema)}.${quoteIdentifier(table)}`;
        const columnList = columns.map(quoteIdentifier).join(", ");
        const targetColumnTypes = new Map((await this.getTableColumns(table, schema)).map((column) => [column.name, column.dataType.toUpperCase()]));
        try {
            for (const row of rows) {
                const binds = [];
                const valueExpressions = row.map((value, index) => {
                    const bindPlaceholder = `:${binds.length + 1}`;
                    const columnType = targetColumnTypes.get(columns[index])?.replace(/^MDSYS\./i, "") ?? "";
                    if (value === null && columnType === "SDO_GEOMETRY")
                        return "CAST(NULL AS MDSYS.SDO_GEOMETRY)";
                    if (isSpatialTransferValue(value)) {
                        if (value.spatialType !== "geometry" || columnType !== "SDO_GEOMETRY") {
                            throw new Error("Oracle spatial row transfer supports geometry values only for SDO_GEOMETRY columns.");
                        }
                        const normalized = normalizeWkbForOracleSdo(value.wkb, value.srid);
                        binds.push({ val: normalized.wkb, type: oracledb.BUFFER });
                        const wkbPlaceholder = bindPlaceholder;
                        if (normalized.srid === null)
                            return `MDSYS.SDO_UTIL.FROM_WKBGEOMETRY(${wkbPlaceholder})`;
                        const sridPlaceholder = `:${binds.length + 1}`;
                        binds.push({ val: normalized.srid, type: oracledb.NUMBER });
                        return `MDSYS.SDO_UTIL.FROM_WKBGEOMETRY(${wkbPlaceholder}, ${sridPlaceholder})`;
                    }
                    if (value instanceof Uint8Array) {
                        binds.push({ val: Buffer.from(value), type: oracledb.BUFFER });
                        return bindPlaceholder;
                    }
                    const rawColumnType = targetColumnTypes.get(columns[index]) ?? "";
                    if (typeof value === "string" && rawColumnType === "DATE") {
                        if (!/^\d{4}-\d{2}-\d{2}$/.test(value)) {
                            throw new Error(`Oracle DATE imports require an ISO YYYY-MM-DD value for column '${columns[index]}'.`);
                        }
                        binds.push(value);
                        return `TO_DATE(${bindPlaceholder}, 'YYYY-MM-DD')`;
                    }
                    if (typeof value === "string" && /^TIMESTAMP(?:\s*\(\d+\))?$/.test(rawColumnType)) {
                        const match = /^(\d{4}-\d{2}-\d{2})[T ](\d{2}:\d{2}:\d{2})(?:\.(\d{1,3}))?$/.exec(value);
                        if (!match) {
                            throw new Error(`Oracle TIMESTAMP imports require an ISO local date-time with at most millisecond precision for column '${columns[index]}'.`);
                        }
                        binds.push(`${match[1]}T${match[2]}.${(match[3] ?? "").padEnd(3, "0")}`);
                        return `TO_TIMESTAMP(${bindPlaceholder}, 'YYYY-MM-DD"T"HH24:MI:SS.FF3')`;
                    }
                    if (typeof value === "string" && rawColumnType === "CLOB")
                        binds.push({ val: value, type: oracledb.CLOB });
                    else if (typeof value === "string" && rawColumnType === "NCLOB")
                        binds.push({ val: value, type: oracledb.NCLOB });
                    else
                        binds.push(value);
                    return bindPlaceholder;
                });
                const statement = `INSERT INTO ${target} (${columnList}) VALUES (${valueExpressions.join(", ")})`;
                await connection.execute(statement, binds, { autoCommit: false });
            }
            await connection.commit();
            return rows.length;
        }
        catch (error) {
            await connection.rollback().catch(() => undefined);
            throw error;
        }
    }
    async insertRowWithStreamedLobs(table, columns, row, schema = this.defaultSchema()) {
        if (columns.length === 0 || row.length !== columns.length) {
            throw new Error("A streamed transfer row must match its destination columns.");
        }
        const streamed = row.flatMap((value, index) => isQueryStreamCell(value)
            ? [{ index, column: columns[index], cell: value }]
            : []);
        if (streamed.length === 0)
            throw new Error("A streamed transfer row must contain at least one LOB stream.");
        const targetTypes = new Map((await this.getTableColumns(table, schema)).map((column) => [column.name, column.dataType.trim().toUpperCase()]));
        for (const item of streamed) {
            const dataType = targetTypes.get(item.column);
            if (!dataType)
                throw new Error(`Destination column '${item.column}' was not found.`);
            const compatible = item.cell.encoding === "buffer"
                ? dataType === "BLOB"
                : dataType === "CLOB" || dataType === "NCLOB";
            if (!compatible) {
                throw new Error(`Cannot stream ${item.cell.encoding === "utf8" ? "text" : "binary"} data into Oracle ${dataType} column '${item.column}'.`);
            }
        }
        const connection = await this.connect();
        const target = `${quoteIdentifier(schema)}.${quoteIdentifier(table)}`;
        const bindValues = {};
        const outBindNames = new Map();
        const values = row.map((value, index) => {
            if (isQueryStreamCell(value)) {
                const dataType = targetTypes.get(columns[index]);
                const outName = `dbstudio_lob${outBindNames.size}`;
                outBindNames.set(index, outName);
                bindValues[outName] = {
                    dir: oracledb.BIND_OUT,
                    type: dataType === "BLOB" ? oracledb.BLOB : dataType === "NCLOB" ? oracledb.NCLOB : oracledb.CLOB,
                };
                return dataType === "BLOB" ? "EMPTY_BLOB()" : "EMPTY_CLOB()";
            }
            const bindName = `dbstudio_value${index}`;
            if (value instanceof Uint8Array)
                bindValues[bindName] = { val: Buffer.from(value), type: oracledb.BUFFER };
            else
                bindValues[bindName] = value;
            return `:${bindName}`;
        });
        const returning = [...outBindNames.values()].map((name) => `:${name}`).join(", ");
        const returningColumns = [...outBindNames.keys()].map((index) => quoteIdentifier(columns[index])).join(", ");
        const statement = `INSERT INTO ${target} (${columns.map(quoteIdentifier).join(", ")}) ` +
            `VALUES (${values.join(", ")}) RETURNING ${returningColumns} INTO ${returning}`;
        const lobs = [];
        try {
            const result = await connection.execute(statement, bindValues, { autoCommit: false });
            const outBinds = result.outBinds;
            if (!outBinds)
                throw new Error("Oracle did not return writable LOB locators for streamed transfer.");
            for (const item of streamed) {
                const outName = outBindNames.get(item.index);
                const returned = outBinds[outName];
                const lob = (Array.isArray(returned) ? returned[0] : returned);
                if (!lob || typeof lob.write !== "function") {
                    throw new Error(`Oracle did not return a writable LOB locator for '${item.column}'.`);
                }
                lobs.push(lob);
                const completed = finished(lob, { readable: false });
                try {
                    for await (const chunk of item.cell.stream) {
                        if (item.cell.encoding === "utf8" && typeof chunk !== "string") {
                            throw new Error(`Text LOB stream '${item.column}' emitted non-text data.`);
                        }
                        if (item.cell.encoding === "buffer" && !(chunk instanceof Uint8Array)) {
                            throw new Error(`Binary LOB stream '${item.column}' emitted non-binary data.`);
                        }
                        if (!lob.write(chunk))
                            await once(lob, "drain");
                    }
                    lob.end();
                    await completed;
                }
                catch (error) {
                    lob.destroy(error instanceof Error ? error : new Error(String(error)));
                    await completed.catch(() => undefined);
                    throw error;
                }
                finally {
                    item.cell.destroy();
                }
            }
            await connection.commit();
            return 1;
        }
        catch (error) {
            for (const lob of lobs)
                lob.destroy();
            for (const item of streamed)
                item.cell.destroy();
            await connection.rollback().catch(() => undefined);
            throw error;
        }
    }
    async close() {
        if (!this.connection)
            return;
        const pending = this.connection;
        this.connection = undefined;
        const connection = await pending.catch(() => undefined);
        if (connection)
            await connection.close();
    }
    connect() {
        // The driver chooses Thin or Thick once per process. Use an explicit
        // deployment setting so connection order cannot change the driver mode.
        const clientDirectory = process.env.DBSTUDIO_ORACLE_CLIENT_DIR?.trim();
        if (clientDirectory && oracledb.thin) {
            try {
                oracledb.initOracleClient({ libDir: clientDirectory });
            }
            catch (error) {
                throw new Error(`无法加载 Oracle Client 19c 或更新版本，请检查 DBSTUDIO_ORACLE_CLIENT_DIR 和客户端依赖。 ${String(error)}`, { cause: error });
            }
        }
        let connectString = oracleConnectStringWithTls(this.config);
        const connectTimeout = this.config.connectTimeout ?? 10;
        // Thick mode gets its timeout from Oracle Net. Preserve explicitly
        // configured timeouts and leave TNS aliases/descriptors to Oracle Net.
        if (!oracledb.thin && /^(?:(?:tcp|tcps):)?\/\//i.test(connectString) && !/[?&]connect_timeout=/i.test(connectString)) {
            connectString += `${connectString.includes("?") ? "&" : "?"}connect_timeout=${connectTimeout}`;
        }
        this.connection ??= oracledb.getConnection({
            user: this.config.user,
            password: this.config.password,
            connectString,
            ...(oracledb.thin ? { connectTimeout } : {}),
        }).then((connection) => {
            connection.callTimeout = this.config.callTimeout ?? 30_000;
            return connection;
        }).catch((error) => {
            this.connection = undefined;
            if (error instanceof Error && /NJS-116|NJS-138/.test(error.message)) {
                throw new Error(`${error.message}\n此实例的版本或认证方式需要 Oracle Client。请设置 DBSTUDIO_ORACLE_CLIENT_DIR 指向兼容的 64 位客户端并重启 DB Studio。连接 Oracle Database 11.2 请使用 Oracle Client 19c。`, { cause: error });
            }
            throw error;
        });
        return this.connection;
    }
    defaultSchema() {
        return this.config.user.toUpperCase();
    }
}
function quoteIdentifier(identifier) {
    if (!identifier.trim())
        throw new Error("Oracle identifiers cannot be empty.");
    return `"${identifier.replaceAll('"', '""')}"`;
}
function removeTrailingSemicolon(sql) {
    return sql.trim().replace(/;\s*$/, "");
}
export function oracleTransferFetchTypeHandler(metadata) {
    if (metadata.dbType === oracledb.DB_TYPE_NUMBER)
        return { type: oracledb.STRING };
    if (metadata.dbType === oracledb.DB_TYPE_BLOB)
        return { type: oracledb.BUFFER };
    if (metadata.dbType === oracledb.DB_TYPE_CLOB)
        return { type: oracledb.STRING };
    if (metadata.dbType === oracledb.DB_TYPE_NCLOB)
        return { type: oracledb.STRING };
    return undefined;
}
function normalizeOracleSpatialRows(rows, spatialWkbColumns, spatialSridAliases, spatialGtypeAliases, spatialVerticesAliases) {
    if (!spatialWkbColumns.length)
        return rows;
    if (!spatialSridAliases || !spatialGtypeAliases)
        throw new Error("Oracle spatial transfer is missing the SRID or geometry-type projection.");
    return rows.map((row) => {
        const normalized = { ...row };
        for (const column of spatialWkbColumns) {
            const alias = spatialSridAliases[column];
            const gtypeAlias = spatialGtypeAliases[column];
            const verticesAlias = spatialVerticesAliases?.[column];
            if (!alias || !gtypeAlias || !verticesAlias) {
                throw new Error(`Oracle spatial transfer is missing the SRID, geometry-type or vertex alias for '${column}'.`);
            }
            const findKey = (name) => Object.keys(normalized)
                .find((key) => key.toLocaleUpperCase("en-US") === name.toLocaleUpperCase("en-US"));
            const columnKey = findKey(column);
            const sridKey = findKey(alias);
            const gtypeKey = findKey(gtypeAlias);
            const verticesKey = findKey(verticesAlias);
            if (!columnKey || !sridKey || !gtypeKey || !verticesKey) {
                throw new Error(`Oracle spatial transfer did not return WKB, SRID, SDO_GTYPE and SDO vertices for '${column}'.`);
            }
            const wkb = normalized[columnKey];
            const sridValue = normalized[sridKey];
            const gtypeValue = normalized[gtypeKey];
            const vertexJson = normalized[verticesKey];
            delete normalized[sridKey];
            delete normalized[gtypeKey];
            delete normalized[verticesKey];
            if (wkb === null || wkb === undefined) {
                normalized[columnKey] = null;
                continue;
            }
            if (!(wkb instanceof Uint8Array))
                throw new Error(`Oracle spatial transfer returned non-binary WKB for '${column}'.`);
            const gtype = Number(gtypeValue);
            if (!Number.isSafeInteger(gtype))
                throw new Error(`Oracle spatial transfer returned an invalid SDO_GTYPE for '${column}'.`);
            const srid = sridValue === null || sridValue === undefined ? null : Number(sridValue);
            if (srid !== null && !Number.isSafeInteger(srid))
                throw new Error(`Oracle spatial transfer returned an invalid SRID for '${column}'.`);
            const dimensions = Math.trunc(gtype / 1_000);
            let outputWkb = Buffer.from(wkb);
            if (dimensions !== 2) {
                if (typeof vertexJson !== "string") {
                    throw new Error(`Oracle spatial transfer did not return SDO Z/M vertex ordinates as text for '${column}'.`);
                }
                outputWkb = oracleSdo2dWkbToDimensionalWkb(outputWkb, gtype, vertexJson);
            }
            normalized[columnKey] = {
                kind: "db-studio-spatial-wkb",
                spatialType: "geometry",
                wkb: outputWkb,
                srid,
            };
        }
        return normalized;
    });
}
function streamOracleLobCells(row, metadata, keepOpenUntilConsumerFinishes = false) {
    for (const column of metadata) {
        const value = row[column.name];
        const encoding = column.dbType === oracledb.DB_TYPE_CLOB || column.dbType === oracledb.DB_TYPE_NCLOB
            ? "utf8"
            : column.dbType === oracledb.DB_TYPE_BLOB ? "buffer" : undefined;
        if (!encoding || !value || typeof value !== "object")
            continue;
        const lob = value;
        if (typeof lob[Symbol.asyncIterator] !== "function" || typeof lob.destroy !== "function")
            continue;
        if (encoding === "utf8") {
            if (typeof lob.setEncoding !== "function")
                continue;
            lob.setEncoding("utf8");
            if (Number.isSafeInteger(lob.chunkSize) && lob.chunkSize > 0) {
                lob.pieceSize = Math.ceil(64 * 1024 / lob.chunkSize) * lob.chunkSize;
            }
        }
        if (keepOpenUntilConsumerFinishes) {
            if (typeof lob._autoCloseLob !== "boolean") {
                lob.destroy();
                throw new Error("Oracle driver does not expose the expected LOB lifecycle control for streamed consumption.");
            }
            // node-oracledb 26 can close a paused LOB before consumers drain buffered pieces.
            // The CLI or transfer writer destroys the LOB after full consumption or failure.
            lob._autoCloseLob = false;
        }
        const cell = {
            __dbStudioQueryStreamCell: true,
            encoding,
            stream: value,
            destroy: () => { lob.destroy?.(); },
        };
        row[column.name] = cell;
    }
    return row;
}
function positiveInteger(value, fallback, name) {
    if (value === undefined || value.trim() === "")
        return fallback;
    const parsed = Number(value);
    if (!Number.isSafeInteger(parsed) || parsed <= 0)
        throw new Error(`${name} must be a positive integer.`);
    return parsed;
}
//# sourceMappingURL=oracle.js.map