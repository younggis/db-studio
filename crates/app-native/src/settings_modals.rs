//! 1:1 native egui replicas of `AiSettingsModal.tsx` and `BasemapSettingsModal.tsx`.

use egui::{Color32, CornerRadius, Margin, RichText, ScrollArea, Stroke};
use storage_core::{AiModelSettings, BasemapConfig, ChatModelConfig};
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

    pub fn from_config(c: &ChatModelConfig) -> Self {
        Self {
            id: if c.id.is_empty() { Uuid::new_v4().to_string() } else { c.id.clone() },
            name: if c.name.is_empty() { "Chat 模型".into() } else { c.name.clone() },
            base_url: c.base_url.clone(),
            model: c.model.clone(),
            api_key: c.api_key.clone(),
            temperature: c.temperature,
            max_output_tokens: c.max_output_tokens,
            timeout_ms: c.timeout_ms,
            streaming: c.streaming,
            enabled: c.enabled,
        }
    }

    pub fn to_config(&self) -> ChatModelConfig {
        ChatModelConfig {
            id: self.id.clone(),
            name: self.name.clone(),
            base_url: self.base_url.clone(),
            model: self.model.clone(),
            api_key: self.api_key.clone(),
            temperature: self.temperature,
            max_output_tokens: self.max_output_tokens,
            timeout_ms: self.timeout_ms,
            streaming: self.streaming,
            enabled: self.enabled,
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
            enabled: true,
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
    pub emb_timeout_ms: u64,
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
        let chat_models: Vec<ChatModelDraft> = if s.chat_models.is_empty() {
            vec![ChatModelDraft::from_settings(s)]
        } else {
            s.chat_models.iter().map(ChatModelDraft::from_config).collect()
        };
        let default_chat_id = s
            .default_chat_id
            .clone()
            .filter(|id| chat_models.iter().any(|m| &m.id == id))
            .or_else(|| chat_models.first().map(|m| m.id.clone()))
            .unwrap_or_default();
        Self {
            ai_enabled: !s.api_key.is_empty() || !chat_models.is_empty(),
            gis_agent_enabled: true,
            chat_models,
            default_chat_id,
            emb_enabled: s.emb_enabled,
            emb_provider: if s.emb_provider.is_empty() { "openai-compatible".into() } else { s.emb_provider.clone() },
            emb_model: if s.emb_model.is_empty() { "text-embedding-v4".into() } else { s.emb_model.clone() },
            emb_base_url: if s.emb_base_url.is_empty() { "https://dashscope.aliyuncs.com/compatible-mode/v1".into() } else { s.emb_base_url.clone() },
            emb_api_key: s.emb_api_key.clone(),
            emb_dimensions: if s.emb_dimensions == 0 { 1024 } else { s.emb_dimensions },
            emb_batch_size: if s.emb_batch_size == 0 { 10 } else { s.emb_batch_size },
            emb_timeout_ms: if s.emb_timeout_ms == 0 { 60_000 } else { s.emb_timeout_ms },
            rerank_enabled: s.rerank_enabled,
            rerank_provider: if s.rerank_provider.is_empty() { "dashscope".into() } else { s.rerank_provider.clone() },
            rerank_model: if s.rerank_model.is_empty() { "gte-rerank-v2".into() } else { s.rerank_model.clone() },
            rerank_base_url: if s.rerank_base_url.is_empty() { "https://dashscope.aliyuncs.com/compatible-mode/v1".into() } else { s.rerank_base_url.clone() },
            rerank_api_key: s.rerank_api_key.clone(),
            rerank_timeout_ms: if s.rerank_timeout_ms == 0 { 60_000 } else { s.rerank_timeout_ms },
            test_msg: None,
        }
    }

    pub fn to_primary_settings(&self) -> AiModelSettings {
        let chosen = self
            .chat_models
            .iter()
            .find(|m| m.id == self.default_chat_id)
            .or_else(|| self.chat_models.first());
        let mut out = AiModelSettings::default();
        if let Some(m) = chosen {
            out.base_url = m.base_url.clone();
            out.api_key = m.api_key.clone();
            out.model = m.model.clone();
            out.temperature = m.temperature;
            out.max_output_tokens = m.max_output_tokens;
            out.timeout_ms = m.timeout_ms;
            out.default_chat_id = Some(m.id.clone());
        }
        out.chat_models = self.chat_models.iter().map(ChatModelDraft::to_config).collect();
        out.emb_enabled = self.emb_enabled;
        out.emb_provider = self.emb_provider.clone();
        out.emb_model = self.emb_model.clone();
        out.emb_base_url = self.emb_base_url.clone();
        out.emb_api_key = self.emb_api_key.clone();
        out.emb_dimensions = self.emb_dimensions;
        out.emb_batch_size = self.emb_batch_size;
        out.emb_timeout_ms = self.emb_timeout_ms;
        out.rerank_enabled = self.rerank_enabled;
        out.rerank_provider = self.rerank_provider.clone();
        out.rerank_model = self.rerank_model.clone();
        out.rerank_base_url = self.rerank_base_url.clone();
        out.rerank_api_key = self.rerank_api_key.clone();
        out.rerank_timeout_ms = self.rerank_timeout_ms;
        out
    }
}

