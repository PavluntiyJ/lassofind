//! Engine search: encode → `vs_search::plan` → system browser or drawer.

use tauri::AppHandle;
use vs_core::engines::EngineId;

use crate::actions::Captured;

pub(crate) fn init(_app: &tauri::App) -> tauri::Result<()> {
    Ok(())
}

pub(crate) fn run(
    _app: &AppHandle,
    _engine: &EngineId,
    _captured: &Captured,
) -> Result<(), String> {
    Err("search is not implemented yet".into())
}
