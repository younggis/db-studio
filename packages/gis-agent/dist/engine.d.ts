import { GdalService, SpatialAnalysisService, type GdalPostgresConnection, type GdalStructuredLog, type PostgisExecutorFactory, type SpatialAnalysisLogEntry } from "@db-studio/gis";
import { ApprovalGate } from "./approval.js";
import { ScopeGuard, buildScopeSummary } from "./scope.js";
import { type GisPipelineTemplate } from "./templates.js";
import { GisToolRegistry, type AgentToolLog, type GisDatabaseTransferBridge } from "./tools.js";
import { type AgentModelClient, type AgentToolMessage, type AgentRunEvent, type CheckpointDecision, type DatasetHandle, type DatasetHandleId, type GisAgentEngine, type PlanStepSummary, type SessionScope, type StartRunInput } from "./types.js";
export type { AgentModelClient, AgentModelRequest } from "./types.js";
export interface AgentRuntimeContext {
    env: NodeJS.ProcessEnv;
    scope: SessionScope;
    onLog: (entry: GdalStructuredLog | SpatialAnalysisLogEntry) => void;
}
export interface AgentRuntimeServices {
    gdal: GdalService;
    analysis: SpatialAnalysisService;
}
export type AgentRuntimeFactory = (context: AgentRuntimeContext) => AgentRuntimeServices;
export interface AgentSystemPromptContext {
    scopeSummary: ReturnType<typeof buildScopeSummary>;
    knowledgeOnly: boolean;
    toolNames: string[];
    defaultPrompt: string;
}
export type AgentSystemPromptBuilder = (context: AgentSystemPromptContext) => string;
export interface BuiltinTsAgentEngineOptions {
    env?: NodeJS.ProcessEnv;
    registry?: GisToolRegistry;
    approvalGate?: ApprovalGate;
    modelClient?: AgentModelClient;
    resolveConnection?: (connectionId: string) => Promise<GdalPostgresConnection | undefined>;
    createPostgisExecutor?: PostgisExecutorFactory;
    databaseTransfer?: GisDatabaseTransferBridge;
    /** Host adapter for the local GDAL/Spatialite runtime (defaults to bundled GDAL). */
    createRuntime?: AgentRuntimeFactory;
    /** Optional host customization for branding/domain prompt; receives the default prompt. */
    systemPrompt?: AgentSystemPromptBuilder;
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
    messages: AgentToolMessage[];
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
    failedCallFingerprints: Set<string>;
    consecutiveErrors: number;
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
    private readonly modelClient?;
    private readonly resolveConnection?;
    private readonly createPostgisExecutor?;
    private readonly databaseTransfer?;
    private readonly createRuntime;
    private readonly systemPromptBuilder?;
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
//# sourceMappingURL=engine.d.ts.map