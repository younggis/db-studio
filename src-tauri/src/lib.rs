//! DB Studio Tauri backend.
//!
//! This crate is the desktop shell: the renderer runs inside a Tauri webview,
//! and native responsibilities (window, menus, WebView2 runtime, dialogs) live
//! here. Business logic runs in the Node sidecar, reached over a line-delimited
//! JSON pipe; the renderer sees the same `window.dbStudio` bridge it always had.
//!
//!   - The shell owns the window, the menus, the encrypted connection store and
//!     the IPC surface.
//!   - The Node sidecar (`apps/tauri-sidecar`) runs the business logic from
//!     `@db-studio/core` and answers over the pipe.
//!
//! Each IPC channel is one porting unit. A channel moves into this crate
//! when its recorded cases match the original.

pub mod commands;
pub mod dm8_commands;
pub mod gis_commands;
pub mod menu;
pub mod native_gis_agent;
pub mod native_harness;
pub mod native_ipc;
pub mod netdiag_commands;
pub mod print_commands;
pub mod remote_commands;
pub mod sidecar;
mod desktop_dialog;
mod dpapi;
#[path = "../../crates/app-native/src/table_file_import.rs"]
mod table_file_import;

use tauri::{AppHandle, Manager, Runtime};

/// The renderer bridge, injected before the page's own scripts run.
///
/// The renderer expects `window.dbStudio` to exist by the time it boots, so
/// the bridge cannot be a bundled module: it has to be an init script.
const BRIDGE_SCRIPT: &str = include_str!("../tauri-bridge.js");

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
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
                // main() already pointed the loader at the bundled runtime,
                // because Tauri decides whether a runtime exists before the
                // setup hook runs. This block is the checkout fallback: the
                // runtime then lives in the crate directory, not next to the
                // executable.
                if std::env::var_os("WEBVIEW2_BROWSER_EXECUTABLE_FOLDER").is_none() {
                    // Only a checkout has the runtime in the crate directory. A
                    // release binary must never look at the build machine's
                    // source tree: on that machine it would silently pin an
                    // installed app to the 109 runtime.
                    #[cfg(debug_assertions)]
                    let candidates = [
                        resource_dir.join("webview2-runtime"),
                        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("webview2-runtime"),
                    ];
                    #[cfg(not(debug_assertions))]
                    let candidates = [resource_dir.join("webview2-runtime")];
                    for candidate in candidates {
                        if let Some(found) = find_webview2_runtime(&candidate) {
                            // SAFETY: single-threaded start-up, before the
                            // webview is created.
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
                record_webview2_state(&app.handle().clone(), &resource_dir);
            }
            // Fail fast: an application whose backend is missing would show
            // an empty workbench and every call would reject, which is far
            // harder to diagnose than a startup error.
            // Unify Web (Tauri) and Rust native (`app-native`) persistent storage under
            // `LocalStore::default_dir()` (%APPDATA%/db-studio-next) so connections,
            // AI model settings, basemaps, history, BI charts, automations, audit logs,
            // and remote hosts are shared across both editions.
            // Any files that existed only in the legacy Tauri app_config_dir are copied
            // non-destructively (never overwriting existing files in the shared directory).
            let shared_config_dir = storage_core::LocalStore::default_dir();
            let _ = std::fs::create_dir_all(&shared_config_dir);
            if let Ok(legacy_config_dir) = app.path().app_config_dir() {
                if legacy_config_dir != shared_config_dir && legacy_config_dir.is_dir() {
                    for name in [
                        "connections.json",
                        "ai-settings.json",
                        "basemaps.json",
                        "query-history.json",
                        "bi-charts.json",
                        "automations.json",
                        "audit-log.json",
                        "remote_hosts.json",
                    ] {
                        let src = legacy_config_dir.join(name);
                        let dst = shared_config_dir.join(name);
                        if src.is_file() && !dst.exists() {
                            let _ = std::fs::copy(&src, &dst);
                        }
                    }
                }
            }
            // Migrate legacy DPAPI-encrypted `connections.enc` from prior Tauri/Electron
            // releases (e.g. Server 2012 R2 `com.dbstudio.desktop.legacy` / `DB Studio Legacy`
            // / `@db-studio/desktop`) non-destructively into the unified LocalStore.
            migrate_legacy_encrypted_connections(
                &shared_config_dir,
                app.path().app_config_dir().ok().as_deref(),
            );
            let gdal = resource_dir.join("gdal");
            if gdal.is_dir() {
                unsafe { std::env::set_var("DBSTUDIO_TAURI_GDAL_ROOT", gdal); }
            }
            app.manage(native_ipc::NativeState::new(shared_config_dir));
            app.manage(print_commands::MapPrintManager::new());
            app.manage(remote_commands::RemoteState::new());
            app.manage(netdiag_commands::NetDiagState::new());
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
            //
            // The size and title match the previous shell so the window looks
            // the same as before on first launch.
            // The title comes from the bundle's product name, which is what
            // distinguishes the modern and the Windows Server 2012 R2 builds;
            // the Cargo package name is the same for both and would leak
            // `db-studio-desktop` into the title bar.
            let title = app
                .config()
                .product_name
                .clone()
                .unwrap_or_else(|| app.package_info().name.clone());
            let mut window_builder = tauri::WebviewWindowBuilder::new(
                app,
                "main",
                // The entry document has to be named explicitly: the default
                // depends on build configuration and an empty path leaves
                // the webview without a document to run the IPC origin
                // check against.
                tauri::WebviewUrl::App("index.html".into()),
            )
                .title(title)
                .inner_size(1500.0, 960.0)
                .min_inner_size(1120.0, 720.0)
                .maximized(true)
                // The renderer draws the 32px menu strip and this crate
                // supplies the native menus behind it, so the system title bar
                // has to go. Keeping the shadow preserves the resize border,
                // snap and the Windows 11 frame.
                .decorations(false)
                .shadow(true)
                .background_color(tauri::window::Color(0xF4, 0xF6, 0xF2, 0xFF))
                .initialization_script(BRIDGE_SCRIPT);
            #[cfg(target_os = "windows")]
            {
                // Prevent WebView2 / Chromium from suspending the renderer or
                // freezing compositor hit-testing after long idle, minimize,
                // or screen lock on Windows.
                window_builder = window_builder.additional_browser_args(
                    "--disable-features=CalculateNativeWinOcclusion --disable-renderer-backgrounding --disable-backgrounding-occluded-windows --disable-background-timer-throttling",
                );
            }
            if let Some(icon) = app.default_window_icon().cloned() {
                window_builder = window_builder.icon(icon)?;
            }
            window_builder.build()?;
            Ok(())
        })
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::Focused(true) = event {
                if let Some(webview) = window.app_handle().get_webview_window(window.label()) {
                    let _ = webview.set_focus();
                }
            }
        })
        .on_menu_event(menu::handle_event)
        .invoke_handler(tauri::generate_handler![
            commands::app_info,
            commands::tls_mode_for_profile,
            dm8_commands::dm8_probe_client,
            dm8_commands::dm8_test_connection,
            dm8_commands::dm8_list_schemas,
            dm8_commands::dm8_list_tables,
            dm8_commands::dm8_list_columns,
            dm8_commands::dm8_query,
            gis_commands::gis_native_engine_info,
            gis_commands::gis_native_inspect,
            gis_commands::gis_native_preview,
            print_commands::map_print_estimate,
            print_commands::map_print_start,
            print_commands::map_print_cancel,
            print_commands::map_print_open_output,
            print_commands::map_print_pick_output_path,
            print_commands::map_print_pick_icon,
            print_commands::map_print_load_template,
            print_commands::map_print_save_template,
            print_commands::map_print_inspect_fields,
            print_commands::map_print_classify_layer,
            print_commands::map_print_stage_temp_geojson,
            print_commands::map_print_cleanup_temp,
            menu::window_menu_popup,
            sidecar::invoke_ipc,
            remote_commands::remote_hosts_list,
            remote_commands::remote_hosts_save,
            remote_commands::remote_hosts_delete,
            remote_commands::remote_hosts_trust_fingerprint,
            remote_commands::remote_snippets_list,
            remote_commands::remote_snippets_save,
            remote_commands::remote_snippets_delete,
            remote_commands::remote_host_test,
            remote_commands::remote_ssh_open,
            remote_commands::remote_ssh_write,
            remote_commands::remote_ssh_resize,
            remote_commands::remote_ssh_close,
            remote_commands::remote_fs_open,
            remote_commands::remote_fs_close,
            remote_commands::remote_fs_list,
            remote_commands::remote_fs_mkdir,
            remote_commands::remote_fs_rename,
            remote_commands::remote_fs_remove,
            remote_commands::remote_fs_chmod,
            remote_commands::remote_fs_read_text,
            remote_commands::remote_fs_write_text,
            remote_commands::remote_fs_upload,
            remote_commands::remote_fs_upload_dir,
            remote_commands::remote_fs_download,
            remote_commands::remote_fs_cancel_transfer,
            netdiag_commands::netdiag_tcping,
            netdiag_commands::netdiag_ping,
            netdiag_commands::netdiag_host_alive,
            netdiag_commands::netdiag_parse_targets,
            netdiag_commands::netdiag_batch_port_scan,
            netdiag_commands::netdiag_cidr_scan,
            netdiag_commands::netdiag_start_monitor,
            netdiag_commands::netdiag_stop_task,
            netdiag_commands::netdiag_dns_lookup,
            netdiag_commands::netdiag_dns_compare,
            netdiag_commands::netdiag_tls_inspect,
            netdiag_commands::netdiag_http_waterfall,
            netdiag_commands::netdiag_cors_check,
            netdiag_commands::netdiag_ip_info,
            netdiag_commands::netdiag_subnet_calc,
            netdiag_commands::netdiag_local_ports,
            netdiag_commands::netdiag_udp_probe,
            netdiag_commands::netdiag_traceroute,
            netdiag_commands::netdiag_quick_diagnose,
            netdiag_commands::netdiag_quick_diagnose_host,
            netdiag_commands::netdiag_tcp_connect,
            netdiag_commands::netdiag_tcp_send,
            netdiag_commands::netdiag_tcp_close,
            netdiag_commands::netdiag_webhook_start,
            netdiag_commands::netdiag_webhook_stop,
            netdiag_commands::netdiag_webhook_status,
            netdiag_commands::netdiag_webhook_clear,
            netdiag_commands::netdiag_http_load_workspace,
            netdiag_commands::netdiag_http_send,
            netdiag_commands::netdiag_http_save_folder,
            netdiag_commands::netdiag_http_delete_folder,
            netdiag_commands::netdiag_http_save_request,
            netdiag_commands::netdiag_http_delete_request,
            netdiag_commands::netdiag_http_save_environments,
            netdiag_commands::netdiag_http_clear_history,
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|app, event| {
            if matches!(event, tauri::RunEvent::Exit) {
                let mgr = app.state::<remote_commands::RemoteState>().manager.clone();
                let netdiag_mgr = app.state::<netdiag_commands::NetDiagState>().manager.clone();
                tauri::async_runtime::block_on(async move {
                    mgr.close_all().await;
                    netdiag_mgr.stop_all().await;
                });
            }
        });
}

