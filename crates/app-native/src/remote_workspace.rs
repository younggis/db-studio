//! Native GPU remote operations workspace (SSH terminal + SFTP / FTP(S) file browser).

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use egui::{Color32, FontId, RichText, Ui};
use egui_extras::{Column, TableBuilder};
use remote_core::{
    format_permissions, join_remote_path, parent_remote_path, RemoteEntry, RemoteError,
    RemoteSessionManager, SshOutputChunk, TransferProgress, NATIVE_TEXT_EDIT_LIMIT_BYTES,
};
use storage_core::remote::{
    RemoteAuthMode, RemoteHostProfile, RemoteProtocol, RemoteSnippet, AUDIT_CATEGORY_REMOTE,
    AUDIT_FS_CHMOD, AUDIT_FS_DELETE, AUDIT_FS_DOWNLOAD, AUDIT_FS_MKDIR, AUDIT_FS_RENAME,
    AUDIT_FS_UPLOAD, AUDIT_FS_WRITE_TEXT, AUDIT_SSH_CONNECT, AUDIT_SSH_DISCONNECT,
};
use storage_core::{EnvironmentTag, LocalStore};
use tokio::sync::mpsc;
use uuid::Uuid;

use crate::antd_ui::{
    antd_button_sized, antd_checkbox, antd_icon_btn, antd_input_sized,
    antd_search_input, antd_trash_btn, AntPalette, BtnKind,
};
use crate::icons::Icon;
use crate::remote_terminal::{NativeTerminalTab, TerminalAction};

const NATIVE_MAX_DIR_ENTRIES: usize = 10_000;

pub enum NativeRemoteEvent {
    SshOpened {
        tab_id: String,
        session_id: String,
        fingerprint: String,
    },
    SshOutput(SshOutputChunk),
    SshFailed {
        tab_id: String,
        profile_id: String,
        error: RemoteError,
    },
    FsOpened {
        tab_id: String,
        fs_session_id: String,
        initial_dir: String,
        fingerprint: Option<String>,
    },
    FsListed {
        tab_id: String,
        path: String,
        entries: Result<Vec<RemoteEntry>, String>,
    },
    FsFailed {
        tab_id: String,
        profile_id: String,
        error: RemoteError,
    },
    FsOpDone {
        tab_id: String,
        message: Result<String, String>,
    },
    #[allow(dead_code)]
    FileTextLoaded {
        tab_id: String,
        fs_session_id: String,
        path: String,
        result: Result<String, String>,
    },
    Transfer(TransferProgress),
    TestDone {
        ok: bool,
        message: String,
        #[allow(dead_code)]
        host_fingerprint: Option<String>,
    },
}

pub struct NativeFsTab {
    pub tab_id: String,
    pub profile_id: String,
    pub title: String,
    pub protocol: RemoteProtocol,
    pub env: Option<EnvironmentTag>,
    pub fs_session_id: Option<String>,
    #[allow(dead_code)]
    pub from_ssh_session_id: Option<String>,
    pub cwd: String,
    pub path_input: String,
    pub filter: String,
    pub show_hidden: bool,
    pub entries: Vec<RemoteEntry>,
    pub loading: bool,
    pub status: String,
    pub show_local_pane: bool,
    pub local_dir: String,
    pub local_entries: Vec<(String, String, bool, u64)>,
    pub selected_remote: BTreeSet<String>,
    pub last_remote_idx: Option<usize>,
    pub selected_local: BTreeSet<String>,
    pub last_local_idx: Option<usize>,
}

pub struct NativeEditorTab {
    pub tab_id: String,
    pub fs_session_id: String,
    pub path: String,
    pub title: String,
    pub content: String,
    pub dirty: bool,
}

pub enum NativeRemoteTab {
    Ssh(NativeTerminalTab),
    Fs(NativeFsTab),
    Editor(NativeEditorTab),
}

impl NativeRemoteTab {
    pub fn id(&self) -> &str {
        match self {
            Self::Ssh(t) => &t.tab_id,
            Self::Fs(t) => &t.tab_id,
            Self::Editor(t) => &t.tab_id,
        }
    }

    pub fn title(&self) -> &str {
        match self {
            Self::Ssh(t) => &t.title,
            Self::Fs(t) => &t.title,
            Self::Editor(t) => &t.title,
        }
    }

    pub fn is_prod(&self) -> bool {
        match self {
            Self::Ssh(t) => matches!(t.env, Some(EnvironmentTag::Prod)),
            Self::Fs(t) => matches!(t.env, Some(EnvironmentTag::Prod)),
            Self::Editor(_) => false,
        }
    }
}

pub struct HostKeyConfirmState {
    pub profile_id: String,
    pub tab_id: String,
    pub is_ssh: bool,
    pub host: String,
    pub port: u16,
    pub key_type: String,
    pub expected: Option<String>,
    pub actual: String,
}

pub struct RemoteWorkspaceState {
    pub manager: Arc<RemoteSessionManager>,
    pub rt: tokio::runtime::Handle,
    pub tx: mpsc::UnboundedSender<NativeRemoteEvent>,
    pub rx: mpsc::UnboundedReceiver<NativeRemoteEvent>,

    pub hosts: Vec<RemoteHostProfile>,
    pub snippets: Vec<RemoteSnippet>,
    pub tabs: Vec<NativeRemoteTab>,
    pub active_tab_id: Option<String>,
    pub transfers: HashMap<String, TransferProgress>,

    pub host_filter: String,
    pub host_form_open: bool,
    pub host_form: RemoteHostProfile,
    pub host_form_test_msg: Option<(bool, String)>,
    pub host_form_pending_fp: Option<String>,
    pub host_key_confirm: Option<HostKeyConfirmState>,

    pub mkdir_target: Option<(String, String)>,
    pub rename_target: Option<(String, String, String)>,
    pub chmod_target: Option<(String, String, String)>,
    pub delete_target: Option<(String, String, bool)>,
    pub last_toast: Option<(bool, String)>,
}

