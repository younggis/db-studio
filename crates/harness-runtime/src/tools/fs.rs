//! Tools #04–#09: Filesystem inspection, search, read, staged write, and safe ZIP archive tools.
//!
//! - #04 `fs_list` (L1): list directory entries within workspace grant
//! - #05 `fs_glob` (L1): glob files with composite GIS dataset (.shp/.tab) grouping
//! - #06 `fs_search` (L1): literal or regex text search with truncation cap
//! - #07 `fs_read` (L1): line-ranged UTF-8 text file reader with completeness tracking
//! - #08 `fs_write` (L2): staged-only file writer (rejects absolute paths and `..`)
//! - #09 `fs_archive` (L2): create or safely extract ZIP archives with budget & traversal protection

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

use glob::Pattern;
use harness_core::{
    Completeness, Effect, ErrorCode, HarnessError, Permission, PortSpec, ResourceKind, RetryPolicy,
    Risk, TaskMode, ToolKind, ToolName, ToolSpec,
};
use regex::RegexBuilder;
use serde_json::{json, Value};

use crate::registry::{PreparedCall, StagedOutcome, StagedOutput, StepContext, ToolExecutor};
use crate::tools::table::csv_util::TableRow;
use crate::workspace::Workspace;
use crate::zip_util::{read_zip_bytes, write_zip_bytes, ZipEntry, ZipExtractLimits};

/// Registers Tools #04–#09 (`fs_list`, `fs_glob`, `fs_search`, `fs_read`, `fs_write`, `fs_archive`).
pub fn register_fs_tools(registry: &mut crate::registry::ToolRegistry) -> Result<(), HarnessError> {
    registry.register(FsListTool)?;
    registry.register(FsGlobTool)?;
    registry.register(FsSearchTool)?;
    registry.register(FsReadTool)?;
    registry.register(FsWriteTool)?;
    registry.register(FsArchiveTool)?;
    Ok(())
}

fn write_ndjson_table(
    path: &Path,
    columns: &[&str],
    source_format: &str,
    rows: &[BTreeMap<String, Value>],
) -> Result<u64, HarnessError> {
    let f = File::create(path).map_err(|e| {
        HarnessError::new(
            ErrorCode::InternalError,
            format!("Failed to create table artifact: {e}"),
        )
    })?;
    let mut writer = BufWriter::with_capacity(64 * 1024, f);
    let header_line = serde_json::to_string(&json!({
        "__tableHeader": true,
        "columns": columns,
        "textColumns": [],
        "sourceFormat": source_format,
    }))
    .unwrap();
    writeln!(writer, "{header_line}").map_err(|e| {
        HarnessError::new(ErrorCode::InternalError, format!("Write header failed: {e}"))
    })?;
    let mut total_bytes = (header_line.len() + 1) as u64;

    for (idx, values) in rows.iter().enumerate() {
        let row = TableRow {
            source_row: (idx + 1) as u64,
            values: values.clone(),
        };
        let line = serde_json::to_string(&row).unwrap();
        writeln!(writer, "{line}").map_err(|e| {
            HarnessError::new(ErrorCode::InternalError, format!("Write row failed: {e}"))
        })?;
        total_bytes += (line.len() + 1) as u64;
    }

    writer.flush().map_err(|e| {
        HarnessError::new(ErrorCode::InternalError, format!("Flush table failed: {e}"))
    })?;
    Ok(total_bytes)
}

fn normalize_rel_path(root: &Path, path: &Path) -> String {
    let rel = path.strip_prefix(root).unwrap_or(path);
    rel.to_string_lossy().replace('\\', "/")
}

#[derive(Debug, Clone)]
struct WalkEntry {
    abs_path: PathBuf,
    rel_path: String,
    name: String,
    size_bytes: u64,
    is_dir: bool,
}

fn walk_grant_dir(
    root: &Path,
    current: &Path,
    depth: usize,
    max_depth: usize,
    grant: &crate::workspace::Grant,
    ctx: &StepContext<'_>,
    out: &mut Vec<WalkEntry>,
    skipped_warnings: &mut Vec<String>,
) -> Result<(), HarnessError> {
    ctx.check_cancelled()?;
    if depth > max_depth {
        return Ok(());
    }
    let read_dir = fs::read_dir(current).map_err(|e| {
        HarnessError::new(
            ErrorCode::InternalError,
            format!("Failed to read directory: {e}"),
        )
    })?;
    let mut children: Vec<PathBuf> = read_dir.flatten().map(|e| e.path()).collect();
    children.sort();

    for child in children {
        ctx.check_cancelled()?;
        let validated = match Workspace::validate_path_in_grant(&child, grant) {
            Ok(p) => p,
            Err(err) => {
                skipped_warnings.push(format!(
                    "Skipped inaccessible entry '{}': {}",
                    child.file_name().unwrap_or_default().to_string_lossy(),
                    err.message
                ));
                continue;
            }
        };
        let meta = match fs::metadata(&validated) {
            Ok(m) => m,
            Err(_) => continue,
        };
        let is_dir = meta.is_dir();
        let size_bytes = if is_dir { 0 } else { meta.len() };
        let rel_path = normalize_rel_path(root, &validated);
        let name = validated
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();

        out.push(WalkEntry {
            abs_path: validated.clone(),
            rel_path,
            name,
            size_bytes,
            is_dir,
        });

        if is_dir && depth < max_depth {
            walk_grant_dir(
                root,
                &validated,
                depth + 1,
                max_depth,
                grant,
                ctx,
                out,
                skipped_warnings,
            )?;
        }
    }
    Ok(())
}

