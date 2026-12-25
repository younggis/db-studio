import { randomUUID } from "node:crypto";
import { existsSync } from "node:fs";
import { appendFile, copyFile, mkdir, mkdtemp, readFile, readdir, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import {
  GdalService,
  crsUnitOf,
  isRasterFilePath,
  type GdalPostgresConnection,
  type GisLayerInfo,
  type PostgisExecutorFactory,
} from "@db-studio/gis";
import { BuiltinTsAgentEngine, type AgentRuntimeFactory, type AgentSystemPromptBuilder } from "./engine.js";
import { SpatialHarnessMemory, buildSessionManifests } from "./harness.js";
import {
  ScopeGuard,
  buildScopeSummary,
  createSessionScope,
  datasetHandleFromInfo,
  datasetHandleFromRasterInfo,
  defaultAllowedOutputDir,
  isRasterHandle,
} from "./scope.js";
import {
  compilePipelineTemplate,
  defaultTemplateInputMapping,
  templateSummary,
  validatePipelineTemplate,
  validateTemplateMapping,
  type GisPipelineTemplate,
} from "./templates.js";
import type { GisDatabaseTransferBridge, GisToolRegistry } from "./tools.js";
import type {
  AgentModelClient,
  AgentRunEvent,
  CheckpointDecision,
  DatasetHandle,
  DatasetHandleId,
  SessionScope,
  SessionScopeSummary,
} from "./types.js";
import { publicHandle } from "./types.js";

export interface GisAgentSessionFileInput {
  path: string;
  layerName?: string;
}

export interface CreateGisAgentSessionInput {
  sessionId?: string;
  files?: Array<string | GisAgentSessionFileInput>;
  allowedOutputDir?: string;
  allowOverwrite?: boolean;
  autoApproveTempSteps?: boolean;
  authorizedConnections?: SessionScope["authorizedConnections"];
}

export interface StartGisAgentRunInput {
  sessionId: string;
  prompt: string;
  modelId?: string;
  autoApproveTempSteps?: boolean;
  autoApproveAllSteps?: boolean;
}

export interface GisAgentSessionManagerOptions {
  dataDirectory: string;
  env?: NodeJS.ProcessEnv;
  resolveConnection?: (connectionId: string) => Promise<GdalPostgresConnection | undefined>;
  createPostgisExecutor?: PostgisExecutorFactory;
  databaseTransfer?: GisDatabaseTransferBridge;
  inspectPostgresTable?: (table: string, connection: GdalPostgresConnection) => Promise<GisLayerInfo>;
  /** Test hook / host override for the model transport used by session runs. */
  modelClient?: AgentModelClient;
  /** Resolves a model client for a run/model id. Keeps provider config out of this module. */
  resolveModelClient?: (modelId?: string) => Promise<AgentModelClient | undefined>;
  registry?: GisToolRegistry;
  createRuntime?: AgentRuntimeFactory;
  systemPrompt?: AgentSystemPromptBuilder;
  now?: () => Date;
  onEvent?: (sessionId: string, event: AgentRunEvent) => void;
  throttleMs?: number;
}

interface SessionRecord {
  sessionId: string;
  scope: SessionScope;
  guard: ScopeGuard;
  engine: BuiltinTsAgentEngine;
  unsubscribe: () => void;
  sessionDir: string;
  tempDir: string;
  logsDir: string;
  createdAt: number;
  eventsByRun: Map<string, AgentRunEvent[]>;
  runFiles: Map<string, string>;
  runStatuses: Map<string, { status: string; startedAt: number }>;
  harnessMemory: SpatialHarnessMemory;
}

function publicError(error: unknown): Error {
  return error instanceof Error ? error : new Error(String(error));
}

/**
 * Sidecar-owned lifecycle manager for GIS Agent sessions. It registers the
 * explicitly selected files as read-only handles, isolates temporary files,
 * persists every run event to NDJSON, and batches high-frequency log/progress
 * events before forwarding them to the UI over IPC.
 */
export class GisAgentSessionManager {
  private readonly options: GisAgentSessionManagerOptions;
  private readonly dataDirectory: string;
  private readonly env: NodeJS.ProcessEnv;
  private inspector: GdalService;
  private readonly sessions = new Map<string, SessionRecord>();
  private readonly runIndex = new Map<string, string>();
  private readonly deliveryBuffer = new Map<string, AgentRunEvent[]>();
  private readonly runSessionIndex = new Map<string, SessionRecord>();
  private throttleTimer: NodeJS.Timeout | undefined;
  private persistQueue: Promise<void> = Promise.resolve();
  private disposed = false;

  constructor(options: GisAgentSessionManagerOptions) {
    this.options = options;
    this.dataDirectory = path.resolve(options.dataDirectory);
    this.env = options.env ?? process.env;
    this.inspector = new GdalService(this.env);
  }

  private newSessionId(): string {
    return `gis-session-${Date.now().toString(36)}-${randomUUID().slice(0, 8)}`;
  }

  private nextInputHandle(record: SessionRecord): DatasetHandleId {
    let max = 0;
    for (const key of record.scope.activeInputs.keys()) {
      const match = /^L(\d+)$/.exec(key);
      if (match) max = Math.max(max, Number(match[1]));
    }
    return `L${max + 1}`;
  }

  private normalizeFiles(files: CreateGisAgentSessionInput["files"]): GisAgentSessionFileInput[] {
    return (files ?? []).map((entry) => {
      if (typeof entry === "string") return { path: entry };
      if (!entry || typeof entry.path !== "string" || !entry.path.trim()) {
        throw new Error("每个输入文件必须提供非空路径。");
      }
      return { path: entry.path, layerName: entry.layerName };
    });
  }

  private async inspectInputFile(input: GisAgentSessionFileInput, handleId: DatasetHandleId): Promise<DatasetHandle> {
    const resolved = path.resolve(input.path);
    if (!existsSync(resolved)) throw new Error(`所选文件不存在：${resolved}`);
    if (isRasterFilePath(resolved)) {
      const info = await this.inspector.inspectRaster(resolved);
      return datasetHandleFromRasterInfo(handleId, "local_file", resolved, info);
    }
    const info = await this.inspector.inspect(resolved);
    return datasetHandleFromInfo(handleId, "local_file", resolved, info, input.layerName);
  }

  async createSession(input: CreateGisAgentSessionInput = {}): Promise<{
    sessionId: string;
    scope: SessionScopeSummary;
    engineId: "builtin-ts";
  }> {
    if (this.disposed) throw new Error("GIS Agent 会话管理器已关闭。");
    const files = this.normalizeFiles(input.files);
    const sessionId = input.sessionId?.trim() || this.newSessionId();
    if (this.sessions.has(sessionId)) throw new Error(`会话 '${sessionId}' 已存在。`);
    if (!/^[A-Za-z0-9_.:-]{1,128}$/.test(sessionId)) {
      throw new Error("sessionId 只能包含字母、数字、下划线、点、冒号和短横线。");
    }
    const sessionDir = path.join(this.dataDirectory, "gis-agent-sessions", sessionId);
    const tempDir = path.join(sessionDir, "tmp");
    const logsDir = path.join(sessionDir, "logs");
    await Promise.all([mkdir(tempDir, { recursive: true }), mkdir(logsDir, { recursive: true })]);
    const activeInputs: DatasetHandle[] = [];
    for (let index = 0; index < files.length; index += 1) {
      const handleId = `L${index + 1}` as DatasetHandleId;
      activeInputs.push(await this.inspectInputFile(files[index]!, handleId));
    }
    const allowedOutputDir = path.resolve(
      input.allowedOutputDir?.trim()
        ? input.allowedOutputDir
        : defaultAllowedOutputDir(files.map((file) => file.path)),
    );
    await mkdir(allowedOutputDir, { recursive: true });
    const scope = createSessionScope({
      sessionId,
      activeInputs,
      allowedOutputDir,
      sessionTempDir: tempDir,
      authorizedConnections: input.authorizedConnections ?? {},
      allowOverwrite: input.allowOverwrite === true,
    });
    const record = await this.attachSession(scope, sessionDir, tempDir, logsDir);
    if (input.autoApproveTempSteps) {
      // Stored on the session for default startRun behavior via metadata map.
      this.autoApproveDefaults.set(sessionId, true);
    }
    return { sessionId, scope: buildScopeSummary(scope, { autoApproveTempSteps: input.autoApproveTempSteps }), engineId: "builtin-ts" };
  }

  private readonly autoApproveDefaults = new Map<string, boolean>();

  private async attachSession(
    scope: SessionScope,
    sessionDir: string,
    tempDir: string,
    logsDir: string,
  ): Promise<SessionRecord> {
    let record!: SessionRecord;
    const engine = new BuiltinTsAgentEngine({
      env: this.env,
      registry: this.options.registry,
      modelClient: this.options.modelClient,
      resolveConnection: this.options.resolveConnection,
      createPostgisExecutor: this.options.createPostgisExecutor,
      databaseTransfer: this.options.databaseTransfer,
      createRuntime: this.options.createRuntime,
      systemPrompt: this.options.systemPrompt,
      now: this.options.now,
    });
    const unsubscribe = engine.onEvent((event) => {
      record.eventsByRun.get(event.runId)?.push(event) ?? record.eventsByRun.set(event.runId, [event]);
      const events = record.eventsByRun.get(event.runId)!;
      if (events.length > 100_000) events.splice(0, events.length - 100_000);
      const logFile = record.runFiles.get(event.runId) ?? path.join(record.logsDir, `${event.runId}.jsonl`);
      record.runFiles.set(event.runId, logFile);
      this.runSessionIndex.set(event.runId, record);
      const line = JSON.stringify(event) + "\n";
      this.persistQueue = this.persistQueue
        .then(() => appendFile(logFile, line, "utf8"))
        .catch(() => undefined);
      if (
        event.type === "run_completed" ||
        event.type === "run_failed" ||
        (event.type === "harness_event" &&
          (event.event.type === "step_verified" ||
            event.event.type === "paused_on_error" ||
            event.event.type === "turn_completed"))
      ) {
        const memoryFile = path.join(record.sessionDir, "harness-memory.json");
        const payload = JSON.stringify(record.harnessMemory.serialize(), null, 2);
        this.persistQueue = this.persistQueue
          .then(() => writeFile(memoryFile, payload, "utf8"))
          .catch(() => undefined);
      }
      const runStatus = record.runStatuses.get(event.runId) ?? { status: "running", startedAt: Date.now() };
      if (event.type === "run_completed") runStatus.status = "completed";
      else if (event.type === "run_aborted") runStatus.status = "aborted";
      else if (event.type === "run_failed") runStatus.status = "failed";
      record.runStatuses.set(event.runId, runStatus);
      this.enqueueDelivery(record, event);
      if (event.type === "run_completed" || event.type === "run_aborted" || event.type === "run_failed") {
        this.flushDeliveryForRun(event.runId);
      }
    });
    record = {
      sessionId: scope.sessionId,
      scope,
      guard: new ScopeGuard(scope),
      engine,
      unsubscribe,
      sessionDir,
      tempDir,
      logsDir,
      createdAt: Date.now(),
      eventsByRun: new Map(),
      runFiles: new Map(),
      runStatuses: new Map(),
      harnessMemory: new SpatialHarnessMemory(),
    };
    const persistedMemoryPath = path.join(sessionDir, "harness-memory.json");
    if (existsSync(persistedMemoryPath)) {
      try {
        const raw = await readFile(persistedMemoryPath, "utf8");
        record.harnessMemory.restore(JSON.parse(raw));
      } catch {
        // Ignore malformed or partial harness memory snapshots.
      }
    }
    this.sessions.set(scope.sessionId, record);
    return record;
  }

  private enqueueDelivery(record: SessionRecord, event: AgentRunEvent): void {
    if (event.type === "log_chunk" || event.type === "step_progress") {
      const list = this.deliveryBuffer.get(event.runId) ?? [];
      list.push(event);
      this.deliveryBuffer.set(event.runId, list);
      if (!this.throttleTimer) {
        this.throttleTimer = setTimeout(() => {
          this.throttleTimer = undefined;
          this.flushAllDelivery();
        }, this.options.throttleMs ?? 100);
        this.throttleTimer.unref?.();
      }
      return;
    }
    // Lifecycle events flush buffered logs first to preserve ordering.
    this.flushDeliveryForRun(event.runId);
    this.deliver(record, event);
  }

  private flushDeliveryForRun(runId: string): void {
    const buffered = this.deliveryBuffer.get(runId);
    if (!buffered?.length) {
      this.deliveryBuffer.delete(runId);
      return;
    }
    this.deliveryBuffer.delete(runId);
    const record = this.runSessionIndex.get(runId);
    if (!record) return;
    for (const event of buffered) this.deliver(record, event);
  }

  private flushAllDelivery(): void {
    for (const runId of [...this.deliveryBuffer.keys()]) this.flushDeliveryForRun(runId);
  }

  private deliver(record: SessionRecord, event: AgentRunEvent): void {
    try {
      this.options.onEvent?.(record.sessionId, event);
    } catch { /* Delivery sinks must not break runs. */ }
  }

  /** Test/UI helper: flush any throttled log/progress events immediately. */
  flushEvents(): void {
    if (this.throttleTimer) {
      clearTimeout(this.throttleTimer);
      this.throttleTimer = undefined;
    }
    this.flushAllDelivery();
  }

  private requireSession(sessionId: string): SessionRecord {
    const record = this.sessions.get(sessionId);
    if (!record) throw new Error(`GIS Agent 会话不存在或已关闭：${sessionId}`);
    return record;
  }

  private requireRun(runId: string): SessionRecord {
    const sessionId = this.runIndex.get(runId);
    const record = sessionId ? this.sessions.get(sessionId) : undefined;
    if (!record) throw new Error(`GIS Agent 运行不存在或会话已关闭：${runId}`);
    return record;
  }

  getSession(sessionId: string): {
    sessionId: string;
    scope: SessionScopeSummary;
    runs: Array<{ runId: string; status: string; startedAt: number }>;
  } {
    const record = this.requireSession(sessionId);
    return {
      sessionId,
      scope: buildScopeSummary(record.scope, { autoApproveTempSteps: this.autoApproveDefaults.get(sessionId) }),
      runs: [...record.runStatuses.entries()].map(([runId, status]) => ({ runId, ...status })),
    };
  }

  summarizeSession(sessionId: string): SessionScopeSummary {
    const record = this.requireSession(sessionId);
    return buildScopeSummary(record.scope, { autoApproveTempSteps: this.autoApproveDefaults.get(sessionId) });
  }

  async addInputFiles(sessionId: string, files: Array<string | GisAgentSessionFileInput>): Promise<{
    added: ReturnType<typeof publicHandle>[];
    scope: SessionScopeSummary;
  }> {
    const record = this.requireSession(sessionId);
    const normalized = this.normalizeFiles(files);
    const added: DatasetHandle[] = [];
    for (const file of normalized) {
      const handleId = this.nextInputHandle(record);
      added.push(await this.inspectInputFile(file, handleId));
    }
    for (const handle of added) record.scope.activeInputs.set(handle.handleId, handle);
    return { added: added.map(publicHandle), scope: this.summarizeSession(sessionId) };
  }

  /** Writes an in-memory GeoJSON payload (e.g. SQL spatial result or built-in sample) into the session temp dir and registers it as L*. */
  async addGeoJson(
    sessionId: string,
    input: { filename: string; content: string },
  ): Promise<{ added: ReturnType<typeof publicHandle>; scope: SessionScopeSummary }> {
    const record = this.requireSession(sessionId);
    const rawName = (input?.filename || "layer.geojson").trim();
    const safeBase = path.basename(rawName).replace(/[<>:"/\\|?*\x00-\x1f]/g, "_") || "layer.geojson";
    const finalName = safeBase.toLowerCase().endsWith(".geojson") || safeBase.toLowerCase().endsWith(".json")
      ? safeBase
      : `${safeBase}.geojson`;
    const filePath = path.join(record.tempDir, `${Date.now().toString(36)}_${finalName}`);
    await mkdir(record.tempDir, { recursive: true });
    await writeFile(filePath, input.content, "utf8");
    const handleId = this.nextInputHandle(record);
    const handle = await this.inspectInputFile({ path: filePath }, handleId);
    handle.displayName = finalName;
    record.scope.activeInputs.set(handle.handleId, handle);
    return { added: publicHandle(handle), scope: this.summarizeSession(sessionId) };
  }

  /** Grants or updates database connection authorization on an active session. */
  authorizeConnection(
    sessionId: string,
    input: {
      connectionId: string;
      mode: "read_only" | "read_write";
      allowedSchemas?: string[];
    },
  ): { scope: SessionScopeSummary } {
    const record = this.requireSession(sessionId);
    const connectionId = input?.connectionId?.trim();
    if (!connectionId) throw new Error("授权数据库连接需要有效的 connectionId。");
    const mode = input.mode === "read_write" ? "read_write" : "read_only";
    const cleanedSchemas = Array.isArray(input.allowedSchemas)
      ? [...new Set(input.allowedSchemas.map((item) => item.trim()).filter(Boolean))]
      : undefined;
    if (cleanedSchemas) {
      for (const schema of cleanedSchemas) {
        if (!/^[A-Za-z_][A-Za-z0-9_$]*$/.test(schema)) {
          throw new Error(`非法 Schema 名称：${schema}`);
        }
      }
    }
    record.scope.authorizedConnections[connectionId] = {
      mode,
      ...(cleanedSchemas && cleanedSchemas.length > 0 ? { allowedSchemas: cleanedSchemas } : {}),
    };
    return { scope: this.summarizeSession(sessionId) };
  }

  /** Revokes database connection authorization from an active session. */
  revokeConnection(sessionId: string, connectionId: string): { scope: SessionScopeSummary } {
    const record = this.requireSession(sessionId);
    const id = connectionId?.trim();
    if (id && id in record.scope.authorizedConnections) {
      delete record.scope.authorizedConnections[id];
    }
    return { scope: this.summarizeSession(sessionId) };
  }

  /** Registers an authorized PostGIS table as a read-only workspace handle (L2…). */
  async addPostgisTable(sessionId: string, input: {
    connectionId: string;
    schema?: string;
    tableName: string;
  }): Promise<{ added: ReturnType<typeof publicHandle>; scope: SessionScopeSummary }> {
    const record = this.requireSession(sessionId);
    const connectionId = input?.connectionId?.trim();
    const schema = input?.schema?.trim() || "public";
    const tableName = input?.tableName?.trim();
    if (!connectionId || !tableName) throw new Error("添加 PostGIS 表需要 connectionId 与 tableName。");
    if (!/^[A-Za-z_][A-Za-z0-9_$]*$/.test(schema) || !/^[A-Za-z_][A-Za-z0-9_$]*$/.test(tableName)) {
      throw new Error("PostGIS schema/table 必须是合法 SQL 标识符。");
    }
    record.guard.authorizeConnection(connectionId, "read_only", schema);
    if (!this.options.resolveConnection) {
      throw new Error("凭据注入器不可用：Sidecar 未配置加密凭据解析器。");
    }
    const connection = await this.options.resolveConnection(connectionId);
    if (!connection) throw new Error(`无法解析已授权连接 '${connectionId}' 的凭据。`);
    const table = `${schema}.${tableName}`;
    const inspect = this.options.inspectPostgresTable
      ?? ((tableNameToInspect: string, conn: GdalPostgresConnection) => this.inspector.inspectPostgresTable(tableNameToInspect, conn));
    const layer = await inspect(table, connection);
    const handleId = this.nextInputHandle(record);
    const extent = layer.extent;
    const geometryColumn = layer.geometryFields?.[0]?.name ?? "geom";
    const handle: DatasetHandle = {
      handleId,
      kind: "postgis_table",
      displayName: table,
      connectionId,
      schema,
      tableName,
      layerName: layer.name || tableName,
      metadata: {
        driver: "PostgreSQL",
        geometryType: layer.geometryType ?? "Unknown",
        featureCount: layer.featureCount ?? 0,
        crsCode: layer.crs,
        crsUnit: crsUnitOf(layer.crs),
        bbox: extent ? [extent.minX, extent.minY, extent.maxX, extent.maxY] : null,
        geometryColumn,
        fields: layer.fields.map((field) => ({
          name: field.name,
          type: field.type,
          ...(field.width !== undefined ? { width: field.width } : {}),
        })),
      },
    };
    record.scope.activeInputs.set(handleId, handle);
    return { added: publicHandle(handle), scope: this.summarizeSession(sessionId) };
  }

  async startRun(input: StartGisAgentRunInput): Promise<{ runId: string; sessionId: string }> {
    const record = this.requireSession(input.sessionId);
    const prompt = typeof input.prompt === "string" ? input.prompt.trim() : "";
    if (!prompt) throw new Error("请输入 GIS 处理指令。");
    if (prompt.length > 20_000) throw new Error("GIS 处理指令不能超过 20,000 个字符。");
    const modelClient = this.options.modelClient
      ?? (this.options.resolveModelClient ? await this.options.resolveModelClient(input.modelId) : undefined);
    if (!modelClient) {
      throw new Error("未配置可用的 AI 对话模型，请先在设置中配置并启用 Chat 模型。");
    }
    const autoApproveAllSteps = input.autoApproveAllSteps === true;
    const autoApproveTempSteps = input.autoApproveTempSteps ?? this.autoApproveDefaults.get(input.sessionId) ?? false;
    const { runId } = await record.engine.startRun({
      sessionId: input.sessionId,
      userPrompt: prompt,
      scopeSnapshot: buildScopeSummary(record.scope, { autoApproveTempSteps: autoApproveTempSteps || autoApproveAllSteps }),
      scope: record.scope,
      harnessMemory: record.harnessMemory,
      modelClient,
      autoApproveTempSteps,
      autoApproveAllSteps,
    });
    this.runIndex.set(runId, input.sessionId);
    this.runSessionIndex.set(runId, record);
    return { runId, sessionId: input.sessionId };
  }

  async resolveCheckpoint(runId: string, checkpointId: string, decision: CheckpointDecision): Promise<void> {
    const record = this.requireRun(runId);
    await record.engine.resolveCheckpoint(runId, checkpointId, decision);
  }

  async pauseRun(runId: string): Promise<void> {
    await this.requireRun(runId).engine.pauseAfterCurrentStep(runId);
  }

  async steerRun(runId: string, guidance: string): Promise<void> {
    await this.requireRun(runId).engine.steerRun(runId, guidance);
  }

  async abortRun(runId: string, reason?: string): Promise<void> {
    const sessionId = this.runIndex.get(runId);
    const record = sessionId ? this.sessions.get(sessionId) : undefined;
    if (!record) return;
    await record.engine.abortRun(runId, reason);
  }

  async waitForRun(runId: string): Promise<void> {
    await this.requireRun(runId).engine.waitForRun(runId);
  }

  getSessionHarnessState(sessionId: string) {
    const record = this.requireSession(sessionId);
    return {
      manifests: buildSessionManifests(record.scope),
      turnMemory: record.harnessMemory.getTurnMemory(),
      failureFrame: record.harnessMemory.getFailureFrame(),
      lineage: record.harnessMemory.getAllLineage(),
    };
  }

  extractCleanLineage(sessionId: string, targetHandle: DatasetHandleId) {
    const record = this.requireSession(sessionId);
    return record.harnessMemory.extractCleanLineageSteps(targetHandle);
  }

  compileLineageToTemplate(
    sessionId: string,
    input: { name: string; description?: string; targetHandle: DatasetHandleId; sourceRunId?: string },
  ): GisPipelineTemplate {
    const record = this.requireSession(sessionId);
    const cleanNodes = record.harnessMemory.extractCleanLineageSteps(input.targetHandle);
    if (cleanNodes.length === 0) {
      throw new Error(`未找到目标句柄 ${input.targetHandle} 的有效血缘步骤，无法固化为 GP 模板。`);
    }
    const plan = cleanNodes.map((node, index) => ({
      stepId: node.stepId,
      index,
      title: node.stepTitle,
      toolName: node.toolName,
      risk: "L1" as const,
      status: "completed" as const,
      args: node.params,
      inputHandles: node.parentHandles as DatasetHandleId[],
      outputHandle: node.handleId as DatasetHandleId,
    }));
    return compilePipelineTemplate({
      name: input.name,
      description: input.description ?? `由 Spatial Harness 血缘剪枝自动固化（目标产出：${input.targetHandle}）`,
      sourceRunId: input.sourceRunId ?? `lineage-${sessionId}`,
      plan,
      scope: record.scope,
    });
  }

  getRunEvents(runId: string): AgentRunEvent[] {
    const record = this.requireRun(runId);
    return [...(record.eventsByRun.get(runId) ?? [])];
  }

  getRunSnapshot(runId: string): ReturnType<BuiltinTsAgentEngine["getRunSnapshot"]> {
    return this.requireRun(runId).engine.getRunSnapshot(runId);
  }

  async exportRunLog(runId: string, format: "json" | "log" = "json"): Promise<{
    runId: string;
    format: "json" | "log";
    filename: string;
    content: string;
  }> {
    const record = this.requireRun(runId);
    await this.persistQueue;
    const events = record.eventsByRun.get(runId) ?? [];
    if (format === "json") {
      return {
        runId,
        format,
        filename: `${runId}.json`,
        content: JSON.stringify({ runId, sessionId: record.sessionId, events }, null, 2),
      };
    }
    const lines: string[] = [];
    for (const event of events) {
      switch (event.type) {
        case "log_chunk":
          lines.push(`[${event.timestamp}] [${event.source.toUpperCase()}]${event.level === "debug" ? " [DEBUG]" : event.level === "warn" ? " [WARN]" : event.level === "error" ? " [ERROR]" : ""} ${event.text}`);
          break;
        case "step_started":
          lines.push(`[${event.timestamp}] [STEP] ${event.stepId} START ${event.toolName} ${event.title}`);
          break;
        case "step_progress":
          lines.push(`[${event.timestamp}] [STEP] ${event.stepId} ${event.percent}%${event.message ? ` ${event.message}` : ""}`);
          break;
        case "tool_called":
          lines.push(`[${event.timestamp}] [CALL] ${event.stepId} ${event.toolName} ${JSON.stringify(event.sanitizedArgs)}`);
          break;
        case "tool_result":
          lines.push(`[${event.timestamp}] [RESULT] ${event.stepId}${event.outputHandle ? ` -> ${event.outputHandle}` : ""} ${event.summary}${event.warnings.length ? ` warnings=${event.warnings.join(" | ")}` : ""} (${event.durationMs}ms)`);
          break;
        case "checkpoint_requested":
          lines.push(`[${event.timestamp}] [CHECKPOINT] ${event.checkpointId} ${event.kind} ${event.title}${event.warnings?.length ? ` warnings=${event.warnings.join(" | ")}` : ""}`);
          break;
        case "checkpoint_resolved":
          lines.push(`[${event.timestamp}] [CHECKPOINT] ${event.checkpointId} RESOLVED ${event.decision}`);
          break;
        case "run_started":
          lines.push(`[${event.timestamp}] [RUN] started ${event.runId} session=${event.sessionId}`);
          break;
        case "run_completed":
          lines.push(`[${event.timestamp}] [RUN] completed ${event.runId} outputs=${event.finalOutputs.map((handle) => handle.handleId).join(",") || "(none)"} (${event.durationMs}ms)`);
          break;
        case "run_aborted":
          lines.push(`[${event.timestamp}] [RUN] aborted ${event.runId}: ${event.reason}`);
          break;
        case "run_failed":
          lines.push(`[${event.timestamp}] [RUN] failed ${event.runId}: ${event.error}`);
          break;
        case "plan_updated":
          lines.push(`[${event.timestamp}] [PLAN] ${event.steps.map((step) => `${step.stepId}:${step.toolName}:${step.status}`).join(", ")}`);
          break;
        default:
          break;
      }
    }
    return { runId, format, filename: `${runId}.log`, content: lines.join("\n") + "\n" };
  }

  async readPersistedRunLog(runId: string): Promise<string> {
    const record = this.requireRun(runId);
    await this.persistQueue;
    const file = record.runFiles.get(runId);
    if (!file || !existsSync(file)) return "";
    return readFile(file, "utf8");
  }

  private requireLayerHandle(sessionId: string, handleId: string): { record: SessionRecord; handle: DatasetHandle; resolvedPath: string } {
    const record = this.requireSession(sessionId);
    if (!/^[LT]\d+$/.test(handleId)) throw new Error(`无效的图层句柄：${handleId}`);
    const id = handleId as DatasetHandleId;
    const handle = record.scope.activeInputs.get(id) ?? record.scope.tempLayers.get(id);
    if (!handle) throw new Error(`会话中不存在图层句柄：${handleId}`);
    if (!handle.resolvedPath) throw new Error(`图层 ${handleId} 不是本地文件或临时图层，无法直接预览/导出。`);
    const resolvedPath = path.resolve(handle.resolvedPath);
    if (!existsSync(resolvedPath)) throw new Error(`图层文件不存在：${resolvedPath}`);
    return { record, handle, resolvedPath };
  }

  describeLayer(sessionId: string, handleId: string): {
    handleId: string;
    displayName: string;
    extension: string;
    path: string;
    kind: "raster" | "vector";
  } {
    const { handle, resolvedPath } = this.requireLayerHandle(sessionId, handleId);
    const extension = path.extname(resolvedPath).toLowerCase();
    return {
      handleId: handle.handleId,
      displayName: handle.displayName || path.basename(resolvedPath),
      extension,
      path: resolvedPath,
      kind: isRasterHandle(handle) ? "raster" : "vector",
    };
  }

  async previewLayer(sessionId: string, handleId: string, options: { limit?: number; sourceEncoding?: string; acceptGarbledText?: boolean } = {}): Promise<Record<string, unknown>> {
    const record = this.requireSession(sessionId);
    if (!/^[LT]\d+$/.test(handleId)) throw new Error(`无效的图层句柄：${handleId}`);
    const id = handleId as DatasetHandleId;
    const rawHandle = record.scope.activeInputs.get(id) ?? record.scope.tempLayers.get(id);
    if (!rawHandle) throw new Error(`会话中不存在图层句柄：${handleId}`);
    const limit = Math.min(2_000, Math.max(1, Math.trunc(Number(options.limit ?? 500))));

    if (rawHandle.kind === "postgis_table") {
      if (!rawHandle.connectionId || !rawHandle.tableName) {
        throw new Error(`PostGIS 图层 ${handleId} 缺少连接或表信息。`);
      }
      const schema = rawHandle.schema || "public";
      record.guard.authorizeConnection(rawHandle.connectionId, "read_only", schema);
      if (!this.options.resolveConnection || !this.options.createPostgisExecutor) {
        throw new Error("当前宿主未配置 PostGIS 查询执行器，无法直接预览空间表。");
      }
      const connection = await this.options.resolveConnection(rawHandle.connectionId);
      if (!connection) throw new Error(`无法解析已授权连接 '${rawHandle.connectionId}' 的凭据。`);
      const executor = await this.options.createPostgisExecutor(connection);
      try {
        const quoteIdent = (name: string) => `"${name.replaceAll("\"", "\"\"")}"`;
        const geomCol = rawHandle.metadata.geometryColumn || "geom";
        const scalarFields = rawHandle.metadata.fields
          .filter((f) => f.name !== geomCol)
          .slice(0, 12);
        const selectCols = [
          ...scalarFields.map((f) => quoteIdent(f.name)),
          `ST_AsGeoJSON(CASE WHEN ST_SRID(${quoteIdent(geomCol)}) > 0 AND ST_SRID(${quoteIdent(geomCol)}) <> 4326 THEN ST_Transform(${quoteIdent(geomCol)}, 4326) ELSE ${quoteIdent(geomCol)} END) AS "__dbstudio_geojson"`,
        ].join(", ");
        const sql = `SELECT ${selectCols} FROM ${quoteIdent(schema)}.${quoteIdent(rawHandle.tableName)} WHERE ${quoteIdent(geomCol)} IS NOT NULL LIMIT ${limit}`;
        const queried = await executor.query(sql);
        const features: Array<{ geometry?: unknown; properties?: Record<string, unknown> }> = [];
        for (const row of queried.rows) {
          const rawJson = row.__dbstudio_geojson;
          if (typeof rawJson !== "string" || !rawJson) continue;
          let geometry: unknown;
          try {
            geometry = JSON.parse(rawJson);
          } catch {
            continue;
          }
          const properties: Record<string, unknown> = {};
          for (const field of scalarFields) {
            if (field.name in row) properties[field.name] = row[field.name];
          }
          features.push({ geometry, properties });
        }
        return {
          handle: publicHandle(rawHandle),
          path: `postgis://${rawHandle.connectionId}/${schema}.${rawHandle.tableName}`,
          directory: schema,
          kind: "vector",
          vectorPreview: {
            layer: `${schema}.${rawHandle.tableName}`,
            fields: scalarFields.map((f) => ({ name: f.name, type: f.type })),
            features,
            featureCount: rawHandle.metadata.featureCount ?? features.length,
            warnings: [],
            geometrySimplified: false,
          },
        };
      } finally {
        await executor.close?.().catch(() => undefined);
      }
    }

    const { handle, resolvedPath } = this.requireLayerHandle(sessionId, handleId);
    const base = {
      handle: publicHandle(handle),
      path: resolvedPath,
      directory: path.dirname(resolvedPath),
    };
    if (isRasterHandle(handle)) {
      const preview = await this.inspector.renderRasterPreview(resolvedPath, { maxSize: 768 });
      return {
        ...base,
        kind: "raster",
        rasterPreview: {
          dataUrl: preview.dataUrl,
          format: preview.format,
          source: preview.source,
        },
        bbox: preview.source.extent
          ? [preview.source.extent.minX, preview.source.extent.minY, preview.source.extent.maxX, preview.source.extent.maxY]
          : handle.metadata.bbox,
      };
    }
    // Overlay previews share one SVG map extent. After reprojection temp layers are
    // in metre-based CRS while inputs can be degrees; mixing raw coordinates makes
    // the union extent collapse to one pixel. Normalize non-geographic layers to
    // EPSG:4326 for display only (limit matches preview limit; original temp layer
    // and export remain unchanged in their real projected CRS).
    let previewPath = resolvedPath;
    let previewLayer = handle.layerName;
    let previewEncoding = options.sourceEncoding ?? handle.metadata.encoding;
    let previewTempDir: string | undefined;
    try {
      if (handle.metadata.crsUnit !== "degree") {
        previewTempDir = await mkdtemp(path.join(tmpdir(), "dbstudio-gis-preview-crs-"));
        previewPath = path.join(previewTempDir, "preview.geojson");
        await this.inspector.executeOgr2Ogr([
          "-f", "GeoJSON",
          previewPath,
          resolvedPath,
          ...(handle.layerName ? [handle.layerName] : []),
          "-nln", "preview",
          "-t_srs", "EPSG:4326",
          "-limit", String(limit),
          "-lco", "RFC7946=YES",
        ]);
        // A reprojected layer may still carry the original MapInfo attribute
        // bytes that are not valid UTF-8 (e.g. T1 from the G318 .tab). GDAL's
        // GeoJSON writer keeps those bytes, which then makes previewAttributes
        // reject the temporary file. Replace invalid sequences with U+FFFD in
        // this display-only copy; the actual temp layer is untouched.
        const previewBytes = await readFile(previewPath);
        await writeFile(previewPath, new TextDecoder("utf-8", { fatal: false }).decode(previewBytes), "utf8");
        previewLayer = "preview";
        previewEncoding = "UTF-8";
      }
      const preview = await this.inspector.previewAttributes(previewPath, {
        sourceLayer: previewLayer,
        sourceEncoding: previewEncoding,
        acceptGarbledText: options.acceptGarbledText,
        limit,
      });
      return {
        ...base,
        kind: "vector",
        vectorPreview: {
          layer: preview.layer,
          fields: preview.fields,
          features: preview.features,
          featureCount: preview.featureCount,
          encoding: preview.encoding,
          requiresUserChoice: preview.requiresUserChoice,
          ...(preview.encodingIssue ? { encodingIssue: preview.encodingIssue } : {}),
          warnings: preview.warnings,
          geometrySimplified: preview.geometrySimplified ?? false,
        },
      };
    } finally {
      if (previewTempDir) await rm(previewTempDir, { recursive: true, force: true }).catch(() => undefined);
    }
  }

  async exportLayer(sessionId: string, handleId: string, targetPath: string): Promise<{ path: string; handleId: string }> {
    const { handle, resolvedPath } = this.requireLayerHandle(sessionId, handleId);
    if (typeof targetPath !== "string" || !targetPath.trim()) throw new Error("导出目标路径不能为空。");
    const sourceExtension = path.extname(resolvedPath).toLowerCase();
    const requestedPath = path.resolve(targetPath);
    const requestedExtension = path.extname(requestedPath).toLowerCase();
    const destination = requestedExtension ? requestedPath : `${requestedPath}${sourceExtension}`;
    const targetExtension = path.extname(destination).toLowerCase();
    await mkdir(path.dirname(destination), { recursive: true });
    if (targetExtension === sourceExtension) {
      await copyFile(resolvedPath, destination);
    } else if (isRasterHandle(handle)) {
      await this.inspector.translateRaster(resolvedPath, destination);
    } else {
      await this.inspector.convert(resolvedPath, destination, {
        sourceLayer: handle.layerName,
        sourceEncoding: handle.metadata.encoding,
        targetLayerName: path.basename(destination, targetExtension),
      });
    }
    return { path: destination, handleId: handle.handleId };
  }

  async closeSession(sessionId: string): Promise<{ closed: true; sessionId: string }> {
    const record = this.sessions.get(sessionId);
    if (!record) return { closed: true, sessionId };
    const activeRuns = [...record.runStatuses.entries()]
      .filter(([, status]) => status.status === "running" || status.status === "waiting")
      .map(([runId]) => runId);
    for (const runId of activeRuns) {
      await record.engine.abortRun(runId, "会话关闭");
    }
    await Promise.allSettled(activeRuns.map((runId) => record.engine.waitForRun(runId)));
    this.flushAllDelivery();
    record.unsubscribe();
    await this.persistQueue;
    await rm(record.tempDir, { recursive: true, force: true }).catch(() => undefined);
    this.sessions.delete(sessionId);
    this.autoApproveDefaults.delete(sessionId);
    for (const [runId, sessionIdForKey] of [...this.runIndex.entries()]) {
      if (sessionIdForKey === sessionId) {
        this.runIndex.delete(runId);
        this.runSessionIndex.delete(runId);
      }
    }
    return { closed: true, sessionId };
  }

  async dispose(): Promise<void> {
    this.disposed = true;
    if (this.throttleTimer) {
      clearTimeout(this.throttleTimer);
      this.throttleTimer = undefined;
    }
    await Promise.all([...this.sessions.keys()].map((sessionId) => this.closeSession(sessionId)));
    this.flushAllDelivery();
    await this.persistQueue;
  }

  private templatesDirectory(): string {
    return path.join(this.dataDirectory, "gis-agent-templates");
  }

  private templatePath(templateId: string): string {
    if (!/^[A-Za-z0-9_.:-]{1,128}$/.test(templateId)) {
      throw new Error("模板 ID 只能包含字母、数字、下划线、点、冒号和短横线。");
    }
    return path.join(this.templatesDirectory(), `${templateId}.json`);
  }

  /** Saves a completed run's plan as a reusable ETL pipeline template. */
  async saveRunTemplate(runId: string, input: { name: string; description?: string; id?: string }): Promise<GisPipelineTemplate> {
    const record = this.requireRun(runId);
    const snapshot = record.engine.getRunSnapshot(runId);
    if (snapshot.status !== "completed") {
      throw new Error("只有已完成的运行才能保存为可复用模板。");
    }
    const template = compilePipelineTemplate({
      name: input?.name ?? "",
      description: input?.description,
      sourceRunId: runId,
      plan: snapshot.plan,
      scope: record.scope,
      id: input?.id,
    });
    await mkdir(this.templatesDirectory(), { recursive: true });
    const file = this.templatePath(template.id);
    await writeFile(file, JSON.stringify(template, null, 2), "utf8");
    return template;
  }

  async listTemplates(): Promise<Array<ReturnType<typeof templateSummary>>> {
    let entries: string[];
    try {
      entries = await readdir(this.templatesDirectory());
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code === "ENOENT") return [];
      throw error;
    }
    const templates: GisPipelineTemplate[] = [];
    for (const entry of entries) {
      if (!entry.endsWith(".json")) continue;
      try {
        const content = await readFile(path.join(this.templatesDirectory(), entry), "utf8");
        templates.push(validatePipelineTemplate(JSON.parse(content)));
      } catch {
        // Ignore unreadable/corrupted template files instead of breaking the picker.
      }
    }
    return templates
      .sort((a, b) => (a.createdAt < b.createdAt ? 1 : a.createdAt > b.createdAt ? -1 : 0))
      .map(templateSummary);
  }

  async getTemplate(templateId: string): Promise<GisPipelineTemplate> {
    const file = this.templatePath(templateId);
    let content: string;
    try {
      content = await readFile(file, "utf8");
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code === "ENOENT") {
        throw new Error(`模板不存在：${templateId}`);
      }
      throw error;
    }
    return validatePipelineTemplate(JSON.parse(content));
  }

  async deleteTemplate(templateId: string): Promise<{ deleted: true; templateId: string }> {
    await rm(this.templatePath(templateId), { force: true });
    return { deleted: true, templateId };
  }

  /** Replays a saved template deterministically in a session without calling the LLM. */
  async startTemplateRun(input: {
    sessionId: string;
    templateId: string;
    inputHandles?: Record<string, DatasetHandleId>;
    autoApproveTempSteps?: boolean;
    autoApproveAllSteps?: boolean;
  }): Promise<{ runId: string; sessionId: string; template: GisPipelineTemplate }> {
    const record = this.requireSession(input.sessionId);
    const template = await this.getTemplate(input.templateId);
    const mapping = input.inputHandles
      ? { ...input.inputHandles }
      : defaultTemplateInputMapping(template, record.scope);
    validateTemplateMapping(template, record.scope, mapping);
    const autoApproveAllSteps = input.autoApproveAllSteps === true;
    const autoApproveTempSteps = input.autoApproveTempSteps ?? this.autoApproveDefaults.get(input.sessionId) ?? false;
    const started = await record.engine.startTemplateRun({
      sessionId: input.sessionId,
      template,
      scope: record.scope,
      inputHandles: mapping,
      autoApproveTempSteps,
      autoApproveAllSteps,
    });
    this.runIndex.set(started.runId, input.sessionId);
    this.runSessionIndex.set(started.runId, record);
    return { runId: started.runId, sessionId: input.sessionId, template };
  }

  runtimeInfo(): {
    available: boolean;
    version: string | null;
    spatialAnalysisMode: "full" | "limited";
    sqliteVersion: string | null;
    spatialiteVersion: string | null;
    geosVersion: string | null;
  } {
    const build = (gdal: GdalService) => {
      try {
        const status = gdal.runtimeStatus();
        return {
          available: status.available,
          version: status.version,
          spatialAnalysisMode: status.spatialAnalysisMode ?? "limited" as const,
          sqliteVersion: status.spatial?.sqliteVersion ?? null,
          spatialiteVersion: status.spatial?.spatialiteVersion ?? null,
          geosVersion: status.spatial?.geosVersion ?? null,
        };
      } catch {
        return {
          available: false,
          version: null,
          spatialAnalysisMode: "limited" as const,
          sqliteVersion: null,
          spatialiteVersion: null,
          geosVersion: null,
        };
      }
    };
    const first = build(this.inspector);
    if (first.available) return first;
    // The runtime environment may be configured just after the service is
    // created (or the first cold probe may time out while binaries are being
    // scanned). Re-probe with the current process environment and keep the
    // fresh inspector if it succeeds.
    const refreshed = new GdalService({ ...this.env, ...process.env });
    const second = build(refreshed);
    if (second.available) {
      this.inspector = refreshed;
      return second;
    }
    return second;
  }
}

export { publicError };
