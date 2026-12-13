//! Visual Search desktop shell. This file only wires modules together; each
//! module owns its state (`app.manage`) and its IPC commands.
//!
//! | Module           | Owns                                                        |
//! |------------------|-------------------------------------------------------------|
//! | `tray`           | tray icon and menu                                          |
//! | `hotkey`         | global shortcut registration and rebinding                  |
//! | `display`        | display-change watcher → `overlay::reconcile`               |
//! | `settings_store` | settings file, `get_settings` / `set_settings`, autostart   |
//! | `overlay`        | overlay window pool, capture, frame protocol, selection     |
//! | `actions`        | routes an overlay choice to search or OCR                   |
//! | `search_flow`    | engine search through `vs-search`, browser or drawer        |
//! | `ocr_flow`       | OCR, clipboard, translate                                   |
//! | `drawer`         | results drawer window, tabs, child webviews                 |

use serde::Serialize;
use tauri::{AppHandle, Manager, WindowEvent};
use vs_core::engines::{EngineRegistry, EngineSpec};
use vs_core::platform::{CaptureCapabilities, HotkeySupport};
use vs_platform::session::{self, SessionKind};

mod actions;
mod display;
mod drawer;
mod hotkey;
mod ocr_flow;
mod overlay;
mod search_flow;
mod settings_store;
mod tray;

/// CLI argument that triggers a capture in the running instance. On Wayland
/// without the GlobalShortcuts portal this is how users bind a shortcut.
pub const CAPTURE_ARG: &str = "capture";
/// Start without showing the settings window (autostart).
pub const MINIMIZED_ARG: &str = "--minimized";

/// Immutable app-wide facts. Mutable state lives in the owning modules.
pub(crate) struct AppState {
    pub registry: EngineRegistry,
    pub session: SessionKind,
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

#[tauri::command]
fn app_status(app: AppHandle, state: tauri::State<'_, AppState>) -> AppStatus {
    AppStatus {
        version: app.package_info().version.to_string(),
        session: format!("{:?}", state.session),
        capture: vs_platform::default_capturer().capabilities(),
        hotkey: hotkey::support(state.session),
        hotkey_error: hotkey::last_error(&app),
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
fn trigger_capture(app: AppHandle) {
    request_capture(&app);
}

/// Entry point for every capture trigger (hotkey, tray, CLI).
pub(crate) fn request_capture(app: &AppHandle) {
    overlay::start_capture(app);
}

pub(crate) fn show_main(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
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
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec![MINIMIZED_ARG]),
        ))
        .register_asynchronous_uri_scheme_protocol(overlay::FRAME_SCHEME, overlay::frame_protocol)
        .manage(AppState {
            registry,
            session: session::detect(),
        })
        .setup(|app| {
            settings_store::init(app)?;
            tray::init(app)?;
            hotkey::init(app)?;
            overlay::init(app)?;
            drawer::init(app)?;
            ocr_flow::init(app)?;
            search_flow::init(app)?;
            display::init(app)?;

            let handle = app.handle().clone();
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
            trigger_capture,
            settings_store::get_settings,
            settings_store::set_settings,
            overlay::overlay_ready,
            overlay::overlay_submit,
            overlay::overlay_cancel,
            drawer::drawer_get_state,
            drawer::drawer_select_tab,
            drawer::drawer_close_tab,
            drawer::drawer_nav,
            drawer::drawer_open_external,
            drawer::drawer_hide,
            ocr_flow::ocr_copy,
            ocr_flow::ocr_translate,
        ])
        .run(tauri::generate_context!());

    if let Err(e) = result {
        eprintln!("visual-search: {e}");
        std::process::exit(1);
    }
}
