use super::host::{requires_database, ApprovalPolicy, ExecutionHost};
use super::*;

impl AgentSession {
    /// Temporary processing authorization never implies authorization for L3 exports.
    pub fn advance_with_policy(&mut self, all: bool, temp: bool) -> Result<(), String> {
        // Legacy callers may enable temporary approval after a checkpoint was issued.
        if let Some(cp) = self
            .checkpoints
            .first()
            .filter(|c| temp && c.risk == RiskLevel::L2 && !c.option_continue)
        {
            let id = cp.id.clone();
            let run = self.run_id.clone().ok_or("运行未初始化")?;
            self.resolve_checkpoint_by_id(&run, &id, true)?;
        }
        self.advance(ExecutionHost::files(all, temp));
        Ok(())
    }

    pub fn advance(&mut self, host: ExecutionHost<'_>) {
        self.process_plan_loop(host, false);
    }

    pub fn advance_step(&mut self, host: ExecutionHost<'_>) -> bool {
        self.process_plan_loop(host, true)
    }

    pub fn plan_all_completed(&self) -> bool {
        !self.plan.is_empty()
            && self.plan.iter().all(|s| {
                s.status == PlanStepStatus::Completed || s.status == PlanStepStatus::Skipped
            })
    }

    /// Advances execution until completed or waiting for an approval checkpoint.
    pub fn process_plan(&mut self, auto_approve_all: bool) {
        self.process_plan_with_db(auto_approve_all, None);
    }

    /// Like `process_plan`, but injects a host executor for database L3 tools (K18).
    pub fn process_plan_with_db(
        &mut self,
        auto_approve_all: bool,
        db_executor: Option<DbToolExecutor<'_>>,
    ) {
        self.advance(ExecutionHost {
            policy: ApprovalPolicy::from_flags(auto_approve_all, false),
            database: db_executor,
        });
    }

    /// Executes at most one plan action per call so UI controls (pause / stop /
    /// steer / reject) remain responsive between steps (K09).
    pub fn process_plan_step_with_db(
        &mut self,
        auto_approve_all: bool,
        db_executor: Option<DbToolExecutor<'_>>,
    ) -> bool {
        self.advance_step(ExecutionHost {
            policy: ApprovalPolicy::from_flags(auto_approve_all, false),
            database: db_executor,
        })
    }

    pub fn process_plan_step(&mut self, auto_approve_all: bool) -> bool {
        self.process_plan_step_with_db(auto_approve_all, None)
    }

    pub(crate) fn record_harness_turn_public(&mut self, status: &str, summary: String) {
        self.record_harness_turn(status, summary);
    }

    pub(crate) fn execute_plan_tool_public(
        &mut self,
        step: &PlanStep,
        db_executor: Option<DbToolExecutor<'_>>,
    ) -> Result<(String, Vec<String>), String> {
        self.execute_plan_tool(step, db_executor)
    }

    pub(crate) fn prepare_auto_crs_inputs_public(
        &mut self,
        step: &PlanStep,
        to_metric: bool,
    ) -> Option<AutoCrsRestore> {
        self.prepare_auto_crs_inputs(step, to_metric)
    }

    pub(crate) fn finish_auto_crs_public(
        &mut self,
        restore: AutoCrsRestore,
        step: &PlanStep,
        succeeded: bool,
    ) {
        self.finish_auto_crs(restore, step, succeeded);
    }

    /// Records one Spatial Harness turn-memory entry for the current run.
    /// `record_turn("completed", ..)` clears the active FailureFrame; a
    /// `paused_on_error` entry keeps it for the next turn to resume from.
    fn record_harness_turn(&mut self, status: &str, summary: String) {
        let Some(run_id) = self.run_id.clone() else {
            return;
        };
        let prompt = self
            .history
            .last()
            .map(|entry| entry.prompt.clone())
            .unwrap_or_default();
        let created: Vec<String> = self
            .plan
            .iter()
            .filter(|step| step.status == PlanStepStatus::Completed)
            .filter_map(|step| step.output_handle.clone())
            .collect();
        self.harness.record_turn(
            run_id,
            prompt,
            summary,
            created,
            status,
            chrono::Local::now().to_rfc3339(),
        );
    }

