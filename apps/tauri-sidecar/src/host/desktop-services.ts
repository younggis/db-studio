// @ts-nocheck -- temporary: original type annotations were not preserved in the build output.
import { buildPgvectorQuery, pgvectorDimensions } from "@db-studio/shared";
import { Worker } from "node:worker_threads";
import { spawn } from "node:child_process";
import { createHash, randomUUID } from "node:crypto";
import { createWriteStream, existsSync } from "node:fs";
import os from "node:os";
import { once } from "node:events";
import { finished } from "node:stream/promises";
import { applyPostgisSpatialMetadata, createEmbedding, emptySchemaIndex, exploreSchemaWithTools, filterWideTableColumns, findSchemaIndexTableCoverageDifferences, findStaleSchemaIndexTableKeys, isSchemaIndexSnapshot, loadPostgisSchemaMetadata, loadSchemaCandidateMetadata, rankSchemaCandidatesByRerank, replaceSchemaIndexChunks, rerank, runMongoAssistant, runSqlAssistant, schemaIndexScope, schemaModelFingerprint, schemaTableDocument, schemaTableDocumentChunks, searchSchemaIndex, selectRelevantTables, testChatModel, testEmbeddingModel, testRerankModel } from "@db-studio/ai";
import { schemaTableKey } from "@db-studio/shared/schema-table-key";
import { CoreService, GisOperationError, MongoDocumentService, OperationRegistry, buildDesignerSql, diffSchemaSnapshots } from "@db-studio/core";
import { GisEncodingBlockedError } from "@db-studio/gis";
import { PostgresAdapter, SshTunnelManager, diagnoseDatabaseConnectionError, diagnoseMongoConnectionError, formatMongoUriValidationError, parseMongoUri, validateSshTunnelConfig } from "@db-studio/database";
import { createChartAccumulator, decodeGeoPackageGeometry, decodeSpatiaLiteGeometry, isQueryStreamCell, isSpatiaLiteGeometryBlob, isSpatialPreviewValue, parseExcelWorkbook, parseTabularData, parseWkbToGeojson, parseWktGeometry, queryResultToCsv, queryResultToXlsx } from "@db-studio/shared";
import { appendQueryHistory, clearQueryHistory, createEmptyQueryHistorySnapshot, normalizeQueryHistorySnapshot, removeQueryFavorite, setQueryHistoryRetention, upsertQueryFavorite, } from "@db-studio/shared";
import { copyFile, mkdir, readdir, readFile, rename, stat, unlink, writeFile } from "node:fs/promises";
import path from "node:path";
import { createAsyncSerialQueue } from "./async-serial-queue.js";
import { loadWidgets, saveWidgets, validateWidget, type BiWidget } from "./bi-store.js";
import { isJobDue, loadAutomationJobs, saveAutomationJobs, validateJob, type AutomationJob } from "./automation-store.js";
import { finishAiOperation, handleAiCancellationRequest, registerAiOperation, throwIfAiOperationCancelled } from "./ai-operation-registry.js";
import { assertConnectionStoreShape, backupAndResetUnreadableConnectionStore, ConnectionStoreUnreadableError } from "./connection-store-recovery.js";
import { commitConnectionRemoval } from "./connection-store-mutations.js";
import { dialogDefaultPath, loadFileDialogState, rememberDialogPath } from "./file-dialog-store.js";
import { GisAgentSessionManager } from "./gis-agent-session.js";
export interface DesktopDialogOptions {
    title?: string;
    defaultPath?: string;
    properties?: string[];
    filters?: { name: string; extensions: string[] }[];
}

export type DesktopHandler = (event: { sender: DesktopSender }, ...args: unknown[]) => unknown;

interface DesktopSender {
    id: number;
    isDestroyed(): boolean;
    send(channel: string, payload: unknown): void;
    once(event: "destroyed", listener: () => void): unknown;
    removeListener(event: "destroyed", listener: () => void): unknown;
}

interface DesktopServicesOptions {
    dataDirectory: string;
    legacyConnectionsPath?: string;
    ipcMain: {
        handle(channel: string, handler: DesktopHandler): unknown;
        on(channel: string, handler: DesktopHandler): unknown;
    };
    dialog: {
        showOpenDialog(options: DesktopDialogOptions): Promise<{ canceled: boolean; filePaths: string[] }>;
        showSaveDialog(options: DesktopDialogOptions): Promise<{ canceled: boolean; filePath?: string }>;
    };
    safeStorage: {
        isAsyncEncryptionAvailable(): Promise<boolean>;
        encryptStringAsync(value: string): Promise<Buffer>;
        decryptStringAsync(ciphertext: Buffer): Promise<{ result: string; shouldReEncrypt: boolean }>;
    };
    windowsDpapi?: (operation: "protect" | "unprotect", value: Buffer) => Promise<Buffer>;
    dm8Request?: (payload: Record<string, unknown>) => Promise<unknown>;
    emitEvent?: (channel: string, payload: unknown) => void;
}

