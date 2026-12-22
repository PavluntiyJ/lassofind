//! `Windows.Media.Ocr` (WinRT). Ships with Windows 10/11; languages come from
//! the installed language packs (Settings → Time & language → Language, the
//! "Optical character recognition" feature of a language).
//!
//! # Language selection
//!
//! A Windows OCR engine is bound to exactly one language. For a list of
//! requested languages we:
//!
//! 1. keep the requested languages that are installed (exact tag first, then
//!    same primary subtag, so `en` matches an installed `en-US`), preserving
//!    request order;
//! 2. if none is installed, fall back to the user-profile languages;
//! 3. with one candidate use it; with several (at most [`MAX_CANDIDATES`])
//!    run each and keep the best by [`score`]: first the number of letters in
//!    the language's *own non-Latin script* (a Russian model reading Cyrillic
//!    text beats an English model that turns it into Latin look-alikes), then
//!    the total number of letters and digits read, then request order.
//!
//! A Cyrillic winner is then combined with the Latin reading by
//! [`super::merge`], because a Cyrillic model turns Latin capitals into
//! look-alikes.

use std::cell::Cell;

use image::{Rgba, RgbaImage, imageops::FilterType};
use vs_core::geometry::PhysicalRect;
use vs_core::platform::{
    LanguageTag, OcrEngine, OcrLine, OcrResult, OcrWord, PlatformError, PlatformResult,
};
use windows::Globalization::Language;
use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::{OcrEngine as WinOcrEngine, OcrResult as WinOcrResult};
use windows::Storage::Streams::DataWriter;
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize};
use windows::core::HSTRING;

/// Languages tried at most per `recognize` call.
const MAX_CANDIDATES: usize = 3;
/// Crops shorter than this (in pixels, after upscaling) are enlarged.
const TARGET_MIN_HEIGHT: u32 = 120;
/// Taller crops up to this height are doubled: they often hold 11–14 px UI text.
const DOUBLE_MAX_HEIGHT: u32 = 800;
/// Upscaling never exceeds this factor.
const MAX_UPSCALE: f64 = 3.0;
/// Both dimensions are padded up to this size.
const MIN_DIMENSION: u32 = 64;

#[derive(Debug, Default)]
pub struct WindowsOcr {
    _private: (),
}

impl WindowsOcr {
    /// `None` when the OCR API is unavailable (e.g. Windows N without media
    /// pack) or no recognizer language is installed.
    pub fn new() -> Option<Self> {
        ensure_mta();
        let langs = WinOcrEngine::AvailableRecognizerLanguages().ok()?;
        (langs.Size().ok()? > 0).then_some(Self { _private: () })
    }
}

thread_local! {
    static APARTMENT: Cell<bool> = const { Cell::new(false) };
}

/// Joins the multithreaded apartment once per thread. A thread that is
/// already an STA (UI thread) keeps its apartment; the error is expected.
fn ensure_mta() {
    APARTMENT.with(|done| {
        if !done.get() {
            // SAFETY: plain COM initialisation of the calling thread.
            let _ = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
            done.set(true);
        }
    });
}

fn werr(context: &str, e: windows::core::Error) -> PlatformError {
    PlatformError::Backend(format!("{context}: {e}"))
}

fn installed_languages() -> PlatformResult<Vec<LanguageTag>> {
    ensure_mta();
    let langs = WinOcrEngine::AvailableRecognizerLanguages()
        .map_err(|e| werr("AvailableRecognizerLanguages", e))?;
    let mut out = Vec::new();
    for lang in langs {
        let tag = lang
            .LanguageTag()
            .map_err(|e| werr("LanguageTag", e))?
            .to_string();
        out.push(LanguageTag(tag));
    }
    Ok(out)
}

