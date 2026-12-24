/**
 * Tier 3 Sandboxed Micro-Operator evaluator.
 * Aligned 1-to-1 with `crates/gis-agent/src/micro_op.rs`.
 * Zero eval/Function, zero FS/network access, bounded rule count, NaN guard.
 */
export declare const MAX_MICRO_OP_RULES = 64;
export interface GeometryMetrics {
    area: number;
    perimeter: number;
    length: number;
    vertexCount: number;
}
export declare function computeSlenderness(geom: GeometryMetrics): number;
export type MicroOpRule = {
    kind: "threshold_bonus";
    field: string;
    op: "gt" | "gte" | "lt" | "lte" | "eq";
    threshold: number;
    delta: number;
} | {
    kind: "linear_decay";
    field: string;
    fullScoreWithin: number;
    stepSize: number;
    decayPerStep: number;
    maxPoints: number;
} | {
    kind: "slenderness_penalty";
    maxRatio: number;
    delta: number;
} | {
    kind: "category_match";
    field: string;
    expected: string;
    exact: boolean;
    delta: number;
};
export interface MicroOpSpec {
    name: string;
    outputField: string;
    baseValue: number;
    rules: MicroOpRule[];
    clampMin?: number;
    clampMax?: number;
    keepMinValue?: number;
}
export interface MicroOpFeatureResult {
    value: number;
    keep: boolean;
}
export declare function validateMicroOpSpec(spec: MicroOpSpec): void;
export declare function evaluateMicroOpFeature(spec: MicroOpSpec, attrs: Record<string, unknown>, geom: GeometryMetrics): MicroOpFeatureResult;
//# sourceMappingURL=micro-op.d.ts.map