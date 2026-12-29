//! Plasma's Screenshot portal returns the entire desktop as a single PNG.
//! Decode it once so even moving content is frozen at the same instant.
use std::pin::pin;
use std::time::Duration;

use ashpd::desktop::screenshot::Screenshot;
use futures_util::future::{self, Either};
use image::RgbaImage;
use vs_core::geometry::DisplayLayout;
use vs_core::platform::{MonitorFrame, PlatformError, PlatformResult};

pub fn enabled() -> bool {
    std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|s| {
        s.split(':')
            .any(|desktop| desktop.eq_ignore_ascii_case("KDE"))
    })
}

pub fn capture(layout: DisplayLayout) -> PlatformResult<Vec<MonitorFrame>> {
    decode(layout, request()?)
}

/// Once the portal has returned, mapping overlay windows cannot contaminate the shot.
pub fn request() -> PlatformResult<std::fs::File> {
    let shot = async_io::block_on(async {
        let shot = pin!(async {
            let request = Screenshot::request().interactive(false).modal(false);
            request.send().await?.response()
        });
        // Long enough to answer the permission dialog of the first capture.
        let timeout = async_io::Timer::after(Duration::from_secs(60));
        match future::select(shot, timeout).await {
            Either::Left((shot, _)) => {
                shot.map_err(|e| PlatformError::Backend(format!("Screenshot portal: {e}")))
            }
            Either::Right(_) => Err(PlatformError::Backend(
                "Screenshot portal: no reply in 60 s".into(),
            )),
        }
    })?;
    let path = url::Url::parse(&shot.uri().to_string())
        .ok()
        .and_then(|uri| uri.to_file_path().ok())
        .ok_or_else(|| PlatformError::Backend("Expected a local screenshot URI".into()))?;
    // The portal owns the choice of temporary filename. Unlink immediately
    // after opening, including on decode failure. Never write another copy.
    let file = std::fs::File::open(&path);
    std::fs::remove_file(&path)
        .map_err(|e| PlatformError::Backend(format!("Removing portal screenshot: {e}")))?;
    file.map_err(|e| PlatformError::Backend(format!("Opening screenshot: {e}")))
}

pub fn decode(layout: DisplayLayout, file: std::fs::File) -> PlatformResult<Vec<MonitorFrame>> {
    let image = image::load(std::io::BufReader::new(file), image::ImageFormat::Png)
        .map_err(|e| PlatformError::Backend(format!("Decoding screenshot: {e}")))?
        .into_rgba8();
    split(layout, image)
}

fn split(layout: DisplayLayout, image: RgbaImage) -> PlatformResult<Vec<MonitorFrame>> {
    let bounds = layout
        .virtual_bounds()
        .filter(|b| !b.is_empty())
        .ok_or_else(|| PlatformError::Unsupported("no monitors reported".into()))?;
    let (width, height) = image.dimensions();
    let sx = f64::from(width) / f64::from(bounds.width);
    let sy = f64::from(height) / f64::from(bounds.height);
    // Allow rounding at fractional scale, but never silently stretch a
    // stale layout across a different desktop after a hotplug.
    if (sx - sy).abs() * f64::from(bounds.width.min(bounds.height)) > 2.0 {
        return Err(PlatformError::Backend(format!(
            "Screenshot {width}x{height} does not match desktop {}x{}",
            bounds.width, bounds.height
        )));
    }
    if layout.monitors.len() == 1 {
        return Ok(vec![MonitorFrame {
            monitor: layout.monitors[0].clone(),
            image,
        }]);
    }
    let x = |v: i64| ((v - i64::from(bounds.x)) as f64 * sx).round() as u32;
    let y = |v: i64| ((v - i64::from(bounds.y)) as f64 * sy).round() as u32;
    layout
        .monitors
        .into_iter()
        .map(|monitor| {
            let r = monitor.bounds;
            let (left, top) = (x(r.x.into()), y(r.y.into()));
            let (right, bottom) = (x(r.right()), y(r.bottom()));
            if right <= left || bottom <= top || right > width || bottom > height {
                return Err(PlatformError::Backend("Invalid monitor bounds".into()));
            }
            let image =
                image::imageops::crop_imm(&image, left, top, right - left, bottom - top).to_image();
            Ok(MonitorFrame { monitor, image })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use vs_core::geometry::{MonitorId, MonitorInfo, PhysicalRect};

    fn pair() -> DisplayLayout {
        DisplayLayout {
            monitors: [(-2, 1, 2, 1), (0, 0, 3, 2)]
                .into_iter()
                .map(|(x, y, w, h)| MonitorInfo {
                    id: MonitorId(x.to_string()),
                    name: String::new(),
                    bounds: PhysicalRect::new(x, y, w, h),
                    scale_factor: 1.0,
                    is_primary: x == 0,
                })
                .collect(),
        }
    }

    #[test]
    fn splits_scaled_offset_outputs_from_one_frozen_desktop() {
        let desktop = RgbaImage::from_fn(10, 4, |x, y| image::Rgba([x as u8, y as u8, 0, 255]));
        let frames = split(pair(), desktop).unwrap();
        assert_eq!(frames[0].image.dimensions(), (4, 2));
        assert_eq!(frames[0].image[(0, 0)].0, [0, 2, 0, 255]);
        assert_eq!(frames[1].image.dimensions(), (6, 4));
        assert_eq!(frames[1].image[(0, 0)].0, [4, 0, 0, 255]);
    }

    #[test]
    fn rejects_stale_layout() {
        assert!(split(pair(), RgbaImage::new(4, 8)).is_err());
    }
}
