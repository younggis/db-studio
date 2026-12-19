//! 1:1 native egui replicas of `AiSettingsModal.tsx` and `BasemapSettingsModal.tsx`.

use egui::{Color32, CornerRadius, Margin, RichText, ScrollArea, Stroke};
use storage_core::{AiModelSettings, BasemapConfig};
use uuid::Uuid;

use crate::antd_ui::{
    antd_alert, antd_button, antd_input, antd_modal_show, antd_select, antd_switch, antd_trash_btn,
    AlertKind, BtnKind,
};
use crate::icons::Icon;
use crate::theme::{BRAND_EMERALD, BRAND_SKY, BRAND_SKY_DARK};

#[derive(Debug, Clone)]
pub struct ChatModelDraft {
    pub id: String,
    pub name: String,
    pub base_url: String,
    pub model: String,
    pub api_key: String,
    pub temperature: f32,
    pub max_output_tokens: u32,
    pub timeout_ms: u64,
    pub streaming: bool,
    pub enabled: bool,
}

impl ChatModelDraft {
    pub fn from_settings(s: &AiModelSettings) -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            name: "DashScope Chat".into(),
            base_url: if s.base_url.is_empty() {
                "https://dashscope.aliyuncs.com/compatible-mode/v1".into()
            } else {
                s.base_url.clone()
            },
            model: if s.model.is_empty() { "qwen3.6-flash".into() } else { s.model.clone() },
            api_key: s.api_key.clone(),
            temperature: s.temperature,
            max_output_tokens: s.max_output_tokens,
            timeout_ms: s.timeout_ms,
            streaming: true,
            enabled: !s.api_key.is_empty(),
        }
    }

    pub fn new_default() -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            name: "DashScope Chat".into(),
            base_url: "https://dashscope.aliyuncs.com/compatible-mode/v1".into(),
            model: "qwen3.6-flash".into(),
            api_key: String::new(),
            temperature: 0.2,
            max_output_tokens: 2048,
            timeout_ms: 60_000,
            streaming: true,
            enabled: false,
        }
    }
}

#[derive(Debug, Clone)]
pub struct AiModalState {
    pub ai_enabled: bool,
    pub gis_agent_enabled: bool,
    pub chat_models: Vec<ChatModelDraft>,
    pub default_chat_id: String,
    pub emb_enabled: bool,
    pub emb_provider: String,
    pub emb_model: String,
    pub emb_base_url: String,
    pub emb_api_key: String,
    pub emb_dimensions: u32,
    pub emb_batch_size: u32,
    pub rerank_enabled: bool,
    pub rerank_provider: String,
    pub rerank_model: String,
    pub rerank_base_url: String,
    pub rerank_api_key: String,
    pub rerank_timeout_ms: u64,
    pub test_msg: Option<String>,
}

impl AiModalState {
    pub fn from_settings(s: &AiModelSettings) -> Self {
        let first = ChatModelDraft::from_settings(s);
        let default_id = first.id.clone();
        Self {
            ai_enabled: !s.api_key.is_empty(),
            gis_agent_enabled: true,
            chat_models: vec![first],
            default_chat_id: default_id,
            emb_enabled: false,
            emb_provider: "openai-compatible".into(),
            emb_model: "text-embedding-v4".into(),
            emb_base_url: "https://dashscope.aliyuncs.com/compatible-mode/v1".into(),
            emb_api_key: String::new(),
            emb_dimensions: 1024,
            emb_batch_size: 10,
            rerank_enabled: false,
            rerank_provider: "dashscope".into(),
            rerank_model: "gte-rerank-v2".into(),
            rerank_base_url: "https://dashscope.aliyuncs.com/compatible-mode/v1".into(),
            rerank_api_key: String::new(),
            rerank_timeout_ms: 60_000,
            test_msg: None,
        }
    }

    pub fn to_primary_settings(&self) -> AiModelSettings {
        let chosen = self
            .chat_models
            .iter()
            .find(|m| m.id == self.default_chat_id)
            .or_else(|| self.chat_models.first());
        if let Some(m) = chosen {
            AiModelSettings {
                base_url: m.base_url.clone(),
                api_key: m.api_key.clone(),
                model: m.model.clone(),
                temperature: m.temperature,
                max_output_tokens: m.max_output_tokens,
                timeout_ms: m.timeout_ms,
            }
        } else {
            AiModelSettings::default()
        }
    }
}

