//! Native selection overlay for Wayland compositors with `wlr-layer-shell`
//! (KDE Plasma, Sway, Hyprland, COSMIC). Others use the webview overlay.
//!
//! WebKitGTK repaints and copies the whole screen for every frame of a drag,
//! on the GTK main thread, which cannot keep up with a 1440p 280 Hz monitor.
//! Here nothing is repainted: the frozen frame is uploaded once, and the shade
//! and outline are one-pixel buffers that the compositor moves and stretches.
//! Only the small panels ([`paint`]) and the lasso are drawn, on the CPU.
//!
//! One long-lived thread owns the fonts; each capture opens its own Wayland
//! connection, so monitors are always current and nothing stays mapped.

mod paint;
mod scene;
mod session;
mod shm;

use std::io::Write;
use std::os::unix::net::UnixStream;
use std::sync::{Mutex, mpsc};
use std::time::Instant;

use crate::i18n::tr;
use image::RgbaImage;
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use tauri::{AppHandle, Manager, Theme as WindowTheme};
use vs_core::actions::ActionKind;
use vs_core::geometry::MonitorInfo;
use vs_core::settings::ThemePreference;

pub(super) use session::supported;

struct Job {
    id: u64,
    started: Instant,
    hide_own_windows: bool,
    /// Readable or closed: cancel the capture.
    cancel: UnixStream,
}

impl Job {
    fn cancelled(&self) -> bool {
        let mut fds = [PollFd::new(&self.cancel, PollFlags::IN)];
        poll(&mut fds, Some(&Timespec::default())).is_ok_and(|ready| ready > 0)
    }
}

enum Outcome {
    Cancelled,
    Submitted {
        action: ActionKind,
        image: RgbaImage,
        monitor: MonitorInfo,
    },
}

pub(super) struct LayerOverlay {
    jobs: Mutex<mpsc::Sender<Job>>,
    running: Mutex<Running>,
}

/// The newest capture that has not been cancelled. An older one may still be
/// closing, so its end must not touch this.
#[derive(Default)]
struct Running {
    last_id: u64,
    /// Write end of the job's `cancel` stream.
    cancel: Option<UnixStream>,
}

impl Running {
    fn start(&mut self, cancel: UnixStream) -> u64 {
        self.last_id += 1;
        self.cancel = Some(cancel);
        self.last_id
    }

    /// Returns `false` when there was nothing to cancel.
    fn cancel(&mut self) -> bool {
        let Some(mut cancel) = self.cancel.take() else {
            return false;
        };
        let _ = cancel.write_all(&[0]);
        true
    }

    fn finished(&mut self, id: u64) {
        if id == self.last_id {
            self.cancel = None;
        }
    }
}

impl LayerOverlay {
    pub fn spawn(app: AppHandle) -> Self {
        let (jobs, inbox) = mpsc::channel::<Job>();
        std::thread::spawn(move || {
            // Loading fonts is slow once, so do it before the first capture.
            let fonts = paint::Fonts::new();
            drop(paint::Toolbar::capsule(1000.0, &fonts));
            for job in inbox {
                let (id, started) = (job.id, job.started);
                let result = run(&app, &fonts, &job);
                if let Some(state) = app.try_state::<super::OverlayState>() {
                    state.layer_finished(id);
                }
                super::trace_stage(started, "overlay closed");
                match result {
                    Ok(Outcome::Cancelled) => crate::drawer::capture_cancelled(&app),
                    Ok(Outcome::Submitted {
                        action,
                        image,
                        monitor,
                    }) => super::dispatch_native(&app, action, image, monitor),
                    Err(e) => {
                        crate::drawer::show_error(
                            &app,
                            &tr!(
                                "Could not capture the screen: {e}",
                                "Не удалось захватить экран: {e}"
                            ),
                        );
                    }
                }
            }
        });
        Self {
            jobs: Mutex::new(jobs),
            running: Mutex::default(),
        }
    }

    /// Starts a capture, or closes the one on screen.
    pub fn toggle(&self, hide_own_windows: bool) {
        let started = Instant::now();
        let Ok(mut running) = self.running.lock() else {
            return;
        };
        if running.cancel() {
            return;
        }
        let Ok((keep, cancel)) = UnixStream::pair() else {
            return;
        };
        let job = Job {
            id: running.start(keep),
            started,
            hide_own_windows,
            cancel,
        };
        if self.jobs.lock().is_ok_and(|jobs| jobs.send(job).is_err()) {
            running.cancel = None;
        }
    }

    pub fn cancel(&self) {
        if let Ok(mut running) = self.running.lock() {
            running.cancel();
        }
    }

    pub fn finished(&self, id: u64) {
        if let Ok(mut running) = self.running.lock() {
            running.finished(id);
        }
    }
}

fn run(app: &AppHandle, fonts: &paint::Fonts, job: &Job) -> Result<Outcome, String> {
    let settings = crate::settings_store::current(app);
    let actions = super::build_action_buttons(&settings, &app.state::<crate::AppState>().registry);
    let dark = match settings.theme {
        ThemePreference::Dark => true,
        ThemePreference::Light => false,
        ThemePreference::System => app
            .get_webview_window("main")
            .and_then(|w| w.theme().ok())
            .is_none_or(|t| t != WindowTheme::Light),
    };
    session::run(job, &actions, &paint::Theme::new(dark), fonts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_old_capture_closing_does_not_cancel_the_next_one() {
        let mut running = Running::default();
        let (first, _first_end) = UnixStream::pair().unwrap();
        let first = running.start(first);
        assert!(running.cancel());

        let (second, cancel) = UnixStream::pair().unwrap();
        let job = Job {
            id: running.start(second),
            started: Instant::now(),
            hide_own_windows: false,
            cancel,
        };
        running.finished(first);
        assert!(!job.cancelled());

        assert!(running.cancel());
        assert!(job.cancelled());
        assert!(!running.cancel());
    }
}
