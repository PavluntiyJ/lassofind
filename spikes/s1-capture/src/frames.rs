//! Frame encoding and the `vsframe` custom URI scheme.
//!
//! URL shape: `vsframe://localhost/<monitor-key>/<epoch>` on Linux/macOS and
//! `http://vsframe.localhost/<monitor-key>/<epoch>` on Windows (WebView2
//! custom schemes are mapped onto http(s)://<scheme>.localhost by Tauri).

use std::borrow::Cow;
use std::collections::HashMap;
use std::io::Cursor;
use std::sync::Mutex;

use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{ExtendedColorType, ImageEncoder};
use serde::Serialize;
use tauri::http::{Request, Response, StatusCode, header};

use crate::capture::RawFrame;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Transport {
    /// 32-bit top-down BMP (BGRA). Browser decodes, but trivially.
    Bmp,
    /// image-crate PNG, default compression.
    Png,
    /// image-crate PNG, fast compression.
    PngFast,
    /// JPEG quality 90.
    Jpeg90,
    /// Raw RGBA bytes; JS does `putImageData` into a canvas (no decode).
    Rgba,
    /// Raw RGBA bytes through WebView2 `PostSharedBufferToScript`
    /// (shared memory, no custom-protocol transfer). Windows only.
    Shared,
}

impl Transport {
    pub const ALL: [Self; 6] = [
        Self::Bmp,
        Self::Png,
        Self::PngFast,
        Self::Jpeg90,
        Self::Rgba,
        Self::Shared,
    ];

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.name() == s)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Bmp => "bmp",
            Self::Png => "png",
            Self::PngFast => "png-fast",
            Self::Jpeg90 => "jpeg90",
            Self::Rgba => "rgba",
            Self::Shared => "shared",
        }
    }

    pub fn mime(self) -> &'static str {
        match self {
            Self::Bmp => "image/bmp",
            Self::Png | Self::PngFast => "image/png",
            Self::Jpeg90 => "image/jpeg",
            Self::Rgba | Self::Shared => "application/octet-stream",
        }
    }

    /// How the page consumes it: `<img>` decode or raw canvas upload.
    pub fn js_kind(self) -> &'static str {
        match self {
            Self::Rgba => "rgba",
            Self::Shared => "shared",
            _ => "img",
        }
    }
}

/// Like [`encode`] but takes ownership: `Rgba` then moves the capture
/// buffer straight into the response (zero copies).
pub fn encode_owned(frame: RawFrame, t: Transport) -> Vec<u8> {
    if matches!(t, Transport::Rgba | Transport::Shared) {
        let mut px = frame.pixels;
        if frame.bgra {
            crate::capture::swap_rb(&mut px);
        }
        return px;
    }
    encode(&frame, t)
}

/// Encodes one frame (borrowing; BMP/RGBA cost one 4 B/px copy).
pub fn encode(frame: &RawFrame, t: Transport) -> Vec<u8> {
    let (w, h) = (frame.width, frame.height);
    match t {
        Transport::Bmp => {
            let mut out = bmp_header(w, h);
            out.reserve_exact(frame.pixels.len());
            out.extend_from_slice(&frame.pixels);
            if !frame.bgra {
                crate::capture::swap_rb(&mut out[BMP_HEADER_LEN..]);
            }
            out
        }
        Transport::Rgba | Transport::Shared => {
            let mut px = frame.pixels.clone();
            if frame.bgra {
                crate::capture::swap_rb(&mut px);
            }
            px
        }
        Transport::Png | Transport::PngFast => {
            let rgba = rgba_cow(frame);
            let mut out = Vec::with_capacity(rgba.len() / 4);
            let comp = if t == Transport::Png {
                CompressionType::Default
            } else {
                CompressionType::Fast
            };
            PngEncoder::new_with_quality(&mut out, comp, FilterType::Adaptive)
                .write_image(&rgba, w, h, ExtendedColorType::Rgba8)
                .expect("png encode");
            out
        }
        Transport::Jpeg90 => {
            let rgba = rgba_cow(frame);
            let rgb: Vec<u8> = rgba
                .chunks_exact(4)
                .flat_map(|p| [p[0], p[1], p[2]])
                .collect();
            let mut out = Cursor::new(Vec::with_capacity(rgb.len() / 8));
            JpegEncoder::new_with_quality(&mut out, 90)
                .write_image(&rgb, w, h, ExtendedColorType::Rgb8)
                .expect("jpeg encode");
            out.into_inner()
        }
    }
}

