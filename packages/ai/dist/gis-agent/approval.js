export class CheckpointNotFoundError extends Error {
    constructor(message) {
        super(message);
        this.name = "CheckpointNotFoundError";
    }
}
/**
 * Suspends tool execution until the frontend (or CLI/MCP client) resolves a
 * checkpoint. Pending checkpoints are rejected when a run is aborted.
 */
export class ApprovalGate {
    pending = new Map();
    counter = 0;
    nextCheckpointId(runId, prefix = "cp") {
        this.counter += 1;
        return `${prefix}-${runId}-${this.counter}`;
    }
    requestApproval(runId, request) {
        if (this.pending.get(runId)?.has(request.checkpointId)) {
            throw new Error(`Checkpoint '${request.checkpointId}' is already pending.`);
        }
        return new Promise((resolve, reject) => {
            let runPending = this.pending.get(runId);
            if (!runPending) {
                runPending = new Map();
                this.pending.set(runId, runPending);
            }
            runPending.set(request.checkpointId, { request, resolve, reject });
        });
    }
    hasPending(runId, checkpointId) {
        const runPending = this.pending.get(runId);
        if (!runPending)
            return false;
        return checkpointId ? runPending.has(checkpointId) : runPending.size > 0;
    }
    listPending(runId) {
        return [...(this.pending.get(runId)?.values() ?? [])].map((entry) => entry.request);
    }
    resolve(runId, checkpointId, decision) {
        const runPending = this.pending.get(runId);
        const entry = runPending?.get(checkpointId);
        if (!entry) {
            throw new CheckpointNotFoundError(`No pending checkpoint '${checkpointId}' for run '${runId}'.`);
        }
        runPending.delete(checkpointId);
        if (runPending.size === 0)
            this.pending.delete(runId);
        entry.resolve({ ...decision, checkpointId });
    }
    rejectAll(runId, reason) {
        const runPending = this.pending.get(runId);
        if (!runPending)
            return;
        this.pending.delete(runId);
        for (const entry of runPending.values()) {
            const error = new Error(reason);
            error.name = "AbortError";
            entry.reject(error);
        }
    }
}
//# sourceMappingURL=approval.js.map