//! Minimal DXGI Desktop Duplication capture (SDR, unrotated outputs only).
//!
//! Measured in two flavours:
//! * cold: D3D11 device + duplication created per trigger;
//! * warm-device: device kept, duplication created per trigger (a long-lived
//!   duplication only yields frames when the desktop changes, so keeping it
//!   would require a background thread draining frames all the time).

use std::time::Instant;

use vs_core::geometry::MonitorInfo;
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAP_READ,
    D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_OUTDUPL_FRAME_INFO, IDXGIAdapter, IDXGIFactory1, IDXGIOutput1,
    IDXGIResource,
};
use windows::core::Interface;

use crate::capture::RawFrame;

pub struct DxgiOutput {
    pub device_name: String,
    device: ID3D11Device,
    ctx: ID3D11DeviceContext,
    output: IDXGIOutput1,
}

#[derive(Debug, Default, Clone, Copy, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DxgiTimings {
    pub duplicate_ms: f64,
    pub acquire_ms: f64,
    pub readback_ms: f64,
    pub attempts: u32,
}

fn wide(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}

/// Creates one D3D11 device per adapter and lists attached outputs.
pub fn open_outputs() -> windows::core::Result<Vec<DxgiOutput>> {
    // SAFETY: COM calls with owned interfaces; out-params initialised.
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
        let mut outputs = Vec::new();
        let mut ai = 0;
        while let Ok(adapter) = factory.EnumAdapters1(ai) {
            ai += 1;
            let mut oi = 0;
            let mut device_ctx: Option<(ID3D11Device, ID3D11DeviceContext)> = None;
            while let Ok(output) = adapter.EnumOutputs(oi) {
                oi += 1;
                let desc = output.GetDesc()?;
                if !desc.AttachedToDesktop.as_bool() {
                    continue;
                }
                if device_ctx.is_none() {
                    let mut device = None;
                    let mut ctx = None;
                    D3D11CreateDevice(
                        &adapter.cast::<IDXGIAdapter>()?,
                        D3D_DRIVER_TYPE_UNKNOWN,
                        HMODULE::default(),
                        D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                        None,
                        D3D11_SDK_VERSION,
                        Some(&mut device),
                        None,
                        Some(&mut ctx),
                    )?;
                    device_ctx = device.zip(ctx);
                }
                let Some((device, ctx)) = device_ctx.clone() else {
                    continue;
                };
                outputs.push(DxgiOutput {
                    device_name: wide(&desc.DeviceName),
                    device,
                    ctx,
                    output: output.cast()?,
                });
            }
        }
        Ok(outputs)
    }
}

impl DxgiOutput {
    pub fn device(&self) -> &ID3D11Device {
        &self.device
    }

    pub fn context(&self) -> &ID3D11DeviceContext {
        &self.ctx
    }

    pub fn duplicate(&self) -> windows::core::Result<windows::Win32::Graphics::Dxgi::IDXGIOutputDuplication> {
        // SAFETY: COM call with live interfaces.
        unsafe { self.output.DuplicateOutput(&self.device) }
    }

