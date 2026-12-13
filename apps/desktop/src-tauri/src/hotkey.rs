//! Global shortcut: registration at start-up and rebinding when settings change.

use std::sync::Mutex;

use tauri::{AppHandle, Manager};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};
use vs_core::platform::{Accelerator, HotkeySupport};
use vs_platform::session::SessionKind;

use crate::{CAPTURE_ARG, request_capture};

#[derive(Default)]
struct HotkeyState {
    last_error: Mutex<Option<String>>,
}

pub(crate) fn support(session: SessionKind) -> HotkeySupport {
    match session {
        SessionKind::Wayland => HotkeySupport::ExternalOnly,
        _ => HotkeySupport::Native,
    }
}

pub(crate) fn last_error(app: &AppHandle) -> Option<String> {
    app.try_state::<HotkeyState>()
        .and_then(|s| s.last_error.lock().ok().and_then(|e| e.clone()))
}

pub(crate) fn init(app: &tauri::App) -> tauri::Result<()> {
    app.manage(HotkeyState::default());
    let hotkey = crate::settings_store::current(app.handle()).hotkey;
    if let Err(e) = register(app.handle(), &hotkey) {
        eprintln!("visual-search: {e}");
        if let Ok(mut slot) = app.state::<HotkeyState>().last_error.lock() {
            *slot = Some(e);
        }
    }
    Ok(())
}

/// Registers `hotkey` as the capture shortcut.
pub(crate) fn register(app: &AppHandle, hotkey: &str) -> Result<(), String> {
    let session = app.state::<crate::AppState>().session;
    if support(session) != HotkeySupport::Native {
        return Err(format!(
            "Global shortcuts are not available in this session; bind `visual-search {CAPTURE_ARG}` to a system shortcut instead."
        ));
    }
    let accel: Accelerator = hotkey.parse().map_err(|e| format!("{hotkey}: {e}"))?;
    app.global_shortcut()
        .on_shortcut(accel.to_string().as_str(), |app, _shortcut, event| {
            if event.state == ShortcutState::Pressed {
                request_capture(app);
            }
        })
        .map_err(|e| format!("{accel} could not be registered (taken by another app?): {e}"))
}
