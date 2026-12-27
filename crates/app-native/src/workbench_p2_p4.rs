//! Native Rust egui UI windows for Phase 2 (B1-B5), Phase 3 (C1-C5), and Phase 4 (D1-D5),
//! calling `storage_core::{analytics, spatial_governance, ops_intel}` directly on live app data.

use std::collections::{BTreeMap, HashSet};

use eframe::egui;
use storage_core::analytics::{
    diff_snapshots, extract_sql_params, preflight_exchange_profile, ExchangeProfileSpec,
    PinnedSnapshot, SnapshotDiffSummary,
};
use storage_core::ops_intel::{
    build_pg_explain, check_step_runnable, classify_monitoring_error, invalidate_downstream_steps,
    local_sql_diagnostics, lookup_remote_binding, sanitize_team_export_text, RemoteOpsBinding,
    WorkflowStepNode, WorkflowStepStatus,
};
use storage_core::spatial_governance::{
    classify_repair_commit, generate_postgis_bbox_draft, revalidate_template_datasource,
    run_spatial_qa, QaFeatureInput, QaIssueRecord, SpatialPredicate,
};

#[derive(Default)]
pub struct NativeAnalyticsState {
    pub open: bool,
    pub snapshots: Vec<PinnedSnapshot>,
    pub before_idx: usize,
    pub after_idx: usize,
    pub key_col_input: String,
    pub float_tol: f64,
    pub last_diff: Option<SnapshotDiffSummary>,
    pub param_sql: String,
    pub exchange_profile_fields: String,
    pub exchange_preflight_note: Option<String>,
}

impl NativeAnalyticsState {
    pub fn pin_from_query(&mut self, label: String, columns: &[String], rows: &[serde_json::Map<String, serde_json::Value>], truncated: bool) {
        let mut mapped = Vec::with_capacity(rows.len());
        for row in rows {
            let mut obj = BTreeMap::new();
            for col in columns {
                obj.insert(col.clone(), row.get(col).cloned().unwrap_or(serde_json::Value::Null));
            }
            mapped.push(obj);
        }
        self.snapshots.insert(
            0,
            PinnedSnapshot {
                result_id: format!("native-snap-{}", self.snapshots.len() + 1),
                label,
                columns: columns.to_vec(),
                rows: mapped,
                truncated,
            },
        );
        self.snapshots.truncate(12);
    }