    /// New duplication + first frame + CPU readback.
    pub fn capture(&self, info: &MonitorInfo) -> Result<(RawFrame, DxgiTimings), String> {
        let mut t = DxgiTimings::default();
        // SAFETY: COM calls; the mapped pointer is only read while mapped.
        unsafe {
            let s = Instant::now();
            let dup = self
                .output
                .DuplicateOutput(&self.device)
                .map_err(|e| format!("DuplicateOutput: {e}"))?;
            t.duplicate_ms = ms(s);

            // The first frame of a fresh duplication can carry no desktop
            // image (LastPresentTime == 0, empty texture). Keep acquiring
            // until a frame with an actual present arrives.
            let s = Instant::now();
            let mut res: Option<IDXGIResource>;
            loop {
                let mut fi = DXGI_OUTDUPL_FRAME_INFO::default();
                res = None;
                dup.AcquireNextFrame(1000, &mut fi, &mut res)
                    .map_err(|e| format!("AcquireNextFrame: {e}"))?;
                t.attempts += 1;
                if fi.LastPresentTime != 0 || t.attempts >= 10 {
                    break;
                }
                let _ = dup.ReleaseFrame();
            }
            t.acquire_ms = ms(s);

            let s = Instant::now();
            let tex: ID3D11Texture2D = res
                .ok_or("no resource")?
                .cast()
                .map_err(|e| e.to_string())?;
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            tex.GetDesc(&mut desc);
            if desc.Format != DXGI_FORMAT_B8G8R8A8_UNORM {
                let _ = dup.ReleaseFrame();
                return Err(format!("unsupported format {:?} (HDR?)", desc.Format));
            }
            let staging_desc = D3D11_TEXTURE2D_DESC {
                Width: desc.Width,
                Height: desc.Height,
                MipLevels: 1,
                ArraySize: 1,
                Format: desc.Format,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_STAGING,
                BindFlags: 0,
                CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                MiscFlags: 0,
            };
            let mut staging = None;
            self.device
                .CreateTexture2D(&staging_desc, None, Some(&mut staging))
                .map_err(|e| e.to_string())?;
            let staging = staging.ok_or("no staging texture")?;
            self.ctx.CopyResource(&staging, &tex);
            let _ = dup.ReleaseFrame();
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            self.ctx
                .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                .map_err(|e| e.to_string())?;
            let (w, h) = (desc.Width as usize, desc.Height as usize);
            let mut pixels = vec![0u8; w * h * 4];
            for row in 0..h {
                let src = (mapped.pData as *const u8).add(row * mapped.RowPitch as usize);
                std::ptr::copy_nonoverlapping(src, pixels.as_mut_ptr().add(row * w * 4), w * 4);
            }
            self.ctx.Unmap(&staging, 0);
            for p in pixels.chunks_exact_mut(4) {
                p[3] = 255;
            }
            t.readback_ms = ms(s);
            Ok((
                RawFrame {
                    monitor: info.clone(),
                    width: w as u32,
                    height: h as u32,
                    pixels,
                    bgra: true,
                },
                t,
            ))
        }
    }
}

fn ms(s: Instant) -> f64 {
    s.elapsed().as_secs_f64() * 1000.0
}

/// Prototype of a production DXGI capturer: one long-lived worker thread per
/// monitor owning its D3D11 device (device creation ≈ 100 ms is paid once at
/// start-up); each trigger creates a fresh duplication on every worker in
/// parallel and reads back one frame.
pub struct DxgiWorkers {
    workers: Vec<DxgiWorker>,
}

struct DxgiWorker {
    id: String,
    tx: std::sync::mpsc::Sender<MonitorInfo>,
    rx: std::sync::mpsc::Receiver<Result<RawFrame, String>>,
}

impl DxgiWorkers {
    pub fn spawn(layout: &vs_core::geometry::DisplayLayout) -> Self {
        let workers = layout
            .monitors
            .iter()
            .map(|m| {
                let (tx, cmd_rx) = std::sync::mpsc::channel::<MonitorInfo>();
                let (res_tx, rx) = std::sync::mpsc::channel();
                let name = m.id.0.clone();
                std::thread::spawn(move || {
                    let out = open_outputs()
                        .ok()
                        .and_then(|o| o.into_iter().find(|o| o.device_name == name));
                    for info in cmd_rx {
                        let r = match &out {
                            Some(o) => o.capture(&info).map(|(f, _)| f),
                            None => Err(format!("no DXGI output for {name}")),
                        };
                        let _ = res_tx.send(r);
                    }
                });
                DxgiWorker {
                    id: m.id.0.clone(),
                    tx,
                    rx,
                }
            })
            .collect();
        Self { workers }
    }

    pub fn capture(&self, layout: &vs_core::geometry::DisplayLayout) -> Result<Vec<RawFrame>, String> {
        let mut pending = Vec::new();
        for m in &layout.monitors {
            let w = self
                .workers
                .iter()
                .find(|w| w.id == m.id.0)
                .ok_or_else(|| format!("no worker for {}", m.id.0))?;
            w.tx.send(m.clone()).map_err(|e| e.to_string())?;
            pending.push(w);
        }
        pending
            .into_iter()
            .map(|w| {
                w.rx.recv_timeout(std::time::Duration::from_secs(2))
                    .map_err(|e| e.to_string())?
            })
            .collect()
    }
}
