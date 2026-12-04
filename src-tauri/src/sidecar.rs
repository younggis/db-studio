//! Bridge to the Node sidecar.
//!
//! The desktop's business logic lives in `@db-studio/core`, written in
//! TypeScript. The Tauri shell does not reimplement it: it starts the Node
//! sidecar as a child process and forwards IPC calls to it over a pipe.
//!
//! The framing is one JSON object per line in each direction. A length
//! prefix would need the total size up front, which a pipe does not give;
//! a newline does, because no IPC payload may contain a raw newline
//! (`JSON.stringify` escapes them).

use std::io::{BufRead, BufReader, Write};
use std::process::{ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{mpsc::Receiver, Mutex};

use serde::Deserialize;
use tauri::State;

/// A sidecar response. `ok: false` carries the error message the renderer
/// shows; the Electron preload rejects with the same text.
#[derive(Debug, Deserialize)]
struct SidecarResponse {
    ok: bool,
    #[serde(default)]
    value: Option<serde_json::Value>,
    #[serde(default)]
    error: Option<String>,
}

/// The pipe is a single request/response channel: the write lock is held
/// from sending the request until its response arrives, so two concurrent
/// calls cannot interleave and attribute a response to the wrong request.
type Pipe = Mutex<(Option<ChildStdin>, Receiver<Option<serde_json::Value>>)>;

/// Owns the sidecar process and the pipe used to talk to it.
pub struct Sidecar {
    pipe: Pipe,
}

impl Sidecar {
    /// Starts the sidecar and begins draining its stdout.
    pub fn spawn(mut command: Command) -> Result<Sidecar, String> {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|error| format!("无法启动服务进程：{error}"))?;

        let stdout: ChildStdout = child
            .stdout
            .take()
            .ok_or_else(|| "服务进程没有标准输出。".to_string())?;
        let stdin: ChildStdin = child
            .stdin
            .take()
            .ok_or_else(|| "服务进程没有标准输入。".to_string())?;

        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let reader = BufReader::new(stdout);
            for line in reader.lines() {
                let Ok(line) = line else { break };
                if line.trim().is_empty() {
                    continue;
                }
                match serde_json::from_str::<SidecarResponse>(&line) {
                    Ok(response) => {
                        let payload = if response.ok {
                            response.value
                        } else {
                            Some(serde_json::json!({
                                "__error__": response.error.unwrap_or_else(|| "未知错误".to_string())
                            }))
                        };
                        let _ = sender.send(payload);
                    }
                    Err(error) => {
                        let _ = sender.send(Some(serde_json::json!({
                            "__error__": format!("服务进程响应无法解析：{error}")
                        })));
                    }
                }
            }
            // The sidecar closed: wake up anybody waiting on a response.
            let _ = sender.send(None);
        });

        Ok(Sidecar {
            pipe: Mutex::new((Some(stdin), receiver)),
        })
    }

    /// Verifies the sidecar is alive and answering.
    ///
    /// The process can start and then fail to load its entry point, which
    /// looks like a working shell until the first call rejects. A round
    /// trip at startup turns that into an immediate, explicit error.
    pub fn verify(&self) -> Result<(), String> {
        let response = self.call("sidecar:ping", Vec::new())?;
        match response.get("pong").and_then(|value| value.as_bool()) {
            Some(true) => Ok(()),
            _ => Err("服务进程未通过启动握手。".to_string()),
        }
    }

    /// Sends one request and waits for the matching response.
    pub fn call(
        &self,
        channel: &str,
        args: Vec<serde_json::Value>,
    ) -> Result<serde_json::Value, String> {
        let mut guard = self
            .pipe
            .lock()
            .map_err(|_| "服务进程输入已损坏。".to_string())?;
        let (stdin, receiver) = &mut *guard;

        let payload = serde_json::json!({ "channel": channel, "args": args });
        {
            let writer = stdin
                .as_mut()
                .ok_or_else(|| "服务进程已退出。".to_string())?;
            let line = serde_json::to_string(&payload)
                .map_err(|error| format!("请求无法序列化：{error}"))?;
            writeln!(writer, "{line}").map_err(|error| format!("请求无法发送：{error}"))?;
            writer.flush().map_err(|error| format!("请求无法发送：{error}"))?;
        }

        match receiver.recv() {
            Ok(Some(value)) => Ok(value),
            Ok(None) => Err("服务进程已退出。".to_string()),
            Err(_) => Err("服务进程响应通道已断开。".to_string()),
        }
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
///   4. The workspace build of `apps/tauri-sidecar/dist/index.js`. This is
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
                let mut command = Command::new("node");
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

/// The error the sidecar reported, if the response carries one.
pub fn take_error(value: serde_json::Value) -> Option<String> {
    value
        .get("__error__")
        .and_then(|error| error.as_str())
        .map(str::to_string)
}

/// Forwards one IPC channel to the sidecar.
///
/// The channel name and arguments match the Electron preload exactly, so the
/// renderer's `window.dbStudio` bridge needs no per-channel knowledge.
///
/// A failure is reported as a rejected promise carrying the message, the
/// same way the Electron preload rejects, so the renderer's error handling
/// does not change.
///
/// The command is synchronous on purpose: the sidecar answers over a pipe
/// and the call blocks until it does, which keeps the ordering the Electron
/// preload had. An async command would have to hold the state across an
/// await point, and the pipe is already serialized by its own lock.
#[tauri::command]
pub fn invoke_ipc(
    sidecar: State<'_, Sidecar>,
    channel: String,
    args: Vec<serde_json::Value>,
) -> Result<serde_json::Value, String> {
    let value = sidecar.call(&channel, args)?;
    // The sidecar reports its own failures with an `__error__` marker,
    // because a JSON value cannot carry a rejection.
    match take_error(value.clone()) {
        Some(message) => Err(message),
        None => Ok(value),
    }
}
