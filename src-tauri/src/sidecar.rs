//! Correlates requests, replies, progress events and native-dialog requests
//! over the Node sidecar's newline-delimited JSON pipe.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

use serde::Deserialize;
use serde_json::{json, value::RawValue, Value};
use tauri::ipc::InvokeResponseBody;
use tauri::{AppHandle, Emitter};

use crate::desktop_dialog::{self, DialogKind, DialogOptions};
use crate::dpapi;

#[derive(Deserialize)]
struct Message<'a> {
    id: Option<u64>,
    ok: Option<bool>,
    // Borrow the validated JSON fragment. Replies need no intermediate Value
    // tree or second serialization before Tauri transmits them to WebView2.
    #[serde(borrow)]
    value: Option<&'a RawValue>,
    error: Option<String>,
    event: Option<String>,
    payload: Option<Value>,
    #[serde(rename = "hostRequest")]
    host_request: Option<u64>,
    kind: Option<String>,
    options: Option<DialogOptions>,
    data: Option<String>,
}

type Reply = Result<InvokeResponseBody, String>;
const MAX_PENDING_REQUESTS: usize = 128;

enum PendingReply {
    Startup(mpsc::Sender<Reply>),
    Command(tauri::async_runtime::Sender<Reply>),
}

impl PendingReply {
    fn send(self, reply: Reply) {
        match self {
            Self::Startup(sender) => { let _ = sender.send(reply); }
            Self::Command(sender) => { let _ = sender.try_send(reply); }
        }
    }
}

#[derive(Default)]
struct Transport {
    input: Option<mpsc::Sender<Value>>,
    next_id: u64,
    pending: HashMap<u64, PendingReply>,
    last_stderr: String,
}

impl Transport {
    fn write(&mut self, message: Value) -> Result<(), String> {
        let input = match self.input.as_ref() {
            Some(input) => input,
            None => {
                let detail = self.last_stderr.trim();
                return Err(if detail.is_empty() {
                    "服务进程已退出，请重启应用后重试。".into()
                } else {
                    format!("服务进程已退出（{detail}），请重启应用后重试。")
                });
            }
        };
        if input.send(message).is_err() {
            self.close();
            return Err("服务进程输入已关闭。".into());
        }
        Ok(())
    }

    fn record_stderr(&mut self, line: &str) {
        let trimmed = line.trim();
        if trimmed.is_empty() { return; }
        if !self.last_stderr.is_empty() {
            self.last_stderr.push_str(" | ");
        }
        self.last_stderr.push_str(trimmed);
        if self.last_stderr.len() > 600 {
            let mut start = self.last_stderr.len() - 600;
            while start < self.last_stderr.len() && !self.last_stderr.is_char_boundary(start) {
                start += 1;
            }
            self.last_stderr.drain(..start);
        }
    }

    fn close(&mut self) {
        self.input.take();
        self.pending.clear();
    }
}

pub struct Sidecar {
    transport: Arc<Mutex<Transport>>,
}