// ============================================================================
// Tool #04: fs_list (L1)
// ============================================================================

pub struct FsListTool;

impl ToolExecutor for FsListTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("fs_list").unwrap(),
            tool_version: 1,
            kind: ToolKind::Data,
            title: "列出目录文件".into(),
            description: "在已授权工作区目录内列出文件与子目录（受深度与分页约束）".into(),
            keywords: vec![
                "目录".into(),
                "文件列表".into(),
                "list".into(),
                "ls".into(),
                "directory".into(),
            ],
            modes: [TaskMode::Spatial, TaskMode::General, TaskMode::Hybrid]
                .into_iter()
                .collect(),
            inputs: vec![PortSpec::single("directory", ResourceKind::Directory)],
            outputs: vec![PortSpec::single("files", ResourceKind::Table)],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "maxDepth": { "type": "integer", "minimum": 1 },
                    "offset": { "type": "integer", "minimum": 0 },
                    "limit": { "type": "integer", "minimum": 1 }
                }
            }),
            min_risk: Risk::L1,
            permissions: [Permission::WorkspaceRead].into_iter().collect(),
            effect: Effect::Read,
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
        let dir_binding = call
            .input_bindings
            .get("directory")
            .and_then(|v| v.first())
            .ok_or_else(|| {
                HarnessError::new(ErrorCode::PortMissing, "Missing 'directory' input")
            })?;

        let root = Workspace::validate_path_in_grant(&dir_binding.path, ctx.grant)?;
        if !root.is_dir() {
            return Err(HarnessError::new(
                ErrorCode::TypeMismatch,
                "Bound 'directory' resource is not a directory",
            ));
        }

        let max_depth = call
            .call
            .params
            .get("maxDepth")
            .and_then(Value::as_u64)
            .map(|v| v as usize)
            .unwrap_or(4);
        let offset = call
            .call
            .params
            .get("offset")
            .and_then(Value::as_u64)
            .map(|v| v as usize)
            .unwrap_or(0);
        let limit = call
            .call
            .params
            .get("limit")
            .and_then(Value::as_u64)
            .map(|v| v as usize)
            .unwrap_or(500);

        let mut entries = Vec::new();
        let mut warnings = Vec::new();
        walk_grant_dir(
            &root,
            &root,
            1,
            max_depth,
            ctx.grant,
            ctx,
            &mut entries,
            &mut warnings,
        )?;
        entries.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));

        let total_count = entries.len();
        let page: Vec<BTreeMap<String, Value>> = entries
            .into_iter()
            .skip(offset)
            .take(limit)
            .map(|e| {
                let mut m = BTreeMap::new();
                m.insert("relativePath".into(), json!(e.rel_path));
                m.insert("name".into(), json!(e.name));
                m.insert("sizeBytes".into(), json!(e.size_bytes));
                m.insert("isDir".into(), json!(e.is_dir));
                m
            })
            .collect();

        let truncated = offset > 0 || page.len() < total_count;
        let completeness = if truncated {
            Completeness::Partial
        } else {
            Completeness::Full
        };

        let out_name = "files.ndjson";
        let out_path = ctx.stage_path(out_name)?;
        let bytes_written = write_ndjson_table(
            &out_path,
            &["relativePath", "name", "sizeBytes", "isDir"],
            "fs_list",
            &page,
        )?;
        ctx.record_written_bytes(bytes_written)?;

        Ok(StagedOutcome {
            outputs: vec![StagedOutput {
                port: "files".into(),
                kind: ResourceKind::Table,
                label: format!("{} (files)", dir_binding.label),
                relative_path: out_name.into(),
                completeness,
                metadata: json!({
                    "columns": ["relativePath", "name", "sizeBytes", "isDir"],
                    "rowCount": page.len(),
                    "totalCount": total_count,
                    "offset": offset,
                    "limit": limit,
                    "maxDepth": max_depth,
                    "truncated": truncated,
                    "sizeBytes": bytes_written,
                }),
            }],
            summary: format!(
                "Listed {} of {} entries in {}",
                page.len(),
                total_count,
                dir_binding.label
            ),
            warnings,
            diagnostics: json!({
                "rowCount": page.len(),
                "totalCount": total_count,
                "truncated": truncated,
            }),
            verification_passed: None,
        })
    }
}

