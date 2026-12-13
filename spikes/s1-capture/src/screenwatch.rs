//! Ground truth for "frame painted on screen": a DXGI Desktop Duplication
//! per monitor, on its own thread, reading the 16×16 marker that the overlay
//! page paints in its top-left corner. Every composed desktop frame is seen
//! (AcquireNextFrame wakes on each present), and its QPC present time is
//! converted to milliseconds since the trigger.

use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D11::{
    D3D11_BOX, D3D11_CPU_ACCESS_READ, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE,
    D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{
    DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO, IDXGIOutputDuplication, IDXGIResource,
};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::core::Interface;

use crate::bench::PollResult;

pub struct WatchCmd {
    pub t0: Instant,
    pub want: [u8; 3],
    pub stale: [u8; 3],
    pub deadline: Duration,
}

pub struct ScreenWatcher {
    tx: Sender<WatchCmd>,
    rx: Receiver<PollResult>,
}

impl ScreenWatcher {
    /// `device_name` like `\\.\DISPLAY1`; the marker pixel is at (`x`,`y`)
    /// relative to the output's top-left.
    pub fn spawn(device_name: String, x: u32, y: u32) -> Self {
        let (tx, cmd_rx) = mpsc::channel::<WatchCmd>();
        let (res_tx, rx) = mpsc::channel::<PollResult>();
        thread::spawn(move || {
            let outputs = match crate::dxgi::open_outputs() {
                Ok(o) => o,
                Err(e) => {
                    eprintln!("screenwatch: {e}");
                    return;
                }
            };
            let Some(out) = outputs.into_iter().find(|o| o.device_name == device_name) else {
                eprintln!("screenwatch: no output {device_name}");
                return;
            };
            let mut dup = out.duplicate().ok();
            let staging = out.staging_1x1().ok();
            let freq = qpc_freq();
            for cmd in cmd_rx {
                let mut r = PollResult {
                    matched_ms: vec![f64::NAN],
                    first_change_ms: f64::NAN,
                    ..Default::default()
                };
                let (Some(staging), true) = (staging.as_ref(), dup.is_some()) else {
                    let _ = res_tx.send(r);
                    dup = out.duplicate().ok();
                    continue;
                };
                // QPC value corresponding to t0.
                let t0_qpc = qpc_now() - (cmd.t0.elapsed().as_secs_f64() * freq) as i64;
                let to_ms = |qpc: i64| (qpc - t0_qpc) as f64 / freq * 1000.0;
                let end = cmd.t0 + cmd.deadline;
                // Drop frames queued before this trigger.
                if let Some(d) = dup.as_ref() {
                    while let Ok(_f) = acquire(d, 0) {
                        // SAFETY: frame acquired above.
                        let _ = unsafe { d.ReleaseFrame() };
                    }
                }
                let mut last: Option<[u8; 3]> = None;
                while Instant::now() < end {
                    let Some(d) = dup.as_ref() else { break };
                    match acquire(d, 20) {
                        Ok((info, res)) => {
                            r.polls += 1;
                            if info.LastPresentTime != 0
                                && let Some(res) = res
                                && let Ok(px) = out.read_pixel(&res, staging, x, y)
                            {
                                let t = to_ms(info.LastPresentTime);
                                if last != Some(px) {
                                    if last.is_some() && r.first_change_ms.is_nan() {
                                        r.first_change_ms = t;
                                    }
                                    if last.is_some() {
                                        r.changes.push((t, 0, px));
                                        if crate::bench::close(px, cmd.stale) {
                                            r.stale_seen = true;
                                        }
                                        if px == [0, 0, 0] {
                                            r.black_seen = true;
                                        }
                                        if px.iter().all(|&v| v > 245) {
                                            r.white_seen = true;
                                        }
                                    }
                                    last = Some(px);
                                }
                                if crate::bench::close(px, cmd.want) {
                                    r.matched_ms[0] = t;
                                }
                            }
                            // SAFETY: frame acquired above.
                            let _ = unsafe { d.ReleaseFrame() };
                            if !r.matched_ms[0].is_nan() {
                                break;
                            }
                        }
                        Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => {}
                        Err(_) => {
                            // ACCESS_LOST (mode change, secure desktop): recreate.
                            dup = out.duplicate().ok();
                        }
                    }
                }
                r.poll_interval_ms = f64::NAN;
                let _ = res_tx.send(r);
            }
        });
        Self { tx, rx }
    }

    pub fn start(&self, cmd: WatchCmd) {
        let _ = self.tx.send(cmd);
    }

    pub fn finish(&self, timeout: Duration) -> PollResult {
        self.rx.recv_timeout(timeout).unwrap_or_default()
    }
}

fn acquire(
    d: &IDXGIOutputDuplication,
    timeout_ms: u32,
) -> windows::core::Result<(DXGI_OUTDUPL_FRAME_INFO, Option<IDXGIResource>)> {
    let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
    let mut res = None;
    // SAFETY: out-params valid for the call.
    unsafe { d.AcquireNextFrame(timeout_ms, &mut info, &mut res)? };
    Ok((info, res))
}

fn qpc_freq() -> f64 {
    let mut f = 0i64;
    // SAFETY: out-param.
    let _ = unsafe { QueryPerformanceFrequency(&mut f) };
    f as f64
}

fn qpc_now() -> i64 {
    let mut c = 0i64;
    // SAFETY: out-param.
    let _ = unsafe { QueryPerformanceCounter(&mut c) };
    c
}

impl crate::dxgi::DxgiOutput {
    pub fn staging_1x1(&self) -> windows::core::Result<ID3D11Texture2D> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: 1,
            Height: 1,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            MiscFlags: 0,
        };
        let mut t = None;
        // SAFETY: COM call with valid desc/out-param.
        unsafe { self.device().CreateTexture2D(&desc, None, Some(&mut t))? };
        t.ok_or_else(|| windows::core::Error::from_hresult(windows::core::HRESULT(-1)))
    }

    /// Reads one BGRA pixel of an acquired desktop frame as RGB.
    pub fn read_pixel(
        &self,
        res: &IDXGIResource,
        staging: &ID3D11Texture2D,
        x: u32,
        y: u32,
    ) -> windows::core::Result<[u8; 3]> {
        // SAFETY: COM calls; mapped memory read while mapped.
        unsafe {
            let tex: ID3D11Texture2D = res.cast()?;
            let b = D3D11_BOX {
                left: x,
                top: y,
                front: 0,
                right: x + 1,
                bottom: y + 1,
                back: 1,
            };
            self.context().CopySubresourceRegion(staging, 0, 0, 0, 0, &tex, 0, Some(&b));
            let mut m = D3D11_MAPPED_SUBRESOURCE::default();
            self.context().Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut m))?;
            let p = std::slice::from_raw_parts(m.pData as *const u8, 4);
            let rgb = [p[2], p[1], p[0]];
            self.context().Unmap(staging, 0);
            Ok(rgb)
        }
    }
}
