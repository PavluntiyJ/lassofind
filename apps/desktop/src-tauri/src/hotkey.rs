//! Global shortcut: registration at start-up, rebinding, temporary pause
//! during hotkey recording, and an Escape safety net while the overlay is active.

use std::sync::Mutex;

use tauri::{AppHandle, Manager};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};
use vs_core::platform::{Accelerator, HotkeySupport};
use vs_platform::session::SessionKind;

use crate::{CAPTURE_ARG, request_capture};

#[derive(Debug, Default)]
struct HotkeyInner {
    current: Option<String>,
    paused: bool,
    escape_armed: bool,
    last_error: Option<String>,
}

#[derive(Default)]
struct HotkeyState {
    inner: Mutex<HotkeyInner>,
}

pub(crate) fn support(session: SessionKind) -> HotkeySupport {
    match session {
        SessionKind::Wayland => HotkeySupport::ExternalOnly,
        _ => HotkeySupport::Native,
    }
}

pub(crate) fn last_error(app: &AppHandle) -> Option<String> {
    app.try_state::<HotkeyState>()
        .and_then(|s| s.inner.lock().ok().and_then(|g| g.last_error.clone()))
}

fn set_error(app: &AppHandle, err: Option<String>) {
    if let Some(state) = app.try_state::<HotkeyState>()
        && let Ok(mut g) = state.inner.lock()
    {
        g.last_error = err;
    }
}

pub(crate) fn init(app: &tauri::App) -> tauri::Result<()> {
    app.manage(HotkeyState::default());
    let hotkey = crate::settings_store::current(app.handle()).hotkey;
    match register(app.handle(), &hotkey) {
        Ok(normalized) => {
            if let Ok(mut g) = app.state::<HotkeyState>().inner.lock() {
                g.current = Some(normalized);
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
    let (previous, was_paused) = state
        .inner
        .lock()
        .map(|g| (g.current.clone(), g.paused))
        .unwrap_or((None, false));

    if !was_paused && previous.as_deref() == Some(normalized.as_str()) {
        return Ok(normalized);
    }

    if !was_paused && let Some(old) = previous.as_deref() {
        let _ = app.global_shortcut().unregister(old);
    }

    match register(app, &normalized) {
        Ok(bound) => {
            if let Ok(mut g) = state.inner.lock() {
                g.current = Some(bound.clone());
                g.paused = false;
                g.last_error = None;
            }
            Ok(bound)
        }
        Err(err) => {
            if !was_paused && let Some(old) = previous.as_deref() {
                let _ = register(app, old);
            }
            set_error(app, Some(err.clone()));
            Err(err)
        }
    }
}

/// Temporarily unregisters the active global shortcut while the user records a new one.
pub(crate) fn pause(app: &AppHandle) {
    let session = app.state::<crate::AppState>().session;
    if support(session) != HotkeySupport::Native {
        return;
    }
    let Some(state) = app.try_state::<HotkeyState>() else {
        return;
    };
    let to_unregister = {
        let Ok(mut g) = state.inner.lock() else {
            return;
        };
        if g.paused {
            return;
        }
        g.paused = true;
        g.current.clone()
    };
    if let Some(hotkey) = to_unregister {
        let _ = app.global_shortcut().unregister(hotkey.as_str());
    }
}

/// Restores the current global shortcut after recording finishes or is cancelled.
pub(crate) fn resume(app: &AppHandle) {
    let session = app.state::<crate::AppState>().session;
    if support(session) != HotkeySupport::Native {
        return;
    }
    let Some(state) = app.try_state::<HotkeyState>() else {
        return;
    };
    let to_register = {
        let Ok(mut g) = state.inner.lock() else {
            return;
        };
        if !g.paused {
            return;
        }
        g.paused = false;
        g.current.clone()
    };
    if let Some(hotkey) = to_register {
        match register(app, &hotkey) {
            Ok(_) => set_error(app, None),
            Err(e) => set_error(app, Some(e)),
        }
    }
}

/// Temporarily binds `Escape` globally while the capture overlay is active so
/// cancellation still works if Windows denies foreground focus on another monitor.
pub(crate) fn arm_escape(app: &AppHandle) {
    let session = app.state::<crate::AppState>().session;
    if support(session) != HotkeySupport::Native {
        return;
    }
    let Some(state) = app.try_state::<HotkeyState>() else {
        return;
    };
    {
        let Ok(mut g) = state.inner.lock() else {
            return;
        };
        if g.escape_armed {
            return;
        }
        g.escape_armed = true;
    }
    let res = app
        .global_shortcut()
        .on_shortcut("Escape", |app, _shortcut, event| {
            if event.state == ShortcutState::Pressed {
                crate::overlay::cancel_active(app);
            }
        });
    if res.is_err()
        && let Ok(mut g) = state.inner.lock()
    {
        g.escape_armed = false;
    }
}

pub(crate) fn disarm_escape(app: &AppHandle) {
    let Some(state) = app.try_state::<HotkeyState>() else {
        return;
    };
    let was_armed = {
        let Ok(mut g) = state.inner.lock() else {
            return;
        };
        let prev = g.escape_armed;
        g.escape_armed = false;
        prev
    };
    if was_armed {
        let _ = app.global_shortcut().unregister("Escape");
    }
}

#[tauri::command]
pub(crate) fn hotkey_pause(app: AppHandle) {
    pause(&app);
}

#[tauri::command]
pub(crate) fn hotkey_resume(app: AppHandle) {
    resume(&app);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hotkey_inner_tracks_pause_state() {
        let mut inner = HotkeyInner {
            current: Some("Alt+S".into()),
            paused: false,
            escape_armed: false,
            last_error: None,
        };
        inner.paused = true;
        assert_eq!(inner.current.as_deref(), Some("Alt+S"));
        inner.paused = false;
        assert!(!inner.paused);
    }
}
