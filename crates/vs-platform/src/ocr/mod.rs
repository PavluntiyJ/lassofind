//! OCR backends.
//!
//! * Linux (and optional elsewhere): Tesseract through its CLI. No build-time
//!   dependency on libtesseract; the distro package provides the binary and
//!   language data (`tesseract-ocr`, `tesseract-ocr-rus`).
//! * Windows: `Windows.Media.Ocr` (WinRT), see `windows_ocr`.

#[cfg(any(windows, test))]
mod merge;
mod tesseract_cli;
#[cfg(windows)]
mod windows_ocr;

pub use tesseract_cli::TesseractCli;
#[cfg(windows)]
pub use windows_ocr::WindowsOcr;
