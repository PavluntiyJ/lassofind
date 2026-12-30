//! Desktop implementations of the `vs-core` platform traits.
//!
//! | Trait            | Windows            | Linux X11          | Linux Wayland                              |
//! |------------------|--------------------|--------------------|--------------------------------------------|
//! | `ScreenCapturer` | xcap               | xcap               | KWin, xdg-desktop-portal, wlr-screencopy   |
//! | `OcrEngine`      | WinRT              | Tesseract CLI      | Tesseract CLI                              |
//! | `HotkeyService`  | in the Tauri shell | in the Tauri shell | portal or external `lassofind capture` |
//!
//! See docs/architecture.md §4–§6.

pub mod capture;
pub mod display;
pub mod ocr;
pub mod session;
pub mod theme;

use vs_core::platform::{OcrEngine, ScreenCapturer};

/// The capturer for the current session.
pub fn default_capturer() -> Box<dyn ScreenCapturer> {
    Box::new(capture::XcapCapturer::new(session::detect()))
}

/// The display-change watcher for the current platform, if any.
pub fn display_watcher() -> Option<Box<dyn vs_core::platform::DisplayWatcher>> {
    display::platform_watcher()
}

/// Use the same backend for recognition and language diagnostics. A language
/// installed for Tesseract cannot be used by Windows OCR.
pub fn default_ocr_engine() -> Option<Box<dyn OcrEngine>> {
    #[cfg(windows)]
    if let Some(winrt) = ocr::WindowsOcr::new() {
        return Some(Box::new(winrt));
    }
    Some(Box::new(ocr::TesseractCli::locate()?))
}

#[cfg(all(test, windows))]
#[test]
fn prefers_installed_windows_recognizer() {
    if let Some(winrt) = ocr::WindowsOcr::new() {
        let engine = default_ocr_engine().expect("Windows OCR is available");
        assert_eq!(engine.name(), winrt.name());
        assert_eq!(
            engine.available_languages().expect("active languages"),
            winrt.available_languages().expect("Windows languages")
        );
    }
}
