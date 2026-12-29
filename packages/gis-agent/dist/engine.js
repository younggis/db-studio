import { randomUUID } from "node:crypto";
import { existsSync } from "node:fs";
import path from "node:path";
import { GdalService, SpatialAnalysisService, isRasterFilePath, } from "@db-studio/gis";
import { editableSchemaForTool, mergeModifiedToolArgs } from "./args.js";
import { defaultAgentSystemPrompt } from "./prompt.js";
import { ApprovalGate } from "./approval.js";
import { buildScopeContext, sanitizeValueForModel, serializeToolError, trimToolHistory, } from "./context.js";
import { TOPOLOGY_GUARDED_TOOLS, evaluateGuardrails, previewFormatGuardrailWarnings, substituteHandles, toolInputHandles, topologyCheckpointOptions, } from "./guardrails.js";
import { buildSessionManifests, buildSpatialManifest, evaluateSpatialPreflight, executionTierForTool, verifyPostflightHandle, } from "./harness.js";
import { ScopeGuard, buildScopeSummary, datasetHandleFromInfo, isRasterHandle, statSignature } from "./scope.js";
import { defaultTemplateInputMapping, instantiateTemplateStepArgs, validatePipelineTemplate, validateTemplateMapping, } from "./templates.js";
import { GisToolRegistry, datasetHandleFromAnalysisResult, } from "./tools.js";
import { publicHandle, } from "./types.js";
function defaultRuntimeFactory(context) {
    const gdal = new GdalService(context.env, { onLog: (entry) => context.onLog(entry) });
    const analysis = new SpatialAnalysisService({
        gdal,
        onLog: (entry) => context.onLog(entry),
        tempRoot: context.scope.sessionTempDir,
    });
    return { gdal, analysis };
}
function isAbortLike(error) {
    if (!error)
        return false;
    const record = error;
    if (record.name === "AbortError" || record.code === "ABORT_ERR")
        return true;
    return typeof record.message === "string" && /(?:aborted|cancelled|canceled|已取消|已中止|用户中止)/i.test(record.message);
}
function toolTitle(descriptor) {
    const first = descriptor.description.split(/[，。.]/).map((part) => part.trim()).filter(Boolean)[0];
    return first ? `${descriptor.name} · ${first.slice(0, 40)}` : descriptor.name;
}
/** Raised when a deterministic Spatial Harness pre-flight guardrail blocks a step. */
class SpatialGuardrailBlockError extends Error {
    ruleCode;
    constructor(ruleCode, message) {
        super(message);
        this.name = "SpatialGuardrailBlockError";
        this.ruleCode = ruleCode;
    }
}
export class BuiltinTsAgentEngine {
    engineId = "builtin-ts";
    env;
    registry;
    approvalGate;
    modelClient;
    resolveConnection;
    createPostgisExecutor;
    databaseTransfer;
    createRuntime;
    systemPromptBuilder;
    now;
    runs = new Map();
    listeners = new Set();
    constructor(options = {}) {
        this.env = options.env ?? process.env;
        this.registry = options.registry ?? new GisToolRegistry();
        this.approvalGate = options.approvalGate ?? new ApprovalGate();
        this.modelClient = options.modelClient;
        this.resolveConnection = options.resolveConnection;
        this.createPostgisExecutor = options.createPostgisExecutor;
        this.databaseTransfer = options.databaseTransfer;
        this.createRuntime = options.createRuntime ?? defaultRuntimeFactory;
        this.systemPromptBuilder = options.systemPrompt;
        this.now = options.now ?? (() => new Date());
    }
    getRegistry() {
        return this.registry;
    }
    getApprovalGate() {
        return this.approvalGate;
    }
    onEvent(listener) {
        this.listeners.add(listener);
        return () => this.listeners.delete(listener);
    }
    timestamp() {
        return this.now().toISOString();
    }
    emitEvent(event) {
        const timestamp = "timestamp" in event && typeof event.timestamp === "string" ? event.timestamp : this.timestamp();
        const full = { ...event, timestamp };
        for (const listener of [...this.listeners]) {
            try {
                listener(full);
            }
            catch { /* listeners must never break the run */ }
        }
    }
    log(run, level, source, text, stepId) {
        const sanitized = run.guard.sanitizeLogText(text);
        const entry = {
            timestamp: this.timestamp(),
            level,
            source,
            text: sanitized,
        };
        run.logs.push(entry);
        if (run.logs.length > 5_000)
            run.logs.splice(0, run.logs.length - 5_000);
        this.emitEvent({
            type: "log_chunk",
            runId: run.runId,
            ...(stepId ?? run.activeStepId ? { stepId: stepId ?? run.activeStepId } : {}),
            level,
            source,
            text: sanitized,
        });
    }
    emitPlan(run) {
        this.emitEvent({
            type: "plan_updated",
            runId: run.runId,
            steps: run.plan.map((step) => ({ ...step, ...(step.args ? { args: run.guard.redactArgs(step.args) } : {}) })),
        });
    }
    async startRun(input) {
        if (!input.scope) {
            if (!input.scopeSnapshot.activeInputs.length) {
                throw new Error("请先选择至少一个矢量文件或空间表（Active Layers）后再启动 GIS Agent。");
            }
            throw new Error("startRun requires the live SessionScope; use the sidecar session manager.");
        }
        if (input.scope.activeInputs.size === 0 && input.scope.tempLayers.size > 0) {
            throw new Error("GIS 工作集缺少已选输入文件，请重新选择矢量文件或空间表。");
        }
        const runId = `run-${Date.now().toString(36)}-${randomUUID().slice(0, 8)}`;
        const scope = input.scope;
        const guard = new ScopeGuard(scope);
        const controller = new AbortController();
        let resolveDone;
        const done = new Promise((resolve) => { resolveDone = resolve; });
        const state = {};
        const onLog = (entry) => {
            const source = entry.source === "gdal" ? "gdal" : entry.source === "sql" ? "sql" : "agent";
            const text = "text" in entry ? entry.text : "";
            this.log(state, entry.level, source, text, state.activeStepId);
            if ("sql" in entry && entry.sql) {
                // SQL text is already embedded in text; keep logs concise.
            }
        };
        const { gdal, analysis } = this.createRuntime({ env: this.env, scope, onLog });
        Object.assign(state, {
            runId,
            sessionId: input.sessionId,
            scope,
            guard,
            input,
            status: "running",
            controller,
            startedAt: Date.now(),
            messages: [],
            plan: [],
            stepCounter: 0,
            gdal,
            analysis,
            logs: [],
            createdHandles: [],
            geometryIssueCache: new Map(),
            failedCallFingerprints: new Set(),
            consecutiveErrors: 0,
            pauseRequested: false,
            done,
            resolveDone,
        });
        this.runs.set(runId, state);
        void this.executeRun(state);
        return { runId };
    }
    async startTemplateRun(input) {
        const template = validatePipelineTemplate(input.template);
        const mapping = input.inputHandles
            ? { ...input.inputHandles }
            : defaultTemplateInputMapping(template, input.scope);
        validateTemplateMapping(template, input.scope, mapping);
        const runId = input.runId?.trim() || `run-${Date.now().toString(36)}-${randomUUID().slice(0, 8)}`;
        const scope = input.scope;
        const guard = new ScopeGuard(scope);
        const controller = new AbortController();
        let resolveDone;
        const done = new Promise((resolve) => { resolveDone = resolve; });
        const state = {};
        const onLog = (entry) => {
            const source = entry.source === "gdal" ? "gdal" : entry.source === "sql" ? "sql" : "agent";
            const text = "text" in entry ? entry.text : "";
            this.log(state, entry.level, source, text, state.activeStepId);
        };
        const { gdal, analysis } = this.createRuntime({ env: this.env, scope, onLog });
        const syntheticInput = {
            sessionId: input.sessionId,
            userPrompt: `按模板「${template.name}」批量执行 ${template.steps.length} 个步骤`,
            scopeSnapshot: buildScopeSummary(scope, { autoApproveTempSteps: input.autoApproveTempSteps || input.autoApproveAllSteps }),
            scope,
            autoApproveTempSteps: input.autoApproveTempSteps,
            autoApproveAllSteps: input.autoApproveAllSteps,
        };
        Object.assign(state, {
            runId,
            sessionId: input.sessionId,
            scope,
            guard,
            input: syntheticInput,
            status: "running",
            controller,
            startedAt: Date.now(),
            messages: [],
            plan: [],
            stepCounter: 0,
            gdal,
            analysis,
            logs: [],
            createdHandles: [],
            geometryIssueCache: new Map(),
            failedCallFingerprints: new Set(),
            consecutiveErrors: 0,
            pauseRequested: false,
            template: { template, mapping, stepIndex: 0 },
            done,
            resolveDone,
        });
        this.runs.set(runId, state);
        void this.executeRun(state);
        return { runId, template };
    }
    waitForRun(runId) {
        const run = this.requireRun(runId);
        return run.done;
    }
    getRunSnapshot(runId) {
        const run = this.requireRun(runId);
        return {
            status: run.status,
            plan: run.plan,
            logs: run.logs,
            finalOutputs: run.createdHandles,
        };
    }
    requireRun(runId) {
        const run = this.runs.get(runId);
        if (!run)
            throw new Error(`Unknown GIS agent run '${runId}'.`);
        return run;
    }
    throwIfAborted(run) {
        if (run.controller.signal.aborted) {
            const error = new Error(run.controller.signal.reason instanceof Error ? run.controller.signal.reason.message : "运行已中止");
            error.name = "AbortError";
            throw error;
        }
    }
    systemPrompt(run) {
        const summary = buildScopeSummary(run.scope, { autoApproveTempSteps: run.input.autoApproveTempSteps });
        const knowledgeOnly = run.scope.activeInputs.size === 0;
        const harnessContext = run.input.harnessMemory?.formatPromptContext(run.scope);
        const defaultPrompt = defaultAgentSystemPrompt({ scopeSummary: summary, knowledgeOnly, harnessContext });
        if (!this.systemPromptBuilder)
            return defaultPrompt;
        return this.systemPromptBuilder({
            scopeSummary: summary,
            knowledgeOnly,
            toolNames: this.registry.list().map((tool) => tool.name),
            defaultPrompt,
        });
    }
    async executeRun(run) {
        try {
            run.messages = [
                { role: "system", content: this.systemPrompt(run) },
                { role: "user", content: run.input.userPrompt },
            ];
            this.emitEvent({ type: "run_started", runId: run.runId, sessionId: run.sessionId });
            if (run.input.harnessMemory) {
                for (const manifest of buildSessionManifests(run.scope)) {
                    this.emitEvent({
                        type: "harness_event",
                        runId: run.runId,
                        event: { type: "manifest_ready", manifest },
                    });
                }
            }
            await this.runLoop(run);
            if (run.status === "running") {
                run.status = "completed";
            }
        }
        catch (error) {
            if (isAbortLike(error) || run.controller.signal.aborted) {
                const reason = run.controller.signal.aborted
                    ? (run.controller.signal.reason instanceof Error
                        ? run.controller.signal.reason.message
                        : typeof run.controller.signal.reason === "string" && run.controller.signal.reason.trim()
                            ? run.controller.signal.reason
                            : error instanceof Error ? error.message : String(error))
                    : (error instanceof Error ? error.message : String(error));
                run.status = "aborted";
                this.log(run, "warn", "agent", `运行已中止：${reason}`);
                this.emitEvent({ type: "run_aborted", runId: run.runId, reason });
            }
            else {
                const message = error instanceof Error ? error.message : String(error);
                run.status = "failed";
                this.log(run, "error", "agent", `运行失败：${message}`);
                this.emitEvent({
                    type: "run_failed",
                    runId: run.runId,
                    error: message,
                    recoverable: !/未配置可用的 AI 对话模型/.test(message),
                });
            }
        }
        finally {
            run.resolveDone();
        }
    }
    async runLoop(run) {
        const maxIterations = run.template ? run.template.template.steps.length + 4 : 16;
        const modelClient = run.input.modelClient ?? this.modelClient;
        for (let iteration = 0; iteration < maxIterations; iteration += 1) {
            this.throwIfAborted(run);
            let result;
            if (run.template) {
                const templateState = run.template;
                if (templateState.stepIndex >= templateState.template.steps.length) {
                    const content = `模板「${templateState.template.name}」执行完成：${run.createdHandles.length} 个临时产出`;
                    run.messages.push({ role: "assistant", content });
                    run.status = "completed";
                    this.emitEvent({
                        type: "run_completed",
                        runId: run.runId,
                        finalOutputs: run.createdHandles,
                        durationMs: Date.now() - run.startedAt,
                    });
                    return;
                }
                const templateStep = templateState.template.steps[templateState.stepIndex];
                const instantiatedArgs = instantiateTemplateStepArgs(templateState.template, templateState.stepIndex, templateState.mapping);
                result = {
                    content: `执行模板步骤 ${templateState.stepIndex + 1}/${templateState.template.steps.length}：${templateStep.title}`,
                    toolCalls: [{
                            id: `template-step-${templateState.stepIndex + 1}`,
                            type: "function",
                            function: {
                                name: templateStep.toolName,
                                arguments: JSON.stringify(instantiatedArgs),
                            },
                        }],
                };
            }
            else {
                const trimmed = trimToolHistory(run.messages, 6);
                const tools = run.scope.activeInputs.size === 0 ? [] : this.registry.toOpenAiTools();
                if (!modelClient) {
                    throw new Error("未配置可用的 AI 模型客户端（AgentModelClient）；请由宿主注入模型适配器或模型配置后再启动 GIS Agent。");
                }
                try {
                    result = await modelClient({
                        config: run.input.modelConfig,
                        messages: trimmed,
                        tools,
                        signal: run.controller.signal,
                    });
                }
                catch (error) {
                    if (isAbortLike(error) || run.controller.signal.aborted)
                        throw error;
                    if (error instanceof Error && error.name === "AiProviderError" && error.code === "unsupported_tools") {
                        throw new Error("当前模型不支持 Tool Calling，无法驱动受控 GIS 工具链；请更换支持工具调用的模型。");
                    }
                    throw error;
                }
            }
            this.throwIfAborted(run);
            if (result.content && result.content.trim()) {
                this.log(run, "info", "agent", result.content.trim().slice(0, 20_000));
            }
            const toolCalls = result.toolCalls ?? [];
            if (toolCalls.length === 0) {
                run.messages.push({ role: "assistant", content: result.content ?? "" });
                run.status = "completed";
                const turnSummary = (result.content ?? "").trim() || `完成 ${run.plan.length} 个步骤`;
                const createdIds = run.createdHandles.map((h) => h.handleId);
                // A run that ended after an unrecovered failed step is a Paused-on-Error turn: keep the
                // FailureFrame so the next turn's prompt can resume from the preserved
                // handles instead of silently clearing the failure context.
                const hadFailedStep = run.plan.some((s) => s.status === "failed" && !s.recovered);
                run.input.harnessMemory?.recordTurn({
                    turnId: run.runId,
                    userPrompt: run.input.userPrompt,
                    summary: turnSummary.slice(0, 300),
                    createdHandles: createdIds,
                    status: hadFailedStep ? "paused_on_error" : "completed",
                    timestamp: this.timestamp(),
                });
                if (run.input.harnessMemory && !hadFailedStep) {
                    this.emitEvent({
                        type: "harness_event",
                        runId: run.runId,
                        event: {
                            type: "turn_completed",
                            turnId: run.runId,
                            summary: turnSummary.slice(0, 300),
                            activeHandles: [...run.scope.activeInputs.keys(), ...run.scope.tempLayers.keys()],
                        },
                    });
                }
                this.emitEvent({
                    type: "run_completed",
                    runId: run.runId,
                    finalOutputs: run.createdHandles,
                    durationMs: Date.now() - run.startedAt,
                    ...((result.content ?? "").trim() ? { finalAnswer: (result.content ?? "").trim() } : {}),
                });
                return;
            }
            run.messages.push({ role: "assistant", content: result.content || null, tool_calls: toolCalls });
            for (const call of toolCalls) {
                this.throwIfAborted(run);
                const executedStep = await this.handleToolCall(run, call);
                if (run.template) {
                    const templateState = run.template;
                    const templateStep = templateState.template.steps[templateState.stepIndex];
                    if (executedStep?.status === "completed" && templateStep) {
                        if (templateStep.outputHandle) {
                            if (!executedStep.outputHandle) {
                                throw new Error(`模板步骤 ${templateState.stepIndex + 1}（${templateStep.toolName}）未产生预期输出句柄`);
                            }
                            templateState.mapping[templateStep.outputHandle] = executedStep.outputHandle;
                        }
                        templateState.stepIndex += 1;
                    }
                    else {
                        throw new Error(`模板步骤 ${templateState.stepIndex + 1}（${templateStep?.toolName ?? "unknown"}）未完成：${executedStep?.summary ?? "工具执行被取消或失败"}`);
                    }
                }
                await this.maybePause(run);
            }
        }
        throw new Error("GIS Agent 超过最大工具调用轮次（16），已停止以避免无限循环。");
    }
    async handleToolCall(run, call) {
        const toolName = call.function.name;
        let args;
        try {
            const parsed = JSON.parse(call.function.arguments || "{}");
            if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
                throw new Error("工具参数必须是 JSON 对象。");
            }
            args = parsed;
        }
        catch (error) {
            const message = error instanceof Error ? error.message : String(error);
            this.log(run, "error", "agent", `工具 ${toolName} 参数解析失败：${message}`);
            run.messages.push({
                role: "tool",
                tool_call_id: call.id,
                content: JSON.stringify({ error: `工具参数不是合法 JSON 对象：${message}` }),
            });
            return undefined;
        }
        if (run.scope.activeInputs.size === 0) {
            const message = "当前未选择任何工作集文件（Active Layers）；仅允许纯知识问答，禁止调用 GIS 数据处理工具。请先勾选或拖入矢量文件/数据库表。";
            this.log(run, "warn", "guard", `${message} 被拒绝的工具：${toolName}`);
            run.messages.push({ role: "tool", tool_call_id: call.id, content: JSON.stringify({ error: message }) });
            return undefined;
        }
        const descriptor = this.registry.get(toolName);
        if (!descriptor) {
            const message = `工具 '${toolName}' 不在受控 GIS 工具白名单内。`;
            this.log(run, "error", "guard", message);
            run.messages.push({ role: "tool", tool_call_id: call.id, content: JSON.stringify({ error: message }) });
            return undefined;
        }
        const callFingerprint = `${toolName}:${JSON.stringify(Object.keys(args).sort().reduce((acc, k) => {
            acc[k] = args[k];
            return acc;
        }, {}))}`;
        if (run.failedCallFingerprints.has(callFingerprint)) {
            run.consecutiveErrors += 1;
            const dupMsg = `[DUPLICATE_FAILED_CALL] 禁止以完全相同的参数重复调用已失败的工具 ${toolName}，请更换字段、参数、坐标系或替代工具。`;
            this.log(run, "warn", "guard", dupMsg);
            run.messages.push({
                role: "tool",
                tool_call_id: call.id,
                content: JSON.stringify({
                    ok: false,
                    errorCode: "DUPLICATE_FAILED_CALL",
                    error: dupMsg,
                    recoveryHint: "请先用 gis_inspect / gis_preview 核对真实字段与样例值，或更换工具与参数后重试。",
                }),
            });
            if (run.consecutiveErrors >= 4) {
                throw new Error("连续自愈失败达到上限（4 次），已触发熔断并保留所有有效中间图层。");
            }
            return undefined;
        }
        const stepId = `step-${++run.stepCounter}`;
        let risk = descriptor.riskForArgs?.(args) ?? descriptor.risk;
        const step = {
            stepId,
            title: toolTitle(descriptor),
            toolName,
            risk,
            status: "pending",
            args: run.guard.redactArgs(args),
            inputHandles: toolInputHandles(run.scope, toolName, args).map((handle) => handle.handleId),
        };
        run.plan.push(step);
        this.emitEvent({ type: "plan_updated", runId: run.runId, steps: run.plan });
        run.activeStepId = stepId;
        try {
            const sourceHandles = toolInputHandles(run.scope, toolName, args);
            let formatWarnings = previewFormatGuardrailWarnings(args.outputFilename, args.targetFormat, sourceHandles);
            let evaluation = evaluateGuardrails({
                toolName, args, scope: run.scope, formatWarnings,
            });
            for (const warning of evaluation.warnings)
                this.log(run, "warn", "guard", warning, stepId);
            if (evaluation.blockedReason) {
                throw new Error(evaluation.blockedReason);
            }
            // Spatial Harness deterministic pre-flight physics guardrails (CRS / SRID / BBox).
            const inputManifests = sourceHandles.map((h) => buildSpatialManifest(h));
            const spatialDecisions = evaluateSpatialPreflight(toolName, inputManifests);
            for (const decision of spatialDecisions) {
                this.emitEvent({
                    type: "harness_event",
                    runId: run.runId,
                    event: { type: "guardrail_triggered", stepId, decision },
                });
                this.log(run, "warn", "guard", `[${decision.ruleCode}] ${decision.message}`, stepId);
                if (decision.ruleCode === "BBOX_DISJOINT") {
                    throw new SpatialGuardrailBlockError(decision.ruleCode, `${decision.message}${decision.suggestedFix ? ` 建议：${decision.suggestedFix}` : ""}`);
                }
            }
            // Ambiguity guardrails (missing CRS, ambiguous projection zone).
            if (evaluation.ambiguities.length > 0) {
                const ambiguity = evaluation.ambiguities[0];
                const decisive = await this.requestCheckpoint(run, step, {
                    kind: "ambiguity",
                    title: ambiguity.title,
                    options: ambiguity.options,
                    warnings: [...evaluation.warnings, ambiguity.description],
                    toolName,
                    args: run.guard.redactArgs(args),
                });
                if (decisive.decision === "rejected" || decisive.optionId === "cancel") {
                    step.status = "skipped";
                    step.summary = "用户在歧义确认时取消";
                    this.emitEvent({ type: "plan_updated", runId: run.runId, steps: run.plan });
                    this.log(run, "warn", "guard", `用户取消了存在歧义的步骤 ${toolName}`, stepId);
                    run.messages.push({ role: "tool", tool_call_id: call.id, content: JSON.stringify({ cancelled: true, reason: ambiguity.title }) });
                    return step;
                }
                if (decisive.optionId === "use_epsg_3857") {
                    evaluation = {
                        ...evaluation,
                        reprojections: evaluation.reprojections.map((stepReprojection) => ({ ...stepReprojection, targetCrs: "EPSG:3857" })),
                    };
                }
                else if (decisive.optionId === "specify_source_crs") {
                    const sourceCrs = typeof decisive.modifiedArgs?.sourceCrs === "string" ? decisive.modifiedArgs.sourceCrs.trim() : "";
                    if (!sourceCrs) {
                        step.status = "skipped";
                        this.log(run, "warn", "guard", "用户未提供源 CRS，步骤已取消。", stepId);
                        run.messages.push({ role: "tool", tool_call_id: call.id, content: JSON.stringify({ cancelled: true, reason: "缺少源 CRS，需要用户提供 EPSG 代码" }) });
                        return step;
                    }
                    args.sourceCrs = sourceCrs;
                    evaluation = { ...evaluation, ambiguities: [] };
                }
            }
            // Topology guard before overlay operations.
            if (TOPOLOGY_GUARDED_TOOLS.has(toolName)) {
                const issues = await this.collectGeometryIssues(run, sourceHandles);
                const topologyEval = evaluateGuardrails({ toolName, args, scope: run.scope, geometryIssues: issues, formatWarnings });
                if (topologyEval.topologyIssues.length > 0) {
                    this.log(run, "warn", "guard", topologyEval.warnings.join(" "), stepId);
                    const decision = await this.requestCheckpoint(run, step, {
                        kind: "ambiguity",
                        title: "叠置前检测到非法几何",
                        options: topologyCheckpointOptions(),
                        warnings: topologyEval.warnings,
                        toolName,
                        args: run.guard.redactArgs(args),
                    });
                    if (decision.decision === "rejected" || decision.optionId === "cancel") {
                        step.status = "skipped";
                        step.summary = "用户取消叠置";
                        this.emitEvent({ type: "plan_updated", runId: run.runId, steps: run.plan });
                        run.messages.push({ role: "tool", tool_call_id: call.id, content: JSON.stringify({ cancelled: true, reason: "用户取消叠置" }) });
                        return step;
                    }
                    const optionId = decision.optionId ?? (decision.decision === "approved" ? "fix_geometry" : "continue");
                    if (optionId === "fix_geometry") {
                        const mapping = {};
                        for (const issue of topologyEval.topologyIssues) {
                            mapping[issue.handleId] = await this.autoFixGeometry(run, issue.handleId);
                        }
                        args = substituteHandles(args, mapping);
                        const replaced = new Set(Object.values(mapping));
                        evaluation = evaluateGuardrails({ toolName, args, scope: run.scope, formatWarnings });
                        for (const warning of evaluation.warnings)
                            this.log(run, "warn", "guard", warning, stepId);
                        this.log(run, "info", "guard", `已自动修复非法几何并替换句柄：${Object.entries(mapping).map(([from, to]) => `${from}→${to}`).join(", ")}`, stepId);
                        void replaced;
                    }
                    else if (optionId === "export_invalid") {
                        this.log(run, "warn", "guard", "用户选择导出错误要素单独核查；继续执行叠置并附加警告。", stepId);
                    }
                    else {
                        this.log(run, "warn", "guard", "用户选择忽略非法几何警告并继续叠置。", stepId);
                    }
                }
            }
            risk = descriptor.riskForArgs?.(args) ?? descriptor.risk;
            const autoApproveTemp = run.input.autoApproveTempSteps === true;
            const autoApproveAll = run.input.autoApproveAllSteps === true;
            let approvedAtRisk = autoApproveAll || risk === "L1" || (risk === "L2" && autoApproveTemp);
            if (autoApproveAll && risk !== "L1") {
                this.log(run, "info", "guard", `已自动批准 ${toolName}（风险等级 ${risk}，自动批准全部操作已开启）。`, stepId);
            }
            if (!approvedAtRisk) {
                const editableSchema = editableSchemaForTool(descriptor, args, run.scope, evaluation);
                const warnings = [...evaluation.warnings, ...evaluation.formatWarnings];
                for (const warning of evaluation.formatWarnings)
                    this.log(run, "warn", "guard", warning, stepId);
                const checkpoint = await this.requestCheckpoint(run, step, {
                    kind: risk === "L3" ? "risk_confirmation" : "plan_approval",
                    title: risk === "L3" ? `确认写入/导出：${toolName}` : `确认执行分析步骤：${toolName}`,
                    editableSchema,
                    warnings,
                    toolName,
                    args: run.guard.redactArgs(args),
                });
                if (checkpoint.decision === "rejected") {
                    step.status = "skipped";
                    step.summary = "用户拒绝执行";
                    this.emitEvent({ type: "plan_updated", runId: run.runId, steps: run.plan });
                    this.log(run, "warn", "guard", `用户拒绝了 ${toolName}`, stepId);
                    run.messages.push({ role: "tool", tool_call_id: call.id, content: JSON.stringify({ rejected: true, reason: "用户拒绝执行该操作" }) });
                    return step;
                }
                if (checkpoint.decision === "modified" || checkpoint.modifiedArgs) {
                    args = mergeModifiedToolArgs(args, checkpoint.modifiedArgs ?? {}, editableSchema);
                    if (typeof args.__projectionTargetCrs === "string" && args.__projectionTargetCrs.trim()) {
                        const target = args.__projectionTargetCrs.trim();
                        evaluation = {
                            ...evaluation,
                            reprojections: evaluation.reprojections.map((entry) => ({ ...entry, targetCrs: target })),
                        };
                    }
                    const newRisk = descriptor.riskForArgs?.(args) ?? descriptor.risk;
                    if (newRisk === "L3" && risk !== "L3" && !autoApproveAll) {
                        const confirm = await this.requestCheckpoint(run, step, {
                            kind: "risk_confirmation",
                            title: `确认写入/导出：${toolName}`,
                            editableSchema: editableSchemaForTool(descriptor, args, run.scope, evaluation),
                            warnings,
                            toolName,
                            args: run.guard.redactArgs(args),
                        });
                        if (confirm.decision === "rejected") {
                            step.status = "skipped";
                            step.summary = "用户拒绝执行";
                            this.emitEvent({ type: "plan_updated", runId: run.runId, steps: run.plan });
                            run.messages.push({ role: "tool", tool_call_id: call.id, content: JSON.stringify({ rejected: true, reason: "用户拒绝执行该操作" }) });
                            return step;
                        }
                        if (confirm.decision === "modified" || confirm.modifiedArgs) {
                            args = mergeModifiedToolArgs(args, confirm.modifiedArgs ?? {}, editableSchemaForTool(descriptor, args, run.scope, evaluation));
                        }
                    }
                    risk = descriptor.riskForArgs?.(args) ?? descriptor.risk;
                    approvedAtRisk = true;
                    step.args = run.guard.redactArgs(args);
                    this.log(run, "info", "guard", `用户已修改 ${toolName} 参数并批准执行。`, stepId);
                }
                approvedAtRisk = true;
            }
            delete args.__projectionTargetCrs;
            delete args.__sourceCrs;
            risk = descriptor.riskForArgs?.(args) ?? descriptor.risk;
            step.risk = risk;
            // Automatic CRS guardrail reprojections (deterministic, before the main tool).
            if (evaluation.reprojections.length > 0) {
                const mapping = {};
                for (const reprojection of evaluation.reprojections) {
                    const sourceHandle = run.guard.resolveHandle(reprojection.handleId);
                    if (sourceHandle.kind !== "local_file" && sourceHandle.kind !== "temp_layer") {
                        throw new Error(`护栏无法自动重投影非本地句柄 ${reprojection.handleId}；请导出到临时图层或先在库内转换 CRS。`);
                    }
                    mapping[reprojection.handleId] = await this.autoReproject(run, reprojection.handleId, reprojection.targetCrs, reprojection.reason);
                }
                args = substituteHandles(args, mapping);
                step.args = run.guard.redactArgs(args);
                step.inputHandles = toolInputHandles(run.scope, toolName, args).map((handle) => handle.handleId);
            }
            // Execute the controlled tool.
            step.status = "running";
            step.args = run.guard.redactArgs(args);
            this.emitEvent({ type: "plan_updated", runId: run.runId, steps: run.plan });
            this.emitEvent({
                type: "step_started",
                runId: run.runId,
                stepId,
                title: step.title,
                toolName,
                timestamp: this.timestamp(),
            });
            this.emitEvent({
                type: "tool_called",
                runId: run.runId,
                stepId,
                toolName,
                sanitizedArgs: run.guard.redactArgs(args),
                timestamp: this.timestamp(),
            });
            const startedAt = Date.now();
            const runtime = {
                scope: run.scope,
                guard: run.guard,
                gdal: run.gdal,
                analysis: run.analysis,
                signal: run.controller.signal,
                onProgress: (percent, info) => {
                    const clamped = Math.max(0, Math.min(100, Number.isFinite(percent) ? percent : 0));
                    this.emitEvent({
                        type: "step_progress",
                        runId: run.runId,
                        stepId,
                        percent: clamped,
                        ...(info?.processedFeatures !== undefined ? { processedFeatures: info.processedFeatures } : {}),
                        ...(info?.message ? { message: info.message } : {}),
                        timestamp: this.timestamp(),
                    });
                },
                emitLog: (entry) => this.log(run, entry.level, entry.source, entry.text, stepId),
                resolveConnection: this.resolveConnection,
                createPostgisExecutor: this.createPostgisExecutor,
                databaseTransfer: this.databaseTransfer,
            };
            let outcome;
            try {
                outcome = await this.registry.execute(toolName, args, runtime);
            }
            catch (error) {
                if (isAbortLike(error) || run.controller.signal.aborted) {
                    step.status = "aborted";
                    step.durationMs = Date.now() - startedAt;
                    this.emitEvent({ type: "plan_updated", runId: run.runId, steps: run.plan });
                    throw error;
                }
                const message = error instanceof Error ? error.message : String(error);
                step.status = "failed";
                step.durationMs = Date.now() - startedAt;
                step.summary = message;
                this.emitEvent({ type: "plan_updated", runId: run.runId, steps: run.plan });
                this.emitEvent({
                    type: "tool_result",
                    runId: run.runId,
                    stepId,
                    durationMs: step.durationMs,
                    summary: `失败：${message}`,
                    warnings: [message],
                    timestamp: this.timestamp(),
                });
                if (run.input.harnessMemory) {
                    const frame = {
                        failedStepId: stepId,
                        stepTitle: step.title,
                        tier: executionTierForTool(toolName),
                        toolName,
                        inputHandles: step.inputHandles ?? [],
                        params: step.args ?? {},
                        errorCode: "TOOL_EXECUTION_ERROR",
                        errorMessage: message,
                        preservedHandles: [...run.scope.tempLayers.keys()],
                        remainingStepIds: run.plan.filter((s) => s.status === "pending").map((s) => s.stepId),
                        autoRepairAttempts: 0,
                    };
                    run.input.harnessMemory.recordFailure(frame);
                    this.emitEvent({
                        type: "harness_event",
                        runId: run.runId,
                        event: { type: "paused_on_error", frame },
                    });
                }
                this.log(run, "error", "agent", `工具 ${toolName} 失败：${message}`, stepId);
                run.messages.push({
                    role: "tool",
                    tool_call_id: call.id,
                    content: serializeToolError(error, message),
                });
                return step;
            }
            const durationMs = Date.now() - startedAt;
            const verification = await this.verifyOutcome(run, toolName, outcome, stepId);
            const warnings = [...new Set([
                    ...evaluation.warnings,
                    ...evaluation.formatWarnings,
                    ...outcome.warnings,
                    ...verification.warnings,
                ])];
            const dataWithVerification = {
                ...outcome.data,
                ...(verification.data ? { verification: verification.data } : {}),
            };
            step.status = "completed";
            step.durationMs = durationMs;
            step.summary = outcome.summary;
            if (outcome.outputHandle)
                step.outputHandle = outcome.outputHandle;
            if (outcome.outputHandle) {
                const created = run.scope.tempLayers.get(outcome.outputHandle);
                if (created && !run.createdHandles.some((handle) => handle.handleId === created.handleId && handle.resolvedPath === created.resolvedPath)) {
                    run.createdHandles.push(created);
                }
                if (created && run.input.harnessMemory) {
                    const inputCounts = (step.inputHandles ?? [])
                        .map((id) => run.scope.activeInputs.get(id) ?? run.scope.tempLayers.get(id))
                        .map((h) => h?.metadata.featureCount)
                        .filter((n) => typeof n === "number");
                    const primaryInputCount = inputCounts[0];
                    const outManifest = buildSpatialManifest(created);
                    const verifierReport = verifyPostflightHandle(toolName, primaryInputCount, outManifest);
                    run.input.harnessMemory.registerLineage({
                        handleId: created.handleId,
                        stepId,
                        stepTitle: step.title,
                        toolName,
                        tier: executionTierForTool(toolName),
                        parentHandles: step.inputHandles ?? [],
                        params: step.args ?? {},
                        succeeded: verifierReport.passed,
                    });
                    this.emitEvent({
                        type: "harness_event",
                        runId: run.runId,
                        event: {
                            type: "step_verified",
                            stepId,
                            outputHandle: created.handleId,
                            report: verifierReport,
                        },
                    });
                    if (!verifierReport.passed) {
                        const failedChecks = verifierReport.checks
                            .filter((c) => c.status === "fail")
                            .map((c) => `${c.name}: ${c.detail}`)
                            .join("；");
                        const frame = {
                            failedStepId: stepId,
                            stepTitle: step.title,
                            tier: executionTierForTool(toolName),
                            toolName,
                            inputHandles: step.inputHandles ?? [],
                            params: step.args ?? {},
                            errorCode: "POSTFLIGHT_VERIFY_FAILED",
                            errorMessage: failedChecks || "Post-flight 空间校验未通过",
                            preservedHandles: [...run.scope.tempLayers.keys()],
                            remainingStepIds: run.plan.filter((s) => s.status === "pending").map((s) => s.stepId),
                            autoRepairAttempts: 0,
                        };
                        run.input.harnessMemory.recordFailure(frame);
                        this.emitEvent({
                            type: "harness_event",
                            runId: run.runId,
                            event: { type: "paused_on_error", frame },
                        });
                        this.log(run, "warn", "guard", `Post-flight 校验未通过，已记录断点 FailureFrame：${frame.errorMessage}`, stepId);
                        // A post-flight failure is a failed step: mark it and feed structured error back to the model
                        // so the ReAct loop can self-correct instead of treating an empty/broken output as success.
                        step.status = "failed";
                        step.summary = `${outcome.summary}（Post-flight 校验未通过：${frame.errorMessage}）`;
                        warnings.push(`Post-flight 校验未通过：${frame.errorMessage}`);
                        run.failedCallFingerprints.add(callFingerprint);
                        run.consecutiveErrors += 1;
                        this.emitEvent({ type: "plan_updated", runId: run.runId, steps: run.plan });
                        run.messages.push({
                            role: "tool",
                            tool_call_id: call.id,
                            content: JSON.stringify({
                                ok: false,
                                errorCode: "POSTFLIGHT_VERIFY_FAILED",
                                error: frame.errorMessage,
                                summary: outcome.summary,
                                recoveryHint: "产出要素为空或未通过空间校验。请检查筛选字段/条件、先执行 gis_calc_geometry 或检查坐标系后更换方案重试。",
                            }),
                        });
                        if (run.consecutiveErrors >= 4) {
                            throw new Error("连续自愈失败达到上限（4 次），已触发熔断并保留所有有效中间图层。");
                        }
                        return step;
                    }
                }
            }
            if (step.status === "completed") {
                run.consecutiveErrors = 0;
                for (const prev of run.plan) {
                    if (prev.status === "failed" && !prev.recovered) {
                        prev.recovered = true;
                    }
                }
            }
            if (run.input.harnessMemory && (toolName === "gis_map_render_preview" || toolName === "gis_map_export_highres")) {
                const previewPath = typeof outcome.data?.outputPath === "string" ? outcome.data.outputPath : "";
                // Only announce a preview image when it was actually rendered on disk.
                if (previewPath && existsSync(previewPath)) {
                    this.emitEvent({
                        type: "harness_event",
                        runId: run.runId,
                        event: {
                            type: "map_preview_ready",
                            stepId,
                            imagePath: previewPath,
                            specSummary: outcome.summary,
                        },
                    });
                }
            }
            this.emitEvent({ type: "step_progress", runId: run.runId, stepId, percent: 100, timestamp: this.timestamp() });
            this.emitEvent({ type: "plan_updated", runId: run.runId, steps: run.plan });
            this.emitEvent({
                type: "tool_result",
                runId: run.runId,
                stepId,
                ...(outcome.outputHandle ? { outputHandle: outcome.outputHandle } : {}),
                durationMs,
                summary: outcome.summary,
                warnings,
                timestamp: this.timestamp(),
            });
            this.log(run, "info", "agent", `步骤完成 ${stepId}（${toolName}）：${outcome.summary}`, stepId);
            if (verification.summary)
                this.log(run, "info", "agent", verification.summary, stepId);
            const modelData = { ...dataWithVerification };
            delete modelData.outputPath;
            const sanitized = sanitizeValueForModel({ summary: outcome.summary, ...modelData, warnings }, { maxStringLength: 1_500, maxArrayLength: 50, maxDepth: 4 });
            run.messages.push({
                role: "tool",
                tool_call_id: call.id,
                content: JSON.stringify(sanitized),
            });
            return step;
        }
        catch (error) {
            if (isAbortLike(error) || run.controller.signal.aborted) {
                if (step.status === "pending" || step.status === "waiting_approval" || step.status === "running") {
                    step.status = "aborted";
                    this.emitEvent({ type: "plan_updated", runId: run.runId, steps: run.plan });
                }
                throw error;
            }
            const message = error instanceof Error ? error.message : String(error);
            if (step.status === "pending" || step.status === "waiting_approval")
                step.status = "failed";
            this.emitEvent({ type: "plan_updated", runId: run.runId, steps: run.plan });
            if (run.input.harnessMemory) {
                const frame = {
                    failedStepId: stepId,
                    stepTitle: step.title,
                    tier: executionTierForTool(toolName),
                    toolName,
                    inputHandles: step.inputHandles ?? [],
                    params: step.args ?? {},
                    errorCode: error instanceof SpatialGuardrailBlockError ? error.ruleCode : "WORKFLOW_ERROR",
                    errorMessage: message,
                    preservedHandles: [...run.scope.tempLayers.keys()],
                    remainingStepIds: run.plan.filter((s) => s.status === "pending").map((s) => s.stepId),
                    autoRepairAttempts: 0,
                };
                run.input.harnessMemory.recordFailure(frame);
                this.emitEvent({
                    type: "harness_event",
                    runId: run.runId,
                    event: { type: "paused_on_error", frame },
                });
            }
            this.log(run, "error", "agent", `工具 ${toolName} 执行失败：${message}`, stepId);
            run.failedCallFingerprints.add(callFingerprint);
            run.consecutiveErrors += 1;
            run.messages.push({
                role: "tool",
                tool_call_id: call.id,
                content: serializeToolError(error, message),
            });
            if (run.consecutiveErrors >= 4) {
                throw new Error(`连续自愈失败达到上限（4 次），最后错误：${message}`);
            }
            return step;
        }
        finally {
            run.activeStepId = undefined;
        }
    }
    async requestCheckpoint(run, step, request) {
        const checkpointId = this.approvalGate.nextCheckpointId(run.runId);
        const fullRequest = { checkpointId, ...request };
        const pending = this.approvalGate.requestApproval(run.runId, fullRequest);
        step.status = "waiting_approval";
        this.emitEvent({ type: "plan_updated", runId: run.runId, steps: run.plan });
        this.emitEvent({
            type: "checkpoint_requested",
            runId: run.runId,
            checkpointId,
            kind: fullRequest.kind,
            title: fullRequest.title,
            ...(fullRequest.editableSchema ? { editableSchema: fullRequest.editableSchema } : {}),
            ...(fullRequest.options ? { options: fullRequest.options } : {}),
            ...(fullRequest.warnings ? { warnings: fullRequest.warnings } : {}),
            timestamp: this.timestamp(),
        });
        this.log(run, "info", "guard", `等待用户确认[${fullRequest.kind}]：${fullRequest.title}（checkpoint ${checkpointId}）`, step.stepId);
        try {
            const decision = await pending;
            this.emitEvent({
                type: "checkpoint_resolved",
                runId: run.runId,
                checkpointId,
                decision: decision.decision,
                timestamp: this.timestamp(),
            });
            const label = decision.decision === "modified" ? "修改参数后批准" : decision.decision === "approved" ? "已批准" : "已拒绝";
            this.log(run, "info", "guard", `确认点 ${checkpointId} ${label}${decision.optionId ? `（选项 ${decision.optionId}）` : ""}`, step.stepId);
            return decision;
        }
        catch (error) {
            if (isAbortLike(error) || run.controller.signal.aborted)
                throw error;
            throw error;
        }
    }
    async collectGeometryIssues(run, handles) {
        const issues = {};
        for (const handle of handles) {
            if (handle.kind !== "local_file" && handle.kind !== "temp_layer")
                continue;
            if (!handle.resolvedPath)
                continue;
            if (isRasterHandle(handle))
                continue;
            const signature = statSignature(handle.resolvedPath);
            const cacheKey = handle.handleId;
            const cached = run.geometryIssueCache.get(cacheKey);
            if (cached && cached.signature === signature) {
                issues[handle.handleId] = cached.issueCount;
                continue;
            }
            try {
                const report = await run.gdal.checkGeometry(handle.resolvedPath, {
                    sourceLayer: handle.layerName,
                    sourceEncoding: handle.metadata.encoding,
                    sampleLimit: 1,
                });
                run.geometryIssueCache.set(cacheKey, { signature, issueCount: report.issueCount });
                issues[handle.handleId] = report.issueCount;
            }
            catch (error) {
                this.log(run, "warn", "guard", `无法检查 ${handle.handleId} 的几何合法性：${error instanceof Error ? error.message : String(error)}`);
                issues[handle.handleId] = 0;
            }
        }
        return issues;
    }
    async autoReproject(run, handleId, targetCrs, reason) {
        const handle = run.guard.resolveHandle(handleId);
        const stepId = `step-${++run.stepCounter}`;
        const planStep = {
            stepId,
            title: `自动重投影 ${handleId} → ${targetCrs}`,
            toolName: "gis_reproject",
            risk: "L2",
            status: "running",
            args: { sourceHandle: handleId, targetCrs },
            inputHandles: [handleId],
        };
        run.plan.push(planStep);
        run.activeStepId = stepId;
        this.emitEvent({ type: "plan_updated", runId: run.runId, steps: run.plan });
        this.emitEvent({
            type: "step_started",
            runId: run.runId,
            stepId,
            title: planStep.title,
            toolName: "gis_reproject",
            timestamp: this.timestamp(),
        });
        this.emitEvent({
            type: "tool_called",
            runId: run.runId,
            stepId,
            toolName: "gis_reproject",
            sanitizedArgs: { sourceHandle: handleId, targetCrs },
            timestamp: this.timestamp(),
        });
        this.log(run, "warn", "guard", `CRS 护栏：${reason}`, stepId);
        const startedAt = Date.now();
        try {
            const outputId = run.guard.nextTempHandleId();
            const outputPath = run.guard.resolveTempPath(`${outputId}_reproject.gpkg`);
            let newHandle;
            if (handle.kind === "postgis_table") {
                const connectionId = handle.connectionId;
                const schema = handle.schema?.trim() || "public";
                if (!connectionId || !handle.tableName) {
                    throw new Error(`PostGIS 句柄 ${handleId} 缺少 connectionId/tableName。`);
                }
                run.guard.authorizeConnection(connectionId, "read_only", schema);
                if (!this.resolveConnection)
                    throw new Error("凭据注入器不可用：无法重投影 PostGIS 表。");
                const connection = await this.resolveConnection(connectionId);
                if (!connection)
                    throw new Error(`无法解析已授权连接 '${connectionId}' 的凭据。`);
                const info = await run.gdal.exportFromPostgres(`${schema}.${handle.tableName}`, outputPath, connection, {
                    targetCrs,
                    targetLayerName: outputId,
                }, {
                    signal: run.controller.signal,
                    onProgress: (percent) => {
                        this.emitEvent({
                            type: "step_progress",
                            runId: run.runId,
                            stepId,
                            percent: Math.max(0, Math.min(100, percent)),
                            timestamp: this.timestamp(),
                        });
                    },
                });
                newHandle = datasetHandleFromInfo(outputId, "temp_layer", outputPath, info);
            }
            else {
                if (!handle.resolvedPath) {
                    throw new Error(`无法定位句柄 ${handleId} 的本地文件。`);
                }
                const result = await run.analysis.reproject(handle.resolvedPath, outputPath, {
                    sourceLayer: handle.layerName,
                    targetCrs,
                    sourceCrs: handle.metadata.crsCode ?? undefined,
                    signal: run.controller.signal,
                    onProgress: (percent) => {
                        this.emitEvent({
                            type: "step_progress",
                            runId: run.runId,
                            stepId,
                            percent: Math.max(0, Math.min(100, percent)),
                            timestamp: this.timestamp(),
                        });
                    },
                });
                newHandle = datasetHandleFromAnalysisResult(outputId, outputPath, result);
            }
            newHandle.displayName = `${handle.displayName} · 重投影 ${targetCrs}`;
            run.guard.registerTempLayer(newHandle);
            run.createdHandles.push(newHandle);
            planStep.status = "completed";
            planStep.outputHandle = outputId;
            planStep.durationMs = Date.now() - startedAt;
            planStep.summary = `已重投影为 ${outputId}（CRS ${newHandle.metadata.crsCode ?? targetCrs}）`;
            this.emitEvent({ type: "step_progress", runId: run.runId, stepId, percent: 100, timestamp: this.timestamp() });
            this.emitEvent({ type: "plan_updated", runId: run.runId, steps: run.plan });
            this.emitEvent({
                type: "tool_result",
                runId: run.runId,
                stepId,
                outputHandle: outputId,
                durationMs: planStep.durationMs,
                summary: planStep.summary,
                warnings: [reason],
                timestamp: this.timestamp(),
            });
            this.log(run, "info", "guard", `自动重投影完成：${handleId} → ${outputId}（${newHandle.metadata.crsCode ?? targetCrs}）`, stepId);
            return outputId;
        }
        catch (error) {
            planStep.status = isAbortLike(error) ? "aborted" : "failed";
            planStep.durationMs = Date.now() - startedAt;
            planStep.summary = error instanceof Error ? error.message : String(error);
            this.emitEvent({ type: "plan_updated", runId: run.runId, steps: run.plan });
            throw error;
        }
        finally {
            run.activeStepId = undefined;
        }
    }
    async autoFixGeometry(run, handleId) {
        const handle = run.guard.resolveHandle(handleId);
        if (!handle.resolvedPath)
            throw new Error(`无法定位句柄 ${handleId} 的本地文件。`);
        const stepId = `step-${++run.stepCounter}`;
        const planStep = {
            stepId,
            title: `自动修复非法几何 ${handleId}`,
            toolName: "gis_fix_geometry",
            risk: "L2",
            status: "running",
            args: { sourceHandle: handleId, dropEmpty: true },
            inputHandles: [handleId],
        };
        run.plan.push(planStep);
        run.activeStepId = stepId;
        this.emitEvent({ type: "plan_updated", runId: run.runId, steps: run.plan });
        this.emitEvent({
            type: "step_started",
            runId: run.runId,
            stepId,
            title: planStep.title,
            toolName: "gis_fix_geometry",
            timestamp: this.timestamp(),
        });
        this.emitEvent({
            type: "tool_called",
            runId: run.runId,
            stepId,
            toolName: "gis_fix_geometry",
            sanitizedArgs: { sourceHandle: handleId, dropEmpty: true },
            timestamp: this.timestamp(),
        });
        const startedAt = Date.now();
        try {
            const outputId = run.guard.nextTempHandleId();
            const outputPath = run.guard.resolveTempPath(`${outputId}_fixed.gpkg`);
            const result = await run.analysis.fixGeometry(handle.resolvedPath, outputPath, {
                sourceLayer: handle.layerName,
                dropEmpty: true,
                signal: run.controller.signal,
                onProgress: (percent) => {
                    this.emitEvent({
                        type: "step_progress",
                        runId: run.runId,
                        stepId,
                        percent: Math.max(0, Math.min(100, percent)),
                        timestamp: this.timestamp(),
                    });
                },
            });
            const newHandle = datasetHandleFromAnalysisResult(outputId, outputPath, result);
            run.guard.registerTempLayer(newHandle);
            run.createdHandles.push(newHandle);
            run.geometryIssueCache.set(outputId, { signature: statSignature(outputPath), issueCount: 0 });
            planStep.status = "completed";
            planStep.outputHandle = outputId;
            planStep.durationMs = Date.now() - startedAt;
            planStep.summary = `已修复为 ${outputId}（${result.featureCount ?? "?"} 要素）`;
            this.emitEvent({ type: "step_progress", runId: run.runId, stepId, percent: 100, timestamp: this.timestamp() });
            this.emitEvent({ type: "plan_updated", runId: run.runId, steps: run.plan });
            this.emitEvent({
                type: "tool_result",
                runId: run.runId,
                stepId,
                outputHandle: outputId,
                durationMs: planStep.durationMs,
                summary: planStep.summary,
                warnings: [],
                timestamp: this.timestamp(),
            });
            return outputId;
        }
        catch (error) {
            planStep.status = isAbortLike(error) ? "aborted" : "failed";
            planStep.durationMs = Date.now() - startedAt;
            planStep.summary = error instanceof Error ? error.message : String(error);
            this.emitEvent({ type: "plan_updated", runId: run.runId, steps: run.plan });
            throw error;
        }
        finally {
            run.activeStepId = undefined;
        }
    }
    async verifyOutcome(run, toolName, outcome, stepId) {
        const warnings = [];
        let inspectedPath;
        let layerName;
        if (outcome.outputPath && existsSync(outcome.outputPath)) {
            inspectedPath = outcome.outputPath;
        }
        else if (outcome.outputHandle) {
            const handle = run.scope.tempLayers.get(outcome.outputHandle);
            if (handle?.resolvedPath && existsSync(handle.resolvedPath)) {
                inspectedPath = handle.resolvedPath;
                layerName = handle.layerName;
            }
        }
        if (!inspectedPath)
            return { warnings };
        const outputTempHandle = outcome.outputHandle ? run.scope.tempLayers.get(outcome.outputHandle) : undefined;
        if ((outputTempHandle && isRasterHandle(outputTempHandle)) || isRasterFilePath(inspectedPath)) {
            try {
                const raster = await run.gdal.inspectRaster(inspectedPath);
                return {
                    data: {
                        width: raster.width,
                        height: raster.height,
                        bandCount: raster.bandCount,
                        bands: raster.bands,
                        crs: raster.crs,
                        bbox: raster.extent ? [raster.extent.minX, raster.extent.minY, raster.extent.maxX, raster.extent.maxY] : null,
                    },
                    warnings,
                    summary: `自动核验 ${toolName}：栅格 ${raster.width}×${raster.height}，${raster.bandCount} 波段，CRS ${raster.crs ?? "unknown"}`,
                };
            }
            catch (error) {
                warnings.push(`执行后核验失败：${error instanceof Error ? error.message : String(error)}`);
                return { warnings };
            }
        }
        try {
            const info = await run.gdal.inspect(inspectedPath);
            const layer = layerName
                ? info.layers.find((candidate) => candidate.name === layerName) ?? info.layers[0]
                : info.layers[0];
            if (!layer) {
                warnings.push("执行后核验未能读取输出图层。");
                return { warnings };
            }
            const data = {
                featureCount: layer.featureCount,
                geometryType: layer.geometryType,
                crs: layer.crs,
                bbox: layer.extent ? [layer.extent.minX, layer.extent.minY, layer.extent.maxX, layer.extent.maxY] : null,
                fieldCount: layer.fields.length,
            };
            if (layer.featureCount === 0)
                warnings.push("执行后核验：输出图层包含 0 个要素，请检查输入与筛选条件。");
            return {
                data,
                warnings,
                summary: `自动核验 ${toolName}：${layer.featureCount ?? "?"} 要素，${layer.geometryType ?? "Unknown"}，CRS ${layer.crs ?? "unknown"}`,
            };
        }
        catch (error) {
            warnings.push(`执行后核验失败：${error instanceof Error ? error.message : String(error)}`);
            return { warnings };
        }
    }
    async maybePause(run) {
        if (!run.pauseRequested)
            return;
        run.pauseRequested = false;
        const checkpointId = this.approvalGate.nextCheckpointId(run.runId, "pause");
        run.pauseCheckpointId = checkpointId;
        const request = {
            checkpointId,
            kind: "plan_approval",
            title: "已在本步结束后暂停，可补充纠偏指令或继续执行",
            options: [{ id: "continue", label: "继续执行", recommended: true }],
        };
        const pending = this.approvalGate.requestApproval(run.runId, request);
        this.log(run, "info", "agent", `已在本步结束后暂停（暂停确认点 ${checkpointId}）。`);
        this.emitEvent({
            type: "checkpoint_requested",
            runId: run.runId,
            checkpointId,
            kind: "plan_approval",
            title: request.title,
            options: request.options,
            timestamp: this.timestamp(),
        });
        try {
            const decision = await pending;
            this.emitEvent({
                type: "checkpoint_resolved",
                runId: run.runId,
                checkpointId,
                decision: decision.decision,
                timestamp: this.timestamp(),
            });
            if (decision.decision === "rejected") {
                const error = new Error("用户在暂停期间取消了运行。");
                error.name = "AbortError";
                throw error;
            }
            this.log(run, "info", "agent", "暂停结束，继续执行后续步骤。");
        }
        finally {
            if (run.pauseCheckpointId === checkpointId)
                run.pauseCheckpointId = undefined;
        }
    }
    async resolveCheckpoint(runId, checkpointId, decision) {
        this.requireRun(runId);
        this.approvalGate.resolve(runId, checkpointId, decision);
    }
    async pauseAfterCurrentStep(runId) {
        const run = this.requireRun(runId);
        if (run.status !== "running" && run.status !== "waiting") {
            throw new Error(`Run '${runId}' is not active.`);
        }
        run.pauseRequested = true;
        this.log(run, "info", "agent", "已请求在当前步骤结束后暂停。");
    }
    async steerRun(runId, userGuidance) {
        const run = this.requireRun(runId);
        if (typeof userGuidance !== "string" || !userGuidance.trim()) {
            throw new Error("纠偏指令不能为空。");
        }
        if (userGuidance.length > 4_000)
            throw new Error("纠偏指令过长（最多 4000 字符）。");
        run.messages.push({ role: "user", content: `[运行中纠偏指令] ${userGuidance.trim()}` });
        this.log(run, "info", "agent", `收到运行中纠偏指令：${userGuidance.trim().slice(0, 500)}`);
        if (run.pauseCheckpointId && this.approvalGate.hasPending(runId, run.pauseCheckpointId)) {
            const checkpointId = run.pauseCheckpointId;
            this.approvalGate.resolve(runId, checkpointId, {
                checkpointId,
                decision: "approved",
                optionId: "continue",
            });
        }
    }
    async abortRun(runId, reason) {
        const run = this.runs.get(runId);
        if (!run)
            return;
        if (run.status === "completed" || run.status === "aborted" || run.status === "failed")
            return;
        const message = reason?.trim() || "用户中止运行";
        const abortError = new Error(message);
        abortError.name = "AbortError";
        run.controller.abort(abortError);
        this.approvalGate.rejectAll(runId, message);
    }
}
//# sourceMappingURL=engine.js.map