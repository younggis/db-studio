use super::*;
use db_core::vector::{dimension, Distance};

pub(super) struct Search {
    profile: ConnectionProfile,
    schema: String,
    table: String,
    columns: Vec<ColumnInfo>,
    selected: usize,
    text: String,
    k: usize,
    metric: Distance,
}

pub(super) fn collection_tree(ui: &mut egui::Ui, table: &str, fields: &[ColumnInfo]) {
    ui.indent(("collection", table), |ui| {
        for (prefix, label) in [
            ("vector(", "Vector Fields"),
            ("payload:", "Payload 标量字段"),
            ("field:", "Scalar 字段"),
            ("index:", "Indexes"),
        ] {
            let group: Vec<_> = fields
                .iter()
                .filter(|f| f.data_type.starts_with(prefix))
                .collect();
            egui::CollapsingHeader::new(format!("{label} ({})", group.len()))
                .id_salt((table, prefix))
                .default_open(true)
                .show(ui, |ui| {
                    for f in group {
                        ui.label(format!(
                            "{} · {} {}",
                            f.name,
                            f.data_type
                                .trim_start_matches("payload:")
                                .trim_start_matches("field:")
                                .trim_start_matches("index:"),
                            f.default_value
                                .as_deref()
                                .filter(|s| !s.trim().is_empty())
                                .unwrap_or("")
                        ));
                    }
                });
        }
    });
}

impl DbStudioNextApp {
    pub(super) fn open_vector_search(&mut self, table: String) {
        let Some(profile) = self.effective_profile() else {
            return;
        };
        let columns: Vec<_> = self
            .selected_columns
            .iter()
            .filter(|c| dimension(&c.data_type).is_some())
            .cloned()
            .collect();
        if columns.is_empty() {
            return;
        }
        self.vector_search = Some(Search {
            profile,
            schema: self.current_schema(),
            table,
            columns,
            selected: 0,
            text: String::new(),
            k: 10,
            metric: Distance::Cosine,
        });
    }

    pub(super) fn render_vector_search(&mut self, ctx: &egui::Context) {
        let Some(search) = self.vector_search.as_mut() else {
            return;
        };
        if self.active_conn_id.as_deref() != Some(&search.profile.id)
            || self
                .active_db_override
                .as_ref()
                .is_some_and(|s| Some(s) != search.profile.database.as_ref())
        {
            self.vector_search = None;
            return;
        }
        let mut open = true;
        let mut run = false;
        let settings = &self.ai_settings;
        egui::Window::new("语义相似检索")
            .open(&mut open)
            .collapsible(false)
            .default_width(380.)
            .show(ctx, |ui| {
                ui.strong(format!("{}.{}", search.schema, search.table));
                egui::ComboBox::from_label("向量列")
                    .selected_text(&search.columns[search.selected].name)
                    .show_ui(ui, |ui| {
                        for (i, c) in search.columns.iter().enumerate() {
                            ui.selectable_value(
                                &mut search.selected,
                                i,
                                format!("{} · {}", c.name, c.data_type),
                            );
                        }
                    });
                if db_core::collections::supports(search.profile.engine) {
                    ui.label(format!(
                        "集合距离度量 · {}",
                        search.columns[search.selected]
                            .default_value
                            .as_deref()
                            .filter(|s| !s.trim().is_empty())
                            .unwrap_or("自动")
                    ));
                } else {
                    ui.horizontal(|ui| {
                        for (metric, name) in [
                            (Distance::Cosine, "余弦"),
                            (Distance::L2, "L2"),
                            (Distance::InnerProduct, "负内积"),
                        ] {
                            ui.selectable_value(
                                &mut search.metric,
                                metric,
                                format!("{name} {}", metric.operator()),
                            );
                        }
                    });
                }
                ui.horizontal(|ui| {
                    ui.label("Top-K");
                    ui.add(egui::DragValue::new(&mut search.k).range(1..=1000));
                });
                ui.add(
                    egui::TextEdit::multiline(&mut search.text)
                        .desired_rows(3)
                        .hint_text("输入要检索的自然语言文本"),
                );
                let ready = settings.emb_enabled
                    && !settings.emb_api_key.trim().is_empty()
                    && !settings.emb_model.trim().is_empty()
                    && !settings.emb_base_url.trim().is_empty();
                if ready {
                    ui.small(format!(
                        "仅将输入文本发送给 {}，向量在数据库中比对。",
                        settings.emb_model
                    ));
                } else {
                    ui.label("请先在 AI 设置中启用并配置 Embedding 模型。");
                }
                run = ui
                    .add_enabled(
                        ready && !search.text.trim().is_empty(),
                        egui::Button::new("生成向量并查询"),
                    )
                    .clicked();
            });
        if !open {
            self.vector_search = None;
            return;
        }
        if !run {
            return;
        }
        let search = self.vector_search.take().unwrap();
        let cfg = ai_core::EmbeddingProbeConfig {
            provider: settings.emb_provider.clone(),
            model: settings.emb_model.clone(),
            api_key: settings.emb_api_key.clone(),
            base_url: settings.emb_base_url.clone(),
            dimensions: settings.emb_dimensions,
            timeout_ms: settings.emb_timeout_ms,
        };
        let sql = if db_core::collections::supports(search.profile.engine) {
            db_core::collections::preview(search.profile.engine, &search.table)
        } else {
            format!(
                "-- 语义相似检索 · {} · Top {} · 距离升序",
                search.metric.operator(),
                search.k
            )
        };
        self.open_sql_tab_with(format!("相似检索 · {}", search.table), sql.clone(), false);
        let tab = &mut self.tabs[self.active_tab_idx];
        tab.running = true;
        let tab_id = tab.id.clone();
        let key = tab_id.clone();
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        self.status_text = "正在生成向量并检索…".into();
        let handle = self.rt.spawn(async move {
            let start = Instant::now();
            let result = match ai_core::embed_text(&cfg, &search.text).await {
                Ok(v) if db_core::collections::supports(search.profile.engine) => {
                    db_core::collections::search(
                        &search.profile,
                        &search.table,
                        &search.columns[search.selected],
                        &v,
                        search.k,
                    )
                    .await
                    .map_err(|e| e.to_string())
                }
                Ok(v) => db_core::vector::search(
                    &search.profile,
                    &search.schema,
                    &search.table,
                    &search.columns[search.selected],
                    &v,
                    search.metric,
                    search.k,
                )
                .await
                .map_err(|e| e.to_string()),
                Err(e) => Err(e.to_string()),
            };
            let results = vec![StatementResult {
                sql,
                result,
                duration_ms: start.elapsed().as_millis() as u64,
            }];
            let _ = tx.send(BgEvent::QueryDone { tab_id, results });
            ctx.request_repaint();
        });
        self.running_query_aborts.insert(key, handle.abort_handle());
    }
}
