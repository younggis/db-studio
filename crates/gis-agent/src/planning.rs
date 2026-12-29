use super::*;

impl AgentSession {
    pub fn start_plan(&mut self, prompt: &str, preferred_handle: &str) -> Result<(), String> {
        let trimmed = prompt.trim();
        self.begin_run(trimmed)?;
        let refs: Vec<String> = Self::extract_handle_refs(trimmed)
            .into_iter()
            .filter(|id| self.handles.contains_key(id))
            .collect();
        let primary = refs
            .first()
            .cloned()
            .or_else(|| {
                if self.handles.contains_key(preferred_handle) {
                    Some(preferred_handle.to_string())
                } else {
                    None
                }
            })
            .or_else(|| self.selected_input(preferred_handle).map(|h| h.id))
            .ok_or_else(|| "请先选择至少一个矢量文件或空间表后再启动 GIS Agent。".to_string())?;
        let prompt_lower = trimmed.to_lowercase();
        let has_any = |words: &[&str]| words.iter().any(|w| prompt_lower.contains(w));

        let check_handles: Vec<String> = if has_any(&["检查", "质检", "拓扑", "合法性", "有效几何"])
        {
            let mut v = refs.clone();
            if v.is_empty() {
                v.push(primary.clone());
            }
            v
        } else {
            Vec::new()
        };
        let last_input: Option<String> = Some(primary.clone());

        // 1) Geometry quality / repair
        if !check_handles.is_empty() {
            for (i, hid) in check_handles.iter().enumerate() {
                let args = Self::map_args(vec![("sourceHandle", json!(hid))]);
                self.add_plan_step(
                    &format!("检查几何合法性（{hid}）"),
                    "gis_check_geometry",
                    RiskLevel::L1,
                    args,
                    vec![hid.clone()],
                    None,
                    Vec::new(),
                );
                if has_any(&["修复", "makevalid", "修复几何"]) && i == 0 {
                    let out = self.reserve_temp_id();
                    let args = Self::map_args(vec![("sourceHandle", json!(hid))]);
                    let dep = vec![self
                        .plan
                        .last()
                        .map(|s| s.step_id.clone())
                        .unwrap_or_default()];
                    self.add_plan_step(
                        &format!("修复无效几何（{hid}）"),
                        "gis_fix_geometry",
                        RiskLevel::L2,
                        args,
                        vec![hid.clone()],
                        Some(out.clone()),
                        dep,
                    );
                }
            }
        }

        let mut working = last_input.clone();
        let mut working_is_target = false;

        // 2) Attribute filter (e.g. 筛选主干道) — do not misfire on geometric area filtering ("去除面积小于..." / "只保留面积大于500平")
        let is_area_filter_intent = extract_area_m2(trimmed).is_some()
            && has_any(&[
                "面积", "大于", "小于", "超过", "低于", "不小于", "不大于", "以上", "以下",
                "保留", "筛选", "过滤", "去除", "删除", "去掉", "剔除", "提取",
            ]);
        if !is_area_filter_intent && has_any(&["筛选", "筛", "过滤", "主干道", "快速路", "支路"]) {
            if let Some(src) = working.clone() {
                let expr = if prompt_lower.contains("主干道") {
                    "road_class = '主干道'".to_string()
                } else if prompt_lower.contains("快速路") {
                    "road_class = '快速路'".to_string()
                } else if prompt_lower.contains("支路") {
                    "road_class = '支路'".to_string()
                } else {
                    self.extract_where_clause(trimmed)
                        .unwrap_or_else(|| "1 = 1".into())
                };
                let out = self.reserve_temp_id();
                let args =
                    Self::map_args(vec![("sourceHandle", json!(src)), ("where", json!(expr))]);
                let dep = self
                    .plan
                    .last()
                    .map(|s| vec![s.step_id.clone()])
                    .unwrap_or_default();
                self.add_plan_step(
                    "按属性条件筛选要素",
                    "gis_attribute_filter",
                    RiskLevel::L2,
                    args,
                    vec![src],
                    Some(out.clone()),
                    dep,
                );
                working = Some(out.clone());
                working_is_target = true;
            }
        }

        // 2.5) Multipart to singlepart (e.g. 将多面拆分成多个独立的面)
        if has_any(&["拆分成", "多面拆分", "单部件", "多部件转单部件", "炸开", "multipart", "singlepart"]) {
            if let Some(src) = working.clone() {
                let out = self.reserve_temp_id();
                let args = Self::map_args(vec![("sourceHandle", json!(src))]);
                let dep = self
                    .plan
                    .last()
                    .map(|s| vec![s.step_id.clone()])
                    .unwrap_or_default();
                self.add_plan_step(
                    "多部件要素拆分为独立单部件",
                    "gis_multipart_to_singlepart",
                    RiskLevel::L2,
                    args,
                    vec![src],
                    Some(out.clone()),
                    dep,
                );
                working = Some(out.clone());
                working_is_target = true;
            }
        }

        // 2.6) Geometric area threshold filter (e.g. 去除面积小于10平方公里的 / 只保留面积大于500平的楼宇)
        if is_area_filter_intent {
            if let (Some(src), Some(area_m2)) = (working.clone(), extract_area_m2(trimmed)) {
                let keep_ge = has_any(&[
                    "去除面积小于", "删除面积小于", "去掉面积小于", "剔除面积小于", "过滤面积小于",
                    "大于", "超过", "不小于", "以上", ">=", ">",
                ]);
                let op = if keep_ge { ">=" } else { "<=" };
                let out = self.reserve_temp_id();
                let sql = format!("SELECT * FROM {src} WHERE ST_Area(geometry, 1) {op} {area_m2:.2}");
                let area_label = if area_m2 >= 1_000_000.0 {
                    format!("{:.2} km²", area_m2 / 1_000_000.0)
                } else {
                    format!("{area_m2:.0} m²")
                };
                let args = Self::map_args(vec![
                    ("sourceHandle", json!(src)),
                    ("sql", json!(sql)),
                    ("outputLabel", json!(format!("面积筛选 ({op} {area_label})"))),
                ]);
                let dep = self
                    .plan
                    .last()
                    .map(|s| vec![s.step_id.clone()])
                    .unwrap_or_default();
                self.add_plan_step(
                    &format!("按面积阈值筛选要素（{op} {area_label}）"),
                    "gis_spatial_sql",
                    RiskLevel::L2,
                    args,
                    vec![src],
                    Some(out.clone()),
                    dep,
                );
                working = Some(out.clone());
                working_is_target = true;
            }
        }

        // 3) Clip / overlay with explicit two handles or first two handles
        if has_any(&["裁剪", "裁切", "clip", "叠加"]) {
            let (mask_h, target_h) = self.resolve_clip_handles(trimmed, &refs, &primary);
            if let (Some(mask), Some(target)) = (mask_h, target_h) {
                let out = self.reserve_temp_id();
                let args = Self::map_args(vec![
                    ("targetHandle", json!(target)),
                    ("maskHandle", json!(mask)),
                ]);
                let dep = self
                    .plan
                    .last()
                    .map(|s| vec![s.step_id.clone()])
                    .unwrap_or_default();
                self.add_plan_step(
                    "用掩膜图层裁剪目标图层",
                    "gis_clip",
                    RiskLevel::L2,
                    args,
                    vec![target, mask],
                    Some(out.clone()),
                    dep,
                );
                working = Some(out.clone());
                working_is_target = true;
            }
        }

        // 4) Buffer — avoid false triggers when user refers to an existing buffered layer
        //    (e.g. "将缓冲后的面减去原始图层") or explicitly negates buffering ("不是缓冲500米").
        let is_difference_intent = has_any(&[
            "减去", "减掉", "扣除", "差集", "擦除", "挖空", "环状", "环形", "difference", "erase",
        ]);
        let negates_buffer = has_any(&["不是缓冲", "不要缓冲", "别缓冲", "并非缓冲", "不需要缓冲"]);
        let refers_existing_buffer = has_any(&["缓冲后的", "缓冲面", "缓冲区减", "缓冲图层"]);
        let has_explicit_distance = extract_distance_meters(trimmed).is_some();
        let wants_new_buffer = has_any(&["缓冲", "buffer"])
            && !negates_buffer
            && (!is_difference_intent || (has_explicit_distance && !refers_existing_buffer));
        if wants_new_buffer {
            if let Some(src) = working.clone() {
                let meters = extract_distance_meters(trimmed).unwrap_or(500.0);
                let out = self.reserve_temp_id();
                let args = Self::map_args(vec![
                    ("sourceHandle", json!(src)),
                    ("distanceMeters", json!(meters)),
                ]);
                let dep = self
                    .plan
                    .last()
                    .map(|s| vec![s.step_id.clone()])
                    .unwrap_or_default();
                self.add_plan_step(
                    &format!("生成 {meters:.0} 米缓冲区"),
                    "gis_buffer",
                    RiskLevel::L2,
                    args,
                    vec![src],
                    Some(out.clone()),
                    dep,
                );
                working = Some(out.clone());
                working_is_target = true;
            }
        }

        // 4.5) Difference / Erase / Ring (e.g. 将缓冲后的面减去原始的面得到环状)
        if is_difference_intent {
            let (left_h, right_h) = if refs.len() >= 2 {
                (Some(refs[0].clone()), Some(refs[1].clone()))
            } else if working_is_target {
                // Newly generated working layer minus original primary layer
                (working.clone(), Some(primary.clone()))
            } else {
                // Pick the latest temp layer (preferring a buffered layer) minus the primary original layer
                let mut temps: Vec<&LayerHandle> =
                    self.handles.values().filter(|h| h.is_temp).collect();
                temps.sort_by_key(|h| {
                    h.id.trim_start_matches('T')
                        .parse::<usize>()
                        .unwrap_or(0)
                });
                let picked_temp = if has_any(&["缓冲", "buffer"]) {
                    temps
                        .iter()
                        .rev()
                        .find(|h| h.label.contains("缓冲") || h.label.to_lowercase().contains("buffer"))
                        .or_else(|| temps.last())
                        .map(|h| h.id.clone())
                } else {
                    temps.last().map(|h| h.id.clone())
                };
                let orig = self
                    .handles
                    .values()
                    .find(|h| !h.is_temp)
                    .map(|h| h.id.clone())
                    .or_else(|| Some(primary.clone()));
                match (picked_temp, orig) {
                    (Some(t), Some(o)) if t != o => (Some(t), Some(o)),
                    _ => {
                        let other = self
                            .handles
                            .keys()
                            .find(|k| k.as_str() != primary.as_str())
                            .cloned();
                        (Some(primary.clone()), other)
                    }
                }
            };
            if let (Some(left), Some(right)) = (left_h, right_h) {
                if left != right {
                    let out = self.reserve_temp_id();
                    let args = Self::map_args(vec![
                        ("sourceHandle", json!(left)),
                        ("maskHandle", json!(right)),
                    ]);
                    let dep = self
                        .plan
                        .last()
                        .map(|s| vec![s.step_id.clone()])
                        .unwrap_or_default();
                    self.add_plan_step(
                        &format!("图层差集擦除（{left} 减去 {right}）"),
                        "gis_difference",
                        RiskLevel::L2,
                        args,
                        vec![left, right],
                        Some(out.clone()),
                        dep,
                    );
                    working = Some(out.clone());
                    working_is_target = true;
                }
            }
        }

        // 4.6) Symmetric difference / Intersect / Union / Dissolve / Reproject
        if has_any(&["对称差", "异或", "sym_difference"]) {
            let (l, r) = if refs.len() >= 2 {
                (Some(refs[0].clone()), Some(refs[1].clone()))
            } else {
                let other = self.handles.keys().find(|k| k.as_str() != primary.as_str()).cloned();
                (working.clone(), other)
            };
            if let (Some(left), Some(right)) = (l, r) {
                if left != right {
                    let out = self.reserve_temp_id();
                    let args = Self::map_args(vec![("leftHandle", json!(left)), ("rightHandle", json!(right))]);
                    let dep = self.plan.last().map(|s| vec![s.step_id.clone()]).unwrap_or_default();
                    self.add_plan_step(&format!("计算对称差（{left} ⊕ {right}）"), "gis_sym_difference", RiskLevel::L2, args, vec![left, right], Some(out.clone()), dep);
                    working = Some(out);
                    working_is_target = true;
                }
            }
        } else if has_any(&["交集", "相交", "求交", "intersect"]) {
            let (l, r) = if refs.len() >= 2 {
                (Some(refs[0].clone()), Some(refs[1].clone()))
            } else {
                let other = self.handles.keys().find(|k| k.as_str() != primary.as_str()).cloned();
                (working.clone(), other)
            };
            if let (Some(left), Some(right)) = (l, r) {
                if left != right {
                    let out = self.reserve_temp_id();
                    let args = Self::map_args(vec![("leftHandle", json!(left)), ("rightHandle", json!(right))]);
                    let dep = self.plan.last().map(|s| vec![s.step_id.clone()]).unwrap_or_default();
                    self.add_plan_step(&format!("求图层交集（{left} ∩ {right}）"), "gis_intersect", RiskLevel::L2, args, vec![left, right], Some(out.clone()), dep);
                    working = Some(out);
                    working_is_target = true;
                }
            }
        } else if has_any(&["联合", "并集", "union"]) {
            let (l, r) = if refs.len() >= 2 {
                (Some(refs[0].clone()), Some(refs[1].clone()))
            } else {
                let other = self.handles.keys().find(|k| k.as_str() != primary.as_str()).cloned();
                (working.clone(), other)
            };
            if let (Some(left), Some(right)) = (l, r) {
                if left != right {
                    let out = self.reserve_temp_id();
                    let args = Self::map_args(vec![("leftHandle", json!(left)), ("rightHandle", json!(right))]);
                    let dep = self.plan.last().map(|s| vec![s.step_id.clone()]).unwrap_or_default();
                    self.add_plan_step(&format!("图层联合叠加（{left} ∪ {right}）"), "gis_union", RiskLevel::L2, args, vec![left, right], Some(out.clone()), dep);
                    working = Some(out);
                    working_is_target = true;
                }
            }
        }
        if has_any(&["融合", "dissolve"]) {
            if let Some(src) = working.clone() {
                let out = self.reserve_temp_id();
                let args = Self::map_args(vec![("sourceHandle", json!(src))]);
                let dep = self.plan.last().map(|s| vec![s.step_id.clone()]).unwrap_or_default();
                self.add_plan_step("融合图层要素", "gis_dissolve", RiskLevel::L2, args, vec![src], Some(out.clone()), dep);
                working = Some(out);
                working_is_target = true;
            }
        }

        // 5) Other single-layer transforms
        for (words, tool, title, risk, extra) in [
            (
                &["简化", "抽稀", "simplify"][..],
                "gis_simplify",
                "几何抽稀（Douglas-Peucker）",
                RiskLevel::L2,
                0,
            ),
            (
                &["凸包", "convex"][..],
                "gis_convex_hull",
                "生成凸包多边形",
                RiskLevel::L2,
                1,
            ),
            (
                &["质心", "中心点", "centroid"][..],
                "gis_centroid",
                "生成要素质心点",
                RiskLevel::L2,
                2,
            ),
        ] {
            if has_any(&words) {
                if let Some(src) = working.clone() {
                    let out = self.reserve_temp_id();
                    let args = Self::map_args(vec![("sourceHandle", json!(src))]);
                    let dep = self
                        .plan
                        .last()
                        .map(|s| vec![s.step_id.clone()])
                        .unwrap_or_default();
                    if extra == 0 {
                        // default tolerance stored for execution
                    }
                    self.add_plan_step(title, tool, risk, args, vec![src], Some(out.clone()), dep);
                    working = Some(out.clone());
                    working_is_target = true;
                }
            }
        }

        // 6) Geometry statistics / calculation (skip if prompt only asked for area threshold filtering)
        if !is_area_filter_intent && has_any(&["统计", "总长度", "长度", "面积", "汇总", "计算"]) {
            if let Some(src) = working.clone() {
                let args = Self::map_args(vec![("sourceHandle", json!(src))]);
                let dep = self
                    .plan
                    .last()
                    .map(|s| vec![s.step_id.clone()])
                    .unwrap_or_default();
                self.add_plan_step(
                    if has_any(&["长度"]) && !has_any(&["面积"]) {
                        "统计要素总长度与分类汇总"
                    } else if has_any(&["面积"]) && !has_any(&["长度"]) {
                        "统计要素总面积与分类汇总"
                    } else {
                        "统计要素长度/面积指标"
                    },
                    "gis_calc_geometry",
                    RiskLevel::L2,
                    args,
                    vec![src],
                    None,
                    dep,
                );
            }
        }

        // 7) Export / convert (L3)
        if has_any(&["导出", "转换", "转成", "转出", "export", "convert"]) {
            let src = working.clone().or_else(|| Some(primary.clone()));
            if let Some(src) = src {
                let ext = detect_output_extension(trimmed).unwrap_or("gpkg".into());
                let out_path = PathBuf::from(&self.temp_dir).join(format!("agent_output.{}", ext));
                let args = Self::map_args(vec![
                    ("sourceHandle", json!(src)),
                    ("outputPath", json!(out_path.display().to_string())),
                    ("targetFormat", json!(ext)),
                ]);
                let dep = self
                    .plan
                    .last()
                    .map(|s| vec![s.step_id.clone()])
                    .unwrap_or_default();
                self.add_plan_step(
                    &format!("导出结果为 {}", ext.to_uppercase()),
                    "gis_convert",
                    RiskLevel::L3,
                    args,
                    vec![src],
                    None,
                    dep,
                );
            }
        }

        // 8) Database import/export (L3) – planned and approval-gated
        if has_any(&["入库", "导入数据库", "postgis", "写入数据库"]) {
            let src = working.clone().or_else(|| Some(primary.clone()));
            if let Some(src) = src {
                let args = Self::map_args(vec![("sourceHandle", json!(src))]);
                let dep = self
                    .plan
                    .last()
                    .map(|s| vec![s.step_id.clone()])
                    .unwrap_or_default();
                self.add_plan_step(
                    "导入当前工作集到空间数据库",
                    "gis_import_database",
                    RiskLevel::L3,
                    args,
                    vec![src],
                    None,
                    dep,
                );
            }
        }

        // Fallback: inspect primary handle
        if self.plan.is_empty() {
            let args = Self::map_args(vec![("sourceHandle", json!(primary))]);
            self.add_plan_step(
                "检视当前工作集图层元数据",
                "gis_inspect",
                RiskLevel::L1,
                args,
                vec![primary.clone()],
                None,
                Vec::new(),
            );
        }
        let _ = working_is_target;
        self.log("agent", format!("已生成执行计划（{} 步）", self.plan.len()));
        Ok(())
    }