// ============================================================================
// Tool #05: fs_glob (L1)
// ============================================================================

pub struct FsGlobTool;

fn is_shp_companion_ext(ext: &str) -> bool {
    matches!(ext, "dbf" | "shx" | "prj" | "cpg" | "qix" | "sbn" | "sbx")
}

fn is_tab_companion_ext(ext: &str) -> bool {
    matches!(ext, "dat" | "map" | "id" | "ind" | "qmd")
}

fn stem_key(path: &Path) -> Option<(PathBuf, String)> {
    let parent = path.parent()?.to_path_buf();
    let stem = path.file_stem()?.to_string_lossy().to_lowercase();
    Some((parent, stem))
}

impl ToolExecutor for FsGlobTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("fs_glob").unwrap(),
            tool_version: 1,
            kind: ToolKind::Data,
            title: "模式匹配文件".into(),
            description: "按通配符在授权目录内匹配文件，并将 Shapefile / MapInfo TAB 复合数据集聚合为逻辑条目".into(),
            keywords: vec![
                "glob".into(),
                "通配符".into(),
                "查找文件".into(),
                "shp".into(),
                "tab".into(),
            ],
            modes: [TaskMode::Spatial, TaskMode::General, TaskMode::Hybrid]
                .into_iter()
                .collect(),
            inputs: vec![PortSpec::single("directory", ResourceKind::Directory)],
            outputs: vec![PortSpec::single("files", ResourceKind::Table)],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["pattern"],
                "properties": {
                    "pattern": { "type": "string" }
                }
            }),
            min_risk: Risk::L1,
            permissions: [Permission::WorkspaceRead].into_iter().collect(),
            effect: Effect::Read,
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
        let dir_binding = call
            .input_bindings
            .get("directory")
            .and_then(|v| v.first())
            .ok_or_else(|| {
                HarnessError::new(ErrorCode::PortMissing, "Missing 'directory' input")
            })?;

        let root = Workspace::validate_path_in_grant(&dir_binding.path, ctx.grant)?;
        if !root.is_dir() {
            return Err(HarnessError::new(
                ErrorCode::TypeMismatch,
                "Bound 'directory' resource is not a directory",
            ));
        }

        let pattern_str = call
            .call
            .params
            .get("pattern")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                HarnessError::new(ErrorCode::InvalidParams, "Missing required 'pattern'")
            })?;

        if pattern_str.is_empty()
            || pattern_str.starts_with('/')
            || pattern_str.starts_with('\\')
            || pattern_str.contains("..")
            || pattern_str.contains(':')
            || pattern_str.contains('\0')
        {
            return Err(HarnessError::new(
                ErrorCode::ScopeDenied,
                format!("Unsafe glob pattern '{pattern_str}'"),
            ));
        }

        let normalized_pat = pattern_str.replace('\\', "/");
        let matcher = Pattern::new(&normalized_pat).map_err(|e| {
            HarnessError::new(ErrorCode::InvalidParams, format!("Invalid glob pattern: {e}"))
        })?;

        let mut all_entries = Vec::new();
        let mut warnings = Vec::new();
        walk_grant_dir(
            &root,
            &root,
            1,
            32,
            ctx.grant,
            ctx,
            &mut all_entries,
            &mut warnings,
        )?;

        let all_files: Vec<WalkEntry> = all_entries.into_iter().filter(|e| !e.is_dir).collect();

        // Index primary composite datasets (.shp, .tab) by (parent_dir, lowercase_stem)
        let mut shp_primaries: BTreeMap<(PathBuf, String), WalkEntry> = BTreeMap::new();
        let mut tab_primaries: BTreeMap<(PathBuf, String), WalkEntry> = BTreeMap::new();
        let mut shp_companions: BTreeMap<(PathBuf, String), Vec<WalkEntry>> = BTreeMap::new();
        let mut tab_companions: BTreeMap<(PathBuf, String), Vec<WalkEntry>> = BTreeMap::new();

        for entry in &all_files {
            let ext = entry
                .abs_path
                .extension()
                .map(|s| s.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            if let Some(key) = stem_key(&entry.abs_path) {
                if ext == "shp" {
                    shp_primaries.insert(key, entry.clone());
                } else if ext == "tab" {
                    tab_primaries.insert(key, entry.clone());
                } else if is_shp_companion_ext(&ext) {
                    shp_companions.entry(key).or_default().push(entry.clone());
                } else if is_tab_companion_ext(&ext) {
                    tab_companions.entry(key).or_default().push(entry.clone());
                }
            }
        }

        let mut rows_by_rel: BTreeMap<String, BTreeMap<String, Value>> = BTreeMap::new();

        for entry in &all_files {
            let matches_rel = matcher.matches(&entry.rel_path);
            let matches_name = !normalized_pat.contains('/') && matcher.matches(&entry.name);
            if !matches_rel && !matches_name {
                continue;
            }

            let ext = entry
                .abs_path
                .extension()
                .map(|s| s.to_string_lossy().to_lowercase())
                .unwrap_or_default();

            if let Some(key) = stem_key(&entry.abs_path) {
                // If this is a shapefile primary or companion of an existing .shp, emit the single .shp logical entry.
                if ext == "shp" || (is_shp_companion_ext(&ext) && shp_primaries.contains_key(&key)) {
                    if let Some(primary) = shp_primaries.get(&key) {
                        let mut comps: Vec<String> = shp_companions
                            .get(&key)
                            .map(|v| v.iter().map(|c| c.rel_path.clone()).collect())
                            .unwrap_or_default();
                        comps.sort();
                        let total_size = primary.size_bytes
                            + shp_companions
                                .get(&key)
                                .map(|v| v.iter().map(|c| c.size_bytes).sum::<u64>())
                                .unwrap_or(0);
                        let mut m = BTreeMap::new();
                        m.insert("relativePath".into(), json!(primary.rel_path));
                        m.insert("name".into(), json!(primary.name));
                        m.insert("sizeBytes".into(), json!(total_size));
                        m.insert("isComposite".into(), json!(true));
                        m.insert("companions".into(), json!(comps));
                        rows_by_rel.insert(primary.rel_path.clone(), m);
                        continue;
                    }
                }
                // Same for MapInfo TAB composite dataset.
                if ext == "tab" || (is_tab_companion_ext(&ext) && tab_primaries.contains_key(&key)) {
                    if let Some(primary) = tab_primaries.get(&key) {
                        let mut comps: Vec<String> = tab_companions
                            .get(&key)
                            .map(|v| v.iter().map(|c| c.rel_path.clone()).collect())
                            .unwrap_or_default();
                        comps.sort();
                        let total_size = primary.size_bytes
                            + tab_companions
                                .get(&key)
                                .map(|v| v.iter().map(|c| c.size_bytes).sum::<u64>())
                                .unwrap_or(0);
                        let mut m = BTreeMap::new();
                        m.insert("relativePath".into(), json!(primary.rel_path));
                        m.insert("name".into(), json!(primary.name));
                        m.insert("sizeBytes".into(), json!(total_size));
                        m.insert("isComposite".into(), json!(true));
                        m.insert("companions".into(), json!(comps));
                        rows_by_rel.insert(primary.rel_path.clone(), m);
                        continue;
                    }
                }
            }

            let mut m = BTreeMap::new();
            m.insert("relativePath".into(), json!(entry.rel_path));
            m.insert("name".into(), json!(entry.name));
            m.insert("sizeBytes".into(), json!(entry.size_bytes));
            m.insert("isComposite".into(), json!(false));
            m.insert("companions".into(), json!([]));
            rows_by_rel.insert(entry.rel_path.clone(), m);
        }

        let rows: Vec<BTreeMap<String, Value>> = rows_by_rel.into_values().collect();
        let out_name = "glob_files.ndjson";
        let out_path = ctx.stage_path(out_name)?;
        let bytes_written = write_ndjson_table(
            &out_path,
            &["relativePath", "name", "sizeBytes", "isComposite", "companions"],
            "fs_glob",
            &rows,
        )?;
        ctx.record_written_bytes(bytes_written)?;

        Ok(StagedOutcome {
            outputs: vec![StagedOutput {
                port: "files".into(),
                kind: ResourceKind::Table,
                label: format!("glob({})", pattern_str),
                relative_path: out_name.into(),
                completeness: Completeness::Full,
                metadata: json!({
                    "columns": ["relativePath", "name", "sizeBytes", "isComposite", "companions"],
                    "pattern": pattern_str,
                    "rowCount": rows.len(),
                    "sizeBytes": bytes_written,
                }),
            }],
            summary: format!("Matched {} logical entries for '{}'", rows.len(), pattern_str),
            warnings,
            diagnostics: json!({
                "pattern": pattern_str,
                "rowCount": rows.len(),
            }),
            verification_passed: None,
        })
    }
}