impl OcrEngine for WindowsOcr {
    fn name(&self) -> &'static str {
        "windows-media-ocr"
    }

    fn available_languages(&self) -> PlatformResult<Vec<LanguageTag>> {
        installed_languages()
    }

    fn recognize(&self, image: &RgbaImage, languages: &[LanguageTag]) -> PlatformResult<OcrResult> {
        ensure_mta();
        let (w, h) = image.dimensions();
        if w == 0 || h == 0 {
            return Ok(OcrResult::default());
        }
        let max_dim =
            WinOcrEngine::MaxImageDimension().map_err(|e| werr("MaxImageDimension", e))?;
        let prepared = prepare(image, max_dim);
        let bitmap = to_software_bitmap(&prepared.image)?;

        let installed = installed_languages()?;
        let candidates = choose_candidates(languages, &installed);
        let mut engines: Vec<(WinOcrEngine, LanguageTag)> = Vec::new();
        for tag in &candidates {
            let lang = Language::CreateLanguage(&HSTRING::from(tag.0.as_str()))
                .map_err(|e| werr("CreateLanguage", e))?;
            if let Ok(engine) = WinOcrEngine::TryCreateFromLanguage(&lang) {
                engines.push((engine, tag.clone()));
            }
        }
        if engines.is_empty() {
            // Nothing requested is installed: user-profile languages.
            let engine = WinOcrEngine::TryCreateFromUserProfileLanguages().map_err(|_| {
                PlatformError::Missing(
                    "no Windows OCR language is installed (add a language with the \
                     \"Optical character recognition\" feature)"
                        .into(),
                )
            })?;
            let tag = engine
                .RecognizerLanguage()
                .and_then(|l| l.LanguageTag())
                .map(|t| LanguageTag(t.to_string()))
                .unwrap_or_else(|_| LanguageTag("und".into()));
            engines.push((engine, tag));
        }

        let mut results = Vec::with_capacity(engines.len());
        // Start every model first so they run in parallel.
        let running = engines
            .iter()
            .map(|(engine, tag)| {
                engine
                    .RecognizeAsync(&bitmap)
                    .map(|op| (op, tag))
                    .map_err(|e| werr("RecognizeAsync", e))
            })
            .collect::<PlatformResult<Vec<_>>>()?;
        for (order, (op, tag)) in running.into_iter().enumerate() {
            let raw = op.get().map_err(|e| werr("OCR", e))?;
            let result = read_result(&raw, tag, &prepared, (w, h))?;
            let s = score(&result.text(), &tag.0, order);
            results.push((s, script_of(&tag.0), order, result));
        }
        let best = (0..results.len())
            .max_by_key(|i| results[*i].0)
            .ok_or_else(|| PlatformError::Backend("no OCR result".into()))?;
        let (_, script, order, result) = results.swap_remove(best);
        if script != TagScript::Cyrillic {
            return Ok(result);
        }
        let latin = results
            .into_iter()
            .filter(|(_, s, ..)| *s == TagScript::Latin)
            .min_by_key(|(_, _, o, _)| *o);
        Ok(match latin {
            Some((_, _, latin_order, latin)) => {
                super::merge::merge(result, latin, latin_order < order)
            }
            None => result,
        })
    }
}

fn read_result(
    result: &WinOcrResult,
    tag: &LanguageTag,
    prepared: &Prepared,
    original: (u32, u32),
) -> PlatformResult<OcrResult> {
    let mut lines = Vec::new();
    for line in result.Lines().map_err(|e| werr("Lines", e))? {
        let mut words = Vec::new();
        for word in line.Words().map_err(|e| werr("Words", e))? {
            let r = word.BoundingRect().map_err(|e| werr("BoundingRect", e))?;
            words.push(OcrWord {
                text: word.Text().map_err(|e| werr("Text", e))?.to_string(),
                bbox: map_rect(
                    (r.X, r.Y, r.Width, r.Height),
                    prepared.scale,
                    prepared.pad,
                    original,
                ),
            });
        }
        let bbox = words
            .iter()
            .map(|w| w.bbox)
            .reduce(|a, b| a.union(&b))
            .unwrap_or_default();
        lines.push(OcrLine {
            text: line.Text().map_err(|e| werr("Text", e))?.to_string(),
            bbox,
            words,
        });
    }
    Ok(OcrResult {
        lines,
        languages: vec![tag.clone()],
    })
}

fn to_software_bitmap(img: &RgbaImage) -> PlatformResult<SoftwareBitmap> {
    let (w, h) = img.dimensions();
    let mut bgra = img.as_raw().clone();
    #[allow(clippy::chunks_exact_to_as_chunks)]
    for px in bgra.chunks_exact_mut(4) {
        px.swap(0, 2);
    }
    let writer = DataWriter::new().map_err(|e| werr("DataWriter", e))?;
    writer
        .WriteBytes(&bgra)
        .map_err(|e| werr("WriteBytes", e))?;
    let buffer = writer.DetachBuffer().map_err(|e| werr("DetachBuffer", e))?;
    SoftwareBitmap::CreateCopyFromBuffer(
        &buffer,
        BitmapPixelFormat::Bgra8,
        i32::try_from(w).map_err(|_| PlatformError::Backend("image too wide".into()))?,
        i32::try_from(h).map_err(|_| PlatformError::Backend("image too tall".into()))?,
    )
    .map_err(|e| werr("CreateCopyFromBuffer", e))
}

