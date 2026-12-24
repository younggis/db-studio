//! Tier 3 Sandboxed Micro-Operator evaluator.
//!
//! Allows the AI agent to synthesize custom per-feature spatial scoring,
//! classification, and filtering algorithms from user natural language without
//! requiring Python, arbitrary shell execution, or filesystem/network access.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

pub const MAX_MICRO_OP_RULES: usize = 64;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GeometryMetrics {
    #[serde(default)]
    pub area: f64,
    #[serde(default)]
    pub perimeter: f64,
    #[serde(default)]
    pub length: f64,
    #[serde(default)]
    pub vertex_count: usize,
}

impl GeometryMetrics {
    /// Isoperimetric slenderness ratio: `perimeter^2 / (4 * pi * area)`.
    /// A perfect circle has ratio 1.0; elongated strips have high values (e.g. > 3.0).
    pub fn slenderness(&self) -> f64 {
        if self.area <= 1e-9 || self.perimeter <= 0.0 {
            return 0.0;
        }
        (self.perimeter * self.perimeter) / (4.0 * std::f64::consts::PI * self.area)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MicroOpRule {
    /// Adds `delta` when `field` satisfies comparison against `threshold`.
    ThresholdBonus {
        field: String,
        op: String, // "gt" | "gte" | "lt" | "lte" | "eq"
        threshold: f64,
        delta: f64,
    },
    /// Piecewise linear decay: full `max_points` up to `full_score_within`,
    /// then loses `decay_per_step` for each `step_size` beyond it (floored at 0).
    LinearDecay {
        field: String,
        full_score_within: f64,
        step_size: f64,
        decay_per_step: f64,
        max_points: f64,
    },
    /// Adds `delta` (typically negative) when geometry slenderness exceeds `max_ratio`.
    SlendernessPenalty {
        max_ratio: f64,
        delta: f64,
    },
    /// Adds `delta` when string attribute matches (case-insensitive substring or exact).
    CategoryMatch {
        field: String,
        expected: String,
        exact: bool,
        delta: f64,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MicroOpSpec {
    pub name: String,
    pub output_field: String,
    #[serde(default)]
    pub base_value: f64,
    #[serde(default)]
    pub rules: Vec<MicroOpRule>,
    #[serde(default)]
    pub clamp_min: Option<f64>,
    #[serde(default)]
    pub clamp_max: Option<f64>,
    #[serde(default)]
    pub keep_min_value: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MicroOpFeatureResult {
    pub value: f64,
    pub keep: bool,
}

pub fn validate_micro_op_spec(spec: &MicroOpSpec) -> Result<(), String> {
    if spec.output_field.trim().is_empty() {
        return Err("微算子必须指定 outputField。".into());
    }
    if spec.rules.is_empty() {
        return Err("微算子至少需要一条计算规则（rules）。".into());
    }
    if spec.rules.len() > MAX_MICRO_OP_RULES {
        return Err(format!("微算子规则数超过安全上限（{}）。", MAX_MICRO_OP_RULES));
    }
    for rule in &spec.rules {
        if let MicroOpRule::LinearDecay { step_size, .. } = rule {
            if *step_size <= 0.0 || !step_size.is_finite() {
                return Err("LinearDecay 规则的 stepSize 必须为正数。".into());
            }
        }
    }
    Ok(())
}

fn resolve_numeric_field(field: &str, attrs: &Map<String, Value>, geom: &GeometryMetrics) -> Option<f64> {
    match field {
        "$area" => Some(geom.area),
        "$perimeter" => Some(geom.perimeter),
        "$length" => Some(geom.length),
        "$slenderness" => Some(geom.slenderness()),
        "$vertex_count" => Some(geom.vertex_count as f64),
        _ => attrs.get(field).and_then(|v| match v {
            Value::Number(n) => n.as_f64(),
            Value::String(s) => s.trim().parse::<f64>().ok(),
            _ => None,
        }),
    }
}

pub fn evaluate_micro_op_feature(
    spec: &MicroOpSpec,
    attrs: &Map<String, Value>,
    geom: &GeometryMetrics,
) -> Result<MicroOpFeatureResult, String> {
    let mut score = spec.base_value;

    for rule in &spec.rules {
        match rule {
            MicroOpRule::ThresholdBonus {
                field,
                op,
                threshold,
                delta,
            } => {
                if let Some(val) = resolve_numeric_field(field, attrs, geom) {
                    let matched = match op.as_str() {
                        "gt" => val > *threshold,
                        "gte" => val >= *threshold,
                        "lt" => val < *threshold,
                        "lte" => val <= *threshold,
                        "eq" => (val - *threshold).abs() < 1e-9,
                        _ => false,
                    };
                    if matched {
                        score += *delta;
                    }
                }
            }
            MicroOpRule::LinearDecay {
                field,
                full_score_within,
                step_size,
                decay_per_step,
                max_points,
            } => {
                if let Some(val) = resolve_numeric_field(field, attrs, geom) {
                    let earned = if val <= *full_score_within {
                        *max_points
                    } else {
                        let excess = val - *full_score_within;
                        let steps = (excess / *step_size).ceil();
                        (*max_points - steps * *decay_per_step).max(0.0)
                    };
                    score += earned;
                }
            }
            MicroOpRule::SlendernessPenalty { max_ratio, delta } => {
                if geom.slenderness() > *max_ratio {
                    score += *delta;
                }
            }
            MicroOpRule::CategoryMatch {
                field,
                expected,
                exact,
                delta,
            } => {
                if let Some(raw) = attrs.get(field).and_then(|v| v.as_str()) {
                    let a = raw.trim().to_ascii_lowercase();
                    let b = expected.trim().to_ascii_lowercase();
                    let matched = if *exact { a == b } else { a.contains(&b) };
                    if matched {
                        score += *delta;
                    }
                }
            }
        }
    }

    if !score.is_finite() {
        return Err("微算子计算产生非有限数值（NaN/Infinity）。".into());
    }
    if let Some(min) = spec.clamp_min {
        score = score.max(min);
    }
    if let Some(max) = spec.clamp_max {
        score = score.min(max);
    }
    let keep = spec.keep_min_value.map(|min| score >= min).unwrap_or(true);
    Ok(MicroOpFeatureResult { value: score, keep })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn evaluates_parcel_suitability_decay_and_slenderness_penalty() {
        let spec = MicroOpSpec {
            name: "地块适宜性打分".into(),
            output_field: "suitability_score".into(),
            base_value: 40.0,
            rules: vec![
                MicroOpRule::LinearDecay {
                    field: "dist_metro_m".into(),
                    full_score_within: 500.0,
                    step_size: 100.0,
                    decay_per_step: 5.0,
                    max_points: 40.0,
                },
                MicroOpRule::SlendernessPenalty {
                    max_ratio: 3.0,
                    delta: -20.0,
                },
            ],
            clamp_min: Some(0.0),
            clamp_max: Some(100.0),
            keep_min_value: Some(60.0),
        };
        validate_micro_op_spec(&spec).expect("valid spec");

        // Compact parcel 450m from metro: 40 base + 40 metro = 80 -> keep
        let mut attrs = Map::new();
        attrs.insert("dist_metro_m".into(), json!(450.0));
        let compact = GeometryMetrics { area: 10_000.0, perimeter: 400.0, length: 0.0, vertex_count: 5 };
        let res1 = evaluate_micro_op_feature(&spec, &attrs, &compact).unwrap();
        assert_eq!(res1.value, 80.0);
        assert!(res1.keep);

        // Elongated strip 700m from metro: 40 base + (40 - 2*5 = 30) - 20 slenderness = 50 -> filtered out
        attrs.insert("dist_metro_m".into(), json!(700.0));
        let strip = GeometryMetrics { area: 1_000.0, perimeter: 400.0, length: 0.0, vertex_count: 5 };
        let res2 = evaluate_micro_op_feature(&spec, &attrs, &strip).unwrap();
        assert_eq!(res2.value, 50.0);
        assert!(!res2.keep);
    }
}
