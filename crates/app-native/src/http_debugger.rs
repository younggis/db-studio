//! Pure-Rust native HTTP API Debugger pane (matches web `HttpDebuggerPane.tsx` 1:1).

use egui::{Color32, CornerRadius, FontId, Margin, RichText, ScrollArea, Stroke, Ui, Vec2};
use netdiag::{
    send_request, AuthIR, BodyIR, HttpCollection, HttpEnvVar, HttpEnvironmentFile, HttpFolder,
    HttpWorkspaceStore, KeyValueItem, RequestIR, ResponseSnapshot, StoredHttpRequest,
};
use tokio::sync::mpsc;
use uuid::Uuid;

use crate::antd_ui::{
    antd_button_sized, antd_checkbox, antd_input_sized, antd_underline_tabs, AntPalette, BtnKind,
};
use crate::theme::{BRAND_DANGER, BRAND_EMERALD, BRAND_WARN};

const METHODS: &[&str] = &["GET", "POST", "PUT", "DELETE", "PATCH", "HEAD", "OPTIONS"];

pub enum HttpDebugEvent {
    ResponseDone(ResponseSnapshot),
}

pub struct HttpDebuggerState {
    rt: tokio::runtime::Handle,
    store: Option<HttpWorkspaceStore>,
    tx: mpsc::UnboundedSender<HttpDebugEvent>,
    rx: mpsc::UnboundedReceiver<HttpDebugEvent>,

    req: RequestIR,
    timeout_str: String,
    sending: bool,
    response: Option<ResponseSnapshot>,
    req_tab: usize,
    resp_tab: usize,
    body_mode: usize, // 0=None, 1=Json, 2=Raw, 3=Form, 4=Binary
    auth_mode: usize, // 0=None, 1=Bearer, 2=Basic, 3=ApiKey
    body_json: String,
    body_raw: String,
    body_form: Vec<KeyValueItem>,
    body_binary_path: String,
    auth_token: String,
    auth_user: String,
    auth_pass: String,
    auth_api_key: String,
    auth_api_val: String,
    auth_api_in_query: bool,

    collection: HttpCollection,
    active_folder_id: String,
    new_folder_name: String,
    baseline: Option<ResponseSnapshot>,
    envs: HttpEnvironmentFile,
    history: Vec<ResponseSnapshot>,
    status_msg: String,
}