impl Sidecar {
    pub fn spawn(mut command: Command, app: AppHandle) -> Result<Self, String> {
        #[cfg(windows)]
        {
            // Keep the IPC pipes and start node.exe without any console window flash.
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
            .spawn().map_err(|error| format!("无法启动服务进程：{error}"))?;
        let stdout = child.stdout.take().ok_or("服务进程没有标准输出。")?;
        let stderr = child.stderr.take();
        let mut stdin = child.stdin.take().ok_or("服务进程没有标准输入。")?;
        let (writer, requests) = mpsc::channel();
        let transport = Arc::new(Mutex::new(Transport { input: Some(writer), ..Transport::default() }));
        if let Some(stderr) = stderr {
            let err_transport = Arc::downgrade(&transport);
            std::thread::spawn(move || {
                let reader = BufReader::new(stderr);
                for line in reader.lines().map_while(Result::ok) {
                    log::warn!("[sidecar] {line}");
                    if let Some(transport) = err_transport.upgrade() {
                        if let Ok(mut guard) = transport.lock() {
                            guard.record_stderr(&line);
                        }
                    }
                }
            });
        }
        let output = Arc::downgrade(&transport);
        std::thread::spawn(move || {
            for message in requests {
                if !output.upgrade().and_then(|transport|
                    transport.lock().ok().map(|transport| transport.input.is_some())
                ).unwrap_or(false) {
                    break;
                }
                if writeln!(stdin, "{message}").and_then(|_| stdin.flush()).is_err() {
                    if let Some(transport) = output.upgrade() {
                        if let Ok(mut transport) = transport.lock() { transport.close(); }
                    }
                    break;
                }
            }
        });
        let incoming = transport.clone();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            let mut line = String::new();
            let mut last_gis_progress_emit: Option<Instant> = None;
            const PROGRESS_THROTTLE: Duration = Duration::from_millis(40);
            loop {
                if line.capacity() > 4 * 1024 * 1024 {
                    line = String::new();
                } else {
                    line.clear();
                }
                match reader.read_line(&mut line) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
                if line.trim().is_empty() { continue }
                let message = match serde_json::from_str::<Message>(&line) {
                    Ok(message) => message,
                    Err(error) => {
                        log::error!("Invalid sidecar response (ignored): {error}");
                        continue;
                    }
                };
                match (message.id, message.ok, message.event, message.host_request) {
                    (Some(id), Some(ok), None, None) => {
                        if let Ok(mut transport) = incoming.lock() {
                            if let Some(sender) = transport.pending.remove(&id) {
                                let reply = if ok {
                                    Ok(InvokeResponseBody::Json(
                                        message.value.map_or("null", RawValue::get).to_owned(),
                                    ))
                                } else {
                                    Err(message.error.unwrap_or_else(|| "服务进程返回未知错误。".into()))
                                };
                                sender.send(reply);
                            }
                        }
                    }
                    (None, None, Some(event), None) => {
                        let target = match event.as_str() {
                            "gis:progress" => {
                                // Throttle intermediate progress ticks to ~25fps to prevent
                                // WebView2 repaint storms while always forwarding 0% / 100% / terminal ticks.
                                let percent = message
                                    .payload
                                    .as_ref()
                                    .and_then(|p| p.get("percent"))
                                    .and_then(|v| v.as_f64());
                                let is_boundary = percent.map_or(true, |p| p <= 0.0 || p >= 100.0);
                                let now = Instant::now();
                                if !is_boundary {
                                    if let Some(prev) = last_gis_progress_emit {
                                        if now.duration_since(prev) < PROGRESS_THROTTLE {
                                            continue;
                                        }
                                    }
                                }
                                last_gis_progress_emit = Some(now);
                                "db-studio:gis-progress"
                            }
                            "ai:assistant:delta" => "db-studio:ai-delta",
                            "gis-agent:event" => "db-studio:gis-agent-event",
                            _ => continue,
                        };
                        let _ = app.emit_to("main", target, message.payload);
                    }
                    (None, None, None, Some(id)) => {
                        let Some(kind) = message.kind else {
                            log::error!("Invalid sidecar host request: missing kind");
                            break;
                        };
                        let outgoing = incoming.clone();
                        match kind.as_str() {
                            "dpapi-protect" | "dpapi-unprotect" => {
                                let Some(data) = message.data else {
                                    let _ = outgoing.lock().map(|mut t| t.write(json!({ "hostReply": id, "error": "Missing DPAPI data" })));
                                    continue;
                                };
                                let result = if kind == "dpapi-protect" {
                                    dpapi::protect_base64(&data)
                                } else {
                                    dpapi::unprotect_base64(&data)
                                };
                                let reply = match result {
                                    Ok(encoded) => json!({ "hostReply": id, "data": encoded }),
                                    Err(error) => json!({ "hostReply": id, "error": error }),
                                };
                                if let Ok(mut transport) = outgoing.lock() {
                                    if transport.write(reply).is_err() {
                                        transport.close();
                                    }
                                }
                            }
                            "dm8" => {
                                let Some(data) = message.data else {
                                    let _ = outgoing.lock().map(|mut t| t.write(json!({ "hostReply": id, "error": "Missing DM8 request payload" })));
                                    continue;
                                };
                                tauri::async_runtime::spawn(async move {
                                    let reply = match crate::dm8_commands::handle_host_request(&data).await {
                                        Ok(payload) => json!({ "hostReply": id, "data": payload }),
                                        Err(error) => json!({ "hostReply": id, "error": error }),
                                    };
                                    if let Ok(mut transport) = outgoing.lock() {
                                        if transport.write(reply).is_err() {
                                            transport.close();
                                        }
                                    }
                                });
                            }
                            "open" | "save" => {
                                let Some(options) = message.options else {
                                    log::error!("Invalid sidecar dialog request: missing options");
                                    break;
                                };
                                let dialog_kind = if kind == "save" { DialogKind::Save } else { DialogKind::Open };
                                desktop_dialog::select(&app, dialog_kind, options, move |result| {
                                    let reply = match result {
                                        Ok(paths) => json!({ "hostReply": id, "paths": paths }),
                                        Err(error) => json!({ "hostReply": id, "error": error }),
                                    };
                                    if let Ok(mut transport) = outgoing.lock() {
                                        if transport.write(reply).is_err() {
                                            transport.close();
                                        }
                                    }
                                });
                            }
                            other => {
                                log::error!("Unknown sidecar hostRequest kind: {other}");
                                let _ = outgoing.lock().map(|mut t| t.write(json!({ "hostReply": id, "error": format!("Unknown hostRequest kind: {other}") })));
                            }
                        }
                    }
                    _ => {
                        log::error!("Unrecognized sidecar message");
                        break;
                    }
                }
            }
            if let Ok(mut transport) = incoming.lock() { transport.close(); }
            let _ = child.wait();
        });
        Ok(Self { transport })
    }

    pub fn verify(&self) -> Result<(), String> {
        let (sender, receiver) = mpsc::channel();
        let id = self.send_request("sidecar:ping", Vec::new(), PendingReply::Startup(sender))?;
        let response = match receiver.recv_timeout(Duration::from_secs(15)) {
            Ok(reply) => reply,
            Err(mpsc::RecvTimeoutError::Disconnected) => Err("服务进程响应通道已断开。".into()),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if let Ok(mut transport) = self.transport.lock() {
                    transport.pending.remove(&id);
                }
                Err("数据库服务启动超时，请检查随包运行时及日志。".into())
            }
        };
        let reply: Value = response?
            .deserialize().map_err(|error| error.to_string())?;
        if reply.get("pong").and_then(Value::as_bool) == Some(true) {
            Ok(())
        } else {
            Err("服务进程未通过启动握手。".into())
        }
    }

    pub fn close(&self) {
        if let Ok(mut transport) = self.transport.lock() { transport.close(); }
    }

    fn send_request(&self, channel: &str, args: Vec<Value>, sender: PendingReply) -> Result<u64, String> {
        let mut transport = self.transport.lock().map_err(|_| "服务进程输入已损坏。")?;
        if transport.pending.len() >= MAX_PENDING_REQUESTS && channel != "database:query:cancel" {
            return Err("数据库服务请求过多，请等待已有请求完成。".into());
        }
        transport.next_id += 1;
        let id = transport.next_id;
        transport.pending.insert(id, sender);
        if let Err(error) = transport.write(json!({ "id": id, "channel": channel, "args": args })) {
            transport.pending.remove(&id);
            return Err(error);
        }
        Ok(id)
    }
}