    /// Asks the configured OpenAI-compatible chat model for a controlled GIS plan.
    /// Returns validated `ModelPlanStep`s (tool names are checked against the tool registry).
    pub async fn request_model_plan(
        &self,
        settings: &storage_core::AiModelSettings,
        prompt: &str,
    ) -> Result<Vec<ModelPlanStep>, String> {
        Ok(self
            .request_model_plan_with_note(settings, prompt)
            .await?
            .steps)
    }

    /// Like `request_model_plan` but also returns the model's short `planNote`
    /// explaining the chosen order / key parameters for display in the timeline.
    pub async fn request_model_plan_with_note(
        &self,
        settings: &storage_core::AiModelSettings,
        prompt: &str,
    ) -> Result<ModelPlanDraft, String> {
        self.planning_request(prompt).request(settings).await
    }

    /// Capture only planner inputs. No credentials, execution logs, or full session clone.
    pub fn planning_request(&self, prompt: &str) -> PlanningRequest {
        let inputs = self
            .handles
            .values()
            .map(|h| {
                let fields = self
                    .harness
                    .manifests
                    .get(&h.id)
                    .map(|m| m.fields.iter().take(12).map(|f| f.name.clone()).collect())
                    .unwrap_or_default();
                (h.clone(), fields)
            })
            .collect();
        PlanningRequest {
            inputs,
            context: self.harness.build_prompt_context(),
            prompt: prompt.to_owned(),
        }
    }
}