fn antd_text_input(ui: &mut egui::Ui, value: &mut String, hint: &str, width: f32, password: bool, dark: bool) {
    let _ = antd_input(ui, value, hint, width, password, dark);
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AiTestTarget {
    Chat(String),
    Embedding,
    Rerank,
    All,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AiModalAction {
    None,
    Close,
    Save,
    Test(AiTestTarget),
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

    let action = std::cell::RefCell::new(AiModalAction::None);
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
                                let en_lbl = if m.enabled { "已启用" } else { "已停用（点击启用）" };
                                antd_switch(ui, &mut m.enabled, en_lbl, dark);
                                let is_def = state.default_chat_id == m.id;
                                if is_def {
                                    if antd_button(ui, "默认模型", Some(Icon::Sparkles), BtnKind::Default, dark).clicked() && !m.enabled {
                                        m.enabled = true;
                                    }
                                } else if m.enabled
                                    && antd_button(ui, "设为默认", None, BtnKind::Ghost, dark).clicked()
                                {
                                    state.default_chat_id = m.id.clone();
                                } else if !m.enabled {
                                    ui.label(RichText::new("启用后可选为默认").size(10.5).color(muted));
                                }
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    if can_delete && antd_button(ui, "删除", None, BtnKind::Danger, dark).clicked() {
                                        remove_idx = Some(idx);
                                    }
                                    if antd_button(ui, "测试连接", Some(Icon::Play), BtnKind::Default, dark).clicked() {
                                        state.test_msg = Some(format!("正在测试 CHAT {:02}（{}）…", idx + 1, m.model));
                                        *action.borrow_mut() = AiModalAction::Test(AiTestTarget::Chat(m.id.clone()));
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
                    let removed = state.chat_models.remove(i);
                    if state.default_chat_id == removed.id {
                        state.default_chat_id = state
                            .chat_models
                            .iter()
                            .find(|m| m.enabled)
                            .or_else(|| state.chat_models.first())
                            .map(|m| m.id.clone())
                            .unwrap_or_default();
                    }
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
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if antd_button(ui, "测试 Embedding", Some(Icon::Play), BtnKind::Default, dark).clicked() {
                                    state.test_msg = Some(format!("正在测试 Embedding（{}）…", state.emb_model));
                                    *action.borrow_mut() = AiModalAction::Test(AiTestTarget::Embedding);
                                }
                            });
                        });
                        ui.label(RichText::new("独立配置可单独测试；开启后用于语义检索向量生成").size(10.5).color(muted));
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
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if antd_button(ui, "测试 Rerank", Some(Icon::Play), BtnKind::Default, dark).clicked() {
                                    state.test_msg = Some(format!("正在测试 Rerank（{}）…", state.rerank_model));
                                    *action.borrow_mut() = AiModalAction::Test(AiTestTarget::Rerank);
                                }
                            });
                        });
                    });

            });
            if let Some(msg) = &state.test_msg {
                ui.add_space(6.0);
                ui.colored_label(BRAND_EMERALD, msg);
            }
        },
        Some(|ui: &mut egui::Ui| {
            if antd_button(ui, "保存到本机", Some(Icon::Save), BtnKind::Primary, dark).clicked() {
                *action.borrow_mut() = AiModalAction::Save;
            }
            ui.add_space(8.0);
            if antd_button(ui, "测试全部模型", Some(Icon::Play), BtnKind::Default, dark).clicked() {
                *action.borrow_mut() = AiModalAction::Test(AiTestTarget::All);
            }
            ui.add_space(8.0);
            if antd_button(ui, "取消", None, BtnKind::Default, dark).clicked() {
                *action.borrow_mut() = AiModalAction::Close;
            }
        }),
    );

    if closed && matches!(&*action.borrow(), AiModalAction::None) {
        return AiModalAction::Close;
    }
    action.into_inner()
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
                let err_id = egui::Id::new("basemap_validation_error");
                if let Some(verr) = ctx.data(|d| d.get_temp::<String>(err_id)).filter(|e| !e.is_empty()) {
                    antd_alert(ui, AlertKind::Danger, &verr, dark);
                }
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
                                min_zoom: 0,
                                max_zoom: 19,
                                opacity: 1.0,
                                subdomains: String::new(),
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
                                min_zoom: 0,
                                max_zoom: 19,
                                opacity: 1.0,
                                subdomains: String::new(),
                                enabled: true,
                            });
                        }
                    });
                });
                ui.add_space(8.0);

                let mut remove_idx: Option<usize> = None;
                for (idx, bm) in basemaps.iter_mut().enumerate() {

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
                                    antd_text_input(ui, &mut bm.subdomains, "例如：a,b,c", 238.0, false, dark);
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
                                    ui.add_sized([110.0, 30.0], egui::DragValue::new(&mut bm.min_zoom).range(0..=22));
                                });
                                ui.add_space(16.0);
                                ui.vertical(|ui| {
                                    ui.label(RichText::new("最大层级").size(11.0).color(muted));
                                    ui.add_sized([110.0, 30.0], egui::DragValue::new(&mut bm.max_zoom).range(1..=22));
                                });
                                ui.add_space(16.0);
                                ui.vertical(|ui| {
                                    ui.label(RichText::new("不透明度").size(11.0).color(muted));
                                    ui.add_sized([140.0, 30.0], egui::Slider::new(&mut bm.opacity, 0.1..=1.0).fixed_decimals(2));
                                });
                                ui.add_space(16.0);
                                ui.vertical(|ui| {
                                    ui.label(RichText::new("坐标系 CRS").size(11.0).color(muted));
                                    antd_text_input(ui, &mut bm.crs, "EPSG:3857", 180.0, false, dark);
                                });
                            });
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

    if matches!(action, BasemapModalAction::Save) {
        if let Some(err) = validate_basemap_configs(basemaps) {
            let err_id = egui::Id::new("basemap_validation_error");
            ctx.data_mut(|d| d.insert_temp(err_id, err));
            return BasemapModalAction::None;
        }
    }
    if closed && matches!(action, BasemapModalAction::None) {
        return BasemapModalAction::Close;
    }
    action
}