// ============================================================================
// Tool #06: fs_search (L1)
// ============================================================================

pub struct FsSearchTool;

impl ToolExecutor for FsSearchTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("fs_search").unwrap(),
            tool_version: 1,
            kind: ToolKind::Data,
            title: "文本内容检索".into(),
            description: "在已授权文件或目录中按字面量或正则检索文本行，超出上限时明确截断".into(),
            keywords: vec![
                "搜索".into(),
                "检索".into(),
                "grep".into(),
                "search".into(),
                "regex".into(),
            ],
            modes: [TaskMode::Spatial, TaskMode::General, TaskMode::Hybrid]
                .into_iter()
                .collect(),
            inputs: vec![PortSpec::many(
                "target",
                [ResourceKind::File, ResourceKind::Directory],
                1,
                1,
            )],
            outputs: vec![PortSpec::single("matches", ResourceKind::Table)],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["pattern"],
                "properties": {
                    "pattern": { "type": "string" },
                    "maxMatches": { "type": "integer", "minimum": 1 },
                    "regex": { "type": "boolean" }
                }
            }),
            min_risk: Risk::L1,
            permissions: [Permission::WorkspaceRead].into_iter().collect(),
            effect: Effect::Read,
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
        let target = call
            .input_bindings
            .get("target")
            .and_then(|v| v.first())
            .ok_or_else(|| HarnessError::new(ErrorCode::PortMissing, "Missing 'target' input"))?;

        let root = Workspace::validate_path_in_grant(&target.path, ctx.grant)?;
        let pattern = call
            .call
            .params
            .get("pattern")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                HarnessError::new(ErrorCode::InvalidParams, "Missing required 'pattern'")
            })?;
        if pattern.is_empty() {
            return Err(HarnessError::new(
                ErrorCode::InvalidParams,
                "Search 'pattern' must not be empty",
            ));
        }

        let max_matches = call
            .call
            .params
            .get("maxMatches")
            .and_then(Value::as_u64)
            .map(|v| v as usize)
            .unwrap_or(200);
        let use_regex = call
            .call
            .params
            .get("regex")
            .and_then(Value::as_bool)
            .unwrap_or(false);

        let compiled_regex = if use_regex {
            Some(
                RegexBuilder::new(pattern)
                    .size_limit(2 * 1024 * 1024)
                    .build()
                    .map_err(|e| {
                        HarnessError::new(
                            ErrorCode::InvalidParams,
                            format!("Invalid regex pattern: {e}"),
                        )
                    })?,
            )
        } else {
            None
        };

        let mut warnings = Vec::new();
        let files_to_search: Vec<(PathBuf, String)> = if root.is_dir() {
            let mut entries = Vec::new();
            walk_grant_dir(
                &root,
                &root,
                1,
                32,
                ctx.grant,
                ctx,
                &mut entries,
                &mut warnings,
            )?;
            entries.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
            entries
                .into_iter()
                .filter(|e| !e.is_dir)
                .map(|e| (e.abs_path, e.rel_path))
                .collect()
        } else {
            let name = root
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| target.label.clone());
            vec![(root.clone(), name)]
        };

        let mut matches: Vec<BTreeMap<String, Value>> = Vec::new();
        let mut truncated = false;

        'outer: for (abs_path, display_name) in files_to_search {
            ctx.check_cancelled()?;
            let bytes = match fs::read(&abs_path) {
                Ok(b) => b,
                Err(_) => continue,
            };
            // Skip likely binary files containing NUL bytes or invalid UTF-8
            if bytes.contains(&0) {
                continue;
            }
            let text = match std::str::from_utf8(&bytes) {
                Ok(s) => s,
                Err(_) => continue,
            };

            for (idx, line) in text.lines().enumerate() {
                let matched = match &compiled_regex {
                    Some(re) => re.is_match(line),
                    None => line.contains(pattern),
                };
                if matched {
                    if matches.len() >= max_matches {
                        truncated = true;
                        break 'outer;
                    }
                    let mut m = BTreeMap::new();
                    m.insert("file".into(), json!(display_name));
                    m.insert("line".into(), json!((idx + 1) as u64));
                    m.insert("text".into(), json!(line));
                    matches.push(m);
                }
            }
        }

        let completeness = if truncated {
            Completeness::Partial
        } else {
            Completeness::Full
        };

        let out_name = "matches.ndjson";
        let out_path = ctx.stage_path(out_name)?;
        let bytes_written =
            write_ndjson_table(&out_path, &["file", "line", "text"], "fs_search", &matches)?;
        ctx.record_written_bytes(bytes_written)?;

        Ok(StagedOutcome {
            outputs: vec![StagedOutput {
                port: "matches".into(),
                kind: ResourceKind::Table,
                label: "matches.ndjson".into(),
                relative_path: out_name.into(),
                completeness,
                metadata: json!({
                    "columns": ["file", "line", "text"],
                    "rowCount": matches.len(),
                    "maxMatches": max_matches,
                    "truncated": truncated,
                    "regex": use_regex,
                    "sizeBytes": bytes_written,
                }),
            }],
            summary: format!(
                "Found {} match(es){} for '{}'",
                matches.len(),
                if truncated { " (truncated)" } else { "" },
                pattern
            ),
            warnings,
            diagnostics: json!({
                "matchCount": matches.len(),
                "truncated": truncated,
            }),
            verification_passed: None,
        })
    }
}

