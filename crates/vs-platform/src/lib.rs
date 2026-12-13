//! Desktop implementations of the `vs-core` platform traits.
//!
//! | Trait            | Windows            | Linux X11        | Linux Wayland                          |
//! |------------------|--------------------|------------------|----------------------------------------|
//! | `ScreenCapturer` | xcap               | xcap             | xcap → xdg-desktop-portal / wlr-screencopy |
//! | `OcrEngine`      | WinRT (planned)    | Tesseract CLI    | Tesseract CLI                          |
//! | `HotkeyService`  | in the Tauri shell | in the Tauri shell | portal or external `visual-search capture` |
//!
//! See docs/architecture.md §4–§6.

pub mod capture;
pub mod ocr;
pub mod session;

use vs_core::platform::{OcrEngine, ScreenCapturer};

/// The capturer for the current session.
pub fn default_capturer() -> Box<dyn ScreenCapturer> {
    Box::new(capture::XcapCapturer::new(session::detect()))
}

/// OCR engines usable right now, best first.
pub fn available_ocr_engines() -> Vec<Box<dyn OcrEngine>> {
    let mut engines: Vec<Box<dyn OcrEngine>> = Vec::new();
    if let Some(tesseract) = ocr::TesseractCli::locate() {
        engines.push(Box::new(tesseract));
    }
    engines
}
