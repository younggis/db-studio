use super::*;

impl AgentSession {
    pub fn new() -> Self {
        let id = Uuid::new_v4().to_string();
        let temp_dir = std::env::temp_dir()
            .join("db-studio-gis-agent")
            .join(id.chars().take(8).collect::<String>());
        let _ = std::fs::create_dir_all(&temp_dir);
        Self {
            id,
            handles: BTreeMap::new(),
            checkpoints: Vec::new(),
            logs: Vec::new(),
            plan: Vec::new(),
            running: false,
            paused: false,
            pause_requested: false,
            run_id: None,
            temp_dir: temp_dir.display().to_string(),
            next_temp: 1,
            history: Vec::new(),
            templates: Vec::new(),
            approved_steps: BTreeSet::new(),
            steering_history: Vec::new(),
            harness: harness::SpatialHarnessState::default(),
            last_plan_note: String::new(),
            react: react_loop::ReactState::default(),
        }
    }

    pub(super) fn log(&mut self, source: &str, text: impl Into<String>) {
        let text = text.into();
        let ts = chrono::Local::now().format("%H:%M:%S");
        self.logs
            .push(format!("{ts} [{}] {}", source.to_uppercase(), text));
        if self.logs.len() > 2000 {
            let drop = self.logs.len() - 2000;
            self.logs.drain(0..drop);
        }
    }

    fn next_input_id(&self) -> String {
        for n in 1..=9999 {
            let id = format!("L{n}");
            if !self.handles.contains_key(&id) {
                return id;
            }
        }
        format!("L{}", self.handles.len() + 1)
    }

    pub(super) fn reserve_temp_id(&mut self) -> String {
        loop {
            let id = format!("T{}", self.next_temp);
            self.next_temp += 1;
            if !self.handles.contains_key(&id) {
                return id;
            }
        }
    }

    pub fn register_file(
        &mut self,
        path: impl Into<String>,
        label: impl Into<String>,
    ) -> LayerHandle {
        let id = self.next_input_id();
        self.register_input(id, path.into(), label.into())
    }

    /// Hosts can reserve IDs for non-file inputs (e.g. database layers).
    pub fn register_file_avoiding(
        &mut self,
        path: String,
        label: String,
        reserved: &[String],
    ) -> LayerHandle {
        let id = (1usize..)
            .map(|n| format!("L{n}"))
            .find(|id| !self.handles.contains_key(id) && !reserved.contains(id))
            .expect("input ID space exhausted");
        self.register_input(id, path, label)
    }

    fn register_input(&mut self, id: String, path: String, label: String) -> LayerHandle {
        let mut handle = LayerHandle {
            id: id.clone(),
            path,
            label,
            is_temp: false,
            geometry_type: None,
            feature_count: None,
            crs: None,
        };
        let (bbox, fields) = self
            .fill_handle_metadata(&mut handle)
            .unwrap_or((None, Vec::new()));
        self.handles.insert(id.clone(), handle.clone());
        let manifest = harness::build_spatial_manifest(&handle, bbox, fields);
        self.harness.upsert_manifest(manifest);
        self.log(
            "scope",
            format!("registered handle {} -> {}", handle.id, handle.label),
        );
        handle
    }

    /// Register a file handle without blocking the UI thread on `gdal_inspect`.
    /// Callers can populate metadata asynchronously via `update_handle_metadata`.
    pub fn register_file_deferred(
        &mut self,
        path: impl Into<String>,
        label: impl Into<String>,
    ) -> LayerHandle {
        let path = path.into();
        let id = self.next_input_id();
        let handle = LayerHandle {
            id: id.clone(),
            path,
            label: label.into(),
            is_temp: false,
            geometry_type: None,
            feature_count: None,
            crs: None,
        };
        self.handles.insert(id.clone(), handle.clone());
        self.log(
            "scope",
            format!(
                "registered handle {} -> {} (metadata deferred)",
                handle.id, handle.label
            ),
        );
        handle
    }

    /// Update metadata for a previously registered handle after background inspection finishes.
    pub fn update_handle_metadata(
        &mut self,
        id: &str,
        geometry_type: Option<String>,
        feature_count: Option<i64>,
        crs: Option<String>,
    ) {
        if let Some(h) = self.handles.get_mut(id) {
            if geometry_type.is_some() {
                h.geometry_type = geometry_type;
            }
            if feature_count.is_some() {
                h.feature_count = feature_count.and_then(|c| usize::try_from(c).ok());
            }
            if crs.is_some() {
                h.crs = crs;
            }
            let updated = h.clone();
            let manifest = harness::build_spatial_manifest(&updated, None, Vec::new());
            self.harness.upsert_manifest(manifest);
        }
    }

    pub(crate) fn register_temp_handle(
        &mut self,
        id: &str,
        path: String,
        label: String,
    ) -> LayerHandle {
        let mut handle = LayerHandle {
            id: id.to_string(),
            path,
            label,
            is_temp: true,
            geometry_type: None,
            feature_count: None,
            crs: None,
        };
        let (bbox, fields) = self
            .fill_handle_metadata(&mut handle)
            .unwrap_or((None, Vec::new()));
        self.handles.insert(id.to_string(), handle.clone());
        let manifest = harness::build_spatial_manifest(&handle, bbox, fields);
        self.harness.upsert_manifest(manifest);
        handle
    }

