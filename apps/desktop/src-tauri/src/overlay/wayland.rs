//! The webview overlay on Wayland without layer-shell (GNOME). A client cannot
//! move a toplevel there, so each window goes fullscreen on its own output.
use gtk::prelude::*;
use tauri::WebviewWindow;
use vs_core::geometry::PhysicalRect;

pub(super) fn fullscreen(window: &WebviewWindow, rect: PhysicalRect) {
    let w = window.clone();
    let _ = window.run_on_main_thread(move || {
        let Ok(win) = w.gtk_window() else { return };
        let display = gtk::prelude::WidgetExt::display(&win);
        let index = (0..display.n_monitors()).find(|&i| {
            display.monitor(i).is_some_and(|m| {
                let r = m.geometry();
                (r.x(), r.y()) == (rect.x, rect.y)
            })
        });
        if let Some(i) = index {
            win.fullscreen_on_monitor(&display.default_screen(), i);
        } else {
            win.fullscreen();
        }
    });
}

/// Only change the overlay's settings. The webkit2gtk Rust bindings end
/// at 2.40; resolve the optional WebKitFeature API (2.42+) at runtime.
pub(super) fn prefer_native_refresh(window: &WebviewWindow) {
    let _ = window.with_webview(|webview| {
        let Some(settings) = webkit2gtk::WebViewExt::settings(&webview.inner()) else {
            return;
        };
        if !matches!(disable_60fps_preference(&settings), Ok(true)) {
            eprintln!("lassofind: WebKit's native refresh preference is unavailable");
        }
    });
}

fn disable_60fps_preference(settings: &webkit2gtk::Settings) -> Result<bool, libloading::Error> {
    use libloading::os::unix::Library;
    use std::ffi::{CStr, c_char, c_int, c_void};
    type Ptr = *mut c_void;
    let lib = Library::this();
    // SAFETY: signatures are from WebKitSettings.h and WebKitFeature.h.
    // The WebKitWebView owns its settings. Feature entries and identifiers
    // are borrowed until the list is released, all on the GTK thread.
    unsafe {
        let all = lib.get::<unsafe extern "C" fn() -> Ptr>(b"webkit_settings_get_all_features")?;
        let release = lib.get::<unsafe extern "C" fn(Ptr)>(b"webkit_feature_list_unref")?;
        let len =
            lib.get::<unsafe extern "C" fn(Ptr) -> usize>(b"webkit_feature_list_get_length")?;
        let at = lib.get::<unsafe extern "C" fn(Ptr, usize) -> Ptr>(b"webkit_feature_list_get")?;
        let name = lib
            .get::<unsafe extern "C" fn(Ptr) -> *const c_char>(b"webkit_feature_get_identifier")?;
        let set = lib
            .get::<unsafe extern "C" fn(Ptr, Ptr, c_int)>(b"webkit_settings_set_feature_enabled")?;
        let get = lib.get::<unsafe extern "C" fn(Ptr, Ptr) -> c_int>(
            b"webkit_settings_get_feature_enabled",
        )?;
        let list = all();
        if list.is_null() {
            return Ok(false);
        }
        let mut applied = false;
        for i in 0..len(list) {
            let item = at(list, i);
            let id = name(item);
            if !id.is_null() && CStr::from_ptr(id) == c"PreferPageRenderingUpdatesNear60FPS" {
                let ptr = settings.as_ptr().cast();
                set(ptr, item, 0);
                applied = get(ptr, item) == 0;
                break;
            }
        }
        release(list);
        Ok(applied)
    }
}