fn rgba_cow(frame: &RawFrame) -> Cow<'_, [u8]> {
    if frame.bgra {
        let mut px = frame.pixels.clone();
        crate::capture::swap_rb(&mut px);
        Cow::Owned(px)
    } else {
        Cow::Borrowed(&frame.pixels)
    }
}

pub const BMP_HEADER_LEN: usize = 14 + 40;

/// BITMAPFILEHEADER + BITMAPINFOHEADER for a 32-bpp top-down BI_RGB bitmap.
pub fn bmp_header(w: u32, h: u32) -> Vec<u8> {
    let image_size = w * h * 4;
    let mut v = Vec::with_capacity(BMP_HEADER_LEN);
    v.extend_from_slice(b"BM");
    v.extend_from_slice(&(BMP_HEADER_LEN as u32 + image_size).to_le_bytes());
    v.extend_from_slice(&0u32.to_le_bytes());
    v.extend_from_slice(&(BMP_HEADER_LEN as u32).to_le_bytes());
    v.extend_from_slice(&40u32.to_le_bytes());
    v.extend_from_slice(&(w as i32).to_le_bytes());
    v.extend_from_slice(&(-(h as i32)).to_le_bytes());
    v.extend_from_slice(&1u16.to_le_bytes());
    v.extend_from_slice(&32u16.to_le_bytes());
    v.extend_from_slice(&0u32.to_le_bytes()); // BI_RGB
    v.extend_from_slice(&image_size.to_le_bytes());
    v.extend_from_slice(&2835u32.to_le_bytes());
    v.extend_from_slice(&2835u32.to_le_bytes());
    v.extend_from_slice(&0u32.to_le_bytes());
    v.extend_from_slice(&0u32.to_le_bytes());
    v
}

struct Stored {
    epoch: u64,
    mime: &'static str,
    bytes: Option<Vec<u8>>,
}

/// Latest encoded frame per monitor key. A frame is served **once** and the
/// bytes are moved into the response (no copy, and Rust drops its copy as
/// soon as the webview has it).
#[derive(Default)]
pub struct FrameStore {
    frames: Mutex<HashMap<String, Stored>>,
}

impl FrameStore {
    pub fn put(&self, key: &str, epoch: u64, t: Transport, bytes: Vec<u8>) {
        if let Ok(mut f) = self.frames.lock() {
            f.insert(
                key.to_owned(),
                Stored {
                    epoch,
                    mime: t.mime(),
                    bytes: Some(bytes),
                },
            );
        }
    }

    pub fn clear(&self) {
        if let Ok(mut f) = self.frames.lock() {
            f.clear();
        }
    }

    /// Handler for `vsframe`: `/<key>/<epoch>`.
    pub fn respond(&self, req: &Request<Vec<u8>>) -> Response<Vec<u8>> {
        let path = req.uri().path().trim_start_matches('/');
        let mut parts = path.splitn(2, '/');
        let (key, epoch) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
        let epoch: Option<u64> = epoch.parse().ok();
        let hit = self.frames.lock().ok().and_then(|mut f| {
            let s = f.get_mut(key)?;
            if Some(s.epoch) != epoch {
                return None;
            }
            Some((s.mime, s.bytes.take()?))
        });
        match hit {
            Some((mime, body)) => Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, mime)
                .header(header::CACHE_CONTROL, "no-store")
                .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
                .body(body),
            None => Response::builder()
                .status(StatusCode::NOT_FOUND)
                .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
                .body(Vec::new()),
        }
        .expect("static response parts are valid")
    }
}

/// Monitor ids like `\\.\DISPLAY1` → URL/label-safe `DISPLAY1`.
pub fn monitor_key(id: &str) -> String {
    let k: String = id
        .trim_start_matches(['\\', '.'])
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' })
        .collect();
    if k.is_empty() { "monitor".into() } else { k }
}

pub fn frame_url(key: &str, epoch: u64) -> String {
    if cfg!(windows) {
        format!("http://vsframe.localhost/{key}/{epoch}")
    } else {
        format!("vsframe://localhost/{key}/{epoch}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_label_safe() {
        assert_eq!(monitor_key(r"\\.\DISPLAY1"), "DISPLAY1");
        assert_eq!(monitor_key("HDMI-A-1"), "HDMI-A-1");
        assert_eq!(monitor_key("eDP 1"), "eDP_1");
        assert_eq!(monitor_key(""), "monitor");
    }

    #[test]
    fn bmp_header_is_54_bytes_and_top_down() {
        let h = bmp_header(2, 3);
        assert_eq!(h.len(), BMP_HEADER_LEN);
        assert_eq!(&h[0..2], b"BM");
        assert_eq!(i32::from_le_bytes(h[22..26].try_into().unwrap()), -3);
    }
}