impl HttpDebuggerState {
    pub fn new(rt: tokio::runtime::Handle) -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        let store = HttpWorkspaceStore::open(HttpWorkspaceStore::default_dir()).ok();
        let (collection, envs, history) = if let Some(s) = &store {
            let snap = s.load_snapshot();
            (snap.collection, snap.environments, snap.history)
        } else {
            (
                HttpCollection::default(),
                HttpEnvironmentFile::default(),
                Vec::new(),
            )
        };
        let req = RequestIR::default();
        Self {
            rt,
            store,
            tx,
            rx,
            timeout_str: req.options.timeout_ms.to_string(),
            req,
            sending: false,
            response: None,
            req_tab: 0,
            resp_tab: 0,
            body_mode: 0,
            auth_mode: 0,
            body_json: "{\n  \n}".into(),
            body_raw: String::new(),
            body_form: Vec::new(),
            body_binary_path: String::new(),
            auth_token: String::new(),
            auth_user: String::new(),
            auth_pass: String::new(),
            auth_api_key: "X-API-Key".into(),
            auth_api_val: String::new(),
            auth_api_in_query: false,
            collection,
            active_folder_id: String::new(),
            new_folder_name: String::new(),
            baseline: None,
            envs,
            history,
            status_msg: String::new(),
        }
    }

    fn poll(&mut self) {
        while let Ok(ev) = self.rx.try_recv() {
            match ev {
                HttpDebugEvent::ResponseDone(snap) => {
                    self.sending = false;
                    if let Some(s) = &self.store {
                        if let Ok(hist) = s.append_history(snap.clone()) {
                            self.history = hist;
                        }
                    } else {
                        self.history.insert(0, snap.clone());
                        if self.history.len() > 100 {
                            self.history.truncate(100);
                        }
                    }
                    self.response = Some(snap);
                }
            }
        }
    }

    fn build_request_ir(&self) -> RequestIR {
        let mut ir = self.req.clone();
        ir.options.timeout_ms = self.timeout_str.trim().parse::<u64>().unwrap_or(30_000).max(100);
        ir.body = match self.body_mode {
            1 => BodyIR::Json(self.body_json.clone()),
            2 => BodyIR::Raw {
                content: self.body_raw.clone(),
                content_type: "text/plain".into(),
            },
            3 => BodyIR::FormUrlEncoded(self.body_form.clone()),
            4 => BodyIR::Binary(self.body_binary_path.clone()),
            _ => BodyIR::None,
        };
        ir.auth = match self.auth_mode {
            1 => AuthIR::Bearer {
                token: self.auth_token.clone(),
            },
            2 => AuthIR::Basic {
                username: self.auth_user.clone(),
                password: self.auth_pass.clone(),
            },
            3 => AuthIR::ApiKey {
                key: self.auth_api_key.clone(),
                value: self.auth_api_val.clone(),
                add_to: if self.auth_api_in_query {
                    "query".into()
                } else {
                    "header".into()
                },
            },
            _ => AuthIR::None,
        };
        ir
    }

    fn load_stored(&mut self, stored: &StoredHttpRequest) {
        if let Ok(ir) = serde_json::from_str::<RequestIR>(&stored.ir_json) {
            self.timeout_str = ir.options.timeout_ms.to_string();
            match &ir.body {
                BodyIR::None => self.body_mode = 0,
                BodyIR::Json(s) => {
                    self.body_mode = 1;
                    self.body_json = s.clone();
                }
                BodyIR::Raw { content, .. } => {
                    self.body_mode = 2;
                    self.body_raw = content.clone();
                }
                BodyIR::FormUrlEncoded(items) => {
                    self.body_mode = 3;
                    self.body_form = items.clone();
                }
                BodyIR::Binary(path) => {
                    self.body_mode = 4;
                    self.body_binary_path = path.clone();
                }
                BodyIR::Multipart(_) => self.body_mode = 0,
            }
            match &ir.auth {
                AuthIR::None => self.auth_mode = 0,
                AuthIR::Bearer { token } => {
                    self.auth_mode = 1;
                    self.auth_token = token.clone();
                }
                AuthIR::Basic { username, password } => {
                    self.auth_mode = 2;
                    self.auth_user = username.clone();
                    self.auth_pass = password.clone();
                }
                AuthIR::ApiKey {
                    key,
                    value,
                    add_to,
                } => {
                    self.auth_mode = 3;
                    self.auth_api_key = key.clone();
                    self.auth_api_val = value.clone();
                    self.auth_api_in_query = add_to.eq_ignore_ascii_case("query");
                }
            }
            self.req = ir;
            self.req.id = stored.id.clone();
            self.req.name = stored.name.clone();
        }
    }

    fn save_current(&mut self) {
        let ir = self.build_request_ir();
        let name = if ir.name.trim().is_empty() {
            "New Request".to_owned()
        } else {
            ir.name.trim().to_owned()
        };
        if let Some(s) = &self.store {
            if let Ok(col) = s.upsert_request(StoredHttpRequest {
                id: ir.id.clone(),
                folder_id: self.active_folder_id.clone(),
                name: name.clone(),
                ir_json: serde_json::to_string(&ir).unwrap_or_default(),
            }) {
                self.collection = col;
                self.status_msg = format!("已保存「{name}」");
            }
        }
    }

    fn send(&mut self) {
        let mut ir = self.build_request_ir();
        if ir.url.trim().is_empty() {
            self.status_msg = "请输入请求 URL".into();
            return;
        }
        if ir.url.contains('?') {
            ir.query.clear();
        }
        let env = self.envs.active_map();
        self.sending = true;
        self.status_msg.clear();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let snap = send_request(&ir, &env).await;
            let _ = tx.send(HttpDebugEvent::ResponseDone(snap));
        });
    }

    pub fn render(&mut self, ui: &mut Ui, mono: &FontId, dark: bool) {
        self.poll();
        let pal = AntPalette::for_theme(dark);
        if self.sending {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(80));
        }

        let total_w = ui.available_width();
        let side_w = 220.0_f32.min(total_w * 0.28);

        ui.horizontal_top(|ui| {
            // Left sidebar: Collections + History
            egui::Frame::new()
                .fill(pal.subtle)
                .stroke(Stroke::new(1.0_f32, pal.border))
                .corner_radius(CornerRadius::same(6))
                .inner_margin(Margin::same(8))
                .show(ui, |ui| {
                    ui.set_width(side_w);
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!("集合 ({})", self.collection.requests.len()))
                                .strong()
                                .size(12.0),
                        );
                        if antd_button_sized(ui, "新建", None, BtnKind::Default, 22.0, 11.5, 8.0, dark).clicked() {
                            self.req = RequestIR {
                                id: Uuid::new_v4().to_string(),
                                ..Default::default()
                            };
                            self.body_mode = 0;
                            self.auth_mode = 0;
                        }
                    });
                    ui.horizontal(|ui| {
                        antd_input_sized(ui, &mut self.new_folder_name, "新文件夹名", (side_w - 58.0).max(80.0), 22.0, 11.5, 6.0, false, dark);
                        if antd_button_sized(ui, "+", None, BtnKind::Default, 22.0, 12.0, 8.0, dark).clicked() {
                            let fname = self.new_folder_name.trim().to_owned();
                            if !fname.is_empty() {
                                if let Some(s) = &self.store {
                                    if let Ok(col) = s.upsert_folder(HttpFolder {
                                        id: Uuid::new_v4().to_string(),
                                        name: fname,
                                        parent_id: String::new(),
                                    }) {
                                        self.collection = col;
                                        self.new_folder_name.clear();
                                    }
                                }
                            }
                        }
                    });
                    let mut load_item: Option<(String, StoredHttpRequest)> = None;
                    let mut del_id: Option<String> = None;
                    let mut del_folder_id: Option<String> = None;
                    ScrollArea::vertical()
                        .id_salt("http_dbg_col")
                        .max_height(200.0)
                        .show(ui, |ui| {
                            for folder in &self.collection.folders {
                                let is_active_f = self.active_folder_id == folder.id;
                                let count = self.collection.requests.iter().filter(|r| r.folder_id == folder.id).count();
                                ui.horizontal(|ui| {
                                    if ui.selectable_label(is_active_f, RichText::new(format!("▸ {} ({count})", folder.name)).strong().size(11.5)).clicked() {
                                        self.active_folder_id = if is_active_f { String::new() } else { folder.id.clone() };
                                    }
                                    if ui.small_button("×").clicked() {
                                        del_folder_id = Some(folder.id.clone());
                                    }
                                });
                                for item in self.collection.requests.iter().filter(|r| r.folder_id == folder.id) {
                                    ui.horizontal(|ui| {
                                        ui.add_space(12.0);
                                        let selected = self.req.id == item.id;
                                        if ui.selectable_label(selected, &item.name).clicked() {
                                            load_item = Some((folder.id.clone(), item.clone()));
                                        }
                                        if ui.small_button("×").clicked() {
                                            del_id = Some(item.id.clone());
                                        }
                                    });
                                }
                            }
                            for item in self.collection.requests.iter().filter(|r| r.folder_id.is_empty()) {
                                ui.horizontal(|ui| {
                                    let selected = self.req.id == item.id;
                                    if ui.selectable_label(selected, &item.name).clicked() {
                                        load_item = Some((String::new(), item.clone()));
                                    }
                                    if ui.small_button("×").clicked() {
                                        del_id = Some(item.id.clone());
                                    }
                                });
                            }
                            if self.collection.requests.is_empty() && self.collection.folders.is_empty() {
                                ui.label(RichText::new("暂无保存请求").size(11.5).color(pal.text_muted));
                            }
                        });
                    if let Some((fid, item)) = load_item {
                        self.active_folder_id = fid;
                        self.load_stored(&item);
                    }
                    if let Some(id) = del_id {
                        if let Some(s) = &self.store {
                            if let Ok(col) = s.delete_request(&id) {
                                self.collection = col;
                            }
                        }
                    }
                    if let Some(fid) = del_folder_id {
                        if let Some(s) = &self.store {
                            if let Ok(col) = s.delete_folder(&fid) {
                                self.collection = col;
                                if self.active_folder_id == fid {
                                    self.active_folder_id.clear();
                                }
                            }
                        }
                    }

                    ui.separator();
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!("最近响应 ({})", self.history.len()))
                                .strong()
                                .size(12.0),
                        );
                        if !self.history.is_empty()
                            && antd_button_sized(ui, "清空", None, BtnKind::Danger, 22.0, 11.0, 6.0, dark).clicked()
                        {
                            self.history.clear();
                            if let Some(s) = &self.store {
                                let _ = s.clear_history();
                            }
                        }
                    });
                    let mut pick_hist: Option<ResponseSnapshot> = None;
                    ScrollArea::vertical()
                        .id_salt("http_dbg_hist")
                        .max_height(260.0)
                        .show(ui, |ui| {
                            for h in self.history.iter().take(40) {
                                let code_text = if h.status > 0 { h.status.to_string() } else { "ERR".into() };
                                let label = format!("[{code_text}] {} {}", h.method, if h.request_name.is_empty() { &h.url } else { &h.request_name });
                                if ui.selectable_label(false, RichText::new(label).size(11.5)).clicked() {
                                    pick_hist = Some(h.clone());
                                }
                            }
                        });
                    if let Some(h) = pick_hist {
                        self.response = Some(h);
                    }
                });

            ui.add_space(8.0);

            // Right main pane
            ui.vertical(|ui| {
                // Top URL bar
                egui::Frame::new()
                    .fill(pal.surface)
                    .stroke(Stroke::new(1.0_f32, pal.border))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(Margin::same(10))
                    .show(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            antd_input_sized(ui, &mut self.req.name, "请求名称", 130.0, 26.0, 12.0, 8.0, false, dark);
                            egui::ComboBox::from_id_salt("http_dbg_method")
                                .width(84.0)
                                .selected_text(&self.req.method)
                                .show_ui(ui, |ui| {
                                    for &m in METHODS {
                                        ui.selectable_value(&mut self.req.method, m.to_owned(), m);
                                    }
                                });
                            let url_w = (ui.available_width() - 150.0).max(200.0);
                            if antd_input_sized(
                                ui,
                                &mut self.req.url,
                                "输入 URL（支持 {{变量}} 与 {{$uuid}}）",
                                url_w,
                                26.0,
                                12.0,
                                8.0,
                                false,
                                dark,
                            )
                            .changed()
                                && self.req.url.contains('?')
                            {
                                let (_, items) = split_url_query(&self.req.url);
                                self.req.query = items;
                            }
                            if antd_button_sized(
                                ui,
                                if self.sending { "发送中..." } else { "发送" },
                                None,
                                BtnKind::Primary,
                                26.0,
                                12.0,
                                12.0,
                                dark,
                            )
                            .clicked()
                                && !self.sending
                            {
                                self.send();
                            }
                            if antd_button_sized(ui, "保存", None, BtnKind::Default, 26.0, 12.0, 10.0, dark).clicked() {
                                self.save_current();
                            }
                        });
                        if !self.status_msg.is_empty() {
                            ui.label(RichText::new(&self.status_msg).size(11.5).color(pal.brand));
                        }

                        ui.add_space(6.0);
                        let req_tabs = ["Params", "Headers", "Body", "Auth", "环境变量", "Settings"];
                        antd_underline_tabs(ui, &req_tabs, &mut self.req_tab, dark);
                        ui.add_space(6.0);

                        match self.req_tab {
                            0 => {
                                if render_kv_editor(ui, &mut self.req.query, "参数名", "参数值", dark) {
                                    let (base, _) = split_url_query(&self.req.url);
                                    self.req.url = join_url_query(&base, &self.req.query);
                                }
                            }
                            1 => {
                                render_kv_editor(ui, &mut self.req.headers, "Header 名", "Header 值", dark);
                            }
                            2 => {
                                ui.horizontal(|ui| {
                                    for (idx, label) in ["None", "JSON", "Raw", "Form", "Binary"].iter().enumerate() {
                                        if ui.selectable_label(self.body_mode == idx, *label).clicked() {
                                            self.body_mode = idx;
                                        }
                                    }
                                });
                                match self.body_mode {
                                    1 => {
                                        ui.add(
                                            egui::TextEdit::multiline(&mut self.body_json)
                                                .font(mono.clone())
                                                .desired_rows(5)
                                                .desired_width(f32::INFINITY),
                                        );
                                    }
                                    2 => {
                                        ui.add(
                                            egui::TextEdit::multiline(&mut self.body_raw)
                                                .font(mono.clone())
                                                .desired_rows(5)
                                                .desired_width(f32::INFINITY),
                                        );
                                    }
                                    3 => {
                                        render_kv_editor(ui, &mut self.body_form, "字段名", "字段值", dark);
                                    }
                                    4 => {
                                        antd_input_sized(ui, &mut self.body_binary_path, "本地二进制文件路径", 380.0, 26.0, 12.0, 8.0, false, dark);
                                    }
                                    _ => {}
                                }
                            }
                            3 => {
                                ui.horizontal(|ui| {
                                    for (idx, label) in ["无认证", "Bearer", "Basic", "API Key"].iter().enumerate() {
                                        if ui.selectable_label(self.auth_mode == idx, *label).clicked() {
                                            self.auth_mode = idx;
                                        }
                                    }
                                });
                                match self.auth_mode {
                                    1 => {
                                        antd_input_sized(ui, &mut self.auth_token, "Token（支持 {{TOKEN}}）", 360.0, 26.0, 12.0, 8.0, false, dark);
                                    }
                                    2 => {
                                        ui.horizontal(|ui| {
                                            antd_input_sized(ui, &mut self.auth_user, "用户名", 180.0, 26.0, 12.0, 8.0, false, dark);
                                            antd_input_sized(ui, &mut self.auth_pass, "密码", 180.0, 26.0, 12.0, 8.0, true, dark);
                                        });
                                    }
                                    3 => {
                                        ui.horizontal(|ui| {
                                            antd_input_sized(ui, &mut self.auth_api_key, "Key", 160.0, 26.0, 12.0, 8.0, false, dark);
                                            antd_input_sized(ui, &mut self.auth_api_val, "Value", 200.0, 26.0, 12.0, 8.0, false, dark);
                                            antd_checkbox(ui, &mut self.auth_api_in_query, "放到 Query", dark);
                                        });
                                    }
                                    _ => {}
                                }
                            }
                            4 => {
                                if let Some(env) = self.envs.environments.first_mut() {
                                    let mut items: Vec<KeyValueItem> = env
                                        .variables
                                        .iter()
                                        .map(|v| KeyValueItem::new(&v.key, &v.value, true))
                                        .collect();
                                    let changed = render_kv_editor(ui, &mut items, "变量名 (如 BASE)", "变量值", dark);
                                    if changed {
                                        env.variables = items
                                            .into_iter()
                                            .map(|i| HttpEnvVar {
                                                key: i.key,
                                                value: i.value,
                                                secret: false,
                                            })
                                            .collect();
                                        if let Some(s) = &self.store {
                                            let _ = s.save_environments(&self.envs);
                                        }
                                    }
                                }
                            }
                            _ => {
                                ui.horizontal(|ui| {
                                    ui.label("超时(ms)");
                                    antd_input_sized(ui, &mut self.timeout_str, "30000", 100.0, 26.0, 12.0, 8.0, false, dark);
                                    antd_checkbox(ui, &mut self.req.options.follow_redirects, "跟随重定向", dark);
                                    antd_checkbox(ui, &mut self.req.options.verify_ssl, "校验 SSL", dark);
                                });
                            }
                        }
                    });

                ui.add_space(8.0);

                // Response viewer
                egui::Frame::new()
                    .fill(pal.surface)
                    .stroke(Stroke::new(1.0_f32, pal.border))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(Margin::same(10))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        if let Some(resp) = &self.response {
                            ui.horizontal_wrapped(|ui| {
                                let ok = (200..400).contains(&resp.status) && resp.error.is_none();
                                let col = if ok { BRAND_EMERALD } else { BRAND_DANGER };
                                let txt = if resp.status > 0 {
                                    format!("{} {}", resp.status, resp.status_text)
                                } else {
                                    "请求失败".into()
                                };
                                ui.label(RichText::new(txt).color(col).strong());
                                ui.label(RichText::new(format!("{} ms · {} B", resp.duration_ms, resp.size_bytes)).color(pal.text_muted));
                                if resp.is_binary {
                                    ui.label(RichText::new("[二进制 / Hex 预览]").color(pal.brand));
                                }
                                if !resp.content_type.is_empty() {
                                    ui.label(RichText::new(&resp.content_type).size(11.5).color(pal.text_muted));
                                }
                                if antd_button_sized(ui, "设为基准", None, BtnKind::Default, 22.0, 11.0, 8.0, dark).clicked() {
                                    self.baseline = Some(resp.clone());
                                    self.status_msg = "已设为 Diff 对比基准".into();
                                }
                            });
                            if let Some(warn) = &resp.decode_warning {
                                ui.label(RichText::new(warn).color(BRAND_WARN).size(12.0));
                            }
                            if let Some(err) = &resp.error {
                                ui.label(RichText::new(err).color(BRAND_DANGER).size(12.0));
                            }
                            let tabs = [
                                "Pretty".into(),
                                "Raw".into(),
                                format!("Headers ({})", resp.headers.len()),
                                format!("Cookies ({})", resp.cookies.len()),
                                if self.baseline.is_some() { "Diff (有基准)".into() } else { "Diff".into() },
                            ];
                            let refs: Vec<&str> = tabs.iter().map(String::as_str).collect();
                            antd_underline_tabs(ui, &refs, &mut self.resp_tab, dark);
                            ui.add_space(4.0);
                            match self.resp_tab {
                                0 | 1 => {
                                    let text = if self.resp_tab == 0 && !resp.is_binary {
                                        serde_json::from_str::<serde_json::Value>(&resp.body)
                                            .ok()
                                            .and_then(|v| serde_json::to_string_pretty(&v).ok())
                                            .unwrap_or_else(|| resp.body.clone())
                                    } else {
                                        resp.body.clone()
                                    };
                                    egui::Frame::new()
                                        .fill(Color32::from_rgb(0x1A, 0x20, 0x1F))
                                        .corner_radius(CornerRadius::same(6))
                                        .inner_margin(Margin::same(8))
                                        .show(ui, |ui| {
                                            ui.set_width(ui.available_width());
                                            ScrollArea::vertical()
                                                .id_salt("http_dbg_resp_body")
                                                .max_height(280.0)
                                                .show(ui, |ui| {
                                                    ui.label(
                                                        RichText::new(if text.is_empty() { "<empty>" } else { &text })
                                                            .font(mono.clone())
                                                            .color(Color32::from_rgb(0xE7, 0xED, 0xF4)),
                                                    );
                                                });
                                        });
                                }
                                2 => {
                                    for h in &resp.headers {
                                        ui.label(RichText::new(format!("{}: {}", h.key, h.value)).font(mono.clone()).size(11.5));
                                    }
                                }
                                3 => {
                                    if resp.cookies.is_empty() {
                                        ui.label(RichText::new("无 Cookie").color(pal.text_muted));
                                    }
                                    for c in &resp.cookies {
                                        ui.label(RichText::new(format!("{} = {}", c.key, c.value)).font(mono.clone()).size(11.5));
                                    }
                                }
                                _ => {
                                    if let Some(base) = &self.baseline {
                                        let diff = compute_line_diff(&base.body, &resp.body);
                                        egui::Frame::new()
                                            .fill(Color32::from_rgb(0x1A, 0x20, 0x1F))
                                            .corner_radius(CornerRadius::same(6))
                                            .inner_margin(Margin::same(8))
                                            .show(ui, |ui| {
                                                ui.set_width(ui.available_width());
                                                ScrollArea::vertical()
                                                    .id_salt("http_dbg_diff")
                                                    .max_height(280.0)
                                                    .show(ui, |ui| {
                                                        for (prefix, col, text) in diff {
                                                            ui.label(
                                                                RichText::new(format!("{prefix}{text}"))
                                                                    .font(mono.clone())
                                                                    .color(col),
                                                            );
                                                        }
                                                    });
                                            });
                                    } else {
                                        ui.label(RichText::new("先点击上方「设为基准」，再发送新请求即可逐行对比差异。").color(pal.text_muted));
                                    }
                                }
                            }
                        } else {
                            ui.label(RichText::new("输入 URL 后点击「发送」查看 HTTP 响应（支持 JSON、文本与 MVT/PBF 等二进制安全预览）。").color(pal.text_muted));
                        }
                    });
            });
        });
    }
}