/// Publishes the bundled WebView2 runtime before Tauri creates its runtime.
///
/// `tauri-runtime-wry` decides whether a WebView2 runtime exists with
/// `wry::webview_version()` while it constructs the runtime, which happens
/// before the setup hook and before `App::build` applies the config's
/// fixed-runtime path. On a machine that has a WebView2 runtime installed the
/// check passes anyway, but Windows Server 2012 R2 has none, so the variable
/// has to be in place here or the app reports "Could not find the WebView2
/// Runtime".
pub fn configure_webview2_runtime() {
    #[cfg(target_os = "windows")]
    {
        clear_webview2_log();
        let mut lines = Vec::new();
        lines.push(format!("app version: {}", env!("CARGO_PKG_VERSION")));
        let mut runtime: Option<std::path::PathBuf> = None;
        match std::env::current_exe().ok() {
            Some(exe) => {
                lines.push(format!("executable: {}", exe.display()));
                if let Some(directory) = exe.parent() {
                    for name in ["webview2-runtime", "WebView2Runtime"] {
                        if let Some(path) = find_webview2_runtime(&directory.join(name)) {
                            runtime = Some(path);
                            break;
                        }
                    }
                }
                match &runtime {
                    Some(path) => {
                        lines.push(format!("bundled runtime: {}", path.display()));
                        // SAFETY: process start-up, before any thread reads it.
                        unsafe {
                            std::env::set_var("WEBVIEW2_BROWSER_EXECUTABLE_FOLDER", path);
                        }
                    }
                    None => lines.push("bundled runtime: missing next to the executable".into()),
                }
            }
            None => lines.push("executable: unknown".into()),
        }
        lines.push(format!(
            "env before shell: {}",
            std::env::var("WEBVIEW2_BROWSER_EXECUTABLE_FOLDER").unwrap_or_else(|_| "<unset>".into())
        ));
        // Ask the loader the same question the shell asks, and record the
        // answer: this is the call whose failure produces the runtime dialog.
        match wry::webview_version() {
            Ok(version) => lines.push(format!("webview_version: {version}")),
            Err(error) => {
                lines.push(format!("webview_version error: {error:?}"));
                // Last resort: publish the bundled runtime the way a per-user
                // WebView2 installation does, then ask again.
                if let Some(path) = &runtime {
                    if register_webview2_runtime(path) {
                        lines.push("registered the bundled runtime for this user".into());
                        match wry::webview_version() {
                            Ok(version) => lines.push(format!(
                                "webview_version after registration: {version}"
                            )),
                            Err(error) => {
                                lines.push(format!("webview_version still failing: {error:?}"))
                            }
                        }
                    }
                }
            }
        }
        write_webview2_log(&lines);
    }
}

