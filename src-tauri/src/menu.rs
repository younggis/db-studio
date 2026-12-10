//! The application menu bar.
//!
//! The renderer draws the 32px strip at the top of the frameless window and
//! asks the shell to pop the requested submenu at the clicked button.
//! Every menu item is wired to an explicit action so Edit / View / Window / File
//! commands work reliably in WebView2 on both modern Windows and Server 2012 R2.

use std::sync::Mutex;

use tauri::menu::{ContextMenu, MenuEvent, MenuItem, MenuItemBuilder, Submenu, SubmenuBuilder};
use tauri::{AppHandle, LogicalPosition, Manager, Position, Runtime, Window};

/// The menu labels the renderer may pop. Anything else is rejected so a
/// renderer cannot ask the shell to build arbitrary menus.
const LABELS: [&str; 4] = ["File", "Edit", "View", "Window"];

/// The webview exposes `set_zoom` but no getter, so the current level is kept
/// here.
static ZOOM: Mutex<f64> = Mutex::new(1.0);

fn text_item<R: Runtime>(app: &AppHandle<R>, id: &str, text: &str) -> tauri::Result<MenuItem<R>> {
    MenuItemBuilder::with_id(id, text).build(app)
}

fn submenu<R: Runtime>(app: &AppHandle<R>, label: &str) -> tauri::Result<Option<Submenu<R>>> {
    let menu = match label {
        "File" => SubmenuBuilder::new(app, "File")
            .item(&text_item(app, "file:exit", "Exit")?)
            .build()?,
        "Edit" => SubmenuBuilder::new(app, "Edit")
            .item(&text_item(app, "edit:undo", "Undo")?)
            .item(&text_item(app, "edit:redo", "Redo")?)
            .separator()
            .item(&text_item(app, "edit:cut", "Cut")?)
            .item(&text_item(app, "edit:copy", "Copy")?)
            .item(&text_item(app, "edit:paste", "Paste")?)
            .item(&text_item(app, "edit:delete", "Delete")?)
            .separator()
            .item(&text_item(app, "edit:select-all", "Select All")?)
            .build()?,
        "View" => SubmenuBuilder::new(app, "View")
            .item(&text_item(app, "view:reload", "Reload")?)
            .item(&text_item(app, "view:force-reload", "Force Reload")?)
            .separator()
            .item(&text_item(app, "view:actual-size", "Actual Size")?)
            .item(&text_item(app, "view:zoom-in", "Zoom In")?)
            .item(&text_item(app, "view:zoom-out", "Zoom Out")?)
            .separator()
            .item(&text_item(app, "view:fullscreen", "Toggle Full Screen")?)
            .build()?,
        "Window" => SubmenuBuilder::new(app, "Window")
            .item(&text_item(app, "window:minimize", "Minimize")?)
            .item(&text_item(app, "window:close", "Close")?)
            .build()?,
        _ => return Ok(None),
    };
    Ok(Some(menu))
}

/// Pops the submenu named by `label` at window-relative logical coordinates.
#[tauri::command]
pub fn window_menu_popup<R: Runtime>(
    app: AppHandle<R>,
    window: Window<R>,
    label: String,
    x: f64,
    y: f64,
) -> Result<(), String> {
    if !LABELS.contains(&label.as_str()) {
        return Err(format!("unknown menu: {label}"));
    }
    let menu = submenu(&app, &label)
        .map_err(|error| error.to_string())?
        .ok_or_else(|| format!("unknown menu: {label}"))?;
    menu.popup_at(window, Position::Logical(LogicalPosition::new(x, y)))
        .map_err(|error| error.to_string())
}

/// Executes all menu actions explicitly against the main webview window.
pub fn handle_event<R: Runtime>(app: &AppHandle<R>, event: MenuEvent) {
    let Some(window) = app.get_webview_window("main") else { return };
    match event.id().as_ref() {
        "file:exit" => app.exit(0),
        "edit:undo" => {
            let _ = window.eval("document.execCommand('undo')");
        }
        "edit:redo" => {
            let _ = window.eval("document.execCommand('redo')");
        }
        "edit:cut" => {
            let _ = window.eval("document.execCommand('cut')");
        }
        "edit:copy" => {
            let _ = window.eval("document.execCommand('copy')");
        }
        "edit:paste" => {
            let _ = window.eval(
                "(async () => { try { const t = await navigator.clipboard.readText(); if (t) document.execCommand('insertText', false, t); } catch { document.execCommand('paste'); } })()",
            );
        }
        "edit:delete" => {
            let _ = window.eval("document.execCommand('delete')");
        }
        "edit:select-all" => {
            let _ = window.eval("document.execCommand('selectAll')");
        }
        "view:reload" | "view:force-reload" => {
            let _ = window.eval("location.reload()");
        }
        "view:actual-size" => set_zoom(&window, 1.0),
        "view:zoom-in" => {
            let next = (current_zoom() + 0.1).min(3.0);
            set_zoom(&window, next);
        }
        "view:zoom-out" => {
            let next = (current_zoom() - 0.1).max(0.3);
            set_zoom(&window, next);
        }
        "view:fullscreen" => {
            let _ = window.set_fullscreen(!window.is_fullscreen().unwrap_or(false));
        }
        "window:minimize" => {
            let _ = window.minimize();
        }
        "window:close" => {
            let _ = window.close();
        }
        _ => {}
    }
}

fn current_zoom() -> f64 {
    ZOOM.lock().map(|zoom| *zoom).unwrap_or(1.0)
}

fn set_zoom<R: Runtime>(window: &tauri::WebviewWindow<R>, level: f64) {
    if let Ok(mut zoom) = ZOOM.lock() {
        *zoom = level;
    }
    let _ = window.set_zoom(level);
}
