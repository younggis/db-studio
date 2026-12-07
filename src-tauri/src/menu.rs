//! The application menu bar.
//!
//! The previous shell kept a native menu (`File`, `Edit`,
//! `View`, `Window`) above the webview; the renderer only draws the 32px
//! strip that the native caption buttons sit in and asks the shell to pop
//! the menu at the clicked item. The Tauri shell reproduces the same thing:
//! the window has no decorations, the renderer draws the strip, and this
//! module builds and pops the submenu at the requested position.
//!
//! The items mirror the previous shell's default application menu, and the edit and
//! window entries are predefined menu items so the operating system performs
//! the action against the focused webview (the same mechanism the previous shell's
//! roles use).

use std::sync::Mutex;

use tauri::menu::{ContextMenu, MenuEvent, MenuItem, MenuItemBuilder, PredefinedMenuItem, Submenu, SubmenuBuilder};
use tauri::{AppHandle, LogicalPosition, Manager, Position, Runtime, Window};

/// The menu labels the renderer may pop. Anything else is rejected so a
/// renderer cannot ask the shell to build arbitrary menus.
const LABELS: [&str; 4] = ["File", "Edit", "View", "Window"];

/// The webview exposes `set_zoom` but no getter, so the current level is kept
/// here. The previous shell's zoom menu had the same three fixed steps.
static ZOOM: Mutex<f64> = Mutex::new(1.0);

fn text_item<R: Runtime>(app: &AppHandle<R>, id: &str, text: &str) -> tauri::Result<MenuItem<R>> {
    MenuItemBuilder::with_id(id, text).build(app)
}

fn submenu<R: Runtime>(app: &AppHandle<R>, label: &str) -> tauri::Result<Option<Submenu<R>>> {
    let menu = match label {
        "File" => SubmenuBuilder::new(app, "File")
            .item(&PredefinedMenuItem::quit(app, Some("Exit"))?)
            .build()?,
        "Edit" => SubmenuBuilder::new(app, "Edit")
            .item(&PredefinedMenuItem::undo(app, Some("Undo"))?)
            .item(&PredefinedMenuItem::redo(app, Some("Redo"))?)
            .separator()
            .item(&PredefinedMenuItem::cut(app, Some("Cut"))?)
            .item(&PredefinedMenuItem::copy(app, Some("Copy"))?)
            .item(&PredefinedMenuItem::paste(app, Some("Paste"))?)
            .item(&PredefinedMenuItem::delete(app, Some("Delete"))?)
            .separator()
            .item(&PredefinedMenuItem::select_all(app, Some("Select All"))?)
            .build()?,
        "View" => SubmenuBuilder::new(app, "View")
            .item(&text_item(app, "view:reload", "Reload")?)
            .item(&text_item(app, "view:force-reload", "Force Reload")?)
            .item(&text_item(app, "view:devtools", "Toggle Developer Tools")?)
            .separator()
            .item(&text_item(app, "view:actual-size", "Actual Size")?)
            .item(&text_item(app, "view:zoom-in", "Zoom In")?)
            .item(&text_item(app, "view:zoom-out", "Zoom Out")?)
            .separator()
            .item(&text_item(app, "view:fullscreen", "Toggle Full Screen")?)
            .build()?,
        "Window" => SubmenuBuilder::new(app, "Window")
            .item(&PredefinedMenuItem::minimize(app, Some("Minimize"))?)
            .item(&PredefinedMenuItem::close_window(app, Some("Close"))?)
            .build()?,
        _ => return Ok(None),
    };
    Ok(Some(menu))
}

/// Pops the submenu named by `label` at window-relative logical coordinates.
///
/// The renderer passes the clicked button's left edge and bottom edge, which
/// is where the previous shell opened the native menu as well.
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

/// Runs the custom items. Predefined items (edit, minimize, close, exit) are
/// handled by the operating system and never reach this function.
pub fn handle_event<R: Runtime>(app: &AppHandle<R>, event: MenuEvent) {
    let Some(window) = app.get_webview_window("main") else { return };
    match event.id().as_ref() {
        "view:reload" | "view:force-reload" => {
            let _ = window.eval("location.reload()");
        }
        "view:devtools" => {
            if window.is_devtools_open() {
                window.close_devtools();
            } else {
                window.open_devtools();
            }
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