pub struct PlanningRequest {
    inputs: Vec<(LayerHandle, Vec<String>)>,
    context: String,
    prompt: String,
}

impl PlanningRequest {
    pub async fn request(
        self,
        settings: &storage_core::AiModelSettings,
    ) -> Result<ModelPlanDraft, String> {
        if settings.api_key.trim().is_empty() {
            return Err("未配置 AI 模型 API Key".into());
        }
        let prompt = self.prompt;
        let handles: Vec<String> = self
            .inputs
            .iter()
            .map(|(h, fields)| {
                let temp = if h.is_temp {
                    "临时产出"
                } else {
                    "输入图层"
                };
                let field_note = if !fields.is_empty() {
                    format!(" | 字段: {}", fields.join(", "))
                } else if !h.is_temp
                    && !h.path.starts_with("db://")
                    && std::path::Path::new(&h.path).exists()
                {
                    gis_core::gdal_ffi::gdal_inspect(&gis_core::gdal_ffi::GdalInspectRequest {
                        path: h.path.clone(),
                        open_options: Vec::new(),
                        gdal_bin: None,
                        env: BTreeMap::new(),
                    })
                    .ok()
                    .and_then(|info| info.layers.first().cloned())
                    .map(|layer| {
                        let names: Vec<String> = layer
                            .fields
                            .iter()
                            .take(12)
                            .map(|f| f.name.clone())
                            .collect();
                        if names.is_empty() {
                            String::new()
                        } else {
                            format!(" | 字段: {}", names.join(", "))
                        }
                    })
                    .unwrap_or_default()
                } else {
                    String::new()
                };
                format!(
                    "- {} ({}): {} | {}{}",
                    h.id,
                    temp,
                    h.label,
                    h.summary(),
                    field_note
                )
            })
            .collect();
        let tools: Vec<String> = tool_registry()
            .iter()
            .map(|t| format!("- {} [{}]: {}", t.name, t.risk.as_str(), t.description))
            .collect();
        let system = format!(
            "你是 DB Studio 的 GIS Agent 规划器。只输出严格 JSON，不要 Markdown、不要解释。\n\
             输出格式：{{\"planNote\":\"用1-3句中文简要说明整体规划顺序与关键参数（不要展开逐步内部推理）\",\"steps\":[{{\"title\":\"步骤中文名\",\"toolName\":\"gis_xxx\",\"risk\":\"L1|L2|L3\",\"args\":{{}},\"inputHandles\":[\"L1\"],\"dependsOn\":[]}}]}}\n\
             规则：\n1. 只能使用下列白名单工具；2. 最多 8 步；3. 句柄只能引用当前工作集 ID 或前序步骤输入；\n4. 每步 args 使用工具参数（GIS 常用：sourceHandle/targetHandle/maskHandle/distanceMeters/outputPath/where）；\n5. 优先选择能直接执行的组合：gis_attribute_filter → gis_buffer / gis_clip → gis_calc_geometry → gis_convert；6. gis_attribute_filter 的 where 只能引用当前工作集中列出的字段名，禁止编造不存在的字段；若需按面积/长度筛选且当前图层无该字段，必须先调用 gis_calc_geometry（输出含 area_m2/area_km2/length_m/length_km 的临时图层），再对临时图层执行 gis_attribute_filter。\n\n常用工具参数样例（请严格使用这些键名）：\n- gis_attribute_filter: {{\"sourceHandle\":\"L1\",\"where\":\"\"field\" > 0\"}}\n- gis_buffer: {{\"sourceHandle\":\"L1\",\"distanceMeters\":500}}\n- gis_clip: {{\"targetHandle\":\"L1\",\"maskHandle\":\"L2\"}}\n- gis_spatial_filter: {{\"targetHandle\":\"L1\",\"predicateHandle\":\"L2\"}}\n- gis_calc_geometry: {{\"sourceHandle\":\"L1\"}}\n- gis_check_geometry: {{\"sourceHandle\":\"L1\"}}\n- gis_convert: {{\"sourceHandle\":\"L1\",\"outputPath\":\"F:\\\\temp\\\\gis_agent_output.geojson\",\"targetFormat\":\"geojson\"}}\n- gis_simplify / gis_centroid / gis_convex_hull / gis_fix_geometry: {{\"sourceHandle\":\"L1\"}}\n每个步骤的 outputHandle 可省略（系统自动分配）；引用前序步骤输出时可在 inputHandles 填 \"T1\"。\n\n当前工作集：\n{}\n\n允许工具：\n{}",
            handles.join("\n"),
            tools.join("\n")
        );
        // Spatial Harness 3-layer context: Spatial Manifests + cross-layer
        // warnings + turn memory + active Paused-on-Error FailureFrame.
        let harness_context = self.context;
        let system = if harness_context.is_empty() {
            system
        } else {
            format!("{system}\n\n{harness_context}")
        };
        let harness_tool_examples = r#"

Spatial Harness 智能自动投影与新工具参数样例（请严格使用这些键名）：
- 【重要】Spatial Harness 已内置 Smart Auto-CRS 自动投影中间件：对地理坐标系（EPSG:4326）执行 gis_split_lines / gis_buffer / gis_calc_geometry / gis_simplify / gis_points_along_lines / gis_create_grid 等米制工具时，后台会自动投影至最优当地 UTM 完成精确计算并自动还原坐标系，**无需手动插入 gis_reproject 或 gis_convert**（除非用户明确要求转换坐标系或导出文件）。
- gis_split_lines: {"sourceHandle":"L1","segmentLengthMeters":1000}  直接对输入图层调用，后台自动处理米制投影
- gis_spatial_sql: {"sourceHandle":"L1","sql":"SELECT * FROM L1 WHERE score > 50"}  SQL 用句柄 ID 引用图层
- gis_micro_op: {"sourceHandle":"L1","spec":{"name":"评分","outputField":"score2","baseValue":0,"rules":[{"kind":"threshold_bonus","field":"score","op":"gt","threshold":50,"delta":100}]}}
- gis_map_auto_style: {"sourceHandle":"L1","fieldName":"score","ramp":"suitability"}
- gis_map_render_preview / gis_map_export_highres: {"sourceHandles":["L1"],"title":"专题图","dpi":300,"format":"png"}
- gis_buffer 平端头（线端点不额外外扩，仅左右两侧 buffer）: {"sourceHandle":"T1","distanceMeters":50,"capStyle":"flat"}
"#;
        let system = format!("{system}{harness_tool_examples}");
        let system = format!("{system}\n\n输出要求补充：JSON 顶层必须填写 planNote 字段（1-3 句中文，简要说明为什么这样排序/选参，不要展开逐步内部推理）。");
        let messages = vec![
            ai_core::ChatMessage {
                role: "system".into(),
                content: system,
            },
            ai_core::ChatMessage {
                role: "user".into(),
                content: prompt.to_string(),
            },
        ];
        // Reasoning-capable models can take tens of seconds to plan. The settings
        // default (60s) timed out in real G318 follow-up turns, so give planning a
        // 180s floor while preserving any larger user-configured timeout.
        let mut plan_settings = settings.clone();
        plan_settings.timeout_ms = plan_settings.timeout_ms.max(180_000);
        let content = ai_core::chat_completion(&plan_settings, &messages)
            .await
            .map_err(|e| e.to_string())?;
        parse_model_plan_draft(&content)
    }
}

