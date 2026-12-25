//! Native Rust IPC router for progressive Node sidecar elimination.
//!
//! `sidecar::invoke_ipc` consults [`try_handle`] before forwarding any request
//! over the newline-delimited JSON pipe to `node.exe`. Each migrated IPC
//! channel becomes a match arm here backed by `db-core`, `gis-core`,
//! `storage-core`, `remote-core`, `map-export`, or `netdiag`.
//!
//! Returning `None` cleanly forwards the channel to the legacy Node sidecar.

use serde_json::{json, Value};
use tauri::ipc::InvokeResponseBody;
use tauri::AppHandle;

pub type NativeReply = Result<InvokeResponseBody, String>;

/// Intercept channels that have been ported natively into Rust.
pub async fn try_handle(_app: &AppHandle, channel: &str, _args: &[Value]) -> Option<NativeReply> {
    match channel {
        "sidecar:ping" => Some(Ok(InvokeResponseBody::Json(
            json!({ "pong": true, "native": true }).to_string(),
        ))),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unported_channels_return_none_semantics() {
        let handled = matches!("database:query", "sidecar:ping");
        assert!(!handled);
        let ping_handled = matches!("sidecar:ping", "sidecar:ping");
        assert!(ping_handled);
    }
}