// ============================================================================
// Tool #07: fs_read (L1)
// ============================================================================

pub struct FsReadTool;

impl ToolExecutor for FsReadTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("fs_read").unwrap(),
            tool_version: 1,
            kind: ToolKind::Data,
            title: "读取文本文件".into(),
            description: "按行范围读取已授权文本文件并标明完整度（Full 或 Partial）".into(),
            keywords: vec![
                "读取".into(),
                "文本".into(),
                "查看文件".into(),
                "read".into(),
                "cat".into(),
            ],
            modes: [TaskMode::Spatial, TaskMode::General, TaskMode::Hybrid]
                .into_iter()
                .collect(),
            inputs: vec![PortSpec {
                name: "file".into(),
                kinds: [ResourceKind::File].into_iter().collect(),
                min: 1,
                max: 1,
                requires_complete: false,
            }],
            outputs: vec![PortSpec::single("document", ResourceKind::Document)],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "startLine": { "type": "integer", "minimum": 1 },
                    "maxLines": { "type": "integer", "minimum": 1 },
                    "encoding": { "type": "string" }
                }
            }),
            min_risk: Risk::L1,
            permissions: [Permission::WorkspaceRead].into_iter().collect(),
            effect: Effect::Read,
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
        let file_binding = call
            .input_bindings
            .get("file")
            .and_then(|v| v.first())
            .ok_or_else(|| HarnessError::new(ErrorCode::PortMissing, "Missing 'file' input"))?;

        let validated = Workspace::validate_path_in_grant(&file_binding.path, ctx.grant)?;
        let encoding = call
            .call
            .params
            .get("encoding")
            .and_then(Value::as_str)
            .unwrap_or("utf-8")
            .to_lowercase();
        if encoding != "utf-8" && encoding != "utf8" {
            return Err(HarnessError::new(
                ErrorCode::InvalidParams,
                format!("Unsupported encoding '{encoding}'; expected utf-8"),
            ));
        }

        let start_line = call
            .call
            .params
            .get("startLine")
            .and_then(Value::as_u64)
            .map(|v| v as usize)
            .unwrap_or(1);
        let max_lines = call
            .call
            .params
            .get("maxLines")
            .and_then(Value::as_u64)
            .map(|v| v as usize)
            .unwrap_or(500);

        let raw_bytes = fs::read(&validated).map_err(|e| {
            HarnessError::new(ErrorCode::NotFound, format!("Failed to read file: {e}"))
        })?;
        let text = std::str::from_utf8(&raw_bytes).map_err(|_| {
            HarnessError::new(
                ErrorCode::InvalidParams,
                "File is not valid UTF-8 text",
            )
        })?;

        let all_lines: Vec<&str> = text.lines().collect();
        let total_lines = all_lines.len();
        let start_idx = start_line.saturating_sub(1).min(total_lines);
        let end_idx = start_idx.saturating_add(max_lines).min(total_lines);
        let slice = &all_lines[start_idx..end_idx];
        let content = slice.join("\n");

        let end_line = if slice.is_empty() { 0 } else { end_idx };
        let completeness = if start_line == 1 && end_idx >= total_lines {
            Completeness::Full
        } else {
            Completeness::Partial
        };

        let out_name = "document.txt";
        ctx.write_staged_bytes(out_name, content.as_bytes())?;

        Ok(StagedOutcome {
            outputs: vec![StagedOutput {
                port: "document".into(),
                kind: ResourceKind::Document,
                label: format!("{} (L{}-L{})", file_binding.label, start_line, end_line),
                relative_path: out_name.into(),
                completeness,
                metadata: json!({
                    "startLine": start_line,
                    "endLine": end_line,
                    "totalLines": total_lines,
                    "completeness": completeness,
                    "encoding": "utf-8",
                    "sizeBytes": content.len(),
                }),
            }],
            summary: format!(
                "Read lines {}-{} of {} from {}",
                start_line, end_line, total_lines, file_binding.label
            ),
            warnings: vec![],
            diagnostics: json!({
                "startLine": start_line,
                "endLine": end_line,
                "totalLines": total_lines,
                "completeness": completeness,
            }),
            verification_passed: None,
        })
    }
}