fn validate_basemap_configs(basemaps: &[BasemapConfig]) -> Option<String> {
    for (i, bm) in basemaps.iter().enumerate() {
        if bm.name.trim().is_empty() {
            return Some(format!("第 {} 个底图请填写名称", i + 1));
        }
        let u = bm.url_template.trim();
        if !(u.starts_with("http://") || u.starts_with("https://")) {
            return Some(format!("底图「{}」URL 模板必须以 http:// 或 https:// 开头", bm.name));
        }
        for ph in ["{z}", "{x}", "{y}"] {
            if !u.contains(ph) {
                return Some(format!("底图「{}」URL 模板缺少占位符 {ph}", bm.name));
            }
        }
        if bm.min_zoom > bm.max_zoom {
            return Some(format!("底图「{}」最小层级不能大于最大层级", bm.name));
        }
        if !(0.1..=1.0).contains(&bm.opacity) {
            return Some(format!("底图「{}」不透明度必须在 0.1–1.0 之间", bm.name));
        }
    }
    None
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ai_modal_state_roundtrips_chat_embedding_and_rerank_fields() {
        let settings = AiModelSettings {
            base_url: "https://example.test/v1".into(),
            model: "chat-a".into(),
            api_key: "k-chat-a".into(),
            temperature: 0.3,
            max_output_tokens: 1024,
            timeout_ms: 15_000,
            chat_models: vec![
                ChatModelConfig {
                    id: "chat-1".into(),
                    name: "Chat A".into(),
                    base_url: "https://example.test/v1".into(),
                    model: "chat-a".into(),
                    api_key: "k-chat-a".into(),
                    temperature: 0.3,
                    max_output_tokens: 1024,
                    timeout_ms: 15_000,
                    streaming: true,
                    enabled: true,
                },
                ChatModelConfig {
                    id: "chat-2".into(),
                    name: "Chat B".into(),
                    base_url: "https://example.test/v1".into(),
                    model: "chat-b".into(),
                    api_key: "k-chat-b".into(),
                    temperature: 0.7,
                    max_output_tokens: 4096,
                    timeout_ms: 30_000,
                    streaming: false,
                    enabled: false,
                },
            ],
            default_chat_id: Some("chat-2".into()),
            emb_enabled: true,
            emb_provider: "dashscope".into(),
            emb_model: "text-embedding-v4".into(),
            emb_base_url: "https://dashscope.aliyuncs.com/compatible-mode/v1".into(),
            emb_api_key: "k-emb".into(),
            emb_dimensions: 768,
            emb_batch_size: 5,
            emb_timeout_ms: 20_000,
            rerank_enabled: true,
            rerank_provider: "dashscope".into(),
            rerank_model: "gte-rerank-v2".into(),
            rerank_base_url: "https://dashscope.aliyuncs.com/compatible-mode/v1".into(),
            rerank_api_key: "k-rerank".into(),
            rerank_timeout_ms: 45_000,
        };
        let state = AiModalState::from_settings(&settings);
        assert_eq!(state.chat_models.len(), 2);
        assert_eq!(state.default_chat_id, "chat-2");
        assert_eq!(
            state.chat_models.iter().find(|m| m.id == "chat-2").unwrap().model,
            "chat-b"
        );
        assert_eq!(state.emb_dimensions, 768);
        assert_eq!(state.emb_batch_size, 5);
        assert_eq!(state.emb_timeout_ms, 20_000);
        assert_eq!(state.rerank_timeout_ms, 45_000);

        let back = state.to_primary_settings();
        // Legacy top-level fields are promoted from the selected default chat model.
        assert_eq!(back.model, "chat-b");
        assert_eq!(back.api_key, "k-chat-b");
        assert_eq!(back.max_output_tokens, 4096);
        assert_eq!(back.default_chat_id.as_deref(), Some("chat-2"));
        assert_eq!(back.chat_models.len(), 2);
        assert_eq!(back.emb_enabled, true);
        assert_eq!(back.emb_provider, "dashscope");
        assert_eq!(back.emb_api_key, "k-emb");
        assert_eq!(back.emb_dimensions, 768);
        assert_eq!(back.emb_timeout_ms, 20_000);
        assert_eq!(back.rerank_provider, "dashscope");
        assert_eq!(back.rerank_api_key, "k-rerank");
        assert_eq!(back.rerank_timeout_ms, 45_000);
    }

    #[test]
    fn legacy_ai_settings_without_group_fields_builds_single_chat_model() {
        let legacy = AiModelSettings {
            base_url: "https://dashscope.aliyuncs.com/compatible-mode/v1".into(),
            model: "qwen3.8-flash".into(),
            api_key: "legacy-key".into(),
            ..Default::default()
        };
        let state = AiModalState::from_settings(&legacy);
        assert_eq!(state.chat_models.len(), 1);
        assert_eq!(state.chat_models[0].api_key, "legacy-key");
        assert_eq!(state.chat_models[0].model, "qwen3.8-flash");
        let back = state.to_primary_settings();
        assert_eq!(back.api_key, "legacy-key");
        assert_eq!(back.chat_models.len(), 1);
        assert_eq!(back.emb_provider, "openai-compatible");
        assert_eq!(back.rerank_provider, "dashscope");
    }

    #[test]
    fn basemap_validation_checks_url_placeholders_zoom_and_opacity() {
        let valid = BasemapConfig {
            id: "x".into(),
            name: "测试底图".into(),
            url_template: "https://{s}.tiles.example.com/{z}/{x}/{y}.png".into(),
            crs: "EPSG:3857".into(),
            min_zoom: 2,
            max_zoom: 18,
            opacity: 0.65,
            subdomains: "a,b,c".into(),
            enabled: true,
        };
        assert!(validate_basemap_configs(&[valid.clone()]).is_none());

        let mut bad_url = valid.clone();
        bad_url.url_template = "ftp://tiles/{z}/{x}/{y}.png".into();
        assert!(validate_basemap_configs(&[bad_url]).unwrap().contains("http"));

        let mut missing_ph = valid.clone();
        missing_ph.url_template = "https://tiles.example.com/{z}/{x}.png".into();
        assert!(validate_basemap_configs(&[missing_ph]).unwrap().contains("{y}"));

        let mut bad_zoom = valid.clone();
        bad_zoom.min_zoom = 19;
        bad_zoom.max_zoom = 10;
        assert!(validate_basemap_configs(&[bad_zoom]).unwrap().contains("层级"));

        let mut bad_opacity = valid.clone();
        bad_opacity.opacity = 0.01;
        assert!(validate_basemap_configs(&[bad_opacity]).unwrap().contains("不透明度"));

        let mut empty_name = valid;
        empty_name.name = "  ".into();
        assert!(validate_basemap_configs(&[empty_name]).is_some());
    }
}