fn render_kv_editor(
    ui: &mut Ui,
    items: &mut Vec<KeyValueItem>,
    key_hint: &str,
    val_hint: &str,
    dark: bool,
) -> bool {
    let mut changed = false;
    let mut remove_idx: Option<usize> = None;
    for (idx, row) in items.iter_mut().enumerate() {
        ui.horizontal(|ui| {
            if antd_checkbox(ui, &mut row.enabled, "", dark).changed() {
                changed = true;
            }
            if antd_input_sized(ui, &mut row.key, key_hint, 160.0, 24.0, 12.0, 6.0, false, dark).changed() {
                changed = true;
            }
            let vw = (ui.available_width() - 40.0).max(160.0);
            if antd_input_sized(ui, &mut row.value, val_hint, vw, 24.0, 12.0, 6.0, false, dark).changed() {
                changed = true;
            }
            if ui.small_button("×").clicked() {
                remove_idx = Some(idx);
                changed = true;
            }
        });
    }
    if let Some(idx) = remove_idx {
        items.remove(idx);
    }
    if antd_button_sized(ui, "+ 添加行", None, BtnKind::Default, 24.0, 11.5, 8.0, dark).clicked() {
        items.push(KeyValueItem::new("", "", true));
        changed = true;
    }
    let _ = Vec2::ZERO;
    changed
}