impl AgentSession {
    pub fn accept_model_plan(&mut self, run_id: &str, draft: ModelPlanDraft) -> Result<(), String> {
        if !self.running || self.run_id.as_deref() != Some(run_id) || !self.plan.is_empty() {
            return Err("规划结果已过期".into());
        }
        self.apply_model_plan(draft.steps)?;
        self.last_plan_note = draft.plan_note;
        if !self.last_plan_note.trim().is_empty() {
            self.log("agent", format!("规划说明：{}", self.last_plan_note.trim()));
        }
        Ok(())
    }

    pub fn apply_model_plan(&mut self, raw_steps: Vec<ModelPlanStep>) -> Result<(), String> {
        let mut steps: Vec<PlanStep> = Vec::new();
        let mut mapped_outputs = BTreeMap::<String, String>::new();
        let primary = self
            .handles
            .values()
            .find(|h| !h.is_temp)
            .map(|h| h.id.clone())
            .unwrap_or_default();
        for raw in raw_steps.into_iter().take(12) {
            let raw_tool = raw.tool_name.trim();
            let tool_owned = if raw_tool.starts_with("gis_") {
                raw_tool.to_string()
            } else {
                format!("gis_{raw_tool}")
            };
            let tool = tool_owned.as_str();
            let Some(desc) = tool_descriptor(tool) else {
                continue;
            };
            let mut args = raw.args;
            normalize_model_args(tool, &mut args);
            for (_k, v) in args.iter_mut() {
                remap_template_value(v, &mapped_outputs);
            }
            let mut input_handles = raw.input_handles.clone();
            for id in &mut input_handles {
                if let Some(mapped) = mapped_outputs.get(id.as_str()) {
                    *id = mapped.to_string();
                }
            }
            input_handles.retain(|id| {
                self.handles.contains_key(id)
                    || steps
                        .iter()
                        .any(|s| s.output_handle.as_deref() == Some(id.as_str()))
            });
            if input_handles.is_empty() {
                if let Some(source) = args
                    .get("sourceHandle")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                {
                    input_handles.push(source.to_owned());
                } else if !primary.is_empty() {
                    input_handles.push(primary.clone());
                }
            }
            let output_handle = if tool_produces_output(tool) {
                let out = self.reserve_temp_id();
                if let Some(orig) = raw.output_handle {
                    mapped_outputs.insert(orig, out.clone());
                }
                // Models often reference the first generated output as T1/T2... even when
                // they omit outputHandle; keep a deterministic alias mapping for those refs.
                let auto_alias = format!("T{}", steps.len() + 1);
                // Never shadow a handle that already exists: a follow-up plan may legitimately
                // read existing T2 while its new outputs start at T6 (T2 must NOT be rewritten
                // to the first/second new output). Only mint a synthetic alias when the token
                // is not already a real/placeholder handle.
                if !self.handles.contains_key(&auto_alias)
                    && !steps
                        .iter()
                        .any(|s| s.output_handle.as_ref() == Some(&auto_alias))
                {
                    mapped_outputs
                        .entry(auto_alias)
                        .or_insert_with(|| out.clone());
                }
                Some(out)
            } else {
                None
            };
            // Reserve an ID in the plan, but publish the handle only when the tool succeeds.
            // Inputs were remapped before this step reserved its output. A second
            // lookup could point sourceHandle at the step's own future output.
            if args.get("sourceHandle").and_then(Value::as_str).is_none() {
                if let Some(first) = input_handles.first() {
                    if matches!(
                        tool,
                        "gis_buffer"
                            | "gis_id"
                            | "gis_convert"
                            | "gis_calc_geometry"
                            | "gis_check_geometry"
                            | "gis_attribute_filter"
                            | "gis_fix_geometry"
                            | "gis_simplify"
                            | "gis_centroid"
                            | "gis_convex_hull"
                    ) {
                        args.insert("sourceHandle".into(), Value::String(first.clone()));
                    }
                }
            }
            match tool {
                "gis_clip" => {
                    if !args
                        .get("targetHandle")
                        .is_some_and(|v| v.as_str().is_some_and(|s| !s.is_empty()))
                    {
                        let t = input_handles.first().cloned().or_else(|| {
                            args.get("sourceHandle")
                                .and_then(|v| v.as_str())
                                .map(|s| s.to_string())
                        });
                        if let Some(t) = t {
                            args.insert("targetHandle".into(), Value::String(t));
                        }
                    }
                    if !args
                        .get("maskHandle")
                        .is_some_and(|v| v.as_str().is_some_and(|s| !s.is_empty()))
                    {
                        if let Some(m) = input_handles.get(1).cloned() {
                            args.insert("maskHandle".into(), Value::String(m));
                        }
                    }
                }
                "gis_spatial_filter" => {
                    if !args
                        .get("targetHandle")
                        .is_some_and(|v| v.as_str().is_some_and(|s| !s.is_empty()))
                    {
                        if let Some(t) = input_handles.first().cloned() {
                            args.insert("targetHandle".into(), Value::String(t));
                        }
                    }
                    if !args
                        .get("predicateHandle")
                        .is_some_and(|v| v.as_str().is_some_and(|s| !s.is_empty()))
                    {
                        if let Some(m) = input_handles.get(1).cloned() {
                            args.insert("predicateHandle".into(), Value::String(m));
                        }
                    }
                }
                "gis_attribute_filter" => {
                    if !args
                        .get("where")
                        .is_some_and(|v| v.as_str().is_some_and(|s| !s.trim().is_empty()))
                    {
                        args.insert("where".into(), Value::String("1 = 1".into()));
                    }
                }
                "gis_convert" => {
                    let has_out = args
                        .get("outputPath")
                        .and_then(|v| v.as_str())
                        .is_some_and(|s| !s.trim().is_empty());
                    if !has_out {
                        let base = self.temp_dir.clone();
                        args.insert(
                            "outputPath".into(),
                            Value::String(format!("{base}\\gis_agent_output.geojson")),
                        );
                    }
                    if !args
                        .get("targetFormat")
                        .is_some_and(|v| v.as_str().is_some_and(|s| !s.trim().is_empty()))
                    {
                        args.insert("targetFormat".into(), Value::String("geojson".into()));
                    }
                }
                _ => {}
            }
            let n = steps.len() + 1;
            let title = if raw.title.trim().is_empty() {
                format!("执行 {}", desc.description)
            } else {
                raw.title.trim().to_string()
            };
            let mut depends_on: Vec<String> = Vec::new();
            for raw_dep in &raw.depends_on {
                let d = raw_dep.trim();
                if d.is_empty() {
                    continue;
                }
                let dl = d.to_lowercase();
                // 1. Exact step_id match ("step-1")
                if let Some(found) = steps.iter().find(|s| s.step_id.eq_ignore_ascii_case(d)) {
                    if !depends_on.contains(&found.step_id) {
                        depends_on.push(found.step_id.clone());
                    }
                    continue;
                }
                // 2. Numeric / variant step reference ("1", "step1", "step_1", "s1")
                let digits: String = dl
                    .trim_start_matches("step")
                    .trim_start_matches(['-', '_', 's'])
                    .chars()
                    .take_while(|c| c.is_ascii_digit())
                    .collect();
                if let Ok(idx1) = digits.parse::<usize>() {
                    if idx1 >= 1 && idx1 <= steps.len() {
                        let sid = steps[idx1 - 1].step_id.clone();
                        if !depends_on.contains(&sid) {
                            depends_on.push(sid);
                        }
                        continue;
                    }
                }
                // 3. Output handle alias or remapped handle ("T1"), or tool_name / title match
                let remapped = mapped_outputs.get(d).map(String::as_str).unwrap_or(d);
                if let Some(found) = steps.iter().rev().find(|s| {
                    s.output_handle.as_deref() == Some(remapped)
                        || s.output_handle.as_deref() == Some(d)
                        || s.tool_name.eq_ignore_ascii_case(d)
                        || s.title == d
                }) {
                    if !depends_on.contains(&found.step_id) {
                        depends_on.push(found.step_id.clone());
                    }
                }
            }
            // Also ensure any earlier step producing one of our input_handles is recorded as a dependency.
            for ih in &input_handles {
                if let Some(prod) = steps
                    .iter()
                    .rev()
                    .find(|s| s.output_handle.as_deref() == Some(ih.as_str()))
                {
                    if !depends_on.contains(&prod.step_id) {
                        depends_on.push(prod.step_id.clone());
                    }
                }
            }
            if depends_on.is_empty() && n > 1 {
                if let Some(last) = steps.last() {
                    depends_on.push(last.step_id.clone());
                }
            }
            steps.push(PlanStep {
                step_id: format!("step-{n}"),
                title,
                tool_name: tool.to_string(),
                risk: desc.risk,
                status: PlanStepStatus::Pending,
                args,
                input_handles,
                output_handle,
                depends_on,
                duration_ms: None,
                summary: None,
                warnings: Vec::new(),
                percent: None,
                iteration: 0,
                thought: None,
                recovered: false,
            });
        }
        if steps.is_empty() {
            return Err("模型未返回受控白名单内的有效步骤".into());
        }
        self.plan = steps;
        self.checkpoints.clear();
        self.approved_steps.clear();
        self.running = true;
        self.paused = false;
        self.pause_requested = false;
        self.log("agent", format!("模型规划完成，共 {} 步", self.plan.len()));
        Ok(())
    }

