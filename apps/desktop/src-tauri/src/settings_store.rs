//! Settings persistence (`<app config dir>/settings.json`) and IPC.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::i18n::tr;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_autostart::ManagerExt;
use vs_core::platform::Accelerator;
use vs_core::settings::{ResultMode, Settings};

struct SettingsState {
    path: PathBuf,
    settings: Mutex<Settings>,
}

/// Loads settings from `path`, falling back to defaults when missing or invalid.
pub(crate) fn load_from(path: &Path) -> Settings {
    let Ok(raw) = fs::read_to_string(path) else {
        return Settings::default();
    };
    let mut loaded: Settings = serde_json::from_str(&raw).unwrap_or_else(|e| {
        eprintln!(
            "lassofind: invalid settings in {}, using defaults: {e}",
            path.display()
        );
        Settings::default()
    });
    loaded.drawer_width = Settings::clamp_drawer_width(loaded.drawer_width);
    loaded
}

/// Atomically writes `settings` to `path` via a sibling temp file.
pub(crate) fn save_to(path: &Path, settings: &Settings) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| {
            tr!(
                "Could not create the settings folder: {e}",
                "Не удалось создать каталог настроек: {e}"
            )
        })?;
    }
    let json = serde_json::to_string_pretty(settings).map_err(|e| {
        tr!(
            "Could not encode the settings: {e}",
            "Не удалось сериализовать настройки: {e}"
        )
    })?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, format!("{json}\n")).map_err(|e| {
        tr!(
            "Could not write the temporary settings file: {e}",
            "Не удалось записать временный файл настроек: {e}"
        )
    })?;
    if let Err(err) = fs::rename(&tmp, path) {
        // On Windows rename fails if destination already exists on older FS layers;
        // remove-and-rename fallback preserves atomicity as closely as possible.
        let _ = fs::remove_file(path);
        if let Err(err2) = fs::rename(&tmp, path) {
            let _ = fs::remove_file(&tmp);
            return Err(tr!(
                "Could not save the settings ({err}; {err2})",
                "Не удалось сохранить настройки ({err}; {err2})"
            ));
        }
    }
    Ok(())
}

pub(crate) fn init(app: &tauri::App) -> tauri::Result<()> {
    let dir = app.path().app_config_dir()?;
    let path = dir.join("settings.json");
    let loaded = load_from(&path);
    crate::i18n::set(loaded.language);
    app.manage(SettingsState {
        path,
        settings: Mutex::new(loaded),
    });
    Ok(())
}

/// A snapshot of the current settings.
pub(crate) fn current(app: &AppHandle) -> Settings {
    app.try_state::<SettingsState>()
        .and_then(|s| s.settings.lock().ok().map(|s| s.clone()))
        .unwrap_or_default()
}

fn set_autostart(app: &AppHandle, enabled: bool) -> Result<(), String> {
    let autolaunch = app.autolaunch();
    if enabled {
        autolaunch.enable().map_err(|e| {
            tr!(
                "Could not turn on autostart: {e}",
                "Не удалось включить автозапуск: {e}"
            )
        })
    } else {
        autolaunch.disable().map_err(|e| {
            tr!(
                "Could not turn off autostart: {e}",
                "Не удалось отключить автозапуск: {e}"
            )
        })
    }
}

#[tauri::command]
pub(crate) fn get_settings(app: AppHandle) -> Settings {
    current(&app)
}

/// Factory settings, so the UI does not keep its own copy.
#[tauri::command]
pub(crate) fn default_settings() -> Settings {
    Settings::default()
}

