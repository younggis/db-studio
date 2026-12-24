/**
 * Spatial Harness core protocol, spatial perception (SpatialManifest),
 * pre-flight spatial physics guardrails, post-flight deterministic verifier,
 * multi-turn 3-layer memory, Paused-on-Error failure frames, and clean lineage
 * extraction for GP template compilation.
 *
 * Aligned 1-to-1 with `crates/gis-agent/src/harness.rs` per
 * `docs/spatial-harness-architecture-and-spec.md`.
 */
import type { DatasetHandle, DatasetHandleId, RiskLevel, SessionScope } from "./types.js";
export type ExecutionTier = "T1_NATIVE" | "T2_SPATIAL_SQL" | "T3_MICRO_OP" | "MAP_EXPORT";
/** Maps a tool name to its execution tier (mirrors the Rust `execution_tier_for_tool`). */
export declare function executionTierForTool(toolName: string): ExecutionTier;
export interface ManifestCrs {
    epsg?: number;
    code?: string;
    unit: "degree" | "meter" | "unknown";
}
export interface ManifestEncoding {
    detected: string;
    suspicious: boolean;
}
export interface ManifestField {
    name: string;
    dataType: string;
    nullRate: number;
}
export interface SpatialManifest {
    handleId: string;
    displayName: string;
    sourceKind: "vector_file" | "raster_file" | "postgis_table" | "temp_layer";
    crs: ManifestCrs;
    bbox?: [number, number, number, number];
    geometryType?: string;
    featureCount?: number;
    invalidGeometryCount?: number;
    nullGeometryCount?: number;
    encoding?: ManifestEncoding;
    fields: ManifestField[];
    crossLayerWarnings: string[];
}
export type GuardrailAction = "allow" | "warn" | "require_approval" | "block_with_hint";
export interface GuardrailDecision {
    action: GuardrailAction;
    approvalLevel?: RiskLevel;
    ruleCode: string;
    message: string;
    suggestedFix?: string;
}
export type VerifierStatus = "pass" | "warn" | "fail";
export interface VerifierCheck {
    name: string;
    status: VerifierStatus;
    detail: string;
}
export interface VerifierReport {
    passed: boolean;
    checks: VerifierCheck[];
    previewImagePath?: string;
}
export interface FailureFrame {
    failedStepId: string;
    stepTitle: string;
    tier: ExecutionTier;
    toolName: string;
    inputHandles: string[];
    params: Record<string, unknown>;
    errorCode: string;
    errorMessage: string;
    preservedHandles: string[];
    remainingStepIds: string[];
    autoRepairAttempts: number;
}
export interface TurnMemoryEntry {
    turnId: string;
    userPrompt: string;
    summary: string;
    createdHandles: string[];
    status: "completed" | "paused_on_error" | "aborted";
    timestamp: string;
}
export interface HandleLineage {
    handleId: string;
    stepId: string;
    stepTitle: string;
    toolName: string;
    tier: ExecutionTier;
    parentHandles: string[];
    params: Record<string, unknown>;
    succeeded: boolean;
}
export type HarnessEvent = {
    type: "manifest_ready";
    manifest: SpatialManifest;
} | {
    type: "step_started";
    stepId: string;
    tier: ExecutionTier;
    title: string;
    inputHandles: string[];
} | {
    type: "guardrail_triggered";
    stepId: string;
    decision: GuardrailDecision;
} | {
    type: "step_verified";
    stepId: string;
    outputHandle?: string;
    report: VerifierReport;
} | {
    type: "paused_on_error";
    frame: FailureFrame;
} | {
    type: "map_preview_ready";
    stepId: string;
    imagePath: string;
    specSummary?: string;
} | {
    type: "turn_completed";
    turnId: string;
    summary: string;
    activeHandles: string[];
};
export declare function parseEpsgCode(crsCode: string | null | undefined): number | undefined;
export declare function bboxesOverlap(a: [number, number, number, number], b: [number, number, number, number]): boolean;
export declare function buildSpatialManifest(handle: DatasetHandle): SpatialManifest;
export declare function computeCrossLayerWarningsMap(manifests: SpatialManifest[]): Map<string, string[]>;
export declare function buildSessionManifests(scope: SessionScope): SpatialManifest[];
export declare function evaluateSpatialPreflight(toolName: string, inputManifests: SpatialManifest[]): GuardrailDecision[];
export declare function verifyPostflightHandle(toolName: string, inputFeatureCount: number | undefined, outputManifest: SpatialManifest): VerifierReport;
/**
 * Session-scoped 3-layer Spatial Harness memory & lineage tracker.
 */
export declare class SpatialHarnessMemory {
    private readonly maxTurns;
    private readonly turnMemory;
    private readonly handleLineage;
    private failureFrame;
    getFailureFrame(): FailureFrame | undefined;
    getTurnMemory(): TurnMemoryEntry[];
    getHandleLineage(handleId: string): HandleLineage | undefined;
    getAllLineage(): HandleLineage[];
    serialize(): {
        version: 1;
        turnMemory: TurnMemoryEntry[];
        handleLineage: HandleLineage[];
        failureFrame?: FailureFrame;
    };
    restore(snapshot: {
        turnMemory?: TurnMemoryEntry[];
        handleLineage?: HandleLineage[];
        failureFrame?: FailureFrame;
    }): void;
    registerLineage(node: HandleLineage): void;
    recordFailure(frame: FailureFrame): void;
    clearFailure(): void;
    recordTurn(entry: TurnMemoryEntry): void;
    /**
     * Backtracks `handleLineage` from `targetHandle` in topological order,
     * automatically pruning failed/abandoned trial branches for GP compilation.
     */
    extractCleanLineageSteps(targetHandle: DatasetHandleId | string): HandleLineage[];
    /**
     * Formats 3-layer Spatial Harness context (Spatial Manifests + cross-layer
     * warnings + Turn Memory + active FailureFrame) for prompt injection.
     */
    formatPromptContext(scope: SessionScope): string;
}
//# sourceMappingURL=harness.d.ts.map