//! Tauri IPC commands exposing `remote-core` and `storage-core::remote` directly to the WebView
//! without passing through the Node sidecar.

use std::sync::Arc;

use remote_core::{
    RemoteError, RemoteErrorPayload, RemoteFsClient, RemoteSessionManager, SshOutputChunk,
    SshTestResult, TransferProgress, WEB_TEXT_EDIT_LIMIT_BYTES,
};
use storage_core::remote::{
    RemoteHostProfile, RemoteProtocol, RemoteSnippet, AUDIT_CATEGORY_REMOTE, AUDIT_FS_CHMOD,
    AUDIT_FS_DELETE, AUDIT_FS_DOWNLOAD, AUDIT_FS_MKDIR, AUDIT_FS_RENAME, AUDIT_FS_UPLOAD,
    AUDIT_FS_WRITE_TEXT, AUDIT_SSH_CONNECT, AUDIT_SSH_DISCONNECT,
};
use storage_core::LocalStore;
use tauri::ipc::Channel;
use tauri::State;

pub struct RemoteState {
    pub manager: Arc<RemoteSessionManager>,
}

impl Default for RemoteState {
    fn default() -> Self {
        Self::new()
    }
}

impl RemoteState {
    pub fn new() -> Self {
        Self {
            manager: Arc::new(RemoteSessionManager::new()),
        }
    }
}

fn open_store() -> Result<LocalStore, String> {
    LocalStore::open(LocalStore::default_dir()).map_err(|e| format!("打开本地存储失败: {e}"))
}

fn err_to_json(err: RemoteError) -> String {
    let payload: RemoteErrorPayload = err.to_payload();
    serde_json::to_string(&payload).unwrap_or_else(|_| payload.message)
}

fn audit(action: &str, detail: &str, outcome: &str) {
    if let Ok(store) = open_store() {
        let _ = store.append_audit(AUDIT_CATEGORY_REMOTE, action, detail, outcome);
    }
}

#[tauri::command]
pub fn remote_hosts_list() -> Result<Vec<RemoteHostProfile>, String> {
    open_store()?.load_remote_hosts().map_err(|e| e.to_string())
}