// ============================================================================
// Tool #08: fs_write (L2)
// ============================================================================

pub struct FsWriteTool;

fn validate_staged_filename(filename: &str) -> Result<(), HarnessError> {
    if filename.is_empty()
        || Path::new(filename).is_absolute()
        || filename.contains('/')
        || filename.contains('\\')
        || filename.contains("..")
        || filename.contains(':')
        || filename.contains('\0')
        || filename == "."
    {
        return Err(HarnessError::new(
            ErrorCode::ScopeDenied,
            format!("Invalid staged filename '{filename}': must be a simple relative filename"),
        ));
    }
    Ok(())
}

impl ToolExecutor for FsWriteTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("fs_write").unwrap(),
            tool_version: 1,
            kind: ToolKind::Data,
            title: "写入暂存文件".into(),
            description: "将文档或文本内容安全写入当前步骤暂存区，严禁越权或绝对路径".into(),
            keywords: vec![
                "写入".into(),
                "保存".into(),
                "文件".into(),
                "write".into(),
                "stage".into(),
            ],
            modes: [TaskMode::Spatial, TaskMode::General, TaskMode::Hybrid]
                .into_iter()
                .collect(),
            inputs: vec![PortSpec::many(
                "document",
                [ResourceKind::Document, ResourceKind::File],
                0,
                1,
            )],
            outputs: vec![PortSpec::single("file", ResourceKind::File)],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["filename"],
                "properties": {
                    "filename": { "type": "string" },
                    "content": { "type": "string" }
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
        let filename = call
            .call
            .params
            .get("filename")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                HarnessError::new(ErrorCode::InvalidParams, "Missing required 'filename'")
            })?;
        validate_staged_filename(filename)?;

        let bytes = if let Some(content) = call.call.params.get("content").and_then(Value::as_str) {
            content.as_bytes().to_vec()
        } else if let Some(doc) = call.input_bindings.get("document").and_then(|v| v.first()) {
            fs::read(&doc.path).map_err(|e| {
                HarnessError::new(
                    ErrorCode::NotFound,
                    format!("Failed to read input document '{}': {e}", doc.label),
                )
            })?
        } else {
            return Err(HarnessError::new(
                ErrorCode::InvalidParams,
                "Either 'content' parameter or 'document' input must be provided",
            ));
        };

        ctx.write_staged_bytes(filename, &bytes)?;

        Ok(StagedOutcome {
            outputs: vec![StagedOutput {
                port: "file".into(),
                kind: ResourceKind::File,
                label: filename.to_string(),
                relative_path: filename.to_string(),
                completeness: Completeness::Full,
                metadata: json!({
                    "filename": filename,
                    "sizeBytes": bytes.len(),
                }),
            }],
            summary: format!("Wrote {} bytes to staged file '{}'", bytes.len(), filename),
            warnings: vec![],
            diagnostics: json!({ "filename": filename, "sizeBytes": bytes.len() }),
            verification_passed: None,
        })
    }
}

