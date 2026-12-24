/**
 * Tier 3 Sandboxed Micro-Operator evaluator.
 * Aligned 1-to-1 with `crates/gis-agent/src/micro_op.rs`.
 * Zero eval/Function, zero FS/network access, bounded rule count, NaN guard.
 */

export const MAX_MICRO_OP_RULES = 64;

export interface GeometryMetrics {
  area: number;
  perimeter: number;
  length: number;
  vertexCount: number;
}

export function computeSlenderness(geom: GeometryMetrics): number {
  if (geom.area <= 1e-9 || geom.perimeter <= 0) return 0;
  return (geom.perimeter * geom.perimeter) / (4 * Math.PI * geom.area);
}

export type MicroOpRule =
  | {
      kind: "threshold_bonus";
      field: string;
      op: "gt" | "gte" | "lt" | "lte" | "eq";
      threshold: number;
      delta: number;
    }
  | {
      kind: "linear_decay";
      field: string;
      fullScoreWithin: number;
      stepSize: number;
      decayPerStep: number;
      maxPoints: number;
    }
  | {
      kind: "slenderness_penalty";
      maxRatio: number;
      delta: number;
    }
  | {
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

export function validateMicroOpSpec(spec: MicroOpSpec): void {
  if (!spec.outputField?.trim()) {
    throw new Error("微算子必须指定 outputField。");
  }
  if (!Array.isArray(spec.rules) || spec.rules.length === 0) {
    throw new Error("微算子至少需要一条计算规则（rules）。");
  }
  if (spec.rules.length > MAX_MICRO_OP_RULES) {
    throw new Error(`微算子规则数超过安全上限（${MAX_MICRO_OP_RULES}）。`);
  }
  for (const rule of spec.rules) {
    if (rule.kind === "linear_decay" && (!Number.isFinite(rule.stepSize) || rule.stepSize <= 0)) {
      throw new Error("linear_decay 规则的 stepSize 必须为正数。");
    }
  }
}

function resolveNumericField(
  field: string,
  attrs: Record<string, unknown>,
  geom: GeometryMetrics,
): number | undefined {
  switch (field) {
    case "$area": return geom.area;
    case "$perimeter": return geom.perimeter;
    case "$length": return geom.length;
    case "$slenderness": return computeSlenderness(geom);
    case "$vertex_count": return geom.vertexCount;
    default: {
      const raw = attrs[field];
      if (typeof raw === "number" && Number.isFinite(raw)) return raw;
      if (typeof raw === "string" && raw.trim()) {
        const parsed = Number(raw.trim());
        if (Number.isFinite(parsed)) return parsed;
      }
      return undefined;
    }
  }
}

export function evaluateMicroOpFeature(
  spec: MicroOpSpec,
  attrs: Record<string, unknown>,
  geom: GeometryMetrics,
): MicroOpFeatureResult {
  let score = spec.baseValue;

  for (const rule of spec.rules) {
    switch (rule.kind) {
      case "threshold_bonus": {
        const val = resolveNumericField(rule.field, attrs, geom);
        if (val === undefined) break;
        const matched =
          (rule.op === "gt" && val > rule.threshold) ||
          (rule.op === "gte" && val >= rule.threshold) ||
          (rule.op === "lt" && val < rule.threshold) ||
          (rule.op === "lte" && val <= rule.threshold) ||
          (rule.op === "eq" && Math.abs(val - rule.threshold) < 1e-9);
        if (matched) score += rule.delta;
        break;
      }
      case "linear_decay": {
        const val = resolveNumericField(rule.field, attrs, geom);
        if (val === undefined) break;
        const earned = val <= rule.fullScoreWithin
          ? rule.maxPoints
          : Math.max(0, rule.maxPoints - Math.ceil((val - rule.fullScoreWithin) / rule.stepSize) * rule.decayPerStep);
        score += earned;
        break;
      }
      case "slenderness_penalty": {
        if (computeSlenderness(geom) > rule.maxRatio) {
          score += rule.delta;
        }
        break;
      }
      case "category_match": {
        const raw = attrs[rule.field];
        if (typeof raw !== "string") break;
        const a = raw.trim().toLowerCase();
        const b = rule.expected.trim().toLowerCase();
        if (rule.exact ? a === b : a.includes(b)) {
          score += rule.delta;
        }
        break;
      }
    }
  }

  if (!Number.isFinite(score)) {
    throw new Error("微算子计算产生非有限数值（NaN/Infinity）。");
  }
  if (typeof spec.clampMin === "number") score = Math.max(spec.clampMin, score);
  if (typeof spec.clampMax === "number") score = Math.min(spec.clampMax, score);
  const keep = typeof spec.keepMinValue === "number" ? score >= spec.keepMinValue : true;
  return { value: score, keep };
}
