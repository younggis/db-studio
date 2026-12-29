//! Closed-loop ReAct (Reason -> Act -> Observe & Verify -> Self-Correct) engine.
//!
//! Inspired by DeepSeek Harness (`dsh-agent-loop`), Claude Code, and OpenAI Codex CLI:
//! - Maintains an append-only conversation trajectory (`AgentChatMessage`) per run.
//! - Feeds tool errors and post-flight verification failures (e.g. 0 features) back as
//!   structured Observations with real sample attributes/fields so the model can inspect,
//!   switch tools, adjust parameters, and self-correct automatically within the same turn.
//! - Enforces circuit breakers: duplicate failed call detection, max iterations (12),
//!   and max consecutive failures (4).
//! - Supports both native OpenAI Function Calling (`tools` / `tool_calls` + `reasoning_content`)
//!   and automatic JSON ReAct fallback for models that reject `tools`.

use std::collections::{BTreeMap, HashSet, VecDeque};
use std::time::Instant;

use ai_core::{AgentChatMessage, AgentTurnResponse, ToolCall, ToolCallFunction, ToolFunctionDef};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::host::ExecutionHost;
use crate::tool_schemas::react_tool_definitions;
use crate::{
    harness, normalize_model_args, tool_descriptor, tool_produces_output, AgentSession,
    ApprovalCheckpoint, PlanStep, PlanStepStatus, RiskLevel,
};

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReactBudget {
    pub max_iterations: usize,
    pub max_consecutive_errors: usize,
}

