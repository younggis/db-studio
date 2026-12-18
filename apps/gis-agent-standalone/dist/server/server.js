import { randomUUID } from "node:crypto";
import { existsSync } from "node:fs";
import { mkdir, readFile, stat, writeFile } from "node:fs/promises";
import http from "node:http";
import os from "node:os";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { createToolChatCompletion } from "@db-studio/ai";
import { createGisAgentPlugin, } from "@db-studio/gis-agent";
const DEFAULT_BASE_URL = "https://dashscope.aliyuncs.com/compatible-mode/v1";
const DEFAULT_MODEL = "qwen3.6-flash";
const MAX_JSON_BODY_BYTES = 64 * 1024 * 1024; // 64 MiB (allows GeoJSON/GeoPackage uploads via base64)
function defaultConfigDir() {
    return path.join(os.homedir(), ".gis-agent");
}
function defaultEnvConfig(env) {
    return {
        baseURL: (env.GIS_AGENT_BASE_URL || env.OPENAI_BASE_URL || DEFAULT_BASE_URL).trim(),
        model: (env.GIS_AGENT_MODEL || env.OPENAI_MODEL || DEFAULT_MODEL).trim(),
        apiKey: (env.GIS_AGENT_API_KEY || env.OPENAI_API_KEY || "").trim(),
        temperature: Number(env.GIS_AGENT_TEMPERATURE ?? 0.2) || 0.2,
        maxOutputTokens: Number(env.GIS_AGENT_MAX_TOKENS ?? 2048) || 2048,
        timeoutMs: Number(env.GIS_AGENT_TIMEOUT_MS ?? 60_000) || 60_000,
    };
}
function resolveGdalEnv(baseEnv) {
    const env = { ...baseEnv };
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
            if (!env.GDAL_DATA && existsSync(shareDir))
                env.GDAL_DATA = shareDir;
            if (!env.PROJ_DATA && existsSync(projDir))
                env.PROJ_DATA = projDir;
            break;
        }
    }
    return env;
}
async function loadModelConfig(configPath, env) {
    const fallback = defaultEnvConfig(env);
    if (!existsSync(configPath))
        return fallback;
    try {
        const raw = await readFile(configPath, "utf8");
        const parsed = JSON.parse(raw);
        return {
            baseURL: typeof parsed.baseURL === "string" && parsed.baseURL.trim() ? parsed.baseURL.trim() : fallback.baseURL,
            model: typeof parsed.model === "string" && parsed.model.trim() ? parsed.model.trim() : fallback.model,
            apiKey: typeof parsed.apiKey === "string" && parsed.apiKey.trim() ? parsed.apiKey.trim() : fallback.apiKey,
            temperature: typeof parsed.temperature === "number" && Number.isFinite(parsed.temperature)
                ? parsed.temperature
                : fallback.temperature,
            maxOutputTokens: typeof parsed.maxOutputTokens === "number" && Number.isFinite(parsed.maxOutputTokens)
                ? parsed.maxOutputTokens
                : fallback.maxOutputTokens,
            timeoutMs: typeof parsed.timeoutMs === "number" && Number.isFinite(parsed.timeoutMs)
                ? parsed.timeoutMs
                : fallback.timeoutMs,
        };
    }
    catch {
        return fallback;
    }
}
async function saveModelConfig(configPath, config) {
    await mkdir(path.dirname(configPath), { recursive: true });
    await writeFile(configPath, JSON.stringify(config, null, 2), "utf8");
}
function toPublicConfig(config) {
    return {
        baseURL: config.baseURL,
        model: config.model,
        apiKeySet: Boolean(config.apiKey.trim()),
        temperature: config.temperature,
        maxOutputTokens: config.maxOutputTokens,
        timeoutMs: config.timeoutMs,
    };
}
function sanitizeFilename(raw) {
    const base = path.basename(raw || "upload.geojson");
    return base.replace(/[<>:"/\\|?*\x00-\x1f]/g, "_") || "upload.geojson";
}
function sendJson(res, status, payload) {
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
async function readJsonBody(req) {
    const chunks = [];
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
    if (!text)
        return {};
    return JSON.parse(text);
}
const MIME_TYPES = {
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
async function serveStaticFile(staticDir, pathname, res) {
    if (!existsSync(staticDir))
        return false;
    const rel = pathname === "/" ? "index.html" : pathname.replace(/^\/+/, "");
    let target = path.resolve(staticDir, rel);
    if (!target.startsWith(path.resolve(staticDir)))
        return false;
    let info = await stat(target).catch(() => null);
    if (!info || info.isDirectory()) {
        target = path.resolve(staticDir, "index.html");
        info = await stat(target).catch(() => null);
        if (!info || info.isDirectory())
            return false;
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
export async function createStandaloneGisAgentServer(options = {}) {
    const host = options.host || process.env.GIS_AGENT_HOST || "127.0.0.1";
    const requestedPort = options.port ?? Number(process.env.GIS_AGENT_PORT ?? 4173);
    const baseDir = options.dataDirectory || process.env.GIS_AGENT_DATA_DIR || defaultConfigDir();
    const dataDirectory = path.join(baseDir, "data");
    const uploadsDirectory = path.join(baseDir, "uploads");
    const exportsDirectory = path.join(baseDir, "exports");
    const configPath = options.configPath || path.join(baseDir, "config.json");
    const here = path.dirname(fileURLToPath(import.meta.url));
    const staticDir = options.staticDir || path.resolve(here, "../web");
    const env = resolveGdalEnv(options.env ?? process.env);
    await mkdir(dataDirectory, { recursive: true });
    await mkdir(uploadsDirectory, { recursive: true });
    await mkdir(exportsDirectory, { recursive: true });
    let modelConfig = await loadModelConfig(configPath, env);
    const sseClients = new Set();
    const broadcastEvent = (sessionId, event) => {
        const payload = `data: ${JSON.stringify({ sessionId, event })}\n\n`;
        for (const client of sseClients) {
            try {
                client.write(payload);
            }
            catch {
                sseClients.delete(client);
            }
        }
    };
    const resolveModelClient = async () => {
        if (options.modelClient)
            return options.modelClient;
        if (!modelConfig.apiKey.trim()) {
            throw new Error("尚未配置大模型 API Key，请点击右上角「模型设置」或设置环境变量 GIS_AGENT_API_KEY。");
        }
        const chatConfig = {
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
            const result = await createToolChatCompletion(chatConfig, request.messages, request.tools, { signal: request.signal, disableThinking: true });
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
        resolveModelClient,
        onEvent: broadcastEvent,
    });
    const keepalive = setInterval(() => {
        for (const client of sseClients) {
            try {
                client.write(": ping\n\n");
            }
            catch {
                sseClients.delete(client);
            }
        }
    }, 20_000);
    keepalive.unref();
    const server = http.createServer(async (req, res) => {
        try {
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
                    modelConfigured: Boolean(modelConfig.apiKey.trim()),
                });
                return;
            }
            if (pathname === "/api/runtime" && method === "GET") {
                sendJson(res, 200, plugin.runtimeInfo());
                return;
            }
            if (pathname === "/api/config" && method === "GET") {
                sendJson(res, 200, toPublicConfig(modelConfig));
                return;
            }
            if (pathname === "/api/config" && method === "PUT") {
                const body = await readJsonBody(req);
                modelConfig = {
                    baseURL: typeof body.baseURL === "string" && body.baseURL.trim() ? body.baseURL.trim() : modelConfig.baseURL,
                    model: typeof body.model === "string" && body.model.trim() ? body.model.trim() : modelConfig.model,
                    apiKey: typeof body.apiKey === "string" && body.apiKey.trim() ? body.apiKey.trim() : modelConfig.apiKey,
                    temperature: typeof body.temperature === "number" && Number.isFinite(body.temperature)
                        ? body.temperature
                        : modelConfig.temperature,
                    maxOutputTokens: typeof body.maxOutputTokens === "number" && Number.isFinite(body.maxOutputTokens)
                        ? body.maxOutputTokens
                        : modelConfig.maxOutputTokens,
                    timeoutMs: typeof body.timeoutMs === "number" && Number.isFinite(body.timeoutMs)
                        ? body.timeoutMs
                        : modelConfig.timeoutMs,
                };
                await saveModelConfig(configPath, modelConfig);
                sendJson(res, 200, toPublicConfig(modelConfig));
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
                const body = await readJsonBody(req);
                if (!body.filename || typeof body.contentBase64 !== "string") {
                    sendJson(res, 400, { error: "filename 和 contentBase64 不能为空。" });
                    return;
                }
                const safeName = sanitizeFilename(body.filename);
                const targetDir = path.join(uploadsDirectory, randomUUID());
                await mkdir(targetDir, { recursive: true });
                const filePath = path.join(targetDir, safeName);
                await writeFile(filePath, Buffer.from(body.contentBase64, "base64"));
                sendJson(res, 200, { path: filePath, filename: safeName });
                return;
            }
            if (pathname === "/api/sessions" && method === "POST") {
                const body = await readJsonBody(req);
                const created = await plugin.sessions.createSession({
                    ...body,
                    allowedOutputDir: body.allowedOutputDir || exportsDirectory,
                });
                sendJson(res, 200, created);
                return;
            }
            const sessionMatch = /^\/api\/sessions\/([^/]+)$/.exec(pathname);
            if (sessionMatch) {
                const sessionId = decodeURIComponent(sessionMatch[1]);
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
                const sessionId = decodeURIComponent(sessionFilesMatch[1]);
                const body = await readJsonBody(req);
                const result = await plugin.sessions.addInputFiles(sessionId, body.files ?? []);
                sendJson(res, 200, result);
                return;
            }
            const layerPreviewMatch = /^\/api\/sessions\/([^/]+)\/layers\/([^/]+)\/preview$/.exec(pathname);
            if (layerPreviewMatch && method === "GET") {
                const sessionId = decodeURIComponent(layerPreviewMatch[1]);
                const handleId = decodeURIComponent(layerPreviewMatch[2]);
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
                const sessionId = decodeURIComponent(layerExportMatch[1]);
                const handleId = decodeURIComponent(layerExportMatch[2]);
                const body = await readJsonBody(req);
                const described = plugin.sessions.describeLayer(sessionId, handleId);
                const ext = path.extname(described.path) || ".gpkg";
                const defaultName = sanitizeFilename(`${handleId}_${Date.now()}${ext}`);
                const targetPath = body.targetPath?.trim() || path.join(exportsDirectory, defaultName);
                const exported = await plugin.sessions.exportLayer(sessionId, handleId, targetPath);
                sendJson(res, 200, exported);
                return;
            }
            if (pathname === "/api/runs" && method === "POST") {
                const body = await readJsonBody(req);
                const started = await plugin.sessions.startRun(body);
                sendJson(res, 200, started);
                return;
            }
            const checkpointMatch = /^\/api\/runs\/([^/]+)\/checkpoints\/([^/]+)$/.exec(pathname);
            if (checkpointMatch && method === "POST") {
                const runId = decodeURIComponent(checkpointMatch[1]);
                const checkpointId = decodeURIComponent(checkpointMatch[2]);
                const decision = await readJsonBody(req);
                await plugin.sessions.resolveCheckpoint(runId, checkpointId, decision);
                sendJson(res, 200, { resolved: true });
                return;
            }
            const pauseMatch = /^\/api\/runs\/([^/]+)\/pause$/.exec(pathname);
            if (pauseMatch && method === "POST") {
                await plugin.sessions.pauseRun(decodeURIComponent(pauseMatch[1]));
                sendJson(res, 200, { paused: true });
                return;
            }
            const steerMatch = /^\/api\/runs\/([^/]+)\/steer$/.exec(pathname);
            if (steerMatch && method === "POST") {
                const body = await readJsonBody(req);
                await plugin.sessions.steerRun(decodeURIComponent(steerMatch[1]), body.guidance ?? "");
                sendJson(res, 200, { steered: true });
                return;
            }
            const abortMatch = /^\/api\/runs\/([^/]+)\/abort$/.exec(pathname);
            if (abortMatch && method === "POST") {
                const body = await readJsonBody(req);
                await plugin.sessions.abortRun(decodeURIComponent(abortMatch[1]), body.reason);
                sendJson(res, 200, { aborted: true });
                return;
            }
            const logMatch = /^\/api\/runs\/([^/]+)\/log$/.exec(pathname);
            if (logMatch && method === "GET") {
                const format = url.searchParams.get("format") === "json" ? "json" : "log";
                const exported = await plugin.sessions.exportRunLog(decodeURIComponent(logMatch[1]), format);
                sendJson(res, 200, exported);
                return;
            }
            const saveTemplateMatch = /^\/api\/runs\/([^/]+)\/templates$/.exec(pathname);
            if (saveTemplateMatch && method === "POST") {
                const body = await readJsonBody(req);
                const saved = await plugin.sessions.saveRunTemplate(decodeURIComponent(saveTemplateMatch[1]), body);
                sendJson(res, 200, saved);
                return;
            }
            if (pathname === "/api/templates" && method === "GET") {
                const templates = await plugin.sessions.listTemplates();
                sendJson(res, 200, templates);
                return;
            }
            if (pathname === "/api/templates/run" && method === "POST") {
                const body = await readJsonBody(req);
                const started = await plugin.sessions.startTemplateRun(body);
                sendJson(res, 200, started);
                return;
            }
            const templateMatch = /^\/api\/templates\/([^/]+)$/.exec(pathname);
            if (templateMatch && method === "DELETE") {
                const deleted = await plugin.sessions.deleteTemplate(decodeURIComponent(templateMatch[1]));
                sendJson(res, 200, deleted);
                return;
            }
            if (!pathname.startsWith("/api/") && method === "GET") {
                const served = await serveStaticFile(staticDir, pathname, res);
                if (served)
                    return;
            }
            sendJson(res, 404, { error: `Not found: ${method} ${pathname}` });
        }
        catch (error) {
            const message = error instanceof Error ? error.message : String(error);
            sendJson(res, 500, { error: message });
        }
    });
    await new Promise((resolve, reject) => {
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
            }
            catch {
                // ignore
            }
        }
        sseClients.clear();
        await plugin.dispose();
        await new Promise((resolve) => {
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
//# sourceMappingURL=server.js.map