/// Records what the shell ended up with, for a machine that only shows the
/// runtime dialog and cannot be inspected interactively.
#[cfg(target_os = "windows")]
fn record_webview2_state<R: Runtime>(app: &AppHandle<R>, resource_dir: &std::path::Path) {
    let fixed = matches!(
        app.config().bundle.windows.webview_install_mode,
        tauri::utils::config::WebviewInstallMode::FixedRuntime { .. }
    );
    let lines = [
        format!("resource dir: {}", resource_dir.display()),
        format!("fixed runtime mode: {fixed}"),
        format!(
            "env at setup: {}",
            std::env::var("WEBVIEW2_BROWSER_EXECUTABLE_FOLDER").unwrap_or_else(|_| "<unset>".into())
        ),
    ];
    write_webview2_log(&lines);
}

#[cfg(target_os = "windows")]
fn clear_webview2_log() {
    if let Some(base) = std::env::var_os("LOCALAPPDATA") {
        let _ = std::fs::remove_file(std::path::PathBuf::from(base).join("db-studio-webview2.log"));
    }
}

#[cfg(target_os = "windows")]
fn write_webview2_log(lines: &[String]) {
    use std::io::Write;
    let Some(base) = std::env::var_os("LOCALAPPDATA") else { return };
    let file = std::path::PathBuf::from(base).join("db-studio-webview2.log");
    if let Ok(mut handle) = std::fs::OpenOptions::new().create(true).append(true).open(file) {
        let _ = writeln!(handle, "{}", lines.join("\n"));
    }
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

/// Publishes a bundled runtime the way a per-user WebView2 installation does.
///
/// The loader reads the installed runtime from `EdgeUpdate\Clients` when
/// `WEBVIEW2_BROWSER_EXECUTABLE_FOLDER` does not lead to a usable runtime.
/// Writing the per-user entry is what the Evergreen installer does for a
/// current-user install, and it needs no administrator rights.
#[cfg(target_os = "windows")]
fn register_webview2_runtime(folder: &std::path::Path) -> bool {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let is_four_part = |s: &str| {
        let parts: Vec<&str> = s.split('.').collect();
        parts.len() == 4
            && parts
                .iter()
                .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
    };
    let version = std::fs::read_to_string(folder.join(".version"))
        .ok()
        .and_then(|v| v.split_whitespace().next().map(str::to_string))
        .filter(|v| is_four_part(v))
        .or_else(|| {
            std::fs::read_dir(folder).ok()?.flatten().find_map(|entry| {
                let name = entry.file_name();
                let stem = name.to_str()?.strip_suffix(".manifest")?;
                is_four_part(stem).then(|| stem.to_string())
            })
        })
        .unwrap_or_else(|| "109.0.1518.78".to_string());
    let key = r"HKCU\Software\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}";
    let mut ok = true;
    for (name, value) in [
        ("location", folder.display().to_string()),
        ("pv", version),
        ("name", "Microsoft Edge WebView2 Runtime".to_string()),
    ] {
        let status = std::process::Command::new("reg.exe")
            .args(["add", key, "/v", name, "/t", "REG_SZ", "/d", &value, "/f"])
            .creation_flags(CREATE_NO_WINDOW)
            .status();
        ok &= matches!(status, Ok(status) if status.success());
    }
    ok
}

const LEGACY_CONN_DPAPI_HEADER: &[u8] = b"DBSTUDIO\0CONNECTIONS\0V1\0DPAPI\0";
const LEGACY_CONN_PLAIN_HEADER: &[u8] = b"DBSTUDIO\0CONNECTIONS\0V1\0";

fn decrypt_legacy_connections_bytes(raw: &[u8]) -> Option<Vec<storage_core::ConnectionProfile>> {
    let ciphertext = if raw.starts_with(LEGACY_CONN_DPAPI_HEADER) {
        &raw[LEGACY_CONN_DPAPI_HEADER.len()..]
    } else if raw.starts_with(LEGACY_CONN_PLAIN_HEADER) {
        // Older SAFE-STORAGE header or plain header — try DPAPI after header if applicable.
        let rest = &raw[LEGACY_CONN_PLAIN_HEADER.len()..];
        rest.strip_prefix(b"DPAPI\0").unwrap_or(rest)
    } else {
        raw
    };
    let plain = dpapi::unprotect_bytes(ciphertext).ok()?;
    let text = String::from_utf8(plain).ok()?;
    let val: serde_json::Value = serde_json::from_str(&text).ok()?;
    let items = if let Some(arr) = val.as_array() {
        arr.clone()
    } else if let Some(arr) = val.get("connections").and_then(|v| v.as_array()) {
        arr.clone()
    } else {
        return None;
    };
    let mut out = Vec::new();
    for item in items {
        if let Ok(profile) = serde_json::from_value::<storage_core::ConnectionProfile>(item.clone())
        {
            out.push(profile);
            continue;
        }
        // Tolerate legacy TS fields (e.g. string port, missing createdAt/updatedAt, or username alias).
        let Some(mut obj) = item.as_object().cloned() else {
            continue;
        };
        if let Some(p_str) = obj.get("port").and_then(|v| v.as_str()).map(str::to_string) {
            if let Ok(p_num) = p_str.trim().parse::<u16>() {
                obj.insert("port".into(), serde_json::Value::from(p_num));
            } else {
                obj.remove("port");
            }
        }
        if !obj.contains_key("user") {
            if let Some(u) = obj.get("username").cloned() {
                obj.insert("user".into(), u);
            }
        }
        if !obj.contains_key("id") {
            obj.insert("id".into(), serde_json::Value::from(uuid::Uuid::new_v4().to_string()));
        }
        if let Ok(profile) =
            serde_json::from_value::<storage_core::ConnectionProfile>(serde_json::Value::Object(obj))
        {
            out.push(profile);
        }
    }
    Some(out)
}

fn migrate_legacy_encrypted_connections(
    shared_config_dir: &std::path::Path,
    app_config_dir: Option<&std::path::Path>,
) {
    let Ok(store) = storage_core::LocalStore::open(shared_config_dir.to_path_buf()) else {
        return;
    };
    let mut existing = store.load_connections().unwrap_or_default();
    let mut candidate_dirs: Vec<std::path::PathBuf> = Vec::new();
    if let Some(dir) = app_config_dir {
        candidate_dirs.push(dir.to_path_buf());
    }
    if let Some(app_data) = std::env::var_os("APPDATA") {
        let base = std::path::PathBuf::from(app_data);
        for rel in [
            "com.dbstudio.desktop.legacy",
            "com.dbstudio.desktop",
            "DB Studio Legacy",
            "@db-studio\\desktop",
            "DB Studio",
        ] {
            let p = base.join(rel);
            if !candidate_dirs.contains(&p) {
                candidate_dirs.push(p);
            }
        }
    }
    let mut existing_ids: std::collections::HashSet<String> =
        existing.iter().map(|c| c.id.clone()).collect();
    let mut imported = 0usize;
    for dir in candidate_dirs {
        let enc_path = dir.join("connections.enc");
        if !enc_path.is_file() {
            continue;
        }
        let Ok(raw) = std::fs::read(&enc_path) else {
            continue;
        };
        if let Some(profiles) = decrypt_legacy_connections_bytes(&raw) {
            for p in profiles {
                if existing_ids.insert(p.id.clone()) {
                    existing.push(p);
                    imported += 1;
                }
            }
        }
    }
    if imported > 0 {
        let _ = store.save_connections(&existing);
        log::info!(
            "Migrated {imported} legacy connection(s) from connections.enc into LocalStore"
        );
    }
}

#[cfg(all(test, target_os = "windows"))]
mod legacy_migration_tests {
    use super::*;

    #[test]
    fn decrypts_and_parses_dpapi_connections_enc() {
        let json = r#"[{"id":"c-1","name":"Prod PG","engine":"postgres","host":"10.0.0.5","port":"5432","database":"gis","user":"postgres","password":"secret","ssl":false}]"#;
        let cipher = dpapi::protect_bytes(json.as_bytes()).expect("dpapi protect");
        let mut blob = Vec::from(LEGACY_CONN_DPAPI_HEADER);
        blob.extend_from_slice(&cipher);
        let parsed = decrypt_legacy_connections_bytes(&blob).expect("decrypt connections.enc");
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].id, "c-1");
        assert_eq!(parsed[0].name, "Prod PG");
        assert_eq!(parsed[0].port, Some(5432));
        assert_eq!(parsed[0].password.as_deref(), Some("secret"));
    }
}
