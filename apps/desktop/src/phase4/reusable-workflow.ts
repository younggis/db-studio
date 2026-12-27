// D4: Reusable Workflows (extends Spatial Harness planning, approval & checkpoints)
// - Step-by-step execution, intermediate result inspection, parameter substitution, template saving
// - Modifying upstream step invalidates all downstream cached outputs ("stale")
// - Re-verifies risk level & target on rerun
// - Preserves completed steps on failure and strictly prevents duplicate write executions

export type WorkflowStepStatus =
  | "pending"
  | "awaiting-approval"
  | "running"
  | "completed"
  | "failed"
  | "stale";

export interface WorkflowStep {
  stepId: string;
  title: string;
  toolName: string;
  riskLevel: "L1" | "L2" | "L3";
  isWriteStep: boolean;
  dependsOn: string[];
  params: Record<string, unknown>;
  status: WorkflowStepStatus;
  outputSummary?: string;
  error?: string;
  committedWriteBatchId?: string;
}

export interface ReusableWorkflowState {
  workflowId: string;
  name: string;
  targetConnectionId?: string;
  steps: WorkflowStep[];
  approvedStepIds: string[];
}

/**
 * Updates parameters of `stepId` and invalidates all downstream dependent steps (marking them "stale"
 * and clearing their old outputs + approvals so risk & target are re-verified before rerun).
 */
export function updateWorkflowStepParams(
  workflow: ReusableWorkflowState,
  stepId: string,
  newParams: Record<string, unknown>,
): ReusableWorkflowState {
  const downstream = new Set<string>();
  const queue = [stepId];
  while (queue.length > 0) {
    const cur = queue.shift()!;
    for (const s of workflow.steps) {
      if (s.dependsOn.includes(cur) && !downstream.has(s.stepId)) {
        downstream.add(s.stepId);
        queue.push(s.stepId);
      }
    }
  }

  const invalidated = new Set<string>([stepId, ...downstream]);
  const nextSteps = workflow.steps.map((s) => {
    if (s.stepId === stepId) {
      return {
        ...s,
        params: { ...s.params, ...newParams },
        status: "pending" as const,
        outputSummary: undefined,
        error: undefined,
      };
    }
    if (downstream.has(s.stepId)) {
      return {
        ...s,
        status: "stale" as const,
        outputSummary: undefined,
        error: undefined,
      };
    }
    return s;
  });

  return {
    ...workflow,
    steps: nextSteps,
    // Force re-approval on rerun for any invalidated step
    approvedStepIds: workflow.approvedStepIds.filter((id) => !invalidated.has(id)),
  };
}

export interface StepExecutionGuard {
  allowed: boolean;
  reason?: string;
}

/**
 * Verifies whether a step can safely execute right now:
 * - Blocks duplicate writes if `committedWriteBatchId` is already set
 * - Requires explicit approval for L2 / L3 steps
 * - Requires all upstream dependencies to be `completed`
 */
export function canExecuteWorkflowStep(
  workflow: ReusableWorkflowState,
  stepId: string,
): StepExecutionGuard {
  const step = workflow.steps.find((s) => s.stepId === stepId);
  if (!step) return { allowed: false, reason: "步骤不存在" };

  if (step.isWriteStep && step.committedWriteBatchId) {
    return {
      allowed: false,
      reason: `写入步骤已完成提交（批次 ${step.committedWriteBatchId}），禁止重复写入`,
    };
  }

  for (const depId of step.dependsOn) {
    const dep = workflow.steps.find((s) => s.stepId === depId);
    if (!dep || dep.status !== "completed") {
      return {
        allowed: false,
        reason: `上游依赖步骤 "${dep?.title ?? depId}" 尚未完成或已失效，请先重跑上游步骤`,
      };
    }
  }

  if ((step.riskLevel === "L2" || step.riskLevel === "L3") && !workflow.approvedStepIds.includes(step.stepId)) {
    return {
      allowed: false,
      reason: `步骤 "${step.title}" 为 ${step.riskLevel} 风险操作，重跑前必须重新审批`,
    };
  }

  return { allowed: true };
}

/**
 * Records a step failure while preserving all previously completed steps untouched.
 */
export function markWorkflowStepFailed(
  workflow: ReusableWorkflowState,
  stepId: string,
  error: string,
): ReusableWorkflowState {
  return {
    ...workflow,
    steps: workflow.steps.map((s) =>
      s.stepId === stepId ? { ...s, status: "failed" as const, error } : s,
    ),
  };
}
