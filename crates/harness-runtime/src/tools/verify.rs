//! Tool #29: `verify_assert` — deterministic assertions over table profile metrics.

use std::collections::BTreeSet;
use std::fs;

use harness_core::{
    Completeness, Effect, ErrorCode, HarnessError, Permission, PortSpec, ResourceKind, RetryPolicy,
    Risk, TaskMode, ToolKind, ToolName, ToolSpec,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::registry::{PreparedCall, StagedOutcome, StagedOutput, StepContext, ToolExecutor};
use crate::tools::table::profile::TableProfileReport;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckRule {
    pub metric: String,
    #[serde(default)]
    pub field: Option<String>,
    pub op: String,
    pub value: f64,
    #[serde(default = "default_severity")]
    pub severity: String,
}

fn default_severity() -> String {
    "error".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckEvaluation {
    pub metric: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    pub op: String,
    pub expected: f64,
    pub actual: f64,
    pub severity: String,
    pub passed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VerificationReport {
    pub passed: bool,
    pub error_count: usize,
    pub warning_count: usize,
    pub checks: Vec<CheckEvaluation>,
}

pub struct VerifyAssertTool;

impl ToolExecutor for VerifyAssertTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("verify_assert").unwrap(),
            tool_version: 1,
            kind: ToolKind::Orchestration,
            title: "质量规则断言".into(),
            description: "按预设指标与比较符对数据画像进行确定性断言，区分错误与警告".into(),
            keywords: vec![
                "校验".into(),
                "断言".into(),
                "质检".into(),
                "verify".into(),
                "assert".into(),
            ],
            modes: [TaskMode::Spatial, TaskMode::General, TaskMode::Hybrid]
                .into_iter()
                .collect(),
            inputs: vec![PortSpec::single("profile", ResourceKind::Table)],
            outputs: vec![PortSpec::single("verification", ResourceKind::Verification)],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["checks"],
                "properties": {
                    "checks": { "type": "array" }
                }
            }),
            min_risk: Risk::L1,
            permissions: [Permission::WorkspaceRead, Permission::WorkspaceStage]
                .into_iter()
                .collect(),
            effect: Effect::StagedWrite,
            features: BTreeSet::new(),
            retry: RetryPolicy::IdempotentOnly,
        }
    }

    fn execute(
        &self,
        call: PreparedCall,
        ctx: &mut StepContext<'_>,
    ) -> Result<StagedOutcome, HarnessError> {
        ctx.check_cancelled()?;
        let profile_binding = call
            .input_bindings
            .get("profile")
            .and_then(|v| v.first())
            .ok_or_else(|| HarnessError::new(ErrorCode::PortMissing, "Missing 'profile' input"))?;

        let raw = fs::read_to_string(&profile_binding.path).map_err(|e| {
            HarnessError::new(ErrorCode::NotFound, format!("Read profile failed: {e}"))
        })?;
        let profile: TableProfileReport = serde_json::from_str(&raw).map_err(|e| {
            HarnessError::new(ErrorCode::InvalidParams, format!("Invalid profile JSON: {e}"))
        })?;

        let checks_val = call
            .call
            .params
            .get("checks")
            .cloned()
            .unwrap_or(Value::Array(vec![]));
        let rules: Vec<CheckRule> = serde_json::from_value(checks_val).map_err(|e| {
            HarnessError::new(ErrorCode::InvalidParams, format!("Invalid checks array: {e}"))
        })?;

        let mut evaluations = Vec::with_capacity(rules.len());
        let mut error_count = 0usize;
        let mut warning_count = 0usize;

        for rule in rules {
            let actual = match rule.metric.as_str() {
                "rowCount" => profile.row_count as f64,
                "missing" => {
                    let fname = rule.field.as_deref().ok_or_else(|| {
                        HarnessError::new(
                            ErrorCode::InvalidParams,
                            "Metric 'missing' requires 'field'",
                        )
                    })?;
                    let fp = profile.fields.get(fname).ok_or_else(|| {
                        HarnessError::new(
                            ErrorCode::InvalidParams,
                            format!("Field '{fname}' not found in profile"),
                        )
                    })?;
                    fp.missing as f64
                }
                "distinct" => {
                    let fname = rule.field.as_deref().ok_or_else(|| {
                        HarnessError::new(
                            ErrorCode::InvalidParams,
                            "Metric 'distinct' requires 'field'",
                        )
                    })?;
                    let fp = profile.fields.get(fname).ok_or_else(|| {
                        HarnessError::new(
                            ErrorCode::InvalidParams,
                            format!("Field '{fname}' not found in profile"),
                        )
                    })?;
                    fp.distinct_count as f64
                }
                other => {
                    return Err(HarnessError::new(
                        ErrorCode::InvalidParams,
                        format!("Unsupported verification metric '{other}'"),
                    ));
                }
            };

            let passed = match rule.op.as_str() {
                "eq" => (actual - rule.value).abs() < 1e-9,
                "ne" => (actual - rule.value).abs() >= 1e-9,
                "gt" => actual > rule.value,
                "gte" => actual >= rule.value,
                "lt" => actual < rule.value,
                "lte" => actual <= rule.value,
                other => {
                    return Err(HarnessError::new(
                        ErrorCode::InvalidParams,
                        format!("Unsupported comparison op '{other}'"),
                    ));
                }
            };

            if !passed {
                if rule.severity == "warning" {
                    warning_count += 1;
                } else {
                    error_count += 1;
                }
            }

            evaluations.push(CheckEvaluation {
                metric: rule.metric,
                field: rule.field,
                op: rule.op,
                expected: rule.value,
                actual,
                severity: rule.severity,
                passed,
            });
        }

        let overall_passed = error_count == 0;
        let report = VerificationReport {
            passed: overall_passed,
            error_count,
            warning_count,
            checks: evaluations,
        };
        let bytes = serde_json::to_vec_pretty(&report).unwrap();
        let out_name = "verification.json";
        ctx.write_staged_bytes(out_name, &bytes)?;

        let summary = if overall_passed {
            format!(
                "Verification passed ({} checks, {} warning(s))",
                report.checks.len(),
                warning_count
            )
        } else {
            format!(
                "Verification failed ({} error(s), {} warning(s))",
                error_count, warning_count
            )
        };

        Ok(StagedOutcome {
            outputs: vec![StagedOutput {
                port: "verification".to_string(),
                kind: ResourceKind::Verification,
                label: "verification.json".to_string(),
                relative_path: out_name.to_string(),
                completeness: Completeness::Full,
                metadata: serde_json::to_value(&report).unwrap(),
            }],
            summary,
            warnings: if warning_count > 0 {
                vec![format!("{warning_count} verification warning(s)")]
            } else {
                vec![]
            },
            diagnostics: serde_json::to_value(&report).unwrap(),
            verification_passed: Some(overall_passed),
        })
    }
}
