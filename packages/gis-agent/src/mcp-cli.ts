import { existsSync } from "node:fs";
import { mkdir, mkdtemp, rm } from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import { GdalService } from "@db-studio/gis";
import { serveLocalGisMcpStdio } from "./mcp/server.js";
import { createSessionScope, datasetHandleFromInfo, defaultAllowedOutputDir } from "./scope.js";
import type { CheckpointDecision, CheckpointRequest, DatasetHandle, DatasetHandleId, SessionScope } from "./types.js";

export interface GisMcpCliOptions {
  files: string[];
  outputDir?: string;
  yes?: boolean;
  autoApproveTempSteps?: boolean;
  env?: NodeJS.ProcessEnv;
  stdin?: NodeJS.ReadableStream;
  stdout?: NodeJS.WritableStream;
  stderr?: NodeJS.WritableStream;
}

/**
 * Serves the controlled GIS tool registry as a local stdio MCP server for
 * Codex CLI/SDK. Only gis_* tools are exposed; L3 writes require --yes or an
 * external approval bridge, and temp workspaces are cleaned when stdin closes.
 */
export async function runGisMcpCli(options: GisMcpCliOptions): Promise<{ closed: true }> {
  const env = options.env ?? process.env;
  const files = options.files.map((file) => file.trim()).filter(Boolean);
  if (files.length === 0) {
    throw new Error("请先通过 --files 或 --file 选择至少一个矢量文件（Active Layers）。");
  }
  for (const file of files) {
    if (!existsSync(path.resolve(file))) throw new Error(`所选矢量文件不存在：${file}`);
  }
  const gdal = new GdalService(env);
  const handles: DatasetHandle[] = [];
  for (let index = 0; index < files.length; index += 1) {
    const resolved = path.resolve(files[index]!);
    const info = await gdal.inspect(resolved);
    handles.push(datasetHandleFromInfo(`L${index + 1}` as DatasetHandleId, "local_file", resolved, info));
  }
  const allowedOutputDir = path.resolve(options.outputDir?.trim() || defaultAllowedOutputDir(files));
  await mkdir(allowedOutputDir, { recursive: true });
  const tempDir = await mkdtemp(path.join(os.tmpdir(), "dbstudio-gis-mcp-"));
  const scope: SessionScope = createSessionScope({
    sessionId: `mcp-gis-${Date.now().toString(36)}`,
    activeInputs: handles,
    allowedOutputDir,
    sessionTempDir: tempDir,
  });
  const approve = async (request: CheckpointRequest): Promise<CheckpointDecision> => {
    if (options.yes) {
      if (request.kind === "ambiguity") {
        const recommended = request.options?.find((option) => option.recommended)
          ?? request.options?.find((option) => option.id !== "cancel" && option.id !== "specify_source_crs");
        if (!recommended || recommended.id === "cancel" || recommended.id === "specify_source_crs") {
          return { checkpointId: request.checkpointId, decision: "rejected", optionId: "cancel" };
        }
        return { checkpointId: request.checkpointId, decision: "approved", optionId: recommended.id };
      }
      return { checkpointId: request.checkpointId, decision: "approved" };
    }
    if (request.kind === "plan_approval" && options.autoApproveTempSteps) {
      return { checkpointId: request.checkpointId, decision: "approved" };
    }
    options.stderr?.write(`[MCP] 拒绝需要审批的操作（使用 --yes 允许 L3 写入）：${request.title}\n`);
    return { checkpointId: request.checkpointId, decision: "rejected", reason: "MCP 宿主未提供审批" };
  };
  const input: NodeJS.ReadableStream = options.stdin ?? process.stdin;
  const output: NodeJS.WritableStream = options.stdout ?? process.stdout;
  return new Promise<{ closed: true }>((resolve) => {
    const { server, close, done } = serveLocalGisMcpStdio({
      scope,
      env,
      approve,
      autoApproveTempSteps: options.autoApproveTempSteps === true,
      serverInfo: { name: "db-studio-gis", version: "0.1.0" },
    }, input, output);
    let settled = false;
    const finish = () => {
      if (settled) return;
      if (!(input as unknown as { readableEnded?: boolean }).readableEnded) {
        // Wait for readline to drain all lines and the request queue to settle.
        close();
      }
      void done.catch(() => undefined).then(() => rm(tempDir, { recursive: true, force: true }).catch(() => undefined)).finally(() => {
        if (settled) return;
        settled = true;
        resolve({ closed: true });
      });
    };
    input.once("end", finish);
    input.once("close", finish);
    if ((input as unknown as { readableEnded?: boolean }).readableEnded) finish();
    void server;
  });
}
