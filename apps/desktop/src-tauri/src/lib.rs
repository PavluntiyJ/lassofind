//! Lassofind desktop shell. This file only wires modules together; each
//! module owns its state (`app.manage`) and its IPC commands.
//!
//! | Module           | Owns                                                        |
//! |------------------|-------------------------------------------------------------|
//! | `appearance`     | native theme sync, Win11 Mica/Acrylic backdrops & fallbacks |
//! | `tray`           | tray icon, live hotkey tooltip, and result-mode menu        |
//! | `hotkey`         | global shortcut registration, rebinding, pause/resume       |
//! | `display`        | display-change watcher → `overlay::reconcile`               |
//! | `settings_store` | settings file, `get_settings` / `set_settings`, autostart   |
//! | `overlay`        | overlay window pool, capture, frame protocol, selection     |
//! | `actions`        | routes an overlay/drawer choice to search, clipboard, OCR   |
//! | `search_flow`    | engine search through `vs-search`, browser or drawer        |
//! | `ocr_flow`       | OCR, clipboard, translate, OS language settings             |
//! | `drawer`         | results drawer window, tabs, child webviews, last crop RAM  |

use std::time::Duration;

use crate::i18n::tr;
use serde::Serialize;
use tauri::{AppHandle, Manager, WindowEvent};
use vs_core::engines::{EngineRegistry, EngineSpec};
use vs_core::platform::{CaptureCapabilities, HotkeySupport, LanguageTag};
use vs_platform::session::{self, SessionKind};

mod actions;
mod appearance;
mod display;
mod drawer;
mod hotkey;
mod i18n;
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
    platform: String,
    session: String,
    capture: CaptureCapabilities,
    hotkey: HotkeySupport,
    hotkey_error: Option<String>,
    active_hotkey: Option<String>,
    ocr_engine: Option<String>,
    ocr_languages: Vec<LanguageTag>,
    accent_hex: Option<String>,
    accent_light_hex: Option<String>,
    supports_mica: bool,
}

/// The part of [`AppStatus`] that styles a window. Separate because the full
/// status probes OCR engines, which may start external processes.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct AccentStatus {
    platform: &'static str,
    accent_hex: Option<String>,
    accent_light_hex: Option<String>,
    supports_mica: bool,
}

#[tauri::command]
async fn accent_status() -> AccentStatus {
    let accent = vs_platform::theme::system_accent();
    AccentStatus {
        platform: std::env::consts::OS,
        accent_hex: accent.map(|a| a.accent_hex()),
        accent_light_hex: accent.map(|a| a.accent_light_hex()),
        supports_mica: appearance::supports_mica(),
    }
}

#[tauri::command]
async fn app_status(
    app: AppHandle,
    state: tauri::State<'_, AppState>,
) -> Result<AppStatus, String> {
    let version = app.package_info().version.to_string();
    let session = format!("{:?}", state.session);
    let kind = state.session;
    let supports_mica = appearance::supports_mica();

    tauri::async_runtime::spawn_blocking(move || {
        let capture = vs_platform::default_capturer().capabilities();
        let engine = vs_platform::default_ocr_engine();
        let ocr_engine = engine.as_ref().map(|e| e.name().to_owned());
        let mut ocr_languages = engine
            .and_then(|e| e.available_languages().ok())
            .unwrap_or_default();
        // Different model names can map to the same language tag in the UI.
        let mut seen = std::collections::HashSet::new();
        ocr_languages.retain(|tag| seen.insert(tag.0.to_ascii_lowercase()));
        let accent = vs_platform::theme::system_accent();
        AppStatus {
            version,
            platform: std::env::consts::OS.to_owned(),
            session,
            capture,
            hotkey: hotkey::status(&app, kind),
            hotkey_error: hotkey::last_error(&app),
            active_hotkey: hotkey::current(&app),
            ocr_engine,
            ocr_languages,
            accent_hex: accent.map(|a| a.accent_hex()),
            accent_light_hex: accent.map(|a| a.accent_light_hex()),
            supports_mica,
        }
    })
    .await
    .map_err(|e| {
        tr!(
            "Could not read the app status: {e}",
            "Не удалось получить статус приложения: {e}"
        )
    })
}

#[tauri::command]
fn list_engines(state: tauri::State<'_, AppState>) -> Vec<EngineSpec> {
    state.registry.engines.clone()
}

