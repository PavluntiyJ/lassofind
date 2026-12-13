//! Overlay windows: one pre-created, hidden, transparent window per monitor
//! (spike S1). On a capture: re-read the layout, reconcile the pool, capture
//! all monitors in memory, arm each window (`overlay:arm`), show a window
//! only after its page called `overlay_ready`.

use tauri::http::{Request, Response};
use tauri::{AppHandle, UriSchemeContext, UriSchemeResponder};
use vs_core::actions::OverlaySubmit;

/// Custom scheme serving frames from memory (`vsframe://localhost/<epoch>/<n>`).
pub(crate) const FRAME_SCHEME: &str = "vsframe";

pub(crate) fn init(_app: &tauri::App) -> tauri::Result<()> {
    Ok(())
}

/// Starts a capture session (hotkey, tray, CLI).
pub(crate) fn start_capture(_app: &AppHandle) {}

/// Brings the window pool in line with the current display layout.
pub(crate) fn reconcile(_app: &AppHandle) {}

pub(crate) fn frame_protocol(
    _ctx: UriSchemeContext<'_, tauri::Wry>,
    _request: Request<Vec<u8>>,
    responder: UriSchemeResponder,
) {
    let response = Response::builder()
        .status(404)
        .body(Vec::new())
        .unwrap_or_else(|_| Response::new(Vec::new()));
    responder.respond(response);
}

#[tauri::command]
pub(crate) fn overlay_ready(_app: AppHandle, _epoch: u64, _label: String) {}

#[tauri::command]
pub(crate) fn overlay_submit(_app: AppHandle, _submit: OverlaySubmit) -> Result<(), String> {
    Err("not implemented yet".into())
}

#[tauri::command]
pub(crate) fn overlay_cancel(_app: AppHandle, _epoch: u64) {}
