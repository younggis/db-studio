import { type GdalPostgresConnection, type GisLayerInfo, type PostgisExecutorFactory } from "@db-studio/gis";
import { BuiltinTsAgentEngine, type AgentRuntimeFactory, type AgentSystemPromptBuilder } from "./engine.js";
import { templateSummary, type GisPipelineTemplate } from "./templates.js";
import type { GisDatabaseTransferBridge, GisToolRegistry } from "./tools.js";
import type { AgentModelClient, AgentRunEvent, CheckpointDecision, DatasetHandleId, SessionScope, SessionScopeSummary } from "./types.js";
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
declare function publicError(error: unknown): Error;
/**
 * Sidecar-owned lifecycle manager for GIS Agent sessions. It registers the
 * explicitly selected files as read-only handles, isolates temporary files,
 * persists every run event to NDJSON, and batches high-frequency log/progress
 * events before forwarding them to the UI over IPC.
 */
export declare class GisAgentSessionManager {
    private readonly options;
    private readonly dataDirectory;
    private readonly env;
    private inspector;
    private readonly sessions;
    private readonly runIndex;
    private readonly deliveryBuffer;
    private readonly runSessionIndex;
    private throttleTimer;
    private persistQueue;
    private disposed;
    constructor(options: GisAgentSessionManagerOptions);
    private newSessionId;
    private nextInputHandle;
    private normalizeFiles;
    private inspectInputFile;
    createSession(input?: CreateGisAgentSessionInput): Promise<{
        sessionId: string;
        scope: SessionScopeSummary;
        engineId: "builtin-ts";
    }>;
    private readonly autoApproveDefaults;
    private attachSession;
    private enqueueDelivery;
    private flushDeliveryForRun;
    private flushAllDelivery;
    private deliver;
    /** Test/UI helper: flush any throttled log/progress events immediately. */
    flushEvents(): void;
    private requireSession;
    private requireRun;
    getSession(sessionId: string): {
        sessionId: string;
        scope: SessionScopeSummary;
        runs: Array<{
            runId: string;
            status: string;
            startedAt: number;
        }>;
    };
    summarizeSession(sessionId: string): SessionScopeSummary;
    addInputFiles(sessionId: string, files: Array<string | GisAgentSessionFileInput>): Promise<{
        added: ReturnType<typeof publicHandle>[];
        scope: SessionScopeSummary;
    }>;
    /** Writes an in-memory GeoJSON payload (e.g. SQL spatial result or built-in sample) into the session temp dir and registers it as L*. */
    addGeoJson(sessionId: string, input: {
        filename: string;
        content: string;
    }): Promise<{
        added: ReturnType<typeof publicHandle>;
        scope: SessionScopeSummary;
    }>;
    /** Grants or updates database connection authorization on an active session. */
    authorizeConnection(sessionId: string, input: {
        connectionId: string;
        mode: "read_only" | "read_write";
        allowedSchemas?: string[];
    }): {
        scope: SessionScopeSummary;
    };
    /** Revokes database connection authorization from an active session. */
    revokeConnection(sessionId: string, connectionId: string): {
        scope: SessionScopeSummary;
    };
    /** Registers an authorized PostGIS table as a read-only workspace handle (L2…). */
    addPostgisTable(sessionId: string, input: {
        connectionId: string;
        schema?: string;
        tableName: string;
    }): Promise<{
        added: ReturnType<typeof publicHandle>;
        scope: SessionScopeSummary;
    }>;
    startRun(input: StartGisAgentRunInput): Promise<{
        runId: string;
        sessionId: string;
    }>;
    resolveCheckpoint(runId: string, checkpointId: string, decision: CheckpointDecision): Promise<void>;
    pauseRun(runId: string): Promise<void>;
    steerRun(runId: string, guidance: string): Promise<void>;
    abortRun(runId: string, reason?: string): Promise<void>;
    waitForRun(runId: string): Promise<void>;
    getSessionHarnessState(sessionId: string): {
        manifests: import("./harness.js").SpatialManifest[];
        turnMemory: import("./harness.js").TurnMemoryEntry[];
        failureFrame: import("./harness.js").FailureFrame | undefined;
        lineage: import("./harness.js").HandleLineage[];
    };
    extractCleanLineage(sessionId: string, targetHandle: DatasetHandleId): import("./harness.js").HandleLineage[];
    compileLineageToTemplate(sessionId: string, input: {
        name: string;
        description?: string;
        targetHandle: DatasetHandleId;
        sourceRunId?: string;
    }): GisPipelineTemplate;
    getRunEvents(runId: string): AgentRunEvent[];
    getRunSnapshot(runId: string): ReturnType<BuiltinTsAgentEngine["getRunSnapshot"]>;
    exportRunLog(runId: string, format?: "json" | "log"): Promise<{
        runId: string;
        format: "json" | "log";
        filename: string;
        content: string;
    }>;
    readPersistedRunLog(runId: string): Promise<string>;
    private requireLayerHandle;
    describeLayer(sessionId: string, handleId: string): {
        handleId: string;
        displayName: string;
        extension: string;
        path: string;
        kind: "raster" | "vector";
    };
    previewLayer(sessionId: string, handleId: string, options?: {
        limit?: number;
        sourceEncoding?: string;
        acceptGarbledText?: boolean;
    }): Promise<Record<string, unknown>>;
    exportLayer(sessionId: string, handleId: string, targetPath: string): Promise<{
        path: string;
        handleId: string;
    }>;
    closeSession(sessionId: string): Promise<{
        closed: true;
        sessionId: string;
    }>;
    dispose(): Promise<void>;
    private templatesDirectory;
    private templatePath;
    /** Saves a completed run's plan as a reusable ETL pipeline template. */
    saveRunTemplate(runId: string, input: {
        name: string;
        description?: string;
        id?: string;
    }): Promise<GisPipelineTemplate>;
    listTemplates(): Promise<Array<ReturnType<typeof templateSummary>>>;
    getTemplate(templateId: string): Promise<GisPipelineTemplate>;
    deleteTemplate(templateId: string): Promise<{
        deleted: true;
        templateId: string;
    }>;
    /** Replays a saved template deterministically in a session without calling the LLM. */
    startTemplateRun(input: {
        sessionId: string;
        templateId: string;
        inputHandles?: Record<string, DatasetHandleId>;
        autoApproveTempSteps?: boolean;
        autoApproveAllSteps?: boolean;
    }): Promise<{
        runId: string;
        sessionId: string;
        template: GisPipelineTemplate;
    }>;
    runtimeInfo(): {
        available: boolean;
        version: string | null;
        spatialAnalysisMode: "full" | "limited";
        sqliteVersion: string | null;
        spatialiteVersion: string | null;
        geosVersion: string | null;
    };
}
export { publicError };
//# sourceMappingURL=session.d.ts.map