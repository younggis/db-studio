import { createInterface } from "node:readline";
import { GdalService, SpatialAnalysisService, } from "@db-studio/gis";
import { ApprovalGate } from "../approval.js";
import { ScopeGuard } from "../scope.js";
import { sanitizeValueForModel, serializeToolError } from "../context.js";
import { evaluateGuardrails, previewFormatGuardrailWarnings, substituteHandles, toolInputHandles, topologyCheckpointOptions, TOPOLOGY_GUARDED_TOOLS, } from "../guardrails.js";
import { GisToolRegistry, datasetHandleFromAnalysisResult, } from "../tools.js";
export const MCP_PROTOCOL_VERSION = "2025-03-26";
function connectLog(onLog) {
    return (entry) => {
        onLog?.({
            timestamp: entry.timestamp,
            level: entry.level,
            source: entry.source,
            text: entry.text,
        });
    };
}
/**
 * Local MCP server exposing the controlled GIS tool registry. It reuses the
 * same ScopeGuard, domain guardrails and ApprovalGate semantics as the
 * built-in TS harness, so external agents (e.g. Codex CLI/SDK) get identical
 * permissions, confirmation cards and logs. No shell/fs/network tools exist.
 */
export class LocalGisMcpServer {
    scope;
    guard;
    registry;
    gdal;
    analysis;
    options;
    checkpointCounter = 0;
    constructor(options) {
        this.options = options;
        this.scope = options.scope;
        this.guard = new ScopeGuard(options.scope);
        this.registry = options.registry ?? new GisToolRegistry();
        const log = connectLog(options.onLog);
        this.gdal = options.gdal ?? new GdalService(options.env ?? process.env, { onLog: log });
        this.analysis = options.analysis ?? new SpatialAnalysisService({
            gdal: this.gdal,
            onLog: log,
            tempRoot: options.scope.sessionTempDir,
        });
    }
    toolsList() {
        return this.registry.list().map((tool) => ({
            name: tool.name,
            description: `${tool.description} [risk ${tool.risk}]`,
            inputSchema: tool.inputSchema,
        }));
    }
    async requestDecision(toolName, args, request) {
        const runId = this.options.runId ?? "mcp-run";
        const checkpointId = this.options.approvalGate
            ? this.options.approvalGate.nextCheckpointId(runId, "mcp")
            : `mcp-cp-${++this.checkpointCounter}`;
        const full = { checkpointId, ...request };
        if (this.options.approve) {
            const decision = await this.options.approve(full);
            if (!decision || decision.checkpointId !== checkpointId) {
                throw new Error(`审批结果与确认点 ${checkpointId} 不匹配。`);
            }
            return decision;
        }
        if (this.options.approvalGate) {
            const pending = this.options.approvalGate.requestApproval(runId, full);
            this.options.onEvent?.({
                type: "checkpoint_requested",
                runId,
                checkpointId,
                kind: full.kind,
                title: full.title,
                ...(full.editableSchema ? { editableSchema: full.editableSchema } : {}),
                ...(full.options ? { options: full.options } : {}),
                ...(full.warnings ? { warnings: full.warnings } : {}),
                timestamp: new Date().toISOString(),
            });
            try {
                const decision = await pending;
                this.options.onEvent?.({
                    type: "checkpoint_resolved",
                    runId,
                    checkpointId,
                    decision: decision.decision,
                    timestamp: new Date().toISOString(),
                });
                if (decision.checkpointId !== checkpointId) {
                    throw new Error(`审批结果与确认点 ${checkpointId} 不匹配。`);
                }
                return decision;
            }
            catch (error) {
                throw error;
            }
        }
        throw new Error(`需要用户确认（${request.kind}）：${request.title}。当前 MCP 宿主未提供审批回调或 ApprovalGate。`);
    }
    async autoReproject(handleId, targetCrs, reason) {
        const handle = this.guard.resolveHandle(handleId);
        if (!handle.resolvedPath || (handle.kind !== "local_file" && handle.kind !== "temp_layer")) {
            throw new Error(`无法自动重投影句柄 ${handleId}：不是本地图层。`);
        }
        const outputId = this.guard.nextTempHandleId();
        const outputPath = this.guard.resolveTempPath(`${outputId}_reproject.gpkg`);
        const result = await this.analysis.reproject(handle.resolvedPath, outputPath, {
            sourceLayer: handle.layerName,
            targetCrs,
            sourceCrs: handle.metadata.crsCode ?? undefined,
            signal: this.options.signal,
            onProgress: this.options.onProgress,
        });
        const newHandle = datasetHandleFromAnalysisResult(outputId, outputPath, result);
        this.guard.registerTempLayer(newHandle);
        this.options.onLog?.({
            timestamp: new Date().toISOString(),
            level: "warn",
            source: "guard",
            text: `CRS 护栏：${reason} → ${outputId} (${targetCrs})`,
        });
        return outputId;
    }
    async autoFix(handleId) {
        const handle = this.guard.resolveHandle(handleId);
        if (!handle.resolvedPath)
            throw new Error(`无法自动修复句柄 ${handleId}。`);
        const outputId = this.guard.nextTempHandleId();
        const outputPath = this.guard.resolveTempPath(`${outputId}_fixed.gpkg`);
        const result = await this.analysis.fixGeometry(handle.resolvedPath, outputPath, {
            sourceLayer: handle.layerName,
            dropEmpty: true,
            signal: this.options.signal,
            onProgress: this.options.onProgress,
        });
        const newHandle = datasetHandleFromAnalysisResult(outputId, outputPath, result);
        this.guard.registerTempLayer(newHandle);
        return outputId;
    }
    async preflight(toolName, args, risk, descriptor) {
        const sourceHandles = toolInputHandles(this.scope, toolName, args);
        const formatWarnings = previewFormatGuardrailWarnings(args.outputFilename, args.targetFormat, sourceHandles);
        let evaluation = evaluateGuardrails({ toolName, args, scope: this.scope, formatWarnings });
        if (evaluation.blockedReason)
            throw new Error(evaluation.blockedReason);
        if (evaluation.ambiguities.length > 0) {
            const ambiguity = evaluation.ambiguities[0];
            const decision = await this.requestDecision(toolName, args, {
                kind: "ambiguity",
                title: ambiguity.title,
                options: ambiguity.options,
                warnings: [...evaluation.warnings, ambiguity.description],
                toolName,
                args: this.guard.redactArgs(args),
            });
            if (decision.decision === "rejected" || decision.optionId === "cancel") {
                const error = new Error(`用户在歧义确认时取消：${ambiguity.title}`);
                error.name = "AbortError";
                throw error;
            }
            if (decision.optionId === "use_epsg_3857") {
                evaluation = { ...evaluation, reprojections: evaluation.reprojections.map((entry) => ({ ...entry, targetCrs: "EPSG:3857" })) };
            }
            else if (decision.optionId === "specify_source_crs") {
                const sourceCrs = typeof decision.modifiedArgs?.sourceCrs === "string" ? decision.modifiedArgs.sourceCrs : "";
                if (!sourceCrs)
                    throw new Error("缺少源 CRS，无法继续。");
                args.sourceCrs = sourceCrs;
                evaluation = { ...evaluation, ambiguities: [] };
            }
        }
        if (TOPOLOGY_GUARDED_TOOLS.has(toolName)) {
            const issues = {};
            for (const handle of sourceHandles) {
                if (!handle.resolvedPath)
                    continue;
                const report = await this.gdal.checkGeometry(handle.resolvedPath, {
                    sourceLayer: handle.layerName,
                    sourceEncoding: handle.metadata.encoding,
                    sampleLimit: 1,
                });
                issues[handle.handleId] = report.issueCount;
            }
            const topo = evaluateGuardrails({ toolName, args, scope: this.scope, geometryIssues: issues, formatWarnings });
            if (topo.topologyIssues.length > 0) {
                const decision = await this.requestDecision(toolName, args, {
                    kind: "ambiguity",
                    title: "叠置前检测到非法几何",
                    options: topologyCheckpointOptions(),
                    warnings: topo.warnings,
                    toolName,
                    args: this.guard.redactArgs(args),
                });
                if (decision.decision === "rejected" || decision.optionId === "cancel") {
                    const error = new Error("用户取消叠置。");
                    error.name = "AbortError";
                    throw error;
                }
                const optionId = decision.optionId ?? (decision.decision === "approved" ? "fix_geometry" : "continue");
                if (optionId === "fix_geometry") {
                    const mapping = {};
                    for (const issue of topo.topologyIssues)
                        mapping[issue.handleId] = await this.autoFix(issue.handleId);
                    args = substituteHandles(args, mapping);
                    evaluation = evaluateGuardrails({ toolName, args, scope: this.scope, formatWarnings });
                }
            }
        }
        const needsApproval = risk === "L3" || (risk === "L2" && !this.options.autoApproveTempSteps);
        if (needsApproval) {
            const editable = new Map();
            const handles = [...this.scope.activeInputs.values(), ...this.scope.tempLayers.values()];
            const handleOptions = handles.map((handle) => ({ label: `${handle.handleId} · ${handle.displayName}`, value: handle.handleId }));
            const handleKeys = new Set([
                "handle", "sourceHandle", "inputHandle", "maskHandle", "leftHandle", "rightHandle",
                "eraseHandle", "predicateHandle", "targetHandle", "joinHandle", "nearHandle", "clipExtentHandle",
            ]);
            for (const [key, value] of Object.entries(args)) {
                if (key.startsWith("__"))
                    continue;
                if (handleKeys.has(key) && typeof value === "string") {
                    editable.set(key, { key, label: `输入句柄 ${key}`, type: "select", value, options: handleOptions, required: true });
                }
                else if (typeof value === "number") {
                    editable.set(key, { key, label: key, type: "number", value });
                }
                else if (typeof value === "boolean") {
                    editable.set(key, { key, label: key, type: "boolean", value });
                }
                else if (typeof value === "string" && value.length <= 300) {
                    editable.set(key, { key, label: key, type: "text", value });
                }
            }
            for (const field of descriptor.editableFields?.(args, this.scope) ?? [])
                editable.set(field.key, field);
            if (evaluation.reprojections.length > 0) {
                editable.set("__projectionTargetCrs", {
                    key: "__projectionTargetCrs",
                    label: "护栏推荐投影坐标系",
                    type: "text",
                    value: evaluation.reprojections[0].targetCrs,
                });
            }
            const decision = await this.requestDecision(toolName, args, {
                kind: risk === "L3" ? "risk_confirmation" : "plan_approval",
                title: risk === "L3" ? `确认写入/导出：${toolName}` : `确认执行分析步骤：${toolName}`,
                ...(editable.size ? { editableSchema: [...editable.values()] } : {}),
                warnings: [...evaluation.warnings, ...evaluation.formatWarnings],
                toolName,
                args: this.guard.redactArgs(args),
            });
            if (decision.decision === "rejected") {
                const error = new Error("用户拒绝执行该操作。");
                error.name = "AbortError";
                throw error;
            }
            if (decision.modifiedArgs) {
                for (const [key, value] of Object.entries(decision.modifiedArgs)) {
                    if (key.startsWith("__"))
                        args[key] = value;
                    else if (key in args) {
                        const previous = args[key];
                        args[key] = typeof previous === "number" ? Number(value) : typeof previous === "boolean" ? (typeof value === "string" ? value === "true" : Boolean(value)) : value;
                    }
                }
                if (typeof args.__projectionTargetCrs === "string") {
                    evaluation = {
                        ...evaluation,
                        reprojections: evaluation.reprojections.map((entry) => ({ ...entry, targetCrs: String(args.__projectionTargetCrs) })),
                    };
                }
            }
        }
        delete args.__projectionTargetCrs;
        delete args.__sourceCrs;
        if (evaluation.reprojections.length > 0) {
            const mapping = {};
            for (const step of evaluation.reprojections) {
                mapping[step.handleId] = await this.autoReproject(step.handleId, step.targetCrs, step.reason);
            }
            args = substituteHandles(args, mapping);
        }
        return args;
    }
    async callTool(name, rawArgs) {
        const descriptor = this.registry.get(name);
        if (!descriptor) {
            return {
                isError: true,
                content: [{ type: "text", text: JSON.stringify({ error: `Unknown or forbidden tool '${name}'. Only gis_* tools are exposed.` }) }],
            };
        }
        if (!rawArgs || typeof rawArgs !== "object" || Array.isArray(rawArgs)) {
            return { isError: true, content: [{ type: "text", text: JSON.stringify({ error: "Tool arguments must be a JSON object." }) }] };
        }
        const args = { ...rawArgs };
        try {
            const risk = descriptor.riskForArgs?.(args) ?? descriptor.risk;
            const preparedArgs = await this.preflight(name, args, risk, descriptor);
            const runtime = {
                scope: this.scope,
                guard: this.guard,
                gdal: this.gdal,
                analysis: this.analysis,
                signal: this.options.signal,
                onProgress: this.options.onProgress,
                emitLog: (entry) => this.options.onLog?.(entry),
                resolveConnection: this.options.resolveConnection,
                createPostgisExecutor: this.options.createPostgisExecutor,
            };
            const outcome = await this.registry.execute(name, preparedArgs, runtime);
            const payload = sanitizeValueForModel({
                summary: outcome.summary,
                ...outcome.data,
                warnings: outcome.warnings,
            });
            this.options.onEvent?.({
                type: "tool_result",
                runId: this.options.runId ?? "mcp-run",
                stepId: `mcp-${name}`,
                ...(outcome.outputHandle ? { outputHandle: outcome.outputHandle } : {}),
                durationMs: 0,
                summary: outcome.summary,
                warnings: outcome.warnings,
                timestamp: new Date().toISOString(),
            });
            return { content: [{ type: "text", text: JSON.stringify(payload) }] };
        }
        catch (error) {
            const message = error instanceof Error ? error.message : String(error);
            return { isError: true, content: [{ type: "text", text: serializeToolError(error, message) }] };
        }
    }
    async handleRequest(request) {
        const isNotification = request.id === undefined || request.id === null;
        const respond = (result) => isNotification
            ? null
            : { jsonrpc: "2.0", id: request.id ?? null, result };
        const fail = (code, message) => isNotification
            ? null
            : { jsonrpc: "2.0", id: request.id ?? null, error: { code, message } };
        if (typeof request.method !== "string")
            return fail(-32600, "Invalid Request: method is required.");
        switch (request.method) {
            case "initialize": {
                const requested = typeof request.params?.protocolVersion === "string"
                    ? request.params.protocolVersion
                    : MCP_PROTOCOL_VERSION;
                return respond({
                    protocolVersion: requested,
                    capabilities: { tools: { listChanged: false } },
                    serverInfo: this.options.serverInfo ?? { name: "db-studio-gis", version: "0.1.0" },
                    instructions: "DB Studio controlled GIS tools. Inputs must use session dataset handles (L1, T1...). L3 writes require explicit approval.",
                });
            }
            case "notifications/initialized":
            case "notifications/cancelled":
                return null;
            case "ping":
                return respond({});
            case "tools/list":
                return respond({ tools: this.toolsList() });
            case "tools/call": {
                const params = request.params ?? {};
                const name = params.name;
                if (typeof name !== "string" || !name.trim())
                    return fail(-32602, "tools/call requires params.name.");
                if (!this.registry.has(name))
                    return fail(-32602, `Unknown tool '${name}'.`);
                const args = params.arguments;
                const toolResult = await this.callTool(name, (args && typeof args === "object" && !Array.isArray(args) ? args : {}));
                return respond(toolResult);
            }
            default:
                return fail(-32601, `Method not found: ${request.method}`);
        }
    }
}
/** Serves newline-delimited JSON-RPC MCP over stdio. Returns a close function. */
export function serveLocalGisMcpStdio(options, input = process.stdin, output = process.stdout) {
    const server = new LocalGisMcpServer(options);
    const rl = createInterface({ input, crlfDelay: Infinity });
    let chain = Promise.resolve();
    let resolveDone;
    const done = new Promise((resolve) => { resolveDone = resolve; });
    rl.on("line", (line) => {
        if (!line.trim())
            return;
        chain = chain.then(async () => {
            let request;
            try {
                request = JSON.parse(line);
            }
            catch {
                output.write(JSON.stringify({ jsonrpc: "2.0", id: null, error: { code: -32700, message: "Parse error" } }) + "\n");
                return;
            }
            const response = await server.handleRequest(request);
            if (response)
                output.write(JSON.stringify(response) + "\n");
        }).catch((error) => {
            output.write(JSON.stringify({
                jsonrpc: "2.0",
                id: null,
                error: { code: -32603, message: error instanceof Error ? error.message : String(error) },
            }) + "\n");
        });
    });
    rl.on("close", () => {
        void chain.finally(() => resolveDone());
    });
    return { server, close: () => rl.close(), done };
}
export function summarizeMcpToolCallForEvents(name, args) {
    const handleKeys = Object.keys(args).filter((key) => key.toLowerCase().endsWith("handle") || key === "sourceHandles");
    return `${name}(${handleKeys.map((key) => `${key}=${Array.isArray(args[key]) ? args[key].join(",") : String(args[key])}`).join(", ")})`;
}
//# sourceMappingURL=server.js.map