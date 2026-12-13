//! Visual Search desktop shell: tray, global hotkey, single instance and the
//! IPC commands used by the web UI. Capture/overlay land in the Windows MVP
//! (see docs/architecture.md §5).

use std::sync::Mutex;

use serde::Serialize;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, WindowEvent};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};
use vs_core::engines::{EngineRegistry, EngineSpec};
use vs_core::platform::{Accelerator, CaptureCapabilities, HotkeySupport};
use vs_core::settings::Settings;
use vs_platform::session::{self, SessionKind};

/// CLI argument that triggers a capture in the running instance. On Wayland
/// without the GlobalShortcuts portal this is how users bind a shortcut.
pub const CAPTURE_ARG: &str = "capture";
/// Start without showing the settings window (autostart).
pub const MINIMIZED_ARG: &str = "--minimized";

struct AppState {
    registry: EngineRegistry,
    settings: Mutex<Settings>,
    hotkey_error: Mutex<Option<String>>,
    session: SessionKind,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct AppStatus {
    version: String,
    session: String,
    capture: CaptureCapabilities,
    hotkey: HotkeySupport,
    hotkey_error: Option<String>,
    ocr_engines: Vec<String>,
}

fn hotkey_support(session: SessionKind) -> HotkeySupport {
    match session {
        SessionKind::Wayland => HotkeySupport::ExternalOnly,
        _ => HotkeySupport::Native,
    }
}

#[tauri::command]
fn app_status(app: AppHandle, state: tauri::State<'_, AppState>) -> AppStatus {
    AppStatus {
        version: app.package_info().version.to_string(),
        session: format!("{:?}", state.session),
        capture: vs_platform::default_capturer().capabilities(),
        hotkey: hotkey_support(state.session),
        hotkey_error: state.hotkey_error.lock().ok().and_then(|e| e.clone()),
        ocr_engines: vs_platform::available_ocr_engines()
            .iter()
            .map(|e| e.name().to_owned())
            .collect(),
    }
}

#[tauri::command]
fn list_engines(state: tauri::State<'_, AppState>) -> Vec<EngineSpec> {
    state.registry.engines.clone()
}

#[tauri::command]
fn get_settings(state: tauri::State<'_, AppState>) -> Settings {
    state.settings.lock().map(|s| s.clone()).unwrap_or_default()
}

/// Entry point for every capture trigger (hotkey, tray, CLI).
fn request_capture(app: &AppHandle) {
    // The overlay pipeline arrives with the Windows MVP; for now the trigger
    // path is wired end to end and observable from the UI.
    let _ = app.emit("capture-requested", ());
}

fn show_main(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

fn register_hotkey(app: &AppHandle) -> Result<(), String> {
    let state = app.state::<AppState>();
    if hotkey_support(state.session) != HotkeySupport::Native {
        return Err(format!(
            "Global shortcuts are not available in this session; bind `visual-search {CAPTURE_ARG}` to a system shortcut instead."
        ));
    }
    let hotkey = state
        .settings
        .lock()
        .map(|s| s.hotkey.clone())
        .map_err(|e| e.to_string())?;
    let accel: Accelerator = hotkey.parse().map_err(|e| format!("{hotkey}: {e}"))?;
    app.global_shortcut()
        .on_shortcut(accel.to_string().as_str(), |app, _shortcut, event| {
            if event.state == ShortcutState::Pressed {
                request_capture(app);
            }
        })
        .map_err(|e| format!("{accel} could not be registered (taken by another app?): {e}"))
}

fn build_tray(app: &tauri::App) -> tauri::Result<()> {
    let capture = MenuItem::with_id(app, "capture", "Найти на экране", true, None::<&str>)?;
    let settings = MenuItem::with_id(app, "settings", "Настройки", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Выход", true, None::<&str>)?;
    let separator = PredefinedMenuItem::separator(app)?;
    let menu = Menu::with_items(app, &[&capture, &settings, &separator, &quit])?;

    let mut tray = TrayIconBuilder::with_id("main")
        .tooltip("Visual Search")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "capture" => request_capture(app),
            "settings" => show_main(app),
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                request_capture(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;
    Ok(())
}

pub fn run() {
    let registry = match EngineRegistry::bundled() {
        Ok(r) => r,
        Err(e) => {
            eprintln!("visual-search: bundled engines.json is invalid: {e}");
            std::process::exit(1);
        }
    };

    let result = tauri::Builder::default()
        // Must be registered first so a second launch exits immediately.
        .plugin(tauri_plugin_single_instance::init(|app, argv, _cwd| {
            if argv.iter().any(|a| a == CAPTURE_ARG) {
                request_capture(app);
            } else {
                show_main(app);
            }
        }))
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .plugin(tauri_plugin_opener::init())
        .manage(AppState {
            registry,
            settings: Mutex::new(Settings::default()),
            hotkey_error: Mutex::new(None),
            session: session::detect(),
        })
        .setup(|app| {
            build_tray(app)?;
            let handle = app.handle().clone();
            if let Err(e) = register_hotkey(&handle) {
                eprintln!("visual-search: {e}");
                if let Ok(mut slot) = app.state::<AppState>().hotkey_error.lock() {
                    *slot = Some(e);
                }
            }
            let args: Vec<String> = std::env::args().collect();
            if args.iter().any(|a| a == CAPTURE_ARG) {
                request_capture(&handle);
            } else if !args.iter().any(|a| a == MINIMIZED_ARG) {
                show_main(&handle);
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            // Tray app: closing the settings window only hides it.
            if let WindowEvent::CloseRequested { api, .. } = event
                && window.label() == "main"
            {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .invoke_handler(tauri::generate_handler![
            app_status,
            list_engines,
            get_settings
        ])
        .run(tauri::generate_context!());

    if let Err(e) = result {
        eprintln!("visual-search: {e}");
        std::process::exit(1);
    }
}