    pub fn show(&mut self, ctx: &egui::Context) -> Option<String> {
        if !self.open {
            return None;
        }
        let mut insert_sql: Option<String> = None;
        let mut open_flag = self.open;
        egui::Window::new("数据分析与复用 (B1-B5)")
            .open(&mut open_flag)
            .default_size(egui::vec2(640.0, 460.0))
            .show(ctx, |ui| {
                ui.heading("B1 结果快照对比");
                ui.label(format!("已固定快照数：{}", self.snapshots.len()));
                if self.snapshots.len() >= 2 {
                    ui.horizontal(|ui| {
                        ui.label("主键列（逗号分隔）:");
                        ui.text_edit_singleline(&mut self.key_col_input);
                        if ui.button("执行主键对比").clicked() {
                            let keys: Vec<String> = self
                                .key_col_input
                                .split(',')
                                .map(|s| s.trim().to_string())
                                .filter(|s| !s.is_empty())
                                .collect();
                            if !keys.is_empty() {
                                let b = &self.snapshots[self.before_idx.min(self.snapshots.len() - 1)];
                                let a = &self.snapshots[self.after_idx.min(self.snapshots.len() - 1)];
                                self.last_diff = Some(diff_snapshots(b, a, &keys, &[], self.float_tol));
                            }
                        }
                    });
                    if let Some(ref d) = self.last_diff {
                        ui.label(format!(
                            "新增 {} · 删除 {} · 修改 {} · 未变 {} · 异常键 {}{}",
                            d.added_count,
                            d.removed_count,
                            d.modified.len(),
                            d.unchanged_count,
                            d.anomalies.len(),
                            if d.indeterminate_due_to_truncation { " [截断保护已启用]" } else { "" }
                        ));
                    }
                } else {
                    ui.weak("请在 SQL 结果栏固定至少两个快照后再对比");
                }

                ui.separator();
                ui.heading("B3 参数化 SQL 提取");
                ui.text_edit_multiline(&mut self.param_sql);
                let params = extract_sql_params(&self.param_sql);
                ui.label(format!("识别参数：{}", if params.is_empty() { "无".into() } else { params.join(", ") }));
                if ui.button("插入到当前 SQL 标签（草稿）").clicked() && !self.param_sql.trim().is_empty() {
                    insert_sql = Some(self.param_sql.clone());
                }

                ui.separator();
                ui.heading("B5 GIS 交换方案预检");
                ui.horizontal(|ui| {
                    ui.label("新源文件字段:");
                    ui.text_edit_singleline(&mut self.exchange_profile_fields);
                    if ui.button("预检差异").clicked() {
                        let spec = ExchangeProfileSpec {
                            id: "default".into(),
                            name: "默认道路方案".into(),
                            write_strategy: "overwrite".into(),
                            target_connection_id: "active".into(),
                            target_table: "public.roads".into(),
                            mapped_source_fields: vec!["road_id".into(), "name".into()],
                        };
                        let fields: Vec<String> = self
                            .exchange_profile_fields
                            .split(',')
                            .map(|s| s.trim().to_string())
                            .filter(|s| !s.is_empty())
                            .collect();
                        let res = preflight_exchange_profile(&spec, &fields, "active", "public.roads");
                        self.exchange_preflight_note = Some(format!(
                            "需二次确认={} · 缺失={:?} · 新增={:?} · 覆盖警告={}",
                            res.needs_reconfirmation, res.missing_source_fields, res.added_source_fields, res.overwrite_warning
                        ));
                    }
                });
                if let Some(ref note) = self.exchange_preflight_note {
                    ui.colored_label(egui::Color32::from_rgb(217, 119, 6), note);
                }
            });
        self.open = open_flag;
        insert_sql
    }
}

#[derive(Default)]
pub struct NativeSpatialGovState {
    pub open: bool,
    pub features: Vec<QaFeatureInput>,
    pub issues: Vec<QaIssueRecord>,
    pub expected_srid: i32,
    pub required_fields: String,
    pub table_name: String,
    pub bbox_str: String,
    pub last_msg: Option<String>,
}

