//! Capture through the `xcap` crate (Apache-2.0).
//!
//! Windows: GDI/DXGI. X11: XGetImage/XShm. Wayland: xdg-desktop-portal
//! Screenshot or wlr-screencopy, chosen by xcap.

use vs_core::geometry::{DisplayLayout, MonitorId, MonitorInfo, PhysicalRect};
use vs_core::platform::{
    CaptureCapabilities, MonitorFrame, PlatformError, PlatformResult, ScreenCapturer,
};

use crate::session::SessionKind;

#[derive(Debug)]
pub struct XcapCapturer {
    session: SessionKind,
}

impl XcapCapturer {
    pub fn new(session: SessionKind) -> Self {
        Self { session }
    }
}

fn backend_err(e: xcap::XCapError) -> PlatformError {
    PlatformError::Backend(format!("xcap: {e}"))
}

fn monitor_info(m: &xcap::Monitor) -> PlatformResult<MonitorInfo> {
    let name = m.name().map_err(backend_err)?;
    // The device/connector name is stable across hot-plug; fall back to the
    // numeric id only when the backend reports no name.
    let id = if name.is_empty() {
        format!("monitor-{}", m.id().map_err(backend_err)?)
    } else {
        name.clone()
    };
    let friendly = m.friendly_name().unwrap_or_else(|_| name.clone());
    Ok(MonitorInfo {
        id: MonitorId(id),
        name: if friendly.is_empty() { name } else { friendly },
        bounds: PhysicalRect::new(
            m.x().map_err(backend_err)?,
            m.y().map_err(backend_err)?,
            m.width().map_err(backend_err)?,
            m.height().map_err(backend_err)?,
        ),
        scale_factor: f64::from(m.scale_factor().map_err(backend_err)?),
        is_primary: m.is_primary().map_err(backend_err)?,
    })
}

impl ScreenCapturer for XcapCapturer {
    fn capabilities(&self) -> CaptureCapabilities {
        #[cfg(target_os = "linux")]
        if self.session.is_wayland() && super::kde::enabled() {
            return CaptureCapabilities {
                backend: "xdg-screenshot".into(),
                silent: false,
                per_monitor: false,
            };
        }
        CaptureCapabilities {
            backend: match self.session {
                SessionKind::Wayland => "xcap-wayland".into(),
                SessionKind::X11 => "xcap-x11".into(),
                SessionKind::Windows => "xcap-windows".into(),
                SessionKind::MacOs => "xcap-macos".into(),
                SessionKind::Unknown => "xcap".into(),
            },
            // GNOME may show a portal permission dialog on first use.
            silent: !self.session.is_wayland(),
            per_monitor: true,
        }
    }

    fn layout(&self) -> PlatformResult<DisplayLayout> {
        let monitors = xcap::Monitor::all().map_err(backend_err)?;
        Ok(DisplayLayout {
            monitors: monitors
                .iter()
                .map(monitor_info)
                .collect::<PlatformResult<_>>()?,
        })
    }

    fn capture_all(&self) -> PlatformResult<Vec<MonitorFrame>> {
        let layout = self.layout()?;
        if layout.monitors.is_empty() {
            return Err(PlatformError::Unsupported("no monitors reported".into()));
        }
        #[cfg(target_os = "linux")]
        if self.session.is_wayland() && super::kde::enabled() {
            return super::kde::capture(layout);
        }
        // Keep xcap's compositor-specific paths for other Wayland sessions.
        if self.session.is_wayland() || layout.monitors.len() == 1 {
            return layout
                .monitors
                .into_iter()
                .map(|monitor| {
                    Ok(MonitorFrame {
                        image: capture_one(&monitor.id)?,
                        monitor,
                    })
                })
                .collect();
        }
        // One thread per monitor. `xcap::Monitor` holds a raw HMONITOR on
        // Windows and is not Send, so each thread enumerates on its own and
        // finds its monitor by id. Spike S1: 2×1440p 43 ms serial → 32 ms.
        std::thread::scope(|s| {
            let jobs: Vec<_> = layout
                .monitors
                .into_iter()
                .map(|monitor| {
                    let handle = s.spawn({
                        let id = monitor.id.clone();
                        move || capture_one(&id)
                    });
                    (monitor, handle)
                })
                .collect();
            jobs.into_iter()
                .map(|(monitor, handle)| {
                    let image = handle
                        .join()
                        .map_err(|_| PlatformError::Backend("capture thread panicked".into()))??;
                    Ok(MonitorFrame { monitor, image })
                })
                .collect()
        })
    }
}

/// Captures the monitor with this id, enumerating on the calling thread.
fn capture_one(id: &MonitorId) -> PlatformResult<image::RgbaImage> {
    let monitors = xcap::Monitor::all().map_err(backend_err)?;
    for m in &monitors {
        if monitor_info(m)?.id == *id {
            return m.capture_image().map_err(backend_err);
        }
    }
    Err(PlatformError::Missing(format!(
        "monitor {} disappeared",
        id.0
    )))
}
