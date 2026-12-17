import type { DatasetHandle, DatasetHandleId, DatasetHandleMetadata, PlanStepSummary, RiskLevel, SessionScope } from "./types.js";
export declare class TemplateError extends Error {
    readonly code: string;
    constructor(message: string, code: string);
}
export interface PipelineTemplateInput {
    /** Original handle ID used by the recorded steps (e.g. L1). */
    handleId: DatasetHandleId;
    displayName: string;
    metadata: DatasetHandleMetadata;
}
export interface PipelineTemplateStep {
    index: number;
    title: string;
    toolName: string;
    risk: RiskLevel;
    args: Record<string, unknown>;
    inputHandles: DatasetHandleId[];
    outputHandle?: DatasetHandleId;
}
export interface GisPipelineTemplate {
    version: 1;
    id: string;
    name: string;
    description?: string;
    createdAt: string;
    sourceRunId: string;
    inputs: PipelineTemplateInput[];
    steps: PipelineTemplateStep[];
    /** Final temporary outputs that are not consumed by later template steps. */
    outputs: DatasetHandleId[];
}
export interface CompilePipelineTemplateInput {
    name: string;
    description?: string;
    sourceRunId: string;
    plan: PlanStepSummary[];
    scope: SessionScope;
    id?: string;
    createdAt?: string;
}
/**
 * Compiles a successful run plan into a reusable, deterministic ETL template.
 * Only completed steps are accepted; no credentials or absolute local paths
 * are embedded because steps reference handles and inputs store metadata only.
 */
export declare function compilePipelineTemplate(input: CompilePipelineTemplateInput): GisPipelineTemplate;
/** Validates a template loaded from disk or IPC before it can be replayed. */
export declare function validatePipelineTemplate(value: unknown): GisPipelineTemplate;
/** Lists initial handle mapping requirements for a template. */
export declare function templateInputHandleIds(template: GisPipelineTemplate): DatasetHandleId[];
/** Validates caller-supplied input handle mapping against a live session scope. */
export declare function validateTemplateMapping(template: GisPipelineTemplate, scope: SessionScope, mapping: Record<string, DatasetHandleId>): void;
/**
 * Substitutes the template's recorded handle IDs with the current run's
 * active/temporary handles for one step, validating that all required
 * inputs or previous outputs have already been mapped.
 */
export declare function instantiateTemplateStepArgs(template: GisPipelineTemplate, stepIndex: number, mapping: Record<string, DatasetHandleId>): Record<string, unknown>;
export declare function defaultTemplateInputMapping(template: GisPipelineTemplate, scope: SessionScope): Record<string, DatasetHandleId>;
export declare function templateSummary(template: GisPipelineTemplate): {
    id: string;
    name: string;
    description?: string;
    createdAt: string;
    sourceRunId: string;
    stepCount: number;
    inputHandles: DatasetHandleId[];
    outputs: DatasetHandleId[];
};
export type { DatasetHandle };
//# sourceMappingURL=templates.d.ts.map