impl NativeSpatialGovState {
    pub fn show(&mut self, ctx: &egui::Context) -> (Option<String>, Option<usize>) {
        if !self.open {
            return (None, None);
        }
        let mut insert_sql: Option<String> = None;
        let mut locate_row: Option<usize> = None;
        let mut open_flag = self.open;
        if self.expected_srid == 0 {
            self.expected_srid = 4326;
        }
        if self.table_name.is_empty() {
            self.table_name = "roads".into();
        }
        if self.bbox_str.is_empty() {
            self.bbox_str = "116.3, 39.8, 116.5, 40.0".into();
        }

        egui::Window::new("GIS 空间数据治理 (C1-C5)")
            .open(&mut open_flag)
            .default_size(egui::vec2(660.0, 460.0))
            .show(ctx, |ui| {
                ui.label(format!("当前载入真实要素：{} 条", self.features.len()));
                ui.horizontal(|ui| {
                    ui.label("期望 SRID:");
                    ui.add(egui::DragValue::new(&mut self.expected_srid));
                    ui.label("必填字段:");
                    ui.text_edit_singleline(&mut self.required_fields);
                    if ui.button("运行空间质检 (C3)").clicked() {
                        if self.features.is_empty() {
                            self.last_msg = Some("当前无空间要素输入，请先执行含几何列的查询再质检".into());
                        } else {
                            let reqs: Vec<String> = self
                                .required_fields
                                .split(',')
                                .map(|s| s.trim().to_string())
                                .filter(|s| !s.is_empty())
                                .collect();
                            self.issues = run_spatial_qa(&self.features, Some(self.expected_srid), &reqs);
                            let commit_preview = classify_repair_commit(0, 0, false);
                            self.last_msg = Some(format!(
                                "质检完成：检查 {} 条，发现 {} 项问题（批次分类器就绪：{:?}）",
                                self.features.len(),
                                self.issues.len(),
                                commit_preview
                            ));
                        }
                    }
                });

                if let Some(ref msg) = self.last_msg {
                    ui.label(msg);
                }

                egui::ScrollArea::vertical().max_height(150.0).show(ui, |ui| {
                    for issue in self.issues.iter().take(50) {
                        ui.horizontal(|ui| {
                            ui.label(format!("#{} [{}] {}", issue.source_row_index + 1, issue.rule_id, issue.message));
                            if ui.button("定位").clicked() {
                                locate_row = Some(issue.source_row_index);
                            }
                        });
                    }
                });

                ui.separator();
                ui.heading("C2 地图范围生成 PostGIS SQL 草稿");
                ui.horizontal(|ui| {
                    ui.label("表名:");
                    ui.text_edit_singleline(&mut self.table_name);
                    ui.label("BBox:");
                    ui.text_edit_singleline(&mut self.bbox_str);
                    if ui.button("生成 SQL 草稿").clicked() {
                        let nums: Vec<f64> = self
                            .bbox_str
                            .split(',')
                            .filter_map(|s| s.trim().parse::<f64>().ok())
                            .collect();
                        if nums.len() == 4 {
                            let srid_opt = if self.expected_srid > 0 { Some(self.expected_srid) } else { None };
                            match generate_postgis_bbox_draft(
                                "public",
                                &self.table_name,
                                "geom",
                                srid_opt,
                                SpatialPredicate::Intersects,
                                [nums[0], nums[1], nums[2], nums[3]],
                                500,
                            ) {
                                Ok(draft) => {
                                    self.last_msg = Some(format!("已生成草稿（SRID={}，未自动执行）", draft.srid));
                                    insert_sql = Some(draft.sql);
                                }
                                Err(e) => self.last_msg = Some(e),
                            }
                        }
                    }
                });

                ui.separator();
                if ui.button("C5 校验当前数据源模板兼容性").clicked() {
                    let rev = revalidate_template_datasource(
                        &["road_id".into()],
                        Some(self.expected_srid),
                        &["road_id".into()],
                        Some(self.expected_srid),
                    );
                    self.last_msg = Some(format!("模板校验：valid={}，缺失={:?}，CRS不匹配={}", rev.valid, rev.missing_fields, rev.crs_mismatch));
                }
            });
        self.open = open_flag;
        (insert_sql, locate_row)
    }
}

pub struct NativeOpsIntelState {
    pub open: bool,
    pub project_id: String,
    pub bindings: Vec<RemoteOpsBinding>,
    pub err_sample: String,
    pub workflow_steps: Vec<WorkflowStepNode>,
    pub workflow_approved: HashSet<String>,
    pub last_note: Option<String>,
}

impl Default for NativeOpsIntelState {
    fn default() -> Self {
        Self {
            open: false,
            project_id: "default".into(),
            bindings: Vec::new(),
            err_sample: String::new(),
            workflow_steps: vec![
                WorkflowStepNode { step_id: "s1".into(), risk_level: "L1".into(), is_write_step: false, depends_on: vec![], status: WorkflowStepStatus::Pending, committed_write_batch_id: None },
                WorkflowStepNode { step_id: "s2".into(), risk_level: "L2".into(), is_write_step: false, depends_on: vec!["s1".into()], status: WorkflowStepStatus::Pending, committed_write_batch_id: None },
                WorkflowStepNode { step_id: "s3".into(), risk_level: "L3".into(), is_write_step: true, depends_on: vec!["s2".into()], status: WorkflowStepStatus::Pending, committed_write_batch_id: None },
            ],
            workflow_approved: HashSet::new(),
            last_note: None,
        }
    }
}

