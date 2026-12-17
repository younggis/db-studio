import { GdalService, SpatialAnalysisService, type GdalPostgresConnection, type PostgisExecutorFactory } from "@db-studio/gis";
import { type ChatToolDefinition, type ChatToolMessage, type ToolChatCompletionResult } from "../provider.js";
import type { ChatModelConfig } from "../types.js";
import { ApprovalGate } from "./approval.js";
import { ScopeGuard } from "./scope.js";
import { type GisPipelineTemplate } from "./templates.js";
import { GisToolRegistry, type AgentToolLog } from "./tools.js";
import { type AgentRunEvent, type CheckpointDecision, type DatasetHandle, type DatasetHandleId, type GisAgentEngine, type PlanStepSummary, type SessionScope, type StartRunInput } from "./types.js";
export interface AgentModelRequest {
    config?: ChatModelConfig;
    messages: ChatToolMessage[];
    tools: ChatToolDefinition[];
    signal: AbortSignal;
}
export type AgentModelClient = (request: AgentModelRequest) => Promise<ToolChatCompletionResult>;
export interface BuiltinTsAgentEngineOptions {
    env?: NodeJS.ProcessEnv;
    registry?: GisToolRegistry;
    approvalGate?: ApprovalGate;
    modelClient?: AgentModelClient;
    resolveConnection?: (connectionId: string) => Promise<GdalPostgresConnection | undefined>;
    createPostgisExecutor?: PostgisExecutorFactory;
    now?: () => Date;
}
interface RunState {
    runId: string;
    sessionId: string;
    scope: SessionScope;
    guard: ScopeGuard;
    input: StartRunInput;
    status: "running" | "waiting" | "completed" | "aborted" | "failed";
    controller: AbortController;
    startedAt: number;
    messages: ChatToolMessage[];
    plan: PlanStepSummary[];
    stepCounter: number;
    gdal: GdalService;
    analysis: SpatialAnalysisService;
    logs: AgentToolLog[];
    createdHandles: DatasetHandle[];
    geometryIssueCache: Map<string, {
        signature: string;
        issueCount: number;
    }>;
    pauseRequested: boolean;
    pauseCheckpointId?: string;
    activeStepId?: string;
    template?: {
        template: GisPipelineTemplate;
        mapping: Record<string, DatasetHandleId>;
        stepIndex: number;
    };
    done: Promise<void>;
    resolveDone: () => void;
}
export declare class BuiltinTsAgentEngine implements GisAgentEngine {
    readonly engineId: "builtin-ts";
    private readonly env;
    private readonly registry;
    private readonly approvalGate;
    private readonly modelClient;
    private readonly resolveConnection?;
    private readonly createPostgisExecutor?;
    private readonly now;
    private readonly runs;
    private readonly listeners;
    constructor(options?: BuiltinTsAgentEngineOptions);
    getRegistry(): GisToolRegistry;
    getApprovalGate(): ApprovalGate;
    onEvent(listener: (event: AgentRunEvent) => void): () => void;
    private timestamp;
    private emitEvent;
    private log;
    private emitPlan;
    startRun(input: StartRunInput): Promise<{
        runId: string;
    }>;
    startTemplateRun(input: {
        sessionId: string;
        template: GisPipelineTemplate | unknown;
        scope: SessionScope;
        inputHandles?: Record<string, DatasetHandleId>;
        runId?: string;
        autoApproveTempSteps?: boolean;
        autoApproveAllSteps?: boolean;
    }): Promise<{
        runId: string;
        template: GisPipelineTemplate;
    }>;
    waitForRun(runId: string): Promise<void>;
    getRunSnapshot(runId: string): {
        status: RunState["status"];
        plan: PlanStepSummary[];
        logs: AgentToolLog[];
        finalOutputs: DatasetHandle[];
    };
    private requireRun;
    private throwIfAborted;
    private systemPrompt;
    private executeRun;
    private runLoop;
    private handleToolCall;
    private editableSchemaFor;
    private mergeModifiedArgs;
    private requestCheckpoint;
    private collectGeometryIssues;
    private autoReproject;
    private autoFixGeometry;
    private verifyOutcome;
    private maybePause;
    resolveCheckpoint(runId: string, checkpointId: string, decision: CheckpointDecision): Promise<void>;
    pauseAfterCurrentStep(runId: string): Promise<void>;
    steerRun(runId: string, userGuidance: string): Promise<void>;
    abortRun(runId: string, reason?: string): Promise<void>;
}
export {};
//# sourceMappingURL=engine.d.ts.map