#[tauri::command]
pub fn remote_hosts_save(profile: RemoteHostProfile) -> Result<RemoteHostProfile, String> {
    open_store()?
        .upsert_remote_host(profile)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn remote_hosts_delete(id: String) -> Result<bool, String> {
    open_store()?
        .delete_remote_host(&id)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn remote_hosts_trust_fingerprint(id: String, fingerprint: String) -> Result<(), String> {
    open_store()?
        .update_remote_host_fingerprint(&id, fingerprint)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn remote_snippets_list() -> Result<Vec<RemoteSnippet>, String> {
    open_store()?
        .load_remote_snippets()
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn remote_snippets_save(snippet: RemoteSnippet) -> Result<RemoteSnippet, String> {
    open_store()?
        .upsert_remote_snippet(snippet)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn remote_snippets_delete(id: String) -> Result<bool, String> {
    open_store()?
        .delete_remote_snippet(&id)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn remote_host_test(
    state: State<'_, RemoteState>,
    mut profile: RemoteHostProfile,
    accept_fingerprint: Option<String>,
) -> Result<SshTestResult, String> {
    // When testing an edited host whose password was left blank, load stored secrets.
    if !profile.id.trim().is_empty() {
        if let Ok(store) = open_store() {
            if let Ok(hosts) = store.load_remote_hosts() {
                if let Some(existing) = hosts.into_iter().find(|h| h.id == profile.id) {
                    if profile.password.as_deref().is_none_or(|s| s.is_empty()) {
                        profile.password = existing.password;
                    }
                    if profile.private_key_pem.as_deref().is_none_or(|s| s.is_empty()) {
                        profile.private_key_pem = existing.private_key_pem;
                    }
                    if profile.passphrase.as_deref().is_none_or(|s| s.is_empty()) {
                        profile.passphrase = existing.passphrase;
                    }
                    if profile.known_host_fingerprint.is_none() {
                        profile.known_host_fingerprint = existing.known_host_fingerprint;
                    }
                }
            }
        }
    }
    state
        .manager
        .test_host(&profile, accept_fingerprint.as_deref())
        .await
        .map_err(err_to_json)
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenSshResponse {
    pub session_id: String,
    pub host_fingerprint: String,
}

#[tauri::command]
pub async fn remote_ssh_open(
    state: State<'_, RemoteState>,
    profile_id: String,
    cols: u16,
    rows: u16,
    accept_fingerprint: Option<String>,
    on_output: Channel<SshOutputChunk>,
) -> Result<OpenSshResponse, String> {
    let store = open_store()?;
    let hosts = store.load_remote_hosts().map_err(|e| e.to_string())?;
    let profile = hosts
        .into_iter()
        .find(|h| h.id == profile_id)
        .ok_or_else(|| format!("未找到远程主机配置: {profile_id}"))?;
    if profile.protocol != RemoteProtocol::Ssh {
        return Err(err_to_json(RemoteError::Protocol(
            "仅 SSH 协议主机支持打开交互式终端".into(),
        )));
    }

    let (tx, mut rx) = tokio::sync::mpsc::channel::<SshOutputChunk>(128);
    let endpoint = profile.endpoint_label();
    let (session_id, fp) = state
        .manager
        .open_ssh(&profile, cols, rows, accept_fingerprint.as_deref(), tx)
        .await
        .map_err(|e| {
            audit(AUDIT_SSH_CONNECT, &endpoint, "failed");
            err_to_json(e)
        })?;

    if !fp.is_empty() && accept_fingerprint.is_some() {
        let _ = store.update_remote_host_fingerprint(&profile.id, fp.clone());
    }
    audit(AUDIT_SSH_CONNECT, &endpoint, "success");

    tauri::async_runtime::spawn(async move {
        while let Some(chunk) = rx.recv().await {
            if on_output.send(chunk).is_err() {
                break;
            }
        }
    });

    Ok(OpenSshResponse {
        session_id,
        host_fingerprint: fp,
    })
}

#[tauri::command]
pub async fn remote_ssh_write(
    state: State<'_, RemoteState>,
    session_id: String,
    data: Vec<u8>,
) -> Result<(), String> {
    state
        .manager
        .ssh_write(&session_id, data)
        .await
        .map_err(err_to_json)
}

#[tauri::command]
pub async fn remote_ssh_resize(
    state: State<'_, RemoteState>,
    session_id: String,
    cols: u16,
    rows: u16,
) -> Result<(), String> {
    state
        .manager
        .ssh_resize(&session_id, cols, rows)
        .await
        .map_err(err_to_json)
}

#[tauri::command]
pub async fn remote_ssh_close(
    state: State<'_, RemoteState>,
    session_id: String,
) -> Result<(), String> {
    state.manager.ssh_close(&session_id).await;
    audit(AUDIT_SSH_DISCONNECT, &session_id, "success");
    Ok(())
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenFsResponse {
    pub fs_session_id: String,
    pub initial_dir: String,
    pub host_fingerprint: Option<String>,
}

#[tauri::command]
pub async fn remote_fs_open(
    state: State<'_, RemoteState>,
    profile_id: Option<String>,
    from_ssh_session_id: Option<String>,
    accept_fingerprint: Option<String>,
) -> Result<OpenFsResponse, String> {
    if let Some(ssh_id) = from_ssh_session_id.filter(|s| !s.trim().is_empty()) {
        let (fs_session_id, initial_dir) = state
            .manager
            .open_sftp_from_ssh(&ssh_id)
            .await
            .map_err(err_to_json)?;
        return Ok(OpenFsResponse {
            fs_session_id,
            initial_dir,
            host_fingerprint: None,
        });
    }

    let pid = profile_id
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| "缺少 profileId 或 fromSshSessionId".to_string())?;
    let store = open_store()?;
    let hosts = store.load_remote_hosts().map_err(|e| e.to_string())?;
    let profile = hosts
        .into_iter()
        .find(|h| h.id == pid)
        .ok_or_else(|| format!("未找到远程主机配置: {pid}"))?;
    let (fs_session_id, initial_dir, fp) = state
        .manager
        .open_fs(&profile, accept_fingerprint.as_deref())
        .await
        .map_err(err_to_json)?;

    if let Some(ref f) = fp {
        if accept_fingerprint.is_some() {
            let _ = store.update_remote_host_fingerprint(&profile.id, f.clone());
        }
    }
    Ok(OpenFsResponse {
        fs_session_id,
        initial_dir,
        host_fingerprint: fp,
    })
}

#[tauri::command]
pub async fn remote_fs_close(
    state: State<'_, RemoteState>,
    fs_session_id: String,
) -> Result<(), String> {
    state.manager.fs_close(&fs_session_id).await;
    Ok(())
}

#[tauri::command]
pub async fn remote_fs_list(
    state: State<'_, RemoteState>,
    fs_session_id: String,
    path: String,
) -> Result<Vec<remote_core::RemoteEntry>, String> {
    state
        .manager
        .fs_list(&fs_session_id, &path)
        .await
        .map_err(err_to_json)
}

#[tauri::command]
pub async fn remote_fs_mkdir(
    state: State<'_, RemoteState>,
    fs_session_id: String,
    path: String,
) -> Result<(), String> {
    let res = state
        .manager
        .fs_mkdir(&fs_session_id, &path)
        .await
        .map_err(err_to_json);
    audit(AUDIT_FS_MKDIR, &path, if res.is_ok() { "success" } else { "failed" });
    res
}

#[tauri::command]
pub async fn remote_fs_rename(
    state: State<'_, RemoteState>,
    fs_session_id: String,
    from: String,
    to: String,
) -> Result<(), String> {
    let res = state
        .manager
        .fs_rename(&fs_session_id, &from, &to)
        .await
        .map_err(err_to_json);
    audit(
        AUDIT_FS_RENAME,
        &format!("{from} -> {to}"),
        if res.is_ok() { "success" } else { "failed" },
    );
    res
}

#[tauri::command]
pub async fn remote_fs_remove(
    state: State<'_, RemoteState>,
    fs_session_id: String,
    path: String,
    is_dir: bool,
) -> Result<(), String> {
    let res = state
        .manager
        .fs_remove(&fs_session_id, &path, is_dir)
        .await
        .map_err(err_to_json);
    audit(AUDIT_FS_DELETE, &path, if res.is_ok() { "success" } else { "failed" });
    res
}

#[tauri::command]
pub async fn remote_fs_chmod(
    state: State<'_, RemoteState>,
    fs_session_id: String,
    path: String,
    mode: u32,
) -> Result<(), String> {
    let res = state
        .manager
        .fs_chmod(&fs_session_id, &path, mode)
        .await
        .map_err(err_to_json);
    audit(
        AUDIT_FS_CHMOD,
        &format!("{path} ({mode:o})"),
        if res.is_ok() { "success" } else { "failed" },
    );
    res
}

#[tauri::command]
pub async fn remote_fs_read_text(
    state: State<'_, RemoteState>,
    fs_session_id: String,
    path: String,
) -> Result<String, String> {
    state
        .manager
        .fs_read_text(&fs_session_id, &path, WEB_TEXT_EDIT_LIMIT_BYTES)
        .await
        .map_err(err_to_json)
}

#[tauri::command]
pub async fn remote_fs_write_text(
    state: State<'_, RemoteState>,
    fs_session_id: String,
    path: String,
    content: String,
) -> Result<(), String> {
    let res = state
        .manager
        .fs_write_text(&fs_session_id, &path, &content)
        .await
        .map_err(err_to_json);
    audit(AUDIT_FS_WRITE_TEXT, &path, if res.is_ok() { "success" } else { "failed" });
    res
}

#[tauri::command]
pub async fn remote_fs_upload(
    state: State<'_, RemoteState>,
    fs_session_id: String,
    local_path: String,
    remote_path: String,
    on_progress: Channel<TransferProgress>,
) -> Result<String, String> {
    audit(AUDIT_FS_UPLOAD, &format!("{local_path} -> {remote_path}"), "started");
    let mgr = Arc::clone(&state.manager);
    mgr.start_upload(
        fs_session_id,
        local_path,
        remote_path,
        Arc::new(move |p| {
            let _ = on_progress.send(p);
        }),
    )
    .await
    .map_err(err_to_json)
}

#[tauri::command]
pub async fn remote_fs_upload_dir(
    state: State<'_, RemoteState>,
    fs_session_id: String,
    local_dir: String,
    remote_dir: String,
    on_progress: Channel<TransferProgress>,
) -> Result<String, String> {
    audit(AUDIT_FS_UPLOAD, &format!("{local_dir} -> {remote_dir} (dir)"), "started");
    let mgr = Arc::clone(&state.manager);
    mgr.start_upload_dir(
        fs_session_id,
        local_dir,
        remote_dir,
        Arc::new(move |p| {
            let _ = on_progress.send(p);
        }),
    )
    .await
    .map_err(err_to_json)
}

#[tauri::command]
pub async fn remote_fs_download(
    state: State<'_, RemoteState>,
    fs_session_id: String,
    remote_path: String,
    local_path: String,
    on_progress: Channel<TransferProgress>,
) -> Result<String, String> {
    audit(AUDIT_FS_DOWNLOAD, &format!("{remote_path} -> {local_path}"), "started");
    let mgr = Arc::clone(&state.manager);
    mgr.start_download(
        fs_session_id,
        remote_path,
        local_path,
        Arc::new(move |p| {
            let _ = on_progress.send(p);
        }),
    )
    .await
    .map_err(err_to_json)
}

#[tauri::command]
pub async fn remote_fs_cancel_transfer(
    state: State<'_, RemoteState>,
    transfer_id: String,
) -> Result<bool, String> {
    Ok(state.manager.cancel_transfer(&transfer_id).await)
}

/// Guard to ensure `RemoteFsClient` import stays used if trait methods are needed.
#[allow(dead_code)]
fn _assert_trait_obj(_: &dyn RemoteFsClient) {}
