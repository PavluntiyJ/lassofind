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

use vs_core::platform::{LanguageTag, OcrEngine, ScreenCapturer};

/// The capturer for the current session.
pub fn default_capturer() -> Box<dyn ScreenCapturer> {
    Box::new(capture::XcapCapturer::new(session::detect()))
}

/// The display-change watcher for the current platform, if any.
pub fn display_watcher() -> Option<Box<dyn vs_core::platform::DisplayWatcher>> {
    display::platform_watcher()
}

/// OCR engines usable right now, best first.
pub fn available_ocr_engines() -> Vec<Box<dyn OcrEngine>> {
    let mut engines: Vec<Box<dyn OcrEngine>> = Vec::new();
    #[cfg(windows)]
    if let Some(winrt) = ocr::WindowsOcr::new() {
        engines.push(Box::new(winrt));
    }
    if let Some(tesseract) = ocr::TesseractCli::locate() {
        engines.push(Box::new(tesseract));
    }
    engines
}

/// Deduplicated OCR language tags installed on this machine across available engines.
pub fn available_ocr_languages() -> Vec<LanguageTag> {
    ocr_languages(&available_ocr_engines())
}

/// Like [`available_ocr_languages`], for engines that were already looked up.
/// Looking them up may start a process.
pub fn ocr_languages(engines: &[Box<dyn OcrEngine>]) -> Vec<LanguageTag> {
    let mut out: Vec<LanguageTag> = Vec::new();
    for engine in engines {
        if let Ok(langs) = engine.available_languages() {
            for lang in langs {
                if !out
                    .iter()
                    .any(|existing| existing.0.eq_ignore_ascii_case(&lang.0))
                {
                    out.push(lang);
                }
            }
        }
    }
    out
}