fn percent_decode(input: &str) -> String {
    let bytes = input.replace('+', " ").into_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(h), Some(l)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((h << 4) | l);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn encode_preserving_vars(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find("{{") {
        let before = &rest[..start];
        out.push_str(&percent_encode_component(before));
        let after_open = &rest[start..];
        if let Some(end) = after_open.find("}}") {
            out.push_str(&after_open[..end + 2]);
            rest = &after_open[end + 2..];
        } else {
            out.push_str(&percent_encode_component(after_open));
            rest = "";
        }
    }
    out.push_str(&percent_encode_component(rest));
    out
}

fn percent_encode_component(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for &b in input.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

pub fn split_url_query(url: &str) -> (String, Vec<KeyValueItem>) {
    let Some((base, query)) = url.split_once('?') else {
        return (url.to_owned(), Vec::new());
    };
    let items = query
        .split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
            KeyValueItem::new(percent_decode(k), percent_decode(v), true)
        })
        .collect();
    (base.to_owned(), items)
}

pub fn join_url_query(base: &str, items: &[KeyValueItem]) -> String {
    let query: Vec<String> = items
        .iter()
        .filter(|i| i.enabled && !i.key.trim().is_empty())
        .map(|i| format!("{}={}", encode_preserving_vars(&i.key), encode_preserving_vars(&i.value)))
        .collect();
    if query.is_empty() {
        base.to_owned()
    } else {
        format!("{base}?{}", query.join("&"))
    }
}

