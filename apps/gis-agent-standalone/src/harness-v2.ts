/**
 * Standalone Web HTTP adapter for Spatial Harness V2 (`/api/harness/v2/*`).
 * Delegates strictly to the local Rust `spatial-harness v2 --json` CLI with:
 * - explicit opt-in (`GIS_AGENT_RUNTIME_BIN` + `GIS_AGENT_RUST_EXEC=1` or `localOnly`)
 * - isolated data root & server-managed upload directory
 * - no client-supplied raw paths, CLI flags, or template paths
 * - 403 / 409 / 422 / 503 status codes per Plan §6.1
 */
import { spawn } from "node:child_process";
import { randomUUID } from "node:crypto";
import { existsSync } from "node:fs";
import { mkdir, readFile, writeFile } from "node:fs/promises";
import type { IncomingMessage, ServerResponse } from "node:http";
import path from "node:path";

export interface HarnessV2RouteOptions {
  dataDirectory: string;
  env: NodeJS.ProcessEnv;
  localOnly: boolean;
}

function sendJson(res: ServerResponse, status: number, body: unknown): void {
  const payload = JSON.stringify(body);
  res.writeHead(status, {
    "content-type": "application/json; charset=utf-8",
    "cache-control": "no-store",
  });
  res.end(payload);
}

async function readJsonBody(req: IncomingMessage, maxBytes = 16 * 1024 * 1024): Promise<any> {
  const chunks: Buffer[] = [];
  let total = 0;
  for await (const chunk of req) {
    const buf = Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk);
    total += buf.length;
    if (total > maxBytes) {
      throw Object.assign(new Error("Payload too large"), { statusCode: 413 });
    }
    chunks.push(buf);
  }
  const raw = Buffer.concat(chunks).toString("utf8").trim();
  if (!raw) return {};
  return JSON.parse(raw);
}

function runCliV2(
  binPath: string,
  v2Root: string,
  uploadRoot: string,
  owner: string,
  args: string[],
  stdinPayload?: unknown,
): Promise<{ exitCode: number; json: any }> {
  return new Promise((resolve, reject) => {
    const child = spawn(binPath, ["v2", ...args, "--json"], {
      env: {
        ...process.env,
        SPATIAL_HARNESS_V2_ROOT: v2Root,
        SPATIAL_HARNESS_V2_ALLOWED_ROOTS: uploadRoot,
        SPATIAL_HARNESS_V2_OWNER: owner,
        SPATIAL_HARNESS_V2_SCOPE: `web-${owner}`,
      },
      stdio: ["pipe", "pipe", "pipe"],
    });

    let stdout = "";
    let stderr = "";
    child.stdout.on("data", (d) => {
      stdout += d.toString("utf8");
    });
    child.stderr.on("data", (d) => {
      stderr += d.toString("utf8");
    });
    child.on("error", reject);
    child.on("close", (code) => {
      try {
        const parsed = JSON.parse(stdout.trim() || "{}");
        resolve({ exitCode: code ?? 1, json: parsed });
      } catch (err) {
        reject(new Error(`Invalid CLI v2 JSON: ${String(err)} | stderr=${stderr}`));
      }
    });

    if (stdinPayload !== undefined) {
      child.stdin.write(JSON.stringify(stdinPayload));
    }
    child.stdin.end();
  });
}

function mapErrorStatus(code?: string): number {
  switch (code) {
    case "SCOPE_DENIED":
    case "PERMISSION_DENIED":
      return 403;
    case "NOT_FOUND":
      return 404;
    case "STALE_REVISION":
    case "CHECKPOINT_STALE":
    case "COMMAND_CONFLICT":
    case "INPUT_CHANGED":
      return 409;
    case "TOOL_UNAVAILABLE":
    case "PROTOCOL_UNSUPPORTED":
      return 503;
    default:
      return 422;
  }
}