impl Default for ReactBudget {
    fn default() -> Self {
        Self {
            max_iterations: 12,
            max_consecutive_errors: 4,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingReactCall {
    pub tool_call_id: String,
    pub step_index: usize,
    pub tool_name: String,
    pub fingerprint: String,
}

/// Persistent per-run ReAct state stored on `AgentSession`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReactState {
    pub active: bool,
    pub budget: ReactBudget,
    pub iteration: usize,
    pub consecutive_errors: usize,
    pub recovered_errors: usize,
    pub json_fallback_mode: bool,
    pub messages: Vec<AgentChatMessage>,
    pub pending_calls: VecDeque<PendingReactCall>,
    pub failed_fingerprints: HashSet<String>,
    pub steer_queue: Vec<String>,
    pub final_answer: Option<String>,
    pub exhausted_reason: Option<String>,
    /// Most recent reasoning/thought snippet emitted by the model.
    pub latest_thought: Option<String>,
}

/// Result of polling the ReAct state machine for the next action.
#[derive(Debug, Clone)]
pub enum ReactPoll {
    /// Not running in ReAct mode (e.g., local rules or deterministic template replay).
    NotReact,
    /// Host should call the LLM asynchronously and feed result via `accept_react_model_turn`.
    NeedModelTurn {
        run_id: String,
        iteration: usize,
        messages: Vec<AgentChatMessage>,
        tools: Vec<ToolFunctionDef>,
        json_fallback_mode: bool,
    },
    /// Host should execute `execute_react_step(step_index, host)` (may run on background worker).
    NeedToolStep {
        run_id: String,
        step_index: usize,
    },
    /// Paused waiting for user decision on an L2/L3 approval checkpoint.
    WaitingApproval,
    /// Goal reached cleanly.
    Completed { final_answer: String },
    /// Self-healing circuit breaker tripped.
    Exhausted { reason: String },
}

fn canonical_call_fingerprint(tool_name: &str, args: &Map<String, Value>) -> String {
    let sorted: BTreeMap<&String, &Value> = args.iter().collect();
    let body = serde_json::to_string(&sorted).unwrap_or_default();
    format!("{tool_name}::{body}")
}

fn extract_input_handles_from_args(args: &Map<String, Value>) -> Vec<String> {
    let mut out = Vec::new();
    for key in [
        "sourceHandle",
        "targetHandle",
        "maskHandle",
        "predicateHandle",
        "leftHandle",
        "rightHandle",
        "inputHandle",
        "eraseHandle",
        "overlayHandle",
        "lineHandle",
        "pointHandle",
    ] {
        if let Some(id) = args.get(key).and_then(|v| v.as_str()) {
            let trimmed = id.trim();
            if !trimmed.is_empty() && !out.iter().any(|x| x == trimmed) {
                out.push(trimmed.to_string());
            }
        }
    }
    if let Some(arr) = args.get("sourceHandles").and_then(|v| v.as_array()) {
        for v in arr {
            if let Some(id) = v.as_str() {
                let trimmed = id.trim();
                if !trimmed.is_empty() && !out.iter().any(|x| x == trimmed) {
                    out.push(trimmed.to_string());
                }
            }
        }
    }
    out
}

fn friendly_step_title(tool_name: &str, args: &Map<String, Value>) -> String {
    let base = tool_descriptor(tool_name)
        .map(|d| d.description)
        .unwrap_or(tool_name);
    if tool_name == "gis_buffer" {
        if let Some(m) = args.get("distanceMeters").and_then(|v| v.as_f64()) {
            let cap = args
                .get("capStyle")
                .and_then(|v| v.as_str())
                .unwrap_or("round");
            let cap_cn = match cap {
                "flat" => "平端头",
                "square" => "方端头",
                _ => "圆端头",
            };
            return format!("生成 {m:.0} 米{cap_cn}缓冲区");
        }
    }
    if tool_name == "gis_split_lines" {
        if let Some(m) = args.get("segmentLengthMeters").and_then(|v| v.as_f64()) {
            return format!("按 {m:.0} 米定长分段");
        }
    }
    if tool_name == "gis_attribute_filter" {
        if let Some(w) = args.get("where").and_then(|v| v.as_str()) {
            let brief: String = w.chars().take(32).collect();
            return format!("属性筛选（{brief}）");
        }
    }
    base.to_string()
}

/// Sample a few field names and up to 3 rows from an input layer to help the LLM self-heal
/// when a filter produces 0 features or a field name is unknown.
fn sample_layer_context(path: &str) -> Option<Value> {
    if path.starts_with("db://") || !std::path::Path::new(path).exists() {
        return None;
    }
    let info = gis_core::gdal_ffi::gdal_inspect(&gis_core::gdal_ffi::GdalInspectRequest {
        path: path.to_string(),
        open_options: Vec::new(),
        gdal_bin: None,
        env: BTreeMap::new(),
    })
    .ok()?;
    let layer = info.layers.first()?;
    let fields: Vec<String> = layer.fields.iter().take(20).map(|f| f.name.clone()).collect();
    let preview = gis_core::gdal_ffi::gdal_preview_attributes(&gis_core::gdal_ffi::GdalPreviewRequest {
        path: path.to_string(),
        layer_name: layer.name.clone(),
        limit: 3,
        max_bytes: Some(256 * 1024),
        open_options: Vec::new(),
        gdal_bin: None,
        env: BTreeMap::new(),
    })
    .ok();
    let sample_rows: Vec<Value> = preview
        .map(|p| p.rows.into_iter().take(3).map(Value::Object).collect())
        .unwrap_or_default();
    Some(json!({
        "layerName": layer.name,
        "crs": layer.crs,
        "geometryType": layer.geometry_type,
        "featureCount": layer.feature_count,
        "fields": fields,
        "sampleRows": sample_rows,
    }))
}

/// Parse a JSON ReAct single-step response when running in `json_fallback_mode`
/// (for models that do not support native OpenAI `tools`).
fn parse_json_react_fallback(raw: &str) -> Option<AgentTurnResponse> {
    let trimmed = raw.trim();
    let start = trimmed.find('{')?;
    let end = trimmed.rfind('}')?;
    let slice = &trimmed[start..=end];
    let val: Value = serde_json::from_str(slice).ok()?;
    let thought = val
        .get("thought")
        .or_else(|| val.get("reasoning"))
        .and_then(|v| v.as_str())
        .map(String::from);
    if let Some(final_ans) = val
        .get("finalAnswer")
        .or_else(|| val.get("final_answer"))
        .and_then(|v| v.as_str())
    {
        return Some(AgentTurnResponse {
            content: final_ans.to_string(),
            reasoning_content: thought,
            tool_calls: Vec::new(),
        });
    }
    let mut calls = Vec::new();
    let actions: Vec<&Value> = if let Some(arr) = val.get("actions").and_then(|v| v.as_array()) {
        arr.iter().collect()
    } else if let Some(act) = val.get("action") {
        vec![act]
    } else {
        Vec::new()
    };
    for (idx, act) in actions.into_iter().enumerate() {
        let name = act
            .get("toolName")
            .or_else(|| act.get("name"))
            .or_else(|| act.get("tool"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        if name.is_empty() {
            continue;
        }
        let args = act
            .get("args")
            .or_else(|| act.get("arguments"))
            .cloned()
            .unwrap_or_else(|| json!({}));
        calls.push(ToolCall {
            id: format!("json_call_{}", idx + 1),
            call_type: "function".into(),
            function: ToolCallFunction {
                name: name.to_string(),
                arguments: args.to_string(),
            },
        });
    }
    Some(AgentTurnResponse {
        content: thought.clone().unwrap_or_default(),
        reasoning_content: thought,
        tool_calls: calls,
    })
}

impl AgentSession {
    fn build_react_system_prompt(&self, json_fallback: bool) -> String {
        let handles_desc: Vec<String> = self
            .handles
            .values()
            .map(|h| {
                let kind = if h.is_temp { "临时产出" } else { "输入图层" };
                let fields = self
                    .harness
                    .manifests
                    .get(&h.id)
                    .map(|m| {
                        let fs: Vec<String> = m.fields.iter().take(16).map(|f| f.name.clone()).collect();
                        if fs.is_empty() { String::new() } else { format!(" | 字段: {}", fs.join(", ")) }
                    })
                    .unwrap_or_default();
                format!("- {} ({}): {} | {}{}", h.id, kind, h.label, h.summary(), fields)
            })
            .collect();
        let harness_ctx = self.harness.build_prompt_context();
        let mut sys = format!(
            "你是 DB Studio Spatial Harness 的自主空间分析 Agent（ReAct 闭环模式：思考 → 调用工具 → 观察结果与报错 → 自动修正直至达成目标）。\n\
             核心原则：\n\
             1. 【先探查、后执行】当不确定图层的字段名、属性值或几何类型时，先调用 gis_inspect 或 gis_preview 查看真实数据，禁止编造字段名。\n\
             2. 【遇错自愈，绝不轻言放弃】如果某个工具报错或产出 0 个要素，仔细阅读返回的 error、inputManifest 和 sampleRows，立即调整参数、更换更合适的工具（例如改用 gis_spatial_sql / gis_calc_geometry + gis_attribute_filter / gis_micro_op）重新尝试，禁止用完全相同的参数重复调用已失败的工具。\n\
             3. 【智能自动投影（Smart Auto-CRS）】Spatial Harness 已内置后台自动投影中间件：对 EPSG:4326 地理坐标系图层直接调用 gis_buffer / gis_split_lines / gis_calc_geometry / gis_simplify / gis_points_along_lines / gis_create_grid 时，后台会自动投影至最优当地 UTM 并在完成后还原，**无需手动插入 gis_reproject 或 gis_convert**（除非用户明确要求转换坐标系或导出文件）。\n\
             4. 【面积/长度筛选与防重复图层】筛选面积/长度时，可直接用 gis_spatial_sql（例如 SELECT * FROM L1 WHERE ST_Area(geometry, 1) >= 500）或先 gis_calc_geometry 再 gis_attribute_filter。若仅做结果自检或统计总面积/总长度（不需要把面积字段写入新图层），调用 gis_calc_geometry 时**务必传 statsOnly: true**，避免生成与原缓冲/分析图层重复的副本图层。\n\
             5. 【WhiteboxTools 专业扩展（水文/地形/LiDAR/遥感）】遇到填洼、流向、汇流累积、流域划分、河网提取、曲率/TPI/视域、LiDAR 点云滤波或高级遥感滤波等专业需求时，先用 gis_whitebox_search 按英文关键词检索算子与参数，再用 gis_whitebox_run 传入句柄执行。\n\
             6. 【任务完成】当所有用户目标均已通过真实工具产出并验证无误后，不再调用工具，用简洁中文总结最终结果、产出图层句柄及关键统计指标。\n\n\
             当前工作集图层：\n{}",
            if handles_desc.is_empty() {
                "（当前未挂载图层，仅可进行 GIS 知识问答）".to_string()
            } else {
                handles_desc.join("\n")
            }
        );
        if !harness_ctx.is_empty() {
            sys.push_str("\n\n");
            sys.push_str(&harness_ctx);
        }
        if json_fallback {
            let tool_list: Vec<String> = react_tool_definitions()
                .into_iter()
                .map(|t| format!("- {}: {} | 参数: {}", t.name, t.description, t.parameters))
                .collect();
            sys.push_str(&format!(
                "\n\n【JSON ReAct 协议】当前模型网关不支持原生 tool_calls，每轮请只输出一个严格 JSON 对象：\n\
                 - 需要调用工具时：{{\"thought\":\"简短中文思考\",\"action\":{{\"toolName\":\"gis_xxx\",\"args\":{{...}}}}}}\n\
                 - 目标已达成时：{{\"thought\":\"简短中文思考\",\"finalAnswer\":\"最终给用户的中文总结\"}}\n\n可用工具：\n{}",
                tool_list.join("\n")
            ));
        }
        sys
    }

    /// Starts a new closed-loop ReAct run for the given user prompt.
    pub fn begin_react_run(&mut self, prompt: &str) -> Result<(), String> {
        self.begin_run(prompt)?;
        let sys = self.build_react_system_prompt(false);
        self.react = ReactState {
            active: true,
            budget: ReactBudget::default(),
            iteration: 0,
            consecutive_errors: 0,
            recovered_errors: 0,
            json_fallback_mode: false,
            messages: vec![
                AgentChatMessage::system(sys),
                AgentChatMessage::user(prompt.trim()),
            ],
            pending_calls: VecDeque::new(),
            failed_fingerprints: HashSet::new(),
            steer_queue: Vec::new(),
            final_answer: None,
            exhausted_reason: None,
            latest_thought: None,
        };
        self.log("agent", "已启动 ReAct 自主闭环引擎（支持遇错自动探查与换方案自愈）");
        Ok(())
    }

    /// Injects a live mid-run user steering instruction into the next ReAct reasoning turn.
    pub fn steer_react(&mut self, instruction: &str) {
        let trimmed = instruction.trim();
        if trimmed.is_empty() {
            return;
        }
        if self.react.active {
            self.react.steer_queue.push(trimmed.to_string());
        }
        self.steer(trimmed);
    }

    /// Switches the active ReAct run to JSON ReAct fallback when a model rejects native `tools`.
    pub fn switch_react_to_json_fallback(&mut self, run_id: &str) -> bool {
        if !self.react.active || self.run_id.as_deref() != Some(run_id) || self.react.json_fallback_mode {
            return false;
        }
        self.react.json_fallback_mode = true;
        let new_sys = self.build_react_system_prompt(true);
        if let Some(first) = self.react.messages.first_mut() {
            *first = AgentChatMessage::system(new_sys);
        }
        self.log(
            "agent",
            "检测到当前模型网关不支持原生 Function Calling，已自动切换为 JSON ReAct 闭环协议继续执行。",
        );
        true
    }

    /// Polls the ReAct state machine to decide what the host should do next.
    pub fn poll_react(&mut self, host: ExecutionHost<'_>) -> ReactPoll {
        if !self.react.active {
            return ReactPoll::NotReact;
        }
        if !self.running {
            if let Some(ans) = &self.react.final_answer {
                return ReactPoll::Completed {
                    final_answer: ans.clone(),
                };
            }
            if let Some(reason) = &self.react.exhausted_reason {
                return ReactPoll::Exhausted {
                    reason: reason.clone(),
                };
            }
            return ReactPoll::NotReact;
        }
        if self.checkpoints.iter().any(|c| c.approved.is_none()) {
            return ReactPoll::WaitingApproval;
        }
        let run_id = self.run_id.clone().unwrap_or_default();

        // 1. Drain any pending tool calls queued from the previous model turn.
        while let Some(front) = self.react.pending_calls.front().cloned() {
            let step_idx = front.step_index;
            let Some(step) = self.plan.get(step_idx).cloned() else {
                self.react.pending_calls.pop_front();
                continue;
            };
            // If user rejected this step at an approval checkpoint, feed rejection back as Observation!
            if step.status == PlanStepStatus::Skipped {
                self.react.pending_calls.pop_front();
                let obs = json!({
                    "ok": false,
                    "errorCode": "USER_REJECTED_APPROVAL",
                    "error": step.summary.clone().unwrap_or_else(|| "用户拒绝了该步审批".into()),
                    "recoveryHint": "用户拒绝了此高危操作，请改用临时图层或向用户询问替代方案。"
                })
                .to_string();
                self.push_react_observation(&front.tool_call_id, obs);
                continue;
            }
            if matches!(
                step.status,
                PlanStepStatus::Completed | PlanStepStatus::Failed | PlanStepStatus::Aborted
            ) {
                self.react.pending_calls.pop_front();
                continue;
            }
            // Check duplicate failed call circuit breaker BEFORE approval or execution
            if self.react.failed_fingerprints.contains(&front.fingerprint) {
                self.react.pending_calls.pop_front();
                self.react.consecutive_errors += 1;
                let msg = format!(
                    "熔断拦截：禁止使用完全相同的参数重复调用已失败的工具 `{}`",
                    front.tool_name
                );
                if let Some(s) = self.plan.get_mut(step_idx) {
                    s.status = PlanStepStatus::Failed;
                    s.summary = Some(msg.clone());
                }
                self.log("guard", format!("[DUPLICATE_FAILED_CALL] {msg}"));
                let obs = json!({
                    "ok": false,
                    "errorCode": "DUPLICATE_FAILED_CALL",
                    "error": msg,
                    "recoveryHint": "请先调用 gis_inspect / gis_preview 核实图层结构与样例数据，或更换其他工具/参数重新尝试。"
                })
                .to_string();
                self.push_react_observation(&front.tool_call_id, obs);
                continue;
            }
            // Enforce L1/L2/L3 approval gate
            let already_approved = self.approved_steps.remove(&step.step_id);
            if !host.policy.allows(step.risk) && !already_approved {
                if let Some(s) = self.plan.get_mut(step_idx) {
                    s.status = PlanStepStatus::WaitingApproval;
                }
                let cp = ApprovalCheckpoint {
                    id: format!("cp-{}", uuid::Uuid::new_v4().simple()),
                    step_id: step.step_id.clone(),
                    kind: if step.risk == RiskLevel::L3 {
                        "risk_confirmation".into()
                    } else {
                        "plan_approval".into()
                    },
                    tool_name: step.tool_name.clone(),
                    risk: step.risk,
                    summary: format!(
                        "{}（{}，输入：{}）",
                        step.title,
                        step.tool_name,
                        step.input_handles.join(", ")
                    ),
                    title: if step.risk == RiskLevel::L3 {
                        format!("确认 L3 写入/导出操作：{}", step.title)
                    } else {
                        format!("确认执行步骤：{}", step.title)
                    },
                    warnings: Vec::new(),
                    option_continue: false,
                    approved: None,
                };
                self.checkpoints.push(cp);
                self.log(
                    "approval",
                    format!("等待人工确认：{} ({})", step.title, step.risk.as_str()),
                );
                return ReactPoll::WaitingApproval;
            }
            return ReactPoll::NeedToolStep { run_id, step_index: step_idx };
        }

        // 2. Check circuit breaker budgets before requesting another LLM turn.
        if self.react.consecutive_errors >= self.react.budget.max_consecutive_errors {
            let reason = format!(
                "连续自愈尝试达到上限（{} 次），已保留所有已生成的有效中间图层，请检查报错或补充指令后重试。",
                self.react.budget.max_consecutive_errors
            );
            return self.finish_react_exhausted(reason);
        }
        if self.react.iteration >= self.react.budget.max_iterations {
            let reason = format!(
                "已达到单次任务最大迭代步数上限（{} 轮），已保留所有中间产出。",
                self.react.budget.max_iterations
            );
            return self.finish_react_exhausted(reason);
        }

        // 3. Inject any mid-run user steering messages before next LLM turn.
        if !self.react.steer_queue.is_empty() {
            let steers: Vec<String> = self.react.steer_queue.drain(..).collect();
            for s in steers {
                self.react
                    .messages
                    .push(AgentChatMessage::user(format!("【用户实时纠偏指令】{s}")));
            }
        }

        // 4. Trim very old tool observations if message list grows large (keep system + user + recent 16).
        if self.react.messages.len() > 24 {
            let head: Vec<AgentChatMessage> = self.react.messages.iter().take(2).cloned().collect();
            let tail: Vec<AgentChatMessage> = self
                .react
                .messages
                .iter()
                .rev()
                .take(18)
                .cloned()
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect();
            let mut compacted = head;
            compacted.extend(tail);
            self.react.messages = compacted;
        }

        let next_iter = self.react.iteration + 1;
        let tools = if self.react.json_fallback_mode || self.handles.is_empty() {
            Vec::new()
        } else {
            react_tool_definitions()
        };
        ReactPoll::NeedModelTurn {
            run_id,
            iteration: next_iter,
            messages: self.react.messages.clone(),
            tools,
            json_fallback_mode: self.react.json_fallback_mode,
        }
    }

    fn finish_react_exhausted(&mut self, reason: String) -> ReactPoll {
        self.running = false;
        self.paused = false;
        self.react.exhausted_reason = Some(reason.clone());
        self.log("error", format!("ReAct 熔断停止：{reason}"));
        self.record_harness_turn_public("paused_on_error", reason.clone());
        ReactPoll::Exhausted { reason }
    }

    fn push_react_observation(&mut self, tool_call_id: &str, content: String) {
        if self.react.json_fallback_mode {
            self.react.messages.push(AgentChatMessage::user(format!(
                "【工具执行观测结果】\n{content}\n请根据该结果继续输出下一步 JSON（action 或 finalAnswer）。"
            )));
        } else {
            self.react
                .messages
                .push(AgentChatMessage::tool_result(tool_call_id, content));
        }
    }

    /// Accepts the LLM's response for the current ReAct iteration.
    pub fn accept_react_model_turn(
        &mut self,
        run_id: &str,
        raw_response: AgentTurnResponse,
    ) -> Result<(), String> {
        if !self.react.active || !self.running || self.run_id.as_deref() != Some(run_id) {
            return Ok(());
        }
        self.react.iteration += 1;
        let iter_num = self.react.iteration;

        let response = if self.react.json_fallback_mode && raw_response.tool_calls.is_empty() {
            parse_json_react_fallback(&raw_response.content).unwrap_or(raw_response)
        } else {
            raw_response
        };

        let thought_text = response
            .reasoning_content
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                let c = response.content.trim();
                (!c.is_empty() && !response.tool_calls.is_empty()).then_some(c)
            })
            .map(|s| s.chars().take(400).collect::<String>());

        if let Some(t) = &thought_text {
            self.react.latest_thought = Some(t.clone());
            self.last_plan_note = t.clone();
            self.log("agent", format!("第 {iter_num} 轮思考：{t}"));
        }

        self.react.messages.push(AgentChatMessage::assistant(
            if response.content.is_empty() {
                None
            } else {
                Some(response.content.clone())
            },
            response.reasoning_content.clone(),
            response.tool_calls.clone(),
        ));

        // No tool calls -> model concluded the task!
        if response.tool_calls.is_empty() {
            let temps = self.handles.values().filter(|h| h.is_temp).count();
            let final_ans = response.content.trim().to_string();
            let summary = if final_ans.is_empty() {
                format!("任务已完成（共 {iter_num} 轮思考 · {temps} 个临时产出）")
            } else {
                final_ans.clone()
            };
            self.react.final_answer = Some(summary.clone());
            self.running = false;
            self.paused = false;
            self.record_harness_turn_public("completed", summary.clone());
            self.log(
                "agent",
                format!("ReAct 闭环完成（共 {iter_num} 轮推理 · 产出 {temps} 个临时图层）"),
            );
            return Ok(());
        }

        // Queue each requested tool call as a dynamic PlanStep.
        let is_recovery = self.react.consecutive_errors > 0;
        for tc in response.tool_calls {
            let raw_name = tc.function.name.trim();
            let tool_owned = if raw_name.starts_with("gis_") {
                raw_name.to_string()
            } else {
                format!("gis_{raw_name}")
            };
            let Some(desc) = tool_descriptor(&tool_owned) else {
                // Unknown tool -> feed error directly back as Observation instead of aborting!
                let err_obs = json!({
                    "ok": false,
                    "errorCode": "UNKNOWN_TOOL",
                    "error": format!("工具 `{raw_name}` 不在受控白名单内"),
                    "recoveryHint": "请只使用工具列表中已注册的 gis_* 工具名称。"
                })
                .to_string();
                self.react.consecutive_errors += 1;
                self.push_react_observation(&tc.id, err_obs);
                continue;
            };
            let mut args: Map<String, Value> = match serde_json::from_str::<Value>(&tc.function.arguments) {
                Ok(Value::Object(map)) => map,
                Ok(_) => Map::new(),
                Err(e) => {
                    let err_obs = json!({
                        "ok": false,
                        "errorCode": "INVALID_TOOL_ARGS_JSON",
                        "error": format!("工具 `{}` 参数 JSON 解析失败：{e}", desc.name),
                        "recoveryHint": "请输出合法的 JSON 对象参数。"
                    })
                    .to_string();
                    self.react.consecutive_errors += 1;
                    self.push_react_observation(&tc.id, err_obs);
                    continue;
                }
            };
            normalize_model_args(desc.name, &mut args);
            let mut input_handles = extract_input_handles_from_args(&args);
            if input_handles.is_empty() {
                if let Some(primary) = self.handles.values().find(|h| !h.is_temp).map(|h| h.id.clone()) {
                    args.insert("sourceHandle".into(), json!(primary));
                    input_handles.push(primary);
                }
            }
            let stats_only_calc = desc.name == "gis_calc_geometry"
                && (args
                    .get("statsOnly")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false)
                    || args.get("createLayer").and_then(|v| v.as_bool()) == Some(false));
            let output_handle = if tool_produces_output(desc.name) && !stats_only_calc {
                Some(self.reserve_temp_id())
            } else {
                None
            };
            let step_idx = self.plan.len();
            let step_id = format!("step-{}", step_idx + 1);
            let title = if is_recovery {
                format!("{}（第 {} 轮自愈）", friendly_step_title(desc.name, &args), iter_num)
            } else {
                friendly_step_title(desc.name, &args)
            };
            let fingerprint = canonical_call_fingerprint(desc.name, &args);
            self.plan.push(PlanStep {
                step_id,
                title,
                tool_name: desc.name.to_string(),
                risk: desc.risk,
                status: PlanStepStatus::Pending,
                args,
                input_handles,
                output_handle,
                depends_on: Vec::new(),
                duration_ms: None,
                summary: None,
                warnings: Vec::new(),
                percent: None,
                iteration: iter_num,
                thought: thought_text.clone(),
                recovered: false,
            });
            self.react.pending_calls.push_back(PendingReactCall {
                tool_call_id: tc.id,
                step_index: step_idx,
                tool_name: desc.name.to_string(),
                fingerprint,
            });
        }
        Ok(())
    }

    /// Executes the next queued ReAct tool step, runs Smart Auto-CRS + Post-flight verification,
    /// and feeds a structured Observation back into the ReAct trajectory (never halting on first error).
    pub fn execute_react_step(&mut self, step_idx: usize, host: ExecutionHost<'_>) {
        let Some(front) = self.react.pending_calls.pop_front() else {
            return;
        };
        let Some(step) = self.plan.get(step_idx).cloned() else {
            return;
        };
        if let Some(s) = self.plan.get_mut(step_idx) {
            s.status = PlanStepStatus::Running;
            s.percent = Some(15.0);
        }

        // Preflight guardrails + Smart Auto-CRS
        let input_manifests: Vec<harness::SpatialManifest> = step
            .input_handles
            .iter()
            .filter_map(|id| {
                self.harness.manifests.get(id).cloned().or_else(|| {
                    self.handles
                        .get(id)
                        .map(|h| harness::build_spatial_manifest(h, None, Vec::new()))
                })
            })
            .collect();
        let manifest_refs: Vec<&harness::SpatialManifest> = input_manifests.iter().collect();
        let preflight = harness::evaluate_preflight_guardrails(&step.tool_name, &manifest_refs);
        let mut needs_metric_autocrs = false;
        let mut needs_mismatch_autocrs = false;
        let mut disjoint_err: Option<String> = None;
        let self_handles_metric = matches!(step.tool_name.as_str(), "gis_buffer" | "gis_calc_geometry");

        for decision in preflight {
            if decision.rule_code == "CRS_METRIC_ON_4326" {
                needs_metric_autocrs = true;
                if self_handles_metric {
                    self.log(
                        "auto-crs",
                        format!(
                            "检测到地理坐标系，{} 已自动启用当地米制投影/椭球精确算法。",
                            step.tool_name
                        ),
                    );
                }
            } else if decision.rule_code == "CRS_MISMATCH" {
                needs_mismatch_autocrs = true;
            } else if decision.rule_code == "BBOX_DISJOINT" && disjoint_err.is_none() {
                disjoint_err = Some(decision.message.clone());
            } else {
                self.log("guard", format!("[{}] {}", decision.rule_code, decision.message));
            }
        }

        if let Some(err_msg) = disjoint_err {
            self.record_react_step_failure(
                step_idx,
                &front,
                0,
                "BBOX_DISJOINT",
                err_msg,
                "两图层空间范围不相交，请核查图层句柄顺序或坐标系定义。",
            );
            return;
        }

        let autocrs_restore = if (needs_metric_autocrs && !self_handles_metric) || needs_mismatch_autocrs {
            self.prepare_auto_crs_inputs_public(&step, needs_metric_autocrs && !self_handles_metric)
        } else {
            None
        };

        let started = Instant::now();
        let result = self.execute_plan_tool_public(&step, host.database);
        if let Some(restore) = autocrs_restore {
            self.finish_auto_crs_public(restore, &step, result.is_ok());
        }
        let dur = started.elapsed().as_millis() as u64;

        match result {
            Ok((summary, warnings)) => {
                // Post-flight spatial verification (e.g. detect 0-feature output!)
                let mut postflight_error: Option<String> = None;
                let mut out_manifest_json: Option<Value> = None;
                if let Some(out_id) = &step.output_handle {
                    if let Some(out_handle) = self.handles.get(out_id).cloned() {
                        let input_count = step
                            .input_handles
                            .first()
                            .and_then(|id| self.handles.get(id))
                            .and_then(|h| h.feature_count);
                        let manifest = self
                            .harness
                            .manifests
                            .get(out_id)
                            .cloned()
                            .unwrap_or_else(|| harness::build_spatial_manifest(&out_handle, None, Vec::new()));
                        let report = harness::verify_postflight_step(&step.tool_name, input_count, &manifest);
                        let passed = report.passed;
                        self.harness.register_lineage(harness::HandleLineage {
                            handle_id: out_id.clone(),
                            step_id: step.step_id.clone(),
                            step_title: step.title.clone(),
                            tier: harness::execution_tier_for_tool(&step.tool_name),
                            tool_name: step.tool_name.clone(),
                            parent_handles: step.input_handles.clone(),
                            params: step.args.clone(),
                            succeeded: passed,
                        });
                        out_manifest_json = Some(json!({
                            "handle": out_id,
                            "featureCount": out_handle.feature_count,
                            "crs": out_handle.crs,
                            "geometryType": out_handle.geometry_type,
                        }));
                        if !passed {
                            let detail = report
                                .checks
                                .iter()
                                .filter(|c| matches!(c.status, harness::VerifierStatus::Fail))
                                .map(|c| format!("{}: {}", c.name, c.detail))
                                .collect::<Vec<_>>()
                                .join("；");
                            postflight_error = Some(if detail.is_empty() {
                                "产出 0 个要素或未通过空间结果核验".into()
                            } else {
                                detail
                            });
                        }
                    }
                }

                if let Some(pf_err) = postflight_error {
                    self.record_react_step_failure(
                        step_idx,
                        &front,
                        dur,
                        "POSTFLIGHT_VERIFY_FAILED",
                        pf_err,
                        "结果产出 0 要素或校验未通过。请查看下方 inputManifest.fields 和 sampleRows，检查字段名、单位或改用 gis_spatial_sql / gis_calc_geometry 重试。",
                    );
                    return;
                }

                // Success! Mark any earlier failed steps as recovered and reset consecutive error count.
                if self.react.consecutive_errors > 0 {
                    self.react.recovered_errors += self.react.consecutive_errors;
                    for prev in self.plan.iter_mut().take(step_idx) {
                        if prev.status == PlanStepStatus::Failed {
                            prev.recovered = true;
                        }
                    }
                    self.react.consecutive_errors = 0;
                    self.log("agent", format!("自愈成功：{} 已产出有效结果，继续推进任务。", step.title));
                }
                if let Some(s) = self.plan.get_mut(step_idx) {
                    s.status = PlanStepStatus::Completed;
                    s.percent = Some(100.0);
                    s.duration_ms = Some(dur);
                    s.summary = Some(summary.clone());
                    s.warnings = warnings.clone();
                }
                self.log("step", format!("{} 完成：{}（{} ms）", step.tool_name, summary, dur));

                let mut obs = json!({
                    "ok": true,
                    "tool": step.tool_name,
                    "summary": summary,
                    "durationMs": dur,
                    "warnings": warnings,
                });
                if let Some(om) = out_manifest_json {
                    obs["output"] = om;
                }
                // For inspect/preview, attach real sample fields/rows so the model immediately knows schema.
                if matches!(step.tool_name.as_str(), "gis_inspect" | "gis_preview") {
                    if let Some(src_path) = step
                        .input_handles
                        .first()
                        .and_then(|id| self.handles.get(id))
                        .map(|h| h.path.as_str())
                    {
                        if let Some(sample) = sample_layer_context(src_path) {
                            obs["layerDetails"] = sample;
                        }
                    }
                }
                self.push_react_observation(&front.tool_call_id, obs.to_string());
            }
            Err(err) => {
                self.record_react_step_failure(
                    step_idx,
                    &front,
                    dur,
                    "TOOL_EXECUTION_ERROR",
                    err,
                    "工具执行报错。请根据错误信息与 inputManifest 调整参数、先调用 gis_inspect/gis_preview 探查数据结构，或改用替代工具（如 gis_spatial_sql / gis_micro_op）重试。",
                );
            }
        }
    }

    fn record_react_step_failure(
        &mut self,
        step_idx: usize,
        call: &PendingReactCall,
        dur: u64,
        error_code: &str,
        error_msg: String,
        recovery_hint: &str,
    ) {
        self.react.consecutive_errors += 1;
        self.react.failed_fingerprints.insert(call.fingerprint.clone());
        let step_inputs = self
            .plan
            .get(step_idx)
            .map(|s| s.input_handles.clone())
            .unwrap_or_default();
        if let Some(s) = self.plan.get_mut(step_idx) {
            s.status = PlanStepStatus::Failed;
            s.duration_ms = Some(dur);
            s.summary = Some(error_msg.clone());
        }
        self.log(
            "warn",
            format!(
                "{} 未通过（{}），正在将诊断上下文回传模型自动切换方案（第 {}/{} 次自愈）…",
                call.tool_name,
                error_msg,
                self.react.consecutive_errors,
                self.react.budget.max_consecutive_errors
            ),
        );
        let input_sample = step_inputs
            .first()
            .and_then(|id| self.handles.get(id))
            .and_then(|h| sample_layer_context(&h.path));
        let preserved: Vec<String> = self
            .handles
            .values()
            .filter(|h| h.is_temp)
            .map(|h| h.id.clone())
            .collect();
        let obs = json!({
            "ok": false,
            "errorCode": error_code,
            "tool": call.tool_name,
            "error": error_msg,
            "inputManifest": input_sample,
            "preservedHandles": preserved,
            "recoveryHint": recovery_hint,
        })
        .to_string();
        self.push_react_observation(&call.tool_call_id, obs);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn make_buildings_session() -> (AgentSession, String) {
        let mut session = AgentSession::new();
        let dir = PathBuf::from(&session.temp_dir);
        let path = dir.join("react_buildings.geojson");
        std::fs::write(
            &path,
            r#"{"type":"FeatureCollection","features":[
                {"type":"Feature","properties":{"name":"small","floors":2},"geometry":{"type":"Polygon","coordinates":[[[103.5600,30.9500],[103.5601,30.9500],[103.5601,30.9501],[103.5600,30.9501],[103.5600,30.9500]]]}},
                {"type":"Feature","properties":{"name":"large","floors":12},"geometry":{"type":"Polygon","coordinates":[[[103.5610,30.9500],[103.5616,30.9500],[103.5616,30.9505],[103.5610,30.9505],[103.5610,30.9500]]]}}
            ]}"#,
        )
        .unwrap();
        let h = session.register_file(path.display().to_string(), "react_buildings.geojson");
        (session, h.id)
    }

