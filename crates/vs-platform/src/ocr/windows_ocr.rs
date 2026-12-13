//! `Windows.Media.Ocr` (WinRT). Ships with Windows 10/11; languages come from
//! the installed language packs (Settings → Time & language → Language).

use image::RgbaImage;
use vs_core::platform::{LanguageTag, OcrEngine, OcrResult, PlatformError, PlatformResult};

#[derive(Debug, Default)]
pub struct WindowsOcr {
    _private: (),
}

impl WindowsOcr {
    /// `None` when the OCR API is unavailable (e.g. Windows N without media pack).
    pub fn new() -> Option<Self> {
        None
    }
}

impl OcrEngine for WindowsOcr {
    fn name(&self) -> &'static str {
        "windows-media-ocr"
    }

    fn available_languages(&self) -> PlatformResult<Vec<LanguageTag>> {
        Err(PlatformError::Unsupported("not implemented yet".into()))
    }

    fn recognize(
        &self,
        _image: &RgbaImage,
        _languages: &[LanguageTag],
    ) -> PlatformResult<OcrResult> {
        Err(PlatformError::Unsupported("not implemented yet".into()))
    }
}