#[tauri::command]
pub(crate) fn set_settings(app: AppHandle, mut settings: Settings) -> Result<Settings, String> {
    let accel: Accelerator = settings.hotkey.parse().map_err(|e| {
        tr!(
            "Invalid shortcut `{}`: {e}",
            "Некорректное сочетание клавиш `{}`: {e}",
            settings.hotkey
        )
    })?;
    settings.hotkey = accel.to_string();
    settings.drawer_width = Settings::clamp_drawer_width(settings.drawer_width);

    let prev = current(&app);
    let hotkey_changed = settings.hotkey != prev.hotkey;
    if hotkey_changed {
        settings.hotkey = crate::hotkey::rebind(&app, &settings.hotkey)?;
    }

    let autostart_changed = settings.launch_at_login != prev.launch_at_login;
    if autostart_changed && let Err(err) = set_autostart(&app, settings.launch_at_login) {
        if hotkey_changed {
            let _ = crate::hotkey::rebind(&app, &prev.hotkey);
        }
        return Err(err);
    }

    let state = app.state::<SettingsState>();
    if let Err(err) = save_to(&state.path, &settings) {
        if autostart_changed {
            let _ = set_autostart(&app, prev.launch_at_login);
        }
        if hotkey_changed {
            let _ = crate::hotkey::rebind(&app, &prev.hotkey);
        }
        return Err(err);
    }

    if let Ok(mut guard) = state.settings.lock() {
        *guard = settings.clone();
    }
    crate::i18n::set(settings.language);
    crate::tray::refresh(&app);
    crate::appearance::apply_settings(&app, &settings);
    let _ = app.emit("settings:changed", &settings);
    Ok(settings)
}

pub(crate) fn set_result_mode(app: &AppHandle, mode: ResultMode) {
    let Some(state) = app.try_state::<SettingsState>() else {
        return;
    };
    let updated = {
        let Ok(mut guard) = state.settings.lock() else {
            return;
        };
        if guard.result_mode == mode {
            return;
        }
        guard.result_mode = mode;
        guard.clone()
    };
    let _ = save_to(&state.path, &updated);
    crate::tray::refresh(app);
    let _ = app.emit("settings:changed", &updated);
}

pub(crate) fn set_drawer_width(app: &AppHandle, width: u32) {
    let Some(state) = app.try_state::<SettingsState>() else {
        return;
    };
    let clamped = Settings::clamp_drawer_width(width);
    let updated = {
        let Ok(mut guard) = state.settings.lock() else {
            return;
        };
        if guard.drawer_width == clamped {
            return;
        }
        guard.drawer_width = clamped;
        guard.clone()
    };
    let _ = save_to(&state.path, &updated);
    let _ = app.emit("settings:changed", &updated);
}

#[cfg(test)]
mod tests {
    use super::*;
    use vs_core::settings::ResultMode;

    fn temp_path(name: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        std::env::temp_dir()
            .join(format!("vs-settings-test-{nanos}-{}", std::process::id()))
            .join(name)
    }

    #[test]
    fn missing_and_corrupt_files_fall_back_to_defaults() {
        let missing = temp_path("missing.json");
        assert_eq!(load_from(&missing), Settings::default());

        let corrupt = temp_path("corrupt.json");
        fs::create_dir_all(corrupt.parent().unwrap()).unwrap();
        fs::write(&corrupt, "{not valid json").unwrap();
        assert_eq!(load_from(&corrupt), Settings::default());
        let _ = fs::remove_dir_all(corrupt.parent().unwrap());
    }

    #[test]
    fn save_and_load_roundtrip() {
        let path = temp_path("nested/settings.json");
        let mut s = Settings {
            hotkey: "Ctrl+Shift+S".into(),
            result_mode: ResultMode::Drawer,
            drawer_width: 620,
            copy_ocr_text: false,
            ..Default::default()
        };
        save_to(&path, &s).unwrap();
        assert_eq!(load_from(&path), s);

        // Overwrite works cleanly too.
        s.hotkey = "Alt+Q".into();
        save_to(&path, &s).unwrap();
        assert_eq!(load_from(&path).hotkey, "Alt+Q");
        let _ = fs::remove_dir_all(path.parent().unwrap().parent().unwrap());
    }
}