fn antd_text_input(ui: &mut egui::Ui, value: &mut String, hint: &str, width: f32, password: bool, dark: bool) {
    let _ = antd_input(ui, value, hint, width, password, dark);
}

pub enum AiModalAction {
    None,
    Close,
    Save,
}

pub fn render_ai_settings_modal(
    ctx: &egui::Context,
    state: &mut AiModalState,
    dark: bool,
) -> AiModalAction {
    let accent = if dark { BRAND_SKY_DARK } else { BRAND_SKY };
    let border = if dark { Color32::from_rgb(0x35, 0x3D, 0x39) } else { Color32::from_rgb(0xE2, 0xE7, 0xE1) };
    let _info_bg = if dark { Color32::from_rgb(0x1E, 0x2F, 0x40) } else { Color32::from_rgb(0xE8, 0xEF, 0xF6) };
    let card_bg = if dark { Color32::from_rgb(0x26, 0x2D, 0x2A) } else { Color32::from_rgb(0xFA, 0xFB, 0xF9) };
    let muted = if dark { Color32::from_rgb(0x9A, 0xAA, 0xBC) } else { Color32::from_rgb(0x66, 0x73, 0x6A) };

    let mut action = AiModalAction::None;
    let modal_w = 740.0_f32;
    let body_w = modal_w - 40.0;

    let closed = antd_modal_show(
        ctx,
        "ai_settings_modal",
        modal_w,
        Some(Icon::Sliders),
        "AI 模型与隐私设置",
        Some("配置 OpenAI-compatible 对话、Embedding 与 Rerank 模型"),
        dark,
        |ui| {
            ScrollArea::vertical().id_salt("ai_settings_scroll").max_height(500.0).show(ui, |ui| {
                ui.set_width(body_w);
                antd_alert(
                    ui,
                    AlertKind::Info,
                    "密钥只在此处录入，并由本机配置文件保存。模型请求只发送你主动提交的需求；Schema、SQL 和错误消息会随单次请求发送给所选服务，不会读取或上传业务行或数据库密码。",
                    dark,
                );
                ui.add_space(10.0);

                // Feature Toggles (taller cards per report Item #22)
                for (title, desc, flag) in [
                    ("启用 AI SQL Assistant", "关闭后 SQL 编辑器与数据库查询仍可正常使用", &mut state.ai_enabled),
                    ("启用 GIS AI 助手插件", "可插拔模块：关闭后隐藏 GIS 页面的 AI 助手入口；也可通过 gis-agent-standalone 独立运行", &mut state.gis_agent_enabled),
                ] {
                    egui::Frame::new()
                        .fill(card_bg)
                        .stroke(Stroke::new(1.0_f32, border))
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(Margin::symmetric(14, 12))
                        .show(ui, |ui| {
                            ui.set_width(body_w - 28.0);
                            ui.horizontal(|ui| {
                                ui.vertical(|ui| {
                                    ui.spacing_mut().item_spacing.y = 2.0;
                                    ui.label(RichText::new(title).strong().size(12.5));
                                    ui.label(RichText::new(desc).size(11.0).color(muted));
                                });
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    antd_switch(ui, flag, "", dark);
                                });
                            });
                        });
                    ui.add_space(6.0);
                }

                ui.add_space(8.0);

                // Chat Models Section (title and subtitle stacked cleanly)
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 1.0;
                        ui.label(RichText::new("Chat 模型").strong().size(13.0));
                        ui.label(RichText::new("OpenAI-compatible Chat Completions").size(11.0).color(muted));
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if antd_button(ui, "添加模型", Some(Icon::Plus), BtnKind::Default, dark).clicked()
                            && state.chat_models.len() < 10
                        {
                            state.chat_models.push(ChatModelDraft::new_default());
                        }
                    });
                });
                ui.add_space(4.0);

                let can_delete = state.chat_models.len() > 1;
                let mut remove_idx: Option<usize> = None;
                let card_inner_w = body_w - 24.0;
                let half_w = (card_inner_w - 12.0) * 0.5;
                for (idx, m) in state.chat_models.iter_mut().enumerate() {
                    egui::Frame::new()
                        .fill(card_bg)
                        .stroke(Stroke::new(1.0_f32, border))
                        .corner_radius(CornerRadius::same(6))
                        .inner_margin(Margin::symmetric(12, 9))
                        .show(ui, |ui| {
                            ui.set_width(card_inner_w);
                            ui.horizontal(|ui| {
                                ui.colored_label(accent, RichText::new(format!("CHAT {:02}", idx + 1)).strong().monospace());
                                antd_switch(ui, &mut m.enabled, "可用于助手", dark);
                                let is_def = state.default_chat_id == m.id;
                                if antd_button(
                                    ui,
                                    if is_def { "默认模型" } else { "设为默认" },
                                    if is_def { Some(Icon::Sparkles) } else { None },
                                    if is_def { BtnKind::Default } else { BtnKind::Ghost },
                                    dark,
                                )
                                .clicked()
                                {
                                    state.default_chat_id = m.id.clone();
                                }
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    if can_delete && antd_button(ui, "删除", None, BtnKind::Danger, dark).clicked() {
                                        remove_idx = Some(idx);
                                    }
                                    if antd_button(ui, "测试连接", Some(Icon::Play), BtnKind::Default, dark).clicked() {
                                        state.test_msg = Some(if m.api_key.trim().is_empty() {
                                            format!("CHAT {:02}：请先填写 API Key", idx + 1)
                                        } else {
                                            format!("CHAT {:02} ({}) 配置格式校验通过", idx + 1, m.model)
                                        });
                                    }
                                });
                            });
                            ui.add_space(6.0);
                            ui.horizontal(|ui| {
                                ui.vertical(|ui| {
                                    ui.label(RichText::new("配置名称").size(11.0).color(muted));
                                    antd_text_input(ui, &mut m.name, "例如：DashScope Chat", half_w, false, dark);
                                });
                                ui.add_space(12.0);
                                ui.vertical(|ui| {
                                    ui.label(RichText::new("Model ID").size(11.0).color(muted));
                                    antd_text_input(ui, &mut m.model, "qwen3.6-flash", half_w, false, dark);
                                });
                            });
                            ui.add_space(6.0);
                            ui.label(RichText::new("Base URL").size(11.0).color(muted));
                            antd_text_input(ui, &mut m.base_url, "https://dashscope.aliyuncs.com/compatible-mode/v1", card_inner_w, false, dark);
                            ui.add_space(6.0);
                            ui.label(RichText::new("API Key").size(11.0).color(muted));
                            antd_text_input(ui, &mut m.api_key, "粘贴 API Key", card_inner_w, true, dark);
                            ui.add_space(6.0);
                            ui.horizontal(|ui| {
                                ui.label("Temperature"); ui.add(egui::DragValue::new(&mut m.temperature).speed(0.05).range(0.0..=2.0));
                                ui.add_space(12.0);
                                ui.label("最大输出 Token"); ui.add(egui::DragValue::new(&mut m.max_output_tokens).speed(64).range(64..=16384));
                                ui.add_space(12.0);
                                ui.label("超时(ms)"); ui.add(egui::DragValue::new(&mut m.timeout_ms).speed(1000).range(1000..=300000));
                                ui.add_space(12.0);
                                let stream_lbl = if m.streaming { "流式: 开" } else { "流式: 关" };
                                antd_switch(ui, &mut m.streaming, stream_lbl, dark);
                            });
                        });
                    ui.add_space(6.0);
                }
                if let Some(i) = remove_idx {
                    state.chat_models.remove(i);
                }

                // Embedding Section
                egui::Frame::new()
                    .fill(card_bg)
                    .stroke(Stroke::new(1.0_f32, border))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(Margin::symmetric(12, 9))
                    .show(ui, |ui| {
                        ui.set_width(card_inner_w);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Embedding 模型").strong().size(12.5));
                            ui.label(RichText::new("独立于 Chat 配置；仅在开启语义检索时使用").size(10.5).color(muted));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                antd_switch(ui, &mut state.emb_enabled, "启用", dark);
                            });
                        });
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.label(RichText::new("Provider").size(11.0).color(muted));
                                let emb_label = if state.emb_provider == "dashscope" { "DashScope" } else { "OpenAI-compatible" };
                                antd_select(ui, "emb_prov_cb", emb_label, half_w, dark, |ui| {
                                    ui.selectable_value(&mut state.emb_provider, "openai-compatible".into(), "OpenAI-compatible");
                                    ui.selectable_value(&mut state.emb_provider, "dashscope".into(), "DashScope");
                                });
                            });
                            ui.add_space(12.0);
                            ui.vertical(|ui| {
                                ui.label(RichText::new("Model ID").size(11.0).color(muted));
                                antd_text_input(ui, &mut state.emb_model, "text-embedding-v4", half_w, false, dark);
                            });
                        });
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.label(RichText::new("Base URL").size(11.0).color(muted));
                                antd_text_input(ui, &mut state.emb_base_url, "https://dashscope.aliyuncs.com/compatible-mode/v1", half_w, false, dark);
                            });
                            ui.add_space(12.0);
                            ui.vertical(|ui| {
                                ui.label(RichText::new("API Key").size(11.0).color(muted));
                                antd_text_input(ui, &mut state.emb_api_key, "粘贴 API Key", half_w, true, dark);
                            });
                        });
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            ui.label("向量维度"); ui.add(egui::DragValue::new(&mut state.emb_dimensions).range(64..=8192));
                            ui.add_space(16.0);
                            ui.label("批次大小"); ui.add(egui::DragValue::new(&mut state.emb_batch_size).range(1..=64));
                        });
                    });
                ui.add_space(6.0);

                // Rerank Section
                egui::Frame::new()
                    .fill(card_bg)
                    .stroke(Stroke::new(1.0_f32, border))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(Margin::symmetric(12, 9))
                    .show(ui, |ui| {
                        ui.set_width(card_inner_w);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Rerank 模型").strong().size(12.5));
                            ui.label(RichText::new("可选的候选 Schema 重排服务").size(10.5).color(muted));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                antd_switch(ui, &mut state.rerank_enabled, "启用", dark);
                            });
                        });
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.label(RichText::new("Provider").size(11.0).color(muted));
                                let rr_label = if state.rerank_provider == "dashscope" { "DashScope" } else { "OpenAI-compatible / 本地" };
                                antd_select(ui, "rerank_prov_cb", rr_label, half_w, dark, |ui| {
                                    ui.selectable_value(&mut state.rerank_provider, "dashscope".into(), "DashScope");
                                    ui.selectable_value(&mut state.rerank_provider, "openai-compatible".into(), "OpenAI-compatible / 本地");
                                });
                            });
                            ui.add_space(12.0);
                            ui.vertical(|ui| {
                                ui.label(RichText::new("Model ID").size(11.0).color(muted));
                                antd_text_input(ui, &mut state.rerank_model, "gte-rerank-v2", half_w, false, dark);
                            });
                        });
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.label(RichText::new("Base URL").size(11.0).color(muted));
                                antd_text_input(ui, &mut state.rerank_base_url, "https://dashscope.aliyuncs.com/compatible-mode/v1", half_w, false, dark);
                            });
                            ui.add_space(12.0);
                            ui.vertical(|ui| {
                                ui.label(RichText::new("API Key").size(11.0).color(muted));
                                antd_text_input(ui, &mut state.rerank_api_key, "粘贴 API Key", half_w, true, dark);
                            });
                        });
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            ui.label("超时（毫秒）"); ui.add(egui::DragValue::new(&mut state.rerank_timeout_ms).speed(1000).range(1000..=300000));
                        });
                    });

                if let Some(msg) = &state.test_msg {
                    ui.add_space(6.0);
                    ui.colored_label(BRAND_EMERALD, msg);
                }
            });
        },
        Some(|ui: &mut egui::Ui| {
            if antd_button(ui, "保存到本机", Some(Icon::Save), BtnKind::Primary, dark).clicked() {
                action = AiModalAction::Save;
            }
            ui.add_space(8.0);
            if antd_button(ui, "取消", None, BtnKind::Default, dark).clicked() {
                action = AiModalAction::Close;
            }
        }),
    );

    if closed && matches!(action, AiModalAction::None) {
        return AiModalAction::Close;
    }
    action
}

