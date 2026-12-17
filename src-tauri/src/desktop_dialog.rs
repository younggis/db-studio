use serde::Deserialize;
use std::path::PathBuf;
use tauri::{AppHandle, Manager};
use tauri_plugin_dialog::{DialogExt, FilePath};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DialogOptions {
    title: Option<String>,
    default_path: Option<PathBuf>,
    #[serde(default)]
    properties: Vec<String>,
    #[serde(default)]
    filters: Vec<Filter>,
}

#[derive(Deserialize)]
struct Filter {
    name: String,
    extensions: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DialogKind {
    Open,
    Save,
}

fn collect_paths(paths: impl IntoIterator<Item = FilePath>) -> Result<Vec<PathBuf>, String> {
    paths
        .into_iter()
        .map(|selected| selected.into_path().map_err(|error| error.to_string()))
        .collect()
}

pub fn select(
    app: &AppHandle,
    kind: DialogKind,
    options: DialogOptions,
    respond: impl FnOnce(Result<Vec<PathBuf>, String>) + Send + 'static,
) {
    let mut dialog = app.dialog().file();
    if let Some(window) = app.get_webview_window("main") {
        dialog = dialog.set_parent(&window);
    }
    if let Some(title) = options.title {
        dialog = dialog.set_title(title);
    }
    if let Some(path) = options.default_path {
        if path.is_dir() {
            dialog = dialog.set_directory(path);
        } else {
            if let Some(parent) = path.parent().filter(|parent| parent.is_dir()) {
                dialog = dialog.set_directory(parent);
            }
            if let Some(name) = path.file_name() {
                dialog = dialog.set_file_name(name.to_string_lossy().into_owned());
            }
        }
    }
    for filter in options.filters {
        let extensions: Vec<_> = filter.extensions.iter().map(String::as_str).collect();
        dialog = dialog.add_filter(filter.name, &extensions);
    }
    let multi = options.properties.iter().any(|item| item == "multiSelections");
    match kind {
        DialogKind::Save => dialog.save_file(move |path| {
            respond(collect_paths(path));
        }),
        DialogKind::Open if options.properties.iter().any(|item| item == "openDirectory") => {
            dialog.pick_folder(move |path| {
                respond(collect_paths(path));
            })
        }
        DialogKind::Open if multi => dialog.pick_files(move |paths| {
            respond(collect_paths(paths.into_iter().flatten()));
        }),
        DialogKind::Open => dialog.pick_file(move |path| {
            respond(collect_paths(path));
        }),
    }
}
