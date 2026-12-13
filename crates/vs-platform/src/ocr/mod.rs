//! OCR backends.
//!
//! * Linux (and optional elsewhere): Tesseract through its CLI. No build-time
//!   dependency on libtesseract; the distro package provides the binary and
//!   language data (`tesseract-ocr`, `tesseract-ocr-rus`).
//! * Windows: `Windows.Media.Ocr` (WinRT), added with the Windows MVP.

mod tesseract_cli;

pub use tesseract_cli::TesseractCli;
