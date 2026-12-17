import { existsSync } from "node:fs";
import { mkdir, mkdtemp, rm } from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import { createInterface } from "node:readline/promises";
import {
  BuiltinTsAgentEngine,
  GdalService,
  LocalGisMcpServer,
  buildScopeSummary,
  createSessionScope,
  datasetHandleFromInfo,
  defaultAllowedOutputDir,
  serveLocalGisMcpStdio,
  type AgentRunEvent,
  type ChatModelConfig,
  type CheckpointDecision,
  type CheckpointRequest,
  type DatasetHandle,
  type DatasetHandleId,
  type EditableFieldSpec,
  type SessionScope,
} from "@db-studio/ai";

export interface GisAgentCliOptions {
  files: string[];
  prompt?: string;
  yes?: boolean;
  autoApproveTempSteps?: boolean;
  outputDir?: string;
  modelConfig: ChatModelConfig;
  streamJson?: boolean;
  env?: NodeJS.ProcessEnv;
  stdout?: NodeJS.WritableStream;
  stderr?: NodeJS.WritableStream;
  stdin?: NodeJS.ReadableStream;
}

export interface GisAgentCliResult {
  runId?: string;
  status: "completed" | "aborted" | "failed";
  error?: string;
  finalOutputs: DatasetHandle[];
  plan: Array<{ stepId: string; toolName: string; status: string; outputHandle?: string; summary?: string }>;
}

function writeLine(stream: NodeJS.WritableStream, text: string): void {
  stream.write(text + "\n");
}

function formatEventForHuman(event: AgentRunEvent): string | null {
  switch (event.type) {
    case "run_started": return `▶ 运行开始 ${event.runId}`;
    case "step_started": return `▶ [${event.stepId}] ${event.title} (${event.toolName})`;
    case "step_progress": return `  … ${Math.round(event.percent)}%${event.message ? ` ${event.message}` : ""}`;
    case "tool_called": return `  → 调用 ${event.toolName} ${JSON.stringify(event.sanitizedArgs)}`;
    case "tool_result": return `  ✔ ${event.summary}${event.warnings.length ? ` [警告: ${event.warnings.join("; ")}]` : ""}`;
    case "checkpoint_requested": return `⏸ 等待确认 [${event.kind}] ${event.title}`;
    case "checkpoint_resolved": return `  ✓ 确认结果：${event.decision}`;
    case "log_chunk": return `[${event.source.toUpperCase()}]${event.level === "debug" ? " [DEBUG]" : event.level === "warn" ? " [WARN]" : event.level === "error" ? " [ERROR]" : ""} ${event.text}`;
    case "run_completed": return `✔ 运行完成，产出 ${event.finalOutputs.map((handle) => handle.handleId).join(", ") || "(无临时图层)"}（${event.durationMs}ms）`;
    case "run_aborted": return `■ 运行已中止：${event.reason}`;
    case "run_failed": return `✖ 运行失败：${event.error}`;
    case "plan_updated": return null;
    default: return null;
  }
}

function describeField(field: EditableFieldSpec): string {
  const options = field.options?.length
    ? ` (${field.options.map((option) => `${option.label}=${String(option.value)}`).join(" / ")})`
    : "";
  return `${field.key} [${field.type}] = ${JSON.stringify(field.value)}${field.label ? ` // ${field.label}` : ""}${options}`;
}

async function promptForCheckpoint(
  rl: ReturnType<typeof createInterface>,
  event: Extract<AgentRunEvent, { type: "checkpoint_requested" }>,
  stderr: NodeJS.WritableStream,
): Promise<CheckpointDecision> {
  writeLine(stderr, "");
  writeLine(stderr, `确认卡片 [${event.kind}] ${event.title}`);
  if (event.warnings?.length) {
    for (const warning of event.warnings) writeLine(stderr, `  ⚠ ${warning}`);
  }
  if (event.editableSchema?.length) {
    writeLine(stderr, "可编辑参数：");
    for (const field of event.editableSchema) writeLine(stderr, `  - ${describeField(field)}`);
  }
  let optionId: string | undefined;
  if (event.options?.length) {
    event.options.forEach((option, index) => {
      writeLine(stderr, `  ${index + 1}. ${option.id} - ${option.label}${option.recommended ? "（推荐）" : ""}${option.description ? `：${option.description}` : ""}`);
    });
    const defaultOption = event.options.find((option) => option.recommended) ?? event.options[0];
    const answer = (await rl.question(`选择选项 [1-${event.options.length}]（回车默认 ${defaultOption?.id}）: `)).trim();
    if (answer) {
      const index = Number(answer);
      if (Number.isInteger(index) && index >= 1 && index <= event.options.length) {
        optionId = event.options[index - 1]!.id;
      } else if (event.options.some((option) => option.id === answer)) {
        optionId = answer;
      } else {
        writeLine(stderr, "无效选项，使用默认推荐项。");
        optionId = defaultOption?.id;
      }
    } else {
      optionId = defaultOption?.id;
    }
    if (optionId === "cancel") {
      return { checkpointId: event.checkpointId, decision: "rejected", optionId };
    }
  }
  if (event.editableSchema?.length) {
    const answer = (await rl.question("修改参数（key=value，多组用逗号分隔；回车保留当前值）: ")).trim();
    if (answer) {
      const modified: Record<string, unknown> = {};
      for (const pair of answer.split(",")) {
        const index = pair.indexOf("=");
        if (index <= 0) continue;
        const key = pair.slice(0, index).trim();
        const raw = pair.slice(index + 1).trim();
        const field = event.editableSchema.find((candidate) => candidate.key === key);
        if (!field) continue;
        if (field.type === "number") modified[key] = Number(raw);
        else if (field.type === "boolean") modified[key] = raw === "true" || raw === "1";
        else modified[key] = raw;
      }
      if (Object.keys(modified).length > 0) {
        return { checkpointId: event.checkpointId, decision: "modified", modifiedArgs: modified, ...(optionId ? { optionId } : {}) };
      }
    }
  }
  if (!event.options?.length) {
    const answer = (await rl.question("批准执行？[Y/n]: ")).trim().toLowerCase();
    if (answer === "n" || answer === "no") {
      return { checkpointId: event.checkpointId, decision: "rejected" };
    }
  }
  return { checkpointId: event.checkpointId, decision: "approved", ...(optionId ? { optionId } : {}) };
}

