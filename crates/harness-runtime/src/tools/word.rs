//! Tool #24: `doc_create_word` — pure-Rust OOXML `.docx` report generator with placeholder
//! validation (missing placeholders block publish) and post-write readback verification.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;

use harness_core::{
    Completeness, Effect, ErrorCode, HarnessError, Permission, PortSpec, ResourceKind, RetryPolicy,
    Risk, TaskMode, ToolKind, ToolName, ToolSpec,
};
use serde_json::{json, Value};

use crate::registry::{PreparedCall, StagedOutcome, StagedOutput, StepContext, ToolExecutor};
use crate::tools::report::escape_html;
use crate::zip_util::{read_zip_bytes, write_zip_bytes, ZipEntry, ZipExtractLimits};

pub struct DocCreateWordTool;

impl ToolExecutor for DocCreateWordTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("doc_create_word").unwrap(),
            tool_version: 1,
            kind: ToolKind::Data,
            title: "生成 Word (.docx) 报告".into(),
            description: "基于模板占位符、表格与图像引用生成标准 OOXML Word 报告，缺失占位符阻止发布并执行回读验证".into(),
            keywords: vec!["word".into(), "docx".into(), "报告".into(), "文档".into()],
            modes: [TaskMode::Spatial, TaskMode::General, TaskMode::Hybrid]
                .into_iter()
                .collect(),
            inputs: vec![
                PortSpec::optional("template", ResourceKind::Document),
                PortSpec::many("tables", [ResourceKind::Table], 0, 10),
                PortSpec::many("images", [ResourceKind::Image, ResourceKind::Map], 0, 10),
            ],
            outputs: vec![PortSpec::single("report", ResourceKind::Report)],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["title"],
                "properties": {
                    "title": { "type": "string" },
                    "filename": { "type": "string" },
                    "templateText": { "type": "string" },
                    "placeholders": { "type": "object" },
                    "sections": { "type": "array" }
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
        let title = call.call.params["title"].as_str().unwrap_or("报告");
        let filename = call
            .call
            .params
            .get("filename")
            .and_then(Value::as_str)
            .filter(|s| s.ends_with(".docx"))
            .unwrap_or("report.docx");

        // Resolve template text from bound template file or inline param
        let mut body_text = if let Some(tpl) = call.input_bindings.get("template").and_then(|v| v.first()) {
            fs::read_to_string(&tpl.path).map_err(|e| {
                HarnessError::new(ErrorCode::NotFound, format!("Failed to read Word template: {e}"))
            })?
        } else {
            call.call
                .params
                .get("templateText")
                .and_then(Value::as_str)
                .unwrap_or("{{title}}")
                .to_string()
        };

        let mut placeholder_map: BTreeMap<String, String> = BTreeMap::new();
        placeholder_map.insert("title".to_string(), title.to_string());
        if let Some(obj) = call.call.params.get("placeholders").and_then(Value::as_object) {
            for (k, v) in obj {
                let s = match v {
                    Value::String(st) => st.clone(),
                    other => other.to_string(),
                };
                placeholder_map.insert(k.clone(), s);
            }
        }

        // Replace {{key}} placeholders and verify ZERO unresolved placeholders remain!
        for (k, v) in &placeholder_map {
            let needle = format!("{{{{{k}}}}}");
            body_text = body_text.replace(&needle, v);
        }
        if let Some(start) = body_text.find("{{") {
            if let Some(end) = body_text[start + 2..].find("}}") {
                let missing = &body_text[start + 2..start + 2 + end];
                return Err(HarnessError::new(
                    ErrorCode::VerifyFailed,
                    format!("Word template has unresolved placeholder '{{{{{missing}}}}}'"),
                ));
            }
        }

        // Build paragraphs from template text + sections + table/image references
        let mut paragraphs: Vec<String> = Vec::new();
        paragraphs.push(title.to_string());
        for line in body_text.lines() {
            if !line.trim().is_empty() && line.trim() != title {
                paragraphs.push(line.to_string());
            }
        }
        if let Some(sections) = call.call.params.get("sections").and_then(Value::as_array) {
            for sec in sections {
                if let Some(s) = sec.as_str() {
                    paragraphs.push(s.to_string());
                }
            }
        }

        let mut table_refs = Vec::new();
        if let Some(tables) = call.input_bindings.get("tables") {
            for tb in tables {
                table_refs.push(tb.resource_id.clone());
                paragraphs.push(format!("[Table Reference: {} ({})]", tb.label, tb.resource_id));
            }
        }
        let mut image_refs = Vec::new();
        if let Some(images) = call.input_bindings.get("images") {
            for img in images {
                image_refs.push(img.resource_id.clone());
                paragraphs.push(format!("[Image Reference: {} ({})]", img.label, img.resource_id));
            }
        }

        let docx_bytes = build_minimal_docx(&paragraphs)?;

        // Mandatory post-write readback verification
        let readback = read_zip_bytes(&docx_bytes, ZipExtractLimits::default())?;
        let doc_xml = readback
            .iter()
            .find(|e| e.name == "word/document.xml")
            .ok_or_else(|| {
                HarnessError::new(ErrorCode::VerifyFailed, "DOCX readback missing word/document.xml")
            })?;
        let xml_str = std::str::from_utf8(&doc_xml.data).map_err(|_| {
            HarnessError::new(ErrorCode::VerifyFailed, "DOCX word/document.xml is not valid UTF-8")
        })?;
        if !xml_str.contains(&escape_html(title)) {
            return Err(HarnessError::new(
                ErrorCode::VerifyFailed,
                "DOCX readback failed to verify title content",
            ));
        }

        ctx.write_staged_bytes(filename, &docx_bytes)?;

        Ok(StagedOutcome {
            outputs: vec![StagedOutput {
                port: "report".into(),
                kind: ResourceKind::Report,
                label: filename.to_string(),
                relative_path: filename.to_string(),
                completeness: Completeness::Full,
                metadata: json!({
                    "format": "docx",
                    "title": title,
                    "paragraphCount": paragraphs.len(),
                    "tableRefs": table_refs,
                    "imageRefs": image_refs,
                    "sizeBytes": docx_bytes.len(),
                    "readbackVerified": true,
                }),
            }],
            summary: format!("Generated verified Word report '{filename}' ({} paragraphs)", paragraphs.len()),
            warnings: vec![],
            diagnostics: json!({ "paragraphCount": paragraphs.len(), "readbackVerified": true }),
            verification_passed: None,
        })
    }
}

fn build_minimal_docx(paragraphs: &[String]) -> Result<Vec<u8>, HarnessError> {
    let mut body_xml = String::new();
    for p in paragraphs {
        body_xml.push_str("<w:p><w:r><w:t xml:space=\"preserve\">");
        body_xml.push_str(&escape_html(p));
        body_xml.push_str("</w:t></w:r></w:p>");
    }

    let document_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body>{body_xml}<w:sectPr/></w:body>
</w:document>"#
    );

    let content_types = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>
</Types>"#;

    let rels = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>
</Relationships>"#;

    write_zip_bytes(&[
        ZipEntry {
            name: "[Content_Types].xml".into(),
            data: content_types.as_bytes().to_vec(),
        },
        ZipEntry {
            name: "_rels/.rels".into(),
            data: rels.as_bytes().to_vec(),
        },
        ZipEntry {
            name: "word/document.xml".into(),
            data: document_xml.as_bytes().to_vec(),
        },
    ])
}
