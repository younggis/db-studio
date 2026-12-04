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

            // Point WebView2 at the bundled runtime.
            //
            // Tauri sets `WEBVIEW2_BROWSER_EXECUTABLE_FOLDER` itself when the
            // bundle is configured for a fixed runtime, but only for a
            // release build, and it points at the directory next to the
            // executable. A development build runs from the target directory
            // instead, and the runtime has to be found there as well, so the
            // location is resolved explicitly.
            //
            // Windows Server 2012 R2 is the reason this matters: Microsoft
            // publishes no WebView2 release for it, and the last series that
            // runs on that kernel is 109.
            #[cfg(target_os = "windows")]
            {
                // Only point WebView2 at a directory that actually holds the
                // runtime. The directory exists in the repository with just
                // a README, and pointing the loader at that would stop it
                // from finding the installed runtime at all.
                let candidates = [
                    resource_dir.join("webview2-runtime"),
                    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("webview2-runtime"),
                ];
                for candidate in candidates {
                    if let Some(found) = find_webview2_runtime(&candidate) {
                        // SAFETY: single-threaded start-up, before the webview
                        // is created.
                        unsafe {
                            std::env::set_var(
                                "WEBVIEW2_BROWSER_EXECUTABLE_FOLDER",
                                &found,
                            );
                        }
                        break;
                    }
                }
            }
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

/// Finds the directory a fixed WebView2 runtime was expanded into.
///
/// The cabinet expands into a version-named directory, and the loader wants
/// the directory that holds `msedgewebview2.exe`, so both levels are
/// checked. A directory that only holds the README is not a runtime.
#[cfg(target_os = "windows")]
fn find_webview2_runtime(root: &std::path::Path) -> Option<std::path::PathBuf> {
    if root.join("msedgewebview2.exe").is_file() {
        return Some(root.to_path_buf());
    }
    let entries = std::fs::read_dir(root).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() && path.join("msedgewebview2.exe").is_file() {
            return Some(path);
        }
    }
    None
}