// ------------------------------------------------------------ pure helpers --

/// Image prepared for the engine plus the transform back to the original.
struct Prepared {
    image: RgbaImage,
    /// Prepared pixels per original pixel.
    scale: f64,
    /// Padding added on the left/top, in prepared pixels.
    pad: (u32, u32),
}

/// Scale factor for a `w`×`h` crop: small crops are enlarged (Windows OCR is
/// poor on text under ~20–40 px), huge ones shrunk to `max_dim`.
pub(crate) fn plan_scale(w: u32, h: u32, max_dim: u32) -> f64 {
    let (wf, hf) = (f64::from(w.max(1)), f64::from(h.max(1)));
    let mut scale = 1.0;
    if h < TARGET_MIN_HEIGHT {
        scale = (f64::from(TARGET_MIN_HEIGHT) / hf).clamp(2.0, MAX_UPSCALE);
    } else if h <= DOUBLE_MAX_HEIGHT {
        scale = 2.0;
    }
    let longest = wf.max(hf) * scale;
    let limit = f64::from(max_dim.saturating_sub(2 * MIN_DIMENSION).max(MIN_DIMENSION));
    if longest > limit {
        scale *= limit / longest;
    }
    scale
}

/// Maps a rectangle in prepared-image pixels back to original pixels,
/// clamped to the original bounds.
pub(crate) fn map_rect(
    (x, y, w, h): (f32, f32, f32, f32),
    scale: f64,
    pad: (u32, u32),
    (ow, oh): (u32, u32),
) -> PhysicalRect {
    let to_orig = |v: f32, p: u32| (f64::from(v) - f64::from(p)) / scale;
    let x0 = to_orig(x, pad.0).floor().clamp(0.0, f64::from(ow));
    let y0 = to_orig(y, pad.1).floor().clamp(0.0, f64::from(oh));
    let x1 = to_orig(x + w, pad.0).ceil().clamp(x0, f64::from(ow));
    let y1 = to_orig(y + h, pad.1).ceil().clamp(y0, f64::from(oh));
    // Values are clamped to image dimensions, so the casts are lossless.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    PhysicalRect::new(x0 as i32, y0 as i32, (x1 - x0) as u32, (y1 - y0) as u32)
}

fn prepare(image: &RgbaImage, max_dim: u32) -> Prepared {
    let (w, h) = image.dimensions();
    // Flatten transparency onto white (masked lasso corners, premultiplied
    // alpha would otherwise read as black).
    let mut flat = image.clone();
    for p in flat.pixels_mut() {
        let a = u32::from(p.0[3]);
        if a != 255 {
            for c in &mut p.0[..3] {
                *c = ((u32::from(*c) * a + 255 * (255 - a)) / 255) as u8;
            }
            p.0[3] = 255;
        }
    }
    let scale = plan_scale(w, h, max_dim);
    let scaled = if (scale - 1.0).abs() < 0.01 {
        flat
    } else {
        let nw = ((f64::from(w) * scale).round() as u32).max(1);
        let nh = ((f64::from(h) * scale).round() as u32).max(1);
        let filter = if scale > 1.0 {
            FilterType::CatmullRom
        } else {
            FilterType::Triangle
        };
        image::imageops::resize(&flat, nw, nh, filter)
    };
    let (sw, sh) = scaled.dimensions();
    let (tw, th) = (sw.max(MIN_DIMENSION), sh.max(MIN_DIMENSION));
    if (tw, th) == (sw, sh) {
        return Prepared {
            image: scaled,
            scale,
            pad: (0, 0),
        };
    }
    let bg = *scaled.get_pixel(0, 0);
    let mut padded = RgbaImage::from_pixel(tw, th, Rgba([bg.0[0], bg.0[1], bg.0[2], 255]));
    let (px, py) = ((tw - sw) / 2, (th - sh) / 2);
    image::imageops::replace(&mut padded, &scaled, i64::from(px), i64::from(py));
    Prepared {
        image: padded,
        scale,
        pad: (px, py),
    }
}

/// Requested languages that are installed, in request order, deduplicated and
/// capped at [`MAX_CANDIDATES`]. Empty request → first installed language is
/// not assumed; the caller falls back to the user profile.
pub(crate) fn choose_candidates(
    requested: &[LanguageTag],
    installed: &[LanguageTag],
) -> Vec<LanguageTag> {
    let primary = |t: &str| {
        t.split(['-', '_'])
            .next()
            .unwrap_or("")
            .to_ascii_lowercase()
    };
    let mut out: Vec<LanguageTag> = Vec::new();
    for req in requested {
        let found = installed
            .iter()
            .find(|i| i.0.eq_ignore_ascii_case(&req.0))
            .or_else(|| installed.iter().find(|i| primary(&i.0) == primary(&req.0)));
        if let Some(tag) = found
            && !out.contains(tag)
        {
            out.push(tag.clone());
        }
        if out.len() == MAX_CANDIDATES {
            break;
        }
    }
    out
}