#[tauri::command]
fn trigger_capture(app: AppHandle, webview: tauri::Webview) {
    // Only a capture started from the panel hides it: with the hotkey the user
    // may want to select something in the results.
    let mut hidden = webview.label() == drawer::DRAWER_UI_WEBVIEW && drawer::hide_for_capture(&app);
    if let Some(main) = app.get_window("main")
        && main.is_visible().unwrap_or(false)
    {
        appearance::set_window_transitions_disabled(&main, true);
        let _ = main.hide();
        hidden = true;
    }
    if hidden {
        if overlay::hides_own_windows(&app) {
            overlay::start_capture(&app, true);
            return;
        }
        let handle = app.clone();
        std::thread::spawn(move || {
            // Flush DWM frames and wait briefly so the hidden window
            // cannot leave a translucent fade ghost in the screen capture.
            vs_platform::theme::flush_dwm();
            vs_platform::theme::flush_dwm();
            std::thread::sleep(Duration::from_millis(200));
            request_capture(&handle);
        });
        return;
    }
    request_capture(&app);
}

/// Entry point for every capture trigger (hotkey, tray, CLI).
pub(crate) fn request_capture(app: &AppHandle) {
    overlay::start_capture(app, false);
}

pub(crate) fn show_main(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let settings = settings_store::current(app);
        appearance::apply_main_window(&window, settings.theme);
        appearance::set_window_transitions_disabled(&window.as_ref().window(), false);
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

pub fn run() {
    let registry = match EngineRegistry::bundled() {
        Ok(r) => r,
        Err(e) => {
            eprintln!("lassofind: bundled engines.json is invalid: {e}");
            std::process::exit(1);
        }
    };

    let session = session::detect();
    let builder = tauri::Builder::default()
        // Must be registered first so a second launch exits immediately.
        .plugin(tauri_plugin_single_instance::init(|app, argv, _cwd| {
            if argv.iter().any(|a| a == CAPTURE_ARG) {
                request_capture(app);
            } else {
                show_main(app);
            }
        }));
    // global-hotkey needs an X server on Linux. Native Wayland uses the portal.
    let builder = if session.is_wayland() {
        builder
    } else {
        builder.plugin(tauri_plugin_global_shortcut::Builder::new().build())
    };
    let result = builder
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec![MINIMIZED_ARG]),
        ))
        .register_asynchronous_uri_scheme_protocol(overlay::FRAME_SCHEME, overlay::frame_protocol)
        .manage(AppState { registry, session })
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
            if let Some(main) = handle.get_webview_window("main") {
                #[cfg(target_os = "linux")]
                appearance::uncover_title_bar_buttons(&main);
                let settings = settings_store::current(&handle);
                appearance::apply_main_window(&main, settings.theme);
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
            if window.label() != "main" {
                return;
            }
            match event {
                // Tray app: closing the settings window only hides it.
                WindowEvent::CloseRequested { api, .. } => {
                    api.prevent_close();
                    hotkey::resume(window.app_handle());
                    let _ = window.hide();
                }
                WindowEvent::Focused(false) => {
                    hotkey::resume(window.app_handle());
                }
                _ => {}
            }
        })
        .invoke_handler(tauri::generate_handler![
            app_status,
            accent_status,
            list_engines,
            trigger_capture,
            settings_store::get_settings,
            settings_store::default_settings,
            settings_store::set_settings,
            hotkey::hotkey_configure,
            hotkey::hotkey_pause,
            hotkey::hotkey_resume,
            overlay::overlay_mounted,
            overlay::overlay_ready,
            overlay::overlay_active_selection,
            overlay::overlay_submit,
            overlay::overlay_cancel,
            drawer::drawer_get_state,
            drawer::drawer_select_tab,
            drawer::drawer_close_tab,
            drawer::drawer_nav,
            drawer::drawer_open_external,
            drawer::drawer_hide,
            drawer::drawer_set_chrome_height,
            drawer::drawer_run_action,
            drawer::drawer_open_settings,
            drawer::drawer_get_zoom,
            drawer::drawer_set_zoom,
            drawer::drawer_dismiss_block,
            ocr_flow::ocr_copy,
            ocr_flow::ocr_translate,
            ocr_flow::copy_text,
            ocr_flow::open_language_settings,
        ])
        .run(tauri::generate_context!());

    if let Err(e) = result {
        eprintln!("lassofind: {e}");
        std::process::exit(1);
    }
}
