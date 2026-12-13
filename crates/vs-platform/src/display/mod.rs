//! Display configuration watchers: monitor hot-plug, resolution and DPI
//! changes. The shell reconciles its overlay pool on every notification and
//! also re-reads the layout on each capture (spike S1: < 0.1 ms).

use vs_core::platform::DisplayWatcher;

#[cfg(windows)]
mod windows_watcher;

/// `WM_DISPLAYCHANGE` / `WM_DPICHANGED` / `WM_SETTINGCHANGE` on a hidden
/// message window (Windows). `None` elsewhere: Linux relies on the per-capture
/// layout check until the X11/Wayland watchers land (stage 3).
pub fn platform_watcher() -> Option<Box<dyn DisplayWatcher>> {
    #[cfg(windows)]
    {
        Some(Box::new(windows_watcher::WindowsDisplayWatcher::default()))
    }
    #[cfg(not(windows))]
    {
        None
    }
}
