import { rustTasks } from "./rust-tasks.js";
import { createHarnessV2Handler } from "./harness-v2.js";
import { execFile } from "node:child_process";
import { promisify } from "node:util";
import { randomUUID } from "node:crypto";
import { existsSync } from "node:fs";
import { mkdir, readFile, stat, writeFile } from "node:fs/promises";
import http, { type IncomingMessage, type ServerResponse } from "node:http";
import os from "node:os";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { createToolChatCompletion, type ChatModelConfig } from "@db-studio/ai";
import { PostgresAdapter } from "@db-studio/database";
import type { GdalPostgresConnection } from "@db-studio/gis";
import {
  createGisAgentPlugin,
  type AgentModelClient,
  type AgentRunEvent,
  type CheckpointDecision,
  type DatasetHandleId,
} from "@db-studio/gis-agent";

import { openModelConfig, type StandaloneModelConfig } from "./model-config.js";
export type { StandaloneModelConfig } from "./model-config.js";

export interface StandaloneDatabaseConnection {
  id: string;
  name: string;
  engine: "postgres";
  host: string;
  port: number;
  database: string;
  user: string;
  password: string;
  ssl?: boolean;
}

export interface PublicStandaloneDatabaseConnection {
  id: string;
  name: string;
  engine: "postgres";
  host: string;
  port: number;
  database: string;
  user: string;
  ssl: boolean;
  passwordSet: boolean;
  endpoint: string;
}

export interface PublicStandaloneModelConfig {
  baseURL: string;
  model: string;
  apiKeySet: boolean;
  temperature: number;
  maxOutputTokens: number;
  timeoutMs: number;
}

export interface StandaloneServerOptions {
  host?: string;
  port?: number;
  dataDirectory?: string;
  configPath?: string;
  staticDir?: string;
  env?: NodeJS.ProcessEnv;
  modelClient?: AgentModelClient;
  localOnly?: boolean;
}

export interface StandaloneServerHandle {
  server: http.Server;
  url: string;
  port: number;
  close: () => Promise<void>;
}

const MAX_JSON_BODY_BYTES = 64 * 1024 * 1024; // 64 MiB (allows GeoJSON/GeoPackage uploads via base64)

function defaultConfigDir(): string {
  return path.join(os.homedir(), ".gis-agent");
}

function resolveGdalEnv(baseEnv: NodeJS.ProcessEnv): NodeJS.ProcessEnv {
  const env: NodeJS.ProcessEnv = { ...baseEnv };
  if (env.DBSTUDIO_GDAL_BIN && existsSync(env.DBSTUDIO_GDAL_BIN)) {
    return env;
  }
  const here = path.dirname(fileURLToPath(import.meta.url));
  const candidates = [
    path.resolve(here, "../../../../apps/desktop/resources/gdal/bin"),
    path.resolve(here, "../../../desktop/resources/gdal/bin"),
    path.resolve(process.cwd(), "apps/desktop/resources/gdal/bin"),
    path.resolve(process.cwd(), "../desktop/resources/gdal/bin"),
  ];
  for (const candidate of candidates) {
    if (existsSync(candidate)) {
      env.DBSTUDIO_GDAL_BIN = candidate;
      const shareDir = path.resolve(candidate, "../share/gdal");
      const projDir = path.resolve(candidate, "../share/proj");
      if (!env.GDAL_DATA && existsSync(shareDir)) env.GDAL_DATA = shareDir;
      if (!env.PROJ_DATA && existsSync(projDir)) env.PROJ_DATA = projDir;
      break;
    }
  }
  return env;
}

function toPublicConfig(config: StandaloneModelConfig): PublicStandaloneModelConfig {
  return {
    baseURL: config.baseURL,
    model: config.model,
    apiKeySet: Boolean(config.apiKey.trim()),
    temperature: config.temperature,
    maxOutputTokens: config.maxOutputTokens,
    timeoutMs: config.timeoutMs,
  };
}

function toPublicConnection(conn: StandaloneDatabaseConnection): PublicStandaloneDatabaseConnection {
  return {
    id: conn.id,
    name: conn.name,
    engine: "postgres",
    host: conn.host,
    port: conn.port,
    database: conn.database,
    user: conn.user,
    ssl: Boolean(conn.ssl),
    passwordSet: Boolean(conn.password),
    endpoint: `${conn.host}:${conn.port}/${conn.database}`,
  };
}

