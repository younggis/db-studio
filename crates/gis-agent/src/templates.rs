use super::*;

impl AgentSession {
    pub fn save_template(&mut self, name: &str) -> Result<(), String> {
        let name = name.trim();
        if name.is_empty() {
            return Err("模板名称不能为空".into());
        }
        if !self.plan_all_completed() {
            return Err("仅成功完成的运行可保存为模板".into());
        }
        let steps: Vec<TemplateStep> = self
            .plan
            .iter()
            .filter(|s| s.status == PlanStepStatus::Completed)
            .map(|s| TemplateStep {
                title: s.title.clone(),
                tool_name: s.tool_name.clone(),
                risk: s.risk,
                args: s.args.clone(),
                input_handles: s.input_handles.clone(),
                output_handle: s.output_handle.clone(),
            })
            .collect();
        if steps.is_empty() {
            return Err("运行没有已完成的步骤".into());
        }
        self.templates.push(PipelineTemplate {
            id: Uuid::new_v4().to_string(),
            name: name.to_string(),
            created_at: chrono::Local::now().to_rfc3339(),
            steps,
        });
        Ok(())
    }

    pub fn run_template(&mut self, template_id: &str) -> Result<(), String> {
        let tpl = self
            .templates
            .iter()
            .find(|t| t.id == template_id)
            .cloned()
            .ok_or("模板不存在")?;
        self.run_pipeline(&tpl, &BTreeMap::new())
    }

    pub fn run_pipeline(
        &mut self,
        tpl: &PipelineTemplate,
        bindings: &BTreeMap<String, String>,
    ) -> Result<(), String> {
        for (id, bound) in bindings {
            if !id.starts_with('L') || !self.handles.contains_key(bound) {
                return Err(format!("无效模板输入绑定：{id} → {bound}"));
            }
        }
        if tpl.steps.is_empty() {
            return Err("模板中没有可执行的步骤".into());
        }
        for step in &tpl.steps {
            if !is_tool_implemented(&step.tool_name) {
                return Err(format!("模板包含未知工具：{}", step.tool_name));
            }
        }
        self.last_plan_note.clear();
        self.plan.clear();
        self.checkpoints.clear();
        self.approved_steps.clear();
        self.logs.clear();
        self.running = true;
        self.paused = false;
        self.pause_requested = false;
        self.run_id = Some(format!("run-{}", Uuid::new_v4().simple()));
        let mut mapping = bindings.clone();
        let fallback_input = self.selected_input("").map(|h| h.id).unwrap_or_default();
        self.plan.clear();
        for (idx, ts) in tpl.steps.iter().enumerate() {
            let out = ts.output_handle.clone();
            // Reserve new temp ids on rerun to avoid overwriting prior outputs
            let fresh_out = if out.is_some() {
                Some(self.reserve_temp_id())
            } else {
                None
            };
            if let (Some(orig), Some(fresh)) = (&out, &fresh_out) {
                mapping.insert(orig.clone(), fresh.clone());
            }
            let mut input_handles: Vec<String> = Vec::new();
            for id in &ts.input_handles {
                let mapped = mapping.get(id).cloned().unwrap_or_else(|| id.clone());
                if mapped.starts_with('T') || self.handles.contains_key(&mapped) {
                    input_handles.push(mapped);
                } else if mapped.starts_with('L') {
                    // Original input handle no longer exists in this session; use current selected input.
                    if !fallback_input.is_empty() && !input_handles.contains(&fallback_input) {
                        mapping.insert(id.clone(), fallback_input.clone());
                        input_handles.push(fallback_input.clone());
                    }
                }
            }
            let mut args = ts.args.clone();
            remap_template_args(&mut args, &mapping);
            if let Some(o) = &fresh_out {
                if let Some(v) = args.get_mut("outputHandle") {
                    *v = json!(o);
                }
            }
            self.plan.push(PlanStep {
                step_id: format!("step-{}", idx + 1),
                title: ts.title.clone(),
                tool_name: ts.tool_name.clone(),
                risk: match (
                    ts.risk,
                    tool_descriptor(&ts.tool_name).ok_or("未知工具")?.risk,
                ) {
                    (RiskLevel::L3, _) | (_, RiskLevel::L3) => RiskLevel::L3,
                    (RiskLevel::L2, _) | (_, RiskLevel::L2) => RiskLevel::L2,
                    _ => RiskLevel::L1,
                },
                status: PlanStepStatus::Pending,
                args,
                input_handles,
                output_handle: fresh_out,
                depends_on: if idx == 0 {
                    Vec::new()
                } else {
                    vec![format!("step-{idx}")]
                },
                duration_ms: None,
                summary: None,
                warnings: Vec::new(),
                percent: None,
                iteration: 0,
                thought: None,
                recovered: false,
            });
        }
        self.log("agent", format!("运行流水线模板：{}", tpl.name));
        Ok(())
    }
}
