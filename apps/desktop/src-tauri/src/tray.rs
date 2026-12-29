//! Tray icon and menu. Left click starts a capture; right-click menu reflects
//! the active hotkey and lets the user switch between Drawer and Browser mode.

use crate::i18n::tr;
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager};
use vs_core::settings::{ResultMode, Settings};

use crate::{request_capture, show_main};

const TRAY_ID: &str = "main";

fn shortcut_suffix(app: &AppHandle, settings: &Settings) -> String {
    if app.state::<crate::AppState>().session.is_wayland() {
        return crate::hotkey::current(app)
            .map(|key| format!(" ({key})"))
            .unwrap_or_default();
    }
    format!(" ({})", settings.hotkey)
}

fn build_menu<M: Manager<tauri::Wry>>(
    manager: &M,
    settings: &Settings,
) -> tauri::Result<Menu<tauri::Wry>> {
    let capture = MenuItem::with_id(
        manager,
        "capture",
        tr!(
            "Search the screen{}",
            "Найти на экране{}",
            shortcut_suffix(manager.app_handle(), settings)
        ),
        true,
        None::<&str>,
    )?;
    let sep_top = PredefinedMenuItem::separator(manager)?;
    let mode_drawer = CheckMenuItem::with_id(
        manager,
        "mode_drawer",
        &tr!("Results panel", "Встроенная панель"),
        true,
        settings.result_mode == ResultMode::Drawer,
        None::<&str>,
    )?;
    let mode_browser = CheckMenuItem::with_id(
        manager,
        "mode_browser",
        &tr!("Default browser", "Браузер по умолчанию"),
        true,
        settings.result_mode == ResultMode::Browser,
        None::<&str>,
    )?;
    let sep_bottom = PredefinedMenuItem::separator(manager)?;
    let settings_item = MenuItem::with_id(
        manager,
        "settings",
        tr!("Settings…", "Настройки…"),
        true,
        None::<&str>,
    )?;
    let quit = MenuItem::with_id(manager, "quit", tr!("Quit", "Выход"), true, None::<&str>)?;

    Menu::with_items(
        manager,
        &[
            &capture,
            &sep_top,
            &mode_drawer,
            &mode_browser,
            &sep_bottom,
            &settings_item,
            &quit,
        ],
    )
}

pub(crate) fn init(app: &tauri::App) -> tauri::Result<()> {
    let settings = crate::settings_store::current(app.handle());
    let menu = build_menu(app, &settings)?;

    let mut tray = TrayIconBuilder::with_id(TRAY_ID)
        .tooltip(format!(
            "Lassofind{}",
            shortcut_suffix(app.handle(), &settings)
        ))
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "capture" => request_capture(app),
            "mode_drawer" => crate::settings_store::set_result_mode(app, ResultMode::Drawer),
            "mode_browser" => crate::settings_store::set_result_mode(app, ResultMode::Browser),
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

/// Refreshes tray tooltip and menu items after settings change.
pub(crate) fn refresh(app: &AppHandle) {
    let Some(tray) = app.tray_by_id(TRAY_ID) else {
        return;
    };
    let settings = crate::settings_store::current(app);
    let _ = tray.set_tooltip(Some(format!(
        "Lassofind{}",
        shortcut_suffix(app, &settings)
    )));
    if let Ok(menu) = build_menu(app, &settings) {
        let _ = tray.set_menu(Some(menu));
    }
}