/// Higher is better; field order is the comparison order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Score {
    native_script: usize,
    alnum: usize,
    /// Earlier request wins ties.
    earlier: std::cmp::Reverse<usize>,
}

fn is_cyrillic(c: char) -> bool {
    matches!(c, '\u{0400}'..='\u{052F}')
}

fn is_cjk(c: char) -> bool {
    matches!(c, '\u{3040}'..='\u{30FF}' | '\u{3400}'..='\u{9FFF}' | '\u{AC00}'..='\u{D7AF}')
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TagScript {
    Cyrillic,
    Cjk,
    Latin,
    Other,
}

fn script_of(tag: &str) -> TagScript {
    let lower = tag.to_ascii_lowercase();
    if lower.contains("-latn") {
        return TagScript::Latin;
    }
    match lower.split(['-', '_']).next().unwrap_or("") {
        "ru" | "uk" | "be" | "bg" | "kk" | "sr" | "mk" | "mn" => TagScript::Cyrillic,
        "zh" | "ja" | "ko" => TagScript::Cjk,
        "ar" | "el" | "he" | "hi" | "th" => TagScript::Other,
        _ => TagScript::Latin,
    }
}

pub(crate) fn score(text: &str, tag: &str, order: usize) -> Score {
    let native: fn(char) -> bool = match script_of(tag) {
        TagScript::Cyrillic => is_cyrillic,
        TagScript::Cjk => is_cjk,
        TagScript::Latin | TagScript::Other => |_| false,
    };
    Score {
        native_script: text.chars().filter(|c| native(*c)).count(),
        alnum: text.chars().filter(|c| c.is_alphanumeric()).count(),
        earlier: std::cmp::Reverse(order),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::{COLORREF, RECT};
    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, CreateFontW,
        DIB_RGB_COLORS, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, DeleteDC, DeleteObject,
        DrawTextW, FONT_CHARSET, FONT_CLIP_PRECISION, FONT_OUTPUT_PRECISION, FONT_QUALITY, HGDIOBJ,
        SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
    };
    use windows::core::w;

    fn tag(s: &str) -> LanguageTag {
        LanguageTag(s.into())
    }

    /// Renders black text on white into an in-memory DIB (no window).
    fn render(text: &str, height_px: i32) -> RgbaImage {
        let wide: Vec<u16> = text.encode_utf16().collect();
        let (w, h) = (((wide.len() as i32) * height_px).max(200), height_px * 2);
        // SAFETY: GDI calls on a private memory DC and DIB section that are
        // released before returning; the DIB pointer is valid for w*h*4 bytes.
        unsafe {
            let dc = CreateCompatibleDC(None);
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            let bmp =
                CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0).expect("dib");
            let old = SelectObject(dc, HGDIOBJ(bmp.0));
            let buf = std::slice::from_raw_parts_mut(bits.cast::<u8>(), (w * h * 4) as usize);
            buf.fill(255);
            let font = CreateFontW(
                -height_px,
                0,
                0,
                0,
                400,
                0,
                0,
                0,
                FONT_CHARSET(1),
                FONT_OUTPUT_PRECISION(0),
                FONT_CLIP_PRECISION(0),
                FONT_QUALITY(4),
                0,
                w!("Segoe UI"),
            );
            let oldf = SelectObject(dc, HGDIOBJ(font.0));
            SetBkMode(dc, TRANSPARENT);
            SetTextColor(dc, COLORREF(0));
            let mut rect = RECT {
                left: height_px / 2,
                top: 0,
                right: w,
                bottom: h,
            };
            let mut wide = wide;
            DrawTextW(
                dc,
                &mut wide,
                &mut rect,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
            );
            let mut img = RgbaImage::new(w as u32, h as u32);
            #[allow(clippy::chunks_exact_to_as_chunks)]
            for (p, s) in img.pixels_mut().zip(buf.chunks_exact(4)) {
                *p = Rgba([s[2], s[1], s[0], 255]);
            }
            SelectObject(dc, oldf);
            SelectObject(dc, old);
            let _ = DeleteObject(HGDIOBJ(font.0));
            let _ = DeleteObject(HGDIOBJ(bmp.0));
            let _ = DeleteDC(dc);
            img
        }
    }

    fn norm(s: &str) -> String {
        s.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn scale_plan() {
        assert!((plan_scale(500, 30, 10_000) - 3.0).abs() < 1e-9);
        assert!((plan_scale(500, 60, 10_000) - 2.0).abs() < 1e-9);
        assert!((plan_scale(500, 400, 10_000) - 2.0).abs() < 1e-9);
        assert!((plan_scale(2560, 1440, 10_000) - 1.0).abs() < 1e-9);
        let s = plan_scale(20_000, 400, 10_000);
        assert!(20_000.0 * s <= 10_000.0 && s < 1.0);
    }

    #[test]
    fn rect_mapping_roundtrip() {
        // 2x upscale, 10 px padding on the left, 5 on top.
        let r = map_rect((30.0, 25.0, 40.0, 20.0), 2.0, (10, 5), (200, 100));
        assert_eq!(r, PhysicalRect::new(10, 10, 20, 10));
        // Clamped to the original bounds.
        let r = map_rect((-50.0, 0.0, 1000.0, 1000.0), 1.0, (0, 0), (100, 80));
        assert_eq!(r, PhysicalRect::new(0, 0, 100, 80));
    }

    #[test]
    fn candidate_selection() {
        let installed = [tag("en-US"), tag("ru")];
        assert_eq!(
            choose_candidates(&[tag("ru"), tag("en")], &installed),
            vec![tag("ru"), tag("en-US")]
        );
        assert_eq!(
            choose_candidates(&[tag("de"), tag("en-GB")], &installed),
            vec![tag("en-US")]
        );
        assert!(choose_candidates(&[tag("de")], &installed).is_empty());
    }

    #[test]
    fn scoring_prefers_native_script() {
        assert!(score("Привет мир", "ru", 1) > score("Npnbet mnp", "en-US", 0));
        assert!(score("Hello", "en-US", 0) > score("Hello", "ru", 1));
    }

    #[test]
    fn recognises_synthetic_text() {
        let Some(ocr) = WindowsOcr::new() else {
            eprintln!("skip: no Windows OCR language installed");
            return;
        };
        let langs = ocr.available_languages().expect("languages");
        eprintln!("installed OCR languages: {langs:?}");
        let has = |p: &str| langs.iter().any(|l| l.0.to_lowercase().starts_with(p));

        if has("en") {
            for size in [14, 24, 48] {
                let img = render("Visual Search 2026", size);
                let r = ocr.recognize(&img, &[tag("en")]).expect("recognize");
                eprintln!(
                    "en @{size}px: {:?} {:?}",
                    r.text(),
                    r.lines.first().map(|l| l.bbox)
                );
                assert_eq!(norm(&r.text()), "Visual Search 2026", "size {size}");
                for l in &r.lines {
                    assert!(
                        l.bbox.width > 0 && l.bbox.x + l.bbox.width as i32 <= img.width() as i32
                    );
                }
            }
        } else {
            eprintln!("skip Latin test: no English OCR language");
        }

        if has("ru") {
            let img = render("Привет мир", 32);
            let r = ocr.recognize(&img, &[tag("ru")]).expect("ru");
            eprintln!("ru: {:?}", r.text());
            assert_eq!(norm(&r.text()), "Привет мир");

            let mixed = render("Привет Visual Search", 32);
            let r = ocr
                .recognize(&mixed, &[tag("ru"), tag("en")])
                .expect("mixed");
            eprintln!("ru+en mixed: {:?} via {:?}", r.text(), r.languages);
            let img = render("Visual Search 2026", 32);
            let r = ocr
                .recognize(&img, &[tag("ru"), tag("en")])
                .expect("latin via ru");
            eprintln!("ru+en latin: {:?} via {:?}", r.text(), r.languages);
            assert_eq!(norm(&r.text()), "Visual Search 2026");
            if has("en") {
                let caps = "COPE MAP CATCH Settings";
                let r = ocr
                    .recognize(&render(caps, 32), &[tag("ru"), tag("en")])
                    .expect("caps");
                assert_eq!(norm(&r.text()), caps, "via {:?}", r.languages);
                let r = ocr
                    .recognize(&render("Привет мир", 32), &[tag("en"), tag("ru")])
                    .expect("cyr");
                assert_eq!(
                    norm(&r.text()),
                    "Привет мир",
                    "heuristic picks ru: {:?}",
                    r.languages
                );
            }
        } else {
            eprintln!("skip Russian test: Russian OCR language pack is not installed");
        }
    }
}