    fn process_plan_loop(&mut self, host: ExecutionHost<'_>, one_step: bool) -> bool {
        if !self.running {
            return false;
        }
        loop {
            if !self.running {
                return false;
            }
            if self.checkpoints.iter().any(|c| c.approved.is_none()) {
                return true; // awaiting user decision
            }
            if self.pause_requested {
                self.pause_requested = false;
                self.paused = true;
                let cp = ApprovalCheckpoint {
                    id: format!("cp-{}", Uuid::new_v4().simple()),
                    step_id: String::new(),
                    kind: "plan_approval".into(),
                    tool_name: "pause".into(),
                    risk: RiskLevel::L1,
                    summary: "已在本步结束后暂停，可继续执行或取消".into(),
                    title: "已在本步结束后暂停，可补充纠偏指令或继续执行".into(),
                    warnings: Vec::new(),
                    option_continue: true,
                    approved: None,
                };
                self.checkpoints.push(cp);
                self.log("agent", "已在本步结束后暂停，等待继续确认");
                return true;
            }
            let next_idx = self.plan.iter().position(|s| {
                !matches!(
                    s.status,
                    PlanStepStatus::Completed
                        | PlanStepStatus::Skipped
                        | PlanStepStatus::Failed
                        | PlanStepStatus::Aborted
                )
            });
            let Some(idx) = next_idx else {
                self.running = false;
                self.paused = false;
                let temps = self.handles.values().filter(|h| h.is_temp).count();
                let summary = format!("运行完成（{temps} 个临时产出）");
                self.record_harness_turn("completed", summary.clone());
                self.log("agent", summary);
                return false;
            };
            let step = self.plan[idx].clone();
            // A reserved output ID is not evidence that the producer succeeded.
            let blocked = step.depends_on.iter().any(|id| {
                let Some(dep) = self.plan.iter().find(|s| &s.step_id == id) else {
                    return true;
                };
                match dep.status {
                    PlanStepStatus::Completed => dep.output_handle.as_ref().is_some_and(|h| {
                        step.input_handles.contains(h) && !self.handles.contains_key(h)
                    }),
                    _ => true,
                }
            });
            if blocked {
                if let Some(s) = self.plan.get_mut(idx) {
                    s.status = PlanStepStatus::Skipped;
                    s.summary = Some("前置步骤未完成，已跳过".into());
                }
                if one_step {
                    return true;
                }
                continue;
            }
            let already_approved = self.approved_steps.remove(&step.step_id);
            if !host.policy.allows(step.risk) && !already_approved {
                let kind = if step.risk == RiskLevel::L3 {
                    "risk_confirmation"
                } else {
                    "plan_approval"
                };
                let title = if step.risk == RiskLevel::L3 {
                    format!("确认写入/导出：{}", step.tool_name)
                } else {
                    format!("确认执行分析步骤：{}", step.tool_name)
                };
                let warnings = vec![format!("{} · {}", step.risk.as_str(), step.title)];
                if let Some(s) = self.plan.get_mut(idx) {
                    s.status = PlanStepStatus::WaitingApproval;
                }
                self.checkpoints.push(ApprovalCheckpoint {
                    id: format!("cp-{}", Uuid::new_v4().simple()),
                    step_id: step.step_id.clone(),
                    kind: kind.into(),
                    tool_name: step.tool_name.clone(),
                    risk: step.risk,
                    summary: format!(
                        "{} 将作用于 {}（{}）。",
                        step.title,
                        step.input_handles.join(" + "),
                        step.risk.as_str()
                    ),
                    title,
                    warnings,
                    option_continue: false,
                    approved: None,
                });
                self.log(
                    "guard",
                    format!("等待用户确认[{kind}]：{} ({})", step.title, step.tool_name),
                );
                return true;
            }
            // Spatial Harness deterministic pre-flight physics guardrails (CRS / SRID / BBox).
            let input_manifests: Vec<&harness::SpatialManifest> = step
                .input_handles
                .iter()
                .filter_map(|id| self.harness.manifests.get(id))
                .collect();
            let preflight_decisions =
                harness::evaluate_preflight_guardrails(&step.tool_name, &input_manifests);
            let mut disjoint_block: Option<String> = None;
            let mut needs_metric_autocrs = false;
            let mut needs_mismatch_autocrs = false;
            let self_handles_metric_crs = matches!(
                step.tool_name.as_str(),
                "gis_buffer" | "gis_calc_geometry"
            );
            for decision in preflight_decisions {
                if decision.rule_code == "CRS_METRIC_ON_4326" {
                    needs_metric_autocrs = true;
                    if self_handles_metric_crs {
                        self.log(
                            "auto-crs",
                            format!(
                                "检测到输入图层为地理坐标系，{} 已自动启用当地米制投影/椭球精确算法，无需手动转换坐标系。",
                                step.tool_name
                            ),
                        );
                    }
                } else if decision.rule_code == "CRS_MISMATCH" {
                    needs_mismatch_autocrs = true;
                } else {
                    self.log(
                        "guard",
                        format!("[{}] {}", decision.rule_code, decision.message),
                    );
                }
                if decision.rule_code == "BBOX_DISJOINT" && disjoint_block.is_none() {
                    let fix = decision
                        .suggested_fix
                        .as_deref()
                        .map(|s| format!(" 建议：{s}"))
                        .unwrap_or_default();
                    disjoint_block = Some(format!("{}{fix}", decision.message));
                }
                self.harness
                    .push_event(harness::HarnessEvent::GuardrailTriggered {
                        step_id: step.step_id.clone(),
                        decision,
                    });
            }
            if let Some(block_msg) = disjoint_block {
                if let Some(s) = self.plan.get_mut(idx) {
                    s.status = PlanStepStatus::Failed;
                    s.summary = Some(block_msg.clone());
                }
                let preserved_handles: Vec<String> = self
                    .handles
                    .values()
                    .filter(|h| h.is_temp)
                    .map(|h| h.id.clone())
                    .collect();
                let remaining_step_ids: Vec<String> = self
                    .plan
                    .iter()
                    .filter(|s| s.status == PlanStepStatus::Pending)
                    .map(|s| s.step_id.clone())
                    .collect();
                self.harness.record_step_failure(harness::FailureFrame {
                    failed_step_id: step.step_id.clone(),
                    step_title: step.title.clone(),
                    tier: harness::execution_tier_for_tool(&step.tool_name),
                    tool_name: step.tool_name.clone(),
                    input_handles: step.input_handles.clone(),
                    params: step.args.clone(),
                    error_code: "BBOX_DISJOINT".into(),
                    error_message: block_msg.clone(),
                    preserved_handles,
                    remaining_step_ids,
                    auto_repair_attempts: 0,
                });
                self.log(
                    "error",
                    format!("前置空间物理护栏拦截：{} -> {}", step.title, block_msg),
                );
                self.record_harness_turn("paused_on_error", block_msg.clone());
                self.running = false;
                return false;
            }
            if let Some(s) = self.plan.get_mut(idx) {
                s.status = PlanStepStatus::Running;
                s.percent = Some(10.0);
            }
            // Smart Auto-CRS Middleware:
            // Transparently reproject geographic inputs to optimal local UTM for metric/planar tools,
            // or align mismatched CRSs for two-layer overlays, then restore original handles & CRS.
            let autocrs_restore = if (needs_metric_autocrs && !self_handles_metric_crs)
                || needs_mismatch_autocrs
            {
                self.prepare_auto_crs_inputs(&step, needs_metric_autocrs && !self_handles_metric_crs)
            } else {
                None
            };
            let started = Instant::now();
            let result = self.execute_plan_tool(&step, host.database);
            if let Some(restore) = autocrs_restore {
                self.finish_auto_crs(restore, &step, result.is_ok());
            }
            let dur = started.elapsed().as_millis() as u64;
            match result {
                Ok((summary, warnings)) => {
                    let completed_output = self.plan.get(idx).and_then(|s| s.output_handle.clone());
                    if let Some(s) = self.plan.get_mut(idx) {
                        s.status = PlanStepStatus::Completed;
                        s.percent = Some(100.0);
                        s.duration_ms = Some(dur);
                        s.summary = Some(summary.clone());
                        s.warnings = warnings;
                    }
                    if let Some(out_id) = completed_output {
                        if let Some(out_handle) = self.handles.get(&out_id).cloned() {
                            let input_count = step
                                .input_handles
                                .first()
                                .and_then(|id| self.handles.get(id))
                                .and_then(|h| h.feature_count);
                            let manifest = self
                                .harness
                                .manifests
                                .get(&out_id)
                                .cloned()
                                .unwrap_or_else(|| {
                                    harness::build_spatial_manifest(&out_handle, None, Vec::new())
                                });
                            let report = harness::verify_postflight_step(
                                &step.tool_name,
                                input_count,
                                &manifest,
                            );
                            let verify_passed = report.passed;
                            let failed_detail = report
                                .checks
                                .iter()
                                .filter(|c| matches!(c.status, harness::VerifierStatus::Fail))
                                .map(|c| format!("{}: {}", c.name, c.detail))
                                .collect::<Vec<_>>()
                                .join("；");
                            self.harness.upsert_manifest(manifest);
                            self.harness.register_lineage(harness::HandleLineage {
                                handle_id: out_id.clone(),
                                step_id: step.step_id.clone(),
                                step_title: step.title.clone(),
                                tool_name: step.tool_name.clone(),
                                tier: harness::execution_tier_for_tool(&step.tool_name),
                                parent_handles: step.input_handles.clone(),
                                params: step.args.clone(),
                                succeeded: verify_passed,
                            });
                            self.harness
                                .push_event(harness::HarnessEvent::StepVerified {
                                    step_id: step.step_id.clone(),
                                    output_handle: Some(out_id),
                                    report,
                                });
                            if !verify_passed {
                                let preserved_handles: Vec<String> = self
                                    .handles
                                    .values()
                                    .filter(|h| h.is_temp)
                                    .map(|h| h.id.clone())
                                    .collect();
                                let remaining_step_ids: Vec<String> = self
                                    .plan
                                    .iter()
                                    .filter(|s| s.status == PlanStepStatus::Pending)
                                    .map(|s| s.step_id.clone())
                                    .collect();
                                let msg = if failed_detail.is_empty() {
                                    "Post-flight 空间校验未通过".to_string()
                                } else {
                                    failed_detail
                                };
                                self.harness.record_step_failure(harness::FailureFrame {
                                    failed_step_id: step.step_id.clone(),
                                    step_title: step.title.clone(),
                                    tier: harness::execution_tier_for_tool(&step.tool_name),
                                    tool_name: step.tool_name.clone(),
                                    input_handles: step.input_handles.clone(),
                                    params: step.args.clone(),
                                    error_code: "POSTFLIGHT_VERIFY_FAILED".into(),
                                    error_message: msg.clone(),
                                    preserved_handles,
                                    remaining_step_ids,
                                    auto_repair_attempts: 0,
                                });
                                self.log("guard", format!("[POSTFLIGHT_VERIFY_FAILED] {msg}"));
                                if let Some(s) = self.plan.get_mut(idx) {
                                    s.status = PlanStepStatus::Failed;
                                    s.summary =
                                        Some(format!("{summary}（Post-flight 校验未通过：{msg}）"));
                                }
                                self.log(
                                    "error",
                                    format!("{} post-flight 校验未通过：{msg}", step.tool_name),
                                );
                                self.record_harness_turn("paused_on_error", msg);
                                self.running = false;
                                return false;
                            }
                        }
                    }
                    self.log(
                        "step",
                        format!("{} 完成：{}（{} ms）", step.tool_name, summary, dur),
                    );
                }
                Err(err) => {
                    if let Some(s) = self.plan.get_mut(idx) {
                        s.status = PlanStepStatus::Failed;
                        s.duration_ms = Some(dur);
                        s.summary = Some(err.clone());
                    }
                    let preserved_handles: Vec<String> = self
                        .handles
                        .values()
                        .filter(|h| h.is_temp)
                        .map(|h| h.id.clone())
                        .collect();
                    let remaining_step_ids: Vec<String> = self
                        .plan
                        .iter()
                        .filter(|s| s.status == PlanStepStatus::Pending)
                        .map(|s| s.step_id.clone())
                        .collect();
                    self.harness.record_step_failure(harness::FailureFrame {
                        failed_step_id: step.step_id.clone(),
                        step_title: step.title.clone(),
                        tier: harness::execution_tier_for_tool(&step.tool_name),
                        tool_name: step.tool_name.clone(),
                        input_handles: step.input_handles.clone(),
                        params: step.args.clone(),
                        error_code: "TOOL_EXECUTION_ERROR".into(),
                        error_message: err.clone(),
                        preserved_handles,
                        remaining_step_ids,
                        auto_repair_attempts: 0,
                    });
                    self.log("error", format!("{} 失败：{}", step.tool_name, err));
                    self.record_harness_turn("paused_on_error", err.clone());
                    self.running = false;
                    return false;
                }
            }
            if one_step {
                if self.plan.iter().all(|s| {
                    matches!(
                        s.status,
                        PlanStepStatus::Completed
                            | PlanStepStatus::Skipped
                            | PlanStepStatus::Failed
                            | PlanStepStatus::Aborted
                    )
                }) {
                    self.running = false;
                    self.paused = false;
                    let temps = self.handles.values().filter(|h| h.is_temp).count();
                    let summary = format!("运行完成（{temps} 个临时产出）");
                    self.record_harness_turn("completed", summary.clone());
                    self.log("agent", summary);
                    return false;
                }
                return self.running;
            }
        }
    }