    #[test]
    fn react_loop_self_heals_after_failure_and_prunes_failed_step_from_lineage() {
        if gis_core::gdal_ffi::gdal(None).is_err() {
            return;
        }
        let (mut session, hid) = make_buildings_session();
        let host = ExecutionHost::files(true, true);
        session.begin_react_run("筛选面积大于500平的楼宇").unwrap();
        let run_id = session.run_id.clone().unwrap();

        // Turn 1: model guesses an invalid/unknown tool or failing call
        assert!(matches!(session.poll_react(host), ReactPoll::NeedModelTurn { iteration: 1, .. }));
        session
            .accept_react_model_turn(
                &run_id,
                AgentTurnResponse {
                    content: "先尝试直接过滤".into(),
                    reasoning_content: Some("尝试直接过滤 area > 500".into()),
                    tool_calls: vec![ToolCall {
                        id: "c1".into(),
                        call_type: "function".into(),
                        function: ToolCallFunction {
                            name: "gis_attribute_filter".into(),
                            arguments: json!({"sourceHandle": hid, "where": "floors > 999"}).to_string(),
                        },
                    }],
                },
            )
            .unwrap();
        // Execute Turn 1 tool -> produces 0 features -> Post-flight fails, loop stays alive!
        let step_idx = match session.poll_react(host) {
            ReactPoll::NeedToolStep { step_index, .. } => step_index,
            other => panic!("expected NeedToolStep, got {other:?}"),
        };
        session.execute_react_step(step_idx, host);
        assert!(session.running, "ReAct loop must NOT halt on first 0-feature failure");
        assert_eq!(session.react.consecutive_errors, 1);

        // Turn 2: model sees 0-feature observation + sample rows and self-heals via gis_calc_geometry
        assert!(matches!(session.poll_react(host), ReactPoll::NeedModelTurn { iteration: 2, .. }));
        session
            .accept_react_model_turn(
                &run_id,
                AgentTurnResponse {
                    content: "改用几何面积计算".into(),
                    reasoning_content: Some("上一步产出0要素，改先计算真实面积 area_m2".into()),
                    tool_calls: vec![ToolCall {
                        id: "c2".into(),
                        call_type: "function".into(),
                        function: ToolCallFunction {
                            name: "gis_calc_geometry".into(),
                            arguments: json!({"sourceHandle": hid}).to_string(),
                        },
                    }],
                },
            )
            .unwrap();
        let step_idx2 = match session.poll_react(host) {
            ReactPoll::NeedToolStep { step_index, .. } => step_index,
            other => panic!("expected NeedToolStep, got {other:?}"),
        };
        session.execute_react_step(step_idx2, host);
        assert_eq!(session.react.consecutive_errors, 0, "consecutive errors reset on recovery");
        assert!(session.plan[0].recovered, "earlier failed step should be marked recovered");
        let calc_out = session.plan[step_idx2].output_handle.clone().unwrap();

        // Turn 3: filter area_m2 > 500
        assert!(matches!(session.poll_react(host), ReactPoll::NeedModelTurn { iteration: 3, .. }));
        session
            .accept_react_model_turn(
                &run_id,
                AgentTurnResponse {
                    content: "过滤面积大于500平".into(),
                    reasoning_content: None,
                    tool_calls: vec![ToolCall {
                        id: "c3".into(),
                        call_type: "function".into(),
                        function: ToolCallFunction {
                            name: "gis_attribute_filter".into(),
                            arguments: json!({"sourceHandle": calc_out, "where": "area_m2 > 500"}).to_string(),
                        },
                    }],
                },
            )
            .unwrap();
        let step_idx3 = match session.poll_react(host) {
            ReactPoll::NeedToolStep { step_index, .. } => step_index,
            other => panic!("expected NeedToolStep, got {other:?}"),
        };
        session.execute_react_step(step_idx3, host);
        let final_handle = session.plan[step_idx3].output_handle.clone().unwrap();
        assert_eq!(session.handles.get(&final_handle).and_then(|h| h.feature_count), Some(1));

        // Turn 4: model concludes with final answer
        assert!(matches!(session.poll_react(host), ReactPoll::NeedModelTurn { iteration: 4, .. }));
        session
            .accept_react_model_turn(
                &run_id,
                AgentTurnResponse {
                    content: format!("已完成筛选，共保留 1 栋大于 500 m² 的楼宇（{final_handle}）。"),
                    reasoning_content: None,
                    tool_calls: Vec::new(),
                },
            )
            .unwrap();
        assert!(matches!(session.poll_react(host), ReactPoll::Completed { .. }));

        // Clean lineage template must only contain the 2 successful steps (pruning failed step 1!)
        let tpl = session
            .compile_lineage_to_template("面积筛选模板", &final_handle)
            .expect("compile clean lineage");
        assert_eq!(tpl.steps.len(), 2, "failed exploration step must be pruned: {:?}", tpl.steps);
    }