export function createHarnessV2Handler(opts: HarnessV2RouteOptions) {
  const v2Root = path.join(opts.dataDirectory, "harness-v2");
  const uploadRoot = path.join(v2Root, "uploads");
  const binPath = opts.env.GIS_AGENT_RUNTIME_BIN?.trim() || "";
  const execEnabled = opts.env.GIS_AGENT_RUST_EXEC === "1" || opts.env.GIS_AGENT_V2_EXEC === "1";

  return async function handleHarnessV2(
    req: IncomingMessage,
    res: ServerResponse,
    pathname: string,
    searchParams: URLSearchParams,
  ): Promise<boolean> {
    if (!pathname.startsWith("/api/harness/v2")) return false;

    if (!opts.localOnly) {
      sendJson(res, 403, { error: { code: "SCOPE_DENIED", message: "Harness V2 is loopback-only" } });
      return true;
    }

    if (!binPath || !existsSync(binPath)) {
      sendJson(res, 503, {
        error: {
          code: "TOOL_UNAVAILABLE",
          message: "Rust Spatial Harness V2 runtime binary is not configured",
        },
      });
      return true;
    }

    const owner = String(req.headers["x-harness-session"] || "web-default")
      .replace(/[^A-Za-z0-9_-]/g, "")
      .slice(0, 64) || "web-default";

    await mkdir(uploadRoot, { recursive: true });
    const sub = pathname.slice("/api/harness/v2".length) || "/";

    try {
      if (req.method === "GET" && sub === "/capabilities") {
        const out = await runCliV2(binPath, v2Root, uploadRoot, owner, ["doctor"]);
        sendJson(res, out.exitCode === 0 ? 200 : 503, {
          ...out.json,
          executionEnabled: execEnabled,
        });
        return true;
      }

      if (!execEnabled) {
        sendJson(res, 503, {
          error: {
            code: "TOOL_UNAVAILABLE",
            message: "Harness V2 execution is disabled on this server",
          },
        });
        return true;
      }

      // POST /api/harness/v2/resources — upload content into server-owned uploadRoot and bind
      if (req.method === "POST" && sub === "/resources") {
        const body = await readJsonBody(req);
        const rawName = typeof body.filename === "string" ? path.basename(body.filename) : "upload.csv";
        const safeName = rawName.replace(/[^A-Za-z0-9._-]/g, "_") || "upload.csv";
        const content = typeof body.contentBase64 === "string"
          ? Buffer.from(body.contentBase64, "base64")
          : typeof body.content === "string"
            ? Buffer.from(body.content, "utf8")
            : null;
        if (!content) {
          sendJson(res, 422, { error: { code: "INVALID_PARAMS", message: "Missing content or contentBase64" } });
          return true;
        }
        const ownerDir = path.join(uploadRoot, owner, randomUUID());
        await mkdir(ownerDir, { recursive: true });
        const target = path.join(ownerDir, safeName);
        await writeFile(target, content);

        const out = await runCliV2(binPath, v2Root, uploadRoot, owner, [
          "bind",
          "--file",
          target,
        ]);
        sendJson(
          res,
          out.exitCode === 0 ? 200 : mapErrorStatus(out.json?.error?.code),
          out.json,
        );
        return true;
      }

      // POST /api/harness/v2/runs — prepare a run
      if (req.method === "POST" && sub === "/runs") {
        const body = await readJsonBody(req);
        const out = await runCliV2(binPath, v2Root, uploadRoot, owner, ["prepare"], body);
        sendJson(
          res,
          out.exitCode === 0 ? 200 : mapErrorStatus(out.json?.error?.code),
          out.json,
        );
        return true;
      }

      // POST /api/harness/v2/runs/:id/commands
      const cmdMatch = sub.match(/^\/runs\/([A-Za-z0-9_-]+)\/commands$/);
      if (req.method === "POST" && cmdMatch) {
        const pathRunId = cmdMatch[1];
        const body = await readJsonBody(req);
        if (body.runId !== pathRunId) {
          sendJson(res, 422, {
            error: { code: "INVALID_PARAMS", message: "Path runId does not match body runId" },
          });
          return true;
        }
        const out = await runCliV2(
          binPath,
          v2Root,
          uploadRoot,
          owner,
          ["command", "--advance"],
          body,
        );
        sendJson(
          res,
          out.exitCode === 0 ? 200 : mapErrorStatus(out.json?.error?.code),
          out.json,
        );
        return true;
      }

      // GET /api/harness/v2/runs/:id/events
      const evMatch = sub.match(/^\/runs\/([A-Za-z0-9_-]+)\/events$/);
      if (req.method === "GET" && evMatch) {
        const afterSeq = searchParams.get("afterSeq") || "0";
        const out = await runCliV2(binPath, v2Root, uploadRoot, owner, [
          "events",
          evMatch[1],
          "--after-seq",
          afterSeq,
        ]);
        sendJson(
          res,
          out.exitCode === 0 ? 200 : mapErrorStatus(out.json?.error?.code),
          out.json,
        );
        return true;
      }

      // GET /api/harness/v2/runs/:id/artifacts/:resourceId
      const artMatch = sub.match(/^\/runs\/([A-Za-z0-9_-]+)\/artifacts\/([A-Za-z0-9_-]+)$/);
      if (req.method === "GET" && artMatch) {
        const tmpOut = path.join(uploadRoot, owner, `dl-${randomUUID()}.bin`);
        await mkdir(path.dirname(tmpOut), { recursive: true });
        const out = await runCliV2(binPath, v2Root, uploadRoot, owner, [
          "artifact",
          artMatch[1],
          artMatch[2],
          "--output",
          tmpOut,
        ]);
        if (out.exitCode !== 0) {
          sendJson(res, mapErrorStatus(out.json?.error?.code), out.json);
          return true;
        }
        const bytes = await readFile(tmpOut);
        const label = String(out.json?.artifact?.label || "artifact.bin").replace(/[^A-Za-z0-9._-]/g, "_");
        res.writeHead(200, {
          "content-type": "application/octet-stream",
          "content-disposition": `attachment; filename="${label}"`,
          "cache-control": "no-store",
        });
        res.end(bytes);
        return true;
      }

      // GET /api/harness/v2/runs/:id
      const runMatch = sub.match(/^\/runs\/([A-Za-z0-9_-]+)$/);
      if (req.method === "GET" && runMatch) {
        const out = await runCliV2(binPath, v2Root, uploadRoot, owner, ["status", runMatch[1]]);
        sendJson(
          res,
          out.exitCode === 0 ? 200 : mapErrorStatus(out.json?.error?.code),
          out.json,
        );
        return true;
      }

      sendJson(res, 404, { error: { code: "NOT_FOUND", message: "Unknown Harness V2 endpoint" } });
      return true;
    } catch (err: any) {
      sendJson(res, err?.statusCode || 500, {
        error: { code: "INTERNAL_ERROR", message: String(err?.message ?? err) },
      });
      return true;
    }
  };
}