export function createDesktopServices({ dataDirectory, legacyConnectionsPath, ipcMain, dialog, safeStorage, windowsDpapi, dm8Request, emitEvent }: DesktopServicesOptions) {
const desktopEngines = new Set([
    "postgres",
    "kingbase",
    "opengauss",
    "mysql",
    "mariadb",
    "doris",
    "starrocks",
    "tidb",
    "greenplum",
    "oceanbase",
    "qdrant", "milvus",
    "neo4j",
    "tdengine",
    "sqlserver",
    "oracle",
    "dm8",
    "sqlite",
    "duckdb",
    "clickhouse",
    "trino",
    "elasticsearch",
    "mongodb",
    "redis",
]);
const sshTunnelManager = new SshTunnelManager();
const activeGisOperations = new OperationRegistry();
const activeDatabaseQueries = new OperationRegistry();
const activeAiOperations = new OperationRegistry();
const aiSchemaMetadataCache = new Map();
const aiSettingsHeader = Buffer.from("DBSTUDIO\0AI-MODELS\0V1\0", "utf8");
const aiDpapiHeader = Buffer.concat([aiSettingsHeader, Buffer.from("DPAPI\0", "ascii")]);
const aiSafeStorageHeader = Buffer.concat([aiSettingsHeader, Buffer.from("SAFE-STORAGE\0", "ascii")]);
const aiSchemaIndexHeader = Buffer.from("DBSTUDIO\0AI-SCHEMA-INDEX\0V1\0", "utf8");
const aiSchemaIndexDpapiHeader = Buffer.concat([aiSchemaIndexHeader, Buffer.from("DPAPI\0", "ascii")]);
const aiSchemaIndexSafeStorageHeader = Buffer.concat([aiSchemaIndexHeader, Buffer.from("SAFE-STORAGE\0", "ascii")]);
const queryHistoryHeader = Buffer.from("DBSTUDIO\0QUERY-HISTORY\0V1\0", "utf8");
const queryHistoryDpapiHeader = Buffer.concat([queryHistoryHeader, Buffer.from("DPAPI\0", "ascii")]);
const queryHistorySafeStorageHeader = Buffer.concat([queryHistoryHeader, Buffer.from("SAFE-STORAGE\0", "ascii")]);
const connectionsPath = () => path.join(dataDirectory, "connections.enc");
let automationJobs: AutomationJob[] = [];
let biWidgets: BiWidget[] = [];

async function initBi(): Promise<void> {
    biWidgets = await loadWidgets(dataDirectory);
}

const rememberDialogSelection = (filePath: string) => rememberDialogPath(dataDirectory, filePath);


async function persistAutomation(): Promise<void> {
    await saveAutomationJobs(dataDirectory, automationJobs);
}

async function executeAutomationJob(job: AutomationJob): Promise<void> {
    try {
        const connection = await connectionFor(job.connectionId);
        const core = coreFor(connection);
        if (job.type === "backup") {
            const result = await core.createBackup(job.schema ?? "", { includeData: job.includeData !== false });
            const safeName = job.name.replace(/[^\w\u4e00-\u9fa5-]+/g, "_");
            const target = job.outputPath || path.join(dataDirectory, "backups", safeName + "-" + new Date().toISOString().slice(0, 10) + ".sql");
            await mkdir(path.dirname(target), { recursive: true });
            await writeFile(target, result.sql, "utf8");
        } else {
            await core.query(job.sql ?? "");
        }
        job.lastStatus = "success";
        job.lastError = undefined;
    } catch (error) {
        job.lastStatus = "failed";
        job.lastError = String(error instanceof Error ? error.message : error).slice(0, 500);
    }
    job.lastRunAt = new Date().toISOString();
    await persistAutomation();
}

async function runDueAutomationJobs(): Promise<void> {
    const now = Date.now();
    const due = automationJobs.filter((job) => isJobDue(job, now));
    for (const job of due) await executeAutomationJob(job);
}

async function initAutomation(): Promise<void> {
    automationJobs = await loadAutomationJobs(dataDirectory);
    setInterval(() => { void runDueAutomationJobs(); }, 30_000).unref();
}

const aiSettingsPath = () => path.join(dataDirectory, "ai-models.enc");
const aiSchemaIndexPath = () => path.join(dataDirectory, "ai-schema-index.enc");
const queryHistoryPath = () => path.join(dataDirectory, "query-history.enc");
let queryHistoryMutationQueue = Promise.resolve();
// Keep connection read-modify-write transactions and legacy rewrites ordered;
// ordinary reads remain concurrent unless they need to rewrite the store.
const runConnectionStoreOperation = createAsyncSerialQueue();
function clearAiSchemaCache(connectionId) {
    for (const key of aiSchemaMetadataCache.keys()) {
        if (key.startsWith(connectionId + "\0"))
            aiSchemaMetadataCache.delete(key);
    }
}
async function getAiSchemaTable(core, connectionId, table, refresh) {
    const key = [connectionId, table.schema, table.name].join("\0");
    const cached = aiSchemaMetadataCache.get(key);
    if (!refresh && cached && Date.now() - cached.fetchedAt < 5 * 60_000) {
        return { table: cached.table, warnings: [...cached.warnings] };
    }
    const [columns, foreignKeys] = await Promise.all([
        core.getTableColumns(table.name, table.schema),
        core.getTableForeignKeys(table.name, table.schema).catch(() => undefined),
    ]);
    const warnings = foreignKeys === undefined ? ["未能读取 " + table.schema + "." + table.name + " 的外键元数据；助手不得假设关联关系。"] : [];
    const result = {
        ...table,
        columns: columns.map((column) => ({
            name: column.name, dataType: column.dataType, nullable: column.nullable, primaryKey: column.primaryKey,
            comment: column.comment ?? undefined,
        })),
        comment: table.comment ?? undefined,
        foreignKeys: (foreignKeys ?? []).map((foreignKey) => ({
            name: foreignKey.name,
            columns: foreignKey.columns,
            referencedSchema: foreignKey.referencedSchema,
            referencedTable: foreignKey.referencedTable,
            referencedColumns: foreignKey.referencedColumns,
        })),
    };
    if (aiSchemaMetadataCache.size >= 500) {
        const oldest = aiSchemaMetadataCache.keys().next().value;
        if (oldest)
            aiSchemaMetadataCache.delete(oldest);
    }
    aiSchemaMetadataCache.set(key, { fetchedAt: Date.now(), table: result, warnings });
    return { table: result, warnings: [...warnings] };
}
async function getPostgisSchemaMetadata(core, schema, tables) {
    return loadPostgisSchemaMetadata((sql, parameters) => core.query(sql, parameters), schema, tables);
}
const connectionFileHeader = Buffer.from("DBSTUDIO\0CONNECTIONS\0V1\0", "utf8");
const dpapiHeader = Buffer.concat([connectionFileHeader, Buffer.from("DPAPI\0", "ascii")]);
const safeStorageHeader = Buffer.concat([connectionFileHeader, Buffer.from("SAFE-STORAGE\0", "ascii")]);
async function readEncryptedStore(file, header, legacyFile = legacyConnectionsPath && path.join(path.dirname(legacyConnectionsPath), path.basename(file))) {
    try {
        return await readFile(file);
    } catch (error) {
        if (error.code !== "ENOENT" || !legacyFile || process.platform !== "win32") throw error;
        const legacy = await readFile(legacyFile);
        if (!legacy.subarray(0, header.length).equals(header)) throw error;
        return legacy;
    }
}
async function runWindowsDpapi(operation, value, maxBytes = 2 * 1024 * 1024) {
    // Use user-scoped DPAPI on Windows so the ciphertext survives profile restarts.
    if (process.platform !== "win32")
        throw new Error("Windows DPAPI is only available on Windows.");
    if (value.length > maxBytes)
        throw new Error("Encrypted configuration exceeds the secure storage limit.");
    if (windowsDpapi) {
        return windowsDpapi(operation, value);
    }
    const script = [
        "$ErrorActionPreference = 'Stop'",
        "Add-Type -AssemblyName System.Security",
        "$encoded = [Console]::In.ReadToEnd().Trim()",
        "$bytes = [Convert]::FromBase64String($encoded)",
        operation === "protect"
            ? "$result = [Security.Cryptography.ProtectedData]::Protect($bytes, $null, [Security.Cryptography.DataProtectionScope]::CurrentUser)"
            : "$result = [Security.Cryptography.ProtectedData]::Unprotect($bytes, $null, [Security.Cryptography.DataProtectionScope]::CurrentUser)",
        "[Console]::Out.Write([Convert]::ToBase64String($result))",
    ].join("; ");
    const encodedScript = Buffer.from(script, "utf16le").toString("base64");
    const powershell = path.join(process.env.SystemRoot ?? "C:\\Windows", "System32", "WindowsPowerShell", "v1.0", "powershell.exe");
    return new Promise((resolve, reject) => {
        const child = spawn(powershell, ["-NoLogo", "-NoProfile", "-NonInteractive", "-EncodedCommand", encodedScript], {
            windowsHide: true,
            stdio: ["pipe", "pipe", "ignore"],
        });
        const output = [];
        let outputLength = 0;
        let settled = false;
        let timer;
        const fail = (error) => {
            if (settled)
                return;
            settled = true;
            if (timer)
                clearTimeout(timer);
            child.kill();
            reject(error);
        };
        child.stdout.on("data", (chunk) => {
            outputLength += chunk.length;
            if (outputLength > 4 * 1024 * 1024) {
                fail(new Error("Windows DPAPI returned an oversized result."));
                return;
            }
            output.push(chunk);
        });
        child.once("error", () => fail(new Error("Could not start Windows secure storage.")));
        child.once("close", (code) => {
            if (settled)
                return;
            settled = true;
            if (timer)
                clearTimeout(timer);
            if (code !== 0) {
                reject(new Error("Windows secure storage operation failed."));
                return;
            }
            const encoded = Buffer.concat(output).toString("ascii").trim();
            if (!encoded || encoded.length % 4 !== 0 || /[^A-Za-z0-9+/=]/.test(encoded)) {
                reject(new Error("Windows secure storage returned invalid data."));
                return;
            }
            const result = Buffer.from(encoded, "base64");
            if (!result.length) {
                reject(new Error("Windows secure storage returned empty data."));
                return;
            }
            resolve(result);
        });
        child.stdin.once("error", () => fail(new Error("Could not send data to Windows secure storage.")));
        child.stdin.end(value.toString("base64"), "utf8");
        timer = setTimeout(() => fail(new Error("Windows secure storage operation timed out.")), 30_000);
        timer.unref();
    });
}
let cachedConnectionsStore = null;
let connectionsLoadPromise = null;
function invalidateConnectionsCache() {
    cachedConnectionsStore = null;
}
async function readConnectionsFromStoreUncached() {
    try {
        const encrypted = await readEncryptedStore(connectionsPath(), dpapiHeader, legacyConnectionsPath);
        const hasDpapiHeader = encrypted.subarray(0, dpapiHeader.length).equals(dpapiHeader);
        const hasSafeStorageHeader = encrypted.subarray(0, safeStorageHeader.length).equals(safeStorageHeader);
        let plaintext;
        let needsRewrite = !hasDpapiHeader && !hasSafeStorageHeader;
        if (hasDpapiHeader) {
            try {
                plaintext = (await runWindowsDpapi("unprotect", encrypted.subarray(dpapiHeader.length))).toString("utf8");
            }
            catch (error) {
                const msg = error instanceof Error ? error.message : String(error);
                if (/timed out|Could not start/i.test(msg)) {
                    throw new Error("读取 Windows 安全存储超时，请点击「重试」（无需重建连接库）。");
                }
                throw new ConnectionStoreUnreadableError("连接配置无法由当前 Windows 用户解密。", { cause: error });
            }
        }
        else {
            if (!(await safeStorage.isAsyncEncryptionAvailable())) {
                throw new Error("系统安全存储不可用，无法安全读取连接配置。");
            }
            const ciphertext = hasSafeStorageHeader ? encrypted.subarray(safeStorageHeader.length) : encrypted;
            let decrypted;
            try {
                decrypted = await safeStorage.decryptStringAsync(ciphertext);
            }
            catch (error) {
                throw new ConnectionStoreUnreadableError("连接配置无法由当前系统安全存储解密。", { cause: error });
            }
            plaintext = decrypted.result;
            needsRewrite ||= decrypted.shouldReEncrypt;
        }
        let saved;
        try {
            saved = JSON.parse(plaintext);
        }
        catch (error) {
            throw new ConnectionStoreUnreadableError("连接配置解密后不是有效的连接数据。", { cause: error });
        }
        assertConnectionStoreShape(saved);
        const normalized = saved.map((connection) => ({
            ...connection,
            engine: connection.engine ?? "postgres",
            name: connection.name ?? "",
            password: connection.password ?? "",
        }));
        return { connections: normalized, needsRewrite };
    }
    catch (error) {
        if (error.code === "ENOENT")
            return { connections: [], needsRewrite: false };
        throw error;
    }
}
async function readConnectionsFromStore(options = {}) {
    if (!options.bypassCache && cachedConnectionsStore) {
        return {
            connections: cachedConnectionsStore.connections.map((item) => ({ ...item })),
            needsRewrite: cachedConnectionsStore.needsRewrite,
        };
    }
    if (!options.bypassCache && connectionsLoadPromise) {
        const shared = await connectionsLoadPromise;
        return {
            connections: shared.connections.map((item) => ({ ...item })),
            needsRewrite: shared.needsRewrite,
        };
    }
    const loader = readConnectionsFromStoreUncached();
    if (!options.bypassCache) connectionsLoadPromise = loader;
    try {
        const loaded = await loader;
        if (!options.bypassCache) {
            cachedConnectionsStore = {
                connections: loaded.connections.map((item) => ({ ...item })),
                needsRewrite: loaded.needsRewrite,
            };
        }
        return loaded;
    }
    finally {
        if (connectionsLoadPromise === loader) connectionsLoadPromise = null;
    }
}
async function readConnections() {
    const current = await readConnectionsFromStore();
    if (!current.needsRewrite)
        return current.connections;
    return runConnectionStoreOperation(async () => {
        const latest = await readConnectionsFromStore({ bypassCache: true });
        if (latest.needsRewrite)
            await writeConnections(latest.connections);
        return latest.connections;
    });
}
async function writeConnections(connections) {
    invalidateConnectionsCache();
    const serialized = Buffer.from(JSON.stringify(connections), "utf8");
    let encrypted;
    if (process.platform === "win32") {
        encrypted = Buffer.concat([dpapiHeader, await runWindowsDpapi("protect", serialized)]);
    }
    else {
        if (!(await safeStorage.isAsyncEncryptionAvailable())) {
            throw new Error("系统安全存储不可用，连接密码未保存。");
        }
        encrypted = Buffer.concat([safeStorageHeader, await safeStorage.encryptStringAsync(serialized.toString("utf8"))]);
    }
    const file = connectionsPath();
    const temporaryFile = `${file}.tmp`;
    await writeFile(temporaryFile, encrypted, { mode: 0o600 });
    try {
        await rename(temporaryFile, file);
    }
    catch (error) {
        if (process.platform !== "win32" || error.code !== "EBADF")
            throw error;
        // Some Windows profile directories reject rename; preserve encryption with a copy fallback.
        await copyFile(temporaryFile, file);
        await unlink(temporaryFile).catch(() => undefined);
    }
}
function emptyAiSettings() {
    return { enabled: false, chatModels: [], embedding: undefined, rerank: undefined };
}
let cachedAiSettings = undefined;
let aiSettingsLoadPromise = null;
async function readAiModelSettings() {
    if (cachedAiSettings !== undefined)
        return cachedAiSettings;
    if (aiSettingsLoadPromise)
        return aiSettingsLoadPromise;
    aiSettingsLoadPromise = (async () => {
        let encrypted;
        try {
            encrypted = await readEncryptedStore(aiSettingsPath(), aiDpapiHeader);
        }
        catch (error) {
            if (error.code === "ENOENT") {
                cachedAiSettings = emptyAiSettings();
                return cachedAiSettings;
            }
            throw error;
        }
        const hasDpapi = encrypted.subarray(0, aiDpapiHeader.length).equals(aiDpapiHeader);
        const hasSafeStorage = encrypted.subarray(0, aiSafeStorageHeader.length).equals(aiSafeStorageHeader);
        let plaintext;
        if (hasDpapi)
            plaintext = (await runWindowsDpapi("unprotect", encrypted.subarray(aiDpapiHeader.length))).toString("utf8");
        else {
            if (!hasSafeStorage || !(await safeStorage.isAsyncEncryptionAvailable()))
                throw new Error("AI 模型配置无法通过系统安全存储解密。");
            plaintext = (await safeStorage.decryptStringAsync(encrypted.subarray(aiSafeStorageHeader.length))).result;
        }
        const value = JSON.parse(plaintext);
        if (!Array.isArray(value.chatModels))
            throw new Error("AI 模型配置文件格式无效。");
        cachedAiSettings = {
            enabled: value.enabled === true,
            chatModels: value.chatModels.filter((model) => Boolean(model && typeof model.id === "string" && typeof model.baseURL === "string" && typeof model.model === "string" && typeof model.apiKey === "string")),
            defaultChatModelId: typeof value.defaultChatModelId === "string" ? value.defaultChatModelId : undefined,
            embedding: value.embedding && typeof value.embedding.baseURL === "string" && typeof value.embedding.model === "string"
                ? value.embedding : undefined,
            rerank: value.rerank && typeof value.rerank.baseURL === "string" && typeof value.rerank.model === "string"
                ? value.rerank : undefined,
        };
        return cachedAiSettings;
    })();
    try {
        return await aiSettingsLoadPromise;
    }
    finally {
        aiSettingsLoadPromise = null;
    }
}
async function writeAiModelSettings(settings) {
    cachedAiSettings = settings;
    const serialized = JSON.stringify(settings);
    let encrypted;
    if (process.platform === "win32")
        encrypted = Buffer.concat([aiDpapiHeader, await runWindowsDpapi("protect", Buffer.from(serialized, "utf8"))]);
    else {
        if (!(await safeStorage.isAsyncEncryptionAvailable()))
            throw new Error("系统安全存储不可用，AI API Key 未保存。");
        encrypted = Buffer.concat([aiSafeStorageHeader, await safeStorage.encryptStringAsync(serialized)]);
    }
    const file = aiSettingsPath();
    const temporaryFile = file + ".tmp";
    await writeFile(temporaryFile, encrypted, { mode: 0o600 });
    try {
        await rename(temporaryFile, file);
    }
    catch (error) {
        if (process.platform !== "win32" || error.code !== "EBADF")
            throw error;
        await copyFile(temporaryFile, file);
        await unlink(temporaryFile).catch(() => undefined);
    }
}
async function readAiSchemaIndex() {
    let encrypted;
    try {
        encrypted = await readEncryptedStore(aiSchemaIndexPath(), aiSchemaIndexDpapiHeader);
    }
    catch (error) {
        if (error.code === "ENOENT")
            return emptySchemaIndex();
        throw error;
    }
    if (encrypted.length > 34 * 1024 * 1024)
        throw new Error("本机 Schema 索引文件超过安全上限。");
    const hasDpapi = encrypted.subarray(0, aiSchemaIndexDpapiHeader.length).equals(aiSchemaIndexDpapiHeader);
    const hasSafeStorage = encrypted.subarray(0, aiSchemaIndexSafeStorageHeader.length).equals(aiSchemaIndexSafeStorageHeader);
    let plaintext;
    if (hasDpapi) {
        plaintext = (await runWindowsDpapi("unprotect", encrypted.subarray(aiSchemaIndexDpapiHeader.length), 32 * 1024 * 1024)).toString("utf8");
    }
    else {
        if (!hasSafeStorage || !(await safeStorage.isAsyncEncryptionAvailable()))
            throw new Error("本机 Schema 索引无法通过系统安全存储解密。");
        plaintext = (await safeStorage.decryptStringAsync(encrypted.subarray(aiSchemaIndexSafeStorageHeader.length))).result;
    }
    const value = JSON.parse(plaintext);
    if (!isSchemaIndexSnapshot(value))
        throw new Error("本机 Schema 索引格式无效；请重新建立所选表索引。");
    return value;
}
async function writeAiSchemaIndex(snapshot, signal) {
    const serialized = Buffer.from(JSON.stringify(snapshot), "utf8");
    if (serialized.length > 32 * 1024 * 1024)
        throw new Error("本机 Schema 索引超过 32 MiB 安全上限，请减少已索引表数量。");
    let encrypted;
    if (process.platform === "win32") {
        encrypted = Buffer.concat([aiSchemaIndexDpapiHeader, await runWindowsDpapi("protect", serialized, 32 * 1024 * 1024)]);
    }
    else {
        if (!(await safeStorage.isAsyncEncryptionAvailable()))
            throw new Error("系统安全存储不可用，Schema 索引未保存。");
        encrypted = Buffer.concat([aiSchemaIndexSafeStorageHeader, await safeStorage.encryptStringAsync(serialized.toString("utf8"))]);
    }
    if (signal?.aborted)
        throw new Error("AI 请求已取消。");
    const file = aiSchemaIndexPath();
    await mkdir(path.dirname(file), { recursive: true });
    const temporaryFile = file + "." + randomUUID() + ".tmp";
    try {
        await writeFile(temporaryFile, encrypted, { mode: 0o600 });
    }
    catch (error) {
        await unlink(temporaryFile).catch(() => undefined);
        throw error;
    }
    try {
        if (signal?.aborted)
            throw new Error("AI 请求已取消。");
        await rename(temporaryFile, file);
    }
    catch (error) {
        if (signal?.aborted) {
            await unlink(temporaryFile).catch(() => undefined);
            throw new Error("AI 请求已取消。");
        }
        if (process.platform !== "win32" || error.code !== "EBADF")
            throw error;
        await copyFile(temporaryFile, file);
        await unlink(temporaryFile).catch(() => undefined);
    }
}
let cachedQueryHistory = undefined;
let queryHistoryLoadPromise = null;
async function readQueryHistorySnapshot() {
    if (cachedQueryHistory !== undefined)
        return cachedQueryHistory;
    if (queryHistoryLoadPromise)
        return queryHistoryLoadPromise;
    queryHistoryLoadPromise = (async () => {
        let encrypted;
        try {
            encrypted = await readEncryptedStore(queryHistoryPath(), queryHistoryDpapiHeader);
        }
        catch (error) {
            if (error.code === "ENOENT") {
                cachedQueryHistory = createEmptyQueryHistorySnapshot();
                return cachedQueryHistory;
            }
            throw error;
        }
        if (encrypted.length > 64 * 1024 * 1024)
            throw new Error("本机查询历史文件超过安全上限。");
        const hasDpapi = encrypted.subarray(0, queryHistoryDpapiHeader.length).equals(queryHistoryDpapiHeader);
        const hasSafeStorage = encrypted.subarray(0, queryHistorySafeStorageHeader.length).equals(queryHistorySafeStorageHeader);
        let plaintext;
        if (hasDpapi) {
            plaintext = (await runWindowsDpapi("unprotect", encrypted.subarray(queryHistoryDpapiHeader.length))).toString("utf8");
        }
        else {
            if (!hasSafeStorage || !(await safeStorage.isAsyncEncryptionAvailable())) {
                throw new Error("本机查询历史无法通过系统安全存储解密。");
            }
            plaintext = (await safeStorage.decryptStringAsync(encrypted.subarray(queryHistorySafeStorageHeader.length))).result;
        }
        cachedQueryHistory = normalizeQueryHistorySnapshot(JSON.parse(plaintext));
        return cachedQueryHistory;
    })();
    try {
        return await queryHistoryLoadPromise;
    }
    finally {
        queryHistoryLoadPromise = null;
    }
}
async function writeQueryHistorySnapshot(snapshot) {
    cachedQueryHistory = snapshot;
    const serialized = Buffer.from(JSON.stringify(snapshot), "utf8");
    const maxPlaintextBytes = 32 * 1024 * 1024;
    if (serialized.length > maxPlaintextBytes)
        throw new Error("本机查询历史超过安全存储上限，请清理较早记录或收藏较短 SQL。");
    let encrypted;
    if (process.platform === "win32") {
        encrypted = Buffer.concat([queryHistoryDpapiHeader, await runWindowsDpapi("protect", serialized, maxPlaintextBytes)]);
    }
    else {
        if (!(await safeStorage.isAsyncEncryptionAvailable()))
            throw new Error("系统安全存储不可用，查询历史未保存。");
        encrypted = Buffer.concat([queryHistorySafeStorageHeader, await safeStorage.encryptStringAsync(serialized.toString("utf8"))]);
    }
    const file = queryHistoryPath();
    await mkdir(path.dirname(file), { recursive: true });
    const temporaryFile = `${file}.tmp`;
    await writeFile(temporaryFile, encrypted, { mode: 0o600 });
    try {
        await rename(temporaryFile, file);
    }
    catch (error) {
        if (process.platform !== "win32" || error.code !== "EBADF")
            throw error;
        await copyFile(temporaryFile, file);
        await unlink(temporaryFile).catch(() => undefined);
    }
}
function mutateQueryHistory(update) {
    const operation = queryHistoryMutationQueue.then(async () => {
        const next = update(await readQueryHistorySnapshot());
        await writeQueryHistorySnapshot(next);
        return next;
    });
    queryHistoryMutationQueue = operation.then(() => undefined, () => undefined);
    return operation;
}
let schemaIndexWrites = Promise.resolve();
function mutateAiSchemaIndex(mutate) {
    const pending = schemaIndexWrites.then(async () => mutate(await readAiSchemaIndex()));
    schemaIndexWrites = pending.then(() => undefined, () => undefined);
    return pending;
}
async function clearAiSchemaIndex(connectionId) {
    await mutateAiSchemaIndex(async (snapshot) => {
        const entries = snapshot.entries.filter((entry) => !entry.scope.startsWith(connectionId + "\0"));
        if (entries.length !== snapshot.entries.length)
            await writeAiSchemaIndex({ version: 1, entries });
    });
}
function publicAiSettings(settings) {
    return {
        enabled: settings.enabled,
        chatModels: settings.chatModels.map(({ apiKey, ...model }) => ({ ...model, apiKeySet: Boolean(apiKey) })),
        defaultChatModelId: settings.defaultChatModelId,
        embedding: settings.embedding ? (({ apiKey, ...model }) => ({ ...model, apiKeySet: Boolean(apiKey) }))(settings.embedding) : undefined,
        rerank: settings.rerank ? (({ apiKey, ...model }) => ({ ...model, apiKeySet: Boolean(apiKey) }))(settings.rerank) : undefined,
    };
}
function validateAiBaseUrl(value) {
    if (typeof value !== "string" || value.length > 2_000)
        throw new Error("Base URL 不能为空且不能超过 2,000 个字符。");
    let url;
    try {
        url = new URL(value.trim());
    }
    catch {
        throw new Error("请输入有效的 Base URL。");
    }
    if (!["https:", "http:"].includes(url.protocol) || !url.hostname || url.username || url.password || url.search || url.hash) {
        throw new Error("Base URL 只能使用无凭据、无查询参数的 HTTP(S) 地址。");
    }
    return url.toString().replace(/\/+$/, "");
}
function validateAiModelSettings(input, current) {
    if (!input || typeof input !== "object")
        throw new Error("AI 模型配置格式无效。");
    const raw = input;
    if (!Array.isArray(raw.chatModels) || raw.chatModels.length > 10)
        throw new Error("最多可配置 10 个 Chat 模型。");
    const oldModels = new Map(current.chatModels.map((model) => [model.id, model]));
    const chatModels = raw.chatModels.map((item) => {
        if (!item || typeof item !== "object")
            throw new Error("Chat 模型配置无效。");
        const model = item;
        const id = typeof model.id === "string" ? model.id.trim() : "";
        const name = typeof model.name === "string" ? model.name.trim() : "";
        const modelId = typeof model.model === "string" ? model.model.trim() : "";
        if (!/^[A-Za-z0-9_-]{1,80}$/.test(id) || !name || name.length > 100 || !modelId || modelId.length > 200)
            throw new Error("Chat 模型名称或 Model ID 无效。");
        const apiKey = typeof model.apiKey === "string" && model.apiKey.trim()
            ? model.apiKey.trim()
            : oldModels.get(id)?.apiKey ?? "";
        if (apiKey.length > 4_096)
            throw new Error("API Key 长度超过限制。");
        const timeoutMs = Number(model.timeoutMs ?? 60_000);
        const maxOutputTokens = Number(model.maxOutputTokens ?? 2_048);
        const temperature = Number(model.temperature ?? 0.2);
        if (!Number.isInteger(timeoutMs) || timeoutMs < 1_000 || timeoutMs > 300_000)
            throw new Error("模型超时需在 1 秒至 5 分钟之间。");
        if (!Number.isInteger(maxOutputTokens) || maxOutputTokens < 64 || maxOutputTokens > 16_384)
            throw new Error("最大输出 Token 数需在 64 至 16,384 之间。");
        if (!Number.isFinite(temperature) || temperature < 0 || temperature > 2)
            throw new Error("Temperature 需在 0 至 2 之间。");
        return {
            id, name, provider: "openai-compatible", baseURL: validateAiBaseUrl(model.baseURL),
            model: modelId, apiKey, timeoutMs, maxOutputTokens, temperature,
            streaming: model.streaming === true, enabled: model.enabled === true,
        };
    });
    if (new Set(chatModels.map((model) => model.id)).size !== chatModels.length)
        throw new Error("Chat 模型 ID 不能重复。");
    const defaultChatModelId = typeof raw.defaultChatModelId === "string" && chatModels.some((model) => model.id === raw.defaultChatModelId && model.enabled)
        ? raw.defaultChatModelId : chatModels.find((model) => model.enabled)?.id;
    const mergeOptional = (candidate, previous, kind) => {
        if (!candidate || typeof candidate !== "object")
            return undefined;
        const item = candidate;
        const baseURL = validateAiBaseUrl(item.baseURL);
        const model = typeof item.model === "string" ? item.model.trim() : "";
        if (!model || model.length > 200)
            throw new Error(kind + " Model ID 无效。");
        const apiKey = typeof item.apiKey === "string" && item.apiKey.trim() ? item.apiKey.trim() : previous?.apiKey ?? "";
        if (apiKey.length > 4_096)
            throw new Error("API Key 长度超过限制。");
        const timeoutMs = Number(item.timeoutMs ?? 60_000);
        if (!Number.isInteger(timeoutMs) || timeoutMs < 1_000 || timeoutMs > 300_000)
            throw new Error("模型超时需在 1 秒至 5 分钟之间。");
        const common = { baseURL, model, apiKey, timeoutMs, enabled: item.enabled === true };
        if (kind === "embedding") {
            const dimensions = item.dimensions === undefined || item.dimensions === null || item.dimensions === "" ? undefined : Number(item.dimensions);
            const batchSize = Number(item.batchSize ?? 10);
            if (dimensions !== undefined && (!Number.isInteger(dimensions) || dimensions < 1 || dimensions > 8_192))
                throw new Error("Embedding 维度无效。");
            if (!Number.isInteger(batchSize) || batchSize < 1 || batchSize > 10)
                throw new Error("Embedding 批次大小需为 1 到 10。");
            const provider = item.provider === "dashscope" ? "dashscope" : "openai-compatible";
            return { ...common, provider, dimensions, batchSize };
        }
        return { ...common, provider: "dashscope" };
    };
    return {
        enabled: raw.enabled === true && Boolean(defaultChatModelId),
        chatModels,
        defaultChatModelId,
        embedding: mergeOptional(raw.embedding, current.embedding, "embedding"),
        rerank: mergeOptional(raw.rerank, current.rerank, "rerank"),
    };
}
function publicConnection(connection) {
    const { password, uri, ssh, ...metadata } = connection;
    return {
        ...metadata,
        ...(connection.engine === "mongodb" ? { endpoint: mongoEndpoint(uri), database: connection.database ?? mongoDatabaseFromUri(uri) } : {}),
        hasPassword: password.length > 0,
        hasUri: Boolean(uri),
        ...(ssh ? { ssh: {
                host: ssh.host,
                port: ssh.port,
                username: ssh.username,
                authentication: ssh.authentication,
                hostFingerprint: ssh.hostFingerprint,
                hasCredentials: Boolean(ssh.password || ssh.privateKey),
                hasPassphrase: Boolean(ssh.passphrase),
            } } : {}),
    };
}
function mongoEndpoint(uri) {
    if (!uri)
        return "MongoDB URI";
    try {
        const parsed = parseMongoUri(uri);
        return `${parsed.protocol}//${parsed.hostList}${parsed.database ? `/${encodeURIComponent(parsed.database)}` : ""}`;
    }
    catch {
        return "MongoDB URI";
    }
}
function mongoDatabaseFromUri(uri) {
    if (!uri)
        return undefined;
    try {
        return parseMongoUri(uri).database;
    }
    catch {
        return undefined;
    }
}
const databaseScopes = new Map<string, { profileId: string; engine: string; database: string }>();

async function connectionFor(id) {
    const scope = databaseScopes.get(id);
    const profileId = scope?.profileId ?? id;
    const saved = (await readConnections()).find((candidate) => candidate.id === profileId);
    if (scope && saved?.engine !== scope.engine)
        throw new Error("原连接已更改，请重新打开数据库。");
    const connection = saved && scope ? { ...saved, database: scope.database } : saved;
    if (!connection)
        throw new Error("连接不存在或已被删除。");
    if (!connection.ssh)
        return connection;
    if (connection.engine === "sqlite" || connection.engine === "mongodb") {
        throw new Error("当前版本的 SSH 隧道仅支持单主机关系型数据库连接。");
    }
    const endpoint = await sshTunnelManager.endpointFor(connection.id, connection.ssh, {
        host: connection.host ?? "127.0.0.1",
        port: connection.port ?? defaultPortForEngine(connection.engine),
    });
    return { ...connection, host: endpoint.host, port: endpoint.port };
}
function defaultPortForEngine(engine) {
    switch (engine) {
        case "postgres":
        case "opengauss": return 5432;
        case "kingbase": return 54321;
        case "mysql":
        case "mariadb": return 3306;
        case "doris":
        case "starrocks": return 9030;
        case "greenplum": return 5432;
        case "oceanbase": return 2881;
        case "qdrant": return 6333;
        case "milvus": return 19530;
        case "neo4j": return 7474;
        case "tdengine": return 6041;
        case "tidb": return 4000;
        case "clickhouse": return 8123;
        case "trino": return 8080;
        case "elasticsearch": return 9200;
        case "redis": return 6379;
        case "sqlserver": return 1433;
        case "oracle": return 1521;
        default: throw new Error("该数据库类型没有可转发的 TCP 端口。");
    }
}
function storedSshConfig(draft, previous, engine) {
    if (!draft?.enabled)
        return undefined;
    if (engine === "sqlite" || engine === "mongodb") {
        throw new Error("SSH 隧道暂不支持 SQLite 或 MongoDB 连接。");
    }
    const old = previous?.engine === engine ? previous.ssh : undefined;
    const authentication = draft.authentication ?? old?.authentication ?? "password";
    const reuse = old?.authentication === authentication ? old : undefined;
    return validateSshTunnelConfig({
        host: draft.host ?? "",
        port: draft.port ?? 22,
        username: draft.username ?? "",
        authentication,
        hostFingerprint: draft.hostFingerprint ?? "",
        password: draft.password || reuse?.password,
        privateKey: draft.privateKey || reuse?.privateKey,
        passphrase: draft.passphrase || reuse?.passphrase,
    });
}
// Keep synchronous SQLite work off the IPC loop. Only interactive reads
// use a worker. Writes stay on the transaction-aware execution path.
function sqlitePreview(path, sql, parameters, signal, deferLargeCells) {
    return new Promise((resolve, reject) => {
        signal.throwIfAborted();
        const worker = new Worker(process.argv[1], {
            workerData: { kind: "sqlite-preview", path, sql, parameters, deferLargeCells },
        });
        const abort = () => worker.postMessage("abort");
        signal.addEventListener("abort", abort, { once: true });
        worker.once("error", reject);
        worker.once("message", ({result, error}) => {
            if (signal.aborted) reject(new Error("SQL query was cancelled."));
            else if (error) reject(new Error(error));
            else resolve(result);
        });
        worker.once("exit", code => {
            signal.removeEventListener("abort", abort);
            reject(new Error("SQLite worker exited before returning a result (" + code + ")"));
        });
    });
}

function createDm8CoreAdapter(connection) {
    if (!dm8Request) {
        throw new Error("当前宿主环境不支持达梦 DM8 原生桥接（dmdpi.dll）。");
    }
    const profile = {
        id: connection.id,
        name: connection.name,
        host: connection.host ?? "127.0.0.1",
        port: connection.port ?? 5236,
        database: connection.database || "DAMENG",
        user: connection.user || "SYSDBA",
        password: connection.password ?? "",
        serviceName: connection.serviceName || "DMSERVER",
    };
    const call = (op, extra = {}) => dm8Request({ op, profile, ...extra });
    return {
        testConnection: () => call("test"),
        listDatabases: () => call("databases"),
        listSchemas: () => call("schemas"),
        listTables: async (schema, options) => {
            const raw = await call("tables", { schema, limit: options?.limit ?? 500 });
            return Array.isArray(raw) ? raw.map((t) => ({
                schema: t.schema ?? schema,
                name: t.name,
                type: t.tableType ?? t.type ?? "table",
                estimatedRows: t.estimatedRows ?? undefined,
                geometryColumns: Array.isArray(t.geometryColumns) ? t.geometryColumns : [],
            })) : [];
        },
        listColumns: async (schema, table) => {
            const raw = await call("columns", { schema, table });
            return Array.isArray(raw) ? raw.map((c) => ({
                name: c.name,
                dataType: c.dataType ?? "VARCHAR",
                nullable: c.nullable !== false,
                isPrimaryKey: Boolean(c.primaryKey ?? c.isPrimaryKey),
                defaultValue: c.defaultValue ?? null,
            })) : [];
        },
        listFunctions: async () => [],
        listIndexes: async () => [],
        listForeignKeys: async () => [],
        listPartitions: async () => [],
        query: async (sql) => {
            const raw = await call("query", { sql });
            const res = raw && typeof raw === "object" ? raw : {};
            const rows = Array.isArray(res.rows) ? res.rows : [];
            const columns = Array.isArray(res.columns) ? res.columns : [];
            const preview = res.preview && res.preview.hasMore
                ? {
                    truncated: true,
                    returnedRows: rows.length,
                    totalRows: rows.length + (res.preview.omittedRows ?? 0),
                    reason: `Web 版预览已截断至 ${rows.length} 行（省略 ${res.preview.omittedRows ?? 0} 行），大结果集请使用「执行并导出」。`,
                }
                : undefined;
            return {
                columns,
                rows,
                rowCount: typeof res.rowCount === "number" ? res.rowCount : rows.length,
                durationMs: typeof res.durationMs === "number" ? res.durationMs : 0,
                command: typeof res.command === "string" ? res.command : "SELECT",
                ...(preview ? { preview } : {}),
            };
        },
    };
}

const SUPPORTED_SPATIAL_EDIT_ENGINES = new Set([
    "postgres",
    "kingbase",
    "opengauss",
    "sqlite",
    "mysql",
    "mariadb",
    "sqlserver",
    "oracle",
]);
function assertSupportedSpatialEngine(engine) {
    if (!engine || !SUPPORTED_SPATIAL_EDIT_ENGINES.has(engine)) {
        throw new Error(`数据库引擎 '${engine ?? "unknown"}' 不支持空间图层编辑（仅支持 PostgreSQL/PostGIS/Kingbase/openGauss、SQLite/SpatiaLite/GeoPackage、MySQL/MariaDB、SQL Server、Oracle）。`);
    }
}

function coreFor(connection) {
    if (connection.engine === "dm8") {
        return createDm8CoreAdapter(connection);
    }
    if (connection.engine === "sqlite") {
        const config = { path: connection.path ?? "" };
        return CoreService.fromSqliteConfig(config);
    }
    if (connection.engine === "duckdb") {
        return CoreService.fromDuckDbConfig({ path: connection.path ?? ":memory:" });
    }
    if (connection.engine === "redis") {
        return CoreService.fromRedisConfig({
            host: connection.host ?? "127.0.0.1",
            port: connection.port ?? 6379,
            password: connection.password,
            database: connection.database ? Number(connection.database) || 0 : 0,
            tls: connection.tlsMode === "require" || connection.tlsMode === "verify-ca" || connection.tlsMode === "verify-full" || Boolean(connection.ssl),
        });
    }
    if (connection.engine === "greenplum") {
        return CoreService.fromPostgresConfig(postgresConfigFor(connection), "greenplum");
    }
    if (connection.engine === "qdrant" || connection.engine === "milvus") {
        return CoreService.fromVectorConfig({
            engine: connection.engine, host: connection.host ?? "127.0.0.1",
            port: connection.port, user: connection.user, password: connection.password, database: connection.database,
            ssl: ["require", "verify-ca", "verify-full"].includes(connection.tlsMode) || Boolean(connection.ssl),
        });
    }
    if (connection.engine === "neo4j") {
        return CoreService.fromNeo4jConfig({
            host: connection.host ?? "127.0.0.1",
            port: connection.port ?? 7474,
            user: connection.user ?? "neo4j",
            password: connection.password,
            database: connection.database || "neo4j",
            ssl: connection.tlsMode === "require" || connection.tlsMode === "verify-ca" || connection.tlsMode === "verify-full" || Boolean(connection.ssl),
        });
    }
    if (connection.engine === "tdengine") {
        return CoreService.fromTdengineConfig({
            host: connection.host ?? "127.0.0.1",
            port: connection.port ?? 6041,
            user: connection.user ?? "root",
            password: connection.password,
            database: connection.database,
            ssl: connection.tlsMode === "require" || connection.tlsMode === "verify-ca" || connection.tlsMode === "verify-full" || Boolean(connection.ssl),
        });
    }
    if (connection.engine === "clickhouse") {
        return CoreService.fromClickHouseConfig({
            host: connection.host ?? "127.0.0.1",
            port: connection.port ?? 8123,
            user: connection.user ?? "default",
            password: connection.password,
            database: connection.database ?? "default",
            ssl: connection.tlsMode === "require" || connection.tlsMode === "verify-ca" || connection.tlsMode === "verify-full" || Boolean(connection.ssl),
        });
    }
    if (connection.engine === "trino") {
        return CoreService.fromTrinoConfig({
            host: connection.host ?? "127.0.0.1",
            port: connection.port ?? 8080,
            user: connection.user ?? "trino",
            catalog: connection.serviceName || "tpch",
            schema: connection.database || "tiny",
            ssl: connection.tlsMode === "require" || connection.tlsMode === "verify-ca" || connection.tlsMode === "verify-full" || Boolean(connection.ssl),
        });
    }
    if (connection.engine === "elasticsearch") {
        return CoreService.fromElasticsearchConfig({
            host: connection.host ?? "127.0.0.1",
            port: connection.port ?? 9200,
            user: connection.user,
            password: connection.password,
            defaultIndex: connection.database || undefined,
            ssl: connection.tlsMode === "require" || connection.tlsMode === "verify-ca" || connection.tlsMode === "verify-full" || Boolean(connection.ssl),
        });
    }
    if (connection.engine === "mysql" || connection.engine === "mariadb" || connection.engine === "doris" || connection.engine === "starrocks" || connection.engine === "oceanbase" || connection.engine === "tidb") {
        const defaultPort = connection.engine === "doris" || connection.engine === "starrocks"
            ? 9030
            : connection.engine === "tidb" ? 4000 : connection.engine === "oceanbase" ? 2881 : 3306;
        const config = {
            host: connection.host ?? "127.0.0.1",
            port: connection.port ?? defaultPort,
            user: connection.user ?? "",
            password: connection.password,
            database: connection.database,
            connectTimeout: 8_000,
            tlsMode: connection.tlsMode ?? (connection.ssl ? "require" : "disable"),
            tlsCaCertificates: connection.tlsCaCertificates,
        };
        if (connection.engine === "oceanbase") return CoreService.fromOceanBaseConfig(config);
        return connection.engine === "mariadb"
            ? CoreService.fromMariaDbConfig(config)
            : CoreService.fromMySqlConfig(config);
    }
    if (connection.engine === "sqlserver") {
        const config = {
            server: connection.host ?? "127.0.0.1",
            port: connection.port ?? 1433,
            user: connection.user,
            password: connection.password,
            database: connection.database,
            encrypt: connection.encrypt,
            trustServerCertificate: connection.trustServerCertificate,
            connectionTimeout: 8_000,
            requestTimeout: 30_000,
        };
        return CoreService.fromSqlServerConfig(config);
    }
    if (connection.engine === "oracle") {
        const config = {
            user: connection.user ?? "",
            password: connection.password,
            connectString: `//${connection.host ?? "127.0.0.1"}:${connection.port ?? 1521}/${connection.database ?? ""}`,
            connectTimeout: 8,
            callTimeout: 30_000,
            tlsMode: connection.tlsMode ?? (connection.ssl ? "require" : "disable"),
            tlsCaCertificates: connection.tlsCaCertificates,
        };
        return CoreService.fromOracleConfig(config);
    }
    if (connection.engine === "postgres" || connection.engine === "kingbase" || connection.engine === "opengauss") {
        return CoreService.fromPostgresConfig(postgresConfigFor(connection));
    }
    throw new Error(`桌面端暂不支持 ${connection.engine} 连接。`);
}
function postgresConfigFor(connection) {
    return {
        host: connection.host,
        port: connection.port,
        database: connection.database,
        user: connection.user,
        password: connection.password,
        // `tlsMode` supersedes the boolean `ssl` flag. Profiles saved before
        // the TLS mode existed only carry `ssl`, so they keep working:
        // `ssl: true` maps to `require`, which tolerates a self-signed
        // server certificate (the case a managed Citus deployment presents).
        tlsMode: connection.tlsMode ?? (connection.ssl ? "require" : undefined),
        tlsCaCertificates: connection.tlsCaCertificates,
        connectionTimeoutMillis: 8_000,
    };
}
// Metadata requests are read-only. Reuse their short-lived PostgreSQL pools
// across database/schema/tree requests without sharing sessions with user SQL.
const postgresCatalogs = new Map<string, PostgresAdapter>();
function catalogFor(connection) {
    if (connection.engine !== "postgres") return coreFor(connection);
    const config = postgresConfigFor(connection);
    const key = createHash("sha256").update(JSON.stringify([connection.id, config])).digest("hex");
    const adapter = postgresCatalogs.get(key) ?? new PostgresAdapter({ ...config, max: 2, allowExitOnIdle: true });
    postgresCatalogs.delete(key);
    postgresCatalogs.set(key, adapter);
    if (postgresCatalogs.size > 8) {
        const [oldestKey, oldestAdapter] = postgresCatalogs.entries().next().value;
        postgresCatalogs.delete(oldestKey);
        void oldestAdapter.close().catch(() => undefined);
    }
    return adapter;
}
function mongoFor(connection) {
    if (connection.engine !== "mongodb")
        throw new Error("请选择 MongoDB 连接以执行文档操作。");
    return MongoDocumentService.fromConfig({
        uri: connection.uri ?? "",
        database: connection.database,
        connectTimeoutMS: 8_000,
    });
}
const gisAgentSessions = new GisAgentSessionManager({
    dataDirectory,
    env: process.env,
    resolveConnection: async (connectionId) => {
        const connection = await connectionFor(connectionId);
        if (connection.engine !== "postgres") {
            throw new Error("GIS Agent 数据库工具当前仅支持 PostgreSQL/PostGIS 连接。");
        }
        return {
            host: connection.host,
            port: connection.port,
            database: connection.database,
            user: connection.user,
            password: connection.password,
            ssl: connection.trustServerCertificate ? { rejectUnauthorized: false } : (connection.ssl ? true : undefined),
        };
    },
    modelConfigProvider: async (modelId) => {
        const settings = await readAiModelSettings();
        if (!settings.enabled)
            return undefined;
        const selectedId = typeof modelId === "string" && modelId ? modelId : settings.defaultChatModelId;
        const model = settings.chatModels.find((candidate) => candidate.id === selectedId && candidate.enabled)
            ?? settings.chatModels.find((candidate) => candidate.id === settings.defaultChatModelId && candidate.enabled);
        return model ? { ...model, provider: "openai-compatible", enabled: true } : undefined;
    },
    createPostgisExecutor: async (connection) => {
        const ssl = connection.ssl;
        const tlsMode = ssl && typeof ssl === "object"
            ? (ssl.rejectUnauthorized === false ? "require" : "verify-full")
            : (ssl ? "verify-full" : undefined);
        const config = connection.connectionString
            ? { connectionString: connection.connectionString }
            : {
                host: connection.host ?? "localhost",
                port: connection.port ?? 5432,
                database: connection.database,
                user: connection.user,
                password: connection.password,
            };
        const adapter = new PostgresAdapter({
            ...config,
            connectionTimeoutMillis: 5000,
            ...(tlsMode ? { tlsMode } : {}),
        });
        return {
            query: async (sql, options = {}) => {
                const result = await adapter.query(sql, [], { signal: options.signal });
                return { columns: result.columns, rows: result.rows, rowCount: result.rowCount };
            },
            close: async () => {
                await adapter.close();
            },
        };
    },
    databaseTransfer: {
        importToDatabase: async (input) => {
            const connection = await connectionFor(input.connectionId);
            const core = coreFor(connection);
            const opOptions = {
                signal: input.signal,
                onProgress: input.onProgress,
            };
            const common = {
                mode: input.mode,
                sourceLayer: input.sourceLayer,
                sourceEncoding: input.sourceEncoding,
                acceptGarbledText: input.acceptGarbledText,
                targetCrs: input.targetCrs,
                replaceIncompleteUtf8Tails: input.replaceIncompleteUtf8Tails,
                fieldMappings: input.fieldMappings,
                makeValid: input.makeValid,
                createSpatialIndex: input.createSpatialIndex,
            };
            if (connection.engine === "sqlite") {
                const report = await core.importGisToSqlite(input.sourceFile, input.tableName, common, opOptions);
                return {
                    engine: "sqlite",
                    table: input.tableName,
                    status: report.status,
                    featureCount: report.featureCount,
                    successfulFeatures: report.successfulFeatures,
                    failedFeatures: report.failedFeatures,
                    warnings: report.warnings,
                };
            }
            if (connection.engine === "mysql" || connection.engine === "mariadb") {
                const targetDb = input.schema || connection.database || "";
                if (!targetDb) throw new Error("MySQL/MariaDB 导入需要指定目标数据库（schema）。");
                const report = await core.importGisToMysqlFamily(input.sourceFile, input.tableName, targetDb, common, opOptions);
                return {
                    engine: connection.engine,
                    table: `${targetDb}.${input.tableName}`,
                    status: report.status,
                    featureCount: report.featureCount,
                    successfulFeatures: report.successfulFeatures,
                    failedFeatures: report.failedFeatures,
                    warnings: report.warnings,
                };
            }
            if (connection.engine === "sqlserver") {
                const targetSchema = input.schema || "dbo";
                const report = await core.importGisToSqlServer(input.sourceFile, input.tableName, targetSchema, common, opOptions);
                return {
                    engine: "sqlserver",
                    table: `${targetSchema}.${input.tableName}`,
                    status: report.status,
                    featureCount: report.featureCount,
                    successfulFeatures: report.successfulFeatures,
                    failedFeatures: report.failedFeatures,
                    warnings: report.warnings,
                };
            }
            if (connection.engine === "oracle") {
                const targetSchema = input.schema || connection.user || "";
                if (!targetSchema) throw new Error("Oracle 导入需要指定目标 Schema。");
                const report = await core.importGisToOracle(input.sourceFile, input.tableName, targetSchema, common, opOptions);
                return {
                    engine: "oracle",
                    table: `${targetSchema}.${input.tableName}`,
                    status: report.status,
                    featureCount: report.featureCount,
                    successfulFeatures: report.successfulFeatures,
                    failedFeatures: report.failedFeatures,
                    warnings: report.warnings,
                };
            }
            if (connection.engine === "postgres") {
                const targetSchema = input.schema || "public";
                const report = await core.importGisToPostgres(input.sourceFile, `${targetSchema}.${input.tableName}`, common, opOptions);
                return {
                    engine: "postgres",
                    table: `${targetSchema}.${input.tableName}`,
                    status: report.status,
                    featureCount: report.featureCount,
                    successfulFeatures: report.successfulFeatures,
                    failedFeatures: report.failedFeatures,
                    warnings: report.warnings,
                };
            }
            throw new Error(`GIS Agent 暂不支持导入到 ${connection.engine} 数据库。`);
        },
        exportFromDatabase: async (input) => {
            const connection = await connectionFor(input.connectionId);
            const core = coreFor(connection);
            const opOptions = {
                signal: input.signal,
                onProgress: input.onProgress,
            };
            const exportOptions = {
                targetCrs: input.targetCrs,
                targetLayerName: input.targetLayerName,
                fieldMappings: input.fieldMappings,
            };
            let info;
            if (connection.engine === "sqlite") {
                info = await core.exportGisFromSqlite(input.table, input.outputPath, exportOptions, opOptions);
            }
            else if (connection.engine === "mysql" || connection.engine === "mariadb") {
                const sourceDb = input.schema || connection.database || "";
                if (!sourceDb) throw new Error("MySQL/MariaDB 导出需要指定源数据库（schema）。");
                info = await core.exportGisFromMysqlFamily(input.table, sourceDb, input.outputPath, exportOptions, opOptions);
            }
            else if (connection.engine === "sqlserver") {
                const sourceSchema = input.schema || "dbo";
                info = await core.exportGisFromSqlServer(input.table, sourceSchema, input.outputPath, exportOptions, opOptions);
            }
            else if (connection.engine === "oracle") {
                const sourceSchema = input.schema || connection.user || "";
                if (!sourceSchema) throw new Error("Oracle 导出需要指定源 Schema。");
                info = await core.exportGisFromOracle(input.table, sourceSchema, input.outputPath, exportOptions, opOptions);
            }
            else if (connection.engine === "postgres") {
                const sourceSchema = input.schema || "public";
                info = await core.exportGisFromPostgres(`${sourceSchema}.${input.table}`, input.outputPath, exportOptions, opOptions);
            }
            else {
                throw new Error(`GIS Agent 暂不支持从 ${connection.engine} 数据库导出。`);
            }
            return {
                engine: connection.engine,
                outputPath: input.outputPath,
                featureCount: info.operationReport?.successfulFeatures ?? info.layers[0]?.featureCount ?? null,
                crs: info.layers[0]?.crs ?? null,
                warnings: info.operationReport?.warnings ?? [],
            };
        },
    },
    onEvent: (sessionId, event) => {
        if (emitEvent)
            emitEvent("gis-agent:event", { sessionId, event });
    },
});
function registerHandlers() {
    ipcMain.on("ai:cancel", (event, requestId) => {
        handleAiCancellationRequest(activeAiOperations, requestId, event.sender.id);
    });
    ipcMain.on("gis:cancel", (event, operationId) => {
        if (typeof operationId !== "string")
            return;
        activeGisOperations.cancel(operationId, event.sender.id);
    });
    ipcMain.handle("gis-agent:runtime", async () => gisAgentSessions.runtimeInfo());
    ipcMain.handle("gis-agent:session:create", async (_event, input = {}) => gisAgentSessions.createSession(input ?? {}));
    ipcMain.handle("gis-agent:session:add-files", async (_event, sessionId, files) => gisAgentSessions.addInputFiles(sessionId, files ?? []));
    ipcMain.handle("gis-agent:session:add-geojson", async (_event, sessionId, input = {}) => gisAgentSessions.addGeoJson(sessionId, input ?? {}));
    ipcMain.handle("gis-agent:session:add-postgis-table", async (_event, sessionId, input = {}) => gisAgentSessions.addPostgisTable(sessionId, input ?? {}));
    ipcMain.handle("gis-agent:session:authorize-connection", async (_event, sessionId, input = {}) => gisAgentSessions.authorizeConnection(sessionId, input ?? {}));
    ipcMain.handle("gis-agent:session:revoke-connection", async (_event, sessionId, connectionId) => gisAgentSessions.revokeConnection(sessionId, connectionId));
    ipcMain.handle("gis-agent:session:preview-layer", async (_event, sessionId, handleId, options = {}) => gisAgentSessions.previewLayer(sessionId, handleId, options ?? {}));
    ipcMain.handle("gis-agent:session:export-layer", async (_event, sessionId, handleId) => {
        const descriptor = gisAgentSessions.describeLayer(sessionId, handleId);
        const result = await dialog.showSaveDialog({
            defaultPath: dialogDefaultPath(descriptor.displayName),
            filters: descriptor.kind === "raster"
                ? [
                    { name: "GeoTIFF / 栅格文件", extensions: ["tif", "tiff", "img", "vrt"] },
                    { name: "所有文件", extensions: ["*"] },
                ]
                : [
                    { name: "GeoPackage（保留字段与几何）", extensions: ["gpkg"] },
                    { name: "GeoJSON", extensions: ["geojson"] },
                    { name: "Shapefile", extensions: ["shp"] },
                    { name: "所有文件", extensions: ["*"] },
                ],
        });
        if (result.canceled || !result.filePath)
            return null;
        await rememberDialogSelection(result.filePath);
        return gisAgentSessions.exportLayer(sessionId, handleId, result.filePath);
    });
    ipcMain.handle("gis-agent:session:get", async (_event, sessionId) => gisAgentSessions.getSession(sessionId));
    ipcMain.handle("gis-agent:session:close", async (_event, sessionId) => gisAgentSessions.closeSession(sessionId));
    ipcMain.handle("gis-agent:run:start", async (_event, input = {}) => gisAgentSessions.startRun(input ?? {}));
    ipcMain.handle("gis-agent:run:resolve-checkpoint", async (_event, runId, checkpointId, decision) => {
        await gisAgentSessions.resolveCheckpoint(runId, checkpointId, decision);
        return true;
    });
    ipcMain.handle("gis-agent:run:pause", async (_event, runId) => {
        await gisAgentSessions.pauseRun(runId);
        return true;
    });
    ipcMain.handle("gis-agent:run:steer", async (_event, runId, guidance) => {
        await gisAgentSessions.steerRun(runId, guidance);
        return true;
    });
    ipcMain.handle("gis-agent:run:abort", async (_event, runId, reason) => {
        await gisAgentSessions.abortRun(runId, reason);
        return true;
    });
    ipcMain.handle("gis-agent:run:events", async (_event, runId) => gisAgentSessions.getRunEvents(runId));
    ipcMain.handle("gis-agent:run:snapshot", async (_event, runId) => gisAgentSessions.getRunSnapshot(runId));
    ipcMain.handle("gis-agent:run:export-log", async (_event, runId, format) => gisAgentSessions.exportRunLog(runId, format === "log" ? "log" : "json"));
    ipcMain.handle("gis-agent:template:save", async (_event, runId, input = {}) => gisAgentSessions.saveRunTemplate(runId, input ?? {}));
    ipcMain.handle("gis-agent:template:list", async () => gisAgentSessions.listTemplates());
    ipcMain.handle("gis-agent:template:get", async (_event, templateId) => gisAgentSessions.getTemplate(templateId));
    ipcMain.handle("gis-agent:template:delete", async (_event, templateId) => gisAgentSessions.deleteTemplate(templateId));
    ipcMain.handle("gis-agent:template:run", async (_event, input = {}) => gisAgentSessions.startTemplateRun(input ?? {}));
    ipcMain.handle("database:query:cancel", async (event, operationId) => {
        if (typeof operationId !== "string")
            return false;
        return activeDatabaseQueries.cancel(operationId, event.sender.id);
    });
    ipcMain.handle("ai:settings:get", async () => publicAiSettings(await readAiModelSettings()));
    ipcMain.handle("ai:settings:save", async (_event, input) => {
        const current = await readAiModelSettings();
        const next = validateAiModelSettings(input, current);
        await writeAiModelSettings(next);
        return publicAiSettings(next);
    });
    ipcMain.handle("ai:model:test", async (_event, kind, profileInput) => {
        if (!profileInput || typeof profileInput !== "object")
            throw new Error("模型配置格式无效。");
        const input = profileInput;
        const settings = await readAiModelSettings();
        const id = typeof input.id === "string" ? input.id : "";
        const providedKey = typeof input.apiKey === "string" ? input.apiKey.trim() : "";
        const signal = new AbortController().signal;
        if (kind === "chat") {
            const saved = settings.chatModels.find((model) => model.id === id);
            const model = {
                id, name: String(input.name ?? "Chat model"), provider: "openai-compatible",
                baseURL: validateAiBaseUrl(input.baseURL), model: String(input.model ?? ""),
                apiKey: providedKey || saved?.apiKey || "",
                timeoutMs: Number(input.timeoutMs ?? saved?.timeoutMs ?? 60_000),
                maxOutputTokens: Number(input.maxOutputTokens ?? saved?.maxOutputTokens ?? 2_048),
                temperature: Number(input.temperature ?? saved?.temperature ?? 0.2),
                streaming: input.streaming === true,
                enabled: true,
            };
            await testChatModel(model, signal);
            return { ok: true, message: "模型连接和最小文本响应检查通过。" };
        }
        if (kind === "embedding") {
            const saved = settings.embedding;
            const model = {
                provider: input.provider === "dashscope" ? "dashscope" : "openai-compatible", baseURL: validateAiBaseUrl(input.baseURL),
                model: String(input.model ?? ""), apiKey: providedKey || saved?.apiKey || "",
                dimensions: input.dimensions === undefined || input.dimensions === "" ? undefined : Number(input.dimensions),
                batchSize: Number(input.batchSize ?? 10), timeoutMs: Number(input.timeoutMs ?? saved?.timeoutMs ?? 60_000), enabled: true,
            };
            const dimensions = await testEmbeddingModel(model, signal);
            return { ok: true, dimensions, message: "Embedding 响应有效，向量维度 " + dimensions + "。" };
        }
        if (kind === "rerank") {
            const saved = settings.rerank;
            const model = {
                provider: "dashscope", baseURL: validateAiBaseUrl(input.baseURL),
                model: String(input.model ?? ""), apiKey: providedKey || saved?.apiKey || "",
                timeoutMs: Number(input.timeoutMs ?? saved?.timeoutMs ?? 60_000), enabled: true,
            };
            await testRerankModel(model, signal);
            return { ok: true, message: "Rerank 响应格式和排序检查通过。" };
        }
        throw new Error("不支持的模型类型。");
    });
    ipcMain.handle("ai:schema-index:build", async (event, payload) => {
        if (!payload || typeof payload !== "object")
            throw new Error("Schema 索引请求格式无效。");
        const input = payload;
        const requestId = typeof input.requestId === "string" ? input.requestId.trim() : "";
        const connectionId = typeof input.connectionId === "string" ? input.connectionId.trim() : "";
        const schema = typeof input.schema === "string" ? input.schema.trim() : "";
        const selectedKeys = Array.isArray(input.selectedTables)
            ? input.selectedTables.filter((value) => typeof value === "string" && value.length <= 400).slice(0, 100)
            : [];
        if (!/^[A-Za-z0-9_-]{1,100}$/.test(requestId))
            throw new Error("AI 请求标识无效。");
        if (!connectionId || !schema || !selectedKeys.length || new Set(selectedKeys).size !== selectedKeys.length) {
            throw new Error("请选择当前 Schema 中至少一张表来建立索引。");
        }
        const operation = registerAiOperation(activeAiOperations, requestId, event.sender.id, connectionId);
        const onSenderDestroyed = () => operation.controller.abort();
        event.sender.once("destroyed", onSenderDestroyed);
        try {
            const settings = await readAiModelSettings();
            throwIfAiOperationCancelled(operation);
            const embedding = settings.embedding;
            if (!embedding?.enabled || !embedding.apiKey)
                throw new Error("请先在设置中启用并配置 Embedding 模型。");
            const connection = await connectionFor(connectionId);
            throwIfAiOperationCancelled(operation);
            if (connection.engine === "mongodb")
                throw new Error("MongoDB 结构索引当前不支持。");
            const core = coreFor(connection);
            const [availableSchemas, availableTables] = await Promise.all([core.listSchemas(), core.listTables(schema)]);
            throwIfAiOperationCancelled(operation);
            if (!availableSchemas.includes(schema))
                throw new Error("请求的 Schema 不属于当前连接。");
            // Exact lookups: the catalog listing is bounded, so a selected table
            // that sorts past the ceiling would otherwise look stale.
            const chosen = await Promise.all(selectedKeys.map(async (key) => {
                const matched = availableTables.find((table) => schemaTableKey(table.schema, table.name) === key || schema + "." + table.name === key);
                if (matched) return matched;
                const name = key.includes(".") ? key.slice(key.indexOf(".") + 1) : key;
                return core.findTable(name, schema);
            }));
            if (chosen.some((table) => !table))
                throw new Error("索引表清单已过期，请刷新对象浏览器后重试。");
            const tables = await Promise.all(chosen.map((table) => getAiSchemaTable(core, connectionId, table, true)));
            throwIfAiOperationCancelled(operation);
            const tested = await core.testConnection();
            throwIfAiOperationCancelled(operation);
            let schemaTables = tables.map((item) => item.table);
            if (connection.engine === "postgres") {
                const spatial = await getPostgisSchemaMetadata(core, schema, schemaTables);
                throwIfAiOperationCancelled(operation);
                schemaTables = applyPostgisSpatialMetadata(schemaTables, spatial.metadata.spatialColumns);
            }
            const documents = schemaTables.flatMap((table) => schemaTableDocumentChunks(table).map((document) => ({ table, document })));
            if (documents.length > 200)
                throw new Error("本次 Schema 需要超过 200 个 Embedding 文档；请减少所选表，或先缩短超长字段备注。");
            const batchSize = Math.min(10, embedding.batchSize ?? 10);
            const vectors = [];
            for (let index = 0; index < documents.length; index += batchSize) {
                throwIfAiOperationCancelled(operation);
                vectors.push(...await createEmbedding(embedding, documents.slice(index, index + batchSize).map((item) => item.document), operation.controller.signal));
                throwIfAiOperationCancelled(operation);
            }
            const scope = schemaIndexScope(connectionId, tested.database, schema);
            const fingerprint = schemaModelFingerprint(embedding);
            await mutateAiSchemaIndex(async (snapshot) => {
                throwIfAiOperationCancelled(operation);
                const chunks = documents.map((item, index) => ({ ...item, vector: vectors[index] }));
                const next = replaceSchemaIndexChunks(snapshot, scope, chunks, fingerprint);
                await writeAiSchemaIndex(next, operation.controller.signal);
            });
            throwIfAiOperationCancelled(operation);
            return { tableCount: schemaTables.length, documentCount: documents.length, dimensions: vectors[0].length, schema };
        }
        finally {
            event.sender.removeListener("destroyed", onSenderDestroyed);
            finishAiOperation(activeAiOperations, requestId, operation);
        }
    });
    ipcMain.handle("ai:schema-index:clear", async (_event, payload) => {
        if (!payload || typeof payload !== "object")
            throw new Error("Schema 索引清理请求格式无效。");
        const input = payload;
        const connectionId = typeof input.connectionId === "string" ? input.connectionId.trim() : "";
        const schema = typeof input.schema === "string" ? input.schema.trim() : "";
        if (!connectionId || !schema)
            throw new Error("请选择连接和 Schema。");
        const connection = await connectionFor(connectionId);
        const core = coreFor(connection);
        const [tested, schemas] = await Promise.all([core.testConnection(), core.listSchemas()]);
        if (!schemas.includes(schema))
            throw new Error("请求的 Schema 不属于当前连接。");
        const scope = schemaIndexScope(connectionId, tested.database, schema);
        return mutateAiSchemaIndex(async (snapshot) => {
            const entries = snapshot.entries.filter((entry) => entry.scope !== scope);
            const removedCount = snapshot.entries.length - entries.length;
            if (removedCount)
                await writeAiSchemaIndex({ version: 1, entries });
            return { removedCount };
        });
    });
    ipcMain.handle("ai:assistant:run", async (event, payload) => {
        if (!payload || typeof payload !== "object")
            throw new Error("AI 请求格式无效。");
        const input = payload;
        const requestId = typeof input.requestId === "string" ? input.requestId.trim() : "";
        const connectionId = typeof input.connectionId === "string" ? input.connectionId.trim() : "";
        const task = input.task;
        const prompt = typeof input.request === "string" ? input.request.trim() : "";
        if (!/^[A-Za-z0-9_-]{1,100}$/.test(requestId))
            throw new Error("AI 请求标识无效。");
        if (!connectionId)
            throw new Error("请选择数据库连接。");
        if (!["generate", "repair", "explain", "explain-plan", "optimize", "gis", "ask"].includes(task))
            throw new Error("AI 任务类型无效。");
        if (prompt.length > 6_000)
            throw new Error("自然语言需求不能超过 6,000 个字符。");
        const operation = registerAiOperation(activeAiOperations, requestId, event.sender.id, connectionId);
        const onSenderDestroyed = () => operation.controller.abort();
        event.sender.once("destroyed", onSenderDestroyed);
        const releaseOperation = () => {
            event.sender.removeListener("destroyed", onSenderDestroyed);
            finishAiOperation(activeAiOperations, requestId, operation);
        };
        let settings;
        let model;
        let connection;
        try {
            settings = await readAiModelSettings();
            throwIfAiOperationCancelled(operation);
            if (!settings.enabled)
                throw new Error("AI SQL Assistant 尚未启用，请先完成模型设置。");
            const modelId = typeof input.modelId === "string" ? input.modelId : settings.defaultChatModelId;
            const selectedModel = settings.chatModels.find((candidate) => candidate.id === modelId && candidate.enabled);
            if (!selectedModel)
                throw new Error("当前没有可用的 Chat 模型。");
            model = selectedModel;
            connection = await connectionFor(connectionId);
            throwIfAiOperationCancelled(operation);
            if (connection.engine === "mongodb")
                throw new Error("MongoDB 当前使用文档查询页；SQL 助手暂不支持 MongoDB Filter。");
            if (task === "gis" && connection.engine !== "postgres")
                throw new Error("PostGIS 助手当前仅支持 PostgreSQL 连接。");
        }
        catch (error) {
            releaseOperation();
            throw error;
        }
        try {
            const core = coreFor(connection);
            const includeSchema = input.includeSchema === true;
            let tested = { serverVersion: "unknown", database: connection.database ?? "" };
            let availableSchemas: string[] = [];
            if (task === "ask" && !includeSchema) {
                try {
                    const info = await core.testConnection();
                    tested = { serverVersion: info.serverVersion, database: info.database };
                }
                catch {
                    // Free-form Q&A without schema can proceed even if the database is temporarily unreachable.
                }
                throwIfAiOperationCancelled(operation);
            }
            else {
                const info = await core.testConnection();
                tested = { serverVersion: info.serverVersion, database: info.database };
                throwIfAiOperationCancelled(operation);
                availableSchemas = await core.listSchemas();
                throwIfAiOperationCancelled(operation);
            }
            const schemaInput = typeof input.schema === "string" ? input.schema.trim() : "";
            const defaultSchema = connection.engine === "sqlite" || connection.engine === "duckdb" ? "main"
                : connection.engine === "mysql" || connection.engine === "mariadb" || connection.engine === "doris" || connection.engine === "starrocks" || connection.engine === "oceanbase" || connection.engine === "tidb" || connection.engine === "tdengine" || connection.engine === "clickhouse" ? connection.database ?? availableSchemas[0]
                    : connection.engine === "trino" ? connection.database || "tiny"
                        : connection.engine === "opengauss" ? connection.user ?? availableSchemas[0]
                            : connection.engine === "sqlserver" ? "dbo"
                                : connection.engine === "oracle" ? connection.user?.toUpperCase() ?? availableSchemas[0]
                                    : connection.engine === "elasticsearch" ? "indices"
                                        : connection.engine === "neo4j" ? "Labels"
                                            : connection.engine === "redis" ? "0"
                                            : "public";
            const fallbackSchema = (schemaInput && availableSchemas.includes(schemaInput) ? schemaInput : defaultSchema) ?? availableSchemas[0] ?? "";
            let selectedSchemas = [fallbackSchema];
            if (includeSchema) {
                const requestedSchemas = Array.isArray(input.schemas) ? input.schemas : [fallbackSchema];
                if (!requestedSchemas.length || requestedSchemas.length > 16
                    || requestedSchemas.some((value) => typeof value !== "string" || !value.trim() || value.length > 256)) {
                    throw new Error("Schema 范围无效；一次请选择 1 到 16 个有效 Schema。");
                }
                selectedSchemas = [...new Set(requestedSchemas)];
                if (selectedSchemas.some((selected) => !availableSchemas.includes(selected))) {
                    throw new Error("请求的 Schema 不属于当前连接。");
                }
            }
            const schema = selectedSchemas[0] || fallbackSchema;
            const refreshSchema = input.refreshSchema === true;
            const selectedSql = typeof input.selectedSql === "string" ? input.selectedSql.slice(0, 30_000) : "";
            const executionPlan = typeof input.executionPlan === "string" ? input.executionPlan.trim() : "";
            if (task === "explain-plan" && !executionPlan)
                throw new Error("请粘贴数据库客户端生成的执行计划；本应用不会自动运行 EXPLAIN。");
            if (executionPlan.length > 12_000)
                throw new Error("执行计划不能超过 12,000 个字符。");
            const errorPayload = input.error && typeof input.error === "object" ? input.error : undefined;
            const errorMessage = typeof errorPayload?.message === "string" ? errorPayload.message.slice(0, 4_000) : "";
            let schemaTables = [];
            let metadataWarnings = [];
            let toolTrace = [];
            let postgis;
            let loadedSchemaIndex;
            let semanticScopes = [];
            let semanticModelFingerprint = "";
            if (includeSchema) {
                if (task === "gis" && selectedSchemas.length !== 1) {
                    throw new Error("PostGIS 空间 SQL 当前要求选择一个 Schema。");
                }
                const availableTablesBySchema = await Promise.all(selectedSchemas.map((selected) => core.listTables(selected)));
                const availableTables = availableTablesBySchema.flat();
                throwIfAiOperationCancelled(operation);
                const requestedKeys = Array.isArray(input.selectedTables)
                    ? input.selectedTables.filter((value) => typeof value === "string" && value.length <= 400).slice(0, 100)
                    : [];
                // Exact lookups so a requested table that sorts past the
                // catalog listing ceiling is still recognised.
                const resolvedTables = await Promise.all(requestedKeys.map(async (key) => {
                    const matched = availableTables.find((table) => schemaTableKey(table.schema, table.name) === key
                    || (selectedSchemas.length === 1 && table.schema + "." + table.name === key));
                    if (matched) return matched;
                    const targetSchema = selectedSchemas.length === 1
                        ? selectedSchemas[0]
                        : (key.includes(".") ? key.slice(0, key.indexOf(".")) : schema);
                    const name = key.includes(".") ? key.slice(key.indexOf(".") + 1) : key;
                    return core.findTable(name, targetSchema);
                }));
                const validResolvedTables = resolvedTables.filter((table): table is NonNullable<typeof table> => !!table);
                const validKeys = validResolvedTables.map((table) => schemaTableKey(table.schema, table.name));
                if (task === "gis" && !validKeys.length)
                    throw new Error("GIS SQL 助手需要你明确选择一个或多个空间表。");

                // Tool Calling on-demand exploration: when the user did not pin
                // specific tables, let the model search tables and inspect only
                // the relevant tables/columns on demand (handles 10,000+ tables
                // and 100+ column wide tables without pre-building a vector index).
                let exploredByTools = false;
                if (!validKeys.length && task !== "gis" && (prompt || selectedSql)) {
                    const schemaTablesCache = new Map();
                    selectedSchemas.forEach((selected, idx) => schemaTablesCache.set(selected, availableTablesBySchema[idx] ?? []));
                    const getTablesForSchema = async (targetSchema) => {
                        if (schemaTablesCache.has(targetSchema)) return schemaTablesCache.get(targetSchema);
                        if (!availableSchemas.includes(targetSchema)) return [];
                        const listed = await core.listTables(targetSchema);
                        schemaTablesCache.set(targetSchema, listed);
                        return listed;
                    };
                    const explorer = {
                        async listSchemas() {
                            return availableSchemas;
                        },
                        async searchTables({ keyword, schema: targetSchema, limit = 20 }) {
                            const scopeSchemas = targetSchema && availableSchemas.includes(targetSchema)
                                ? [targetSchema]
                                : selectedSchemas;
                            const pool = (await Promise.all(scopeSchemas.map(getTablesForSchema))).flat();
                            const kw = (keyword ?? "").trim().toLowerCase();
                            if (!kw) {
                                return {
                                    tables: pool.slice(0, limit).map((t) => ({ schema: t.schema, name: t.name, type: t.type, comment: t.comment ?? null })),
                                    totalMatched: pool.length,
                                };
                            }
                            const terms = kw.split(/[\s,，;；]+/).filter(Boolean);
                            const scored = [];
                            for (const t of pool) {
                                const nameLower = t.name.toLowerCase();
                                const fullLower = `${t.schema}.${t.name}`.toLowerCase();
                                const commentLower = (t.comment ?? "").toLowerCase();
                                let score = 0;
                                for (const term of terms) {
                                    if (nameLower === term || fullLower === term) score += 100;
                                    else if (nameLower.startsWith(term)) score += 40;
                                    else if (nameLower.includes(term)) score += 20;
                                    else if (commentLower.includes(term)) score += 10;
                                }
                                if (score > 0) scored.push({ table: t, score });
                            }
                            scored.sort((a, b) => b.score - a.score || a.table.name.localeCompare(b.table.name));
                            return {
                                tables: scored.slice(0, limit).map(({ table: t }) => ({ schema: t.schema, name: t.name, type: t.type, comment: t.comment ?? null })),
                                totalMatched: scored.length,
                            };
                        },
                        async getTableColumns({ schema: targetSchema, table: tableName, columnKeyword, maxColumns = 60 }) {
                            const effectiveSchema = targetSchema && availableSchemas.includes(targetSchema) ? targetSchema : schema;
                            const pool = await getTablesForSchema(effectiveSchema);
                            const found = pool.find((t) => t.name === tableName || t.name.toLowerCase() === tableName.toLowerCase())
                                ?? await core.findTable(tableName, effectiveSchema);
                            if (!found) return null;
                            const loaded = await getAiSchemaTable(core, connectionId, found, refreshSchema);
                            let enriched = loaded.table;
                            if (connection.engine === "postgres") {
                                const spatial = await getPostgisSchemaMetadata(core, found.schema, [enriched]);
                                enriched = applyPostgisSpatialMetadata([enriched], spatial.metadata.spatialColumns)[0];
                            }
                            metadataWarnings.push(...loaded.warnings);
                            return filterWideTableColumns(enriched, columnKeyword, maxColumns);
                        },
                    };
                    try {
                        const explored = await exploreSchemaWithTools(model, {
                            engine: connection.engine,
                            database: tested.database,
                            schemas: selectedSchemas,
                            task,
                            request: prompt,
                            selectedSql,
                        }, explorer, {
                            signal: operation.controller.signal,
                            onStatus: (status) => {
                                if (!event.sender.isDestroyed()) {
                                    event.sender.send("ai:assistant:delta", { requestId, delta: "", status });
                                }
                            },
                        });
                        throwIfAiOperationCancelled(operation);
                        toolTrace = explored.toolTrace;
                        if (explored.tables.length > 0) {
                            schemaTables = explored.tables;
                            exploredByTools = true;
                        } else if (explored.unsupportedTools) {
                            metadataWarnings.push("当前模型不支持 Tool Calling 按需探查，已自动回退到关键词匹配。");
                        }
                    } catch (toolError) {
                        if (operation.controller.signal.aborted) throw new Error("AI 请求已取消。");
                        metadataWarnings.push("按需结构探查未完成，已回退到关键词匹配：" + (toolError instanceof Error ? toolError.message.slice(0, 140) : "未知错误"));
                    }
                }

                if (!exploredByTools) {
                const candidates = availableTables.map((table) => ({
                    schema: table.schema, name: table.name, type: table.type, comment: table.comment ?? undefined, columns: [],
                }));
                let keywordRows = selectRelevantTables(prompt + "\n" + selectedSql, candidates, [], 100);
                let semanticMatches = [];
                const embedding = settings.embedding;
                if (embedding?.enabled && embedding.apiKey && prompt) {
                    try {
                        const index = await readAiSchemaIndex();
                        const scopes = selectedSchemas.map((selected) => schemaIndexScope(connectionId, tested.database, selected));
                        loadedSchemaIndex = index;
                        semanticScopes = scopes;
                        const inScope = index.entries.filter((entry) => scopes.includes(entry.scope));
                        const indexedScopes = new Set(inScope.map((entry) => entry.scope));
                        const missingSchemas = selectedSchemas.filter((_, index) => !indexedScopes.has(scopes[index]));
                        if (missingSchemas.length) {
                            metadataWarnings.push(`以下 Schema 没有本机语义索引，将仅使用关键词匹配：${missingSchemas.join(", ")}`);
                        }
                        const modelFingerprint = schemaModelFingerprint(embedding);
                        semanticModelFingerprint = modelFingerprint;
                        if (inScope.length) {
                            const compatible = inScope.some((entry) => entry.modelFingerprint === modelFingerprint);
                            if (!compatible)
                                metadataWarnings.push("Embedding 模型、维度或索引格式已变化；当前请求退回关键词匹配。重建时所选 Schema 的旧索引将被替换，请选择所有需要语义检索的表。");
                            else {
                                const coverage = findSchemaIndexTableCoverageDifferences(index, scopes, candidates, modelFingerprint);
                                if (coverage.unindexedTableKeys.length || coverage.orphanedTableKeys.length) {
                                    metadataWarnings.push(`当前表清单与本机语义索引覆盖范围不同：${coverage.unindexedTableKeys.length} 张当前表未建立该模型索引，${coverage.orphanedTableKeys.length} 个索引表已不在当前表清单中。可用当前表选择重建索引；本次仍会结合可用索引和关键词检索。`);
                                }
                                const queryVector = (await createEmbedding(embedding, prompt, operation.controller.signal))[0];
                                const searched = searchSchemaIndex(index, scopes, prompt, queryVector, modelFingerprint, 100);
                                semanticMatches = searched.matches;
                                if (searched.rebuildRequired)
                                    metadataWarnings.push("部分 Schema 语义索引的模型、维度或格式已变化；请重建所选范围内的索引。");
                            }
                        }
                        else
                            metadataWarnings.push("所选 Schema 尚无可用语义索引；本次先按表名和表注释匹配，若无表级命中则扫描列元数据查找字段名。");
                    }
                    catch (error) {
                        if (operation.controller.signal.aborted)
                            throw new Error("AI 请求已取消。");
                        metadataWarnings.push("Schema 语义检索暂不可用，当前请求退回本地关键词匹配（先匹配表名和注释，无命中时扫描列元数据）：" + (error instanceof Error ? error.message.slice(0, 180) : "模型错误"));
                    }
                }
                if (!keywordRows.length && !semanticMatches.length && !validKeys.length && candidates.length <= 60) {
                    const loaded = await loadSchemaCandidateMetadata(candidates, async (table) => (await getAiSchemaTable(core, connectionId, {
                        schema: table.schema, name: table.name, type: table.type, comment: table.comment ?? null,
                    }, refreshSchema)).table, { signal: operation.controller.signal, concurrency: 8 });
                    throwIfAiOperationCancelled(operation);
                    keywordRows = selectRelevantTables(prompt + "\n" + selectedSql, loaded.tables, [], 100);
                    metadataWarnings.push("关键词预筛选未命中表名或注释；已扫描所选 Schema 的列元数据以查找字段名。");
                    if (loaded.failedCount)
                        metadataWarnings.push(`${loaded.failedCount} 张表的列元数据读取失败，字段关键词检索覆盖不完整。`);
                }
                const semanticRank = new Map(semanticMatches.map((match, index) => [match.tableKey, { rank: index, score: match.score }]));
                const keywordRank = new Map(keywordRows.map((table, index) => [schemaTableKey(table.schema, table.name), index]));
                const selected = new Set(validKeys);
                let rankedCandidates = candidates.map((table, index) => {
                    const key = schemaTableKey(table.schema, table.name);
                    const semantic = semanticRank.get(key);
                    const keywordPosition = keywordRank.get(key);
                    return { table, index, key, selected: selected.has(key), score: (semantic ? 0.6 * semantic.score + 0.2 / (semantic.rank + 1) : 0)
                            + (keywordPosition === undefined ? 0 : 0.5 / (keywordPosition + 1)) };
                }).filter((item) => item.selected || item.score > 0)
                    .sort((left, right) => Number(right.selected) - Number(left.selected) || right.score - left.score || left.index - right.index);
                const rerankConfig = settings.rerank;
                const rerankMetadata = new Map();
                if (rerankConfig?.enabled && rerankConfig.apiKey && prompt && rankedCandidates.length > 1) {
                    const rerankPool = rankedCandidates.slice(0, 12);
                    try {
                        const candidateMetadata = await Promise.all(rerankPool.map((item) => getAiSchemaTable(core, connectionId, item.table, refreshSchema)));
                        throwIfAiOperationCancelled(operation);
                        const documents = candidateMetadata.map(({ table }) => schemaTableDocument(table).slice(0, 1_200));
                        const ranked = await rerank(rerankConfig, prompt.slice(0, 1_000), documents, operation.controller.signal);
                        const rerankedPool = rankSchemaCandidatesByRerank(rerankPool.map((item) => ({ key: item.key, score: item.score, selected: item.selected })), ranked, rerankPool.length);
                        const candidatesByKey = new Map(rerankPool.map((item) => [item.key, item]));
                        const rerankedKeys = new Set(rerankedPool.map((item) => item.key));
                        rankedCandidates = [
                            ...rerankedPool.map((item) => candidatesByKey.get(item.key)).filter(Boolean),
                            ...rankedCandidates.filter((item) => !rerankedKeys.has(item.key)),
                        ];
                        rerankPool.forEach((item, index) => rerankMetadata.set(item.key, candidateMetadata[index]));
                        if (prompt.length > 1_000)
                            metadataWarnings.push("Rerank 查询仅使用需求前 1,000 个字符；SQL 助手仍使用完整需求。");
                    }
                    catch (error) {
                        if (operation.controller.signal.aborted)
                            throw new Error("AI 请求已取消。");
                        metadataWarnings.push("Schema Rerank 暂不可用，当前请求退回关键词和向量排序：" + (error instanceof Error ? error.message.slice(0, 180) : "模型错误"));
                    }
                }
                else if (rerankConfig?.enabled && !rerankConfig.apiKey && prompt) {
                    metadataWarnings.push("Rerank 已启用但尚未配置 API Key，当前请求继续使用关键词和向量排序。");
                }
                let relevant = rankedCandidates.slice(0, 8).map((item) => item.table);
                if (!relevant.length && candidates.length) {
                    // Nothing matched the prompt (no table/column keywords, no embedding hit,
                    // no explicit selection). Rather than blocking the user, send a small
                    // bounded set from the selected scope and explain how to improve it.
                    relevant = candidates.slice(0, 8);
                    metadataWarnings.push(`未能按需求匹配到具体表，已将所选 Schema 的前 ${relevant.length} 张表作为候选发送；在需求中写出表名或字段名、或在下方勾选候选表可提高准确度。`);
                }
                if (!relevant.length)
                    throw new Error("所选范围内没有可用的表。请先选择数据库连接与 Schema，或在需求中写出准确表名。");
                const metadata = await Promise.all(relevant.map((table) => {
                    const key = schemaTableKey(table.schema, table.name);
                    return rerankMetadata.get(key) ?? getAiSchemaTable(core, connectionId, table, refreshSchema);
                }));
                throwIfAiOperationCancelled(operation);
                schemaTables = metadata.map((item) => item.table);
                metadataWarnings.push(...metadata.flatMap((item) => item.warnings));
                if (task === "gis") {
                    const result = await getPostgisSchemaMetadata(core, schema, schemaTables);
                    throwIfAiOperationCancelled(operation);
                    if (!result.metadata.spatialColumns.length) {
                        throw new Error("所选表没有可用的 PostGIS geometry/geography 字段；请检查 PostGIS 扩展并选择包含空间列的表。");
                    }
                    postgis = result.metadata;
                    metadataWarnings.push(...result.warnings);
                    schemaTables = applyPostgisSpatialMetadata(schemaTables, postgis.spatialColumns);
                }
                if (loadedSchemaIndex && semanticScopes.length && semanticModelFingerprint) {
                    const indexedByTable = new Map(loadedSchemaIndex.entries
                        .filter((entry) => semanticScopes.includes(entry.scope) && entry.modelFingerprint === semanticModelFingerprint)
                        .map((entry) => [entry.tableKey, entry]));
                    if (connection.engine === "postgres" && task !== "gis") {
                        const indexedTablesBySchema = new Map();
                        for (const table of schemaTables) {
                            if (!indexedByTable.has(schemaTableKey(table.schema, table.name)))
                                continue;
                            const schemaTablesForIndex = indexedTablesBySchema.get(table.schema) ?? [];
                            schemaTablesForIndex.push(table);
                            indexedTablesBySchema.set(table.schema, schemaTablesForIndex);
                        }
                        const indexedSchemas = [...indexedTablesBySchema.entries()];
                        if (indexedSchemas.length) {
                            const spatialResults = await Promise.all(indexedSchemas.map(([indexedSchema, indexedTables]) => getPostgisSchemaMetadata(core, indexedSchema, indexedTables)));
                            throwIfAiOperationCancelled(operation);
                            schemaTables = spatialResults.reduce((tables, spatial) => applyPostgisSpatialMetadata(tables, spatial.metadata.spatialColumns), schemaTables);
                        }
                    }
                    if (findStaleSchemaIndexTableKeys(loadedSchemaIndex, semanticScopes, schemaTables, semanticModelFingerprint).length) {
                        metadataWarnings.push("检测到已选表结构与本机语义索引不同；请用当前表选择重新建立索引以更新检索内容。");
                    }
                }
                }
            }
            const selectedError = errorMessage ? {
                message: errorMessage,
                code: typeof errorPayload?.code === "string" ? errorPayload.code.slice(0, 128) : undefined,
                position: Number.isInteger(errorPayload?.position) ? Number(errorPayload?.position) : undefined,
            } : undefined;
            const response = await runSqlAssistant(model, {
                task,
                request: prompt || (task === "repair" ? "Repair the failed SQL while preserving its intent." : ""),
                context: {
                    engine: connection.engine,
                    serverVersion: tested.serverVersion,
                    database: tested.database,
                    schema,
                    tables: schemaTables,
                    postgis,
                    metadataWarnings,
                    selectedSql: selectedSql || undefined,
                    executionPlan: task === "explain-plan" ? executionPlan : undefined,
                    error: selectedError,
                },
            }, {
                signal: operation.controller.signal,
                onDelta: (delta) => {
                    if (!event.sender.isDestroyed())
                        event.sender.send("ai:assistant:delta", { requestId, delta });
                },
            });
            if (operation.controller.signal.aborted)
                throw new Error("AI 请求已取消。");
            if (toolTrace.length) {
                response.result.toolTrace = toolTrace;
            }
            return response;
        }
        finally {
            releaseOperation();
        }
    });
    ipcMain.handle("ai:mongo-assistant:run", async (event, payload) => {
        if (!payload || typeof payload !== "object")
            throw new Error("MongoDB AI 请求格式无效。");
        const input = payload;
        const requestId = typeof input.requestId === "string" ? input.requestId.trim() : "";
        const connectionId = typeof input.connectionId === "string" ? input.connectionId.trim() : "";
        const database = typeof input.database === "string" ? input.database.trim() : "";
        const collection = typeof input.collection === "string" ? input.collection.trim() : "";
        const task = input.task;
        const mode = input.mode;
        const prompt = typeof input.request === "string" ? input.request.trim() : "";
        if (!/^[A-Za-z0-9_-]{1,100}$/.test(requestId))
            throw new Error("AI 请求标识无效。");
        if (activeAiOperations.has(requestId))
            throw new Error("该 AI 请求标识已在使用中。");
        if (!connectionId || !database || !collection)
            throw new Error("请选择 MongoDB 连接、数据库和 Collection。");
        if (!["generate", "repair", "explain"].includes(task))
            throw new Error("MongoDB AI 任务类型无效。");
        if (mode !== "find" && mode !== "aggregate")
            throw new Error("MongoDB 查询模式无效。");
        if (prompt.length > 6_000)
            throw new Error("自然语言需求不能超过 6,000 个字符。");
        if (input.includeContext !== true)
            throw new Error("请先确认要发送给所选模型的 MongoDB 查询上下文。");
        const operation = registerAiOperation(activeAiOperations, requestId, event.sender.id, connectionId);
        const onSenderDestroyed = () => operation.controller.abort();
        event.sender.once("destroyed", onSenderDestroyed);
        const releaseOperation = () => {
            event.sender.removeListener("destroyed", onSenderDestroyed);
            finishAiOperation(activeAiOperations, requestId, operation);
        };
        let settings;
        let model;
        let connection;
        try {
            settings = await readAiModelSettings();
            throwIfAiOperationCancelled(operation);
            if (!settings.enabled)
                throw new Error("AI SQL Assistant 尚未启用，请先完成模型设置。");
            const modelId = typeof input.modelId === "string" ? input.modelId : settings.defaultChatModelId;
            const selectedModel = settings.chatModels.find((candidate) => candidate.id === modelId && candidate.enabled);
            if (!selectedModel)
                throw new Error("当前没有可用的 Chat 模型。");
            model = selectedModel;
            connection = await connectionFor(connectionId);
            throwIfAiOperationCancelled(operation);
            if (connection.engine !== "mongodb")
                throw new Error("MongoDB AI 助手需要 MongoDB 连接。");
        }
        catch (error) {
            releaseOperation();
            throw error;
        }
        const queryInput = input.query && typeof input.query === "object" ? input.query : {};
        const errorInput = input.error && typeof input.error === "object" ? input.error : undefined;
        try {
            const response = await runMongoAssistant(model, {
                task,
                request: prompt,
                context: {
                    database: database.slice(0, 256),
                    collection: collection.slice(0, 256),
                    mode,
                    schemaHint: typeof input.schemaHint === "string" ? input.schemaHint.slice(0, 8_000) : undefined,
                    query: {
                        filter: typeof queryInput.filter === "string" ? queryInput.filter.slice(0, 10_000) : undefined,
                        projection: typeof queryInput.projection === "string" ? queryInput.projection.slice(0, 10_000) : undefined,
                        sort: typeof queryInput.sort === "string" ? queryInput.sort.slice(0, 10_000) : undefined,
                        pipeline: typeof queryInput.pipeline === "string" ? queryInput.pipeline.slice(0, 10_000) : undefined,
                    },
                    error: errorInput && typeof errorInput.message === "string" ? {
                        message: errorInput.message.slice(0, 4_000),
                        code: typeof errorInput.code === "string" ? errorInput.code.slice(0, 128) : undefined,
                    } : undefined,
                },
            }, {
                signal: operation.controller.signal,
                onDelta: (delta) => {
                    if (!event.sender.isDestroyed())
                        event.sender.send("ai:assistant:delta", { requestId, delta });
                },
            });
            if (operation.controller.signal.aborted)
                throw new Error("AI 请求已取消。");
            if (toolTrace.length) {
                response.result.toolTrace = toolTrace;
            }
            return response;
        }
        finally {
            releaseOperation();
        }
    });
    ipcMain.handle("connections:list", async () => (await readConnections()).map(publicConnection));
    ipcMain.handle("connections:duplicate", async (_event, id) => runConnectionStoreOperation(async () => {
        if (typeof id !== "string" || !id.trim() || id.length > 120) throw new Error("连接标识无效。");
        const { connections } = await readConnectionsFromStore();
        const source = connections.find((candidate) => candidate.id === id);
        if (!source) throw new Error("连接不存在或已被删除。");
        const names = new Set(connections.map((connection) => connection.name));
        const base = `${source.name} 副本`;
        let name = base;
        for (let index = 2; names.has(name); index++) name = `${base} ${index}`;
        const duplicate = { ...source, id: randomUUID(), name };
        await writeConnections([...connections, duplicate]);
        return publicConnection(duplicate);
    }));
    ipcMain.handle("connections:backup-and-reset-unreadable", async () => runConnectionStoreOperation(async () => {
        invalidateConnectionsCache();
        const backupPath = await backupAndResetUnreadableConnectionStore(connectionsPath(), async () => (await readConnectionsFromStore({ bypassCache: true })).connections, async () => writeConnections([]));
        return { backupPath };
    }));
    ipcMain.handle("connections:save", async (_event, input) => runConnectionStoreOperation(async () => {
        if (!input.name.trim())
            throw new Error("连接名称不能为空。");
        if (!desktopEngines.has(input.engine)) {
            throw new Error(`当前桌面版本暂不支持数据库引擎：${String(input.engine)}`);
        }
        if (input.engine === "mongodb") {
            const old = (await readConnectionsFromStore()).connections.find((candidate) => candidate.id === input.id);
            const uri = input.uri?.trim() || (old?.engine === "mongodb" ? old.uri : "") || "";
            try {
                parseMongoUri(uri);
            }
            catch (error) {
                throw new Error(formatMongoUriValidationError(error));
            }
        }
        else if (input.engine === "sqlite" || input.engine === "duckdb") {
            if (!input.path?.trim())
                throw new Error(`${input.engine === "duckdb" ? "DuckDB" : "SQLite"} 数据库文件路径不能为空。`);
        }
        else {
            if (!input.host?.trim()) {
                throw new Error("主机地址不能为空。");
            }
            if (!["redis", "elasticsearch", "qdrant", "milvus"].includes(input.engine) && !input.user?.trim()) {
                throw new Error("用户名不能为空。");
            }
            if ((input.engine === "postgres" || input.engine === "kingbase" || input.engine === "greenplum" || input.engine === "opengauss") && !input.database?.trim()) {
                throw new Error("默认数据库不能为空。");
            }
            if (input.engine === "oracle" && !input.database?.trim()) {
                throw new Error("Oracle 必须指定服务名，例如 FREEPDB1。");
            }
            if (!Number.isInteger(input.port) || input.port < 1 || input.port > 65535) {
                throw new Error("端口必须是 1 到 65535 之间的整数。");
            }
        }
        const connections = (await readConnectionsFromStore()).connections;
        const old = connections.find((candidate) => candidate.id === input.id);
        const password = input.password || (old?.engine === input.engine ? old.password : "") || "";
        const ssh = storedSshConfig(input.ssh, old, input.engine);
        if (input.engine === "sqlserver" && !password)
            throw new Error("SQL Server SQL 身份验证需要密码。");
        if (input.engine === "oracle" && !password)
            throw new Error("Oracle 连接必须提供密码。");
        const baseConnection = (input.engine === "sqlite" || input.engine === "duckdb")
            ? { id: input.id, name: input.name.trim(), engine: input.engine, path: input.path.trim(), password: "", ssl: false }
            : input.engine === "mongodb"
                ? {
                    id: input.id,
                    name: input.name.trim(),
                    engine: input.engine,
                    uri: input.uri?.trim() || (old?.engine === "mongodb" ? old.uri : ""),
                    database: input.database?.trim() || undefined,
                    password: "",
                }
                : input.engine === "sqlserver"
                    ? {
                        ...input,
                        name: input.name.trim(),
                        password,
                        encrypt: input.encrypt ?? old?.encrypt ?? true,
                        trustServerCertificate: input.trustServerCertificate ?? old?.trustServerCertificate ?? true,
                    }
                    : { ...input, name: input.name.trim(), password };
        const connection = { ...baseConnection, ssh };
        const next = old
            ? connections.map((candidate) => candidate.id === input.id ? connection : candidate)
            : [...connections, connection];
        // Invalidate potentially stale vectors before committing the connection. If
        // this fails, the connection file must remain unchanged so the renderer's
        // save failure accurately reflects persistence state.
        await clearAiSchemaIndex(input.id);
        await sshTunnelManager.close(input.id);
        await writeConnections(next);
        clearAiSchemaCache(input.id);
        for (const operation of activeAiOperations.list()) {
            if (operation.connectionId === input.id)
                operation.controller.abort();
        }
    }));
    ipcMain.handle("connections:remove", async (_event, id) => runConnectionStoreOperation(async () => {
        const connections = (await readConnectionsFromStore()).connections;
        await commitConnectionRemoval(connections, id, async () => {
            await clearAiSchemaIndex(id);
            await sshTunnelManager.close(id);
        }, writeConnections);
        clearAiSchemaCache(id);
        for (const operation of activeAiOperations.list()) {
            if (operation.connectionId === id)
                operation.controller.abort();
        }
    }));
    ipcMain.handle("connections:test", async (_event, id) => {
        const connection = await connectionFor(id);
        try {
            return connection.engine === "mongodb"
                ? await mongoFor(connection).testConnection()
                : await coreFor(connection).testConnection();
        }
        catch (error) {
            const message = connection.engine === "mongodb"
                ? await diagnoseMongoConnectionError(error, connection.uri ?? "", 8_000)
                : await diagnoseDatabaseConnectionError(error, {
                    engine: connection.engine,
                    host: connection.host,
                    port: connection.port,
                    database: connection.database,
                    path: connection.path,
                    timeoutMs: 8_000,
                });
            throw new Error(message);
        }
    });
    // Test the in-progress form without persisting anything. Reuses stored
    // secrets for the connection being edited; opens and closes a temporary
    // SSH tunnel. Returns the same { database, serverVersion } shape.
    ipcMain.handle("connections:test-draft", async (_event, input) => {
        if (!input || typeof input !== "object")
            throw new Error("连接配置无效。");
        if (!desktopEngines.has(input.engine)) {
            throw new Error(`当前桌面版本暂不支持数据库引擎：${String(input.engine)}`);
        }
        const connections = (await readConnectionsFromStore()).connections;
        const old = connections.find((candidate) => candidate.id === input.id);
        const password = input.password || (old?.engine === input.engine ? old.password : "") || "";
        let baseConnection;
        if (input.engine === "mongodb") {
            const uri = input.uri?.trim() || (old?.engine === "mongodb" ? old.uri : "") || "";
            try {
                parseMongoUri(uri);
            }
            catch (error) {
                throw new Error(formatMongoUriValidationError(error));
            }
            baseConnection = {
                id: input.id,
                engine: "mongodb",
                name: "",
                uri,
                database: input.database?.trim() || undefined,
                password: "",
            };
        }
        else if (input.engine === "sqlite" || input.engine === "duckdb") {
            if (!input.path?.trim())
                throw new Error(`${input.engine === "duckdb" ? "DuckDB" : "SQLite"} 数据库文件路径不能为空。`);
            baseConnection = { id: input.id, engine: input.engine, name: "", path: input.path.trim(), password: "", ssl: false };
        }
        else {
            if (!input.host?.trim()) {
                throw new Error("主机地址不能为空。");
            }
            if (!["redis", "elasticsearch", "qdrant", "milvus"].includes(input.engine) && !input.user?.trim()) {
                throw new Error("用户名不能为空。");
            }
            if ((input.engine === "postgres" || input.engine === "kingbase" || input.engine === "greenplum" || input.engine === "opengauss") && !input.database?.trim()) {
                throw new Error("默认数据库不能为空。");
            }
            if (input.engine === "oracle" && !input.database?.trim()) {
                throw new Error("Oracle 必须指定服务名，例如 FREEPDB1。");
            }
            if (!Number.isInteger(input.port) || input.port < 1 || input.port > 65535) {
                throw new Error("端口必须是 1 到 65535 之间的整数。");
            }
            baseConnection = input.engine === "sqlserver"
                ? {
                    ...input,
                    name: "",
                    password,
                    encrypt: input.encrypt ?? old?.encrypt ?? true,
                    trustServerCertificate: input.trustServerCertificate ?? old?.trustServerCertificate ?? true,
                }
                : { ...input, name: "", password };
        }
        if (input.engine === "sqlserver" && !password)
            throw new Error("SQL Server SQL 身份验证需要密码。");
        if (input.engine === "oracle" && !password)
            throw new Error("Oracle 连接必须提供密码。");
        const ssh = storedSshConfig(input.ssh, old, input.engine);
        const connection = { ...baseConnection, ssh };
        // Drafts have no persisted id; key any temporary tunnel by a stable key.
        const tunnelKey = input.id ?? `draft-test-${randomUUID()}`;
        let target = connection;
        try {
            if (ssh) {
                if (connection.engine === "sqlite" || connection.engine === "mongodb") {
                    throw new Error("当前版本的 SSH 隧道仅支持单主机关系型数据库连接。");
                }
                const endpoint = await sshTunnelManager.endpointFor(tunnelKey, ssh, {
                    host: connection.host ?? "127.0.0.1",
                    port: connection.port ?? defaultPortForEngine(connection.engine),
                });
                target = { ...connection, host: endpoint.host, port: endpoint.port };
            }
            return connection.engine === "mongodb"
                ? await mongoFor(connection).testConnection()
                : await coreFor(target).testConnection();
        }
        catch (error) {
            const message = connection.engine === "mongodb"
                ? await diagnoseMongoConnectionError(error, connection.uri ?? "", 8_000)
                : await diagnoseDatabaseConnectionError(error, {
                    engine: connection.engine,
                    host: target.host,
                    port: target.port,
                    database: connection.database,
                    path: connection.path,
                    timeoutMs: 8_000,
                });
            throw new Error(message);
        }
        finally {
            if (ssh)
                await sshTunnelManager.close(tunnelKey);
        }
    });
    ipcMain.handle("database:databases", async (_event, id) => {
        const connection = await connectionFor(id);
        return connection.engine === "mongodb" ? mongoFor(connection).listDatabases() : catalogFor(connection).listDatabases();
    });
    ipcMain.handle("database:open-scope", async (_event, id, database) => {
        if (typeof id !== "string" || databaseScopes.has(id) || typeof database !== "string"
            || !database.trim() || database.length > 256 || database.includes("\0")) {
            throw new Error("数据库目标无效。");
        }
        const connection = await connectionFor(id);
        if (!["postgres", "mysql", "mariadb", "sqlserver", "greenplum", "oceanbase", "tdengine"].includes(connection.engine))
            throw new Error("此连接类型需要通过连接配置切换数据库。");
        if (database === connection.database) return id;
        for (const [key, scope] of databaseScopes) {
            if (scope.profileId === id && scope.engine === connection.engine && scope.database === database) return key;
        }
        const available = await catalogFor(connection).listDatabases();
        if (!available.includes(database)) throw new Error("数据库不可用或不可见。");
        await catalogFor({ ...connection, database }).testConnection();
        // Another request may have opened this database while the probe was running.
        for (const [key, scope] of databaseScopes) {
            if (scope.profileId === id && scope.engine === connection.engine && scope.database === database) return key;
        }
        if (databaseScopes.size >= 1024) throw new Error("已达到本次会话的数据库上下文上限。");
        const key = `db-scope-${randomUUID()}`;
        databaseScopes.set(key, { profileId: id, engine: connection.engine, database });
        return key;
    });
    ipcMain.handle("database:schemas", async (_event, id) => {
        const connection = await connectionFor(id);
        if (databaseScopes.has(id) && ["mysql", "mariadb", "oceanbase", "tdengine"].includes(connection.engine))
            return [connection.database];
        return catalogFor(connection).listSchemas();
    });
    ipcMain.handle("database:tables", async (_event, id, schema, options) => {
        const connection = await connectionFor(id);
        const catalog = catalogFor(connection);
        const search = typeof options?.search === "string" ? options.search.trim() : "";
        if (!search) {
            return catalog.listTables(schema, options);
        }
        if (connection.engine === "postgres") {
            return catalog.listTables(schema, options);
        }
        // Fallback for engines whose adapter does not yet push `search` to SQL:
        // fetch unbounded once, filter case-insensitively, then honor `limit`.
        const all = await catalog.listTables(schema, { limit: 0 });
        const needle = search.toLowerCase();
        const matched = all.filter((item) =>
            `${item.schema}.${item.name}`.toLowerCase().includes(needle)
            || String(item.comment ?? "").toLowerCase().includes(needle),
        );
        const limit = typeof options?.limit === "number" && options.limit > 0 ? options.limit : matched.length;
        return matched.slice(0, limit);
    });
    ipcMain.handle("database:functions", async (_event, id, schema) => catalogFor(await connectionFor(id)).listFunctions(schema));
    ipcMain.handle("database:transfer-table", async (_event, sourceId, payload) => {
        const isRecord = (value) => Boolean(value && typeof value === "object" && !Array.isArray(value)
            && Object.getPrototypeOf(value) === Object.prototype);
        const isName = (value) => typeof value === "string" && value.length > 0 && value.length <= 256 && Boolean(value.trim()) && !value.includes("\0");
        if (typeof sourceId !== "string" || !sourceId.trim() || sourceId.length > 120) {
            throw new Error("Source connection identifier is invalid.");
        }
        if (!isRecord(payload))
            throw new Error("Table transfer request is invalid.");
        const targetConnectionId = typeof payload.targetConnectionId === "string" ? payload.targetConnectionId.trim() : "";
        if (!targetConnectionId || targetConnectionId.length > 120)
            throw new Error("Choose a valid destination connection.");
        if (!isName(payload.sourceTable) || !isName(payload.targetTable))
            throw new Error("Table names are invalid.");
        const optionalSchema = (value, label) => {
            if (value === undefined)
                return undefined;
            if (!isName(value))
                throw new Error(`${label} is invalid.`);
            return value;
        };
        const sourceSchema = optionalSchema(payload.sourceSchema, "Source schema");
        const targetSchema = optionalSchema(payload.targetSchema, "Destination schema");
        if (sourceId === targetConnectionId && payload.sourceTable === payload.targetTable
            && (!sourceSchema || !targetSchema || sourceSchema === targetSchema)) {
            throw new Error("请选择与源表不同的目标表。");
        }
        let columnMappings;
        if (payload.columnMappings !== undefined) {
            if (!Array.isArray(payload.columnMappings) || payload.columnMappings.length > 4_096) {
                throw new Error("Column mappings must be an array with at most 4,096 entries.");
            }
            columnMappings = payload.columnMappings.map((mapping, index) => {
                if (!isRecord(mapping) || !isName(mapping.sourceColumn) || !isName(mapping.targetColumn)) {
                    throw new Error(`Column mapping ${index + 1} is invalid.`);
                }
                return { sourceColumn: mapping.sourceColumn, targetColumn: mapping.targetColumn };
            });
        }
        const pageSize = payload.pageSize ?? 250;
        if (!Number.isSafeInteger(pageSize) || pageSize < 1 || pageSize > 1_000) {
            throw new Error("Table transfer page size must be an integer from 1 to 1,000.");
        }
        const [source, target] = await Promise.all([connectionFor(sourceId), connectionFor(targetConnectionId)]);
        if (source.engine === "mongodb" || target.engine === "mongodb") {
            throw new Error("Cross-database table transfer currently supports relational databases only.");
        }
        return coreFor(source).transferTableRows(coreFor(target), {
            sourceTable: payload.sourceTable,
            sourceSchema,
            targetTable: payload.targetTable,
            targetSchema,
            pageSize: pageSize,
            columnMappings,
        });
    });
    ipcMain.handle("database:columns", async (_event, id, table, schema) => {
        if (typeof table !== "string" || !table.trim())
            throw new Error("表名不能为空。");
        return coreFor(await connectionFor(id)).getTableColumns(table, schema);
    });
    ipcMain.handle("database:foreign-keys", async (_event, id, table, schema) => {
        if (typeof table !== "string" || !table.trim())
            throw new Error("表名不能为空。");
        return coreFor(await connectionFor(id)).getTableForeignKeys(table, schema);
    });
    ipcMain.handle("database:table-indexes", async (_event, id, table, schema) => {
        if (typeof table !== "string" || !table.trim())
            throw new Error("表名不能为空。");
        return coreFor(await connectionFor(id)).getTableIndexes(table, schema);
    });
    ipcMain.handle("database:table-partitions", async (_event, id, table, schema) => {
        if (typeof table !== "string" || !table.trim())
            throw new Error("表名不能为空。");
        return catalogFor(await connectionFor(id)).listTablePartitions(table, schema);
    });
    async function withDatabaseQuery(event, id, operationId, action) {
        if (operationId !== undefined && (typeof operationId !== "string" || !operationId.trim() || operationId.length > 128 || activeDatabaseQueries.has(operationId)))
            throw new Error("SQL 查询标识无效或已在运行。");
        const handle = typeof operationId === "string"
            ? activeDatabaseQueries.start({ id: operationId, type: "database-query", senderId: event.sender.id, connectionId: id })
            : undefined;
        const onSenderDestroyed = () => {
            if (handle && typeof operationId === "string") activeDatabaseQueries.cancel(operationId, event.sender.id);
        };
        if (handle) event.sender.once("destroyed", onSenderDestroyed);
        try {
            return await action(handle?.controller.signal);
        }
        finally {
            if (handle && typeof operationId === "string") {
                event.sender.removeListener("destroyed", onSenderDestroyed);
                activeDatabaseQueries.finish(operationId, handle);
            }
        }
    }
    const MAX_CACHED_QUERY_RESULTS = 2;
    const MAX_CACHED_QUERY_BYTES = 384 * 1024 * 1024;
    const MAX_SINGLE_CACHED_RESULT_BYTES = 384 * 1024 * 1024;
    const cachedQueryResults = new Map<string, { result: any; bytes: number }>();
    let cachedQueryTotalBytes = 0;
    function rememberCachedQueryResult(result: any, estimatedBytes: number): string | undefined {
        if (estimatedBytes > MAX_SINGLE_CACHED_RESULT_BYTES) return undefined;
        // Evict older entries first so the latest query result always has headroom.
        while (
            cachedQueryResults.size >= MAX_CACHED_QUERY_RESULTS
            || (cachedQueryResults.size > 0 && cachedQueryTotalBytes + estimatedBytes > MAX_CACHED_QUERY_BYTES)
        ) {
            const oldestKey = cachedQueryResults.keys().next().value;
            if (!oldestKey) break;
            const evicted = cachedQueryResults.get(oldestKey);
            cachedQueryResults.delete(oldestKey);
            if (evicted) cachedQueryTotalBytes = Math.max(0, cachedQueryTotalBytes - evicted.bytes);
        }
        const resultId = crypto.randomUUID();
        cachedQueryResults.set(resultId, { result, bytes: estimatedBytes });
        cachedQueryTotalBytes += estimatedBytes;
        return resultId;
    }
    function deferLargeCellsForGrid(result: any) {
        if (!result || !Array.isArray(result.rows) || result.rows.length === 0) return result;
        let hasDeferred = false;
        let estimatedBytes = 0;
        const lightRows = new Array(result.rows.length);
        for (let r = 0; r < result.rows.length; r += 1) {
            const row = result.rows[r];
            if (!row || typeof row !== "object") {
                lightRows[r] = row;
                continue;
            }
            let rowModified = false;
            let copy: Record<string, unknown> | undefined;
            for (const key of Object.keys(row)) {
                const value = row[key];
                let deferred: { __dbStudioDeferred: true; preview: string; length: number; kind: "text" | "binary" | "spatial" | "mvt" } | undefined;
                if (typeof value === "string") {
                    // V8 stores ASCII/hex WKB strings as 1-byte OneByteStrings.
                    estimatedBytes += value.length;
                    if (value.length > 512) {
                        const head = value.slice(0, 64);
                        const looksSpatial = /^[0-9a-fA-F]{18,}$/.test(head)
                            || /^(?:SRID=\d+;)?\s*(?:POINT|LINESTRING|POLYGON|MULTIPOINT|MULTILINESTRING|MULTIPOLYGON|GEOMETRYCOLLECTION)/i.test(head);
                        deferred = {
                            __dbStudioDeferred: true,
                            preview: `${value.slice(0, 256)}…`,
                            length: value.length,
                            kind: looksSpatial ? "spatial" : "text",
                        };
                    }
                } else if (Buffer.isBuffer(value) || value instanceof Uint8Array) {
                    estimatedBytes += value.byteLength;
                    if (value.byteLength > 256) {
                        const limit = Math.min(value.byteLength, 64);
                        let hex = "0x";
                        for (let i = 0; i < limit; i += 1) hex += value[i]!.toString(16).padStart(2, "0");
                        deferred = {
                            __dbStudioDeferred: true,
                            preview: `${hex}…`,
                            length: value.byteLength,
                            kind: "binary",
                        };
                    }
                } else if (value && typeof value === "object" && value.__dbStudioSpatialPreview === true && typeof value.wktExcerpt === "string") {
                    estimatedBytes += value.wktExcerpt.length + 2048;
                    deferred = {
                        __dbStudioDeferred: true,
                        preview: value.wktExcerpt.length > 256 ? `${value.wktExcerpt.slice(0, 256)}…` : value.wktExcerpt,
                        length: value.wktExcerpt.length,
                        kind: "spatial",
                    };
                } else if (value && typeof value === "object" && value.__dbStudioMvtPreview === true && typeof value.summary === "string") {
                    estimatedBytes += Number(value.byteLength ?? 0) + 512;
                    deferred = {
                        __dbStudioDeferred: true,
                        preview: value.summary,
                        length: Number(value.byteLength ?? 0),
                        kind: "mvt",
                    };
                } else {
                    estimatedBytes += 32;
                }
                if (deferred) {
                    if (!rowModified) {
                        rowModified = true;
                        hasDeferred = true;
                        copy = { ...row };
                    }
                    copy![key] = deferred;
                }
            }
            lightRows[r] = rowModified ? copy : row;
        }
        if (!hasDeferred) return result;
        const resultId = rememberCachedQueryResult(result, estimatedBytes);
        if (!resultId) return result;
        return {
            ...result,
            rows: lightRows,
            resultId,
            deferredLargeValues: true,
        };
    }
    ipcMain.handle("database:vector-search", async (event, id, input, operationId) => {
        return withDatabaseQuery(event, id, operationId, async (signal) => {
            const connection = await connectionFor(id);
            if (!["postgres", "qdrant", "milvus"].includes(connection.engine)) throw new Error("当前连接不支持语义检索。");
            const { embedding } = await readAiModelSettings();
            if (!embedding?.enabled || !embedding.apiKey)
                throw new Error("请先在设置中启用并配置 Embedding 模型。");
            const core = coreFor(connection);
            const columns = await core.getTableColumns(input.table, input.schema);
            const type = columns.find(item => item.name === input.column)?.dataType ?? "";
            const dimensions = pgvectorDimensions(type);
            if (dimensions === undefined && type.toLowerCase() !== "vector")
                throw new Error("请选择有效的向量列。");
            signal?.throwIfAborted();
            const [vector] = await createEmbedding(embedding, input.text, signal);
            if (!vector?.length) throw new Error("Embedding 模型未返回向量。");
            if (connection.engine !== "postgres") {
                if (!vector.every(Number.isFinite) || (dimensions !== undefined && dimensions !== vector.length))
                    throw new Error("Embedding 维度或数值与向量字段不匹配。");
                const request = connection.engine === "qdrant"
                    ? { collection: input.table, query: vector, using: input.column === "(default)" ? undefined : input.column, limit: input.topK }
                    : { collection: input.table, data: [vector], annsField: input.column, limit: input.topK };
                return deferLargeCellsForGrid(await core.query(JSON.stringify(request), [], { signal, preview: true, deferLargeCells: true }));
            }
            const { sql, parameters } = buildPgvectorQuery({ ...input, vector, dimensions });
            const result = await core.query(sql, parameters, { signal, preview: true, deferLargeCells: true });
            return deferLargeCellsForGrid(result);
        });
    });
    ipcMain.handle("database:query", async (event, id, sql, parameters = [], operationId, options) => {
        if (typeof sql !== "string" || !sql.trim())
            throw new Error("SQL 不能为空。");
        return withDatabaseQuery(event, id, operationId, async (signal) => {
            const connection = await connectionFor(id);
            const result = connection.engine === "sqlite" && options?.preview && /^\s*select\b/i.test(sql)
                ? await sqlitePreview(connection.path, sql, parameters, signal ?? new AbortController().signal, options.deferLargeCells)
                : await coreFor(connection).query(sql, parameters, { signal, deferLargeCells: options?.deferLargeCells, preview: options?.preview === true });
            return options?.deferLargeCells === true ? deferLargeCellsForGrid(result) : result;
        });
    });
    ipcMain.handle("database:query:cached-result", async (_event, resultId) => {
        if (typeof resultId !== "string" || !resultId) return null;
        return cachedQueryResults.get(resultId)?.result ?? null;
    });
    ipcMain.handle("database:query:cached-cell", async (_event, resultId, rowIndex, column) => {
        if (typeof resultId !== "string" || !resultId || typeof rowIndex !== "number" || typeof column !== "string") {
            return undefined;
        }
        const cached = cachedQueryResults.get(resultId)?.result;
        const row = cached?.rows?.[rowIndex];
        return row && typeof row === "object" ? row[column] : undefined;
    });
    ipcMain.handle("database:query:export", async (event, id, sql, parameters, operationId) => {
        if (typeof sql !== "string" || !sql.trim())
            throw new Error("SQL 不能为空。");
        return withDatabaseQuery(event, id, operationId, async (signal) => {
            const result = await dialog.showSaveDialog({
                defaultPath: dialogDefaultPath("query-result.ndjson"),
                filters: [{ name: "NDJSON", extensions: ["ndjson"] }],
            });
            if (result.canceled || !result.filePath) return null;
            signal?.throwIfAborted();
            await rememberDialogSelection(result.filePath);
            const core = coreFor(await connectionFor(id));
            const rowCount = await core.exportQueryNdjson(result.filePath, sql, parameters, signal);
            return { path: result.filePath, rowCount };
        });
    });
    ipcMain.handle("database:query:export-geojson-temp", async (event, id, sql, parameters = [], geometryColumn, operationId) => {
        if (typeof sql !== "string" || !sql.trim())
            throw new Error("SQL 不能为空。");
        const tempDir = path.join(os.tmpdir(), "dbstudio-map-print");
        await mkdir(tempDir, { recursive: true });
        const finalPath = path.join(tempDir, `sql_${randomUUID()}.geojsonl`);
        const tmpPath = `${finalPath}.tmp`;
        const GEOJSON_TYPES = new Set(["Point", "LineString", "Polygon", "MultiPoint", "MultiLineString", "MultiPolygon", "GeometryCollection"]);

        async function drainCellValue(value: unknown, signal?: AbortSignal): Promise<unknown> {
            if (!isQueryStreamCell(value)) return value;
            try {
                if (value.encoding === "utf8") {
                    const decoder = new TextDecoder("utf-8");
                    let out = "";
                    for await (const chunk of value.stream) {
                        if (signal?.aborted) throw new Error("Query streaming was cancelled.");
                        out += typeof chunk === "string" ? chunk : decoder.decode(chunk, { stream: true });
                    }
                    out += decoder.decode();
                    return out;
                }
                const chunks: Buffer[] = [];
                for await (const chunk of value.stream) {
                    if (signal?.aborted) throw new Error("Query streaming was cancelled.");
                    chunks.push(typeof chunk === "string" ? Buffer.from(chunk, "utf8") : Buffer.from(chunk));
                }
                return Buffer.concat(chunks);
            } finally {
                value.destroy();
            }
        }

        function normalizeGeometry(geom: any): any {
            if (!geom || typeof geom !== "object" || !GEOJSON_TYPES.has(geom.type)) return null;
            if (geom.type === "GeometryCollection") {
                const rawChildren = Array.isArray(geom.geometries) ? geom.geometries : (Array.isArray(geom.coordinates) ? geom.coordinates : null);
                if (!rawChildren) return null;
                const geometries = rawChildren.map(normalizeGeometry).filter(Boolean);
                return geometries.length > 0 ? { type: "GeometryCollection", geometries } : null;
            }
            if (!Array.isArray(geom.coordinates)) return null;
            return { type: geom.type, coordinates: geom.coordinates };
        }

        function decodeBufferGeometry(buf: Buffer): any {
            if (buf.length < 5) return null;
            try {
                if (buf.length >= 13 && buf[0] === 0x47 && buf[1] === 0x50) {
                    const gpkg = decodeGeoPackageGeometry(buf);
                    if (gpkg?.wkb) return normalizeGeometry(parseWkbToGeojson(Buffer.from(gpkg.wkb)).geometry);
                }
            } catch { /* fall through */ }
            try {
                if (isSpatiaLiteGeometryBlob(buf)) {
                    const sp = decodeSpatiaLiteGeometry(buf);
                    if (sp?.wkb) return normalizeGeometry(parseWkbToGeojson(Buffer.from(sp.wkb)).geometry);
                }
            } catch { /* fall through */ }
            try {
                return normalizeGeometry(parseWkbToGeojson(buf).geometry);
            } catch { /* fall through */ }
            // MySQL ST_GeomFromText / geometry columns return 4-byte LE SRID + WKB
            if (buf.length >= 9 && (buf[4] === 0 || buf[4] === 1)) {
                try {
                    return normalizeGeometry(parseWkbToGeojson(buf.subarray(4)).geometry);
                } catch { /* fall through */ }
            }
            return null;
        }

        function decodeSpatialValue(raw: unknown): any {
            if (raw === null || raw === undefined) return null;
            if (isSpatialPreviewValue(raw)) return normalizeGeometry(raw.geometry);
            if (typeof raw === "object") {
                const obj = raw as Record<string, unknown>;
                if (obj.kind === "db-studio-spatial-wkb" && obj.wkb instanceof Uint8Array) {
                    return decodeBufferGeometry(Buffer.from(obj.wkb.buffer, obj.wkb.byteOffset, obj.wkb.byteLength));
                }
                if (obj.type === "Buffer" && Array.isArray(obj.data)) {
                    return decodeBufferGeometry(Buffer.from(obj.data));
                }
                if (Buffer.isBuffer(raw)) return decodeBufferGeometry(raw);
                if (raw instanceof Uint8Array) return decodeBufferGeometry(Buffer.from(raw.buffer, raw.byteOffset, raw.byteLength));
                if (obj.type === "Feature" && obj.geometry) return normalizeGeometry(obj.geometry);
                return normalizeGeometry(obj);
            }
            if (typeof raw === "string") {
                const trimmed = raw.trim();
                if (!trimmed) return null;
                if (trimmed.startsWith("{")) {
                    try {
                        const parsed = JSON.parse(trimmed);
                        if (parsed && typeof parsed === "object") {
                            if (parsed.type === "Feature" && parsed.geometry) return normalizeGeometry(parsed.geometry);
                            const g = normalizeGeometry(parsed);
                            if (g) return g;
                        }
                    } catch { /* fall through */ }
                }
                const hex = trimmed.startsWith("0x") || trimmed.startsWith("0X") ? trimmed.slice(2) : trimmed;
                if (hex.length >= 18 && hex.length % 2 === 0 && /^[0-9a-fA-F]+$/.test(hex)) {
                    const g = decodeBufferGeometry(Buffer.from(hex, "hex"));
                    if (g) return g;
                }
                const wkt = parseWktGeometry(trimmed);
                if (wkt) return normalizeGeometry(wkt.geometry);
            }
            return null;
        }

        function sanitizeProp(val: unknown): unknown {
            if (val === undefined || typeof val === "function" || typeof val === "symbol") return undefined;
            if (val === null || typeof val === "string" || typeof val === "number" || typeof val === "boolean") return val;
            if (typeof val === "bigint") return val.toString();
            if (val instanceof Date) return Number.isFinite(val.getTime()) ? val.toISOString() : null;
            if (Buffer.isBuffer(val) || val instanceof Uint8Array) return `<binary ${val.byteLength} bytes>`;
            return val;
        }

        return withDatabaseQuery(event, id, operationId, async (signal) => {
            const core = coreFor(await connectionFor(id));
            const output = createWriteStream(tmpPath, { flags: "w", encoding: "utf8" });
            const flushed = finished(output);
            void flushed.catch(() => undefined);
            let rowCount = 0;
            let skippedRows = 0;
            let activeGeomCol = typeof geometryColumn === "string" && geometryColumn.trim() ? geometryColumn.trim() : "";

            try {
                await once(output, "open");
                signal?.throwIfAborted();
                for await (const batch of core.queryStream(sql, Array.isArray(parameters) ? parameters : [], {
                    batchSize: 100,
                    allowBufferedFallback: true,
                    signal,
                })) {
                    for (const row of batch.rows) {
                        signal?.throwIfAborted();
                        const drainedEntries = await Promise.all(
                            Object.entries(row).map(async ([k, v]) => [k, await drainCellValue(v, signal)] as const),
                        );
                        let geom: any = null;
                        if (activeGeomCol) {
                            const match = drainedEntries.find(([k]) => k === activeGeomCol);
                            if (match) geom = decodeSpatialValue(match[1]);
                        } else {
                            for (const [k, v] of drainedEntries) {
                                const decoded = decodeSpatialValue(v);
                                if (decoded) {
                                    activeGeomCol = k;
                                    geom = decoded;
                                    break;
                                }
                            }
                        }
                        if (!geom) {
                            skippedRows += 1;
                            continue;
                        }
                        const properties: Record<string, unknown> = {};
                        for (const [k, v] of drainedEntries) {
                            if (k === activeGeomCol) continue;
                            const clean = sanitizeProp(v);
                            if (clean !== undefined) properties[k] = clean;
                        }
                        const line = JSON.stringify({ type: "Feature", geometry: geom, properties }) + "\n";
                        if (!output.write(line)) {
                            await once(output, "drain");
                        }
                        rowCount += 1;
                    }
                }
                output.end();
                await flushed;
                signal?.throwIfAborted();
                await rename(tmpPath, finalPath);
                return { path: finalPath, rowCount, skippedRows };
            } catch (err) {
                output.destroy();
                await flushed.catch(() => undefined);
                await unlink(tmpPath).catch(() => undefined);
                await unlink(finalPath).catch(() => undefined);
                throw err;
            }
        });
    });
    ipcMain.handle("database:update-rows", async (_event, id, input) => {
        const isRecord = (value) => Boolean(value && typeof value === "object" && !Array.isArray(value)
            && Object.getPrototypeOf(value) === Object.prototype);
        const isScalar = (value, allowDate) => value === null || typeof value === "string" || typeof value === "boolean"
            || typeof value === "number" && Number.isFinite(value)
            || allowDate && value instanceof Date && Number.isFinite(value.getTime());
        if (!isRecord(input) || typeof input.schema !== "string" || !input.schema.trim() || input.schema.length > 400
            || typeof input.table !== "string" || !input.table.trim() || input.table.length > 400
            || !Array.isArray(input.changes) || input.changes.length === 0 || input.changes.length > 100) {
            throw new Error("表格更新必须包含有效的 schema、表名和 1 到 100 行修改。");
        }
        let textValueLength = 0;
        const changes = input.changes.map((entry) => {
            if (!isRecord(entry) || !isRecord(entry.primaryKeyValues) || !isRecord(entry.values)
                || !Object.keys(entry.primaryKeyValues).length || Object.keys(entry.primaryKeyValues).length > 256
                || !Object.keys(entry.values).length || Object.keys(entry.values).length > 256) {
                throw new Error("每行修改都必须包含主键值和至少一个字段值。");
            }
            for (const record of [entry.primaryKeyValues, entry.values]) {
                for (const [name, value] of Object.entries(record)) {
                    if (!name || name.length > 400 || !isScalar(value, record === entry.primaryKeyValues)) {
                        throw new Error("行定位值和字段值只能使用有效标量。");
                    }
                    if (typeof value === "string") {
                        textValueLength += value.length;
                        if (textValueLength > 1_000_000)
                            throw new Error("单次表格更新的文本内容不能超过 1 MB。");
                    }
                }
            }
            return { primaryKeyValues: entry.primaryKeyValues, values: entry.values };
        });
        const connection = await connectionFor(id);
        if (connection.engine === "mongodb")
            throw new Error("MongoDB 文档不能通过 SQL 表格编辑器修改。");
        return coreFor(connection).updateTableRows(connection.engine, input.schema, input.table, changes);
    });
    ipcMain.handle("query-history:list", async () => {
        await queryHistoryMutationQueue;
        return readQueryHistorySnapshot();
    });
    ipcMain.handle("query-history:record", async (_event, input) => mutateQueryHistory((snapshot) => appendQueryHistory(snapshot, input)));
    ipcMain.handle("query-history:clear", async (_event, connectionId) => {
        if (connectionId !== undefined && (typeof connectionId !== "string" || !connectionId.trim() || connectionId.length > 200)) {
            throw new Error("查询历史连接标识无效。");
        }
        return mutateQueryHistory((snapshot) => clearQueryHistory(snapshot, connectionId));
    });
    ipcMain.handle("query-history:favorite:save", async (_event, input) => mutateQueryHistory((snapshot) => upsertQueryFavorite(snapshot, input)));
    ipcMain.handle("query-history:favorite:remove", async (_event, id) => {
        if (typeof id !== "string" || !id.trim() || id.length > 120)
            throw new Error("查询收藏标识无效。");
        return mutateQueryHistory((snapshot) => removeQueryFavorite(snapshot, id));
    });
    ipcMain.handle("query-history:set-retention", async (_event, retention) => mutateQueryHistory((snapshot) => setQueryHistoryRetention(snapshot, retention)));
    ipcMain.handle("database:export-table", async (_event, id, table, schema, options) => {
        if (typeof table !== "string" || !table.trim())
            throw new Error("表名不能为空。");
        const explicitDelimiter = typeof options?.delimiter === "string" ? options.delimiter : undefined;
        const includeHeader = options?.includeHeader !== false;
        const defaultExt = explicitDelimiter === "\t"
            ? "tsv"
            : explicitDelimiter && explicitDelimiter !== "," && explicitDelimiter !== ";"
                ? "txt"
                : "csv";
        const safeName = table.replace(/[<>:"/\\|?*\x00-\x1f]/g, "_") || "table";
        const result = await dialog.showSaveDialog({
            defaultPath: dialogDefaultPath(`${safeName}.${defaultExt}`),
            filters: [
                { name: "CSV 表格", extensions: ["csv"] },
                { name: "TSV 制表符文本", extensions: ["tsv"] },
                { name: "分隔符文本文件", extensions: ["txt"] },
                { name: "JSON 数据", extensions: ["json"] },
                { name: "Excel 工作簿", extensions: ["xlsx"] },
            ],
        });
        if (result.canceled || !result.filePath)
            return null;
        await rememberDialogSelection(result.filePath);
        const extension = path.extname(result.filePath).toLowerCase();
        if (extension && ![".csv", ".tsv", ".txt", ".json", ".xlsx"].includes(extension)) {
            throw new Error("导出文件扩展名必须是 .csv、.tsv、.txt、.json 或 .xlsx。");
        }
        const format = extension === ".json"
            ? "json"
            : extension === ".xlsx"
                ? "xlsx"
                : extension === ".tsv"
                    ? "tsv"
                    : extension === ".txt"
                        ? "txt"
                        : "csv";
        const rows = await coreFor(await connectionFor(id)).exportTable(table, schema);
        if (format === "xlsx") {
            await writeFile(result.filePath, await queryResultToXlsx(rows));
        }
        else if (format === "json") {
            const content = `${JSON.stringify({ columns: rows.columns, rows: rows.rows, rowCount: rows.rowCount }, null, 2)}\n`;
            await writeFile(result.filePath, content, "utf8");
        }
        else {
            const delimiter = explicitDelimiter ?? (format === "tsv" ? "\t" : ",");
            const content = `\uFEFF${queryResultToCsv(rows, { nullValue: "\\N", delimiter, includeHeader })}\n`;
            await writeFile(result.filePath, content, "utf8");
        }
        return { path: result.filePath, format, rowCount: rows.rowCount, columnCount: rows.columns.length };
    });
    ipcMain.handle("database:import-table", async (_event, id, table, schema, options) => {
        if (typeof table !== "string" || !table.trim())
            throw new Error("表名不能为空。");
        const explicitDelimiter = typeof options?.delimiter === "string" ? options.delimiter : undefined;
        const selection = await dialog.showOpenDialog({
            defaultPath: dialogDefaultPath(),
            properties: ["openFile"],
            filters: [
                { name: "文本、JSON 或 Excel 数据", extensions: ["csv", "tsv", "txt", "json", "xlsx"] },
                { name: "分隔符文本 (CSV / TSV / TXT)", extensions: ["csv", "tsv", "txt"] },
                { name: "JSON", extensions: ["json"] },
                { name: "Excel", extensions: ["xlsx"] },
            ],
        });
        if (selection.canceled || !selection.filePaths[0])
            return null;
        const file = selection.filePaths[0];
        await rememberDialogSelection(file);
        const extension = path.extname(file).toLowerCase();
        if (![".csv", ".tsv", ".txt", ".json", ".xlsx"].includes(extension)) {
            throw new Error("仅支持 CSV、TSV、TXT、JSON 或 XLSX 文件。");
        }
        const core = coreFor(await connectionFor(id));
        const delimiter = explicitDelimiter ?? (extension === ".tsv" ? "\t" : ",");
        const imported = extension === ".xlsx"
            ? await core.importTableWorkbook(table, await readFile(file), schema)
            : await core.importRows(
                table,
                parseTabularData(await readFile(file, "utf8"), extension === ".json" ? "json" : "csv", { delimiter }),
                schema,
            );
        return { path: file, ...imported };
    });
    ipcMain.handle("database:import-table-new", async (_event, id, table, schema, options) => {
        if (typeof table !== "string" || !table.trim())
            throw new Error("表名不能为空。");
        if (schema !== undefined && (typeof schema !== "string" || !schema.trim()))
            throw new Error("Schema 名称不能为空。");
        const explicitDelimiter = typeof options?.delimiter === "string" ? options.delimiter : undefined;
        const selection = await dialog.showOpenDialog({
            defaultPath: dialogDefaultPath(),
            properties: ["openFile"],
            filters: [
                { name: "文本、JSON 或 Excel 数据", extensions: ["csv", "tsv", "txt", "json", "xlsx"] },
                { name: "分隔符文本 (CSV / TSV / TXT)", extensions: ["csv", "tsv", "txt"] },
                { name: "JSON", extensions: ["json"] },
                { name: "Excel", extensions: ["xlsx"] },
            ],
        });
        if (selection.canceled || !selection.filePaths[0])
            return null;
        const file = selection.filePaths[0];
        await rememberDialogSelection(file);
        const extension = path.extname(file).toLowerCase();
        if (![".csv", ".tsv", ".txt", ".json", ".xlsx"].includes(extension)) {
            throw new Error("仅支持 CSV、TSV、TXT、JSON 或 XLSX 文件。");
        }
        const core = coreFor(await connectionFor(id));
        const delimiter = explicitDelimiter ?? (extension === ".tsv" ? "\t" : ",");
        const imported = extension === ".xlsx"
            ? await core.importWorkbookToNewTable(table, await readFile(file), schema)
            : await core.createTableFromRows(
                table,
                parseTabularData(await readFile(file, "utf8"), extension === ".json" ? "json" : "csv", { delimiter }),
                schema,
            );
        return { path: file, ...imported };
    });
    ipcMain.handle("mongo:databases", async (_event, id) => mongoFor(await connectionFor(id)).listDatabases());
    ipcMain.handle("mongo:collections", async (_event, id, database) => {
        if (typeof database !== "string" || !database.trim())
            throw new Error("MongoDB 数据库名不能为空。");
        return mongoFor(await connectionFor(id)).listCollections(database);
    });
    ipcMain.handle("mongo:indexes", async (_event, id, database, collection) => {
        if (typeof database !== "string" || !database.trim())
            throw new Error("MongoDB 数据库名不能为空。");
        if (typeof collection !== "string" || !collection.trim())
            throw new Error("MongoDB Collection 名称不能为空。");
        return mongoFor(await connectionFor(id)).listIndexes(database, collection);
    });
    ipcMain.handle("mongo:create-2dsphere-index", async (_event, id, database, collection, field) => {
        if (typeof database !== "string" || !database.trim())
            throw new Error("MongoDB 数据库名不能为空。");
        if (typeof collection !== "string" || !collection.trim())
            throw new Error("MongoDB Collection 名称不能为空。");
        if (typeof field !== "string" || !field.trim())
            throw new Error("GeoJSON Geometry 字段名不能为空。");
        return mongoFor(await connectionFor(id)).createTwoDSphereIndex(database, collection, field);
    });
    ipcMain.handle("mongo:find", async (_event, id, database, collection, options = {}) => {
        if (typeof database !== "string" || !database.trim())
            throw new Error("MongoDB 数据库名不能为空。");
        if (typeof collection !== "string" || !collection.trim())
            throw new Error("MongoDB Collection 名称不能为空。");
        return mongoFor(await connectionFor(id)).findDocumentsPreview(database, collection, options);
    });
    ipcMain.handle("mongo:delete-document", async (_event, id, database, collection, filterJson) => {
        if (typeof database !== "string" || !database.trim())
            throw new Error("MongoDB 数据库名不能为空。");
        if (typeof collection !== "string" || !collection.trim())
            throw new Error("MongoDB Collection 名称不能为空。");
        if (typeof filterJson !== "string" || !filterJson.trim())
            throw new Error("MongoDB 删除条件不能为空。");
        return mongoFor(await connectionFor(id)).deleteDocument(database, collection, filterJson);
    });
    ipcMain.handle("mongo:replace-document", async (_event, id, database, collection, filterJson, replacementJson) => {
        if (typeof database !== "string" || !database.trim())
            throw new Error("MongoDB 数据库名不能为空。");
        if (typeof collection !== "string" || !collection.trim())
            throw new Error("MongoDB Collection 名称不能为空。");
        if (typeof filterJson !== "string" || !filterJson.trim())
            throw new Error("MongoDB 替换条件不能为空。");
        if (typeof replacementJson !== "string" || !replacementJson.trim())
            throw new Error("MongoDB 文档不能为空。");
        return mongoFor(await connectionFor(id)).replaceDocument(database, collection, filterJson, replacementJson);
    });
    ipcMain.handle("mongo:aggregate", async (_event, id, database, collection, pipeline, limit = 100) => {
        if (typeof database !== "string" || !database.trim())
            throw new Error("MongoDB 数据库名不能为空。");
        if (typeof collection !== "string" || !collection.trim())
            throw new Error("MongoDB Collection 名称不能为空。");
        return mongoFor(await connectionFor(id)).aggregateDocumentsPreview(database, collection, pipeline, limit);
    });
    ipcMain.handle("mongo:import", async (_event, id, database, collection) => {
        if (typeof database !== "string" || !database.trim())
            throw new Error("MongoDB 数据库名不能为空。");
        if (typeof collection !== "string" || !collection.trim())
            throw new Error("MongoDB Collection 名称不能为空。");
        const selection = await dialog.showOpenDialog({
            defaultPath: dialogDefaultPath(),
            properties: ["openFile"],
            filters: [{ name: "JSON / Extended JSON", extensions: ["json", "ejson"] }, { name: "所有文件", extensions: ["*"] }],
        });
        if (selection.canceled || !selection.filePaths[0])
            return null;
        const file = selection.filePaths[0];
        await rememberDialogSelection(file);
        const insertedCount = await mongoFor(await connectionFor(id)).importJson(database, collection, await readFile(file, "utf8"));
        return { path: file, insertedCount };
    });
    ipcMain.handle("mongo:export", async (_event, id, database, collection, filter) => {
        if (typeof database !== "string" || !database.trim())
            throw new Error("MongoDB 数据库名不能为空。");
        if (typeof collection !== "string" || !collection.trim())
            throw new Error("MongoDB Collection 名称不能为空。");
        const result = await dialog.showSaveDialog({
            defaultPath: dialogDefaultPath(`${collection.replace(/[<>:\"/\\\\|?*\\x00-\\x1f]/g, "_") || "documents"}.json`),
            filters: [{ name: "JSON / Extended JSON", extensions: ["json"] }],
        });
        if (result.canceled || !result.filePath)
            return null;
        await rememberDialogSelection(result.filePath);
        const documentCount = await mongoFor(await connectionFor(id)).exportToFile(
            database, collection, result.filePath, { filter, limit: 100_000 }, { format: "json" },
        );
        return { path: result.filePath, documentCount };
    });
    ipcMain.handle("mongo:geo-import", async (_event, id, database, collection, geometryField = "geometry") => {
        if (typeof database !== "string" || !database.trim())
            throw new Error("MongoDB 数据库名不能为空。");
        if (typeof collection !== "string" || !collection.trim())
            throw new Error("MongoDB Collection 名称不能为空。");
        const selection = await dialog.showOpenDialog({
            defaultPath: dialogDefaultPath(),
            properties: ["openFile"],
            filters: [{ name: "GeoJSON", extensions: ["geojson", "json"] }, { name: "所有文件", extensions: ["*"] }],
        });
        if (selection.canceled || !selection.filePaths[0])
            return null;
        const file = selection.filePaths[0];
        await rememberDialogSelection(file);
        const insertedCount = await mongoFor(await connectionFor(id)).importGeoJson(database, collection, await readFile(file, "utf8"), geometryField);
        return { path: file, insertedCount };
    });
    ipcMain.handle("mongo:geo-export", async (_event, id, database, collection, geometryField = "geometry", filter) => {
        if (typeof database !== "string" || !database.trim())
            throw new Error("MongoDB 数据库名不能为空。");
        if (typeof collection !== "string" || !collection.trim())
            throw new Error("MongoDB Collection 名称不能为空。");
        const result = await dialog.showSaveDialog({
            defaultPath: dialogDefaultPath(`${collection.replace(/[<>:"/\\|?*\x00-\x1f]/g, "_") || "features"}.geojson`),
            filters: [{ name: "GeoJSON", extensions: ["geojson"] }],
        });
        if (result.canceled || !result.filePath)
            return null;
        await rememberDialogSelection(result.filePath);
        const featureCount = await mongoFor(await connectionFor(id)).exportToFile(
            database, collection, result.filePath, { filter, limit: 100_000 }, { format: "geojson", geometryField },
        );
        return { path: result.filePath, featureCount };
    });
    ipcMain.handle("bi:list", async () => biWidgets);
    ipcMain.handle("bi:chart", async (_event, id) => {
        const saved = biWidgets.find((widget) => widget.id === id);
        if (!saved) throw new Error("图表不存在或已删除。");
        const widget = validateWidget(saved);
        const connection = await connectionFor(widget.connectionId);
        const chart = createChartAccumulator(widget.xField, widget.yFields, widget.aggregation);
        const result = await coreFor(connection).query(widget.sql, [], {
            rowCollector: {
                ...chart, fields: widget.aggregation === "count" ? [widget.xField] : [widget.xField, ...widget.yFields],
            },
        });
        for (const row of result.rows) chart.add(row);
        return chart.finish();
    });
    ipcMain.handle("bi:save", async (_event, input) => {
        const widget = validateWidget(input ?? {});
        const index = biWidgets.findIndex((item) => item.id === widget.id);
        if (index >= 0) biWidgets[index] = widget; else biWidgets.push(widget);
        await saveWidgets(dataDirectory, biWidgets);
        return biWidgets;
    });
    ipcMain.handle("bi:remove", async (_event, id) => {
        biWidgets = biWidgets.filter((widget) => widget.id !== id);
        await saveWidgets(dataDirectory, biWidgets);
        return biWidgets;
    });
    ipcMain.handle("automation:list", async () => automationJobs);
    ipcMain.handle("automation:save", async (_event, input) => {
        const job = validateJob(input ?? {});
        const index = automationJobs.findIndex((item) => item.id === job.id);
        if (index >= 0) automationJobs[index] = job; else automationJobs.push(job);
        await persistAutomation();
        return automationJobs;
    });
    ipcMain.handle("automation:remove", async (_event, id) => {
        automationJobs = automationJobs.filter((job) => job.id !== id);
        await persistAutomation();
        return automationJobs;
    });
    ipcMain.handle("automation:run", async (_event, id) => {
        const job = automationJobs.find((item) => item.id === id);
        if (!job) throw new Error("任务不存在。");
        await executeAutomationJob(job);
        return job;
    });
    ipcMain.handle("designer:preview", async (_event, id, schema, mode, table) => {
        const connection = await connectionFor(id);
        if (connection.engine === "mongodb")
            throw new Error("MongoDB 不支持关系表设计器。");
        let existing: string[] = [];
        if (mode === "alter")
            existing = (await coreFor(connection).getTableColumns(table.name, schema)).map((column) => column.name);
        return buildDesignerSql(connection.engine, schema, mode, table, existing);
    });
    ipcMain.handle("designer:apply", async (_event, id, statements) => {
        const connection = await connectionFor(id);
        if (connection.engine === "mongodb")
            throw new Error("MongoDB 不支持关系表设计器。");
        return coreFor(connection).applySchemaStatements(statements);
    });
    ipcMain.handle("backup:create", async (_event, id, schema, options) => {
        const connection = await connectionFor(id);
        if (connection.engine === "mongodb")
            throw new Error("MongoDB 请使用集合导出工具进行备份。");
        const result = await coreFor(connection).createBackup(schema, options ?? {});
        const save = await dialog.showSaveDialog({
            defaultPath: dialogDefaultPath(`${connection.name}-${schema}-backup.sql`),
            filters: [{ name: "SQL 备份", extensions: ["sql"] }],
        });
        if (save.canceled || !save.filePath) return null;
        await rememberDialogSelection(save.filePath);
        await writeFile(save.filePath, result.sql, "utf8");
        return { path: save.filePath, tableCount: result.tableCount, rowCount: result.rowCount };
    });
    ipcMain.handle("backup:restore", async (_event, id, sql) => {
        const connection = await connectionFor(id);
        if (connection.engine === "mongodb")
            throw new Error("MongoDB 不支持 SQL 备份恢复。");
        return coreFor(connection).restoreBackup(sql);
    });
    ipcMain.handle("sync:preview", async (_event, sourceId, sourceSchema, targetId, targetSchema, options) => {
        const [sourceConnection, targetConnection] = await Promise.all([connectionFor(sourceId), connectionFor(targetId)]);
        if (sourceConnection.engine === "mongodb" || targetConnection.engine === "mongodb")
            throw new Error("MongoDB 不支持结构同步。");
        const [source, target] = await Promise.all([
            coreFor(sourceConnection).readSchemaSnapshot(sourceSchema),
            coreFor(targetConnection).readSchemaSnapshot(targetSchema),
        ]);
        return diffSchemaSnapshots(source, target, options ?? {});
    });
    ipcMain.handle("sync:data-preview", async (_event, sourceId, sourceSchema, sourceTable, targetId, targetSchema, targetTable, count = true) => {
        const [sourceConnection, targetConnection] = await Promise.all([connectionFor(sourceId), connectionFor(targetId)]);
        if (sourceConnection.engine === "mongodb" || targetConnection.engine === "mongodb")
            throw new Error("MongoDB 不支持关系表数据同步。");
        const [source, target] = await Promise.all([
            coreFor(sourceConnection).tableSnapshot(sourceSchema, sourceTable, count),
            coreFor(targetConnection).tableSnapshot(targetSchema, targetTable, count),
        ]);
        return { source, target };
    });
    ipcMain.handle("sync:data-run", async (_event, sourceId, sourceSchema, sourceTable, targetId, targetSchema, targetTable, mode, pageSize) => {
        const [sourceConnection, targetConnection] = await Promise.all([connectionFor(sourceId), connectionFor(targetId)]);
        if (sourceConnection.engine === "mongodb" || targetConnection.engine === "mongodb")
            throw new Error("MongoDB 不支持关系表数据同步。");
        return coreFor(sourceConnection).transferTableRows(coreFor(targetConnection), {
            sourceTable, sourceSchema, targetTable, targetSchema,
            mode: mode ?? "append", pageSize: pageSize ?? 250,
        });
    });
    ipcMain.handle("sync:apply", async (_event, id, statements) => {
        const connection = await connectionFor(id);
        if (connection.engine === "mongodb")
            throw new Error("MongoDB 不支持结构同步。");
        return coreFor(connection).applySchemaStatements(statements);
    });
    ipcMain.handle("gis:inspect", async (_event, file, options = {}) => CoreService.fromEnvironment().inspectGisFile(file, options));
    ipcMain.handle("gis:preview", async (_event, file, options = {}) => CoreService.fromEnvironment().previewGisAttributes(file, options));
    ipcMain.handle("gis:validate", async (_event, file, options = {}) => CoreService.fromEnvironment().checkGisGeometry(file, options));
    ipcMain.handle("gis:inspect-table", async (_event, id, table) => {
        if (!table.trim())
            throw new Error("请输入空间源表名。");
        const connection = await connectionFor(id);
        const core = coreFor(connection);
        if (connection.engine === "sqlite")
            return core.inspectSqliteGisTable(table);
        return core.inspectPostgresGisTable(table);
    });
    ipcMain.handle("gis:import", async (event, id, file, table, options = {}, operationId) => {
        if (!table.trim())
            throw new Error("请输入目标表名。");
        if (typeof operationId !== "string" || operationId.length > 128 || activeGisOperations.has(operationId)) {
            throw new Error("GIS 操作标识无效或已在运行。");
        }
        const operationType = "gis-import";
        const handle = activeGisOperations.start({ id: operationId, type: operationType, senderId: event.sender.id, connectionId: id });
        const controller = handle.controller;
        try {
            const connection = await connectionFor(id);
            const core = coreFor(connection);
            if (options.spatialColumnType !== undefined
                && options.spatialColumnType !== "geometry" && options.spatialColumnType !== "geography") {
                throw new Error("SQL Server spatial column type must be geometry or geography.");
            }
            if (options.spatialColumnType !== undefined && connection.engine !== "sqlserver") {
                throw new Error("SQL Server spatial column type can only be selected for SQL Server imports.");
            }
            if (options.createSpatialIndex !== undefined && typeof options.createSpatialIndex !== "boolean") {
                throw new Error("Spatial-index option must be a boolean.");
            }
            if (options.initializeSpatialite !== undefined && typeof options.initializeSpatialite !== "boolean") {
                throw new Error("SpatiaLite initialization option must be a boolean.");
            }
            if (options.acceptGarbledText !== undefined && typeof options.acceptGarbledText !== "boolean") {
                throw new Error("Garbled-text confirmation option must be a boolean.");
            }
            if (options.initializeSpatialite && connection.engine !== "sqlite") {
                throw new Error("SpatiaLite initialization is only supported for SQLite GIS imports.");
            }
            if (options.createSpatialIndex && !["postgres", "sqlite", "oracle", "mysql", "mariadb", "sqlserver"].includes(connection.engine)) {
                throw new Error("Spatial-index creation is currently available for PostgreSQL/PostGIS, SQLite/SpatiaLite, Oracle, MySQL, MariaDB, and SQL Server GIS imports.");
            }
            const operationOptions = {
                signal: controller.signal,
                onProgress: (percent) => { if (!event.sender.isDestroyed())
                    event.sender.send("gis:progress", { operationId, percent }); },
            };
            let report;
            if (connection.engine === "sqlite") {
                report = await core.importGisToSqlite(file, table, {
                    mode: options.mode,
                    sourceLayer: options.sourceLayer,
                    sourceCrs: options.sourceCrs,
                    targetCrs: options.targetCrs,
                    coordinateOperation: options.coordinateOperation,
                    fieldMappings: options.fieldMappings,
                    spatialFilter: options.spatialFilter,
                    makeValid: options.makeValid,
                    sourceEncoding: options.sourceEncoding,
                    acceptGarbledText: options.acceptGarbledText,
                    zipFilenameEncoding: options.zipFilenameEncoding,
                    replaceIncompleteUtf8Tails: options.replaceIncompleteUtf8Tails,
                    createSpatialIndex: options.createSpatialIndex,
                    initializeSpatialite: options.initializeSpatialite,
                }, operationOptions);
            }
            else if (connection.engine === "mysql" || connection.engine === "mariadb") {
                report = await core.importGisToMysqlFamily(file, table, connection.database ?? "", {
                    mode: options.mode,
                    sourceLayer: options.sourceLayer,
                    sourceCrs: options.sourceCrs,
                    targetCrs: options.targetCrs,
                    coordinateOperation: options.coordinateOperation,
                    fieldMappings: options.fieldMappings,
                    spatialFilter: options.spatialFilter,
                    makeValid: options.makeValid,
                    sourceEncoding: options.sourceEncoding,
                    acceptGarbledText: options.acceptGarbledText,
                    zipFilenameEncoding: options.zipFilenameEncoding,
                    replaceIncompleteUtf8Tails: options.replaceIncompleteUtf8Tails,
                    geometryColumn: options.geometryColumn,
                    createSpatialIndex: options.createSpatialIndex,
                }, operationOptions);
            }
            else if (connection.engine === "sqlserver") {
                const parts = table.split(".");
                if (parts.length > 2 || parts.some((part) => !part.trim())) {
                    throw new Error("SQL Server GIS target must be a table name or schema.table.");
                }
                const targetSchema = parts.length === 2 ? parts[0] : "dbo";
                const targetTable = parts.length === 2 ? parts[1] : parts[0];
                report = await core.importGisToSqlServer(file, targetTable, targetSchema, {
                    mode: options.mode,
                    sourceLayer: options.sourceLayer,
                    sourceCrs: options.sourceCrs,
                    targetCrs: options.targetCrs,
                    coordinateOperation: options.coordinateOperation,
                    fieldMappings: options.fieldMappings,
                    spatialFilter: options.spatialFilter,
                    makeValid: options.makeValid,
                    sourceEncoding: options.sourceEncoding,
                    acceptGarbledText: options.acceptGarbledText,
                    zipFilenameEncoding: options.zipFilenameEncoding,
                    replaceIncompleteUtf8Tails: options.replaceIncompleteUtf8Tails,
                    geometryColumn: options.geometryColumn,
                    spatialColumnType: options.spatialColumnType,
                    createSpatialIndex: options.createSpatialIndex,
                }, operationOptions);
            }
            else if (connection.engine === "oracle") {
                const parts = table.split(".");
                if (parts.length !== 2 || parts.some((part) => !part.trim())) {
                    throw new Error("Oracle GIS target must use the form schema.table.");
                }
                report = await core.importGisToOracle(file, parts[1], parts[0], {
                    mode: options.mode,
                    sourceLayer: options.sourceLayer,
                    sourceCrs: options.sourceCrs,
                    targetCrs: options.targetCrs,
                    coordinateOperation: options.coordinateOperation,
                    fieldMappings: options.fieldMappings,
                    spatialFilter: options.spatialFilter,
                    makeValid: options.makeValid,
                    sourceEncoding: options.sourceEncoding,
                    acceptGarbledText: options.acceptGarbledText,
                    zipFilenameEncoding: options.zipFilenameEncoding,
                    replaceIncompleteUtf8Tails: options.replaceIncompleteUtf8Tails,
                    geometryColumn: options.geometryColumn,
                    createSpatialIndex: options.createSpatialIndex,
                }, operationOptions);
            }
            else {
                report = await core.importGisToPostgres(file, table, options, operationOptions);
            }
            return { ok: true, report };
        }
        catch (error) {
            if (error instanceof GisOperationError)
                return { ok: false, error: error.message, report: error.report };
            throw error;
        }
        finally {
            activeGisOperations.finish(operationId, handle);
        }
    });
    ipcMain.handle("gis:export", async (event, id, table, output, options = {}, operationId) => {
        if (!table.trim())
            throw new Error("请输入源表名。");
        if (typeof operationId !== "string" || operationId.length > 128 || activeGisOperations.has(operationId)) {
            throw new Error("GIS 操作标识无效或已在运行。");
        }
        const operationType = "gis-export";
        const handle = activeGisOperations.start({ id: operationId, type: operationType, senderId: event.sender.id, connectionId: id });
        const controller = handle.controller;
        try {
            const connection = await connectionFor(id);
            const core = coreFor(connection);
            const operationOptions = {
                signal: controller.signal,
                onProgress: (percent) => { if (!event.sender.isDestroyed())
                    event.sender.send("gis:progress", { operationId, percent }); },
            };
            if (connection.engine === "sqlite") {
                return { ok: true, dataset: await core.exportGisFromSqlite(table, output, options, operationOptions) };
            }
            if (connection.engine === "mysql" || connection.engine === "mariadb") {
                const parts = table.split(".");
                if (parts.length > 2 || parts.some((part) => !part.trim())) {
                    throw new Error("MySQL/MariaDB GIS source must be a table name or database.table.");
                }
                const sourceSchema = parts.length === 2 ? parts[0] : connection.database ?? "";
                const sourceTable = parts.length === 2 ? parts[1] : parts[0];
                if (!sourceSchema)
                    throw new Error("Choose a database in the MySQL/MariaDB connection or enter database.table.");
                return { ok: true, dataset: await core.exportGisFromMysqlFamily(sourceTable, sourceSchema, output, options, operationOptions) };
            }
            if (connection.engine === "sqlserver") {
                const parts = table.split(".");
                if (parts.length > 2 || parts.some((part) => !part.trim())) {
                    throw new Error("SQL Server GIS source must be a table name or schema.table.");
                }
                const sourceSchema = parts.length === 2 ? parts[0] : "dbo";
                const sourceTable = parts.length === 2 ? parts[1] : parts[0];
                return { ok: true, dataset: await core.exportGisFromSqlServer(sourceTable, sourceSchema, output, options, operationOptions) };
            }
            if (connection.engine === "oracle") {
                const parts = table.split(".");
                if (parts.length !== 2 || parts.some((part) => !part.trim())) {
                    throw new Error("Oracle GIS source must use the form schema.table.");
                }
                return { ok: true, dataset: await core.exportGisFromOracle(parts[1], parts[0], output, options, operationOptions) };
            }
            return { ok: true, dataset: await core.exportGisFromPostgres(table, output, options, operationOptions) };
        }
        catch (error) {
            if (error instanceof GisOperationError)
                return { ok: false, error: error.message, report: error.report };
            throw error;
        }
        finally {
            activeGisOperations.finish(operationId, handle);
        }
    });
    ipcMain.handle("gis:convert", async (event, input, output, options = {}, operationId) => {
        if (typeof input !== "string" || !input.trim())
            throw new Error("请选择源矢量文件。");
        if (typeof output !== "string" || !output.trim())
            throw new Error("请填写输出路径。");
        if (typeof operationId !== "string" || operationId.length > 128 || activeGisOperations.has(operationId)) {
            throw new Error("GIS 操作标识无效或已在运行。");
        }
        const handle = activeGisOperations.start({ id: operationId, type: "gis-export", senderId: event.sender.id });
        const controller = handle.controller;
        try {
            const operationOptions = {
                signal: controller.signal,
                onProgress: (percent) => {
                    if (!event.sender.isDestroyed())
                        event.sender.send("gis:progress", { operationId, percent });
                },
            };
            const dataset = await CoreService.fromEnvironment().convertGisFile(input.trim(), output.trim(), options, operationOptions);
            return { ok: true, dataset };
        }
        catch (error) {
            if (error instanceof GisEncodingBlockedError)
                return { ok: false, error: error.message, encodingIssue: error.issue };
            if (error instanceof GisOperationError)
                return { ok: false, error: error.message, report: error.report };
            throw error;
        }
        finally {
            activeGisOperations.finish(operationId, handle);
        }
    });
    ipcMain.handle("gis:edit-load-file", async (_event, file, options = {}) => {
        return CoreService.fromEnvironment().editLoadFile(file, options);
    });
    ipcMain.handle("gis:edit-load-db-table", async (_event, id, input) => {
        const connection = await connectionFor(id);
        assertSupportedSpatialEngine(connection.engine);
        return coreFor(connection).editLoadDbTable(input);
    });
    ipcMain.handle("gis:edit-load-db-query", async (_event, id, input) => {
        const connection = await connectionFor(id);
        assertSupportedSpatialEngine(connection.engine);
        return coreFor(connection).editLoadDbQuery(input);
    });
    ipcMain.handle("gis:edit-export-file", async (_event, input) => {
        return CoreService.fromEnvironment().editExportFile(input);
    });
    ipcMain.handle("gis:edit-save-db-new", async (_event, id, input) => {
        const connection = await connectionFor(id);
        assertSupportedSpatialEngine(connection.engine);
        return coreFor(connection).editSaveDbNew(input);
    });
    ipcMain.handle("gis:edit-write-db-back", async (_event, id, input) => {
        const connection = await connectionFor(id);
        assertSupportedSpatialEngine(connection.engine);
        return coreFor(connection).editWriteDbBack(input);
    });
    ipcMain.handle("gis:edit-load-reference-image", async (_event, filePath, options = {}) => {
        return CoreService.fromEnvironment().editLoadReferenceImage(filePath, options);
    });
    ipcMain.handle("files:open-sql", async () => {
        const result = await dialog.showOpenDialog({ defaultPath: dialogDefaultPath(), properties: ["openFile"], filters: [{ name: "SQL 文件", extensions: ["sql"] }] });
        if (result.canceled || !result.filePaths[0])
            return null;
        const file = result.filePaths[0];
        await rememberDialogSelection(file);
        return { path: file, content: await readFile(file, "utf8") };
    });
    ipcMain.handle("files:save-sql", async (_event, initial, content) => {
        if (typeof initial === "string" && initial.trim() && path.isAbsolute(initial.trim())) {
            const targetPath = initial.trim();
            await writeFile(targetPath, content, "utf8");
            return targetPath;
        }
        const result = await dialog.showSaveDialog({ defaultPath: dialogDefaultPath(initial ?? "query.sql"), filters: [{ name: "SQL 文件", extensions: ["sql"] }] });
        if (result.canceled || !result.filePath)
            return null;
        await rememberDialogSelection(result.filePath);
        await writeFile(result.filePath, content, "utf8");
        return result.filePath;
    });
    ipcMain.handle("files:save-result", async (_event, format, content) => {
        if (format !== "csv" && format !== "tsv" && format !== "txt" && format !== "json")
            throw new Error("仅支持导出 CSV、TSV、TXT 或 JSON。");
        if (typeof content !== "string")
            throw new Error("导出内容必须是文本。");
        const filterNames = {
            csv: "CSV 表格",
            tsv: "TSV 制表符文本",
            txt: "分隔符文本文件",
            json: "JSON 数据",
        };
        const result = await dialog.showSaveDialog({
            defaultPath: dialogDefaultPath(`query-result.${format}`),
            filters: [
                { name: filterNames[format], extensions: [format] },
                { name: "所有文件", extensions: ["*"] },
            ],
        });
        if (result.canceled || !result.filePath)
            return null;
        await rememberDialogSelection(result.filePath);
        await writeFile(result.filePath, content, "utf8");
        return result.filePath;
    });
    ipcMain.handle("files:open-vector-directory", async () => {
        const result = await dialog.showOpenDialog({
            defaultPath: dialogDefaultPath(),
            properties: ["openDirectory"],
            title: "选择矢量数据文件夹（如 FileGDB 的 .gdb）",
        });
        const directory = result.canceled ? null : result.filePaths[0] ?? null;
        if (directory) await rememberDialogSelection(directory);
        return directory;
    });
    ipcMain.handle("files:remember-path", async (_event, filePath) => {
        if (typeof filePath !== "string" || !filePath.trim() || filePath.length > 4096)
            throw new Error("文件路径无效。");
        await rememberDialogSelection(filePath);
    });
    ipcMain.handle("files:open-image", async () => {
        const result = await dialog.showOpenDialog({
            defaultPath: dialogDefaultPath(),
            properties: ["openFile"],
            title: "选择参考底图 / 配准图片",
            filters: [
                { name: "图片与栅格参考图", extensions: ["png", "jpg", "jpeg", "webp", "bmp", "tif", "tiff"] },
                { name: "PNG / JPEG / WebP / BMP", extensions: ["png", "jpg", "jpeg", "webp", "bmp"] },
                { name: "GeoTIFF / TIFF", extensions: ["tif", "tiff"] },
                { name: "所有文件", extensions: ["*"] },
            ],
        });
        const file = result.canceled ? null : result.filePaths[0] ?? null;
        if (file) await rememberDialogSelection(file);
        return file;
    });
    ipcMain.handle("files:open-gis-files", async () => {
        const result = await dialog.showOpenDialog({
            defaultPath: dialogDefaultPath(),
            properties: ["openFile", "multiSelections"],
            title: "选择矢量或栅格文件（DEM / GeoTIFF / Shapefile / GeoJSON 等，可多选）",
            filters: [
                { name: "矢量与栅格数据", extensions: ["shp", "geojson", "json", "geojsonl", "kml", "kmz", "gml", "gpx", "tab", "mif", "mid", "gpkg", "sqlite", "db", "fgb", "parquet", "arrow", "feather", "dxf", "dwg", "csv", "tsv", "osm", "pbf", "mvt", "zip", "tif", "tiff", "img", "dem", "asc", "vrt", "bil", "hgt", "nc", "jp2", "png", "jpg", "jpeg"] },
                { name: "栅格文件（DEM / GeoTIFF / IMG / VRT）", extensions: ["tif", "tiff", "img", "dem", "asc", "vrt", "bil", "hgt", "nc", "jp2", "png", "jpg", "jpeg"] },
                { name: "矢量文件（SHP / GeoJSON / GPKG / TAB 等）", extensions: ["shp", "geojson", "json", "geojsonl", "kml", "kmz", "gml", "gpx", "tab", "mif", "mid", "gpkg", "sqlite", "db", "fgb", "parquet", "arrow", "feather", "dxf", "dwg", "csv", "tsv", "osm", "pbf", "mvt", "zip"] },
                { name: "所有文件", extensions: ["*"] },
            ],
        });
        if (result.canceled || result.filePaths.length === 0)
            return null;
        for (const file of result.filePaths) await rememberDialogSelection(file);
        return result.filePaths;
    });
    ipcMain.handle("files:open-vector", async () => {
        const result = await dialog.showOpenDialog({
            defaultPath: dialogDefaultPath(),
            properties: ["openFile"],
            filters: [
                { name: "所有支持的矢量数据", extensions: ["shp", "geojson", "json", "geojsonl", "topojson", "kml", "kmz", "gml", "gpx", "tab", "mif", "mid", "gpkg", "sqlite", "db", "fgb", "parquet", "arrow", "feather", "dxf", "dwg", "csv", "tsv", "osm", "pbf", "mvt", "zip"] },
                { name: "ESRI Shapefile", extensions: ["shp"] },
                { name: "MapInfo TAB / MIF", extensions: ["tab", "mif"] },
                { name: "GeoPackage / SpatiaLite / FileGDB", extensions: ["gpkg", "sqlite", "db", "gdb"] },
                { name: "GeoJSON / KML / GML / GPX", extensions: ["geojson", "json", "kml", "kmz", "gml", "gpx"] },
                { name: "FlatGeobuf / Parquet / Arrow", extensions: ["fgb", "parquet", "arrow", "feather"] },
                { name: "CSV / DXF / OSM / MVT", extensions: ["csv", "tsv", "dxf", "dwg", "osm", "pbf", "mvt"] },
                { name: "压缩文件", extensions: ["zip"] },
                { name: "所有文件", extensions: ["*"] },
            ],
        });
        const file = result.canceled ? null : result.filePaths[0] ?? null;
        if (file) await rememberDialogSelection(file);
        return file;
    });
    ipcMain.handle("files:save-vector", async () => {
        const result = await dialog.showSaveDialog({
            defaultPath: dialogDefaultPath("export.gpkg"),
            filters: [
                { name: "所有支持的矢量格式", extensions: ["gpkg", "geojson", "shp", "kml", "tab", "mif", "mid", "sqlite", "gml", "gpx", "fgb", "parquet", "arrow", "geojsonl", "jsonfg", "dxf", "gdb"] },
                { name: "GeoPackage / FileGDB / SpatiaLite", extensions: ["gpkg", "gdb", "sqlite"] },
                { name: "GeoJSON / GeoJSON Lines / JSON-FG", extensions: ["geojson", "geojsonl", "jsonfg"] },
                { name: "Shapefile / MapInfo TAB / MIF", extensions: ["shp", "tab", "mif", "mid"] },
                { name: "KML / GML / GPX / DXF", extensions: ["kml", "gml", "gpx", "dxf"] },
                { name: "FlatGeobuf / GeoParquet / GeoArrow", extensions: ["fgb", "parquet", "arrow"] },
            ],
        });
        if (result.canceled || !result.filePath) return null;
        await rememberDialogSelection(result.filePath);
        return result.filePath;
    });
}

    return {
        registerHandlers,
        async initialize() {
            await mkdir(dataDirectory, { recursive: true });
            await initBi();
            await initAutomation();
            await loadFileDialogState(dataDirectory);
            // Sweep expired (> 24h) orphan map-print temp files in the background.
            void (async () => {
                const mapTempDir = path.join(os.tmpdir(), "dbstudio-map-print");
                try {
                    const entries = await readdir(mapTempDir, { withFileTypes: true });
                    const cutoff = Date.now() - 24 * 60 * 60 * 1000;
                    for (const entry of entries) {
                        if (!entry.isFile()) continue;
                        const filePath = path.join(mapTempDir, entry.name);
                        const info = await stat(filePath).catch(() => null);
                        if (info && info.mtimeMs <= cutoff) {
                            await unlink(filePath).catch(() => undefined);
                        }
                    }
                } catch { /* ignore if dir does not exist */ }
            })();
            // Warm DPAPI-encrypted stores in the background so opening History
            // or AI Assistant responds from memory instead of blocking on a
            // PowerShell DPAPI subprocess.
            void readAiModelSettings().catch(() => undefined);
            void readQueryHistorySnapshot().catch(() => undefined);
        },
        cancelOperations() {
            for (const registry of [activeGisOperations, activeAiOperations, activeDatabaseQueries]) {
                for (const operation of registry.list()) operation.controller.abort();
            }
            void gisAgentSessions.dispose();
        },
        gisAgentSessions,
        sshTunnelManager,
    };
}

export function configureGdalRuntime(bundledRoot: string) {
    const bundledBin = path.join(bundledRoot, "bin");
    const configuredBin = process.env.DBSTUDIO_GDAL_BIN;
    const hasConfiguredRuntime = Boolean(configuredBin && existsSync(path.join(configuredBin, "ogr2ogr.exe")));
    const hasBundledRuntime = existsSync(path.join(bundledBin, "ogr2ogr.exe"));
    const binaryDirectory = hasConfiguredRuntime ? configuredBin : hasBundledRuntime ? bundledBin : undefined;
    if (!binaryDirectory)
        return;
    process.env.DBSTUDIO_GDAL_BIN = binaryDirectory;
    process.env.PATH = [binaryDirectory, process.env.PATH].filter(Boolean).join(path.delimiter);
    if (hasBundledRuntime && !hasConfiguredRuntime) {
        const gdalData = path.join(bundledRoot, "data");
        const projData = path.join(bundledRoot, "proj");
        if (!process.env.GDAL_DATA && existsSync(gdalData))
            process.env.GDAL_DATA = gdalData;
        if (!process.env.PROJ_DATA && existsSync(projData))
            process.env.PROJ_DATA = projData;
        if (!process.env.PROJ_LIB && existsSync(projData))
            process.env.PROJ_LIB = process.env.PROJ_DATA ?? projData;
    }
}