impl RemoteWorkspaceState {
    pub fn new(rt: tokio::runtime::Handle) -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        let (hosts, snippets) = match LocalStore::open(LocalStore::default_dir()) {
            Ok(store) => (
                store.load_remote_hosts().unwrap_or_default(),
                store.load_remote_snippets().unwrap_or_default(),
            ),
            Err(_) => (Vec::new(), RemoteSnippet::defaults()),
        };
        Self {
            manager: Arc::new(RemoteSessionManager::new()),
            rt,
            tx,
            rx,
            hosts,
            snippets,
            tabs: Vec::new(),
            active_tab_id: None,
            transfers: HashMap::new(),
            host_filter: String::new(),
            host_form_open: false,
            host_form: RemoteHostProfile::new_default(RemoteProtocol::Ssh),
            host_form_test_msg: None,
            host_form_pending_fp: None,
            host_key_confirm: None,
            mkdir_target: None,
            rename_target: None,
            chmod_target: None,
            delete_target: None,
            last_toast: None,
        }
    }

    pub fn reload_storage(&mut self) {
        if let Ok(store) = LocalStore::open(LocalStore::default_dir()) {
            self.hosts = store.load_remote_hosts().unwrap_or_default();
            self.snippets = store.load_remote_snippets().unwrap_or_default();
        }
    }

    fn audit(&self, action: &str, detail: &str, outcome: &str) {
        if let Ok(store) = LocalStore::open(LocalStore::default_dir()) {
            let _ = store.append_audit(AUDIT_CATEGORY_REMOTE, action, detail, outcome);
        }
    }

    pub fn open_ssh_tab(&mut self, host: &RemoteHostProfile, accept_fp: Option<String>) {
        let tab_id = format!("ssh-{}", Uuid::new_v4());
        let term = NativeTerminalTab::new(
            tab_id.clone(),
            host.id.clone(),
            host.name.clone(),
            host.environment,
        );
        self.tabs.push(NativeRemoteTab::Ssh(term));
        self.active_tab_id = Some(tab_id.clone());
        self.spawn_ssh_connect(tab_id, host.clone(), 100, 30, accept_fp);
    }

    fn spawn_ssh_connect(
        &self,
        tab_id: String,
        host: RemoteHostProfile,
        cols: u16,
        rows: u16,
        accept_fp: Option<String>,
    ) {
        let mgr = Arc::clone(&self.manager);
        let tx = self.tx.clone();
        let profile_id = host.id.clone();
        self.rt.spawn(async move {
            let (out_tx, mut out_rx) = mpsc::channel::<SshOutputChunk>(128);
            let fwd_tx = tx.clone();
            let fwd_tab = tab_id.clone();
            tokio::spawn(async move {
                while let Some(mut chunk) = out_rx.recv().await {
                    chunk.session_id = fwd_tab.clone();
                    if fwd_tx.send(NativeRemoteEvent::SshOutput(chunk)).is_err() {
                        break;
                    }
                }
            });
            match mgr
                .open_ssh(&host, cols, rows, accept_fp.as_deref(), out_tx)
                .await
            {
                Ok((session_id, fingerprint)) => {
                    let _ = tx.send(NativeRemoteEvent::SshOpened {
                        tab_id,
                        session_id,
                        fingerprint,
                    });
                }
                Err(error) => {
                    let _ = tx.send(NativeRemoteEvent::SshFailed {
                        tab_id,
                        profile_id,
                        error,
                    });
                }
            }
        });
    }

    pub fn open_fs_tab(
        &mut self,
        host: &RemoteHostProfile,
        from_ssh_session_id: Option<String>,
        accept_fp: Option<String>,
    ) {
        let tab_id = format!("fs-{}", Uuid::new_v4());
        let fs_tab = NativeFsTab {
            tab_id: tab_id.clone(),
            profile_id: host.id.clone(),
            title: format!("{} · 文件", host.name),
            protocol: if from_ssh_session_id.is_some() {
                RemoteProtocol::Sftp
            } else {
                host.protocol
            },
            env: host.environment,
            fs_session_id: None,
            from_ssh_session_id: from_ssh_session_id.clone(),
            cwd: "/".into(),
            path_input: "/".into(),
            filter: String::new(),
            show_hidden: false,
            entries: Vec::new(),
            loading: true,
            status: "连接中...".into(),
            show_local_pane: true,
            local_dir: default_local_dir(),
            local_entries: read_local_dir(&default_local_dir()),
            selected_remote: BTreeSet::new(),
            last_remote_idx: None,
            selected_local: BTreeSet::new(),
            last_local_idx: None,
        };
        self.tabs.push(NativeRemoteTab::Fs(fs_tab));
        self.active_tab_id = Some(tab_id.clone());
        self.spawn_fs_connect(tab_id, host.clone(), from_ssh_session_id, accept_fp);
    }

    fn spawn_fs_connect(
        &self,
        tab_id: String,
        host: RemoteHostProfile,
        from_ssh_session_id: Option<String>,
        accept_fp: Option<String>,
    ) {
        let mgr = Arc::clone(&self.manager);
        let tx = self.tx.clone();
        let profile_id = host.id.clone();
        self.rt.spawn(async move {
            let res = if let Some(ssh_id) = from_ssh_session_id {
                mgr.open_sftp_from_ssh(&ssh_id)
                    .await
                    .map(|(fs_id, dir)| (fs_id, dir, None))
            } else {
                mgr.open_fs(&host, accept_fp.as_deref()).await
            };
            match res {
                Ok((fs_session_id, initial_dir, fingerprint)) => {
                    let _ = tx.send(NativeRemoteEvent::FsOpened {
                        tab_id,
                        fs_session_id,
                        initial_dir,
                        fingerprint,
                    });
                }
                Err(error) => {
                    let _ = tx.send(NativeRemoteEvent::FsFailed {
                        tab_id,
                        profile_id,
                        error,
                    });
                }
            }
        });
    }

    fn spawn_fs_list(&self, tab_id: String, fs_session_id: String, path: String) {
        let mgr = Arc::clone(&self.manager);
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let entries = mgr
                .fs_list(&fs_session_id, &path)
                .await
                .map_err(|e| e.to_string());
            let _ = tx.send(NativeRemoteEvent::FsListed {
                tab_id,
                path,
                entries,
            });
        });
    }

    pub fn poll_events(&mut self, ctx: &egui::Context) {
        let mut got_any = false;
        while let Ok(ev) = self.rx.try_recv() {
            got_any = true;
            match ev {
                NativeRemoteEvent::SshOpened {
                    tab_id,
                    session_id,
                    fingerprint,
                } => {
                    let mut audit_title = None;
                    if let Some(NativeRemoteTab::Ssh(tab)) =
                        self.tabs.iter_mut().find(|t| t.id() == tab_id)
                    {
                        tab.session_id = Some(session_id);
                        tab.connected = true;
                        tab.connecting = false;
                        tab.last_error = None;
                        audit_title = Some(tab.title.clone());
                        if !fingerprint.is_empty() {
                            if let Ok(store) = LocalStore::open(LocalStore::default_dir()) {
                                let _ = store.update_remote_host_fingerprint(
                                    &tab.profile_id,
                                    fingerprint,
                                );
                            }
                        }
                    }
                    if let Some(title) = audit_title {
                        self.audit(AUDIT_SSH_CONNECT, &title, "success");
                    }
                }
                NativeRemoteEvent::SshOutput(chunk) => {
                    if let Some(NativeRemoteTab::Ssh(tab)) =
                        self.tabs.iter_mut().find(|t| t.id() == chunk.session_id)
                    {
                        if !chunk.data.is_empty() {
                            tab.feed_bytes(&chunk.data);
                        }
                        if chunk.closed {
                            tab.connected = false;
                            tab.connecting = false;
                            tab.session_id = None;
                            tab.feed_bytes(b"\r\n\x1b[33m[\xe4\xbc\x9a\xe8\xaf\x9d\xe5\xb7\xb2\xe6\x96\xad\xe5\xbc\x80]\x1b[0m\r\n");
                        }
                    }
                }
                NativeRemoteEvent::SshFailed {
                    tab_id,
                    profile_id,
                    error,
                } => {
                    if let RemoteError::HostKeyMismatch {
                        host,
                        port,
                        key_type,
                        expected,
                        actual,
                    } = error
                    {
                        self.host_key_confirm = Some(HostKeyConfirmState {
                            profile_id,
                            tab_id: tab_id.clone(),
                            is_ssh: true,
                            host,
                            port,
                            key_type,
                            expected,
                            actual,
                        });
                    } else if let Some(NativeRemoteTab::Ssh(tab)) =
                        self.tabs.iter_mut().find(|t| t.id() == tab_id)
                    {
                        tab.connected = false;
                        tab.connecting = false;
                        let msg = error.to_string();
                        tab.last_error = Some(msg.clone());
                        tab.feed_bytes(format!("\r\n\x1b[31m[连接失败] {msg}\x1b[0m\r\n").as_bytes());
                        self.last_toast = Some((false, msg));
                    }
                }
                NativeRemoteEvent::FsOpened {
                    tab_id,
                    fs_session_id,
                    initial_dir,
                    fingerprint,
                } => {
                    let mut profile_id = None;
                    if let Some(NativeRemoteTab::Fs(tab)) =
                        self.tabs.iter_mut().find(|t| t.id() == tab_id)
                    {
                        tab.fs_session_id = Some(fs_session_id.clone());
                        tab.cwd = initial_dir.clone();
                        tab.path_input = initial_dir.clone();
                        tab.status = "已连接".into();
                        profile_id = Some(tab.profile_id.clone());
                    }
                    if let (Some(pid), Some(fp)) = (profile_id, fingerprint) {
                        if let Ok(store) = LocalStore::open(LocalStore::default_dir()) {
                            let _ = store.update_remote_host_fingerprint(&pid, fp);
                        }
                    }
                    self.spawn_fs_list(tab_id, fs_session_id, initial_dir);
                }
                NativeRemoteEvent::FsListed {
                    tab_id,
                    path,
                    entries,
                } => {
                    if let Some(NativeRemoteTab::Fs(tab)) =
                        self.tabs.iter_mut().find(|t| t.id() == tab_id)
                    {
                        tab.loading = false;
                        match entries {
                            Ok(list) => {
                                tab.cwd = path.clone();
                                tab.path_input = path;
                                tab.status = format!("{} 项", list.len());
                                tab.entries = list;
                                tab.selected_remote.clear();
                                tab.last_remote_idx = None;
                            }
                            Err(e) => {
                                tab.status = format!("加载失败: {e}");
                                self.last_toast = Some((false, e));
                            }
                        }
                    }
                }
                NativeRemoteEvent::FsFailed {
                    tab_id,
                    profile_id,
                    error,
                } => {
                    if let RemoteError::HostKeyMismatch {
                        host,
                        port,
                        key_type,
                        expected,
                        actual,
                    } = error
                    {
                        self.host_key_confirm = Some(HostKeyConfirmState {
                            profile_id,
                            tab_id,
                            is_ssh: false,
                            host,
                            port,
                            key_type,
                            expected,
                            actual,
                        });
                    } else if let Some(NativeRemoteTab::Fs(tab)) =
                        self.tabs.iter_mut().find(|t| t.id() == tab_id)
                    {
                        tab.loading = false;
                        let msg = error.to_string();
                        tab.status = msg.clone();
                        self.last_toast = Some((false, msg));
                    }
                }
                NativeRemoteEvent::FsOpDone { tab_id, message } => {
                    match message {
                        Ok(msg) => self.last_toast = Some((true, msg)),
                        Err(e) => self.last_toast = Some((false, e)),
                    }
                    let refresh = self.tabs.iter().find_map(|t| match t {
                        NativeRemoteTab::Fs(f) if f.tab_id == tab_id => {
                            f.fs_session_id.clone().map(|sid| (sid, f.cwd.clone()))
                        }
                        _ => None,
                    });
                    if let Some((sid, cwd)) = refresh {
                        self.spawn_fs_list(tab_id, sid, cwd);
                    }
                }
                NativeRemoteEvent::FileTextLoaded {
                    tab_id: _,
                    fs_session_id,
                    path,
                    result,
                } => match result {
                    Ok(content) => {
                        let title = path.rsplit('/').next().unwrap_or(&path).to_string();
                        let edit_id = format!("edit-{fs_session_id}-{path}");
                        self.tabs.push(NativeRemoteTab::Editor(NativeEditorTab {
                            tab_id: edit_id.clone(),
                            fs_session_id,
                            path,
                            title,
                            content,
                            dirty: false,
                        }));
                        self.active_tab_id = Some(edit_id);
                    }
                    Err(e) => {
                        self.last_toast = Some((false, e));
                    }
                },
                NativeRemoteEvent::Transfer(p) => {
                    let finished = p.status == "done";
                    let tid = p.transfer_id.clone();
                    self.transfers.insert(tid, p);
                    if finished {
                        // Refresh active FS tab if open
                        let target = self.active_tab_id.as_ref().and_then(|aid| {
                            self.tabs.iter().find_map(|t| match t {
                                NativeRemoteTab::Fs(f) if &f.tab_id == aid => {
                                    f.fs_session_id.clone().map(|sid| (f.tab_id.clone(), sid, f.cwd.clone()))
                                }
                                _ => None,
                            })
                        });
                        if let Some((tid, sid, cwd)) = target {
                            self.spawn_fs_list(tid, sid, cwd);
                        }
                    }
                }
                NativeRemoteEvent::TestDone {
                    ok,
                    message,
                    host_fingerprint,
                } => {
                    self.host_form_test_msg = Some((ok, message));
                    self.host_form_pending_fp = host_fingerprint;
                }
            }
        }
        if got_any {
            ctx.request_repaint();
        }
    }

    #[allow(dead_code)]
    pub fn close_all(&self) {
        let mgr = Arc::clone(&self.manager);
        let _ = self.rt.block_on(async move {
            mgr.close_all().await;
        });
    }

    pub fn render(&mut self, ui: &mut Ui, mono_font: FontId, dark: bool) {
        self.poll_events(ui.ctx());
        let pal = AntPalette::for_theme(dark);

        // Handle dropped files for the active FS tab
        let dropped = ui.ctx().input(|i| i.raw.dropped_files.clone());
        if !dropped.is_empty() {
            let active_fs = self.active_tab_id.as_ref().and_then(|aid| {
                self.tabs.iter().find_map(|t| match t {
                    NativeRemoteTab::Fs(f) if &f.tab_id == aid => {
                        f.fs_session_id.clone().map(|sid| (sid, f.cwd.clone()))
                    }
                    _ => None,
                })
            });
            if let Some((fs_sid, cwd)) = active_fs {
                for file in dropped {
                    if let Some(path) = file.path {
                        let name = path
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_else(|| "upload".into());
                        let remote_path = join_remote_path(&cwd, &name);
                        let local_path = path.to_string_lossy().into_owned();
                        if path.is_dir() {
                            self.start_upload_dir(fs_sid.clone(), local_path, remote_path);
                        } else {
                            self.start_upload(fs_sid.clone(), local_path, remote_path);
                        }
                    }
                }
            }
        }

        egui::SidePanel::left("remote_host_sidebar")
            .resizable(true)
            .default_width(256.0)
            .min_width(210.0)
            .frame(egui::Frame::NONE.fill(pal.surface).inner_margin(egui::Margin::same(8)).stroke(egui::Stroke::new(1.0_f32, pal.border)))
            .show_inside(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("远程主机").strong().size(13.0).color(pal.text));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if antd_button_sized(ui, "新建", Some(Icon::Plus), BtnKind::Primary, 24.0, 11.5, 8.0, dark).clicked() {
                            self.host_form = RemoteHostProfile::new_default(RemoteProtocol::Ssh);
                            self.host_form_test_msg = None;
                            self.host_form_pending_fp = None;
                            self.host_form_open = true;
                        }
                    });
                });
                ui.add_space(6.0);
                let search_w = ui.available_width();
                antd_search_input(ui, &mut self.host_filter, "搜索主机 / 分组...", None, search_w, dark);
                ui.add_space(6.0);
                ui.separator();
                ui.add_space(4.0);

                let filter = self.host_filter.trim().to_lowercase();
                let hosts = self.hosts.clone();
                let mut action_ssh = None;
                let mut action_fs = None;
                let mut action_edit = None;
                let mut action_copy = None;
                let mut action_delete = None;

                egui::ScrollArea::vertical().show(ui, |ui| {
                    if hosts.is_empty() {
                        ui.add_space(12.0);
                        ui.label(RichText::new("暂无远程主机，点击右上角「新建」添加").size(12.0).color(pal.text_muted));
                        return;
                    }
                    for h in &hosts {
                        let hay = format!(
                            "{} {} {} {}",
                            h.name,
                            h.host,
                            h.username,
                            h.group.as_deref().unwrap_or("")
                        )
                        .to_lowercase();
                        if !filter.is_empty() && !hay.contains(&filter) {
                            continue;
                        }
                        let dot_color = match h.environment {
                            Some(EnvironmentTag::Prod) => Color32::from_rgb(220, 38, 38),
                            Some(EnvironmentTag::Staging) => Color32::from_rgb(234, 88, 12),
                            Some(EnvironmentTag::Test) => Color32::from_rgb(37, 99, 235),
                            Some(EnvironmentTag::Dev) => Color32::from_rgb(22, 163, 74),
                            _ => Color32::from_rgb(100, 116, 139),
                        };
                        egui::Frame::NONE
                            .fill(pal.subtle)
                            .corner_radius(egui::CornerRadius::same(6))
                            .stroke(egui::Stroke::new(1.0_f32, pal.border))
                            .inner_margin(egui::Margin::symmetric(8, 7))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.colored_label(dot_color, "●");
                                    ui.vertical(|ui| {
                                        ui.spacing_mut().item_spacing.y = 1.0;
                                        ui.add(egui::Label::new(RichText::new(&h.name).strong().size(12.5).color(pal.text)).truncate());
                                        ui.add(egui::Label::new(RichText::new(format!(
                                            "{} · {}@{}:{}",
                                            h.protocol.display_name(),
                                            h.username,
                                            h.host,
                                            h.port
                                        )).size(10.5).color(pal.text_muted)).truncate());
                                    });
                                });
                                ui.add_space(4.0);
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 4.0;
                                    if h.protocol == RemoteProtocol::Ssh {
                                        if antd_button_sized(ui, "终端", Some(Icon::Code), BtnKind::Primary, 22.0, 11.0, 6.0, dark).clicked() {
                                            action_ssh = Some(h.clone());
                                        }
                                    }
                                    if antd_button_sized(ui, "文件", Some(Icon::FolderOpen), BtnKind::Default, 22.0, 11.0, 6.0, dark).clicked() {
                                        action_fs = Some(h.clone());
                                    }
                                    if antd_button_sized(ui, "编辑", None, BtnKind::Default, 22.0, 11.0, 6.0, dark).clicked() {
                                        action_edit = Some(h.clone());
                                    }
                                    if antd_icon_btn(ui, Icon::Copy, dark).on_hover_text("复制主机").clicked() {
                                        action_copy = Some(h.clone());
                                    }
                                    if antd_trash_btn(ui, dark).on_hover_text("删除主机").clicked() {
                                        action_delete = Some(h.id.clone());
                                    }
                                });
                            });
                        ui.add_space(5.0);
                    }
                });

                if let Some(h) = action_ssh {
                    self.open_ssh_tab(&h, None);
                }
                if let Some(h) = action_fs {
                    self.open_fs_tab(&h, None, None);
                }
                if let Some(h) = action_edit {
                    self.host_form = h;
                    self.host_form_test_msg = None;
                    self.host_form_open = true;
                }
                if let Some(mut h) = action_copy {
                    h.id = String::new();
                    h.name = format!("{} 副本", h.name);
                    if let Ok(store) = LocalStore::open(LocalStore::default_dir()) {
                        let _ = store.upsert_remote_host(h);
                    }
                    self.reload_storage();
                }
                if let Some(id) = action_delete {
                    if let Ok(store) = LocalStore::open(LocalStore::default_dir()) {
                        let _ = store.delete_remote_host(&id);
                    }
                    self.reload_storage();
                }
            });

        // Main area: tab bar + active tab + transfer bar
        ui.vertical(|ui| {
            if let Some((ok, ref msg)) = self.last_toast {
                let col = if ok {
                    Color32::from_rgb(22, 163, 74)
                } else {
                    Color32::from_rgb(220, 38, 38)
                };
                ui.colored_label(col, msg);
            }

            let mut close_id: Option<String> = None;
            ui.horizontal_wrapped(|ui| {
                for tab in &self.tabs {
                    let active = self.active_tab_id.as_deref() == Some(tab.id());
                    let label = if tab.is_prod() {
                        RichText::new(format!("● {}", tab.title())).color(Color32::from_rgb(220, 38, 38))
                    } else {
                        RichText::new(tab.title())
                    };
                    if ui.selectable_label(active, label).clicked() {
                        self.active_tab_id = Some(tab.id().to_string());
                    }
                    if ui.small_button("×").clicked() {
                        close_id = Some(tab.id().to_string());
                    }
                }
            });
            if let Some(cid) = close_id {
                self.close_tab(&cid);
            }
            ui.separator();

            // Transfer queue docked cleanly at bottom BEFORE the central file table
            if !self.transfers.is_empty() {
                let mut cancel_ids = Vec::new();
                let mut clear_done = false;
                let count = self.transfers.len();
                egui::TopBottomPanel::bottom("remote_transfer_queue_panel")
                    .resizable(true)
                    .default_height((34.0 + count.min(4) as f32 * 26.0).min(150.0))
                    .min_height(58.0)
                    .frame(
                        egui::Frame::NONE
                            .fill(pal.surface)
                            .inner_margin(egui::Margin::symmetric(10, 6))
                            .stroke(egui::Stroke::new(1.0_f32, pal.border)),
                    )
                    .show_inside(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(format!("传输队列 ({count})")).strong().size(12.0).color(pal.text));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if antd_button_sized(ui, "清理已完成", None, BtnKind::Ghost, 22.0, 11.5, 6.0, dark).clicked() {
                                    clear_done = true;
                                }
                            });
                        });
                        ui.add_space(4.0);
                        egui::ScrollArea::vertical().show(ui, |ui| {
                            TableBuilder::new(ui)
                                .id_salt("remote_transfer_table")
                                .striped(true)
                                .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                                .column(Column::exact(22.0))
                                .column(Column::remainder().at_least(160.0).clip(true))
                                .column(Column::exact(150.0).clip(true))
                                .column(Column::exact(84.0).clip(true))
                                .column(Column::exact(56.0))
                                .body(|body| {
                                    let items: Vec<_> = self.transfers.values().cloned().collect();
                                    body.rows(24.0, items.len(), |mut row| {
                                        let t = &items[row.index()];
                                        let pct = if t.bytes_total > 0 {
                                            (t.bytes_done as f32 / t.bytes_total as f32).clamp(0.0, 1.0)
                                        } else if t.status == "done" {
                                            1.0
                                        } else {
                                            0.0
                                        };
                                        row.col(|ui| {
                                            let col = if t.direction == "upload" { pal.brand } else { Color32::from_rgb(8, 145, 178) };
                                            ui.colored_label(col, if t.direction == "upload" { "↑" } else { "↓" });
                                        });
                                        row.col(|ui| {
                                            ui.add(egui::Label::new(RichText::new(&t.remote_path).size(11.5).color(pal.text)).truncate());
                                        });
                                        row.col(|ui| {
                                            ui.add(egui::ProgressBar::new(pct).desired_width(140.0).desired_height(14.0).show_percentage());
                                        });
                                        row.col(|ui| {
                                            let (txt, col) = match t.status.as_str() {
                                                "done" => ("已完成".to_string(), Color32::from_rgb(22, 163, 74)),
                                                "cancelled" => ("已取消".to_string(), Color32::from_rgb(217, 119, 6)),
                                                "error" => ("失败".to_string(), Color32::from_rgb(220, 38, 38)),
                                                _ => (format!("{}/s", format_bytes(t.speed_bps)), pal.text_muted),
                                            };
                                            ui.colored_label(col, RichText::new(txt).size(11.0));
                                        });
                                        row.col(|ui| {
                                            if t.status == "running" && antd_button_sized(ui, "取消", None, BtnKind::Danger, 20.0, 10.5, 5.0, dark).clicked() {
                                                cancel_ids.push(t.transfer_id.clone());
                                            }
                                        });
                                    });
                                });
                        });
                    });
                for cid in cancel_ids {
                    let mgr = Arc::clone(&self.manager);
                    self.rt.spawn(async move {
                        let _ = mgr.cancel_transfer(&cid).await;
                    });
                }
                if clear_done {
                    self.transfers.retain(|_, v| v.status == "running");
                }
            }

            if self.tabs.is_empty() {
                ui.centered_and_justified(|ui| {
                    ui.weak("从左侧选择主机，点击「终端」或「文件」打开 SSH / SFTP / FTP 会话");
                });
            } else if let Some(active_id) = self.active_tab_id.clone() {
                let snippets = self.snippets.clone();
                let mut open_sftp_req: Option<(String, String)> = None;
                let mut ssh_actions: Vec<(String, TerminalAction)> = Vec::new();
                let mut fs_list_req: Option<(String, String, String)> = None;
                let mut fs_read_req: Option<(String, String, String)> = None;
                let mut fs_save_req: Option<(String, String, String, String)> = None;
                let mut upload_req: Vec<(String, String, String, bool)> = Vec::new();
                let mut download_req: Vec<(String, String, String)> = Vec::new();

                if let Some(tab) = self.tabs.iter_mut().find(|t| t.id() == active_id) {
                    match tab {
                        NativeRemoteTab::Ssh(term) => {
                            let acts = term.render(ui, mono_font.clone(), &snippets);
                            for act in acts {
                                match act {
                                    TerminalAction::OpenSftp => {
                                        if let Some(sid) = term.session_id.clone() {
                                            open_sftp_req = Some((sid, term.profile_id.clone()));
                                        }
                                    }
                                    other => ssh_actions.push((term.tab_id.clone(), other)),
                                }
                            }
                        }
                        NativeRemoteTab::Fs(fs) => {
                            Self::render_fs_tab(
                                ui,
                                fs,
                                dark,
                                &mut fs_list_req,
                                &mut fs_read_req,
                                &mut upload_req,
                                &mut download_req,
                                &mut self.mkdir_target,
                                &mut self.rename_target,
                                &mut self.chmod_target,
                                &mut self.delete_target,
                            );
                        }
                        NativeRemoteTab::Editor(ed) => {
                            ui.horizontal(|ui| {
                                ui.strong(&ed.path);
                                if ui.button("保存").clicked() {
                                    fs_save_req = Some((
                                        ed.tab_id.clone(),
                                        ed.fs_session_id.clone(),
                                        ed.path.clone(),
                                        ed.content.clone(),
                                    ));
                                    ed.dirty = false;
                                }
                            });
                            ui.separator();
                            egui::ScrollArea::both().show(ui, |ui| {
                                let resp = ui.add(
                                    egui::TextEdit::multiline(&mut ed.content)
                                        .font(mono_font.clone())
                                        .code_editor()
                                        .desired_width(f32::INFINITY)
                                        .desired_rows(28),
                                );
                                if resp.changed() {
                                    ed.dirty = true;
                                }
                            });
                        }
                    }
                }

                for (tab_id, act) in ssh_actions {
                    match act {
                        TerminalAction::Write(bytes) => {
                            if let Some(NativeRemoteTab::Ssh(t)) = self.tabs.iter().find(|t| t.id() == tab_id) {
                                if let Some(sid) = t.session_id.clone() {
                                    let mgr = Arc::clone(&self.manager);
                                    self.rt.spawn(async move {
                                        let _ = mgr.ssh_write(&sid, bytes).await;
                                    });
                                }
                            }
                        }
                        TerminalAction::Resize { cols, rows } => {
                            if let Some(NativeRemoteTab::Ssh(t)) = self.tabs.iter().find(|t| t.id() == tab_id) {
                                if let Some(sid) = t.session_id.clone() {
                                    let mgr = Arc::clone(&self.manager);
                                    self.rt.spawn(async move {
                                        let _ = mgr.ssh_resize(&sid, cols, rows).await;
                                    });
                                }
                            }
                        }
                        TerminalAction::Clear => {
                            if let Some(NativeRemoteTab::Ssh(t)) = self.tabs.iter_mut().find(|t| t.id() == tab_id) {
                                t.clear_screen();
                            }
                        }
                        TerminalAction::Reconnect => {
                            if let Some(NativeRemoteTab::Ssh(t)) = self.tabs.iter_mut().find(|t| t.id() == tab_id) {
                                let pid = t.profile_id.clone();
                                let cols = t.cols;
                                let rows = t.rows;
                                t.connecting = true;
                                if let Some(host) = self.hosts.iter().find(|h| h.id == pid).cloned() {
                                    self.spawn_ssh_connect(tab_id, host, cols, rows, None);
                                }
                            }
                        }
                        TerminalAction::OpenSftp => {}
                    }
                }

                if let Some((ssh_sid, profile_id)) = open_sftp_req {
                    if let Some(host) = self.hosts.iter().find(|h| h.id == profile_id).cloned() {
                        self.open_fs_tab(&host, Some(ssh_sid), None);
                    }
                }
                if let Some((tid, sid, path)) = fs_list_req {
                    if let Some(NativeRemoteTab::Fs(f)) = self.tabs.iter_mut().find(|t| t.id() == tid) {
                        f.loading = true;
                    }
                    self.spawn_fs_list(tid, sid, path);
                }
                if let Some((tid, sid, path)) = fs_read_req {
                    let mgr = Arc::clone(&self.manager);
                    let tx = self.tx.clone();
                    self.rt.spawn(async move {
                        let result = mgr
                            .fs_read_text(&sid, &path, NATIVE_TEXT_EDIT_LIMIT_BYTES)
                            .await
                            .map_err(|e| e.to_string());
                        let _ = tx.send(NativeRemoteEvent::FileTextLoaded {
                            tab_id: tid,
                            fs_session_id: sid,
                            path,
                            result,
                        });
                    });
                }
                if let Some((tid, sid, path, content)) = fs_save_req {
                    let mgr = Arc::clone(&self.manager);
                    let tx = self.tx.clone();
                    self.audit(AUDIT_FS_WRITE_TEXT, &path, "started");
                    self.rt.spawn(async move {
                        let msg = mgr
                            .fs_write_text(&sid, &path, &content)
                            .await
                            .map(|_| format!("已保存 {path}"))
                            .map_err(|e| e.to_string());
                        let _ = tx.send(NativeRemoteEvent::FsOpDone {
                            tab_id: tid,
                            message: msg,
                        });
                    });
                }
                for (sid, local, remote, is_dir) in upload_req {
                    if is_dir {
                        self.start_upload_dir(sid, local, remote);
                    } else {
                        self.start_upload(sid, local, remote);
                    }
                }
                for (sid, remote, local) in download_req {
                    self.start_download(sid, remote, local);
                }
            }
        });

        self.render_modals(ui.ctx());
    }

    #[allow(clippy::too_many_arguments)]
    fn render_fs_tab(
        ui: &mut Ui,
        fs: &mut NativeFsTab,
        dark: bool,
        fs_list_req: &mut Option<(String, String, String)>,
        fs_read_req: &mut Option<(String, String, String)>,
        upload_req: &mut Vec<(String, String, String, bool)>,
        download_req: &mut Vec<(String, String, String)>,
        mkdir_target: &mut Option<(String, String)>,
        rename_target: &mut Option<(String, String, String)>,
        chmod_target: &mut Option<(String, String, String)>,
        delete_target: &mut Option<(String, String, bool)>,
    ) {
        let pal = AntPalette::for_theme(dark);
        if matches!(fs.env, Some(EnvironmentTag::Prod)) {
            egui::Frame::NONE
                .fill(Color32::from_rgb(220, 38, 38))
                .inner_margin(egui::Margin::symmetric(10, 3))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new("⚠ 生产环境文件系统 — 删除/覆盖/改权操作将写入审计日志")
                            .color(Color32::WHITE)
                            .size(11.5)
                            .strong(),
                    );
                });
        }

        let has_session = fs.fs_session_id.is_some();
        let filter = fs.filter.trim().to_lowercase();
        let filtered: Vec<RemoteEntry> = fs
            .entries
            .iter()
            .filter(|e| {
                if !fs.show_hidden && e.name.starts_with('.') {
                    return false;
                }
                if !filter.is_empty() && !e.name.to_lowercase().contains(&filter) {
                    return false;
                }
                true
            })
            .cloned()
            .collect();
        let shown_len = filtered.len().min(NATIVE_MAX_DIR_ENTRIES);
        let selected_remote_files: Vec<RemoteEntry> = filtered[..shown_len]
            .iter()
            .filter(|e| !e.is_dir && fs.selected_remote.contains(&e.path))
            .cloned()
            .collect();

        // Keyboard shortcuts: Ctrl/Cmd+A select all visible remote entries, Escape clear
        if !ui.ctx().wants_keyboard_input() {
            let (select_all, clear_sel) = ui.input(|i| {
                (
                    i.modifiers.command && i.key_pressed(egui::Key::A),
                    i.key_pressed(egui::Key::Escape),
                )
            });
            if select_all && shown_len > 0 {
                for e in &filtered[..shown_len] {
                    fs.selected_remote.insert(e.path.clone());
                }
                fs.last_remote_idx = Some(0);
            } else if clear_sel && (!fs.selected_remote.is_empty() || !fs.selected_local.is_empty()) {
                fs.selected_remote.clear();
                fs.last_remote_idx = None;
                fs.selected_local.clear();
                fs.last_local_idx = None;
            }
        }

        egui::Frame::NONE
            .fill(pal.surface)
            .inner_margin(egui::Margin::symmetric(8, 6))
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    if ui
                        .add_enabled_ui(has_session && fs.cwd != "/", |ui| {
                            antd_button_sized(ui, "上级", Some(Icon::ChevronUp), BtnKind::Default, 26.0, 12.0, 8.0, dark)
                        })
                        .inner
                        .clicked()
                    {
                        if let Some(sid) = fs.fs_session_id.clone() {
                            *fs_list_req = Some((fs.tab_id.clone(), sid, parent_remote_path(&fs.cwd)));
                        }
                    }
                    let resp = antd_input_sized(ui, &mut fs.path_input, "/ 远程路径", 220.0, 26.0, 12.0, 8.0, false, dark);
                    if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        if let Some(sid) = fs.fs_session_id.clone() {
                            *fs_list_req = Some((fs.tab_id.clone(), sid, fs.path_input.clone()));
                        }
                    }
                    if ui
                        .add_enabled_ui(has_session, |ui| {
                            antd_button_sized(ui, "刷新", Some(Icon::Refresh), BtnKind::Default, 26.0, 12.0, 8.0, dark)
                        })
                        .inner
                        .clicked()
                    {
                        if let Some(sid) = fs.fs_session_id.clone() {
                            *fs_list_req = Some((fs.tab_id.clone(), sid, fs.cwd.clone()));
                        }
                    }
                    if ui
                        .add_enabled_ui(has_session, |ui| {
                            antd_button_sized(ui, "新建目录", Some(Icon::Plus), BtnKind::Default, 26.0, 12.0, 8.0, dark)
                        })
                        .inner
                        .clicked()
                    {
                        *mkdir_target = Some((fs.tab_id.clone(), String::new()));
                    }
                    if ui
                        .add_enabled_ui(has_session, |ui| {
                            antd_button_sized(ui, "上传文件", Some(Icon::Upload), BtnKind::Primary, 26.0, 12.0, 8.0, dark)
                        })
                        .inner
                        .clicked()
                    {
                        if let Some(sid) = fs.fs_session_id.clone() {
                            if let Some(paths) = rfd::FileDialog::new().pick_files() {
                                for p in paths {
                                    let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "file".into());
                                    upload_req.push((sid.clone(), p.to_string_lossy().into_owned(), join_remote_path(&fs.cwd, &name), false));
                                }
                            }
                        }
                    }
                    if ui
                        .add_enabled_ui(has_session, |ui| {
                            antd_button_sized(ui, "上传目录", Some(Icon::FileUp), BtnKind::Default, 26.0, 12.0, 8.0, dark)
                        })
                        .inner
                        .clicked()
                    {
                        if let Some(sid) = fs.fs_session_id.clone() {
                            if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                                let name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "folder".into());
                                upload_req.push((sid, dir.to_string_lossy().into_owned(), join_remote_path(&fs.cwd, &name), true));
                            }
                        }
                    }
                    let dl_label = if selected_remote_files.is_empty() {
                        "批量下载".to_string()
                    } else {
                        format!("批量下载 ({})", selected_remote_files.len())
                    };
                    if ui
                        .add_enabled_ui(has_session && !selected_remote_files.is_empty(), |ui| {
                            antd_button_sized(ui, &dl_label, Some(Icon::Download), BtnKind::Default, 26.0, 12.0, 8.0, dark)
                        })
                        .inner
                        .clicked()
                    {
                        if let Some(sid) = fs.fs_session_id.clone() {
                            if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                                for entry in &selected_remote_files {
                                    let dst = dir.join(&entry.name);
                                    download_req.push((sid.clone(), entry.path.clone(), dst.to_string_lossy().into_owned()));
                                }
                            }
                        }
                    }
                    antd_checkbox(ui, &mut fs.show_hidden, "隐藏文件", dark);
                    antd_checkbox(ui, &mut fs.show_local_pane, "本地目录", dark);
                    antd_search_input(ui, &mut fs.filter, "过滤...", None, 130.0, dark);
                    if !fs.selected_remote.is_empty() {
                        ui.label(RichText::new(format!("已选 {} 项", fs.selected_remote.len())).size(11.5).color(pal.brand));
                        if antd_button_sized(ui, "清空选择", None, BtnKind::Default, 22.0, 11.0, 6.0, dark).clicked() {
                            fs.selected_remote.clear();
                            fs.last_remote_idx = None;
                        }
                    }
                    ui.label(RichText::new(&fs.status).size(11.5).color(pal.text_muted));
                });
            });
        ui.separator();

        if fs.show_local_pane {
            egui::SidePanel::left(egui::Id::new(("remote_local_pane", &fs.tab_id)))
                .resizable(true)
                .default_width(340.0)
                .min_width(250.0)
                .frame(egui::Frame::NONE.fill(pal.surface).inner_margin(egui::Margin::same(8)).stroke(egui::Stroke::new(1.0_f32, pal.border)))
                .show_inside(ui, |ui| {
                    let entries = fs.local_entries.clone();
                    let sel_local_count = entries.iter().filter(|(_, p, _, _)| fs.selected_local.contains(p)).count();
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        ui.label(RichText::new("本地目录").strong().size(12.5).color(pal.text));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if antd_icon_btn(ui, Icon::Refresh, dark).on_hover_text("刷新本地目录").clicked() {
                                fs.local_entries = read_local_dir(&fs.local_dir);
                                fs.selected_local.clear();
                                fs.last_local_idx = None;
                            }
                            if antd_button_sized(ui, "选择", Some(Icon::FolderOpen), BtnKind::Default, 22.0, 11.0, 6.0, dark).clicked() {
                                if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                                    fs.local_dir = dir.to_string_lossy().into_owned();
                                    fs.local_entries = read_local_dir(&fs.local_dir);
                                    fs.selected_local.clear();
                                    fs.last_local_idx = None;
                                }
                            }
                            if antd_button_sized(ui, "上级", Some(Icon::ChevronUp), BtnKind::Default, 22.0, 11.0, 6.0, dark).clicked() {
                                if let Some(parent) = std::path::Path::new(&fs.local_dir).parent() {
                                    fs.local_dir = parent.to_string_lossy().into_owned();
                                    fs.local_entries = read_local_dir(&fs.local_dir);
                                    fs.selected_local.clear();
                                    fs.last_local_idx = None;
                                }
                            }
                        });
                    });
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        let batch_up_lbl = if sel_local_count == 0 {
                            "批量上传".to_string()
                        } else {
                            format!("批量上传 ({sel_local_count})")
                        };
                        if ui
                            .add_enabled_ui(has_session && sel_local_count > 0, |ui| {
                                antd_button_sized(ui, &batch_up_lbl, Some(Icon::Upload), BtnKind::Primary, 22.0, 11.0, 6.0, dark)
                            })
                            .inner
                            .clicked()
                        {
                            if let Some(sid) = fs.fs_session_id.clone() {
                                for (name, full_path, is_dir, _) in &entries {
                                    if fs.selected_local.contains(full_path) {
                                        upload_req.push((
                                            sid.clone(),
                                            full_path.clone(),
                                            join_remote_path(&fs.cwd, name),
                                            *is_dir,
                                        ));
                                    }
                                }
                            }
                        }
                        if sel_local_count > 0 && antd_button_sized(ui, "清空", None, BtnKind::Default, 22.0, 10.5, 6.0, dark).clicked() {
                            fs.selected_local.clear();
                            fs.last_local_idx = None;
                        }
                    });
                    ui.add(egui::Label::new(RichText::new(&fs.local_dir).size(11.0).color(pal.text_muted)).truncate());
                    ui.separator();
                    let all_local_selected = !entries.is_empty() && entries.iter().all(|(_, p, _, _)| fs.selected_local.contains(p));
                    TableBuilder::new(ui)
                        .id_salt(("remote_local_table", &fs.tab_id))
                        .striped(true)
                        .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                        .column(Column::exact(24.0))
                        .column(Column::remainder().at_least(96.0).clip(true))
                        .column(Column::exact(64.0).clip(true))
                        .column(Column::exact(48.0))
                        .header(24.0, |mut h| {
                            h.col(|ui| {
                                let mut chk = all_local_selected;
                                if ui.checkbox(&mut chk, "").changed() {
                                    if chk {
                                        for (_, p, _, _) in &entries {
                                            fs.selected_local.insert(p.clone());
                                        }
                                    } else {
                                        fs.selected_local.clear();
                                    }
                                }
                            });
                            h.col(|ui| { ui.label(RichText::new("名称").strong().size(11.0).color(pal.text)); });
                            h.col(|ui| { ui.label(RichText::new("大小").strong().size(11.0).color(pal.text)); });
                            h.col(|ui| { ui.label(RichText::new("操作").strong().size(11.0).color(pal.text)); });
                        })
                        .body(|body| {
                            body.rows(26.0, entries.len(), |mut row| {
                                let idx = row.index();
                                let (name, full_path, is_dir, size) = &entries[idx];
                                let is_sel = fs.selected_local.contains(full_path);
                                row.set_selected(is_sel);
                                row.col(|ui| {
                                    let mut chk = is_sel;
                                    if ui.checkbox(&mut chk, "").changed() {
                                        if chk {
                                            fs.selected_local.insert(full_path.clone());
                                            fs.last_local_idx = Some(idx);
                                        } else {
                                            fs.selected_local.remove(full_path);
                                        }
                                    }
                                });
                                row.col(|ui| {
                                    let icon = if *is_dir { "📁" } else { "📄" };
                                    let resp = ui.add(
                                        egui::Label::new(RichText::new(format!("{icon} {name}")).size(12.0).color(if is_sel { pal.brand } else { pal.text }))
                                            .truncate()
                                            .selectable(false)
                                            .sense(egui::Sense::click()),
                                    ).on_hover_text(format!("{name}\n（支持 Ctrl/Shift 多选）"));
                                    if resp.hovered() {
                                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                    }
                                    if resp.clicked() {
                                        let mods = ui.input(|i| i.modifiers);
                                        if mods.shift {
                                            if let Some(anchor) = fs.last_local_idx {
                                                let (s, e) = (anchor.min(idx), anchor.max(idx));
                                                if !mods.command {
                                                    fs.selected_local.clear();
                                                }
                                                for (_, p, _, _) in &entries[s..=e] {
                                                    fs.selected_local.insert(p.clone());
                                                }
                                            } else {
                                                fs.selected_local.insert(full_path.clone());
                                                fs.last_local_idx = Some(idx);
                                            }
                                        } else if mods.command {
                                            if is_sel {
                                                fs.selected_local.remove(full_path);
                                            } else {
                                                fs.selected_local.insert(full_path.clone());
                                            }
                                            fs.last_local_idx = Some(idx);
                                        } else {
                                            fs.selected_local.clear();
                                            fs.selected_local.insert(full_path.clone());
                                            fs.last_local_idx = Some(idx);
                                        }
                                    }
                                    if *is_dir && resp.double_clicked() {
                                        fs.local_dir = full_path.clone();
                                        fs.local_entries = read_local_dir(&fs.local_dir);
                                        fs.selected_local.clear();
                                        fs.last_local_idx = None;
                                    }
                                });
                                row.col(|ui| {
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        ui.label(RichText::new(if *is_dir { "-".into() } else { format_bytes(*size) }).size(11.0).color(pal.text_muted));
                                    });
                                });
                                row.col(|ui| {
                                    if ui
                                        .add_enabled_ui(has_session, |ui| {
                                            antd_button_sized(ui, "上传", None, BtnKind::Default, 20.0, 10.5, 6.0, dark)
                                        })
                                        .inner
                                        .clicked()
                                    {
                                        if let Some(sid) = fs.fs_session_id.clone() {
                                            upload_req.push((
                                                sid,
                                                full_path.clone(),
                                                join_remote_path(&fs.cwd, name),
                                                *is_dir,
                                            ));
                                        }
                                    }
                                });
                            });
                        });
                });
        }

        if filtered.len() > NATIVE_MAX_DIR_ENTRIES {
            ui.colored_label(
                Color32::from_rgb(180, 83, 9),
                format!("目录共 {} 项，已截断显示前 {} 项，请使用过滤框缩小范围。", filtered.len(), NATIVE_MAX_DIR_ENTRIES),
            );
        }
        let shown = &filtered[..shown_len];
        let is_sftp = matches!(fs.protocol, RemoteProtocol::Ssh | RemoteProtocol::Sftp);
        let all_remote_selected = !shown.is_empty() && shown.iter().all(|e| fs.selected_remote.contains(&e.path));

        TableBuilder::new(ui)
            .id_salt(("remote_fs_table", &fs.tab_id))
            .striped(true)
            .resizable(true)
            .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
            .column(Column::exact(28.0))
            .column(Column::remainder().at_least(160.0).clip(true))
            .column(Column::initial(88.0).clip(true))
            .column(Column::initial(96.0).clip(true))
            .column(Column::initial(226.0).clip(true))
            .header(26.0, |mut h| {
                h.col(|ui| {
                    let mut chk = all_remote_selected;
                    if ui.checkbox(&mut chk, "").changed() {
                        if chk {
                            for e in shown {
                                fs.selected_remote.insert(e.path.clone());
                            }
                        } else {
                            fs.selected_remote.clear();
                        }
                    }
                });
                h.col(|ui| { ui.label(RichText::new("名称").strong().size(12.0).color(pal.text)); });
                h.col(|ui| { ui.label(RichText::new("大小").strong().size(12.0).color(pal.text)); });
                h.col(|ui| { ui.label(RichText::new("权限").strong().size(12.0).color(pal.text)); });
                h.col(|ui| { ui.label(RichText::new("操作").strong().size(12.0).color(pal.text)); });
            })
            .body(|body| {
                body.rows(28.0, shown.len(), |mut row| {
                    let idx = row.index();
                    let entry = &shown[idx];
                    let is_sel = fs.selected_remote.contains(&entry.path);
                    row.set_selected(is_sel);
                    row.col(|ui| {
                        let mut chk = is_sel;
                        if ui.checkbox(&mut chk, "").changed() {
                            if chk {
                                fs.selected_remote.insert(entry.path.clone());
                                fs.last_remote_idx = Some(idx);
                            } else {
                                fs.selected_remote.remove(&entry.path);
                            }
                        }
                    });
                    row.col(|ui| {
                        let prefix = if entry.is_dir { "📁" } else { "📄" };
                        let r = ui
                            .add(
                                egui::Label::new(RichText::new(format!("{prefix} {}", entry.name)).size(12.0).color(if is_sel { pal.brand } else { pal.text }))
                                    .truncate()
                                    .selectable(false)
                                    .sense(egui::Sense::click()),
                            )
                            .on_hover_text(format!("{}\n（支持 Ctrl/Shift 多选、Ctrl+A 全选）", entry.name));
                        if r.hovered() {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                        if r.clicked() {
                            let mods = ui.input(|i| i.modifiers);
                            if mods.shift {
                                if let Some(anchor) = fs.last_remote_idx {
                                    let (s, e) = (anchor.min(idx), anchor.max(idx));
                                    if !mods.command {
                                        fs.selected_remote.clear();
                                    }
                                    for item in &shown[s..=e] {
                                        fs.selected_remote.insert(item.path.clone());
                                    }
                                } else {
                                    fs.selected_remote.insert(entry.path.clone());
                                    fs.last_remote_idx = Some(idx);
                                }
                            } else if mods.command {
                                if is_sel {
                                    fs.selected_remote.remove(&entry.path);
                                } else {
                                    fs.selected_remote.insert(entry.path.clone());
                                }
                                fs.last_remote_idx = Some(idx);
                            } else {
                                fs.selected_remote.clear();
                                fs.selected_remote.insert(entry.path.clone());
                                fs.last_remote_idx = Some(idx);
                            }
                        }
                        if r.double_clicked() {
                            if let Some(sid) = fs.fs_session_id.clone() {
                                if entry.is_dir {
                                    *fs_list_req = Some((fs.tab_id.clone(), sid, entry.path.clone()));
                                } else {
                                    *fs_read_req = Some((fs.tab_id.clone(), sid, entry.path.clone()));
                                }
                            }
                        }
                    });
                    row.col(|ui| {
                        ui.label(RichText::new(if entry.is_dir { "-".into() } else { format_bytes(entry.size) }).size(12.0).color(pal.text_muted));
                    });
                    row.col(|ui| {
                        ui.monospace(entry.permissions.map(format_permissions).unwrap_or_else(|| "---------".into()));
                    });
                    row.col(|ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            if !entry.is_dir {
                                if antd_button_sized(ui, "编辑", None, BtnKind::Default, 22.0, 11.0, 6.0, dark).clicked() {
                                    if let Some(sid) = fs.fs_session_id.clone() {
                                        *fs_read_req = Some((fs.tab_id.clone(), sid, entry.path.clone()));
                                    }
                                }
                                if antd_button_sized(ui, "下载", Some(Icon::Download), BtnKind::Default, 22.0, 11.0, 6.0, dark).clicked() {
                                    if let Some(sid) = fs.fs_session_id.clone() {
                                        if let Some(dst) = rfd::FileDialog::new().set_file_name(&entry.name).save_file() {
                                            download_req.push((sid, entry.path.clone(), dst.to_string_lossy().into_owned()));
                                        }
                                    }
                                }
                            }
                            if antd_button_sized(ui, "改名", None, BtnKind::Default, 22.0, 11.0, 6.0, dark).clicked() {
                                *rename_target = Some((fs.tab_id.clone(), entry.path.clone(), entry.name.clone()));
                            }
                            if is_sftp && antd_button_sized(ui, "权限", None, BtnKind::Default, 22.0, 11.0, 6.0, dark).clicked() {
                                let mode = entry.permissions.map(|m| format!("{:o}", m & 0o777)).unwrap_or_else(|| "755".into());
                                *chmod_target = Some((fs.tab_id.clone(), entry.path.clone(), mode));
                            }
                            if antd_trash_btn(ui, dark).on_hover_text("删除").clicked() {
                                *delete_target = Some((fs.tab_id.clone(), entry.path.clone(), entry.is_dir));
                            }
                        });
                    });
                });
            });
    }

    fn render_modals(&mut self, ctx: &egui::Context) {
        if self.host_form_open {
            let mut open = self.host_form_open;
            let mut do_save = false;
            let mut do_test = false;
            let mut trust_fp: Option<String> = None;
            egui::Window::new(if self.host_form.id.is_empty() { "新建远程主机" } else { "编辑远程主机" })
                .id(egui::Id::new("remote_host_form_modal"))
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .default_width(460.0)
                .min_width(440.0)
                .show(ctx, |ui| {
                    egui::Grid::new("remote_host_form_grid").num_columns(2).spacing([8.0, 6.0]).show(ui, |ui| {
                        ui.label("名称");
                        ui.text_edit_singleline(&mut self.host_form.name);
                        ui.end_row();

                        ui.label("分组");
                        let mut grp = self.host_form.group.clone().unwrap_or_default();
                        if ui.text_edit_singleline(&mut grp).changed() {
                            self.host_form.group = if grp.trim().is_empty() { None } else { Some(grp) };
                        }
                        ui.end_row();

                        ui.label("协议");
                        egui::ComboBox::from_id_salt("remote_proto_cb")
                            .selected_text(self.host_form.protocol.display_name())
                            .show_ui(ui, |ui| {
                                for p in RemoteProtocol::ALL {
                                    if ui.selectable_value(&mut self.host_form.protocol, *p, p.display_name()).changed() {
                                        self.host_form.port = p.default_port();
                                    }
                                }
                            });
                        ui.end_row();

                        ui.label("主机");
                        ui.text_edit_singleline(&mut self.host_form.host);
                        ui.end_row();

                        ui.label("端口");
                        ui.add(egui::DragValue::new(&mut self.host_form.port).range(1..=65535));
                        ui.end_row();

                        ui.label("认证方式");
                        egui::ComboBox::from_id_salt("remote_auth_cb")
                            .selected_text(match self.host_form.auth_mode {
                                RemoteAuthMode::Password => "密码",
                                RemoteAuthMode::PrivateKey => "SSH 私钥",
                                RemoteAuthMode::Anonymous => "匿名 (FTP)",
                            })
                            .show_ui(ui, |ui| {
                                ui.selectable_value(&mut self.host_form.auth_mode, RemoteAuthMode::Password, "密码");
                                if self.host_form.protocol.is_ssh_based() {
                                    ui.selectable_value(&mut self.host_form.auth_mode, RemoteAuthMode::PrivateKey, "SSH 私钥");
                                } else {
                                    ui.selectable_value(&mut self.host_form.auth_mode, RemoteAuthMode::Anonymous, "匿名 (FTP)");
                                }
                            });
                        ui.end_row();

                        ui.label("用户名");
                        ui.text_edit_singleline(&mut self.host_form.username);
                        ui.end_row();

                        if self.host_form.auth_mode == RemoteAuthMode::Password {
                            ui.label("密码");
                            let mut pw = self.host_form.password.clone().unwrap_or_default();
                            if ui.add(egui::TextEdit::singleline(&mut pw).password(true)).changed() {
                                self.host_form.password = if pw.is_empty() { None } else { Some(pw) };
                            }
                            ui.end_row();
                        } else if self.host_form.auth_mode == RemoteAuthMode::PrivateKey {
                            ui.label("私钥路径");
                            let mut kp = self.host_form.private_key_path.clone().unwrap_or_default();
                            if ui.text_edit_singleline(&mut kp).changed() {
                                self.host_form.private_key_path = if kp.trim().is_empty() { None } else { Some(kp) };
                            }
                            ui.end_row();
                            ui.label("私钥口令");
                            let mut pp = self.host_form.passphrase.clone().unwrap_or_default();
                            if ui.add(egui::TextEdit::singleline(&mut pp).password(true)).changed() {
                                self.host_form.passphrase = if pp.is_empty() { None } else { Some(pp) };
                            }
                            ui.end_row();
                        }

                        ui.label("环境标签");
                        egui::ComboBox::from_id_salt("remote_env_cb")
                            .selected_text(self.host_form.environment.map(|e| e.label()).unwrap_or("无"))
                            .show_ui(ui, |ui| {
                                ui.selectable_value(&mut self.host_form.environment, None, "无");
                                for env in [
                                    EnvironmentTag::Prod,
                                    EnvironmentTag::Staging,
                                    EnvironmentTag::Test,
                                    EnvironmentTag::Dev,
                                    EnvironmentTag::Local,
                                ] {
                                    ui.selectable_value(&mut self.host_form.environment, Some(env), env.label());
                                }
                            });
                        ui.end_row();

                        if self.host_form.protocol.is_ftp_based() {
                            ui.label("被动模式");
                            ui.checkbox(&mut self.host_form.ftp_passive, "启用 PASV");
                            ui.end_row();
                        }
                    });
                    if let Some((ok, ref msg)) = self.host_form_test_msg {
                        ui.colored_label(
                            if ok { Color32::from_rgb(22, 163, 74) } else { Color32::from_rgb(220, 38, 38) },
                            msg,
                        );
                        if !ok {
                            if let Some(ref fp) = self.host_form_pending_fp {
                                if ui.small_button("信任此指纹并重新测试").clicked() {
                                    trust_fp = Some(fp.clone());
                                }
                            }
                        }
                    }
                    ui.separator();
                    ui.horizontal(|ui| {
                        if ui.button("测试连接").clicked() {
                            do_test = true;
                        }
                        if ui.button("保存").clicked() {
                            do_save = true;
                        }
                    });
                });
            self.host_form_open = open;
            if let Some(fp) = trust_fp {
                self.host_form.known_host_fingerprint = Some(fp);
                self.host_form_pending_fp = None;
                do_test = true;
            }
            if do_test {
                let mgr = Arc::clone(&self.manager);
                let tx = self.tx.clone();
                let profile = self.host_form.clone();
                self.host_form_test_msg = Some((true, "测试中...".into()));
                self.host_form_pending_fp = None;
                self.rt.spawn(async move {
                    let (ok, message, host_fingerprint) = match mgr.test_host(&profile, None).await {
                        Ok(r) => (r.ok, r.message, r.host_fingerprint),
                        Err(RemoteError::HostKeyMismatch { actual, expected: None, .. }) => (
                            false,
                            format!("首次连接：检测到主机指纹 {actual}，请确认后点击「信任此指纹并重新测试」。"),
                            Some(actual),
                        ),
                        Err(RemoteError::HostKeyMismatch { actual, expected: Some(exp), .. }) => (
                            false,
                            format!("⚠ 主机指纹已变更！\n已记录: {exp}\n当前值: {actual}"),
                            Some(actual),
                        ),
                        Err(e) => (false, e.to_string(), None),
                    };
                    let _ = tx.send(NativeRemoteEvent::TestDone {
                        ok,
                        message,
                        host_fingerprint,
                    });
                });
            }
            if do_save {
                if let Ok(store) = LocalStore::open(LocalStore::default_dir()) {
                    let _ = store.upsert_remote_host(self.host_form.clone());
                }
                self.reload_storage();
                self.host_form_open = false;
            }
        }

        if let Some(confirm) = self.host_key_confirm.take() {
            let mut keep = true;
            let mut trust = false;
            egui::Window::new(if confirm.expected.is_some() {
                "⚠ 警告：SSH 主机指纹已变更"
            } else {
                "确认 SSH 主机指纹"
            })
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .collapsible(false)
            .resizable(false)
            .show(ctx, |ui| {
                if let Some(ref exp) = confirm.expected {
                    ui.colored_label(Color32::from_rgb(220, 38, 38), "服务器公钥与本地记录不一致！");
                    ui.monospace(format!("已记录: {exp}"));
                }
                ui.label(format!("主机: {}:{} ({})", confirm.host, confirm.port, confirm.key_type));
                ui.monospace(format!("当前值: {}", confirm.actual));
                ui.horizontal(|ui| {
                    if ui.button("信任并连接").clicked() {
                        trust = true;
                        keep = false;
                    }
                    if ui.button("取消").clicked() {
                        keep = false;
                    }
                });
            });
            if trust {
                if let Ok(store) = LocalStore::open(LocalStore::default_dir()) {
                    let _ = store.update_remote_host_fingerprint(&confirm.profile_id, confirm.actual.clone());
                }
                if let Some(host) = self.hosts.iter().find(|h| h.id == confirm.profile_id).cloned() {
                    if confirm.is_ssh {
                        self.spawn_ssh_connect(confirm.tab_id, host, 100, 30, Some(confirm.actual));
                    } else {
                        self.spawn_fs_connect(confirm.tab_id, host, None, Some(confirm.actual));
                    }
                }
            } else if keep {
                self.host_key_confirm = Some(confirm);
            }
        }

        if let Some((tab_id, mut name)) = self.mkdir_target.take() {
            let mut keep = true;
            let mut ok = false;
            egui::Window::new("新建目录").id(egui::Id::new("remote_mkdir_modal")).anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0]).collapsible(false).resizable(false).show(ctx, |ui| {
                ui.text_edit_singleline(&mut name);
                ui.horizontal(|ui| {
                    if ui.button("确定").clicked() { ok = true; keep = false; }
                    if ui.button("取消").clicked() { keep = false; }
                });
            });
            if ok && !name.trim().is_empty() {
                if let Some((sid, cwd)) = self.find_fs_ctx(&tab_id) {
                    let full = join_remote_path(&cwd, name.trim());
                    let mgr = Arc::clone(&self.manager);
                    let tx = self.tx.clone();
                    self.audit(AUDIT_FS_MKDIR, &full, "started");
                    self.rt.spawn(async move {
                        let msg = mgr.fs_mkdir(&sid, &full).await.map(|_| format!("已创建目录 {full}")).map_err(|e| e.to_string());
                        let _ = tx.send(NativeRemoteEvent::FsOpDone { tab_id, message: msg });
                    });
                }
            } else if keep {
                self.mkdir_target = Some((tab_id, name));
            }
        }

        if let Some((tab_id, old_path, mut new_name)) = self.rename_target.take() {
            let mut keep = true;
            let mut ok = false;
            egui::Window::new("重命名").id(egui::Id::new("remote_rename_modal")).anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0]).collapsible(false).resizable(false).show(ctx, |ui| {
                ui.text_edit_singleline(&mut new_name);
                ui.horizontal(|ui| {
                    if ui.button("确定").clicked() { ok = true; keep = false; }
                    if ui.button("取消").clicked() { keep = false; }
                });
            });
            if ok && !new_name.trim().is_empty() {
                if let Some((sid, _)) = self.find_fs_ctx(&tab_id) {
                    let new_path = join_remote_path(&parent_remote_path(&old_path), new_name.trim());
                    let mgr = Arc::clone(&self.manager);
                    let tx = self.tx.clone();
                    self.audit(AUDIT_FS_RENAME, &format!("{old_path} -> {new_path}"), "started");
                    self.rt.spawn(async move {
                        let msg = mgr.fs_rename(&sid, &old_path, &new_path).await.map(|_| "已重命名".into()).map_err(|e| e.to_string());
                        let _ = tx.send(NativeRemoteEvent::FsOpDone { tab_id, message: msg });
                    });
                }
            } else if keep {
                self.rename_target = Some((tab_id, old_path, new_name));
            }
        }

        if let Some((tab_id, path, mut mode_str)) = self.chmod_target.take() {
            let mut keep = true;
            let mut ok = false;
            egui::Window::new("修改权限 (八进制)").id(egui::Id::new("remote_chmod_modal")).anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0]).collapsible(false).resizable(false).show(ctx, |ui| {
                ui.text_edit_singleline(&mut mode_str);
                ui.horizontal(|ui| {
                    if ui.button("确定").clicked() { ok = true; keep = false; }
                    if ui.button("取消").clicked() { keep = false; }
                });
            });
            if ok {
                if let (Some((sid, _)), Ok(mode)) = (self.find_fs_ctx(&tab_id), u32::from_str_radix(mode_str.trim(), 8)) {
                    let mgr = Arc::clone(&self.manager);
                    let tx = self.tx.clone();
                    self.audit(AUDIT_FS_CHMOD, &format!("{path} ({mode:o})"), "started");
                    self.rt.spawn(async move {
                        let msg = mgr.fs_chmod(&sid, &path, mode).await.map(|_| "已修改权限".into()).map_err(|e| e.to_string());
                        let _ = tx.send(NativeRemoteEvent::FsOpDone { tab_id, message: msg });
                    });
                }
            } else if keep {
                self.chmod_target = Some((tab_id, path, mode_str));
            }
        }

        if let Some((tab_id, path, is_dir)) = self.delete_target.take() {
            let mut keep = true;
            let mut ok = false;
            egui::Window::new(if is_dir { "确认递归删除目录" } else { "确认删除文件" }).id(egui::Id::new("remote_delete_modal")).anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0]).collapsible(false).resizable(false).show(ctx, |ui| {
                ui.label(format!("确定要删除 {path} 吗？"));
                ui.horizontal(|ui| {
                    if ui.button("删除").clicked() { ok = true; keep = false; }
                    if ui.button("取消").clicked() { keep = false; }
                });
            });
            if ok {
                if let Some((sid, _)) = self.find_fs_ctx(&tab_id) {
                    let mgr = Arc::clone(&self.manager);
                    let tx = self.tx.clone();
                    self.audit(AUDIT_FS_DELETE, &path, "started");
                    self.rt.spawn(async move {
                        let msg = mgr.fs_remove(&sid, &path, is_dir).await.map(|_| "已删除".into()).map_err(|e| e.to_string());
                        let _ = tx.send(NativeRemoteEvent::FsOpDone { tab_id, message: msg });
                    });
                }
            } else if keep {
                self.delete_target = Some((tab_id, path, is_dir));
            }
        }
    }

    fn find_fs_ctx(&self, tab_id: &str) -> Option<(String, String)> {
        self.tabs.iter().find_map(|t| match t {
            NativeRemoteTab::Fs(f) if f.tab_id == tab_id => {
                f.fs_session_id.clone().map(|sid| (sid, f.cwd.clone()))
            }
            _ => None,
        })
    }

    fn close_tab(&mut self, tab_id: &str) {
        if let Some(pos) = self.tabs.iter().position(|t| t.id() == tab_id) {
            let removed = self.tabs.remove(pos);
            let mgr = Arc::clone(&self.manager);
            match removed {
                NativeRemoteTab::Ssh(t) => {
                    if let Some(sid) = t.session_id {
                        self.audit(AUDIT_SSH_DISCONNECT, &t.title, "success");
                        self.rt.spawn(async move { mgr.ssh_close(&sid).await });
                    }
                }
                NativeRemoteTab::Fs(f) => {
                    if let Some(sid) = f.fs_session_id {
                        self.rt.spawn(async move { mgr.fs_close(&sid).await });
                    }
                }
                NativeRemoteTab::Editor(_) => {}
            }
            if self.active_tab_id.as_deref() == Some(tab_id) {
                self.active_tab_id = self.tabs.get(pos.min(self.tabs.len().saturating_sub(1))).map(|t| t.id().to_string());
            }
        }
    }

    fn start_upload(&self, fs_session_id: String, local_path: String, remote_path: String) {
        let mgr = Arc::clone(&self.manager);
        let tx = self.tx.clone();
        self.audit(AUDIT_FS_UPLOAD, &format!("{local_path} -> {remote_path}"), "started");
        self.rt.spawn(async move {
            let _ = mgr
                .start_upload(
                    fs_session_id,
                    local_path,
                    remote_path,
                    Arc::new(move |p| {
                        let _ = tx.send(NativeRemoteEvent::Transfer(p));
                    }),
                )
                .await;
        });
    }

    fn start_upload_dir(&self, fs_session_id: String, local_dir: String, remote_dir: String) {
        let mgr = Arc::clone(&self.manager);
        let tx = self.tx.clone();
        self.audit(AUDIT_FS_UPLOAD, &format!("{local_dir} -> {remote_dir} (dir)"), "started");
        self.rt.spawn(async move {
            let _ = mgr
                .start_upload_dir(
                    fs_session_id,
                    local_dir,
                    remote_dir,
                    Arc::new(move |p| {
                        let _ = tx.send(NativeRemoteEvent::Transfer(p));
                    }),
                )
                .await;
        });
    }

    fn start_download(&self, fs_session_id: String, remote_path: String, local_path: String) {
        let mgr = Arc::clone(&self.manager);
        let tx = self.tx.clone();
        self.audit(AUDIT_FS_DOWNLOAD, &format!("{remote_path} -> {local_path}"), "started");
        self.rt.spawn(async move {
            let _ = mgr
                .start_download(
                    fs_session_id,
                    remote_path,
                    local_path,
                    Arc::new(move |p| {
                        let _ = tx.send(NativeRemoteEvent::Transfer(p));
                    }),
                )
                .await;
        });
    }
}

fn default_local_dir() -> String {
    std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .unwrap_or_else(|_| ".".into())
}

fn read_local_dir(dir: &str) -> Vec<(String, String, bool, u64)> {
    let mut out = Vec::new();
    if let Ok(rd) = std::fs::read_dir(dir) {
        for entry in rd.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let path = entry.path();
            let meta = entry.metadata().ok();
            let is_dir = meta.as_ref().map(|m| m.is_dir()).unwrap_or(false);
            let size = meta.as_ref().map(|m| m.len()).unwrap_or(0);
            out.push((name, path.to_string_lossy().into_owned(), is_dir, size));
        }
    }
    out.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase())));
    out
}

fn format_bytes(bytes: u64) -> String {
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let units = ["KB", "MB", "GB", "TB"];
    let mut val = bytes as f64 / 1024.0;
    let mut i = 0;
    while val >= 1024.0 && i < units.len() - 1 {
        val /= 1024.0;
        i += 1;
    }
    if val >= 100.0 {
        format!("{val:.0} {}", units[i])
    } else {
        format!("{val:.1} {}", units[i])
    }
}
