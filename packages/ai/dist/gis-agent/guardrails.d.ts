import { recommendProjectedCrs } from "@db-studio/gis";
import type { CheckpointOption, DatasetHandle, DatasetHandleId, SessionScope } from "./types.js";
export type OverlayToolName = "gis_clip" | "gis_intersect" | "gis_difference" | "gis_union" | "gis_dissolve" | "gis_spatial_join" | "gis_spatial_filter" | "gis_merge_layers";
/** Tools whose geometries must be inspected for validity before overlay. */
export declare const TOPOLOGY_GUARDED_TOOLS: Set<string>;
export interface GuardrailReprojection {
    handleId: DatasetHandleId;
    targetCrs: string;
    reason: string;
    recommendation: ReturnType<typeof recommendProjectedCrs>;
}
export interface GuardrailAmbiguity {
    id: string;
    title: string;
    description: string;
    options: CheckpointOption[];
}
export interface GuardrailInput {
    toolName: string;
    args: Record<string, unknown>;
    scope: SessionScope;
    /** Optional precomputed checkGeometry issueCount per handle. */
    geometryIssues?: Partial<Record<DatasetHandleId, number>>;
    formatWarnings?: string[];
}
export interface GuardrailEvaluation {
    toolName: string;
    reprojections: GuardrailReprojection[];
    warnings: string[];
    ambiguities: GuardrailAmbiguity[];
    topologyIssues: Array<{
        handleId: DatasetHandleId;
        issueCount: number;
    }>;
    formatWarnings: string[];
    blockedReason?: string;
}
export declare function toolInputHandles(scope: SessionScope, toolName: string, args: Record<string, unknown>): DatasetHandle[];
export declare function previewFormatGuardrailWarnings(outputFilename: unknown, targetFormat: unknown, sourceHandles: DatasetHandle[]): string[];
/**
 * Deterministic GIS domain guardrails (not dependent on the LLM):
 * 1. CRS unit guard for meter/area tools and CRS consistency for multi-layer tools.
 * 2. Topology guard before overlay operations.
 * 3. Target format limitation warnings before export.
 */
export declare function evaluateGuardrails(input: GuardrailInput): GuardrailEvaluation;
/** Replaces handle ID references in tool arguments after automatic reprojection/repair. */
export declare function substituteHandles<T>(value: T, mapping: Record<string, DatasetHandleId>): T;
export declare function topologyCheckpointOptions(): CheckpointOption[];
export declare function crsUnitForHandle(handle: DatasetHandle): "degree" | "meter" | "unknown";
//# sourceMappingURL=guardrails.d.ts.map