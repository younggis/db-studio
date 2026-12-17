import type { CheckpointDecision, CheckpointRequest } from "./types.js";

interface PendingCheckpoint {
  request: CheckpointRequest;
  resolve: (decision: CheckpointDecision) => void;
  reject: (error: Error) => void;
}

export class CheckpointNotFoundError extends Error {
  constructor(message: string) {
    super(message);
    this.name = "CheckpointNotFoundError";
  }
}

/**
 * Suspends tool execution until the frontend (or CLI/MCP client) resolves a
 * checkpoint. Pending checkpoints are rejected when a run is aborted.
 */
export class ApprovalGate {
  private readonly pending = new Map<string, Map<string, PendingCheckpoint>>();
  private counter = 0;

  nextCheckpointId(runId: string, prefix = "cp"): string {
    this.counter += 1;
    return `${prefix}-${runId}-${this.counter}`;
  }

  requestApproval(runId: string, request: CheckpointRequest): Promise<CheckpointDecision> {
    if (this.pending.get(runId)?.has(request.checkpointId)) {
      throw new Error(`Checkpoint '${request.checkpointId}' is already pending.`);
    }
    return new Promise<CheckpointDecision>((resolve, reject) => {
      let runPending = this.pending.get(runId);
      if (!runPending) {
        runPending = new Map();
        this.pending.set(runId, runPending);
      }
      runPending.set(request.checkpointId, { request, resolve, reject });
    });
  }

  hasPending(runId: string, checkpointId?: string): boolean {
    const runPending = this.pending.get(runId);
    if (!runPending) return false;
    return checkpointId ? runPending.has(checkpointId) : runPending.size > 0;
  }

  listPending(runId: string): CheckpointRequest[] {
    return [...(this.pending.get(runId)?.values() ?? [])].map((entry) => entry.request);
  }

  resolve(runId: string, checkpointId: string, decision: CheckpointDecision): void {
    const runPending = this.pending.get(runId);
    const entry = runPending?.get(checkpointId);
    if (!entry) {
      throw new CheckpointNotFoundError(`No pending checkpoint '${checkpointId}' for run '${runId}'.`);
    }
    runPending!.delete(checkpointId);
    if (runPending!.size === 0) this.pending.delete(runId);
    entry.resolve({ ...decision, checkpointId });
  }

  rejectAll(runId: string, reason: string): void {
    const runPending = this.pending.get(runId);
    if (!runPending) return;
    this.pending.delete(runId);
    for (const entry of runPending.values()) {
      const error = new Error(reason);
      error.name = "AbortError";
      entry.reject(error);
    }
  }
}