    fn resolve_clip_handles(
        &self,
        prompt: &str,
        refs: &[String],
        primary: &str,
    ) -> (Option<String>, Option<String>) {
        // Prefer explicit "用 <mask> 裁剪 <target>" order.
        let lower = prompt.to_lowercase();
        if let Some(pos) = lower
            .find("裁剪")
            .or_else(|| lower.find("裁切"))
            .or_else(|| lower.find("clip"))
        {
            let before = Self::extract_handle_refs(&prompt[..pos]);
            let after = Self::extract_handle_refs(&prompt[pos..]);
            let mask = before.into_iter().find(|id| self.handles.contains_key(id));
            let target = after.into_iter().find(|id| self.handles.contains_key(id));
            if let (Some(m), Some(t)) = (mask.clone(), target.clone()) {
                return (Some(m), Some(t));
            }
            if let Some(m) = mask {
                let t = refs
                    .iter()
                    .find(|id| **id != m)
                    .cloned()
                    .or_else(|| Some(primary.to_string()));
                return (Some(m), t);
            }
            if let Some(t) = target {
                let m = refs.iter().find(|id| **id != t).cloned();
                if let Some(m) = m {
                    return (Some(m), Some(t));
                }
            }
        }
        if refs.len() >= 2 {
            // In "用L1裁剪L2" or sample prompt order, first is mask, second target.
            return (Some(refs[0].clone()), Some(refs[1].clone()));
        }
        let inputs: Vec<String> = self
            .handles
            .values()
            .filter(|h| !h.is_temp)
            .map(|h| h.id.clone())
            .collect();
        if inputs.len() >= 2 {
            return (Some(inputs[0].clone()), Some(inputs[1].clone()));
        }
        (None, None)
    }