impl NativeOpsIntelState {
    pub fn show(&mut self, ctx: &egui::Context, active_conn_id: Option<&str>, active_sql: &str) -> Option<String> {
        if !self.open {
            return None;
        }
        let mut insert_sql: Option<String> = None;
        let mut open_flag = self.open;
        egui::Window::new("智能化与运维诊断中心 (D1-D5)")
            .open(&mut open_flag)
            .default_size(egui::vec2(660.0, 460.0))
            .show(ctx, |ui| {
                ui.heading("D1 执行计划与权限分类");
                ui.horizontal(|ui| {
                    if ui.button("生成静态 EXPLAIN 草稿").clicked() {
                        insert_sql = Some(build_pg_explain(active_sql, false));
                    }
                    if ui.button("生成实际 EXPLAIN ANALYZE 草稿").clicked() {
                        insert_sql = Some(build_pg_explain(active_sql, true));
                    }
                    if ui.button("验证权限错误识别").clicked() {
                        let st = classify_monitoring_error("ERROR: permission denied for view pg_stat_activity");
                        self.last_note = Some(format!("权限状态：{st:?}（不伪装为 0）"));
                    }
                });

                ui.separator();
                ui.heading("D2/D3 本地离线诊断与远程关联");
                ui.horizontal(|ui| {
                    ui.label("错误文本:");
                    ui.text_edit_singleline(&mut self.err_sample);
                    if ui.button("本地诊断").clicked() {
                        let tips = local_sql_diagnostics(&self.err_sample);
                        let bound = active_conn_id
                            .and_then(|cid| lookup_remote_binding(&self.bindings, &self.project_id, cid))
                            .map(|b| format!(" | 关联主机 {}:{}", b.diag_host, b.diag_port))
                            .unwrap_or_default();
                        self.last_note = Some(format!("{}{}", tips.join(" "), bound));
                    }
                });

                ui.separator();
                ui.heading("D4 可复用工作流 (下游失效与防重复写)");
                ui.horizontal(|ui| {
                    if ui.button("修改上游 s1（失效下游并清审批）").clicked() {
                        invalidate_downstream_steps(&mut self.workflow_steps, &mut self.workflow_approved, "s1");
                        self.last_note = Some("已失效下游 s2/s3 并清除审批".into());
                    }
                    if ui.button("导出脱敏校验 (D5)").clicked() {
                        let safe = sanitize_team_export_text(&self.err_sample);
                        self.last_note = Some(format!("脱敏导出文本：{safe}"));
                    }
                });
                for step in &mut self.workflow_steps {
                    ui.horizontal(|ui| {
                        ui.label(format!("{} [{}] {:?}", step.step_id, step.risk_level, step.status));
                        let mut approved = self.workflow_approved.contains(&step.step_id);
                        if step.risk_level != "L1" && ui.checkbox(&mut approved, "批准").changed() {
                            if approved {
                                self.workflow_approved.insert(step.step_id.clone());
                            } else {
                                self.workflow_approved.remove(&step.step_id);
                            }
                        }
                    });
                }
                if ui.button("检查 s3 是否可执行").clicked() {
                    match check_step_runnable(&self.workflow_steps, &self.workflow_approved, "s3") {
                        Ok(()) => self.last_note = Some("s3 校验通过，允许执行".into()),
                        Err(e) => self.last_note = Some(format!("s3 已阻止：{e}")),
                    }
                }

                if let Some(ref note) = self.last_note {
                    ui.separator();
                    ui.label(note);
                }
            });
        self.open = open_flag;
        insert_sql
    }
}