async function loadConnections(connectionsPath: string): Promise<StandaloneDatabaseConnection[]> {
  if (!existsSync(connectionsPath)) return [];
  try {
    const raw = await readFile(connectionsPath, "utf8");
    const parsed = JSON.parse(raw) as unknown;
    if (!Array.isArray(parsed)) return [];
    return parsed
      .filter((item): item is StandaloneDatabaseConnection =>
        Boolean(item) && typeof item === "object" && typeof (item as StandaloneDatabaseConnection).id === "string")
      .map((item) => ({
        id: item.id,
        name: String(item.name || item.id),
        engine: "postgres",
        host: String(item.host || "127.0.0.1"),
        port: Number(item.port) || 5432,
        database: String(item.database || "postgres"),
        user: String(item.user || "postgres"),
        password: String(item.password || ""),
        ssl: Boolean(item.ssl),
      }));
  } catch {
    return [];
  }
}

async function saveConnections(connectionsPath: string, list: StandaloneDatabaseConnection[]): Promise<void> {
  await mkdir(path.dirname(connectionsPath), { recursive: true });
  await writeFile(connectionsPath, JSON.stringify(list, null, 2), "utf8");
}

function sanitizeFilename(raw: string): string {
  const base = path.basename(raw || "upload.geojson");
  return base.replace(/[<>:"/\\|?*\x00-\x1f]/g, "_") || "upload.geojson";
}

function sendJson(res: ServerResponse, status: number, payload: unknown): void {
  const body = JSON.stringify(payload);
  res.writeHead(status, {
    "Content-Type": "application/json; charset=utf-8",
    "Content-Length": Buffer.byteLength(body),
    "Access-Control-Allow-Origin": "*",
    "Access-Control-Allow-Methods": "GET,POST,PUT,DELETE,OPTIONS",
    "Access-Control-Allow-Headers": "Content-Type",
  });
  res.end(body);
}

async function readJsonBody<T = Record<string, unknown>>(req: IncomingMessage): Promise<T> {
  const chunks: Buffer[] = [];
  let total = 0;
  for await (const chunk of req) {
    const buf = Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk);
    total += buf.length;
    if (total > MAX_JSON_BODY_BYTES) {
      throw new Error("请求体过大，超过 64MB 限制。");
    }
    chunks.push(buf);
  }
  const text = Buffer.concat(chunks).toString("utf8").trim();
  if (!text) return {} as T;
  return JSON.parse(text) as T;
}

const MIME_TYPES: Record<string, string> = {
  ".html": "text/html; charset=utf-8",
  ".js": "application/javascript; charset=utf-8",
  ".mjs": "application/javascript; charset=utf-8",
  ".css": "text/css; charset=utf-8",
  ".json": "application/json; charset=utf-8",
  ".svg": "image/svg+xml",
  ".png": "image/png",
  ".jpg": "image/jpeg",
  ".jpeg": "image/jpeg",
  ".ico": "image/x-icon",
  ".woff": "font/woff",
  ".woff2": "font/woff2",
};

async function serveStaticFile(staticDir: string, pathname: string, res: ServerResponse): Promise<boolean> {
  if (!existsSync(staticDir)) return false;
  const rel = pathname === "/" ? "index.html" : pathname.replace(/^\/+/, "");
  let target = path.resolve(staticDir, rel);
  if (!target.startsWith(path.resolve(staticDir))) return false;
  let info = await stat(target).catch(() => null);
  if (!info || info.isDirectory()) {
    target = path.resolve(staticDir, "index.html");
    info = await stat(target).catch(() => null);
    if (!info || info.isDirectory()) return false;
  }
  const content = await readFile(target);
  const ext = path.extname(target).toLowerCase();
  res.writeHead(200, {
    "Content-Type": MIME_TYPES[ext] || "application/octet-stream",
    "Content-Length": content.length,
  });
  res.end(content);
  return true;
}

export async function createStandaloneGisAgentServer(
  options: StandaloneServerOptions = {},
): Promise<StandaloneServerHandle> {
  const host = options.host || process.env.GIS_AGENT_HOST || "127.0.0.1";
  const requestedPort = options.port ?? Number(process.env.GIS_AGENT_PORT ?? 4173);
  const baseDir = options.dataDirectory || process.env.GIS_AGENT_DATA_DIR || defaultConfigDir();
  const dataDirectory = path.join(baseDir, "data");
  const uploadsDirectory = path.join(baseDir, "uploads");
  const exportsDirectory = path.join(baseDir, "exports");
  const configPath = options.configPath || path.join(baseDir, "config.json");
  const connectionsPath = path.join(baseDir, "connections.json");
  const here = path.dirname(fileURLToPath(import.meta.url));
  const staticDir = options.staticDir || path.resolve(here, "../web");
  const env = resolveGdalEnv(options.env ?? process.env);
  // Only local deployments can opt into listing CLI jobs. Never accept an
  // executable, command, directory or approval decision from an HTTP client.
  const binary = (options.env ?? process.env).GIS_AGENT_RUNTIME_BIN;
  const jobsEnabled = Boolean(binary && path.isAbsolute(binary) &&
    ["127.0.0.1", "localhost", "::1"].includes(host));
  const taskHandler = jobsEnabled && (options.env ?? process.env).GIS_AGENT_WEB_EXECUTION === "1"
    ? rustTasks(binary!, baseDir, () => resolveModelClient()) : undefined;
  const harnessV2Handler = createHarnessV2Handler({
    dataDirectory: baseDir,
    env: options.env ?? process.env,
    localOnly: ["127.0.0.1", "localhost", "::1"].includes(host),
  });
  let pendingJobs: Promise<unknown> | undefined;
  async function listRustJobs() {
    const { stdout } = await promisify(execFile)(binary!, ["jobs", "--json"], {
      timeout: 8000, windowsHide: true, maxBuffer: 4 * 1024 * 1024,
      env: { SystemRoot: process.env.SystemRoot, TEMP: process.env.TEMP,
        TMP: process.env.TMP, GIS_AGENT_DATA_DIR: path.resolve(baseDir) },
    });
    const data = JSON.parse(stdout);
    if (!Array.isArray(data.jobs)) throw new Error("Invalid job response");
    return data.jobs.map(({ runId, revision, status, requested }: Record<string, unknown>) => {
      if (typeof runId !== "string" || typeof status !== "string" || typeof revision !== "number") {
        throw new Error("Invalid job summary");
      }
      return { runId, status, revision, requested: typeof requested === "string" ? requested : null };
    });
  }

  await mkdir(dataDirectory, { recursive: true });
  await mkdir(uploadsDirectory, { recursive: true });
  await mkdir(exportsDirectory, { recursive: true });

  const modelSettings = await openModelConfig(configPath, env);
  let savedConnections = await loadConnections(connectionsPath);
  const sseClients = new Set<ServerResponse>();

  const resolveScopedConnection = (rawId: string): StandaloneDatabaseConnection | undefined => {
    const [baseId, overrideDb] = rawId.split("::");
    const found = savedConnections.find((item) => item.id === baseId);
    if (!found) return undefined;
    return overrideDb ? { ...found, database: overrideDb } : found;
  };

  const toGdalPostgres = (conn: StandaloneDatabaseConnection): GdalPostgresConnection => ({
    host: conn.host,
    port: conn.port,
    database: conn.database,
    user: conn.user,
    password: conn.password,
    ...(conn.ssl ? { ssl: { rejectUnauthorized: false } } : {}),
  });

  const openPostgresAdapter = (conn: StandaloneDatabaseConnection) => new PostgresAdapter({
    host: conn.host,
    port: conn.port,
    database: conn.database,
    user: conn.user,
    password: conn.password,
    connectionTimeoutMillis: 5_000,
    ...(conn.ssl ? { tlsMode: "require" as const } : {}),
  });

  const broadcastEvent = (sessionId: string, event: AgentRunEvent) => {
    const payload = `data: ${JSON.stringify({ sessionId, event })}\n\n`;
    for (const client of sseClients) {
      try {
        client.write(payload);
      } catch {
        sseClients.delete(client);
      }
    }
  };

  const resolveModelClient = async (): Promise<AgentModelClient> => {
    if (options.modelClient) return options.modelClient;
    const modelConfig = modelSettings.current();
    if (!modelConfig.apiKey.trim()) {
      throw new Error("尚未配置大模型 API Key，请点击右上角「模型设置」或设置环境变量 GIS_AGENT_API_KEY。");
    }
    const chatConfig: ChatModelConfig = {
      id: "standalone-default",
      name: "Standalone GIS Agent",
      provider: "openai-compatible",
      baseURL: modelConfig.baseURL,
      model: modelConfig.model,
      apiKey: modelConfig.apiKey,
      temperature: modelConfig.temperature,
      maxOutputTokens: modelConfig.maxOutputTokens,
      timeoutMs: modelConfig.timeoutMs,
      streaming: false,
      enabled: true,
    };
    return async (request) => {
      const result = await createToolChatCompletion(
        chatConfig,
        request.messages,
        request.tools,
        { signal: request.signal, disableThinking: true },
      );
      return {
        content: result.content,
        toolCalls: result.toolCalls,
      };
    };
  };

  const plugin = createGisAgentPlugin({
    id: "dbstudio.gis-agent.standalone",
    version: "0.1.0",
    dataDirectory,
    env,
    resolveConnection: async (connectionId) => {
      const conn = resolveScopedConnection(connectionId);
      return conn ? toGdalPostgres(conn) : undefined;
    },
    createPostgisExecutor: async (connection) => {
      const ssl = connection.ssl;
      const tlsMode = ssl && typeof ssl === "object"
        ? (ssl.rejectUnauthorized === false ? "require" : "verify-full")
        : (ssl ? "verify-full" : undefined);
      const adapter = new PostgresAdapter({
        ...(connection.connectionString
          ? { connectionString: connection.connectionString }
          : {
              host: connection.host ?? "127.0.0.1",
              port: connection.port ?? 5432,
              database: connection.database,
              user: connection.user,
              password: connection.password,
            }),
        connectionTimeoutMillis: 5_000,
        ...(tlsMode ? { tlsMode } : {}),
      });
      return {
        query: async (sql, opts = {}) => {
          const result = await adapter.query(sql, [], { signal: opts.signal });
          return { columns: result.columns, rows: result.rows, rowCount: result.rowCount };
        },
        close: async () => {
          await adapter.close();
        },
      };
    },
    resolveModelClient,
    onEvent: broadcastEvent,
  });

  const keepalive = setInterval(() => {
    for (const client of sseClients) {
      try {
        client.write(": ping\n\n");
      } catch {
        sseClients.delete(client);
      }
    }
  }, 20_000);
  keepalive.unref();

  const server = http.createServer(async (req, res) => {
    try {
      if (options.localOnly) {
        const authority = "127.0.0.1:" + req.socket.localPort;
        if (req.headers.host !== authority || (req.headers.origin && req.headers.origin !== "http://" + authority) ||
            (req.headers["sec-fetch-site"] && !["none", "same-origin"].includes(req.headers["sec-fetch-site"]))) {
          res.writeHead(403);
          res.end();
          return;
        }
      }
      const method = (req.method || "GET").toUpperCase();
      const url = new URL(req.url || "/", `http://${req.headers.host || `${host}:${requestedPort}`}`);
      const pathname = url.pathname;

      if (method === "OPTIONS") {
        res.writeHead(204, {
          "Access-Control-Allow-Origin": "*",
          "Access-Control-Allow-Methods": "GET,POST,PUT,DELETE,OPTIONS",
          "Access-Control-Allow-Headers": "Content-Type",
        });
        res.end();
        return;
      }

      if (pathname === "/api/health" && method === "GET") {
        sendJson(res, 200, {
          ok: true,
          plugin: plugin.describe(),
          modelConfigured: Boolean(options.modelClient || modelSettings.current().apiKey.trim()),
        });
        return;
      }

      if (pathname === "/api/runtime" && method === "GET") {
        sendJson(res, 200, { ...plugin.runtimeInfo(), rustJobsEnabled: jobsEnabled, rustExecution: !!taskHandler });
        return;
      }

      if (pathname === "/api/harness/v2" || pathname.startsWith("/api/harness/v2/")) {
        const handled = await harnessV2Handler(req, res, pathname, url.searchParams);
        if (handled) return;
      }

      if (pathname === "/api/rust/tasks" || pathname.startsWith("/api/rust/tasks/")) {
        if (!taskHandler) {
          sendJson(res, 404, { error: "未启用 Web 执行" });
          return;
        }
        if (req.headers["x-harness-jobs"] !== "local" ||
            !/^(127\.0\.0\.1|localhost|\[::1\])(:\d+)?$/i.test(req.headers.host ?? "") ||
            (req.headers.origin && req.headers.origin !== "http://" + req.headers.host) ||
            (req.headers["sec-fetch-site"] && req.headers["sec-fetch-site"] !== "same-origin")) {
          sendJson(res, 403, { error: "仅支持本机同源请求" });
          return;
        }
        await taskHandler(req, res, pathname.slice("/api/rust/tasks".length));
        return;
      }

      if (pathname === "/api/rust/jobs" && method === "GET") {
        if (!jobsEnabled) {
          sendJson(res, 404, { error: "本机 Rust 任务列表未启用" });
          return;
        }
        if (req.headers["x-harness-jobs"] !== "local" ||
            (req.headers.origin && req.headers.origin !== "http://" + req.headers.host)) {
          sendJson(res, 403, { error: "仅支持本地同源访问" });
          return;
        }
        try {
          pendingJobs ??= listRustJobs().finally(() => { pendingJobs = undefined; });
          sendJson(res, 200, { jobs: await pendingJobs });
        } catch {
          sendJson(res, 503, { error: "无法读取任务，请检查独立程序版本和数据目录。" });
        }
        return;
      }

      if (pathname === "/api/config" && method === "GET") {
        sendJson(res, 200, toPublicConfig(modelSettings.current()));
        return;
      }

      if (pathname === "/api/config" && method === "PUT") {
        const body = await readJsonBody<Partial<StandaloneModelConfig>>(req);
        sendJson(res, 200, toPublicConfig(await modelSettings.update(body)));
        return;
      }

      if (pathname === "/api/connections" && method === "GET") {
        sendJson(res, 200, savedConnections.map(toPublicConnection));
        return;
      }

      if (pathname === "/api/connections" && method === "POST") {
        const body = await readJsonBody<Partial<StandaloneDatabaseConnection>>(req);
        const name = (body.name || "").trim();
        const hostName = (body.host || "").trim();
        const database = (body.database || "").trim();
        const user = (body.user || "").trim();
        if (!name || !hostName || !database || !user) {
          sendJson(res, 400, { error: "连接名称、主机、数据库和用户名不能为空。" });
          return;
        }
        const existing = body.id ? savedConnections.find((item) => item.id === body.id) : undefined;
        const entry: StandaloneDatabaseConnection = {
          id: existing?.id || body.id?.trim() || `pg-${randomUUID().slice(0, 8)}`,
          name,
          engine: "postgres",
          host: hostName,
          port: Number(body.port) || 5432,
          database,
          user,
          password: typeof body.password === "string" && body.password.length > 0
            ? body.password
            : (existing?.password ?? ""),
          ssl: Boolean(body.ssl),
        };
        savedConnections = existing
          ? savedConnections.map((item) => (item.id === existing.id ? entry : item))
          : [...savedConnections, entry];
        await saveConnections(connectionsPath, savedConnections);
        sendJson(res, 200, toPublicConnection(entry));
        return;
      }

      const connDeleteMatch = /^\/api\/connections\/([^/]+)$/.exec(pathname);
      if (connDeleteMatch && method === "DELETE") {
        const id = decodeURIComponent(connDeleteMatch[1]!);
        savedConnections = savedConnections.filter((item) => item.id !== id);
        await saveConnections(connectionsPath, savedConnections);
        sendJson(res, 200, { deleted: true, id });
        return;
      }

      const connTestMatch = /^\/api\/connections\/([^/]+)\/test$/.exec(pathname);
      if (connTestMatch && method === "POST") {
        const conn = resolveScopedConnection(decodeURIComponent(connTestMatch[1]!));
        if (!conn) {
          sendJson(res, 404, { error: "未找到对应的数据库连接。" });
          return;
        }
        const adapter = openPostgresAdapter(conn);
        try {
          const info = await adapter.testConnection();
          sendJson(res, 200, { ok: true, ...info });
        } finally {
          await adapter.close().catch(() => undefined);
        }
        return;
      }

      const connDbsMatch = /^\/api\/connections\/([^/]+)\/databases$/.exec(pathname);
      if (connDbsMatch && method === "GET") {
        const conn = resolveScopedConnection(decodeURIComponent(connDbsMatch[1]!));
        if (!conn) {
          sendJson(res, 404, { error: "未找到对应的数据库连接。" });
          return;
        }
        const adapter = openPostgresAdapter(conn);
        try {
          sendJson(res, 200, await adapter.listDatabases());
        } finally {
          await adapter.close().catch(() => undefined);
        }
        return;
      }

      const connSchemasMatch = /^\/api\/connections\/([^/]+)\/schemas$/.exec(pathname);
      if (connSchemasMatch && method === "GET") {
        const conn = resolveScopedConnection(decodeURIComponent(connSchemasMatch[1]!));
        if (!conn) {
          sendJson(res, 404, { error: "未找到对应的数据库连接。" });
          return;
        }
        const adapter = openPostgresAdapter(conn);
        try {
          sendJson(res, 200, await adapter.listSchemas());
        } finally {
          await adapter.close().catch(() => undefined);
        }
        return;
      }

      const connTablesMatch = /^\/api\/connections\/([^/]+)\/tables$/.exec(pathname);
      if (connTablesMatch && method === "GET") {
        const conn = resolveScopedConnection(decodeURIComponent(connTablesMatch[1]!));
        if (!conn) {
          sendJson(res, 404, { error: "未找到对应的数据库连接。" });
          return;
        }
        const schema = url.searchParams.get("schema") || "public";
        const adapter = openPostgresAdapter(conn);
        try {
          const tables = await adapter.listTables(schema);
          sendJson(res, 200, tables.map((item) => item.name));
        } finally {
          await adapter.close().catch(() => undefined);
        }
        return;
      }

      if (pathname === "/api/events" && method === "GET") {
        res.writeHead(200, {
          "Content-Type": "text/event-stream; charset=utf-8",
          "Cache-Control": "no-cache, no-transform",
          Connection: "keep-alive",
          "Access-Control-Allow-Origin": "*",
        });
        res.write(": connected\n\n");
        sseClients.add(res);
        req.on("close", () => {
          sseClients.delete(res);
        });
        return;
      }

      if (pathname === "/api/uploads" && method === "POST") {
        const body = await readJsonBody<{ filename?: string; contentBase64?: string; uploadGroup?: string }>(req);
        if (!body.filename || typeof body.contentBase64 !== "string") {
          sendJson(res, 400, { error: "filename 和 contentBase64 不能为空。" });
          return;
        }
        const safeName = sanitizeFilename(body.filename);
        // One browser multi-file selection (e.g. MapInfo .tab + .dat/.map/.id/.qmd)
        // must share a directory so GDAL can resolve companion sidecar files.
        // Without a group, each upload keeps its previous isolated random directory.
        const uploadGroup = typeof body.uploadGroup === "string" ? body.uploadGroup.trim() : "";
        if (uploadGroup && !/^[A-Za-z0-9_-]{8,80}$/.test(uploadGroup)) {
          sendJson(res, 400, { error: "uploadGroup 格式无效。" });
          return;
        }
        const targetDir = path.join(uploadsDirectory, uploadGroup || randomUUID());
        await mkdir(targetDir, { recursive: true });
        const filePath = path.join(targetDir, safeName);
        await writeFile(filePath, Buffer.from(body.contentBase64, "base64"));
        sendJson(res, 200, { path: filePath, filename: safeName });
        return;
      }

      if (pathname === "/api/sessions" && method === "POST") {
        const body = await readJsonBody<{
          sessionId?: string;
          files?: Array<string | { path: string; layerName?: string }>;
          allowedOutputDir?: string;
          allowOverwrite?: boolean;
          autoApproveTempSteps?: boolean;
        }>(req);
        const created = await plugin.sessions.createSession({
          ...body,
          allowedOutputDir: body.allowedOutputDir || exportsDirectory,
        });
        sendJson(res, 200, created);
        return;
      }

      const sessionMatch = /^\/api\/sessions\/([^/]+)$/.exec(pathname);
      if (sessionMatch) {
        const sessionId = decodeURIComponent(sessionMatch[1]!);
        if (method === "GET") {
          sendJson(res, 200, plugin.sessions.getSession(sessionId));
          return;
        }
        if (method === "DELETE") {
          const closed = await plugin.sessions.closeSession(sessionId);
          sendJson(res, 200, closed);
          return;
        }
      }

      const sessionFilesMatch = /^\/api\/sessions\/([^/]+)\/files$/.exec(pathname);
      if (sessionFilesMatch && method === "POST") {
        const sessionId = decodeURIComponent(sessionFilesMatch[1]!);
        const body = await readJsonBody<{ files?: Array<string | { path: string; layerName?: string }> }>(req);
        const result = await plugin.sessions.addInputFiles(sessionId, body.files ?? []);
        sendJson(res, 200, result);
        return;
      }

      const sessionConnectionsMatch = /^\/api\/sessions\/([^/]+)\/connections$/.exec(pathname);
      if (sessionConnectionsMatch && method === "POST") {
        const sessionId = decodeURIComponent(sessionConnectionsMatch[1]!);
        const body = await readJsonBody<{
          connectionId: string;
          mode: "read_only" | "read_write";
          allowedSchemas?: string[];
        }>(req);
        const result = plugin.sessions.authorizeConnection(sessionId, body);
        sendJson(res, 200, result);
        return;
      }

      const sessionConnRevokeMatch = /^\/api\/sessions\/([^/]+)\/connections\/([^/]+)$/.exec(pathname);
      if (sessionConnRevokeMatch && method === "DELETE") {
        const sessionId = decodeURIComponent(sessionConnRevokeMatch[1]!);
        const connectionId = decodeURIComponent(sessionConnRevokeMatch[2]!);
        const result = plugin.sessions.revokeConnection(sessionId, connectionId);
        sendJson(res, 200, result);
        return;
      }

      const sessionPostgisMatch = /^\/api\/sessions\/([^/]+)\/postgis-tables$/.exec(pathname);
      if (sessionPostgisMatch && method === "POST") {
        const sessionId = decodeURIComponent(sessionPostgisMatch[1]!);
        const body = await readJsonBody<{ connectionId: string; schema?: string; tableName: string }>(req);
        const result = await plugin.sessions.addPostgisTable(sessionId, body);
        sendJson(res, 200, result);
        return;
      }

      const layerPreviewMatch = /^\/api\/sessions\/([^/]+)\/layers\/([^/]+)\/preview$/.exec(pathname);
      if (layerPreviewMatch && method === "GET") {
        const sessionId = decodeURIComponent(layerPreviewMatch[1]!);
        const handleId = decodeURIComponent(layerPreviewMatch[2]!);
        const limitRaw = url.searchParams.get("limit");
        const sourceEncoding = url.searchParams.get("sourceEncoding") || undefined;
        const limit = limitRaw ? Number(limitRaw) : undefined;
        const preview = await plugin.sessions.previewLayer(sessionId, handleId, {
          ...(limit && Number.isFinite(limit) ? { limit } : {}),
          ...(sourceEncoding ? { sourceEncoding } : {}),
        });
        sendJson(res, 200, preview);
        return;
      }

      const layerExportMatch = /^\/api\/sessions\/([^/]+)\/layers\/([^/]+)\/export$/.exec(pathname);
      if (layerExportMatch && method === "POST") {
        const sessionId = decodeURIComponent(layerExportMatch[1]!);
        const handleId = decodeURIComponent(layerExportMatch[2]!);
        const body = await readJsonBody<{ targetPath?: string }>(req);
        const described = plugin.sessions.describeLayer(sessionId, handleId);
        const ext = path.extname(described.path) || ".gpkg";
        const defaultName = sanitizeFilename(`${handleId}_${Date.now()}${ext}`);
        const targetPath = body.targetPath?.trim() || path.join(exportsDirectory, defaultName);
        const exported = await plugin.sessions.exportLayer(sessionId, handleId, targetPath);
        sendJson(res, 200, exported);
        return;
      }

      if (pathname === "/api/runs" && method === "POST") {
        const body = await readJsonBody<{
          sessionId: string;
          prompt: string;
          modelId?: string;
          autoApproveTempSteps?: boolean;
          autoApproveAllSteps?: boolean;
        }>(req);
        const started = await plugin.sessions.startRun(body);
        sendJson(res, 200, started);
        return;
      }

      const checkpointMatch = /^\/api\/runs\/([^/]+)\/checkpoints\/([^/]+)$/.exec(pathname);
      if (checkpointMatch && method === "POST") {
        const runId = decodeURIComponent(checkpointMatch[1]!);
        const checkpointId = decodeURIComponent(checkpointMatch[2]!);
        const decision = await readJsonBody<CheckpointDecision>(req);
        await plugin.sessions.resolveCheckpoint(runId, checkpointId, decision);
        sendJson(res, 200, { resolved: true });
        return;
      }

      const pauseMatch = /^\/api\/runs\/([^/]+)\/pause$/.exec(pathname);
      if (pauseMatch && method === "POST") {
        await plugin.sessions.pauseRun(decodeURIComponent(pauseMatch[1]!));
        sendJson(res, 200, { paused: true });
        return;
      }

      const steerMatch = /^\/api\/runs\/([^/]+)\/steer$/.exec(pathname);
      if (steerMatch && method === "POST") {
        const body = await readJsonBody<{ guidance?: string }>(req);
        await plugin.sessions.steerRun(decodeURIComponent(steerMatch[1]!), body.guidance ?? "");
        sendJson(res, 200, { steered: true });
        return;
      }

      const abortMatch = /^\/api\/runs\/([^/]+)\/abort$/.exec(pathname);
      if (abortMatch && method === "POST") {
        const body = await readJsonBody<{ reason?: string }>(req);
        await plugin.sessions.abortRun(decodeURIComponent(abortMatch[1]!), body.reason);
        sendJson(res, 200, { aborted: true });
        return;
      }

      const logMatch = /^\/api\/runs\/([^/]+)\/log$/.exec(pathname);
      if (logMatch && method === "GET") {
        const format = url.searchParams.get("format") === "json" ? "json" : "log";
        const exported = await plugin.sessions.exportRunLog(decodeURIComponent(logMatch[1]!), format);
        sendJson(res, 200, exported);
        return;
      }

      const saveTemplateMatch = /^\/api\/runs\/([^/]+)\/templates$/.exec(pathname);
      if (saveTemplateMatch && method === "POST") {
        const body = await readJsonBody<{ name: string; description?: string; id?: string }>(req);
        const saved = await plugin.sessions.saveRunTemplate(decodeURIComponent(saveTemplateMatch[1]!), body);
        sendJson(res, 200, saved);
        return;
      }

      if (pathname === "/api/templates" && method === "GET") {
        const templates = await plugin.sessions.listTemplates();
        sendJson(res, 200, templates);
        return;
      }

      if (pathname === "/api/templates/run" && method === "POST") {
        const body = await readJsonBody<{
          sessionId: string;
          templateId: string;
          inputHandles?: Record<string, DatasetHandleId>;
          autoApproveTempSteps?: boolean;
          autoApproveAllSteps?: boolean;
        }>(req);
        const started = await plugin.sessions.startTemplateRun(body);
        sendJson(res, 200, started);
        return;
      }

      const templateMatch = /^\/api\/templates\/([^/]+)$/.exec(pathname);
      if (templateMatch && method === "DELETE") {
        const deleted = await plugin.sessions.deleteTemplate(decodeURIComponent(templateMatch[1]!));
        sendJson(res, 200, deleted);
        return;
      }

      if (!pathname.startsWith("/api/") && method === "GET") {
        const served = await serveStaticFile(staticDir, pathname, res);
        if (served) return;
      }

      sendJson(res, 404, { error: `Not found: ${method} ${pathname}` });
    } catch (error) {
      const message = error instanceof Error ? error.message : String(error);
      sendJson(res, 500, { error: message });
    }
  });

  await new Promise<void>((resolve, reject) => {
    server.once("error", reject);
    server.listen(requestedPort, host, () => {
      server.off("error", reject);
      resolve();
    });
  });

  const address = server.address();
  const actualPort = typeof address === "object" && address ? address.port : requestedPort;
  const url = `http://${host}:${actualPort}`;

  const close = async () => {
    clearInterval(keepalive);
    for (const client of sseClients) {
      try {
        client.end();
      } catch {
        // ignore
      }
    }
    sseClients.clear();
    await plugin.dispose();
    await new Promise<void>((resolve) => {
      server.close(() => resolve());
      server.closeAllConnections?.();
    });
  };

  return { server, url, port: actualPort, close };
}

const isMain = process.argv[1] && import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href;
if (isMain) {
  createStandaloneGisAgentServer()
    .then((handle) => {
      console.log(`[gis-agent-standalone] server listening on ${handle.url}`);
      const shutdown = () => {
        void handle.close().finally(() => process.exit(0));
      };
      process.on("SIGINT", shutdown);
      process.on("SIGTERM", shutdown);
    })
    .catch((error) => {
      console.error("[gis-agent-standalone] failed to start:", error);
      process.exit(1);
    });
}