    fn extract_where_clause(&self, prompt: &str) -> Option<String> {
        let idx = prompt.find("where").or_else(|| prompt.find("WHERE"));
        if let Some(i) = idx {
            let rest = prompt[i + 5..].trim();
            if !rest.is_empty() {
                return Some(rest.trim_end_matches(['。', '.', '；', ';']).to_string());
            }
        }
        None
    }
}

/// Extract an area threshold in square meters from prompts like
/// "去除面积小于10平方公里的", "保留面积大于 500 平方米", "面积小于2.5公顷".
fn extract_area_m2(prompt: &str) -> Option<f64> {
    let lower = prompt.to_lowercase();
    let chars: Vec<(usize, char)> = lower.char_indices().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i].1.is_ascii_digit() {
            let start = chars[i].0;
            let mut j = i + 1;
            let mut dot = false;
            while j < chars.len() && (chars[j].1.is_ascii_digit() || (chars[j].1 == '.' && !dot)) {
                if chars[j].1 == '.' {
                    dot = true;
                }
                j += 1;
            }
            let end = if j < chars.len() { chars[j].0 } else { lower.len() };
            if let Ok(val) = lower[start..end].parse::<f64>() {
                let tail = lower[end..].trim_start();
                if tail.starts_with("平方公里") || tail.starts_with("平方千米") || tail.starts_with("km2") || tail.starts_with("km²") {
                    return Some(val * 1_000_000.0);
                }
                if tail.starts_with("公顷") || tail.starts_with("ha") {
                    return Some(val * 10_000.0);
                }
                if tail.starts_with("亩") {
                    return Some(val * 666.6667);
                }
                if tail.starts_with("平方米")
                    || tail.starts_with("平米")
                    || tail.starts_with("平方")
                    || tail.starts_with("平")
                    || tail.starts_with("㎡")
                    || tail.starts_with("m2")
                    || tail.starts_with("m²")
                {
                    return Some(val);
                }
            }
            i = j;
        } else {
            i += 1;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn earlier_output_is_remapped_once_when_aliases_overlap() {
        let mut session = AgentSession::new();
        session.next_temp = 2;
        let steps = parse_model_plan_json(r#"{"steps":[
            {"toolName":"gis_buffer","args":{"sourceHandle":"L1"},"outputHandle":"T1"},
            {"toolName":"gis_buffer","args":{"sourceHandle":"T1"},"outputHandle":"T2"}
        ]}"#).unwrap();
        session.apply_model_plan(steps).unwrap();
        assert_eq!(session.plan[1].args["sourceHandle"], "T2");
        assert_eq!(session.plan[1].input_handles, ["T2"]);
        assert_eq!(session.plan[1].output_handle.as_deref(), Some("T3"));
        assert!(!session.handles.contains_key("T3"));
        let _ = std::fs::remove_dir(session.temp_dir);
    }
}