/// Starts the sidecar.
///
/// Four ways to point at it, in order of precedence:
///
///   1. `DBSTUDIO_SIDECAR` — an explicit executable path. The development
///      flow sets this to a wrapper that runs the TypeScript source.
///   2. A bundled `sidecar/sidecar.exe` next to the application, for a
///      build that ships the sidecar as a native executable.
///   3. The bundled `sidecar/index.js` next to the application, run with
///      the `node` on PATH. This is the bundle the Windows package ships.
///   4. The workspace build of `apps/tauri-sidecar/dist/bundle/index.js`. This is
///      what the repository checkout uses.
pub fn sidecar_command(app_dir: &std::path::Path) -> Command {
    let mut command = match std::env::var("DBSTUDIO_SIDECAR") {
        Ok(path) if !path.trim().is_empty() => {
            let mut command = Command::new(path);
            command.current_dir(app_dir);
            command
        }
        _ => {
            let native = app_dir.join("sidecar").join(sidecar_exe_name());
            if native.exists() {
                let mut command = Command::new(&native);
                command.current_dir(app_dir);
                command
            } else {
                // The sidecar is a Node program. A package ships it as a
                // bundle next to the application; a checkout runs the
                // workspace build.
                let entry = app_dir
                    .join("sidecar")
                    .join("index.js")
                    .exists()
                    .then(|| app_dir.join("sidecar").join("index.js"))
                    .or_else(|| find_sidecar_entry(app_dir))
                    .or_else(workspace_sidecar_entry)
                    .unwrap_or_else(|| app_dir.join("sidecar").join("index.js"));
                // A Windows Server 2012 R2 package cannot rely on Node being
                // installed: every Node release newer than 18 refuses to run
                // on that kernel. The legacy bundle therefore carries its own
                // runtime next to the sidecar, and the PATH lookup is only the
                // fallback for a development checkout or a modern machine.
                let mut command = Command::new(bundled_node(app_dir));
                // Give the Node sidecar a generous V8 heap ceiling (4 GiB on 64-bit)
                // so large GIS datasets / GeoJSON previews never crash V8 with NameDictionary OOM.
                let has_heap_flag = std::env::var("NODE_OPTIONS")
                    .map(|v| v.contains("max-old-space-size"))
                    .unwrap_or(false);
                if !has_heap_flag {
                    command.arg("--max-old-space-size=4096");
                }
                command.arg(entry);
                command.current_dir(app_dir);
                command
            }
        }
    };
    // The sidecar is a Node program: keep its own environment clean so it
    // cannot pick up the shell's own DATABASE_URL and answer with the
    // wrong database.
    command.env_remove("DATABASE_URL");
    command.env_remove("DBSTUDIO_DATABASE_URL");
    command
}