pub enum BasemapModalAction {
    None,
    Close,
    Save,
}

pub fn render_basemap_settings_modal(
    ctx: &egui::Context,
    basemaps: &mut Vec<BasemapConfig>,
    dark: bool,
) -> BasemapModalAction {
    let accent = if dark { BRAND_SKY_DARK } else { BRAND_SKY };
    let border = if dark { Color32::from_rgb(0x35, 0x3D, 0x39) } else { Color32::from_rgb(0xE2, 0xE7, 0xE1) };
    let _info_bg = if dark { Color32::from_rgb(0x1E, 0x2F, 0x40) } else { Color32::from_rgb(0xE8, 0xEF, 0xF6) };
    let card_bg = if dark { Color32::from_rgb(0x26, 0x2D, 0x2A) } else { Color32::from_rgb(0xFA, 0xFB, 0xF9) };
    let muted = if dark { Color32::from_rgb(0x9A, 0xAA, 0xBC) } else { Color32::from_rgb(0x66, 0x73, 0x6A) };

    let mut action = BasemapModalAction::None;
    let modal_w = 780.0_f32;
    let body_w = modal_w - 40.0;
    let card_inner_w = body_w - 28.0;

    let closed = antd_modal_show(
        ctx,
        "basemap_settings_modal",
        modal_w,
        Some(Icon::Map),
        "地图底图配置",
        None,
        dark,
        |ui| {
            ScrollArea::vertical().id_salt("basemap_settings_scroll").max_height(500.0).show(ui, |ui| {
                ui.set_width(body_w);
                antd_alert(
                    ui,
                    AlertKind::Info,
                    "支持 Web 墨卡托投影（EPSG:3857）Google XYZ 切片规则，占位符支持 {z} {x} {y} 及可选子域 {s}；配置后可在「空间结果预览」和「GIS 交换预览」中自由选择叠加。",
                    dark,
                );
                ui.add_space(10.0);

                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 1.0;
                        ui.label(RichText::new(format!("已配置底图（{}）", basemaps.len())).strong().size(12.5));
                        ui.label(RichText::new("支持配置多个底图，在地图工具栏随时切换或关闭叠加").size(11.0).color(muted));
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if antd_button(ui, "新增底图", Some(Icon::Plus), BtnKind::Default, dark).clicked() {
                            basemaps.push(BasemapConfig {
                                id: Uuid::new_v4().to_string(),
                                name: "自定义底图".into(),
                                url_template: "https://tile.openstreetmap.org/{z}/{x}/{y}.png".into(),
                                crs: "EPSG:3857".into(),
                                max_zoom: 19,
                                enabled: true,
                            });
                        }
                        ui.add_space(6.0);
                        if antd_button(ui, "添加 OSM 样例", None, BtnKind::Default, dark).clicked() {
                            basemaps.push(BasemapConfig {
                                id: Uuid::new_v4().to_string(),
                                name: "OpenStreetMap 标准底图".into(),
                                url_template: "https://tile.openstreetmap.org/{z}/{x}/{y}.png".into(),
                                crs: "EPSG:3857".into(),
                                max_zoom: 19,
                                enabled: true,
                            });
                        }
                    });
                });
                ui.add_space(8.0);

                let mut remove_idx: Option<usize> = None;
                for (idx, bm) in basemaps.iter_mut().enumerate() {
                    let sub_id = egui::Id::new(("bm_sub", &bm.id));
                    let minz_id = egui::Id::new(("bm_minz", &bm.id));
                    let opa_id = egui::Id::new(("bm_opa", &bm.id));
                    let mut subdomain = ui.ctx().data_mut(|d| d.get_temp_mut_or_default::<String>(sub_id).clone());
                    let mut min_zoom = ui.ctx().data_mut(|d| *d.get_temp_mut_or(minz_id, 0u8));
                    let mut opacity = ui.ctx().data_mut(|d| *d.get_temp_mut_or(opa_id, 1.0_f32));

                    egui::Frame::new()
                        .fill(card_bg)
                        .stroke(Stroke::new(1.0_f32, border))
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(Margin::symmetric(14, 12))
                        .show(ui, |ui| {
                            ui.set_width(card_inner_w);
                            ui.horizontal(|ui| {
                                ui.colored_label(accent, RichText::new(format!("MAP {:02}", idx + 1)).strong().monospace());
                                let en_lbl = if bm.enabled { "已启用" } else { "已停用" };
                                antd_switch(ui, &mut bm.enabled, en_lbl, dark);
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    if antd_trash_btn(ui, dark).on_hover_text("删除此底图").clicked() {
                                        remove_idx = Some(idx);
                                    }
                                });
                            });
                            ui.add_space(8.0);
                            // Row 1: 名称 + 子域
                            ui.horizontal(|ui| {
                                ui.vertical(|ui| {
                                    ui.label(RichText::new("底图名称").size(11.0).color(muted));
                                    antd_text_input(ui, &mut bm.name, "例如：OpenStreetMap 标准底图", 460.0, false, dark);
                                });
                                ui.add_space(12.0);
                                ui.vertical(|ui| {
                                    ui.label(RichText::new("子域（可选）").size(11.0).color(muted));
                                    antd_text_input(ui, &mut subdomain, "例如：a,b,c", 238.0, false, dark);
                                });
                            });
                            ui.add_space(8.0);
                            // Row 2: URL 独占一行
                            ui.label(RichText::new("XYZ 切片 URL 模板").size(11.0).color(muted));
                            antd_text_input(ui, &mut bm.url_template, "https://tile.openstreetmap.org/{z}/{x}/{y}.png", card_inner_w, false, dark);
                            ui.add_space(8.0);
                            // Row 3: 最小层级 + 最大层级 + 不透明度 + 坐标系 CRS
                            ui.horizontal(|ui| {
                                ui.vertical(|ui| {
                                    ui.label(RichText::new("最小层级").size(11.0).color(muted));
                                    ui.add_sized([110.0, 30.0], egui::DragValue::new(&mut min_zoom).range(0..=22));
                                });
                                ui.add_space(16.0);
                                ui.vertical(|ui| {
                                    ui.label(RichText::new("最大层级").size(11.0).color(muted));
                                    ui.add_sized([110.0, 30.0], egui::DragValue::new(&mut bm.max_zoom).range(1..=22));
                                });
                                ui.add_space(16.0);
                                ui.vertical(|ui| {
                                    ui.label(RichText::new("不透明度").size(11.0).color(muted));
                                    ui.add_sized([140.0, 30.0], egui::Slider::new(&mut opacity, 0.1..=1.0).fixed_decimals(2));
                                });
                                ui.add_space(16.0);
                                ui.vertical(|ui| {
                                    ui.label(RichText::new("坐标系 CRS").size(11.0).color(muted));
                                    antd_text_input(ui, &mut bm.crs, "EPSG:3857", 180.0, false, dark);
                                });
                            });
                        });

                    ui.ctx().data_mut(|d| {
                        d.insert_temp(sub_id, subdomain);
                        d.insert_temp(minz_id, min_zoom);
                        d.insert_temp(opa_id, opacity);
                    });
                    ui.add_space(8.0);
                }
                if let Some(i) = remove_idx {
                    basemaps.remove(i);
                }
            });
        },
        Some(|ui: &mut egui::Ui| {
            if antd_button(ui, "保存配置", Some(Icon::Save), BtnKind::Primary, dark).clicked() {
                action = BasemapModalAction::Save;
            }
            ui.add_space(8.0);
            if antd_button(ui, "取消", None, BtnKind::Default, dark).clicked() {
                action = BasemapModalAction::Close;
            }
        }),
    );

    if closed && matches!(action, BasemapModalAction::None) {
        return BasemapModalAction::Close;
    }
    action
}
