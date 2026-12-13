//! Turning a frozen frame plus a selection into bytes an engine accepts.

use std::io::Cursor;

use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::{ImageEncoder, Rgba, RgbaImage};

use crate::engines::{ImageFormat, ImagePolicy};
use crate::geometry::{PhysicalPoint, Selection};

/// Colour used outside a lasso outline for formats without alpha.
pub const LASSO_FILL_OPAQUE: Rgba<u8> = Rgba([255, 255, 255, 255]);
/// Colour used outside a lasso outline for formats with alpha.
pub const LASSO_FILL_TRANSPARENT: Rgba<u8> = Rgba([0, 0, 0, 0]);

#[derive(Debug, thiserror::Error)]
pub enum PrepError {
    #[error("selection is empty or smaller than the minimum size")]
    EmptySelection,
    #[error("could not encode image: {0}")]
    Encode(#[from] image::ImageError),
    #[error("image does not fit in {limit} bytes even after downscaling")]
    TooLarge { limit: u64 },
}

/// An encoded crop ready for upload.
#[derive(Clone, PartialEq, Eq)]
pub struct EncodedImage {
    pub bytes: Vec<u8>,
    pub mime: &'static str,
    pub extension: &'static str,
    pub width: u32,
    pub height: u32,
}

impl std::fmt::Debug for EncodedImage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EncodedImage")
            .field("bytes", &self.bytes.len())
            .field("mime", &self.mime)
            .field("width", &self.width)
            .field("height", &self.height)
            .finish()
    }
}

/// Crops `frame` to the selection. For a lasso, pixels outside the outline
/// are replaced with `outside`.
pub fn crop_selection(
    frame: &RgbaImage,
    selection: &Selection,
    outside: Rgba<u8>,
) -> Result<RgbaImage, PrepError> {
    let rect = selection
        .crop_rect(frame.width(), frame.height())
        .ok_or(PrepError::EmptySelection)?;
    // crop_rect guarantees a non-negative origin inside the frame.
    let (x, y) = (rect.x as u32, rect.y as u32);
    let mut out = image::imageops::crop_imm(frame, x, y, rect.width, rect.height).to_image();
    if let Selection::Lasso { points } = selection {
        let local: Vec<(f64, f64)> = points
            .iter()
            .map(|p: &PhysicalPoint| (f64::from(p.x - rect.x), f64::from(p.y - rect.y)))
            .collect();
        mask_outside_polygon(&mut out, &local, outside);
    }
    Ok(out)
}

/// Even-odd scanline fill: everything outside the polygon becomes `outside`.
/// O(rows × edges), independent of the pixel count inside the shape.
fn mask_outside_polygon(img: &mut RgbaImage, poly: &[(f64, f64)], outside: Rgba<u8>) {
    let (w, h) = img.dimensions();
    let mut crossings: Vec<f64> = Vec::with_capacity(poly.len());
    for row in 0..h {
        let y = f64::from(row) + 0.5;
        crossings.clear();
        for i in 0..poly.len() {
            let (x1, y1) = poly[i];
            let (x2, y2) = poly[(i + 1) % poly.len()];
            if (y1 <= y && y < y2) || (y2 <= y && y < y1) {
                crossings.push(x1 + (y - y1) / (y2 - y1) * (x2 - x1));
            }
        }
        crossings.sort_by(f64::total_cmp);
        // Pixel `col` is inside a span [a, b) when a <= col + 0.5 < b,
        // i.e. ceil(a - 0.5) <= col < ceil(b - 0.5).
        let first_col = |edge: f64| ((edge - 0.5).ceil().max(0.0) as u32).min(w);
        let mut col = 0u32;
        for &[a, b] in crossings.as_chunks::<2>().0 {
            let start = first_col(a).max(col);
            for c in col..start {
                img.put_pixel(c, row, outside);
            }
            col = first_col(b).max(start);
        }
        for c in col..w {
            img.put_pixel(c, row, outside);
        }
    }
}

/// Downscales (if needed) and encodes according to the engine's policy,
/// lowering JPEG quality and then size until it fits `max_bytes`.
pub fn encode_for_upload(img: &RgbaImage, policy: &ImagePolicy) -> Result<EncodedImage, PrepError> {
    let mut current = downscale_to(img, policy.max_dimension);
    let mut quality = policy.jpeg_quality;
    for _ in 0..12 {
        let encoded = encode(&current, policy.format, quality)?;
        if encoded.bytes.len() as u64 <= policy.max_bytes {
            return Ok(encoded);
        }
        if policy.format == ImageFormat::Jpeg && quality > 60 {
            quality = quality.saturating_sub(10).max(60);
        } else {
            let (w, h) = current.dimensions();
            if w <= 64 || h <= 64 {
                break;
            }
            let longest = (w.max(h) as f32 * 0.75) as u32;
            current = downscale_to(&current, longest);
        }
    }
    Err(PrepError::TooLarge {
        limit: policy.max_bytes,
    })
}

