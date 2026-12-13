//! Global shortcut: registration at start-up and rebinding when settings change.

use std::sync::Mutex;

use tauri::{AppHandle, Manager};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};
use vs_core::platform::{Accelerator, HotkeySupport};
use vs_platform::session::SessionKind;

use crate::{CAPTURE_ARG, request_capture};

#[derive(Default)]
struct HotkeyState {
    current: Mutex<Option<String>>,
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

fn set_error(app: &AppHandle, err: Option<String>) {
    if let Some(state) = app.try_state::<HotkeyState>()
        && let Ok(mut slot) = state.last_error.lock()
    {
        *slot = err;
    }
}

pub(crate) fn init(app: &tauri::App) -> tauri::Result<()> {
    app.manage(HotkeyState::default());
    let hotkey = crate::settings_store::current(app.handle()).hotkey;
    match register(app.handle(), &hotkey) {
        Ok(normalized) => {
            if let Ok(mut slot) = app.state::<HotkeyState>().current.lock() {
                *slot = Some(normalized);
            }
        }
        Err(e) => {
            eprintln!("visual-search: {e}");
            set_error(app.handle(), Some(e));
        }
    }
    Ok(())
}

/// Registers `hotkey` as the capture shortcut, returning its normalised string.
pub(crate) fn register(app: &AppHandle, hotkey: &str) -> Result<String, String> {
    let session = app.state::<crate::AppState>().session;
    if support(session) != HotkeySupport::Native {
        return Err(format!(
            "Global shortcuts are not available in this session; bind `visual-search {CAPTURE_ARG}` to a system shortcut instead."
        ));
    }
    let accel: Accelerator = hotkey.parse().map_err(|e| format!("{hotkey}: {e}"))?;
    let normalized = accel.to_string();
    app.global_shortcut()
        .on_shortcut(normalized.as_str(), |app, _shortcut, event| {
            if event.state == ShortcutState::Pressed {
                request_capture(app);
            }
        })
        .map_err(|e| {
            format!("{normalized} could not be registered (taken by another app?): {e}")
        })?;
    Ok(normalized)
}

/// Validates, normalises, and rebinds the capture shortcut when settings change.
pub(crate) fn rebind(app: &AppHandle, new_hotkey: &str) -> Result<String, String> {
    let accel: Accelerator = new_hotkey
        .parse()
        .map_err(|e| format!("{new_hotkey}: {e}"))?;
    let normalized = accel.to_string();

    let session = app.state::<crate::AppState>().session;
    if support(session) != HotkeySupport::Native {
        return Ok(normalized);
    }

    let state = app.state::<HotkeyState>();
    let previous = state.current.lock().ok().and_then(|g| g.clone());
    if previous.as_deref() == Some(normalized.as_str()) {
        return Ok(normalized);
    }

    if let Some(old) = previous.as_deref() {
        let _ = app.global_shortcut().unregister(old);
    }

    match register(app, &normalized) {
        Ok(bound) => {
            if let Ok(mut slot) = state.current.lock() {
                *slot = Some(bound.clone());
            }
            set_error(app, None);
            Ok(bound)
        }
        Err(err) => {
            if let Some(old) = previous.as_deref() {
                let _ = register(app, old);
            }
            set_error(app, Some(err.clone()));
            Err(err)
        }
    }
}