    #[test]
    fn react_loop_circuit_breaker_blocks_duplicate_failed_calls() {
        let (mut session, hid) = make_buildings_session();
        let host = ExecutionHost::files(true, true);
        session.begin_react_run("测试熔断").unwrap();
        let run_id = session.run_id.clone().unwrap();

        let bad_args = json!({
            "sourceHandle": hid,
            "targetCrs": "INVALID:CRS"
        })
        .to_string();
        for round in 1..=4 {
            match session.poll_react(host) {
                ReactPoll::NeedModelTurn { .. } => {
                    session
                        .accept_react_model_turn(
                            &run_id,
                            AgentTurnResponse {
                                content: String::new(),
                                reasoning_content: None,
                                tool_calls: vec![ToolCall {
                                    id: format!("dup_{round}"),
                                    call_type: "function".into(),
                                    function: ToolCallFunction {
                                        name: "gis_reproject".into(),
                                        arguments: bad_args.clone(),
                                    },
                                }],
                            },
                        )
                        .unwrap();
                    if let ReactPoll::NeedToolStep { step_index, .. } = session.poll_react(host) {
                        session.execute_react_step(step_index, host);
                    }
                }
                ReactPoll::Exhausted { .. } => break,
                other => panic!("unexpected poll at round {round}: {other:?}"),
            }
        }
        assert!(
            matches!(session.poll_react(host), ReactPoll::Exhausted { .. }),
            "circuit breaker must trip after max_consecutive_errors"
        );
        assert!(
            session.logs.iter().any(|l| l.contains("[DUPLICATE_FAILED_CALL]")),
            "duplicate failed call must be intercepted: {:?}",
            session.logs
        );
    }

    #[test]
    fn json_react_fallback_parses_action_and_final_answer() {
        let act = parse_json_react_fallback(
            r#"{"thought":"先检查字段","action":{"toolName":"gis_inspect","args":{"sourceHandle":"L1"}}}"#,
        )
        .unwrap();
        assert_eq!(act.tool_calls.len(), 1);
        assert_eq!(act.tool_calls[0].function.name, "gis_inspect");
        assert_eq!(act.reasoning_content.as_deref(), Some("先检查字段"));

        let fin = parse_json_react_fallback(
            r#"{"thought":"已全部完成","finalAnswer":"共筛选出 8979 栋楼宇"}"#,
        )
        .unwrap();
        assert!(fin.tool_calls.is_empty());
        assert_eq!(fin.content, "共筛选出 8979 栋楼宇");
    }
}
