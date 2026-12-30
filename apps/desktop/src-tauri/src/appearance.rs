//! Native window theme synchronisation and Windows 11 Mica / Acrylic backdrops
//! with opaque fallbacks on Windows 10 and Linux.

use tauri::utils::config::WindowEffectsConfig;
use tauri::window::Color;
#[cfg(windows)]
use tauri::window::{Effect, EffectState, EffectsBuilder};
use tauri::{AppHandle, Manager, Theme, Webview, WebviewWindow, Window};
use vs_core::settings::{Settings, ThemePreference};

pub(crate) fn supports_mica() -> bool {
    vs_platform::theme::is_windows_11()
}

pub(crate) fn to_tauri_theme(pref: ThemePreference) -> Option<Theme> {
    match pref {
        ThemePreference::System => None,
        ThemePreference::Dark => Some(Theme::Dark),
        ThemePreference::Light => Some(Theme::Light),
    }
}

fn solid_background(pref: ThemePreference, window_theme: Option<Theme>) -> Color {
    let is_light = match pref {
        ThemePreference::Light => true,
        ThemePreference::Dark => false,
        ThemePreference::System => matches!(window_theme, Some(Theme::Light)),
    };
    if is_light {
        Color(243, 243, 243, 255)
    } else {
        Color(32, 32, 32, 255)
    }
}

#[cfg(windows)]
fn mica_effects_with_state(pref: ThemePreference, state: EffectState) -> WindowEffectsConfig {
    let effect = match pref {
        ThemePreference::System => Effect::Mica,
        ThemePreference::Dark => Effect::MicaDark,
        ThemePreference::Light => Effect::MicaLight,
    };
    EffectsBuilder::new().effect(effect).state(state).build()
}

#[cfg(windows)]
fn mica_effects(pref: ThemePreference) -> WindowEffectsConfig {
    mica_effects_with_state(pref, EffectState::FollowsWindowActiveState)
}

#[cfg(windows)]
fn mica_effects_active(pref: ThemePreference) -> WindowEffectsConfig {
    mica_effects_with_state(pref, EffectState::Active)
}

#[cfg(windows)]
fn apply_win11_backdrop_for_webview_window(window: &WebviewWindow, pref: ThemePreference) {
    if let Ok(hwnd) = window.hwnd() {
        vs_platform::theme::extend_frame_for_backdrop(hwnd.0 as isize);
    }
    let _ = window.set_background_color(Some(Color(0, 0, 0, 0)));
    let _ = window.set_effects(mica_effects(pref));
}

#[cfg(not(windows))]
fn apply_win11_backdrop_for_webview_window(_window: &WebviewWindow, _pref: ThemePreference) {}

#[cfg(windows)]
fn apply_win11_backdrop_for_drawer(
    window: &Window,
    ui_webview: Option<&Webview>,
    pref: ThemePreference,
) {
    if let Ok(hwnd) = window.hwnd() {
        let raw = hwnd.0 as isize;
        vs_platform::theme::set_rounded_corners(raw);
        vs_platform::theme::extend_frame_for_backdrop(raw);
    }
    if let Some(ui) = ui_webview {
        let _ = ui.set_background_color(Some(Color(0, 0, 0, 0)));
    }
    let _ = window.set_effects(mica_effects_active(pref));
}

#[cfg(not(windows))]
fn apply_win11_backdrop_for_drawer(
    _window: &Window,
    _ui_webview: Option<&Webview>,
    _pref: ThemePreference,
) {
}

#[cfg(windows)]
pub(crate) fn set_window_transitions_disabled(window: &Window, disabled: bool) {
    if let Ok(hwnd) = window.hwnd() {
        vs_platform::theme::set_transitions_disabled(hwnd.0 as isize, disabled);
    }
}

#[cfg(not(windows))]
pub(crate) fn set_window_transitions_disabled(_window: &Window, _disabled: bool) {}

/// Makes the title bar buttons clickable on Wayland. tao puts its title bar in
/// an event box that covers the buttons until GTK rebuilds them, so in a new
/// window minimize, maximize and close ignore clicks.
#[cfg(target_os = "linux")]
pub(crate) fn uncover_title_bar_buttons(window: &WebviewWindow) {
    use gtk::prelude::{Cast, EventBoxExt, GtkWindowExt};

    if let Ok(window) = window.gtk_window()
        && let Some(title_bar) = window.titlebar()
        && let Ok(event_box) = title_bar.downcast::<gtk::EventBox>()
    {
        event_box.set_above_child(false);
    }
}

pub(crate) fn apply_main_window(window: &WebviewWindow, pref: ThemePreference) {
    let _ = window.set_theme(to_tauri_theme(pref));
    if supports_mica() {
        apply_win11_backdrop_for_webview_window(window, pref);
    } else {
        let resolved = window.theme().ok();
        let _ = window.set_effects(None::<WindowEffectsConfig>);
        let _ = window.set_background_color(Some(solid_background(pref, resolved)));
    }
}

pub(crate) fn apply_drawer_window(
    window: &Window,
    ui_webview: Option<&Webview>,
    pref: ThemePreference,
) {
    let _ = window.set_theme(to_tauri_theme(pref));
    if supports_mica() {
        apply_win11_backdrop_for_drawer(window, ui_webview, pref);
    } else {
        let resolved = window.theme().ok();
        let _ = window.set_effects(None::<WindowEffectsConfig>);
        if let Some(ui) = ui_webview {
            let _ = ui.set_background_color(Some(solid_background(pref, resolved)));
        }
    }
}

pub(crate) fn drawer_ui_initial_color(pref: ThemePreference) -> Color {
    if supports_mica() {
        Color(0, 0, 0, 0)
    } else {
        solid_background(pref, None)
    }
}

pub(crate) fn drawer_content_background(
    pref: ThemePreference,
    window_theme: Option<Theme>,
) -> Color {
    solid_background(pref, window_theme)
}

pub(crate) fn apply_settings(app: &AppHandle, settings: &Settings) {
    if let Some(main) = app.get_webview_window("main") {
        apply_main_window(&main, settings.theme);
    }
    if let Some(drawer) = app.get_window("drawer") {
        let ui = app.get_webview("drawer-ui");
        apply_drawer_window(&drawer, ui.as_ref(), settings.theme);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_theme_preferences_to_tauri_theme() {
        assert_eq!(to_tauri_theme(ThemePreference::System), None);
        assert_eq!(to_tauri_theme(ThemePreference::Dark), Some(Theme::Dark));
        assert_eq!(to_tauri_theme(ThemePreference::Light), Some(Theme::Light));
    }

    #[test]
    fn resolves_solid_backgrounds_for_light_dark_and_system() {
        assert_eq!(
            solid_background(ThemePreference::Light, Some(Theme::Dark)),
            Color(243, 243, 243, 255)
        );
        assert_eq!(
            solid_background(ThemePreference::Dark, Some(Theme::Light)),
            Color(32, 32, 32, 255)
        );
        assert_eq!(
            solid_background(ThemePreference::System, Some(Theme::Light)),
            Color(243, 243, 243, 255)
        );
        assert_eq!(
            solid_background(ThemePreference::System, Some(Theme::Dark)),
            Color(32, 32, 32, 255)
        );
    }
}