/// Searches upwards from `start` for the sidecar build.
///
/// The application directory is the bundle's resource directory in a
/// packaged build and the crate's target directory in a checkout, so the
/// path cannot be derived from it directly.
fn find_sidecar_entry(start: &std::path::Path) -> Option<std::path::PathBuf> {
    let relative = std::path::Path::new("apps")
        .join("tauri-sidecar")
        .join("dist")
        .join("bundle")
        .join("index.js");
    let mut current = Some(start);
    for _ in 0..8 {
        let directory = current?;
        let candidate = directory.join(&relative);
        if candidate.exists() {
            return Some(candidate);
        }
        current = directory.parent();
    }
    None
}

/// The sidecar build inside the workspace this crate belongs to.
///
/// The build directory can live outside the repository (a shared
/// `CARGO_TARGET_DIR`), so the repository root cannot be found by walking
/// up from it; the manifest directory is known at compile time instead.
fn workspace_sidecar_entry() -> Option<std::path::PathBuf> {
    let candidate = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("apps")
        .join("tauri-sidecar")
        .join("dist")
        .join("bundle")
        .join("index.js");
    candidate.exists().then_some(candidate)
}

/// The sidecar executable name for this platform.
fn sidecar_exe_name() -> &'static str {
    if cfg!(windows) {
        "sidecar.exe"
    } else {
        "sidecar"
    }
}

/// The Node executable that runs the sidecar bundle.
///
/// The legacy Windows package ships its own Node 18 runtime, because that is
/// the last release line that runs on the Windows Server 2012 R2 kernel. The
/// file is staged next to the sidecar bundle by the release build, so it is
/// found before the `node` on PATH.
fn bundled_node(app_dir: &std::path::Path) -> std::path::PathBuf {
    let name = if cfg!(windows) { "node.exe" } else { "node" };
    for candidate in [app_dir.join("sidecar").join(name), app_dir.join("runtime").join(name)] {
        if candidate.is_file() {
            return candidate;
        }
    }
    std::path::PathBuf::from("node")
}

#[tauri::command]
pub async fn invoke_ipc(app: AppHandle, channel: String, args: Vec<Value>) -> Reply {
    crate::native_ipc::handle(&app, &channel, &args).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reply_keeps_the_wire_representation() {
        let incoming = r#"{"id":3,"ok":true,"value":{"rows":[{"amount":9007199254740993, "text":"\u6c34"}]}}"#;
        let message: Message<'_> = serde_json::from_str(incoming).unwrap();
        assert_eq!(message.id, Some(3));
        assert_eq!(message.ok, Some(true));
        assert_eq!(
            message.value.unwrap().get(),
            r#"{"rows":[{"amount":9007199254740993, "text":"\u6c34"}]}"#,
        );
    }

    #[test]
    fn null_and_missing_replies_serialize_as_null() {
        for line in [r#"{"id":3,"ok":true,"value":null}"#, r#"{"id":3,"ok":true}"#] {
            let message: Message<'_> = serde_json::from_str(line).unwrap();
            assert_eq!(message.value.map_or("null", RawValue::get), "null");
        }
    }
}
