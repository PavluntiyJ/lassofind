//! Capture variants compared by the spike.
//!
//! * `xcap-seq`   — what `vs_platform::XcapCapturer::capture_all` does today.
//! * `xcap-par`   — one thread per monitor; each thread enumerates monitors
//!   itself (xcap::Monitor is !Send on Windows) and picks its own by name.
//! * `gdi-bgra`   — own BitBlt into a top-down DIB section; returns BGRA
//!   (no BGRA→RGBA swap), one thread per monitor.
//! * `dxgi`       — DXGI Desktop Duplication, see `dxgi.rs`.

use std::ffi::c_void;
use std::thread;
use std::time::Instant;

use image::RgbaImage;
use vs_core::geometry::{DisplayLayout, MonitorInfo};
use vs_core::platform::MonitorFrame;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CAPTUREBLT, CreateCompatibleDC, CreateDIBSection,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, HGDIOBJ, ReleaseDC, SRCCOPY, SelectObject,
};

/// A captured monitor in either pixel order.
pub struct RawFrame {
    pub monitor: MonitorInfo,
    pub width: u32,
    pub height: u32,
    /// Tightly packed 4 bytes/pixel, top-down.
    pub pixels: Vec<u8>,
    pub bgra: bool,
}

impl RawFrame {
    pub fn from_rgba(monitor: MonitorInfo, image: RgbaImage) -> Self {
        let (width, height) = image.dimensions();
        Self {
            monitor,
            width,
            height,
            pixels: image.into_raw(),
            bgra: false,
        }
    }

    pub fn to_rgba_image(&self) -> RgbaImage {
        let mut px = self.pixels.clone();
        if self.bgra {
            swap_rb(&mut px);
        }
        RgbaImage::from_raw(self.width, self.height, px).expect("size matches")
    }
}

pub fn swap_rb(px: &mut [u8]) {
    for p in px.chunks_exact_mut(4) {
        p.swap(0, 2);
    }
}

pub fn xcap_sequential() -> Result<Vec<RawFrame>, String> {
    let capturer = vs_platform::default_capturer();
    capturer
        .capture_all()
        .map(|frames| {
            frames
                .into_iter()
                .map(|MonitorFrame { monitor, image }| RawFrame::from_rgba(monitor, image))
                .collect()
        })
        .map_err(|e| e.to_string())
}

/// `layout` comes from a cheap enumeration done once on the trigger thread.
pub fn xcap_parallel(layout: &DisplayLayout) -> Result<Vec<RawFrame>, String> {
    thread::scope(|s| {
        let handles: Vec<_> = layout
            .monitors
            .iter()
            .map(|info| {
                s.spawn(move || -> Result<RawFrame, String> {
                    let all = xcap::Monitor::all().map_err(|e| e.to_string())?;
                    let m = all
                        .iter()
                        .find(|m| m.name().is_ok_and(|n| n == info.id.0))
                        .ok_or_else(|| format!("monitor {} vanished", info.id.0))?;
                    let img = m.capture_image().map_err(|e| e.to_string())?;
                    Ok(RawFrame::from_rgba(info.clone(), img))
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().map_err(|_| "capture thread panicked".to_string())?)
            .collect()
    })
}

/// BitBlt one monitor (physical virtual-desktop rect) into a BGRA buffer.
/// Requires a per-monitor DPI-aware thread, otherwise GDI coordinates are
/// virtualised.
pub fn gdi_capture_bgra(info: &MonitorInfo) -> Result<RawFrame, String> {
    let (x, y) = (info.bounds.x, info.bounds.y);
    let (w, h) = (info.bounds.width as i32, info.bounds.height as i32);
    // SAFETY: every GDI object created here is released before returning;
    // the DIB section memory is copied out before DeleteObject.
    unsafe {
        let screen = GetDC(None);
        if screen.is_invalid() {
            return Err("GetDC failed".into());
        }
        let mem_dc = CreateCompatibleDC(Some(screen));
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h, // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut c_void = std::ptr::null_mut();
        let dib = CreateDIBSection(Some(mem_dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0);
        let result = match dib {
            Ok(dib) => {
                let old = SelectObject(mem_dc, HGDIOBJ(dib.0));
                // CAPTUREBLT is irrelevant under DWM but harmless; keep SRCCOPY semantics.
                let ok = BitBlt(mem_dc, 0, 0, w, h, Some(screen), x, y, SRCCOPY | CAPTUREBLT);
                let out = ok.map_err(|e| format!("BitBlt: {e}")).map(|_| {
                    let len = (w * h * 4) as usize;
                    let mut pixels = std::slice::from_raw_parts(bits as *const u8, len).to_vec();
                    // GDI leaves alpha at 0; make it opaque for encoders.
                    for p in pixels.chunks_exact_mut(4) {
                        p[3] = 255;
                    }
                    RawFrame {
                        monitor: info.clone(),
                        width: w as u32,
                        height: h as u32,
                        pixels,
                        bgra: true,
                    }
                });
                SelectObject(mem_dc, old);
                let _ = DeleteObject(HGDIOBJ(dib.0));
                out
            }
            Err(e) => Err(format!("CreateDIBSection: {e}")),
        };
        let _ = DeleteDC(mem_dc);
        ReleaseDC(None, screen);
        result
    }
}

pub fn gdi_parallel(layout: &DisplayLayout) -> Result<Vec<RawFrame>, String> {
    thread::scope(|s| {
        let handles: Vec<_> = layout
            .monitors
            .iter()
            .map(|info| s.spawn(move || gdi_capture_bgra(info)))
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().map_err(|_| "capture thread panicked".to_string())?)
            .collect()
    })
}

pub fn gdi_sequential(layout: &DisplayLayout) -> Result<Vec<RawFrame>, String> {
    layout.monitors.iter().map(gdi_capture_bgra).collect()
}

/// Times `f` in milliseconds.
pub fn timed<T>(f: impl FnOnce() -> T) -> (T, f64) {
    let t = Instant::now();
    let v = f();
    (v, t.elapsed().as_secs_f64() * 1000.0)
}
