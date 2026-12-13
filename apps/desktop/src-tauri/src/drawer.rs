//! Results drawer (spike S3): undecorated window docked to the right edge of
//! the work area, a UI child webview (tab bar, text tab) and one lazily created
//! child webview per engine tab; shared persistent profile; `on_new_window`
//! always handled; block detection by URL markers and a DOM probe.

use tauri::AppHandle;
use vs_core::actions::DrawerState;
use vs_core::engines::EngineSpec;
use vs_core::geometry::MonitorInfo;
use vs_search::plan::SearchStep;

pub(crate) fn init(_app: &tauri::App) -> tauri::Result<()> {
    Ok(())
}

/// Opens (or reuses) the engine's tab and performs `step` in it.
pub(crate) fn open_engine(
    _app: &AppHandle,
    _engine: &EngineSpec,
    _step: SearchStep,
    _near: &MonitorInfo,
) -> Result<(), String> {
    Err("drawer is not implemented yet".into())
}

/// Shows recognised text in the drawer's text tab.
pub(crate) fn show_text(
    _app: &AppHandle,
    _text: String,
    _engine: String,
    _near: &MonitorInfo,
) -> Result<(), String> {
    Err("drawer is not implemented yet".into())
}

/// Shows an error to the user (drawer tab or, failing that, stderr).
pub(crate) fn show_error(_app: &AppHandle, message: &str, _near: Option<&MonitorInfo>) {
    eprintln!("visual-search: {message}");
}

#[tauri::command]
pub(crate) fn drawer_get_state() -> DrawerState {
    DrawerState::default()
}

#[tauri::command]
pub(crate) fn drawer_select_tab(_app: AppHandle, _id: String) {}

#[tauri::command]
pub(crate) fn drawer_close_tab(_app: AppHandle, _id: String) {}

/// `back` | `forward` | `reload` for the active engine tab.
#[tauri::command]
pub(crate) fn drawer_nav(_app: AppHandle, _action: String) {}

#[tauri::command]
pub(crate) fn drawer_open_external(_app: AppHandle, _id: String) {}

#[tauri::command]
pub(crate) fn drawer_hide(_app: AppHandle) {}
