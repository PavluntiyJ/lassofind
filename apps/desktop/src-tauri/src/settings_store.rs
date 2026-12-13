//! Settings persistence (`<app config dir>/settings.json`) and IPC.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use tauri::{AppHandle, Manager};
use tauri_plugin_autostart::ManagerExt;
use vs_core::platform::Accelerator;
use vs_core::settings::Settings;

struct SettingsState {
    path: PathBuf,
    settings: Mutex<Settings>,
}

/// Loads settings from `path`, falling back to defaults when missing or invalid.
pub(crate) fn load_from(path: &Path) -> Settings {
    let Ok(raw) = fs::read_to_string(path) else {
        return Settings::default();
    };
    serde_json::from_str(&raw).unwrap_or_else(|e| {
        eprintln!(
            "visual-search: invalid settings in {}, using defaults: {e}",
            path.display()
        );
        Settings::default()
    })
}

/// Atomically writes `settings` to `path` via a sibling temp file.
pub(crate) fn save_to(path: &Path, settings: &Settings) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Не удалось создать каталог настроек: {e}"))?;
    }
    let json = serde_json::to_string_pretty(settings)
        .map_err(|e| format!("Не удалось сериализовать настройки: {e}"))?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, format!("{json}\n"))
        .map_err(|e| format!("Не удалось записать временный файл настроек: {e}"))?;
    if let Err(err) = fs::rename(&tmp, path) {
        // On Windows rename fails if destination already exists on older FS layers;
        // remove-and-rename fallback preserves atomicity as closely as possible.
        let _ = fs::remove_file(path);
        if let Err(err2) = fs::rename(&tmp, path) {
            let _ = fs::remove_file(&tmp);
            return Err(format!("Не удалось сохранить настройки ({err}; {err2})"));
        }
    }
    Ok(())
}

pub(crate) fn init(app: &tauri::App) -> tauri::Result<()> {
    let dir = app.path().app_config_dir()?;
    let path = dir.join("settings.json");
    let loaded = load_from(&path);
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

#[tauri::command]
pub(crate) fn get_settings(app: AppHandle) -> Settings {
    current(&app)
}

#[tauri::command]
pub(crate) fn set_settings(app: AppHandle, mut settings: Settings) -> Result<Settings, String> {
    let accel: Accelerator = settings
        .hotkey
        .parse()
        .map_err(|e| format!("Некорректное сочетание клавиш `{}`: {e}", settings.hotkey))?;
    settings.hotkey = accel.to_string();

    let prev = current(&app);
    if settings.hotkey != prev.hotkey {
        settings.hotkey = crate::hotkey::rebind(&app, &settings.hotkey)?;
    }

    if settings.launch_at_login != prev.launch_at_login {
        let autolaunch = app.autolaunch();
        if settings.launch_at_login {
            autolaunch
                .enable()
                .map_err(|e| format!("Не удалось включить автозапуск: {e}"))?;
        } else {
            autolaunch
                .disable()
                .map_err(|e| format!("Не удалось отключить автозапуск: {e}"))?;
        }
    }

    let state = app.state::<SettingsState>();
    save_to(&state.path, &settings)?;
    if let Ok(mut guard) = state.settings.lock() {
        *guard = settings.clone();
    }
    Ok(settings)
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
