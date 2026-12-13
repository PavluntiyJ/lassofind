//! Settings persistence (`<app config dir>/settings.json`) and IPC.

use std::sync::Mutex;

use tauri::{AppHandle, Manager};
use vs_core::settings::Settings;

#[derive(Default)]
struct SettingsState {
    settings: Mutex<Settings>,
}

pub(crate) fn init(app: &tauri::App) -> tauri::Result<()> {
    app.manage(SettingsState::default());
    Ok(())
}

/// A snapshot of the current settings.
pub(crate) fn current(app: &AppHandle) -> Settings {
    app.try_state::<SettingsState>()
        .and_then(|s| s.settings.lock().ok().map(|s| s.clone()))
        .unwrap_or_default()
}

#[tauri::command]
pub(crate) fn get_settings(app: AppHandle) -> Settings {
    current(&app)
}

#[tauri::command]
pub(crate) fn set_settings(_app: AppHandle, _settings: Settings) -> Result<Settings, String> {
    Err("not implemented yet".into())
}
