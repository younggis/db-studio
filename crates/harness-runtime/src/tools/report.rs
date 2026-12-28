//! Tool #25: `doc_create_html` — offline self-contained HTML QA report with strict HTML escaping
//! and zero external scripts.

use std::collections::BTreeSet;
use std::fs;

use harness_core::{
    Completeness, Effect, ErrorCode, HarnessError, Permission, PortSpec, ResourceKind, RetryPolicy,
    Risk, TaskMode, ToolKind, ToolName, ToolSpec,
};
use serde_json::{json, Value};

use crate::registry::{PreparedCall, StagedOutcome, StagedOutput, StepContext, ToolExecutor};
use crate::tools::table::profile::TableProfileReport;
use crate::tools::verify::VerificationReport;

pub struct DocCreateHtmlTool;

impl ToolExecutor for DocCreateHtmlTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("doc_create_html").unwrap(),
            tool_version: 1,
            kind: ToolKind::Data,
            title: "生成 HTML 质检报告".into(),
            description: "基于数据画像与校验结果生成离线自包含 HTML 报告（自动转义，禁用外部脚本）".into(),
            keywords: vec![
                "报告".into(),
                "html".into(),
                "质检".into(),
                "report".into(),
                "doc".into(),
            ],
            modes: [TaskMode::Spatial, TaskMode::General, TaskMode::Hybrid]
                .into_iter()
                .collect(),
            inputs: vec![
                PortSpec::single("profile", ResourceKind::Table),
                PortSpec::optional("checks", ResourceKind::Verification),
            ],
            outputs: vec![PortSpec::single("report", ResourceKind::Report)],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "title": { "type": "string" }
                }
            }),
            min_risk: Risk::L2,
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

        let profile: TableProfileReport =
            serde_json::from_str(&fs::read_to_string(&profile_binding.path).map_err(|e| {
                HarnessError::new(ErrorCode::NotFound, format!("Read profile failed: {e}"))
            })?)
            .map_err(|e| {
                HarnessError::new(ErrorCode::InvalidParams, format!("Parse profile: {e}"))
            })?;

        let verification: Option<VerificationReport> = match call
            .input_bindings
            .get("checks")
            .and_then(|v| v.first())
        {
            Some(b) => {
                let raw = fs::read_to_string(&b.path).map_err(|e| {
                    HarnessError::new(ErrorCode::NotFound, format!("Read checks failed: {e}"))
                })?;
                Some(serde_json::from_str(&raw).map_err(|e| {
                    HarnessError::new(ErrorCode::InvalidParams, format!("Parse checks: {e}"))
                })?)
            }
            None => None,
        };

        let title = call
            .call
            .params
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("Spatial Harness 质检报告");

        let mut html = String::new();
        html.push_str("<!DOCTYPE html><html lang=\"zh-CN\"><head><meta charset=\"utf-8\">");
        html.push_str(&format!("<title>{}</title>", escape_html(title)));
        html.push_str(
            "<style>body{font-family:system-ui,-apple-system,sans-serif;margin:24px;color:#1f2937;background:#f8fafc}\
             .card{background:#fff;border:1px solid #e2e8f0;border-radius:8px;padding:16px;margin-bottom:16px}\
             table{width:100%;border-collapse:collapse;margin-top:8px}th,td{border:1px solid #e2e8f0;padding:8px;text-align:left}\
             th{background:#f1f5f9}.pass{color:#15803d;font-weight:600}.warn{color:#b45309;font-weight:600}.fail{color:#b91c1c;font-weight:600}</style>",
        );
        html.push_str("</head><body>");
        html.push_str(&format!("<h1>{}</h1>", escape_html(title)));

        html.push_str("<div class=\"card\"><h2>数据概览</h2>");
        html.push_str(&format!(
            "<p>总行数：<strong>{}</strong> · 字段数：<strong>{}</strong></p>",
            profile.row_count,
            profile.fields.len()
        ));
        html.push_str("<table><thead><tr><th>字段</th><th>推断类型</th><th>非空数</th><th>缺失数</th><th>去重数</th></tr></thead><tbody>");
        for (name, fp) in &profile.fields {
            html.push_str(&format!(
                "<tr><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>",
                escape_html(name),
                escape_html(&fp.inferred_type),
                fp.non_null,
                fp.missing,
                fp.distinct_count
            ));
        }
        html.push_str("</tbody></table></div>");

        if let Some(v) = &verification {
            html.push_str("<div class=\"card\"><h2>规则校验</h2>");
            html.push_str(&format!(
                "<p>状态：<span class=\"{}\">{}</span> · 错误：{} · 警告：{}</p>",
                if v.passed { "pass" } else { "fail" },
                if v.passed { "通过" } else { "失败" },
                v.error_count,
                v.warning_count
            ));
            html.push_str("<table><thead><tr><th>指标</th><th>字段</th><th>规则</th><th>实际值</th><th>级别</th><th>结果</th></tr></thead><tbody>");
            for c in &v.checks {
                let cls = if c.passed {
                    "pass"
                } else if c.severity == "warning" {
                    "warn"
                } else {
                    "fail"
                };
                html.push_str(&format!(
                    "<tr><td>{}</td><td>{}</td><td>{} {}</td><td>{}</td><td>{}</td><td class=\"{}\">{}</td></tr>",
                    escape_html(&c.metric),
                    escape_html(c.field.as_deref().unwrap_or("-")),
                    escape_html(&c.op),
                    c.expected,
                    c.actual,
                    escape_html(&c.severity),
                    cls,
                    if c.passed { "PASS" } else { "FAIL" }
                ));
            }
            html.push_str("</tbody></table></div>");
        }

        html.push_str("</body></html>");

        let out_name = "report.html";
        ctx.write_staged_bytes(out_name, html.as_bytes())?;

        Ok(StagedOutcome {
            outputs: vec![StagedOutput {
                port: "report".to_string(),
                kind: ResourceKind::Report,
                label: out_name.to_string(),
                relative_path: out_name.to_string(),
                completeness: Completeness::Full,
                metadata: json!({
                    "title": title,
                    "rowCount": profile.row_count,
                    "sizeBytes": html.len(),
                }),
            }],
            summary: format!("Generated self-contained HTML report '{}'", title),
            warnings: vec![],
            diagnostics: json!({ "bytes": html.len() }),
            verification_passed: None,
        })
    }
}

pub fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}
