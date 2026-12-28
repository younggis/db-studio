use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::error::{ErrorCode, HarnessError};
use crate::policy::{Effect, Permission, RetryPolicy, Risk, ScopeView, TaskMode};
use crate::resource::{PortSpec, ResourceKind};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ToolName(String);

impl ToolName {
    pub fn parse(raw: &str) -> Result<Self, HarnessError> {
        let trimmed = raw.trim();
        let valid = !trimmed.is_empty()
            && trimmed.contains('_')
            && !trimmed.starts_with('_')
            && !trimmed.ends_with('_')
            && trimmed
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
            && trimmed
                .chars()
                .next()
                .map(|c| c.is_ascii_lowercase())
                .unwrap_or(false);
        if !valid {
            return Err(HarnessError::new(
                ErrorCode::InvalidParams,
                format!("Invalid tool name '{raw}': must match namespace_verb (lowercase ASCII + digits + underscore)"),
            ));
        }
        Ok(Self(trimmed.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn namespace(&self) -> &str {
        self.0.split('_').next().unwrap_or("")
    }
}

impl std::fmt::Display for ToolName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ToolKind {
    Query,
    Data,
    Orchestration,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ToolAvailability {
    Registered,
    Available,
    Eligible,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolSpec {
    pub name: ToolName,
    pub tool_version: u32,
    pub kind: ToolKind,
    pub title: String,
    pub description: String,
    #[serde(default)]
    pub keywords: Vec<String>,
    pub modes: BTreeSet<TaskMode>,
    pub inputs: Vec<PortSpec>,
    pub outputs: Vec<PortSpec>,
    pub params_schema: Value,
    pub min_risk: Risk,
    pub permissions: BTreeSet<Permission>,
    pub effect: Effect,
    #[serde(default)]
    pub features: BTreeSet<String>,
    pub retry: RetryPolicy,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolSummary {
    pub name: ToolName,
    pub tool_version: u32,
    pub kind: ToolKind,
    pub title: String,
    pub description: String,
    pub min_risk: Risk,
    pub availability: ToolAvailability,
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub missing_reasons: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolSearchRequest {
    #[serde(default)]
    pub query: String,
    #[serde(default)]
    pub mode: Option<TaskMode>,
    #[serde(default)]
    pub input_kind: Option<ResourceKind>,
    #[serde(default)]
    pub offset: usize,
    #[serde(default = "default_search_limit")]
    pub limit: usize,
}

fn default_search_limit() -> usize {
    8
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolSearchResponse {
    pub total: usize,
    pub offset: usize,
    pub limit: usize,
    pub items: Vec<ToolSummary>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolDescribeResponse {
    pub spec: ToolSpec,
    pub availability: ToolAvailability,
    pub missing_reasons: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct Catalog {
    revision: u64,
    specs: BTreeMap<(ToolName, u32), ToolSpec>,
}

impl Catalog {
    pub fn new() -> Self {
        Self {
            revision: 1,
            specs: BTreeMap::new(),
        }
    }

    pub fn with_query_tools() -> Self {
        let mut catalog = Self::new();
        let all_modes: BTreeSet<TaskMode> =
            [TaskMode::Spatial, TaskMode::General, TaskMode::Hybrid]
                .into_iter()
                .collect();
        let query_defs = [
            (
                "tool_search",
                "搜索可用工具",
                "按关键词、模式与输入资源类型检索当前作用域内工具摘要",
                vec!["搜索", "工具", "发现", "search", "discover"],
                json!({
                    "type": "object",
                    "additionalProperties": false,
                    "properties": {
                        "query": { "type": "string" },
                        "mode": { "type": "string", "enum": ["spatial", "general", "hybrid"] },
                        "offset": { "type": "integer", "minimum": 0 },
                        "limit": { "type": "integer", "minimum": 1, "maximum": 50 }
                    }
                }),
            ),
            (
                "tool_describe",
                "查看工具详情",
                "获取指定工具与版本的完整输入输出端口、参数契约与限制",
                vec!["详情", "参数", "契约", "describe", "schema"],
                json!({
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["name"],
                    "properties": {
                        "name": { "type": "string" },
                        "toolVersion": { "type": "integer", "minimum": 1 }
                    }
                }),
            ),
            (
                "tool_capabilities",
                "查询宿主能力",
                "返回当前作用域支持的能力、可用工具及缺失原因",
                vec!["能力", "宿主", "状态", "capabilities", "doctor"],
                json!({
                    "type": "object",
                    "additionalProperties": false,
                    "properties": {}
                }),
            ),
            (
                "artifact_list",
                "列出任务成果",
                "列出当前所有者与运行下已提交的成果资源",
                vec!["成果", "产物", "列表", "artifact", "list"],
                json!({
                    "type": "object",
                    "additionalProperties": false,
                    "properties": {
                        "runId": { "type": "string" },
                        "kind": { "type": "string" }
                    }
                }),
            ),
        ];
        for (name, title, desc, kw, schema) in query_defs {
            let spec = ToolSpec {
                name: ToolName::parse(name).expect("valid builtin query tool name"),
                tool_version: 1,
                kind: ToolKind::Query,
                title: title.to_string(),
                description: desc.to_string(),
                keywords: kw.into_iter().map(String::from).collect(),
                modes: all_modes.clone(),
                inputs: vec![],
                outputs: vec![],
                params_schema: schema,
                min_risk: Risk::L1,
                permissions: BTreeSet::new(),
                effect: Effect::Read,
                features: BTreeSet::new(),
                retry: RetryPolicy::IdempotentOnly,
            };
            catalog
                .register(spec)
                .expect("builtin query tool registration must succeed");
        }
        catalog
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn register(&mut self, spec: ToolSpec) -> Result<(), HarnessError> {
        if spec.tool_version == 0 {
            return Err(HarnessError::new(
                ErrorCode::InvalidParams,
                format!("Tool '{}' must have toolVersion >= 1", spec.name),
            ));
        }
        let key = (spec.name.clone(), spec.tool_version);
        if self.specs.contains_key(&key) {
            return Err(HarnessError::new(
                ErrorCode::InvalidParams,
                format!(
                    "Duplicate tool registration: {}@v{}",
                    spec.name, spec.tool_version
                ),
            ));
        }
        self.specs.insert(key, spec);
        self.revision += 1;
        Ok(())
    }

    pub fn get(&self, name: &ToolName, version: u32) -> Option<&ToolSpec> {
        self.specs.get(&(name.clone(), version))
    }

    pub fn latest(&self, name: &ToolName) -> Option<&ToolSpec> {
        self.specs
            .iter()
            .filter(|((n, _), _)| n == name)
            .max_by_key(|((_, v), _)| *v)
            .map(|(_, s)| s)
    }

    pub fn all_specs(&self) -> Vec<&ToolSpec> {
        self.specs.values().collect()
    }

    pub fn evaluate_availability(
        &self,
        spec: &ToolSpec,
        scope: &ScopeView,
        mode: Option<TaskMode>,
    ) -> (ToolAvailability, Vec<String>) {
        let mut missing = Vec::new();
        let target_mode = mode.unwrap_or(scope.max_mode);
        if !spec.modes.contains(&target_mode) {
            missing.push(format!("mode:{target_mode:?} unsupported"));
        }
        for feature in &spec.features {
            if !scope.features.contains(feature) {
                missing.push(format!("feature:{feature}"));
            }
        }
        let has_features = missing.is_empty();
        for perm in &spec.permissions {
            if !scope.permissions.contains(perm) {
                missing.push(format!("permission:{perm:?}"));
            }
        }
        let availability = if missing.is_empty() {
            ToolAvailability::Eligible
        } else if has_features {
            ToolAvailability::Available
        } else {
            ToolAvailability::Registered
        };
        (availability, missing)
    }

    pub fn resolve(
        &self,
        name: &ToolName,
        version: u32,
        scope: &ScopeView,
        mode: TaskMode,
    ) -> Result<&ToolSpec, HarnessError> {
        let spec = self.get(name, version).ok_or_else(|| {
            HarnessError::new(
                ErrorCode::ToolUnavailable,
                format!("Tool '{}@v{}' is not registered", name, version),
            )
        })?;
        if !spec.modes.contains(&mode) {
            return Err(HarnessError::new(
                ErrorCode::ToolUnavailable,
                format!("Tool '{}' is not available in mode {:?}", name, mode),
            ));
        }
        for feature in &spec.features {
            if !scope.features.contains(feature) {
                return Err(HarnessError::new(
                    ErrorCode::ToolUnavailable,
                    format!(
                        "Tool '{}' requires host capability '{}'",
                        name, feature
                    ),
                ));
            }
        }
        for perm in &spec.permissions {
            if !scope.permissions.contains(perm) {
                return Err(HarnessError::new(
                    ErrorCode::PermissionDenied,
                    format!("Tool '{}' requires permission {:?}", name, perm),
                ));
            }
        }
        Ok(spec)
    }

    pub fn search(&self, req: &ToolSearchRequest, scope: &ScopeView) -> ToolSearchResponse {
        let q = req.query.trim().to_lowercase();
        let mode = req.mode.unwrap_or(scope.max_mode);
        let limit = req.limit.clamp(1, 50);

        let mut scored: Vec<(i32, ToolSummary)> = Vec::new();
        for spec in self.specs.values() {
            if !spec.modes.contains(&mode) {
                continue;
            }
            if let Some(kind) = req.input_kind {
                let matches_input = spec.inputs.iter().any(|p| p.kinds.contains(&kind));
                if !matches_input {
                    continue;
                }
            }
            let mut score = 0i32;
            if q.is_empty() {
                score = 1;
            } else {
                let name_lc = spec.name.as_str().to_lowercase();
                if name_lc == q {
                    score += 100;
                } else if name_lc.contains(&q) {
                    score += 60;
                }
                if spec.title.to_lowercase().contains(&q) {
                    score += 40;
                }
                if spec.description.to_lowercase().contains(&q) {
                    score += 20;
                }
                if spec.keywords.iter().any(|k| k.to_lowercase().contains(&q)) {
                    score += 35;
                }
            }
            if score == 0 {
                continue;
            }
            let (availability, missing_reasons) =
                self.evaluate_availability(spec, scope, Some(mode));
            if availability == ToolAvailability::Eligible {
                score += 10;
            }
            scored.push((
                score,
                ToolSummary {
                    name: spec.name.clone(),
                    tool_version: spec.tool_version,
                    kind: spec.kind,
                    title: spec.title.clone(),
                    description: spec.description.clone(),
                    min_risk: spec.min_risk,
                    availability,
                    missing_reasons,
                },
            ));
        }

        // Deterministic sort: higher score first, tie-break by tool name ascending, then version desc.
        scored.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then_with(|| a.1.name.cmp(&b.1.name))
                .then_with(|| b.1.tool_version.cmp(&a.1.tool_version))
        });

        let total = scored.len();
        let items = scored
            .into_iter()
            .skip(req.offset)
            .take(limit)
            .map(|(_, s)| s)
            .collect();

        ToolSearchResponse {
            total,
            offset: req.offset,
            limit,
            items,
        }
    }

    pub fn describe(
        &self,
        name: &ToolName,
        version: Option<u32>,
        scope: &ScopeView,
    ) -> Result<ToolDescribeResponse, HarnessError> {
        let spec = match version {
            Some(v) => self.get(name, v),
            None => self.latest(name),
        }
        .ok_or_else(|| {
            HarnessError::new(
                ErrorCode::ToolUnavailable,
                format!("Tool '{}' not found", name),
            )
        })?;
        let (availability, missing_reasons) = self.evaluate_availability(spec, scope, None);
        Ok(ToolDescribeResponse {
            spec: spec.clone(),
            availability,
            missing_reasons,
        })
    }
}
