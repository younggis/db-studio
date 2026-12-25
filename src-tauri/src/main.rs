// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod win2012_rng;

fn main() {
  win2012_rng::install();
  // Must run before `run`: Tauri decides whether a WebView2 runtime exists
  // while it creates its runtime, which happens before the setup hook. The
  // fixed runtime therefore has to be published to the loader here, or a
  // machine without an installed WebView2 (Windows Server 2012 R2) reports
  // "Could not find the WebView2 Runtime".
  app_lib::configure_webview2_runtime();
  app_lib::run();
}