// ============================================================================
// Tool #09: fs_archive (L2)
// ============================================================================

pub struct FsArchiveTool;

fn sanitize_archive_entry_name(raw: &str) -> String {
    let base = Path::new(raw)
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "entry.bin".to_string());
    let cleaned: String = base
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\0' => '_',
            _ => c,
        })
        .collect();
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        "entry.bin".to_string()
    } else {
        cleaned
    }
}

impl ToolExecutor for FsArchiveTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: ToolName::parse("fs_archive").unwrap(),
            tool_version: 1,
            kind: ToolKind::Data,
            title: "压缩与安全解压归档".into(),
            description: "创建 ZIP 归档或在条目数/体积/路径遍历严格限制下安全解压 ZIP".into(),
            keywords: vec![
                "zip".into(),
                "压缩".into(),
                "解压".into(),
                "归档".into(),
                "archive".into(),
            ],
            modes: [TaskMode::Spatial, TaskMode::General, TaskMode::Hybrid]
                .into_iter()
                .collect(),
            inputs: vec![PortSpec::many(
                "items",
                [
                    ResourceKind::File,
                    ResourceKind::Report,
                    ResourceKind::Table,
                    ResourceKind::Document,
                    ResourceKind::Archive,
                ],
                1,
                50,
            )],
            outputs: vec![
                PortSpec::optional("archive", ResourceKind::Archive),
                PortSpec::many("files", [ResourceKind::File], 0, 1000),
            ],
            params_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["action"],
                "properties": {
                    "action": { "type": "string", "enum": ["create", "extract"] },
                    "filename": { "type": "string" },
                    "maxEntries": { "type": "integer", "minimum": 1 },
                    "maxTotalBytes": { "type": "integer", "minimum": 1 }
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
        let items = call
            .input_bindings
            .get("items")
            .ok_or_else(|| HarnessError::new(ErrorCode::PortMissing, "Missing 'items' input"))?;

        let action = call
            .call
            .params
            .get("action")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                HarnessError::new(ErrorCode::InvalidParams, "Missing required 'action'")
            })?;

        match action {
            "create" => {
                let filename = call
                    .call
                    .params
                    .get("filename")
                    .and_then(Value::as_str)
                    .unwrap_or("archive.zip");
                validate_staged_filename(filename)?;
                if !filename.to_lowercase().ends_with(".zip") {
                    return Err(HarnessError::new(
                        ErrorCode::InvalidParams,
                        "Archive filename must end with '.zip'",
                    ));
                }

                let mut entries = Vec::with_capacity(items.len());
                let mut used_names = BTreeSet::new();
                for binding in items {
                    ctx.check_cancelled()?;
                    let data = fs::read(&binding.path).map_err(|e| {
                        HarnessError::new(
                            ErrorCode::NotFound,
                            format!("Failed to read '{}': {e}", binding.label),
                        )
                    })?;
                    let mut entry_name = sanitize_archive_entry_name(&binding.label);
                    if !used_names.insert(entry_name.clone()) {
                        entry_name = format!("{}_{}", binding.resource_id, entry_name);
                        used_names.insert(entry_name.clone());
                    }
                    entries.push(ZipEntry {
                        name: entry_name,
                        data,
                    });
                }

                let zip_bytes = write_zip_bytes(&entries)?;
                ctx.write_staged_bytes(filename, &zip_bytes)?;

                Ok(StagedOutcome {
                    outputs: vec![StagedOutput {
                        port: "archive".into(),
                        kind: ResourceKind::Archive,
                        label: filename.to_string(),
                        relative_path: filename.to_string(),
                        completeness: Completeness::Full,
                        metadata: json!({
                            "action": "create",
                            "entryCount": entries.len(),
                            "entries": entries.iter().map(|e| e.name.clone()).collect::<Vec<_>>(),
                            "sizeBytes": zip_bytes.len(),
                        }),
                    }],
                    summary: format!("Created ZIP '{}' with {} entries", filename, entries.len()),
                    warnings: vec![],
                    diagnostics: json!({ "entryCount": entries.len() }),
                    verification_passed: None,
                })
            }
            "extract" => {
                if items.len() != 1 {
                    return Err(HarnessError::new(
                        ErrorCode::InvalidParams,
                        "Extract action requires exactly 1 archive input",
                    ));
                }
                let archive_binding = &items[0];
                let zip_bytes = fs::read(&archive_binding.path).map_err(|e| {
                    HarnessError::new(
                        ErrorCode::NotFound,
                        format!("Failed to read archive '{}': {e}", archive_binding.label),
                    )
                })?;

                let default_limits = ZipExtractLimits::default();
                let limits = ZipExtractLimits {
                    max_entries: call
                        .call
                        .params
                        .get("maxEntries")
                        .and_then(Value::as_u64)
                        .map(|v| v as usize)
                        .unwrap_or(default_limits.max_entries),
                    max_total_bytes: call
                        .call
                        .params
                        .get("maxTotalBytes")
                        .and_then(Value::as_u64)
                        .unwrap_or(default_limits.max_total_bytes)
                        .min(ctx.max_output_bytes),
                    max_depth: default_limits.max_depth,
                };

                let extracted = read_zip_bytes(&zip_bytes, limits)?;
                let mut outputs = Vec::with_capacity(extracted.len());
                let mut total_bytes = 0u64;

                for entry in &extracted {
                    ctx.check_cancelled()?;
                    total_bytes = total_bytes.saturating_add(entry.data.len() as u64);
                    ctx.record_written_bytes(entry.data.len() as u64)?;

                    // `read_zip_bytes` already validated `entry.name` via `validate_zip_entry_name`
                    // (no `..`, no leading `/`, no `:`, no `\0`, bounded depth).
                    let rel_path = format!("extracted/{}", entry.name);
                    let dest = ctx.staging_dir.join(&rel_path);
                    if let Some(parent) = dest.parent() {
                        fs::create_dir_all(parent).map_err(|e| {
                            HarnessError::new(
                                ErrorCode::InternalError,
                                format!("Failed to create extract subdir: {e}"),
                            )
                        })?;
                    }
                    fs::write(&dest, &entry.data).map_err(|e| {
                        HarnessError::new(
                            ErrorCode::InternalError,
                            format!("Failed to write extracted entry '{}': {e}", entry.name),
                        )
                    })?;

                    outputs.push(StagedOutput {
                        port: "files".into(),
                        kind: ResourceKind::File,
                        label: entry.name.clone(),
                        relative_path: rel_path,
                        completeness: Completeness::Full,
                        metadata: json!({
                            "entryName": entry.name,
                            "sizeBytes": entry.data.len(),
                        }),
                    });
                }

                Ok(StagedOutcome {
                    outputs,
                    summary: format!(
                        "Extracted {} entries ({} bytes) from {}",
                        extracted.len(),
                        total_bytes,
                        archive_binding.label
                    ),
                    warnings: vec![],
                    diagnostics: json!({
                        "entryCount": extracted.len(),
                        "totalBytes": total_bytes,
                    }),
                    verification_passed: None,
                })
            }
            other => Err(HarnessError::new(
                ErrorCode::InvalidParams,
                format!("Unsupported archive action '{other}'; expected 'create' or 'extract'"),
            )),
        }
    }
}