/**
 * CLI entry for the controlled GIS Agent: files must be selected before the
 * run; human logs stream to stderr (or NDJSON events to stdout with --stream).
 */
export async function runGisAgentCli(options: GisAgentCliOptions): Promise<GisAgentCliResult> {
  const env = options.env ?? process.env;
  const stdout = options.stdout ?? process.stdout;
  const stderr = options.stderr ?? process.stderr;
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
  const scope: SessionScope = createSessionScope({
    sessionId: `cli-gis-${Date.now().toString(36)}`,
    activeInputs: handles,
    allowedOutputDir,
  });

  let prompt = options.prompt?.trim();
  let interactive: ReturnType<typeof createInterface> | undefined;
  if (!prompt) {
    if (!process.stdin.isTTY && !options.stdin) {
      throw new Error("请提供 --prompt 指定 GIS 指令，或在交互式终端中输入。");
    }
    interactive = createInterface({ input: options.stdin ?? process.stdin, output: stderr as never });
    prompt = (await interactive.question("请输入 GIS 处理指令: ")).trim();
    if (!prompt) throw new Error("GIS 处理指令不能为空。");
  }

  const engine = new BuiltinTsAgentEngine({ env });
  const result: GisAgentCliResult = { status: "failed", finalOutputs: [], plan: [] };
  let runId: string | undefined;
  let runFailure: string | undefined;
  let runAborted: string | undefined;
  let autoApprovedCount = 0;
  let pendingQuestions: Promise<void> = Promise.resolve();

  const handleCheckpoint = (event: Extract<AgentRunEvent, { type: "checkpoint_requested" }>): void => {
    if (!runId) return;
    if (options.yes) {
      autoApprovedCount += 1;
      let decision: CheckpointDecision;
      if (event.kind === "ambiguity") {
        const recommended = event.options?.find((option) => option.recommended)
          ?? event.options?.find((option) => option.id !== "cancel");
        if (!recommended || recommended.id === "specify_source_crs" || recommended.id === "cancel") {
          decision = { checkpointId: event.checkpointId, decision: "rejected", optionId: "cancel" };
        } else {
          decision = { checkpointId: event.checkpointId, decision: "approved", optionId: recommended.id };
        }
      } else {
        decision = { checkpointId: event.checkpointId, decision: "approved" };
      }
      void engine.resolveCheckpoint(runId, event.checkpointId, decision);
      return;
    }
    pendingQuestions = pendingQuestions.then(async () => {
      if (!interactive) {
        interactive = createInterface({ input: options.stdin ?? process.stdin, output: stderr as never });
      }
      try {
        const decision = await promptForCheckpoint(interactive, event, stderr);
        await engine.resolveCheckpoint(runId!, event.checkpointId, decision);
      } catch (error) {
        await engine.resolveCheckpoint(runId!, event.checkpointId, {
          checkpointId: event.checkpointId,
          decision: "rejected",
          reason: error instanceof Error ? error.message : String(error),
        });
      }
    });
  };

  engine.onEvent((event) => {
    if (options.streamJson) {
      writeLine(stdout, JSON.stringify(event));
    } else {
      const line = formatEventForHuman(event);
      if (line) writeLine(stderr, line);
    }
    if (event.type === "run_started") runId = event.runId;
    if (event.type === "checkpoint_requested") handleCheckpoint(event);
    if (event.type === "run_failed") runFailure = event.error;
    if (event.type === "run_aborted") runAborted = event.reason;
  });

  try {
    const started = await engine.startRun({
      sessionId: scope.sessionId,
      userPrompt: prompt,
      scopeSnapshot: buildScopeSummary(scope, { autoApproveTempSteps: options.autoApproveTempSteps }),
      scope,
      modelConfig: options.modelConfig,
      autoApproveTempSteps: options.autoApproveTempSteps === true,
    });
    runId = started.runId;
    await engine.waitForRun(started.runId);
    await pendingQuestions;
    const snapshot = engine.getRunSnapshot(started.runId);
    result.runId = started.runId;
    result.status = snapshot.status === "completed" ? "completed" : snapshot.status === "aborted" ? "aborted" : "failed";
    if (runFailure) result.error = runFailure;
    if (runAborted) result.error = runAborted;
    result.finalOutputs = snapshot.finalOutputs;
    result.plan = snapshot.plan.map((step) => ({
      stepId: step.stepId,
      toolName: step.toolName,
      status: step.status,
      ...(step.outputHandle ? { outputHandle: step.outputHandle } : {}),
      ...(step.summary ? { summary: step.summary } : {}),
    }));
    if (!options.streamJson) {
      writeLine(stdout, JSON.stringify({
        runId: result.runId,
        status: result.status,
        allowedOutputDir,
        finalOutputs: result.finalOutputs.map((handle) => ({
          handleId: handle.handleId,
          displayName: handle.displayName,
          metadata: handle.metadata,
        })),
        plan: result.plan,
        autoApprovedCheckpoints: autoApprovedCount,
        ...(result.error ? { error: result.error } : {}),
      }, null, 2));
    }
    return result;
  } finally {
    interactive?.close();
  }
}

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