fn compute_line_diff<'a>(baseline: &'a str, current: &'a str) -> Vec<(&'static str, Color32, &'a str)> {
    let a: Vec<&str> = baseline.lines().collect();
    let b: Vec<&str> = current.lines().collect();
    let max = a.len().max(b.len());
    let mut out = Vec::with_capacity(max);
    for i in 0..max {
        match (a.get(i).copied(), b.get(i).copied()) {
            (Some(l), Some(r)) if l == r => out.push(("  ", Color32::from_rgb(0xCB, 0xD5, 0xE1), l)),
            (l, r) => {
                if let Some(left) = l {
                    out.push(("- ", Color32::from_rgb(0xF8, 0x71, 0x71), left));
                }
                if let Some(right) = r {
                    out.push(("+ ", Color32::from_rgb(0x4A, 0xDE, 0x80), right));
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_query_roundtrip_and_utf8() {
        let (base, items) = split_url_query(
            "http://223.86.3.47:28080/api/pyapi/mvt/lteshange?z=13&granularityLabel=%E6%9C%88",
        );
        assert_eq!(base, "http://223.86.3.47:28080/api/pyapi/mvt/lteshange");
        assert_eq!(items.len(), 2);
        assert_eq!(items[1].value, "月");

        let joined = join_url_query(
            "{{BASE}}/api",
            &[
                KeyValueItem::new("token", "{{TOK}}", true),
                KeyValueItem::new("label", "月", true),
                KeyValueItem::new("skip", "1", false),
            ],
        );
        assert_eq!(joined, "{{BASE}}/api?token={{TOK}}&label=%E6%9C%88");
    }

    #[test]
    fn line_diff_marks_removed_and_added() {
        let diff = compute_line_diff("a\nold\nc", "a\nnew\nc");
        assert_eq!(diff.len(), 4);
        assert_eq!(diff[1].0, "- ");
        assert_eq!(diff[2].0, "+ ");
    }
}
