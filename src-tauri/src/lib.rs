//! DB Studio Tauri backend.
//!
//! The desktop ships as an Electron app today. This crate is the shell of the
//! replacement: the same renderer runs inside a Tauri webview, and the main
//! process responsibilities move here one unit at a time, each verified
//! against the recorded behavior of the original through rust-anything before
//! the corresponding preload channel is switched over.
//!
//! The split for now:
//!
//!   - The shell owns the window, the encrypted connection store and the
//!     IPC surface.
//!   - The Node sidecar (`apps/tauri-sidecar`) still runs the business
//!     logic from `@db-studio/core`. The shell forwards IPC calls to it
//!     over a pipe, so the renderer sees the same `window.dbStudio` bridge
//!     it sees today.
//!
//! Each IPC channel is one porting unit. A channel moves into this crate
//! when its recorded cases match the original.

pub mod commands;
pub mod sidecar;

use sidecar::Sidecar;
use tauri::Manager;

/// The renderer bridge, injected before the page's own scripts run.
///
/// The renderer expects `window.dbStudio` to exist by the time it boots, so
/// the bridge cannot be a bundled module: it has to be an init script.
const BRIDGE_SCRIPT: &str = include_str!("../tauri-bridge.js");

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .setup(|app| {
            // The sidecar lives next to the application resources, so it is
            // found the same way in a bundle and in a repository checkout.
            let resource_dir = app
                .path()
                .resource_dir()
                .unwrap_or_else(|_| std::path::PathBuf::from("."));
            // Fail fast: an application whose backend is missing would show
            // an empty workbench and every call would reject, which is far
            // harder to diagnose than a startup error.
            let sidecar = match Sidecar::spawn(sidecar::sidecar_command(&resource_dir)) {
                Ok(sidecar) => sidecar,
                Err(message) => {
                    eprintln!("{message}");
                    std::process::exit(1);
                }
            };
            // Prove the backend is really answering before the window opens.
            if let Err(message) = sidecar.verify() {
                eprintln!("{message}");
                std::process::exit(1);
            }
            app.manage(sidecar);
            if cfg!(debug_assertions) {
                app.handle().plugin(
                    tauri_plugin_log::Builder::default()
                        .level(log::LevelFilter::Info)
                        .build(),
                )?;
            }

            // The window is built here rather than declared in the config so
            // the bridge can be attached as an initialization script: that
            // runs after the global object exists but before the document is
            // parsed, which is the only point `window.dbStudio` can be in
            // place before the renderer's first statement reads it.
            tauri::WebviewWindowBuilder::new(
                app,
                "main",
                // The entry document has to be named explicitly: the default
                // depends on build configuration and an empty path leaves
                // the webview without a document to run the IPC origin
                // check against.
                tauri::WebviewUrl::App("index.html".into()),
            )
                .title("DB Studio")
                .inner_size(1600.0, 1000.0)
                .min_inner_size(1024.0, 700.0)
                .initialization_script(BRIDGE_SCRIPT)
                .build()?;
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::app_info,
            commands::tls_mode_for_profile,
            sidecar::invoke_ipc,
        ])
        .run(tauri::generate_context!())
        .expect("error while building tauri application");
}