    pub(super) fn fill_handle_metadata(
        &self,
        handle: &mut LayerHandle,
    ) -> Result<(Option<[f64; 4]>, Vec<harness::ManifestField>), String> {
        let info = gis_core::gdal_ffi::gdal_inspect(&gis_core::gdal_ffi::GdalInspectRequest {
            path: handle.path.clone(),
            open_options: Vec::new(),
            gdal_bin: None,
            env: BTreeMap::new(),
        })
        .map_err(|e| e.to_string())?;
        let mut bbox = None;
        let mut fields = Vec::new();
        if let Some(layer) = info.layers.first() {
            handle.geometry_type = layer.geometry_type.clone();
            handle.feature_count = layer.feature_count.map(|v| v as usize);
            handle.crs = layer.crs.clone();
            if let Some(ext) = &layer.extent {
                bbox = Some([ext.min_x, ext.min_y, ext.max_x, ext.max_y]);
            }
            fields = layer
                .fields
                .iter()
                .map(|f| harness::ManifestField {
                    name: f.name.clone(),
                    data_type: f.field_type.clone(),
                    null_rate: 0.0,
                })
                .collect();
        }
        Ok((bbox, fields))
    }

    /// Reset transient state while keeping inputs, history and lineage.
    pub fn begin_run(&mut self, prompt: &str) -> Result<(), String> {
        let trimmed = prompt.trim();
        if trimmed.is_empty() {
            return Err("请输入 GIS 指令。".into());
        }
        self.last_plan_note.clear();
        self.react = react_loop::ReactState::default();
        self.plan.clear();
        self.checkpoints.clear();
        self.approved_steps.clear();
        self.logs.clear();
        self.running = true;
        self.paused = false;
        self.pause_requested = false;
        self.run_id = Some(format!("run-{}", Uuid::new_v4().simple()));
        let ts = chrono::Local::now().to_rfc3339();
        let files: Vec<String> = self
            .handles
            .values()
            .filter(|h| !h.is_temp)
            .map(|h| h.path.clone())
            .collect();
        self.history.push(AgentHistoryEntry {
            id: Uuid::new_v4().to_string(),
            timestamp: ts,
            prompt: trimmed.to_string(),
            files,
        });
        if self.history.len() > 40 {
            let drop = self.history.len() - 40;
            self.history.drain(0..drop);
        }
        self.log("agent", format!("收到指令：{trimmed}"));
        Ok(())
    }

    pub fn abort_run(&mut self, reason: &str) {
        if !self.running && self.plan.is_empty() {
            return;
        }
        self.running = false;
        self.paused = false;
        self.pause_requested = false;
        self.react.active = false;
        self.react.pending_calls.clear();
        self.checkpoints.clear();
        self.approved_steps.clear();
        for step in &mut self.plan {
            if matches!(
                step.status,
                PlanStepStatus::Running | PlanStepStatus::WaitingApproval | PlanStepStatus::Pending
            ) {
                step.status = PlanStepStatus::Aborted;
                if step.summary.is_none() {
                    step.summary = Some(reason.to_string());
                }
            }
        }
        self.log("agent", format!("运行已中止：{reason}"));
    }

    pub fn steer(&mut self, guidance: &str) {
        let g = guidance.trim();
        if g.is_empty() {
            return;
        }
        self.steering_history.push(g.to_string());
        self.log("agent", format!("收到运行中纠偏指令：{g}"));
        // Apply an explicit distance override to the next pending buffer step.
        if let Some(distance) = extract_distance_meters(g) {
            if let Some(step) = self.plan.iter_mut().find(|s| {
                s.tool_name == "gis_buffer"
                    && matches!(
                        s.status,
                        PlanStepStatus::Pending | PlanStepStatus::WaitingApproval
                    )
            }) {
                step.args
                    .insert("distanceMeters".into(), Value::from(distance));
                step.title = format!("生成 {distance:.0} 米缓冲区");
                let title = step.title.clone();
                self.approved_steps.remove(&step.step_id);
                if let Some(cp) = self
                    .checkpoints
                    .iter_mut()
                    .find(|cp| cp.step_id == step.step_id)
                {
                    // Previously displayed approval buttons must not approve new parameters.
                    cp.id = format!("cp-{}", Uuid::new_v4().simple());
                    cp.summary = format!("{title} 将作用于 {}", step.input_handles.join(" + "));
                    cp.warnings = vec![format!("{} · {title}", step.risk.as_str())];
                }
                let summary = format!("已按纠偏指令将缓冲区距离调整为 {distance:.0} 米");
                let msg = format!("{summary}（{title}）");
                self.log("agent", msg);
            }
        }
    }

    pub fn request_pause(&mut self) {
        if self.running {
            self.pause_requested = true;
            self.log("agent", "已请求在当前步骤结束后暂停。");
        }
    }
}