    pub(super) fn execute_plan_tool(
        &mut self,
        step: &PlanStep,
        db_executor: Option<DbToolExecutor<'_>>,
    ) -> Result<(String, Vec<String>), String> {
        let input_id = step
            .input_handles
            .first()
            .cloned()
            .or_else(|| {
                step.args
                    .get("sourceHandle")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string())
            })
            .unwrap_or_default();
        let input_handle = if input_id.is_empty() {
            None
        } else {
            self.handles.get(&input_id).cloned()
        };
        #[cfg(feature = "standalone-overlay")]
        if step.args.get("overlayVersion").and_then(|v| v.as_u64()) == Some(1) {
            return vector_tools::overlay::run(self, step);
        }
        match step.tool_name.as_str() {
            "gis_inspect" => {
                let h = input_handle.ok_or("缺少输入图层句柄")?;
                let info =
                    gis_core::gdal_ffi::gdal_inspect(&gis_core::gdal_ffi::GdalInspectRequest {
                        path: h.path.clone(),
                        open_options: Vec::new(),
                        gdal_bin: None,
                        env: BTreeMap::new(),
                    })
                    .map_err(|e| e.to_string())?;
                let mut h2 = h.clone();
                if let Some(layer) = info.layers.first() {
                    h2.geometry_type = layer.geometry_type.clone();
                    h2.feature_count = layer.feature_count.map(|v| v as usize);
                    h2.crs = layer.crs.clone();
                    self.handles.insert(h2.id.clone(), h2);
                }
                let summary = if let Some(layer) = info.layers.first() {
                    let mut parts = vec![
                        format!("Driver={}", info.driver_short_name),
                        format!("Layers={}", info.layers.len()),
                        format!("First={}", layer.name),
                    ];
                    if let Some(ref gt) = layer.geometry_type {
                        parts.push(format!("类型={gt}"));
                    }
                    if let Some(fc) = layer.feature_count {
                        parts.push(format!("要素数={fc}"));
                    }
                    if let Some(ref crs) = layer.crs {
                        parts.push(format!("CRS={crs}"));
                    }
                    parts.join(" | ")
                } else {
                    format!("Driver={} | Layers=0", info.driver_short_name)
                };
                Ok((summary, Vec::new()))
            }
            "gis_preview" => {
                let h = input_handle.ok_or("缺少输入图层句柄")?;
                let layer =
                    gis_core::gdal_ffi::gdal_inspect(&gis_core::gdal_ffi::GdalInspectRequest {
                        path: h.path.clone(),
                        open_options: Vec::new(),
                        gdal_bin: None,
                        env: BTreeMap::new(),
                    })
                    .map_err(|e| e.to_string())?
                    .layers
                    .first()
                    .map(|l| l.name.clone())
                    .ok_or("未找到图层")?;
                let prev = gis_core::gdal_ffi::gdal_preview_attributes(
                    &gis_core::gdal_ffi::GdalPreviewRequest {
                        path: h.path,
                        layer_name: layer,
                        limit: 100,
                        max_bytes: Some(16 * 1024 * 1024),
                        open_options: Vec::new(),
                        gdal_bin: None,
                        env: BTreeMap::new(),
                    },
                )
                .map_err(|e| e.to_string())?;
                Ok((
                    format!(
                        "预览 {} 个要素 / {} 个字段",
                        prev.rows.len(),
                        prev.rows.first().map(|r| r.len()).unwrap_or(0)
                    ),
                    Vec::new(),
                ))
            }
            "gis_check_geometry" | "gis_topology_check" => {
                let h = input_handle.ok_or("缺少输入图层句柄")?;
                let res = gis_core::spatial_ops::geos_single_layer_op(
                    &gis_core::spatial_ops::GeosSingleLayerOpRequest {
                        operation: "check_geometry".into(),
                        input_path: h.path,
                        output_path: None,
                        driver_name: None,
                        layer_name: None,
                        output_layer_name: None,
                        distance: None,
                        quad_segs: None,
                        tolerance: None,
                        preserve_topology: false,
                        gdal_bin: None,
                        env: BTreeMap::new(),
                    },
                )
                .map_err(|e| e.to_string())?;
                let warnings = if res.invalid_count > 0 {
                    vec![format!(
                        "发现 {} 个拓扑/几何异常（示例：{}）",
                        res.invalid_count,
                        res.invalid_samples.first().cloned().unwrap_or_default()
                    )]
                } else {
                    Vec::new()
                };
                let label = if step.tool_name == "gis_topology_check" {
                    "拓扑质检"
                } else {
                    "几何检查"
                };
                Ok((
                    format!(
                        "{label}完成：{} 个要素，{} 个异常（自相交/非法环/空几何）",
                        res.feature_count, res.invalid_count
                    ),
                    warnings,
                ))
            }
            "gis_fix_geometry" | "gis_simplify" | "gis_centroid" | "gis_convex_hull"
            | "gis_buffer" => {
                let h = input_handle.ok_or("缺少输入图层句柄")?;
                let out_id = step.output_handle.clone().ok_or("缺少输出句柄")?;
                let out_path = PathBuf::from(&self.temp_dir).join(format!("{out_id}.gpkg"));
                let op = match step.tool_name.as_str() {
                    "gis_fix_geometry" => "fix_geometry",
                    "gis_simplify" => "simplify",
                    "gis_centroid" => "centroid",
                    "gis_convex_hull" => "convex_hull",
                    _ => "buffer",
                };
                let cap_style: Option<String> = if op == "buffer" {
                    let raw = step
                        .args
                        .get("capStyle")
                        .or_else(|| step.args.get("endCapStyle"))
                        .and_then(|v| v.as_str())
                        .map(|s| s.trim().to_ascii_lowercase())
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| "round".to_string());
                    if !matches!(raw.as_str(), "round" | "flat" | "square") {
                        return Err(format!(
                            "gis_buffer capStyle 必须是 round / flat / square，收到：{raw}"
                        ));
                    }
                    Some(raw)
                } else {
                    None
                };
                let cap_label = match cap_style.as_deref() {
                    Some("flat") => "平端头",
                    Some("square") => "方端头",
                    _ => "圆端头",
                };
                if op == "buffer" {
                    let meters = step
                        .args
                        .get("distanceMeters")
                        .and_then(|v| v.as_f64())
                        .unwrap_or(500.0);
                    let is_geo = h
                        .crs
                        .as_deref()
                        .map(|c| c.contains("4326") || c.to_ascii_uppercase().contains("WGS"))
                        .unwrap_or(true);
                    if is_geo {
                        // Resolve local UTM zone from layer bbox centroid for true metric buffering on EPSG:4326.
                        let bbox_opt = self
                            .harness
                            .manifests
                            .get(&h.id)
                            .and_then(|m| m.bbox)
                            .or_else(|| {
                                gis_core::gdal_ffi::gdal_inspect(
                                    &gis_core::gdal_ffi::GdalInspectRequest {
                                        path: h.path.clone(),
                                        open_options: Vec::new(),
                                        gdal_bin: None,
                                        env: BTreeMap::new(),
                                    },
                                )
                                .ok()
                                .and_then(|info| {
                                    info.layers
                                        .first()
                                        .and_then(|l| l.extent.as_ref())
                                        .map(|e| [e.min_x, e.min_y, e.max_x, e.max_y])
                                })
                            });
                        if let Some([min_x, min_y, max_x, max_y]) = bbox_opt {
                            let lon = (min_x + max_x) * 0.5;
                            let lat = (min_y + max_y) * 0.5;
                            if lon.is_finite()
                                && lat.is_finite()
                                && (-180.0..=180.0).contains(&lon)
                                && (-84.0..=84.0).contains(&lat)
                            {
                                let zone = (((lon + 180.0) / 6.0).floor() as i32).clamp(0, 59) + 1;
                                let utm_epsg = if lat >= 0.0 {
                                    32600 + zone
                                } else {
                                    32700 + zone
                                };
                                let _ = std::fs::create_dir_all(&self.temp_dir);
                                let utm_in = PathBuf::from(&self.temp_dir)
                                    .join(format!("{out_id}_utm_in.gpkg"));
                                let utm_buf = PathBuf::from(&self.temp_dir)
                                    .join(format!("{out_id}_utm_buf.gpkg"));
                                let _ = std::fs::remove_file(&utm_in);
                                let _ = std::fs::remove_file(&utm_buf);
                                let _ = std::fs::remove_file(&out_path);
                                let reproject_in = gis_core::gdal_ffi::gdal_vector_translate(
                                    &gis_core::gdal_ffi::GdalVectorTranslateRequest {
                                        input_path: h.path.clone(),
                                        output_path: utm_in.display().to_string(),
                                        args: vec![
                                            "-f".into(),
                                            "GPKG".into(),
                                            "-nlt".into(),
                                            "PROMOTE_TO_MULTI".into(),
                                            "-t_srs".into(),
                                            format!("EPSG:{utm_epsg}"),
                                        ],
                                        open_options: Vec::new(),
                                        gdal_bin: None,
                                        env: BTreeMap::new(),
                                    },
                                );
                                if reproject_in.is_ok() {
                                    if let Ok(res) =
                                        gis_core::spatial_ops::geos_single_layer_op_with_cap(
                                            &gis_core::spatial_ops::GeosSingleLayerOpRequest {
                                                operation: "buffer".into(),
                                                input_path: utm_in.display().to_string(),
                                                output_path: Some(utm_buf.display().to_string()),
                                                driver_name: Some("GPKG".into()),
                                                layer_name: None,
                                                output_layer_name: None,
                                                distance: Some(meters),
                                                quad_segs: Some(16),
                                                tolerance: None,
                                                preserve_topology: false,
                                                gdal_bin: None,
                                                env: BTreeMap::new(),
                                            },
                                            cap_style.as_deref(),
                                        )
                                    {
                                        let reproject_back =
                                            gis_core::gdal_ffi::gdal_vector_translate(
                                                &gis_core::gdal_ffi::GdalVectorTranslateRequest {
                                                    input_path: utm_buf.display().to_string(),
                                                    output_path: out_path.display().to_string(),
                                                    args: vec![
                                                        "-f".into(),
                                                        "GPKG".into(),
                                                        "-nlt".into(),
                                                        "PROMOTE_TO_MULTI".into(),
                                                        "-t_srs".into(),
                                                        "EPSG:4326".into(),
                                                    ],
                                                    open_options: Vec::new(),
                                                    gdal_bin: None,
                                                    env: BTreeMap::new(),
                                                },
                                            );
                                        if reproject_back.is_ok() {
                                            self.register_temp_handle(
                                                &out_id,
                                                out_path.display().to_string(),
                                                format!(
                                                    "{} · {}m 缓冲（{cap_label}）",
                                                    h.label, meters
                                                ),
                                            );
                                            return Ok((format!("输出 {out_id} · {} 要素（已自动经 EPSG:{utm_epsg} 精确米制缓冲 {meters}m，{cap_label}，并转回 EPSG:4326）", res.feature_count), Vec::new()));
                                        }
                                    }
                                }
                            }
                        }
                    }
                    let distance = Some(if is_geo { meters / 111_320.0 } else { meters });
                    let res = gis_core::spatial_ops::geos_single_layer_op_with_cap(
                        &gis_core::spatial_ops::GeosSingleLayerOpRequest {
                            operation: "buffer".into(),
                            input_path: h.path.clone(),
                            output_path: Some(out_path.display().to_string()),
                            driver_name: Some("GPKG".into()),
                            layer_name: None,
                            output_layer_name: None,
                            distance,
                            quad_segs: Some(16),
                            tolerance: None,
                            preserve_topology: false,
                            gdal_bin: None,
                            env: BTreeMap::new(),
                        },
                        cap_style.as_deref(),
                    )
                    .map_err(|e| e.to_string())?;
                    let warn = if is_geo {
                        vec!["未能自动重投影至局部 UTM，已降级为按 111320 米/度近似缓冲".into()]
                    } else {
                        Vec::new()
                    };
                    self.register_temp_handle(
                        &out_id,
                        out_path.display().to_string(),
                        format!("{} · {meters}m 缓冲（{cap_label}）", h.label),
                    );
                    return Ok((
                        format!("输出 {out_id} · {} 要素（{cap_label}）", res.feature_count),
                        warn,
                    ));
                }
                let tolerance = if op == "simplify" { Some(0.001) } else { None };
                let res = gis_core::spatial_ops::geos_single_layer_op(
                    &gis_core::spatial_ops::GeosSingleLayerOpRequest {
                        operation: op.into(),
                        input_path: h.path.clone(),
                        output_path: Some(out_path.display().to_string()),
                        driver_name: Some("GPKG".into()),
                        layer_name: None,
                        output_layer_name: None,
                        distance: None,
                        quad_segs: Some(16),
                        tolerance,
                        preserve_topology: false,
                        gdal_bin: None,
                        env: BTreeMap::new(),
                    },
                )
                .map_err(|e| e.to_string())?;
                self.register_temp_handle(
                    &out_id,
                    out_path.display().to_string(),
                    format!("{} · {}", h.label, title_for_tool(&step.tool_name)),
                );
                Ok((
                    format!("输出 {out_id} · {} 要素", res.feature_count),
                    Vec::new(),
                ))
            }
            "gis_attribute_filter" => {
                let h = input_handle.ok_or("缺少输入图层句柄")?;
                let out_id = step.output_handle.clone().ok_or("缺少输出句柄")?;
                let out_path = PathBuf::from(&self.temp_dir).join(format!("{out_id}.gpkg"));
                let raw_where = step
                    .args
                    .get("where")
                    .and_then(|v| v.as_str())
                    .unwrap_or("1 = 1")
                    .to_string();
                let mut filter_input_path = h.path.clone();
                let mut auto_note = String::new();
                let mut effective_where = match sanitize_vector_where(&h.path, &raw_where) {
                    Ok(w) => w,
                    Err(err) => {
                        let lower_w = raw_where.to_ascii_lowercase();
                        let needs_geom_metric = lower_w.contains("area_m2")
                            || lower_w.contains("area_km2")
                            || lower_w.contains("\"area\"")
                            || lower_w.contains("length_m")
                            || lower_w.contains("length_km");
                        if needs_geom_metric && !h.path.starts_with("db://") {
                            let info = gis_core::gdal_ffi::gdal_inspect(
                                &gis_core::gdal_ffi::GdalInspectRequest {
                                    path: h.path.clone(),
                                    open_options: Vec::new(),
                                    gdal_bin: None,
                                    env: BTreeMap::new(),
                                },
                            )
                            .map_err(|e| e.to_string())?;
                            let lyr_name = info
                                .layers
                                .first()
                                .map(|l| l.name.clone())
                                .ok_or("未找到图层")?;
                            let enriched_path = PathBuf::from(&self.temp_dir)
                                .join(format!("{out_id}_metrics.geojson"));
                            let (total_count, _, _) = write_enriched_metrics_streaming(
                                &h.path,
                                &lyr_name,
                                &enriched_path,
                            )?;
                            filter_input_path = enriched_path.display().to_string();
                            auto_note = format!("（已自动补算全量几何指标：{total_count} 个要素）");
                            raw_where.replace("\"area\"", "\"area_m2\"")
                        } else {
                            return Err(err);
                        }
                    }
                };
                if !auto_note.is_empty() {
                    effective_where = sanitize_vector_where(&filter_input_path, &effective_where)?;
                }
                gis_core::gdal_ffi::gdal_vector_translate(
                    &gis_core::gdal_ffi::GdalVectorTranslateRequest {
                        input_path: filter_input_path,
                        output_path: out_path.display().to_string(),
                        args: vec![
                            "-f".into(),
                            "GPKG".into(),
                            "-where".into(),
                            effective_where.clone(),
                        ],
                        open_options: Vec::new(),
                        gdal_bin: None,
                        env: BTreeMap::new(),
                    },
                )
                .map_err(|e| e.to_string())?;
                let handle = self.register_temp_handle(
                    &out_id,
                    out_path.display().to_string(),
                    format!("{} · 筛选结果", h.label),
                );
                Ok((
                    format!(
                        "筛选条件 `{effective_where}` → {out_id}（{} 要素）{auto_note}",
                        handle.feature_count.unwrap_or(0)
                    ),
                    Vec::new(),
                ))
            }
            "gis_clip" => {
                let target = step
                    .args
                    .get("targetHandle")
                    .and_then(|v| v.as_str())
                    .and_then(|id| self.handles.get(id).cloned())
                    .ok_or("缺少目标图层")?;
                let mask = step
                    .args
                    .get("maskHandle")
                    .and_then(|v| v.as_str())
                    .and_then(|id| self.handles.get(id).cloned())
                    .ok_or("缺少掩膜图层")?;
                let out_id = step.output_handle.clone().ok_or("缺少输出句柄")?;
                let out_path = PathBuf::from(&self.temp_dir).join(format!("{out_id}.gpkg"));
                let count = gis_core::spatial_ops::geos_clip_layers(
                    &gis_core::spatial_ops::GeosClipRequest {
                        target_path: target.path.clone(),
                        target_layer: None,
                        mask_path: mask.path.clone(),
                        mask_layer: None,
                        output_path: out_path.display().to_string(),
                        driver_name: Some("GPKG".into()),
                        output_layer_name: None,
                        gdal_bin: None,
                    },
                )
                .map_err(|e| e.to_string())?;
                self.register_temp_handle(
                    &out_id,
                    out_path.display().to_string(),
                    format!("{} · 裁剪结果", target.label),
                );
                Ok((format!("裁剪完成 → {out_id}（{count} 个要素）"), Vec::new()))
            }
            "gis_spatial_filter" => {
                let target = step
                    .args
                    .get("targetHandle")
                    .and_then(|v| v.as_str())
                    .and_then(|id| self.handles.get(id).cloned())
                    .ok_or("缺少目标图层")?;
                let pred = step
                    .args
                    .get("predicateHandle")
                    .and_then(|v| v.as_str())
                    .and_then(|id| self.handles.get(id).cloned())
                    .ok_or("缺少筛选图层")?;
                let out_id = step.output_handle.clone().ok_or("缺少输出句柄")?;
                let out_path = PathBuf::from(&self.temp_dir).join(format!("{out_id}.gpkg"));
                let count = gis_core::spatial_ops::geos_spatial_filter(
                    &gis_core::spatial_ops::GeosSpatialFilterRequest {
                        target_path: target.path.clone(),
                        target_layer: None,
                        predicate_path: pred.path.clone(),
                        predicate_layer: None,
                        predicate: "intersects".into(),
                        distance: None,
                        output_path: out_path.display().to_string(),
                        driver_name: Some("GPKG".into()),
                        output_layer_name: None,
                        gdal_bin: None,
                    },
                )
                .map_err(|e| e.to_string())?;
                self.register_temp_handle(
                    &out_id,
                    out_path.display().to_string(),
                    format!("{} · 空间筛选", target.label),
                );
                Ok((
                    format!("空间筛选完成 → {out_id}（{count} 个要素）"),
                    Vec::new(),
                ))
            }
            "gis_calc_geometry" => {
                let h = input_handle.ok_or("缺少输入图层句柄")?;
                // The streaming reader already selects the first layer for an empty
                // name. Avoid scanning a single-layer GeoJSON twice just to get its name.
                let layer = if std::path::Path::new(&h.path)
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("geojson"))
                {
                    String::new()
                } else {
                    gis_core::gdal_ffi::gdal_inspect(&gis_core::gdal_ffi::GdalInspectRequest {
                        path: h.path.clone(),
                        open_options: Vec::new(),
                        gdal_bin: None,
                        env: BTreeMap::new(),
                    })
                    .map_err(|e| e.to_string())?
                    .layers
                    .first()
                    .map(|l| l.name.clone())
                    .ok_or("未找到图层")?
                };
                let (total_count, length_km, area_km2) = if let Some(out_id) =
                    step.output_handle.clone()
                {
                    let out_path = PathBuf::from(&self.temp_dir).join(format!("{out_id}.geojson"));
                    let res = write_enriched_metrics_streaming(&h.path, &layer, &out_path)?;
                    self.register_temp_handle(
                        &out_id,
                        out_path.display().to_string(),
                        format!("{} · 几何指标", h.label),
                    );
                    res
                } else {
                    let mut count = 0usize;
                    let mut tot_len = 0.0_f64;
                    let mut tot_area = 0.0_f64;
                    let mut accum = |batch: gis_core::gdal_ffi::NativePreviewResult| {
                        let (l, a) = geometry_totals(&batch.geometries);
                        count += batch.geometries.len();
                        tot_len += l;
                        tot_area += a;
                        true
                    };
                    let last = gis_core::gdal_ffi::gdal_preview_attributes_streaming(
                        &gis_core::gdal_ffi::GdalPreviewRequest {
                            path: h.path.clone(),
                            layer_name: layer,
                            limit: usize::MAX,
                            max_bytes: None,
                            open_options: Vec::new(),
                            gdal_bin: None,
                            env: BTreeMap::new(),
                        },
                        4000,
                        4000,
                        &mut accum,
                    )
                    .map_err(|e| e.to_string())?;
                    let _ = accum(last);
                    (count, tot_len, tot_area)
                };
                let mut summary = String::new();
                if length_km > 0.0 {
                    summary.push_str(&format!("总长度 {:.2} km", length_km));
                }
                if area_km2 > 0.0 {
                    if !summary.is_empty() {
                        summary.push_str("；");
                    }
                    summary.push_str(&format!("总面积 {:.2} km²", area_km2));
                }
                if summary.is_empty() {
                    summary = "未检测到可计算的线/面几何".into();
                }
                summary.push_str(&format!("（全量 {total_count} 个要素）"));
                if let Some(out_id) = step.output_handle.as_deref() {
                    summary.push_str(&format!(
                        " → {out_id}（已写入 area_m2 / area_km2 / length_m / length_km）"
                    ));
                }
                Ok((summary, Vec::new()))
            }
            "gis_convert" => {
                let h = input_handle.ok_or("缺少输入图层句柄")?;
                let out_path = step
                    .args
                    .get("outputPath")
                    .and_then(|v| v.as_str())
                    .ok_or("缺少输出路径")?
                    .to_string();
                let ext = step
                    .args
                    .get("targetFormat")
                    .and_then(|v| v.as_str())
                    .unwrap_or("gpkg");
                let driver = match ext.to_ascii_lowercase().as_str() {
                    "geojson" | "json" | "geojsonl" => "GeoJSON",
                    "shp" => "ESRI Shapefile",
                    "kml" => "KML",
                    "fgb" => "FlatGeobuf",
                    "gpkg" => "GPKG",
                    _ => "GPKG",
                };
                gis_core::gdal_ffi::gdal_vector_translate(
                    &gis_core::gdal_ffi::GdalVectorTranslateRequest {
                        input_path: h.path.clone(),
                        output_path: out_path.clone(),
                        args: vec!["-f".into(), driver.into()],
                        open_options: Vec::new(),
                        gdal_bin: None,
                        env: BTreeMap::new(),
                    },
                )
                .map_err(|e| e.to_string())?;
                Ok((format!("已导出到 {}", out_path), Vec::new()))
            }
            "gis_raster_terrain" => raster_tools::run_terrain(self, step, input_handle.as_ref()),
            "gis_raster_contour" => raster_tools::run_contour(self, step, input_handle.as_ref()),
            "gis_vector_to_raster" => {
                raster_tools::run_vector_to_raster(self, step, input_handle.as_ref())
            }
            "gis_raster_resample" => raster_tools::run_resample(self, step, input_handle.as_ref()),
            "gis_raster_mosaic" => raster_tools::run_mosaic(self, step, input_handle.as_ref()),
            "gis_raster_to_polygon" => {
                raster_tools::run_raster_to_polygon(self, step, input_handle.as_ref())
            }
            "gis_zonal_statistics" => {
                raster_tools::run_zonal_statistics(self, step, input_handle.as_ref())
            }
            "gis_interpolate_raster" => {
                raster_tools::run_interpolate_raster(self, step, input_handle.as_ref())
            }
            "gis_raster_reclassify" => {
                let h = input_handle.ok_or("缺少输入栅格句柄")?;
                let out_id = step.output_handle.clone().ok_or("缺少输出句柄")?;
                let out_path = PathBuf::from(&self.temp_dir).join(format!("{out_id}.tif"));
                let band = step.args.get("band").and_then(|v| v.as_i64()).unwrap_or(1) as i32;
                let raw_rules = step.args.get("rules").and_then(|v| v.as_array()).ok_or(
                    "gis_raster_reclassify 需要 rules 数组（value 或 min/max + newValue）",
                )?;
                let mut rules = Vec::with_capacity(raw_rules.len());
                for raw in raw_rules {
                    let value = raw.get("value").and_then(|v| v.as_f64());
                    let min = raw.get("min").and_then(|v| v.as_f64());
                    let max = raw.get("max").and_then(|v| v.as_f64());
                    let new_value = raw
                        .get("newValue")
                        .or_else(|| raw.get("new_value"))
                        .and_then(|v| v.as_f64())
                        .ok_or("重分类规则缺少 newValue")?;
                    if value.is_none() && (min.is_none() || max.is_none()) {
                        return Err("重分类规则需提供 value 或 min/max".into());
                    }
                    rules.push(gis_core::gdal_ffi::RasterReclassRule {
                        value,
                        min,
                        max,
                        new_value,
                    });
                }
                let req = gis_core::gdal_ffi::RasterReclassifyRequest {
                    input_path: h.path.clone(),
                    output_path: out_path.display().to_string(),
                    band,
                    rules,
                    nodata_value: step.args.get("nodataValue").and_then(|v| v.as_f64()),
                    unmatched_value: step.args.get("unmatchedValue").and_then(|v| v.as_f64()),
                    output_float64: step
                        .args
                        .get("outputFloat64")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false),
                    gdal_bin: None,
                    env: BTreeMap::new(),
                };
                let res =
                    gis_core::gdal_ffi::gdal_raster_reclassify(&req).map_err(|e| e.to_string())?;
                self.register_temp_handle(
                    &out_id,
                    out_path.display().to_string(),
                    format!("{} · 栅格重分类", h.label),
                );
                Ok((
                    format!(
                        "栅格重分类完成：{}×{}，匹配 {}/{} 像元，输出 {out_id}",
                        res.width, res.height, res.matched_pixels, res.total_pixels
                    ),
                    Vec::new(),
                ))
            }
            "gis_extract_raster_values" => {
                let raster_path = step
                    .args
                    .get("rasterPath")
                    .or_else(|| step.args.get("rasterHandle"))
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
                    .map(|s| {
                        self.handles
                            .get(s)
                            .map(|h| h.path.clone())
                            .unwrap_or_else(|| s.to_string())
                    })
                    .or_else(|| input_handle.as_ref().map(|h| h.path.clone()))
                    .ok_or("gis_extract_raster_values 需要栅格路径或输入句柄")?;
                let band = step.args.get("band").and_then(|v| v.as_i64()).unwrap_or(1) as i32;
                let mut points: Vec<[f64; 2]> = Vec::new();
                if let Some(raw_pts) = step.args.get("points").and_then(|v| v.as_array()) {
                    for raw in raw_pts {
                        if let Some(pair) = raw.as_array() {
                            if let (Some(x), Some(y)) = (
                                pair.first().and_then(|v| v.as_f64()),
                                pair.get(1).and_then(|v| v.as_f64()),
                            ) {
                                points.push([x, y]);
                            }
                        }
                    }
                }
                if points.is_empty() {
                    // Sample point geometries from the input vector layer.
                    if let Some(h) = input_handle.as_ref() {
                        if let Ok(info) = gis_core::gdal_ffi::gdal_inspect(
                            &gis_core::gdal_ffi::GdalInspectRequest {
                                path: h.path.clone(),
                                open_options: Vec::new(),
                                gdal_bin: None,
                                env: BTreeMap::new(),
                            },
                        ) {
                            if let Some(layer) = info.layers.first() {
                                if let Ok(prev) = gis_core::gdal_ffi::gdal_preview_attributes(
                                    &gis_core::gdal_ffi::GdalPreviewRequest {
                                        path: h.path.clone(),
                                        layer_name: layer.name.clone(),
                                        limit: 10_000,
                                        max_bytes: Some(64 * 1024 * 1024),
                                        open_options: Vec::new(),
                                        gdal_bin: None,
                                        env: BTreeMap::new(),
                                    },
                                ) {
                                    for geom in &prev.geometries {
                                        let ty =
                                            geom.get("type").and_then(|v| v.as_str()).unwrap_or("");
                                        if !ty.contains("Point") {
                                            continue;
                                        }
                                        if let Some(coords) = geom_coords_first(geom) {
                                            points.push(coords);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                if points.is_empty() {
                    return Err(
                        "gis_extract_raster_values 缺少采样点（points 或输入矢量点图层）".into(),
                    );
                }
                let res = gis_core::gdal_ffi::gdal_raster_extract_points(
                    &gis_core::gdal_ffi::RasterExtractPointsRequest {
                        raster_path,
                        band,
                        points: points.clone(),
                        gdal_bin: None,
                        env: BTreeMap::new(),
                    },
                )
                .map_err(|e| e.to_string())?;
                let mut warnings = Vec::new();
                if res.nodata > 0 {
                    warnings.push(format!("{} 个采样点命中 NoData", res.nodata));
                }
                if res.outside > 0 {
                    warnings.push(format!("{} 个采样点超出栅格范围", res.outside));
                }
                Ok((
                    format!(
                        "提取栅格像元值：成功 {}/{}，NoData {}，越界 {}",
                        res.extracted,
                        points.len(),
                        res.nodata,
                        res.outside
                    ),
                    warnings,
                ))
            }
            "gis_detect_encoding" => vector_tools::run_detect_encoding(input_handle.as_ref()),
            "gis_reproject" => vector_tools::run_reproject(self, step, input_handle.as_ref()),
            "gis_define_projection" => {
                vector_tools::run_define_projection(self, step, input_handle.as_ref())
            }
            "gis_multipart_to_singlepart" => {
                vector_tools::run_multipart_to_singlepart(self, step, input_handle.as_ref())
            }
            "gis_merge_layers" => vector_tools::run_merge_layers(self, step),
            "gis_dissolve" => vector_tools::run_dissolve(self, step, input_handle.as_ref()),
            "gis_group_stats" => vector_tools::run_group_stats(step, input_handle.as_ref()),
            "gis_find_duplicates" => vector_tools::run_find_duplicates(step, input_handle.as_ref()),
            "gis_delete_duplicates" => {
                vector_tools::run_delete_duplicates(self, step, input_handle.as_ref())
            }
            "gis_xy_to_points" => vector_tools::run_xy_to_points(self, step, input_handle.as_ref()),
            "gis_create_grid" => vector_tools::run_create_grid(self, step, input_handle.as_ref()),
            "gis_intersect" => vector_tools::run_intersect_or_identity(self, step, false),
            "gis_identity" => vector_tools::run_intersect_or_identity(self, step, true),
            "gis_difference" => vector_tools::run_difference(self, step),
            "gis_union" => vector_tools::run_union(self, step),
            "gis_sym_difference" => vector_tools::run_sym_difference(self, step),
            "gis_spatial_join" => vector_tools::run_spatial_join(self, step),
            "gis_nearest_neighbor" => vector_tools::run_nearest_neighbor(self, step),
            "gis_join_attribute" => vector_tools::run_join_attribute(self, step),
            "gis_calculate_field" => {
                vector_tools::run_calculate_field(self, step, input_handle.as_ref())
            }
            "gis_split_lines" => vector_tools::run_split_lines(self, step, input_handle.as_ref()),
            "gis_points_along_lines" => {
                vector_tools::run_points_along_lines(self, step, input_handle.as_ref())
            }
            "gis_split_line_at_point" => vector_tools::run_split_line_at_point(self, step),
            "gis_split_polygon_by_line" => vector_tools::run_split_polygon_by_line(self, step),
            "gis_voronoi" => vector_tools::run_voronoi(self, step, input_handle.as_ref()),
            "gis_delaunay_triangulation" => {
                vector_tools::run_delaunay_triangulation(self, step, input_handle.as_ref())
            }
            "gis_polygons_to_lines" => {
                vector_tools::run_polygons_to_lines(self, step, input_handle.as_ref())
            }
            "gis_spatial_sql" => vector_tools::run_spatial_sql(self, step, input_handle.as_ref()),
            "gis_micro_op" => vector_tools::run_micro_op(self, step, input_handle.as_ref()),
            "gis_map_auto_style" => {
                let h = input_handle.ok_or("gis_map_auto_style 缺少输入图层句柄")?;
                let manifest = self
                    .harness
                    .manifests
                    .get(&h.id)
                    .cloned()
                    .unwrap_or_else(|| harness::build_spatial_manifest(&h, None, Vec::new()));
                let field = step.args.get("fieldName").and_then(|v| v.as_str());
                let ramp = step
                    .args
                    .get("ramp")
                    .and_then(|v| v.as_str())
                    .unwrap_or("viridis");
                let style = cartography::build_auto_style(&manifest, field, ramp);
                Ok((
                    format!(
                        "已为 {} 生成 {:?} 专题样式（字段：{}）",
                        h.id,
                        style.method,
                        style.field_name.as_deref().unwrap_or("单一符号")
                    ),
                    Vec::new(),
                ))
            }
            "gis_map_render_preview" | "gis_map_export_highres" => {
                let is_highres = step.tool_name == "gis_map_export_highres";
                let title = step
                    .args
                    .get("title")
                    .and_then(|v| v.as_str())
                    .unwrap_or("Spatial Harness 专题图");
                let subtitle = step
                    .args
                    .get("subtitle")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let dpi = step
                    .args
                    .get("dpi")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(if is_highres { 300 } else { 96 }) as u32;
                let format = step
                    .args
                    .get("format")
                    .and_then(|v| v.as_str())
                    .unwrap_or("png")
                    .to_ascii_lowercase();
                let out_path = PathBuf::from(&self.temp_dir)
                    .join(format!("map_{}_{}dpi.{}", step.step_id, dpi, format))
                    .display()
                    .to_string();
                let mut union_bbox: Option<[f64; 4]> = None;
                for id in &step.input_handles {
                    if let Some(b) = self.harness.manifests.get(id).and_then(|m| m.bbox) {
                        union_bbox = Some(match union_bbox {
                            None => b,
                            Some(cur) => [
                                cur[0].min(b[0]),
                                cur[1].min(b[1]),
                                cur[2].max(b[2]),
                                cur[3].max(b[3]),
                            ],
                        });
                    }
                }
                let bbox = union_bbox.unwrap_or([103.9, 30.5, 104.2, 30.8]);
                let output_format = match format.as_str() {
                    "pdf" => map_export::OutputFormat::Pdf,
                    "jpg" | "jpeg" => map_export::OutputFormat::Jpeg,
                    "tif" | "tiff" | "geotiff" => map_export::OutputFormat::GeoTiff,
                    _ => map_export::OutputFormat::Png,
                };
                let layers: Vec<map_export::PrintLayerSpec> = step
                    .input_handles
                    .iter()
                    .filter_map(|id| self.handles.get(id))
                    .map(|h| {
                        let lower = h.path.to_ascii_lowercase();
                        let source = if lower.ends_with(".geojson") || lower.ends_with(".json") {
                            map_export::PrintLayerSource::GeojsonFile {
                                path: h.path.clone(),
                                source_crs: h.crs.clone(),
                            }
                        } else {
                            map_export::PrintLayerSource::LocalFile {
                                path: h.path.clone(),
                                layer_name: None,
                                source_crs: h.crs.clone(),
                                encoding: None,
                                open_options: Vec::new(),
                            }
                        };
                        map_export::PrintLayerSpec {
                            id: h.id.clone(),
                            name: h.label.clone(),
                            visible: true,
                            opacity: 0.85,
                            source,
                            style: map_export::PrintStyleSpec::default(),
                            label: map_export::PrintLabelSpec::default(),
                        }
                    })
                    .collect();
                let basemap_url = step
                    .args
                    .get("basemapUrl")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let print_spec = map_export::PrintJobSpec {
                    version: 1,
                    title: title.to_string(),
                    subtitle: subtitle.to_string(),
                    extent: map_export::PrintExtentSpec {
                        mode: map_export::ExtentMode::Bbox,
                        crs: map_export::ExtentCrs::Epsg4326,
                        min_x: Some(bbox[0]),
                        min_y: Some(bbox[1]),
                        max_x: Some(bbox[2]),
                        max_y: Some(bbox[3]),
                        ..Default::default()
                    },
                    page: map_export::PrintPageSpec {
                        dpi: dpi.clamp(72, 600),
                        ..Default::default()
                    },
                    output: map_export::PrintOutputSpec {
                        path: out_path.clone(),
                        format: output_format,
                        ..Default::default()
                    },
                    basemap: map_export::PrintBasemapSpec {
                        enabled: Some(!basemap_url.is_empty()),
                        url_template: basemap_url.to_string(),
                        ..Default::default()
                    },
                    layers,
                    layout: map_export::PrintLayoutSpec::default(),
                };
                let opts =
                    map_export::ExportRuntimeOptions::new(map_export::RuntimePlatform::RustNative);
                let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
                let render_res = map_export::execute_print_job(
                    &step.step_id,
                    &print_spec,
                    &opts,
                    cancel,
                    |_| {},
                );
                self.harness
                    .push_event(harness::HarnessEvent::MapPreviewReady {
                        step_id: step.step_id.clone(),
                        image_path: out_path.clone(),
                        spec_summary: Some(format!("{title} ({dpi} DPI)")),
                    });
                match render_res {
                    Ok(_) => Ok((
                        format!(
                            "已完成{}渲染：{}（{} DPI, {}）-> {}",
                            if is_highres {
                                "高清出图"
                            } else {
                                "预览出图"
                            },
                            title,
                            dpi,
                            format.to_uppercase(),
                            out_path
                        ),
                        Vec::new(),
                    )),
                    Err(err) => Ok((
                        format!(
                            "已生成{}规格：{}（{} DPI, {}），等待渲染依赖就绪",
                            if is_highres {
                                "高清出图"
                            } else {
                                "预览出图"
                            },
                            title,
                            dpi,
                            format.to_uppercase()
                        ),
                        vec![format!("map-export 原生渲染返回：{err}")],
                    )),
                }
            }
            "gis_lines_to_polygons" => {
                vector_tools::run_lines_to_polygons(self, step, input_handle.as_ref())
            }
            "gis_minimum_bounding_box" => {
                vector_tools::run_minimum_bounding_box(self, step, input_handle.as_ref())
            }
            "gis_whitebox_search" => whitebox::run_whitebox_search(step),
            "gis_whitebox_run" => whitebox::run_whitebox_tool(self, step),
            tool if requires_database(tool) => {
                let executor = db_executor.ok_or(
                    "该写入/导出工具需要已授权的空间数据库执行器；请先通过「关联数据库」完成授权并挂载连接。",
                )?;
                let result = executor(&step.tool_name, &step.args, self)?;
                if let Some((id, label, path)) = result.output_handle {
                    self.register_temp_handle(&id, path, label);
                }
                Ok((result.summary, result.warnings))
            }
            other => {
                if let Some(d) = tool_descriptor(other) {
                    Err(format!(
                        "本地纯 Rust 执行器暂未实现 {}（{}）的参数绑定。",
                        d.name, d.description
                    ))
                } else {
                    Err(format!("Unknown GIS tool: {other}"))
                }
            }
        }
    }

    /// Smart Auto-CRS Middleware (pre-step):
    /// - If `to_metric` is true: transparently projects geographic input handles to optimal local UTM
    ///   in scratch `.gpkg` files so metric/planar tools execute with accurate meter units.
    /// - Otherwise (CRS mismatch on multi-layer overlay): aligns secondary handles to the primary handle's CRS.
    fn prepare_auto_crs_inputs(&mut self, step: &PlanStep, to_metric: bool) -> Option<AutoCrsRestore> {
        let mut handle_ids: Vec<String> = Vec::new();
        for id in &step.input_handles {
            if !handle_ids.contains(id) {
                handle_ids.push(id.clone());
            }
        }
        for key in [
            "sourceHandle",
            "targetHandle",
            "maskHandle",
            "leftHandle",
            "rightHandle",
            "inputHandle",
            "eraseHandle",
            "overlayHandle",
        ] {
            if let Some(id) = step.args.get(key).and_then(|v| v.as_str()) {
                if !handle_ids.iter().any(|x| x == id) {
                    handle_ids.push(id.to_string());
                }
            }
        }
        let primary_id = handle_ids.first()?.clone();
        let primary_handle = self.handles.get(&primary_id)?.clone();
        if primary_handle.path.starts_with("db://") {
            return None;
        }
        let primary_crs = primary_handle
            .crs
            .clone()
            .unwrap_or_else(|| "EPSG:4326".into());

        let target_crs = if to_metric {
            let bbox = self
                .harness
                .manifests
                .get(&primary_id)
                .and_then(|m| m.bbox)
                .or_else(|| {
                    gis_core::gdal_ffi::gdal_inspect(&gis_core::gdal_ffi::GdalInspectRequest {
                        path: primary_handle.path.clone(),
                        open_options: Vec::new(),
                        gdal_bin: None,
                        env: BTreeMap::new(),
                    })
                    .ok()
                    .and_then(|info| {
                        info.layers
                            .first()
                            .and_then(|l| l.extent.as_ref().map(|e| [e.min_x, e.min_y, e.max_x, e.max_y]))
                    })
                });
            choose_auto_metric_epsg(bbox)
        } else {
            primary_crs.clone()
        };

        let _ = std::fs::create_dir_all(&self.temp_dir);
        let mut originals: Vec<(String, String, Option<String>)> = Vec::new();
        let mut scratch_files: Vec<PathBuf> = Vec::new();
        let mut reprojected_ids: Vec<String> = Vec::new();

        for hid in &handle_ids {
            let Some(h) = self.handles.get(hid).cloned() else {
                continue;
            };
            if h.path.starts_with("db://") || !std::path::Path::new(&h.path).exists() {
                continue;
            }
            let cur_crs = h.crs.as_deref().unwrap_or("EPSG:4326");
            if cur_crs.eq_ignore_ascii_case(&target_crs) {
                continue;
            }
            let scratch = PathBuf::from(&self.temp_dir).join(format!(
                "_autocrs_in_{}_{}.gpkg",
                hid,
                Uuid::new_v4().simple()
            ));
            let res = gis_core::gdal_ffi::gdal_vector_translate(
                &gis_core::gdal_ffi::GdalVectorTranslateRequest {
                    input_path: h.path.clone(),
                    output_path: scratch.display().to_string(),
                    args: vec![
                        "-f".into(),
                        "GPKG".into(),
                        "-nlt".into(),
                        "PROMOTE_TO_MULTI".into(),
                        "-t_srs".into(),
                        target_crs.clone(),
                    ],
                    open_options: Vec::new(),
                    gdal_bin: None,
                    env: BTreeMap::new(),
                },
            );
            match res {
                Ok(()) if scratch.exists() => {
                    originals.push((hid.clone(), h.path.clone(), h.crs.clone()));
                    scratch_files.push(scratch.clone());
                    reprojected_ids.push(hid.clone());
                    if let Some(entry) = self.handles.get_mut(hid) {
                        entry.path = scratch.display().to_string();
                        entry.crs = Some(target_crs.clone());
                    }
                }
                Ok(()) => {
                    self.log(
                        "auto-crs",
                        format!("自动投影 {hid} 至 {target_crs} 未生成临时文件（{}）。", scratch.display()),
                    );
                }
                Err(e) => {
                    self.log(
                        "auto-crs",
                        format!("自动投影 {hid} 至 {target_crs} 失败：{e}"),
                    );
                }
            }
        }

        if originals.is_empty() {
            return None;
        }
        if to_metric {
            self.log(
                "auto-crs",
                format!(
                    "检测到 {} 为地理坐标系（{}），已在后台自动投影至 {}（米制）进行精确运算。",
                    reprojected_ids.join(", "),
                    primary_crs,
                    target_crs
                ),
            );
        } else {
            self.log(
                "auto-crs",
                format!(
                    "检测到图层坐标系不一致，已在后台自动将 {} 对齐至 {}。",
                    reprojected_ids.join(", "),
                    target_crs
                ),
            );
        }
        Some(AutoCrsRestore {
            originals,
            scratch_files,
            restore_output_crs: if to_metric { Some(primary_crs) } else { None },
            metric_crs: target_crs,
        })
    }

    /// Smart Auto-CRS Middleware (post-step):
    /// Restores all original input handles, cleans up scratch files, and projects any
    /// newly created metric output layer back to the original geographic CRS so it overlays seamlessly.
    fn finish_auto_crs(&mut self, restore: AutoCrsRestore, step: &PlanStep, succeeded: bool) {
        for (hid, orig_path, orig_crs) in restore.originals {
            if let Some(entry) = self.handles.get_mut(&hid) {
                entry.path = orig_path;
                entry.crs = orig_crs;
            }
        }
        for scratch in restore.scratch_files {
            let _ = std::fs::remove_file(scratch);
        }
        if !succeeded {
            return;
        }
        let Some(target_crs) = restore.restore_output_crs else {
            return;
        };
        let Some(out_id) = step.output_handle.as_deref() else {
            return;
        };
        let Some(out_handle) = self.handles.get(out_id).cloned() else {
            return;
        };
        if out_handle.path.starts_with("db://") || !std::path::Path::new(&out_handle.path).exists() {
            return;
        }
        if out_handle
            .crs
            .as_deref()
            .is_some_and(|c| c.eq_ignore_ascii_case(&target_crs))
        {
            return;
        }
        let ext = std::path::Path::new(&out_handle.path)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("gpkg");
        let driver = if ext.eq_ignore_ascii_case("geojson") {
            "GeoJSON"
        } else {
            "GPKG"
        };
        let reprojected_out = PathBuf::from(&self.temp_dir).join(format!(
            "_autocrs_out_{}_{}.{}",
            out_id,
            Uuid::new_v4().simple(),
            ext
        ));
        let res = gis_core::gdal_ffi::gdal_vector_translate(
            &gis_core::gdal_ffi::GdalVectorTranslateRequest {
                input_path: out_handle.path.clone(),
                output_path: reprojected_out.display().to_string(),
                args: vec![
                    "-f".into(),
                    driver.into(),
                    "-nlt".into(),
                    "PROMOTE_TO_MULTI".into(),
                    "-s_srs".into(),
                    restore.metric_crs.clone(),
                    "-t_srs".into(),
                    target_crs.clone(),
                ],
                open_options: Vec::new(),
                gdal_bin: None,
                env: BTreeMap::new(),
            },
        );
        if res.is_ok() && reprojected_out.exists() {
            let _ = std::fs::remove_file(&out_handle.path);
            let final_path = if std::fs::rename(&reprojected_out, &out_handle.path).is_ok() {
                out_handle.path.clone()
            } else {
                reprojected_out.display().to_string()
            };
            if let Some(entry) = self.handles.get_mut(out_id) {
                entry.path = final_path.clone();
                entry.crs = Some(target_crs.clone());
            }
            // Refresh harness manifest bbox & CRS so downstream steps (e.g. gis_buffer) see restored lon/lat extent.
            if let Ok(info) = gis_core::gdal_ffi::gdal_inspect(&gis_core::gdal_ffi::GdalInspectRequest {
                path: final_path,
                open_options: Vec::new(),
                gdal_bin: None,
                env: BTreeMap::new(),
            }) {
                if let Some(handle_now) = self.handles.get(out_id).cloned() {
                    let bbox = info
                        .layers
                        .first()
                        .and_then(|l| l.extent.as_ref())
                        .map(|e| [e.min_x, e.min_y, e.max_x, e.max_y]);
                    let existing_fields = self
                        .harness
                        .manifests
                        .get(out_id)
                        .map(|m| m.fields.clone())
                        .unwrap_or_default();
                    let refreshed = harness::build_spatial_manifest(&handle_now, bbox, existing_fields);
                    self.harness.upsert_manifest(refreshed);
                }
            }
            self.log(
                "auto-crs",
                format!("结果图层 {} 已自动从 {} 还原至 {}。", out_id, restore.metric_crs, target_crs),
            );
        } else {
            let _ = std::fs::remove_file(&reprojected_out);
        }
    }
}

pub(crate) struct AutoCrsRestore {
    originals: Vec<(String, String, Option<String>)>,
    scratch_files: Vec<PathBuf>,
    restore_output_crs: Option<String>,
    metric_crs: String,
}

/// Choose an optimal metric projection EPSG code from a WGS84 bounding box.
/// Uses the local UTM zone (EPSG:32601..32660 / 32701..32760) for minimal scale distortion.
fn choose_auto_metric_epsg(bbox: Option<[f64; 4]>) -> String {
    if let Some([min_x, min_y, max_x, max_y]) = bbox {
        if min_x.is_finite() && max_x.is_finite() && min_y.is_finite() && max_y.is_finite() {
            let lon = ((min_x + max_x) * 0.5).clamp(-180.0, 180.0);
            let lat = ((min_y + max_y) * 0.5).clamp(-84.0, 84.0);
            let zone = (((lon + 180.0) / 6.0).floor() as i32 + 1).clamp(1, 60);
            let epsg = if lat >= 0.0 { 32600 + zone } else { 32700 + zone };
            return format!("EPSG:{epsg}");
        }
    }
    "EPSG:3857".into()
}