fn downscale_to(img: &RgbaImage, max_dimension: u32) -> RgbaImage {
    let (w, h) = img.dimensions();
    let longest = w.max(h);
    if longest <= max_dimension {
        return img.clone();
    }
    let scale = f64::from(max_dimension) / f64::from(longest);
    let nw = ((f64::from(w) * scale).round() as u32).max(1);
    let nh = ((f64::from(h) * scale).round() as u32).max(1);
    image::imageops::resize(img, nw, nh, FilterType::CatmullRom)
}

fn encode(img: &RgbaImage, format: ImageFormat, quality: u8) -> Result<EncodedImage, PrepError> {
    let (width, height) = img.dimensions();
    let mut bytes = Vec::new();
    match format {
        ImageFormat::Jpeg => {
            let rgb = image::DynamicImage::ImageRgba8(img.clone()).to_rgb8();
            JpegEncoder::new_with_quality(Cursor::new(&mut bytes), quality).write_image(
                rgb.as_raw(),
                width,
                height,
                image::ExtendedColorType::Rgb8,
            )?;
            Ok(EncodedImage {
                bytes,
                mime: "image/jpeg",
                extension: "jpg",
                width,
                height,
            })
        }
        ImageFormat::Png => {
            image::codecs::png::PngEncoder::new(Cursor::new(&mut bytes)).write_image(
                img.as_raw(),
                width,
                height,
                image::ExtendedColorType::Rgba8,
            )?;
            Ok(EncodedImage {
                bytes,
                mime: "image/png",
                extension: "png",
                width,
                height,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::PhysicalRect;

    fn frame(w: u32, h: u32) -> RgbaImage {
        RgbaImage::from_fn(w, h, |x, y| {
            Rgba([(x % 256) as u8, (y % 256) as u8, 128, 255])
        })
    }

    #[test]
    fn rect_crop_keeps_pixels() {
        let f = frame(100, 80);
        let sel = Selection::Rect {
            rect: PhysicalRect::new(10, 20, 30, 40),
        };
        let out = crop_selection(&f, &sel, LASSO_FILL_OPAQUE).unwrap();
        assert_eq!(out.dimensions(), (30, 40));
        assert_eq!(out.get_pixel(0, 0), f.get_pixel(10, 20));
    }

    #[test]
    fn lasso_masks_outside_only() {
        let f = frame(100, 100);
        // Triangle with corners (0,0), (40,0), (0,40) relative to the frame.
        let sel = Selection::Lasso {
            points: vec![
                PhysicalPoint { x: 0, y: 0 },
                PhysicalPoint { x: 40, y: 0 },
                PhysicalPoint { x: 0, y: 40 },
            ],
        };
        let out = crop_selection(&f, &sel, LASSO_FILL_OPAQUE).unwrap();
        assert_eq!(out.dimensions(), (41, 41));
        assert_eq!(out.get_pixel(2, 2), f.get_pixel(2, 2), "inside kept");
        assert_eq!(*out.get_pixel(38, 38), LASSO_FILL_OPAQUE, "outside masked");
    }

    #[test]
    fn rejects_tiny_selection() {
        let sel = Selection::Rect {
            rect: PhysicalRect::new(0, 0, 1, 1),
        };
        assert!(matches!(
            crop_selection(&frame(10, 10), &sel, LASSO_FILL_OPAQUE),
            Err(PrepError::EmptySelection)
        ));
    }

    #[test]
    fn encodes_within_policy() {
        let img = frame(3000, 1000);
        let policy = ImagePolicy {
            format: ImageFormat::Jpeg,
            max_dimension: 1500,
            max_bytes: 400 * 1024,
            jpeg_quality: 90,
        };
        let enc = encode_for_upload(&img, &policy).unwrap();
        assert_eq!((enc.width, enc.height), (1500, 500));
        assert!(enc.bytes.len() as u64 <= policy.max_bytes);
        assert_eq!(&enc.bytes[..2], &[0xFF, 0xD8], "JPEG magic");

        let png = ImagePolicy {
            format: ImageFormat::Png,
            ..policy
        };
        let enc = encode_for_upload(&frame(64, 64), &png).unwrap();
        assert_eq!(&enc.bytes[1..4], b"PNG");
    }
}
