import type { CheckpointDecision, CheckpointRequest } from "./types.js";
export declare class CheckpointNotFoundError extends Error {
    constructor(message: string);
}
/**
 * Suspends tool execution until the frontend (or CLI/MCP client) resolves a
 * checkpoint. Pending checkpoints are rejected when a run is aborted.
 */
export declare class ApprovalGate {
    private readonly pending;
    private counter;
    nextCheckpointId(runId: string, prefix?: string): string;
    requestApproval(runId: string, request: CheckpointRequest): Promise<CheckpointDecision>;
    hasPending(runId: string, checkpointId?: string): boolean;
    listPending(runId: string): CheckpointRequest[];
    resolve(runId: string, checkpointId: string, decision: CheckpointDecision): void;
    rejectAll(runId: string, reason: string): void;
}
//# sourceMappingURL=approval.d.ts.map