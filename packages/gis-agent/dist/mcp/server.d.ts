import { GdalService, SpatialAnalysisService, type GdalPostgresConnection, type PostgisExecutorFactory } from "@db-studio/gis";
import { ApprovalGate } from "../approval.js";
import { ScopeGuard } from "../scope.js";
import { GisToolRegistry } from "../tools.js";
import type { AgentRunEvent, CheckpointDecision, CheckpointRequest, SessionScope } from "../types.js";
export interface JsonRpcRequest {
    jsonrpc?: string;
    id?: string | number | null;
    method: string;
    params?: Record<string, unknown>;
}
export interface JsonRpcResponse {
    jsonrpc: "2.0";
    id: string | number | null;
    result?: unknown;
    error?: {
        code: number;
        message: string;
        data?: unknown;
    };
}
export type McpApprovalHandler = (request: CheckpointRequest) => Promise<CheckpointDecision>;
export interface LocalGisMcpServerOptions {
    scope: SessionScope;
    env?: NodeJS.ProcessEnv;
    gdal?: GdalService;
    analysis?: SpatialAnalysisService;
    registry?: GisToolRegistry;
    resolveConnection?: (connectionId: string) => Promise<GdalPostgresConnection | undefined>;
    createPostgisExecutor?: PostgisExecutorFactory;
    /** Bridges L2/L3 checkpoint approval to the sidecar UI or an MCP host. */
    approve?: McpApprovalHandler;
    /**
     * Reuses the sidecar ApprovalGate directly: emits standard AgentRunEvent
     * checkpoint_requested/checkpoint_resolved events and waits for resolution.
     */
    approvalGate?: ApprovalGate;
    runId?: string;
    onEvent?: (event: AgentRunEvent) => void;
    /** Explicit opt-in for temporary L2 steps (never applies to L3 writes). */
    autoApproveTempSteps?: boolean;
    signal?: AbortSignal;
    onLog?: (entry: {
        timestamp: string;
        level: string;
        source: string;
        text: string;
    }) => void;
    onProgress?: (percent: number) => void;
    serverInfo?: {
        name: string;
        version: string;
    };
}
export declare const MCP_PROTOCOL_VERSION = "2025-03-26";
/**
 * Local MCP server exposing the controlled GIS tool registry. It reuses the
 * same ScopeGuard, domain guardrails and ApprovalGate semantics as the
 * built-in TS harness, so external agents (e.g. Codex CLI/SDK) get identical
 * permissions, confirmation cards and logs. No shell/fs/network tools exist.
 */
export declare class LocalGisMcpServer {
    readonly scope: SessionScope;
    readonly guard: ScopeGuard;
    readonly registry: GisToolRegistry;
    private readonly gdal;
    private readonly analysis;
    private readonly options;
    private checkpointCounter;
    constructor(options: LocalGisMcpServerOptions);
    toolsList(): Array<{
        name: string;
        description: string;
        inputSchema: Record<string, unknown>;
    }>;
    private requestDecision;
    private autoReproject;
    private autoFix;
    private preflight;
    callTool(name: string, rawArgs: Record<string, unknown>): Promise<{
        isError?: boolean;
        content: Array<{
            type: "text";
            text: string;
        }>;
    }>;
    handleRequest(request: JsonRpcRequest): Promise<JsonRpcResponse | null>;
}
/** Serves newline-delimited JSON-RPC MCP over stdio. Returns a close function. */
export declare function serveLocalGisMcpStdio(options: LocalGisMcpServerOptions, input?: NodeJS.ReadableStream, output?: NodeJS.WritableStream): {
    server: LocalGisMcpServer;
    close: () => void;
    done: Promise<void>;
};
export declare function summarizeMcpToolCallForEvents(name: string, args: Record<string, unknown>): string;
//# sourceMappingURL=server.d.ts.map