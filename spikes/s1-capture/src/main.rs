//! Spike S1 — capture, monitor geometry/DPI and overlay window pool.
//!
//! ```text
//! s1-capture geometry
//! s1-capture capture-bench [--runs 30]
//! s1-capture overlay-bench [--runs 30] [--transports bmp,png,...] [--modes ready-then-show,...] [--capture gdi-par|xcap-seq|xcap-par]
//! s1-capture coverage
//! s1-capture memory
//! s1-capture hotkey [--runs 10]
//! s1-capture watch [--minutes 10]      # interactive: Ctrl+Alt+Shift+F9 shows the overlay, Esc hides
//! ```
//! Results go to `out/<mode>.json` and stdout.

#![cfg(windows)]

mod bench;
mod capture;
mod dxgi;
mod frames;
mod pool;
mod screenwatch;
mod sharedbuf;
mod stats;
mod watcher;
mod win32;

use std::sync::Mutex;
use std::sync::mpsc::{self, Sender};
use std::time::Instant;

use serde::Deserialize;
use tauri::{Manager, RunEvent, WindowEvent};
use tauri_plugin_global_shortcut::ShortcutState;

use crate::frames::FrameStore;

/// Event from an overlay page (see ui/overlay.html).
#[derive(Debug, Clone, Deserialize)]
pub struct OverlayEvent {
    pub label: String,
    pub epoch: i64,
    pub kind: String,
    /// `performance.now()` in the page.
    pub t: f64,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

impl OverlayEvent {
    pub fn num(&self, key: &str) -> f64 {
        self.extra
            .get(key)
            .and_then(serde_json::Value::as_f64)
            .unwrap_or(f64::NAN)
    }
    pub fn str(&self, key: &str) -> String {
        self.extra
            .get(key)
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_owned()
    }
}

#[derive(Debug)]
pub enum Msg {
    Js(Instant, OverlayEvent),
    Hotkey(Instant),
    ScaleFactorChanged(String, f64),
    Display(Vec<&'static str>),
}

pub struct Shared {
    pub frames: FrameStore,
    pub tx: Mutex<Sender<Msg>>,
}

impl Shared {
    pub fn send(&self, m: Msg) {
        if let Ok(tx) = self.tx.lock() {
            let _ = tx.send(m);
        }
    }
}

#[tauri::command]
fn overlay_event(ev: OverlayEvent, state: tauri::State<'_, Shared>) {
    state.send(Msg::Js(Instant::now(), ev));
}

pub struct Args {
    pub mode: String,
    pub raw: Vec<String>,
}

impl Args {
    pub fn get(&self, flag: &str) -> Option<&str> {
        self.raw
            .iter()
            .position(|a| a == flag)
            .and_then(|i| self.raw.get(i + 1))
            .map(String::as_str)
    }
    pub fn num(&self, flag: &str, default: usize) -> usize {
        self.get(flag).and_then(|v| v.parse().ok()).unwrap_or(default)
    }
}

fn main() {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let args = Args {
        mode: raw.first().cloned().unwrap_or_else(|| "geometry".into()),
        raw,
    };
    std::fs::create_dir_all(bench::out_dir()).ok();

    // Probe BEFORE tao creates the event loop (which is where Tauri makes
    // the process per-monitor-v2 aware — the manifest does not).
    let pre = bench::geometry_probe("before tauri::Builder::build (manifest only)");

    let (tx, rx) = mpsc::channel::<Msg>();
    let app = tauri::Builder::default()
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, _shortcut, event| {
                    if event.state == ShortcutState::Pressed {
                        app.state::<Shared>().send(Msg::Hotkey(Instant::now()));
                    }
                })
                .build(),
        )
        .register_asynchronous_uri_scheme_protocol("vsframe", |ctx, request, responder| {
            let response = ctx.app_handle().state::<Shared>().frames.respond(&request);
            responder.respond(response);
        })
        .manage(Shared {
            frames: FrameStore::default(),
            tx: Mutex::new(tx),
        })
        .invoke_handler(tauri::generate_handler![overlay_event])
        .setup(move |app| {
            let handle = app.handle().clone();
            std::thread::spawn(move || {
                let code = match bench::run(&handle, &args, rx, pre) {
                    Ok(()) => 0,
                    Err(e) => {
                        eprintln!("s1-capture: {e}");
                        1
                    }
                };
                handle.exit(code);
            });
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("tauri app");

    app.run(|app, event| match event {
        RunEvent::WindowEvent {
            label,
            event: WindowEvent::ScaleFactorChanged { scale_factor, .. },
            ..
        } => app
            .state::<Shared>()
            .send(Msg::ScaleFactorChanged(label, scale_factor)),
        // Overlay windows come and go; never exit because none is left.
        RunEvent::ExitRequested { code: None, api, .. } => api.prevent_exit(),
        _ => {}
    });
}
