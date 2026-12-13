//! Spike modes. Everything runs on a background thread while the Tauri
//! event loop runs on the main thread.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{Value, json};
use tauri::{AppHandle, Manager, WebviewWindow};
use tauri_plugin_global_shortcut::GlobalShortcutExt;
use vs_core::geometry::{DisplayLayout, MonitorInfo};

use crate::capture::{self, RawFrame, timed};
use crate::frames::{self, Transport, frame_url, monitor_key};
use crate::pool::{OverlayPool, PoolEntry, ShowMode, create_overlay, place};
use crate::stats::Stats;
use crate::{Args, Msg, OverlayEvent, Shared, win32};

pub fn out_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("out")
}

fn write_json(name: &str, v: &impl Serialize) {
    let path = out_dir().join(format!("{name}.json"));
    match serde_json::to_string_pretty(v) {
        Ok(s) => {
            let _ = std::fs::write(&path, s);
            println!("→ {}", path.display());
        }
        Err(e) => eprintln!("json: {e}"),
    }
}

fn ms_since(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.0
}

fn sleep_ms(ms: u64) {
    thread::sleep(Duration::from_millis(ms));
}

// ------------------------------------------------------------- geometry --

pub fn geometry_probe(label: &str) -> Value {
    let xcap_monitors: Vec<Value> = xcap::Monitor::all()
        .map(|all| {
            all.iter()
                .map(|m| {
                    let dims = m.capture_image().map(|i| i.dimensions()).ok();
                    json!({
                        "name": m.name().ok(),
                        "friendlyName": m.friendly_name().ok(),
                        "x": m.x().ok(), "y": m.y().ok(),
                        "width": m.width().ok(), "height": m.height().ok(),
                        "scaleFactor": m.scale_factor().ok(),
                        "isPrimary": m.is_primary().ok(),
                        "frequency": m.frequency().ok(),
                        "captureImageDims": dims,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    json!({
        "label": label,
        "dpi": win32::dpi_state(),
        "win32": win32::monitors(),
        "xcap": xcap_monitors,
    })
}

fn geometry(app: &AppHandle, pre: Value) {
    let post = geometry_probe("after tao EventLoop (inside setup)");
    let tauri_monitors: Vec<Value> = app
        .available_monitors()
        .unwrap_or_default()
        .iter()
        .map(|m| {
            json!({
                "name": m.name(),
                "position": [m.position().x, m.position().y],
                "size": [m.size().width, m.size().height],
                "scaleFactor": m.scale_factor(),
                "workArea": [m.work_area().position.x, m.work_area().position.y, m.work_area().size.width, m.work_area().size.height],
            })
        })
        .collect();

    // Cost of a layout snapshot (done on every hotkey press).
    let capturer = vs_platform::default_capturer();
    let xcap_layout: Vec<f64> = (0..200)
        .map(|_| timed(|| capturer.layout()).1)
        .collect();
    let win32_layout: Vec<f64> = (0..200).map(|_| timed(win32::layout).1).collect();
    let tauri_layout: Vec<f64> = (0..50)
        .map(|_| timed(|| app.available_monitors()).1)
        .collect();
    let (a, b) = (capturer.layout().ok(), win32::layout());

    let report = json!({
        "pre": pre,
        "post": post,
        "tauriAvailableMonitors": tauri_monitors,
        "vsPlatformLayout": a,
        "win32Layout": b,
        "layoutsEqual": a.as_ref() == Some(&b),
        "layoutCostMs": {
            "vsPlatformXcap": Stats::of(&xcap_layout),
            "win32Direct": Stats::of(&win32_layout),
            "tauriAvailableMonitors": Stats::of(&tauri_layout),
        },
    });
    println!("{}", serde_json::to_string_pretty(&report).unwrap_or_default());
    write_json("geometry", &report);
}

// -------------------------------------------------------- capture bench --

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum CaptureKind {
    XcapSeq,
    XcapPar,
    GdiSeq,
    GdiPar,
    /// DXGI Desktop Duplication, warm per-monitor worker threads.
    Dxgi,
}

impl CaptureKind {
    fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "xcap-seq" => Self::XcapSeq,
            "xcap-par" => Self::XcapPar,
            "gdi-seq" => Self::GdiSeq,
            "gdi-par" => Self::GdiPar,
            "dxgi" => Self::Dxgi,
            _ => return None,
        })
    }
    fn capture(self, layout: &DisplayLayout) -> Result<Vec<RawFrame>, String> {
        match self {
            Self::XcapSeq => capture::xcap_sequential(),
            Self::XcapPar => capture::xcap_parallel(layout),
            Self::GdiSeq => capture::gdi_sequential(layout),
            Self::GdiPar => capture::gdi_parallel(layout),
            Self::Dxgi => Err("dxgi needs Bench::dxgi".into()),
        }
    }
}

fn thumb(frame: &RawFrame, name: &str) {
    let img = frame.to_rgba_image();
    let small = image::imageops::resize(
        &img,
        frame.width / 4,
        frame.height / 4,
        image::imageops::FilterType::Triangle,
    );
    let _ = small.save(out_dir().join(format!("{name}.png")));
}

/// Mean absolute per-channel difference (0–255) and share of pixels whose
/// max channel diff exceeds `tol`. Both frames normalised to RGBA.
fn compare(a: &RawFrame, b: &RawFrame, tol: u8, skip: Option<(u32, u32)>) -> (f64, f64, Option<[u32; 4]>) {
    if a.width != b.width || a.height != b.height {
        return (f64::NAN, 1.0, None);
    }
    let (pa, pb) = (a.to_rgba_image(), b.to_rgba_image());
    let mut sum = 0u64;
    let mut over = 0u64;
    let mut bbox: Option<[u32; 4]> = None;
    let mut counted = 0u64;
    for (x, y, p) in pa.enumerate_pixels() {
        if let Some((sw, sh)) = skip
            && x < sw
            && y < sh
        {
            continue;
        }
        let q = pb.get_pixel(x, y);
        let mut m = 0u8;
        for c in 0..3 {
            let d = p.0[c].abs_diff(q.0[c]);
            sum += u64::from(d);
            m = m.max(d);
        }
        counted += 1;
        if m > tol {
            over += 1;
            bbox = Some(match bbox {
                None => [x, y, x, y],
                Some([x0, y0, x1, y1]) => [x0.min(x), y0.min(y), x1.max(x), y1.max(y)],
            });
        }
    }
    (
        sum as f64 / (counted as f64 * 3.0),
        over as f64 / counted as f64,
        bbox,
    )
}

fn capture_bench(runs: usize) -> Result<(), String> {
    let layout = win32::layout();
    println!("layout: {layout:#?}");
    let mut results: Vec<(String, Stats)> = Vec::new();
    let mut per_monitor_seq: Vec<Vec<f64>> = vec![Vec::new(); layout.monitors.len()];

    for kind in [
        CaptureKind::XcapSeq,
        CaptureKind::XcapPar,
        CaptureKind::GdiSeq,
        CaptureKind::GdiPar,
    ] {
        let _ = kind.capture(&layout)?; // warm-up
        let mut v = Vec::new();
        for _ in 0..runs {
            let (r, t) = timed(|| kind.capture(&layout));
            r?;
            v.push(t);
        }
        results.push((format!("{kind:?}"), Stats::of(&v)));
    }
    // Per-monitor cost of xcap's capture_image (what xcap-seq sums).
    {
        let all = xcap::Monitor::all().map_err(|e| e.to_string())?;
        for _ in 0..runs {
            for (i, m) in all.iter().enumerate().take(per_monitor_seq.len()) {
                let (_, t) = timed(|| m.capture_image());
                per_monitor_seq[i].push(t);
            }
        }
    }

    // DXGI Desktop Duplication.
    let mut dxgi_cold = Vec::new();
    let mut dxgi_open = Vec::new();
    let mut dxgi_stage: Vec<crate::dxgi::DxgiTimings> = Vec::new();
    let mut dxgi_warm = Vec::new();
    let mut dxgi_error = None;
    let mut dxgi_frames: Vec<RawFrame> = Vec::new();
    let find = |name: &str| layout.monitors.iter().find(|m| m.id.0 == name).cloned();
    match crate::dxgi::open_outputs() {
        Err(e) => dxgi_error = Some(format!("open: {e}")),
        Ok(outputs) => {
            // warm-device: device kept, new duplication per trigger.
            for _ in 0..runs {
                let t = Instant::now();
                let mut frames = Vec::new();
                for o in &outputs {
                    let Some(info) = find(&o.device_name) else { continue };
                    match o.capture(&info) {
                        Ok((f, st)) => {
                            dxgi_stage.push(st);
                            frames.push(f);
                        }
                        Err(e) => dxgi_error = Some(e),
                    }
                }
                dxgi_warm.push(ms_since(t));
                dxgi_frames = frames;
            }
            drop(outputs);
            // cold: device creation included.
            for _ in 0..runs.min(15) {
                let t = Instant::now();
                let (outs, open_ms) = timed(crate::dxgi::open_outputs);
                dxgi_open.push(open_ms);
                if let Ok(outs) = outs {
                    for o in &outs {
                        if let Some(info) = find(&o.device_name) {
                            let _ = o.capture(&info);
                        }
                    }
                }
                dxgi_cold.push(ms_since(t));
            }
        }
    }

    // Sanity: the variants must produce the same picture (captured back to
    // back so live content has little time to change).
    if let Ok(outs) = crate::dxgi::open_outputs() {
        dxgi_frames = outs
            .iter()
            .filter_map(|o| o.capture(&find(&o.device_name)?).ok().map(|(f, _)| f))
            .collect();
    }
    let xs = capture::xcap_sequential()?;
    let gs = capture::gdi_sequential(&layout)?;
    let mut sanity = Vec::new();
    for (i, x) in xs.iter().enumerate() {
        let key = monitor_key(&x.monitor.id.0);
        thumb(x, &format!("capture-xcap-{key}"));
        let g = gs.iter().find(|g| g.monitor.id == x.monitor.id);
        let d = dxgi_frames.iter().find(|d| d.monitor.id == x.monitor.id);
        sanity.push(json!({
            "monitor": x.monitor.id.0,
            "xcapDims": [x.width, x.height],
            "gdiDims": g.map(|g| [g.width, g.height]),
            "dxgiDims": d.map(|d| [d.width, d.height]),
            "xcapVsGdi": g.map(|g| compare(x, g, 8, None)),
            "xcapVsDxgi": d.map(|d| compare(x, d, 8, None)),
            "index": i,
        }));
        if let Some(d) = d {
            thumb(d, &format!("capture-dxgi-{key}"));
        }
    }

    // Encoding cost per transport (one frame set, repeated).
    let enc_runs = (runs / 3).max(5);
    let mut enc = Vec::new();
    for t in Transport::ALL {
        let mut seq = Vec::new();
        let mut par = Vec::new();
        let mut sizes = Vec::new();
        for _ in 0..enc_runs {
            let (out, ms) = timed(|| xs.iter().map(|f| frames::encode(f, t)).collect::<Vec<_>>());
            sizes = out.iter().map(Vec::len).collect();
            seq.push(ms);
            let (_, ms) = timed(|| {
                thread::scope(|s| {
                    let hs: Vec<_> = xs.iter().map(|f| s.spawn(move || frames::encode(f, t))).collect();
                    hs.into_iter().map(|h| h.join().map(|v| v.len()).unwrap_or(0)).collect::<Vec<_>>()
                })
            });
            par.push(ms);
        }
        enc.push(json!({
            "transport": t.name(),
            "allMonitorsSequentialMs": Stats::of(&seq),
            "allMonitorsParallelMs": Stats::of(&par),
            "bytesPerMonitor": sizes,
        }));
    }

    println!("\n| capture variant | median ms | p95 ms | min | max |\n|---|---|---|---|---|");
    for (name, s) in &results {
        println!("| {name} | {:.1} | {:.1} | {:.1} | {:.1} |", s.median, s.p95, s.min, s.max);
    }
    for (name, v) in [("dxgi warm-device", &dxgi_warm), ("dxgi cold", &dxgi_cold)] {
        let s = Stats::of(v);
        println!("| {name} | {:.1} | {:.1} | {:.1} | {:.1} |", s.median, s.p95, s.min, s.max);
    }
    println!("{}", serde_json::to_string_pretty(&enc).unwrap_or_default());

    write_json(
        "capture-bench",
        &json!({
            "runs": runs,
            "layout": layout,
            "variants": results.iter().map(|(n, s)| json!({"name": n, "ms": s})).collect::<Vec<_>>(),
            "xcapCaptureImagePerMonitorMs": per_monitor_seq.iter().map(|v| Stats::of(v)).collect::<Vec<_>>(),
            "dxgi": {
                "warmDeviceAllMonitorsMs": Stats::of(&dxgi_warm),
                "coldAllMonitorsMs": Stats::of(&dxgi_cold),
                "openOutputsMs": Stats::of(&dxgi_open),
                "duplicateMs": Stats::of(&dxgi_stage.iter().map(|s| s.duplicate_ms).collect::<Vec<_>>()),
                "acquireMs": Stats::of(&dxgi_stage.iter().map(|s| s.acquire_ms).collect::<Vec<_>>()),
                "readbackMs": Stats::of(&dxgi_stage.iter().map(|s| s.readback_ms).collect::<Vec<_>>()),
                "attempts": Stats::of(&dxgi_stage.iter().map(|s| f64::from(s.attempts)).collect::<Vec<_>>()),
                "error": dxgi_error,
            },
            "sanity": sanity,
            "encode": enc,
        }),
    );
    Ok(())
}

// ------------------------------------------------------- overlay trigger --

/// Distinct, non-black/white marker colour per epoch.
fn marker(epoch: u64) -> [u8; 3] {
    [
        (40 + (epoch * 53) % 180) as u8,
        (30 + (epoch * 97) % 180) as u8,
        (50 + (epoch * 31) % 180) as u8,
    ]
}

pub fn close(a: [u8; 3], b: [u8; 3]) -> bool {
    a.iter().zip(b).all(|(x, y)| x.abs_diff(y) <= 6)
}

#[derive(Debug, Default, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PollResult {
    /// Trigger → marker visible, per monitor (NaN = timeout).
    pub matched_ms: Vec<f64>,
    pub first_change_ms: f64,
    pub stale_seen: bool,
    pub black_seen: bool,
    pub white_seen: bool,
    pub polls: u32,
    pub poll_interval_ms: f64,
    pub changes: Vec<(f64, usize, [u8; 3])>,
}

#[derive(Debug, Default, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunRecord {
    pub mode: String,
    pub transport: String,
    pub capture: String,
    pub epoch: u64,
    pub reconcile_ms: f64,
    pub capture_ms: f64,
    pub encode_ms: f64,
    /// Trigger → all pages reported the frame decoded and swapped in.
    pub ready_ms: f64,
    /// Trigger → show/uncloak issued for all windows.
    pub shown_ms: f64,
    pub show_call_ms: f64,
    /// Trigger → requestAnimationFrame after the swap, slowest window.
    pub raf_ms: f64,
    /// Trigger → marker visible on screen, slowest monitor (ground truth).
    pub screen_ms: f64,
    pub js_load_ms: f64,
    pub js_fetch_ms: f64,
    pub ready_visibility: String,
    pub raf_visibility: String,
    pub foreground_ours: bool,
    /// UI-thread time of the last shared-buffer post (Transport::Shared).
    pub shared_post_ms: f64,
    pub poll: PollResult,
    pub errors: Vec<String>,
}

pub struct Bench<'a> {
    pub app: &'a AppHandle,
    pub rx: Receiver<Msg>,
    pub epoch: u64,
    /// Non-JS messages that arrived while waiting for JS events.
    pub backlog: Vec<Msg>,
    /// DXGI screen watchers per monitor id (ground truth for "painted").
    pub watchers: HashMap<String, crate::screenwatch::ScreenWatcher>,
    /// Warm DXGI capture workers (CaptureKind::Dxgi).
    pub dxgi: Option<crate::dxgi::DxgiWorkers>,
}

impl Bench<'_> {
    /// Starts DXGI watchers for every monitor not yet watched.
    pub fn ensure_watchers(&mut self, layout: &DisplayLayout) {
        let mut spawned = false;
        for m in &layout.monitors {
            if !self.watchers.contains_key(&m.id.0) {
                self.watchers
                    .insert(m.id.0.clone(), crate::screenwatch::ScreenWatcher::spawn(m.id.0.clone(), 4, 4));
                spawned = true;
            }
        }
        if spawned {
            sleep_ms(500);
        }
    }

    /// Collects JS events with `kind` for `epoch` from `labels`.
    fn wait_js(
        &mut self,
        kind: &str,
        epoch: i64,
        labels: &[String],
        timeout: Duration,
    ) -> HashMap<String, (Instant, OverlayEvent)> {
        let mut got = HashMap::new();
        let end = Instant::now() + timeout;
        while got.len() < labels.len() {
            let left = end.saturating_duration_since(Instant::now());
            match self.rx.recv_timeout(left) {
                Ok(Msg::Js(at, ev)) => {
                    if ev.kind == "error" {
                        eprintln!("js error from {}: {:?}", ev.label, ev.extra);
                    }
                    if ev.kind == kind && ev.epoch == epoch && labels.contains(&ev.label) {
                        got.insert(ev.label.clone(), (at, ev));
                    }
                }
                Ok(other) => self.backlog.push(other),
                Err(RecvTimeoutError::Timeout) | Err(RecvTimeoutError::Disconnected) => break,
            }
        }
        got
    }

    fn drain(&mut self) {
        while let Ok(m) = self.rx.try_recv() {
            if !matches!(m, Msg::Js(..)) {
                self.backlog.push(m);
            }
        }
    }

    pub fn hide_all(&self, pool: &OverlayPool) {
        for (_, w) in pool.windows(self.app) {
            if pool.mode.cloaked() {
                if let Some(h) = win32::hwnd_of(&w) {
                    let _ = win32::set_cloak(h, true);
                }
            } else {
                let _ = w.hide();
            }
            let _ = w.eval("__s1.clear()");
        }
    }

    /// Full hotkey path: reconcile → capture → encode → deliver → show.
    pub fn trigger(
        &mut self,
        pool: &mut OverlayPool,
        transport: Transport,
        cap: CaptureKind,
        t0: Instant,
        poll: bool,
        keep_frames: bool,
    ) -> (RunRecord, Vec<RawFrame>) {
        self.drain();
        self.epoch += 1;
        let epoch = self.epoch;
        let want = marker(epoch);
        let stale = marker(epoch.saturating_sub(1));
        let mut rec = RunRecord {
            mode: format!("{}{}", pool.mode.name(), if pool.transparent { "+transparent" } else { "" }),
            transport: transport.name().into(),
            capture: format!("{cap:?}"),
            epoch,
            ..Default::default()
        };

        // 1. capture first — the screen is "frozen" at this instant.
        let layout = win32::layout();
        let s = Instant::now();
        let captured = if cap == CaptureKind::Dxgi {
            self.dxgi
                .get_or_insert_with(|| crate::dxgi::DxgiWorkers::spawn(&layout))
                .capture(&layout)
        } else {
            cap.capture(&layout)
        };
        rec.capture_ms = ms_since(s);
        let frames_raw = match captured {
            Ok(f) => f,
            Err(e) => {
                rec.errors.push(e);
                return (rec, Vec::new());
            }
        };

        // 2. reconcile the pool against the layout we captured with.
        let s = Instant::now();
        let rep = pool.reconcile(self.app, &layout);
        rec.reconcile_ms = ms_since(s);
        if !rep.created.is_empty() {
            let labels = rep.created.clone();
            self.wait_js("loaded", -1, &labels, Duration::from_secs(10));
        }
        let windows = pool.windows(self.app);
        let labels: Vec<String> = windows.iter().map(|(e, _)| e.label.clone()).collect();

        if poll {
            self.ensure_watchers(&layout);
            for (e, _) in &windows {
                if let Some(w) = self.watchers.get(&e.monitor.id.0) {
                    w.start(crate::screenwatch::WatchCmd {
                        t0,
                        want,
                        stale,
                        deadline: Duration::from_secs(3),
                    });
                }
            }
        }

        // 3. encode (one thread per monitor) and publish.
        let s = Instant::now();
        let kept = if keep_frames {
            frames_raw
                .iter()
                .map(|f| RawFrame {
                    monitor: f.monitor.clone(),
                    width: f.width,
                    height: f.height,
                    pixels: f.pixels.clone(),
                    bgra: f.bgra,
                })
                .collect()
        } else {
            Vec::new()
        };
        let dims: HashMap<String, (u32, u32)> = frames_raw
            .iter()
            .map(|f| (f.monitor.id.0.clone(), (f.width, f.height)))
            .collect();
        let mut encoded: Vec<(String, Vec<u8>)> = thread::scope(|sc| {
            let hs: Vec<_> = frames_raw
                .into_iter()
                .map(|f| sc.spawn(move || (f.monitor.id.0.clone(), frames::encode_owned(f, transport))))
                .collect();
            hs.into_iter().filter_map(|h| h.join().ok()).collect()
        });
        let store = &self.app.state::<Shared>().frames;
        let mut shared_payloads: HashMap<String, Vec<u8>> = HashMap::new();
        for (id, bytes) in encoded.drain(..) {
            if transport == Transport::Shared {
                shared_payloads.insert(id, bytes);
            } else {
                store.put(&monitor_key(&id), epoch, transport, bytes);
            }
        }
        rec.encode_ms = ms_since(s);

        let mut deliver = |w: &WebviewWindow, e: &PoolEntry| {
            let key = monitor_key(&e.monitor.id.0);
            let (fw, fh) = dims.get(&e.monitor.id.0).copied().unwrap_or((0, 0));
            let msg = json!({
                "epoch": epoch, "url": frame_url(&key, epoch), "kind": transport.js_kind(),
                "width": fw, "height": fh, "marker": want,
            });
            if transport == Transport::Shared {
                if let Some(bytes) = shared_payloads.remove(&e.monitor.id.0) {
                    let _ = crate::sharedbuf::post(w, bytes, msg.to_string());
                }
            } else {
                let _ = w.eval(format!("__s1.load({msg})"));
            }
        };

        let show = |rec: &mut RunRecord| {
            let s = Instant::now();
            for (_, w) in &windows {
                match pool.mode {
                    ShowMode::Cloak | ShowMode::CloakPainted => {
                        if let Some(h) = win32::hwnd_of(w) {
                            let _ = win32::set_cloak(h, false);
                        }
                    }
                    _ => {
                        let _ = w.show();
                    }
                }
            }
            // Focus the first (primary-ordered) window.
            if let Some((_, w)) = windows.first() {
                if pool.mode.cloaked() {
                    if let Some(h) = win32::hwnd_of(w) {
                        win32::set_foreground(h);
                    }
                } else {
                    let _ = w.set_focus();
                }
            }
            rec.show_call_ms = ms_since(s);
            rec.shown_ms = ms_since(t0);
        };

        // 4. deliver + show according to the mode.
        if pool.mode == ShowMode::ShowThenLoad {
            show(&mut rec);
            for (e, w) in &windows {
                deliver(w, e);
            }
            let ready = self.wait_js("ready", epoch as i64, &labels, Duration::from_secs(5));
            rec.ready_ms = ready.values().map(|(at, _)| at.duration_since(t0).as_secs_f64() * 1000.0).fold(f64::NAN, f64::max);
            collect_js(&mut rec, &ready);
        } else {
            for (e, w) in &windows {
                deliver(w, e);
            }
            let ready = self.wait_js("ready", epoch as i64, &labels, Duration::from_secs(5));
            rec.ready_ms = ready.values().map(|(at, _)| at.duration_since(t0).as_secs_f64() * 1000.0).fold(f64::NAN, f64::max);
            collect_js(&mut rec, &ready);
            if ready.len() < labels.len() {
                rec.errors.push(format!("ready {}/{}", ready.len(), labels.len()));
            }
            if matches!(pool.mode, ShowMode::RafThenShow | ShowMode::CloakPainted) {
                let painted = self.wait_js("painted", epoch as i64, &labels, Duration::from_secs(1));
                rec.raf_ms = max_ms(&painted, t0);
                rec.raf_visibility = format!("painted-before-show:{:?}/{}", painted.keys().collect::<Vec<_>>(), labels.len());
            }
            show(&mut rec);
        }
        let raf = if matches!(pool.mode, ShowMode::RafThenShow | ShowMode::CloakPainted) {
            HashMap::new()
        } else {
            self.wait_js("raf", epoch as i64, &labels, Duration::from_secs(3))
        };
        if !raf.is_empty() {
            rec.raf_ms = max_ms(&raf, t0);
            rec.raf_visibility = raf.values().map(|(_, e)| e.str("visibility")).collect::<Vec<_>>().join(",");
        }
        rec.shared_post_ms = crate::sharedbuf::LAST_POST_US.load(Ordering::Relaxed) as f64 / 1000.0;

        if poll {
            let mut res = PollResult {
                first_change_ms: f64::NAN,
                ..Default::default()
            };
            for (i, (e, _)) in windows.iter().enumerate() {
                let p = self
                    .watchers
                    .get(&e.monitor.id.0)
                    .map(|w| w.finish(Duration::from_secs(4)))
                    .unwrap_or_default();
                res.matched_ms.push(p.matched_ms.first().copied().unwrap_or(f64::NAN));
                if res.first_change_ms.is_nan() || p.first_change_ms < res.first_change_ms {
                    res.first_change_ms = p.first_change_ms;
                }
                res.stale_seen |= p.stale_seen;
                res.black_seen |= p.black_seen;
                res.white_seen |= p.white_seen;
                res.polls += p.polls;
                res.changes.extend(p.changes.into_iter().map(|(t, _, c)| (t, i, c)));
            }
            res.changes.sort_by(|a, b| a.0.total_cmp(&b.0));
            rec.screen_ms = res.matched_ms.iter().copied().fold(f64::NAN, f64::max);
            if res.matched_ms.iter().any(|m| m.is_nan()) {
                rec.screen_ms = f64::NAN;
                rec.errors.push("marker not seen on every monitor".into());
            }
            rec.poll = res;
        }
        let fg = win32::foreground();
        rec.foreground_ours = windows
            .iter()
            .any(|(_, w)| win32::hwnd_of(w) == Some(fg));
        (rec, kept)
    }
}

fn max_ms(m: &HashMap<String, (Instant, OverlayEvent)>, t0: Instant) -> f64 {
    m.values()
        .map(|(at, _)| at.duration_since(t0).as_secs_f64() * 1000.0)
        .fold(f64::NAN, f64::max)
}

fn collect_js(rec: &mut RunRecord, ready: &HashMap<String, (Instant, OverlayEvent)>) {
    rec.js_load_ms = ready.values().map(|(_, e)| e.num("loadMs")).fold(f64::NAN, f64::max);
    rec.js_fetch_ms = ready.values().map(|(_, e)| e.num("fetchMs")).fold(f64::NAN, f64::max);
    rec.ready_visibility = ready.values().map(|(_, e)| e.str("visibility")).collect::<Vec<_>>().join(",");
}

fn new_pool(b: &mut Bench<'_>, mode: ShowMode) -> OverlayPool {
    new_pool_t(b, mode, false)
}

fn new_pool_t(b: &mut Bench<'_>, mode: ShowMode, transparent: bool) -> OverlayPool {
    let mut pool = OverlayPool::new(mode).with_transparency(transparent);
    let layout = win32::layout();
    b.ensure_watchers(&layout);
    let rep = pool.reconcile(b.app, &layout);
    let labels = rep.created.clone();
    let loaded = b.wait_js("loaded", -1, &labels, Duration::from_secs(15));
    println!(
        "pool {}: created {:?} in {:?} ms, loaded {}/{}",
        mode.name(),
        rep.created,
        rep.create_ms,
        loaded.len(),
        labels.len()
    );
    // Let WebView2 settle after first navigation.
    sleep_ms(1500);
    pool
}

fn destroy_pool(b: &Bench<'_>, pool: OverlayPool) {
    for (_, w) in pool.windows(b.app) {
        let _ = w.destroy();
    }
    sleep_ms(500);
}

#[derive(Serialize)]
struct Summary {
    mode: String,
    transport: String,
    capture: String,
    runs: usize,
    capture_ms: Stats,
    encode_ms: Stats,
    ready_ms: Stats,
    shown_ms: Stats,
    raf_ms: Stats,
    screen_ms: Stats,
    js_load_ms: Stats,
    js_fetch_ms: Stats,
    stale_runs: usize,
    black_runs: usize,
    white_runs: usize,
    foreground_runs: usize,
    failed_runs: usize,
    poll_interval_ms: f64,
}

fn summarize(recs: &[RunRecord]) -> Summary {
    let f = |g: fn(&RunRecord) -> f64| Stats::of(&recs.iter().map(g).collect::<Vec<_>>());
    let first = recs.first().cloned().unwrap_or_default();
    Summary {
        mode: first.mode,
        transport: first.transport,
        capture: first.capture,
        runs: recs.len(),
        capture_ms: f(|r| r.capture_ms),
        encode_ms: f(|r| r.encode_ms),
        ready_ms: f(|r| r.ready_ms),
        shown_ms: f(|r| r.shown_ms),
        raf_ms: f(|r| r.raf_ms),
        screen_ms: f(|r| r.screen_ms),
        js_load_ms: f(|r| r.js_load_ms),
        js_fetch_ms: f(|r| r.js_fetch_ms),
        stale_runs: recs.iter().filter(|r| r.poll.stale_seen).count(),
        black_runs: recs.iter().filter(|r| r.poll.black_seen).count(),
        white_runs: recs.iter().filter(|r| r.poll.white_seen).count(),
        foreground_runs: recs.iter().filter(|r| r.foreground_ours).count(),
        failed_runs: recs.iter().filter(|r| !r.errors.is_empty()).count(),
        poll_interval_ms: Stats::of(&recs.iter().map(|r| r.poll.poll_interval_ms).collect::<Vec<_>>()).median,
    }
}

fn print_summaries(sums: &[Summary]) {
    println!(
        "\n| mode | transport | capture | encode | ready | shown | raf | SCREEN | js load | fetch | stale | black | fg | fail |"
    );
    println!("|---|---|---|---|---|---|---|---|---|---|---|---|---|---|");
    for s in sums {
        println!(
            "| {} | {} | {} | {} | {} | {} | {} | **{}** | {} | {} | {} | {} | {}/{} | {} |",
            s.mode,
            s.transport,
            s.capture_ms.cell(),
            s.encode_ms.cell(),
            s.ready_ms.cell(),
            s.shown_ms.cell(),
            s.raf_ms.cell(),
            s.screen_ms.cell(),
            s.js_load_ms.cell(),
            s.js_fetch_ms.cell(),
            s.stale_runs,
            s.black_runs,
            s.foreground_runs,
            s.runs,
            s.failed_runs
        );
    }
}

fn overlay_bench(b: &mut Bench<'_>, args: &Args) -> Result<(), String> {
    let runs = args.num("--runs", 30);
    let transports: Vec<Transport> = args
        .get("--transports")
        .map(|s| s.split(',').filter_map(Transport::parse).collect())
        .unwrap_or_else(|| Transport::ALL.to_vec());
    let modes: Vec<ShowMode> = args
        .get("--modes")
        .map(|s| s.split(',').filter_map(ShowMode::parse).collect())
        .unwrap_or_else(|| ShowMode::ALL.to_vec());
    let cap = args
        .get("--capture")
        .and_then(CaptureKind::parse)
        .unwrap_or(CaptureKind::GdiPar);
    let tag = args.get("--tag").unwrap_or("overlay-bench").to_owned();
    let transparent = args.raw.iter().any(|a| a == "--transparent");
    if cap == CaptureKind::Dxgi {
        b.dxgi = Some(crate::dxgi::DxgiWorkers::spawn(&win32::layout()));
        sleep_ms(500);
    }

    let mut all = Vec::new();
    let mut sums = Vec::new();
    for mode in modes {
        let mut pool = new_pool_t(b, mode, transparent);
        for &t in &transports {
            // warm-up run (first decode of a format, first protocol hit)
            b.hide_all(&pool);
            sleep_ms(400);
            let _ = b.trigger(&mut pool, t, cap, Instant::now(), false, false);
            let mut recs = Vec::new();
            for _ in 0..runs {
                b.hide_all(&pool);
                sleep_ms(350);
                let (r, _) = b.trigger(&mut pool, t, cap, Instant::now(), true, false);
                if !r.errors.is_empty() {
                    eprintln!("run {} {:?}", r.epoch, r.errors);
                }
                recs.push(r);
            }
            let s = summarize(&recs);
            print_summaries(std::slice::from_ref(&s));
            sums.push(s);
            all.extend(recs);
        }
        b.hide_all(&pool);
        destroy_pool(b, pool);
    }
    print_summaries(&sums);
    write_json(&tag, &json!({ "summaries": sums, "runs": all }));
    Ok(())
}

// --------------------------------------------------------------- coverage --

fn coverage(b: &mut Bench<'_>) -> Result<(), String> {
    let mut report = serde_json::Map::new();

    // White flash on the very first show of a fresh window (no frame yet):
    // poll the centre pixel while showing an un-fed window.
    for transparent in [false, true] {
        let layout = win32::layout();
        let m = layout.monitors.first().ok_or("no monitor")?.clone();
        let label = format!("ovl-flash-{transparent}");
        let w = create_overlay(b.app, &label, &m.bounds, ShowMode::ReadyThenShow, transparent)
            .map_err(|e| e.to_string())?;
        b.wait_js("loaded", -1, std::slice::from_ref(&label), Duration::from_secs(15));
        let before = win32::screen_pixel(m.bounds.x + m.bounds.width as i32 / 2, m.bounds.y + m.bounds.height as i32 / 2);
        sleep_ms(800);
        let (cx, cy) = (
            m.bounds.x + m.bounds.width as i32 / 2,
            m.bounds.y + m.bounds.height as i32 / 2,
        );
        let t0 = Instant::now();
        let _ = w.show();
        let mut seen: Vec<(f64, [u8; 3])> = Vec::new();
        while t0.elapsed() < Duration::from_millis(600) {
            let c = win32::screen_pixel(cx, cy);
            if seen.last().map(|l| l.1) != Some(c) {
                seen.push((ms_since(t0), c));
            }
        }
        let _ = w.destroy();
        report.insert(
            format!("firstShowCentrePixel{}", if transparent { "Transparent" } else { "Opaque" }),
            json!({"beforeShow": before, "sequence": seen}),
        );
        sleep_ms(500);
    }

    let mut pool = new_pool_t(b, ShowMode::ReadyThenShow, true);
    b.hide_all(&pool);
    sleep_ms(400);
    let (rec, frozen) = b.trigger(&mut pool, Transport::Shared, CaptureKind::GdiPar, Instant::now(), true, true);
    report.insert("trigger".into(), json!(rec));
    sleep_ms(600);

    let windows = pool.windows(b.app);
    for (_, w) in &windows {
        let _ = w.eval("__s1.info()");
    }
    let info = b.wait_js("info", -1, &windows.iter().map(|(e, _)| e.label.clone()).collect::<Vec<_>>(), Duration::from_secs(3));
    let mut wins = Vec::new();
    for (e, w) in &windows {
        let h = win32::hwnd_of(w);
        let r = e.monitor.bounds;
        let centre = (r.x + r.width as i32 / 2, r.y + r.height as i32 / 2);
        let at_centre = win32::root_window_at(centre.0, centre.1);
        wins.push(json!({
            "label": e.label,
            "monitor": e.monitor,
            "tauri": {
                "outerPosition": w.outer_position().ok().map(|p| [p.x, p.y]),
                "outerSize": w.outer_size().ok().map(|s| [s.width, s.height]),
                "innerSize": w.inner_size().ok().map(|s| [s.width, s.height]),
                "scaleFactor": w.scale_factor().ok(),
            },
            "win32": h.map(win32::window_rects),
            "hitTestCentreIsOverlay": h.map(|h| h == at_centre),
            "hitTestCentreClass": win32::class_name(at_centre),
            "taskbarAbove": h.and_then(win32::taskbar_above),
            "js": info.get(&e.label).map(|(_, ev)| Value::Object(ev.extra.clone())),
        }));
    }
    report.insert("windows".into(), json!(wins));
    report.insert("foregroundClass".into(), json!(win32::class_name(win32::foreground())));
    report.insert(
        "foregroundIsOverlay".into(),
        json!(windows.iter().any(|(_, w)| win32::hwnd_of(w) == Some(win32::foreground()))),
    );

    // Frozen frame vs what is on screen now (1:1, no offset/seam/scaling).
    let layout = win32::layout();
    let now = capture::gdi_sequential(&layout)?;
    let mut cmp = Vec::new();
    for f in &frozen {
        let key = monitor_key(&f.monitor.id.0);
        if let Some(n) = now.iter().find(|n| n.monitor.id == f.monitor.id) {
            let (mad, frac, bbox) = compare(f, n, 8, Some((16, 16)));
            thumb(n, &format!("coverage-onscreen-{key}"));
            thumb(f, &format!("coverage-frozen-{key}"));
            // Same comparison shifted by one pixel: a correct overlay must be
            // much closer at offset 0 than at offset 1.
            let shifted = RawFrame {
                monitor: f.monitor.clone(),
                width: f.width - 1,
                height: f.height,
                pixels: f.pixels.chunks_exact(f.width as usize * 4).flat_map(|row| row[4..].to_vec()).collect(),
                bgra: f.bgra,
            };
            let cropped = RawFrame {
                monitor: n.monitor.clone(),
                width: n.width - 1,
                height: n.height,
                pixels: n.pixels.chunks_exact(n.width as usize * 4).flat_map(|row| row[..row.len() - 4].to_vec()).collect(),
                bgra: n.bgra,
            };
            let (mad1, frac1, _) = compare(&shifted, &cropped, 8, Some((16, 16)));
            cmp.push(json!({
                "monitor": f.monitor.id.0,
                "meanAbsDiff": mad, "fractionDiffering": frac, "diffBBox": bbox,
                "shift1px": {"meanAbsDiff": mad1, "fractionDiffering": frac1},
            }));
        }
    }
    report.insert("frozenVsScreen".into(), json!(cmp));

    // Solid magenta: every pixel of every monitor must be ours (taskbar,
    // seams, 1-px borders would show up as non-magenta).
    b.epoch += 1;
    for (_, w) in &windows {
        let _ = w.eval(format!("__s1.solid('#ff00ff', {})", b.epoch));
    }
    let labels: Vec<String> = windows.iter().map(|(e, _)| e.label.clone()).collect();
    b.wait_js("raf", b.epoch as i64, &labels, Duration::from_secs(3));
    sleep_ms(500);
    let now = capture::gdi_sequential(&layout)?;
    let mut solid = Vec::new();
    for n in &now {
        let img = n.to_rgba_image();
        let mut count = 0u64;
        let mut bbox: Option<[u32; 4]> = None;
        for (x, y, p) in img.enumerate_pixels() {
            if !(p.0[0] > 245 && p.0[1] < 10 && p.0[2] > 245) {
                count += 1;
                bbox = Some(match bbox {
                    None => [x, y, x, y],
                    Some([a, b2, c, d]) => [a.min(x), b2.min(y), c.max(x), d.max(y)],
                });
            }
        }
        thumb(n, &format!("coverage-solid-{}", monitor_key(&n.monitor.id.0)));
        solid.push(json!({"monitor": n.monitor.id.0, "nonMagentaPixels": count, "bbox": bbox}));
    }
    report.insert("solidMagenta".into(), json!(solid));

    // After hiding: hit test must reach whatever is below again.
    b.hide_all(&pool);
    sleep_ms(400);
    let hidden_hits: Vec<Value> = windows
        .iter()
        .map(|(e, w)| {
            let r = e.monitor.bounds;
            let at = win32::root_window_at(r.x + r.width as i32 / 2, r.y + r.height as i32 / 2);
            json!({"label": e.label, "hitIsOverlay": win32::hwnd_of(w) == Some(at), "class": win32::class_name(at)})
        })
        .collect();
    report.insert("afterHideHitTest".into(), json!(hidden_hits));
    destroy_pool(b, pool);

    // Cloaked-but-shown windows: are they click-through / invisible?
    let pool = new_pool(b, ShowMode::Cloak);
    let cloak_hits: Vec<Value> = pool
        .windows(b.app)
        .iter()
        .map(|(e, w)| {
            let r = e.monitor.bounds;
            let at = win32::root_window_at(r.x + r.width as i32 / 2, r.y + r.height as i32 / 2);
            json!({
                "label": e.label,
                "hitIsOverlay": win32::hwnd_of(w) == Some(at),
                "class": win32::class_name(at),
                "isVisible": w.is_visible().ok(),
                "rects": win32::hwnd_of(w).map(win32::window_rects),
            })
        })
        .collect();
    report.insert("cloakedHitTest".into(), json!(cloak_hits));
    destroy_pool(b, pool);

    println!("{}", serde_json::to_string_pretty(&report).unwrap_or_default());
    write_json("coverage", &report);
    Ok(())
}

// ----------------------------------------------------------------- memory --

fn memory(b: &mut Bench<'_>) -> Result<(), String> {
    let layout = win32::layout();
    b.ensure_watchers(&layout);
    let mut rows = Vec::new();
    sleep_ms(1500);
    rows.push(json!({"windows": 0, "state": "no webview", "mem": win32::process_tree_memory()}));

    let mut created: Vec<(String, MonitorInfo)> = Vec::new();
    let mut create_times = Vec::new();
    for k in 1..=4usize {
        let m = layout.monitors[(k - 1) % layout.monitors.len()].clone();
        let label = format!("ovl-mem-{k}");
        let t = Instant::now();
        create_overlay(b.app, &label, &m.bounds, ShowMode::ReadyThenShow, true).map_err(|e| e.to_string())?;
        let built = ms_since(t);
        let loaded = b.wait_js("loaded", -1, std::slice::from_ref(&label), Duration::from_secs(15));
        let loaded_ms = loaded.get(&label).map(|(at, _)| at.duration_since(t).as_secs_f64() * 1000.0);
        create_times.push(json!({"label": label, "buildReturnedMs": built, "pageLoadedMs": loaded_ms}));
        created.push((label, m));
        sleep_ms(3000);
        rows.push(json!({"windows": k, "state": "hidden, idle", "mem": win32::process_tree_memory()}));
    }

    // Feed a frame to every window, show, hide (no clear) → clear.
    b.epoch += 1;
    let frames_now = capture::gdi_parallel(&layout)?;
    let labels: Vec<String> = created.iter().map(|(l, _)| l.clone()).collect();
    for (label, m) in &created {
        let f = frames_now.iter().find(|f| f.monitor.id == m.id).ok_or("frame")?;
        if let Some(w) = b.app.get_webview_window(label) {
            let msg = json!({"epoch": b.epoch, "kind": "shared",
                "width": f.width, "height": f.height, "marker": marker(b.epoch)});
            let _ = crate::sharedbuf::post(&w, frames::encode(f, Transport::Shared), msg.to_string());
        }
    }
    b.wait_js("ready", b.epoch as i64, &labels, Duration::from_secs(5));
    for l in &labels {
        if let Some(w) = b.app.get_webview_window(l) {
            let _ = w.show();
        }
    }
    sleep_ms(800);
    for l in &labels {
        if let Some(w) = b.app.get_webview_window(l) {
            let _ = w.hide();
        }
    }
    sleep_ms(3000);
    rows.push(json!({"windows": 4, "state": "after a frame was shown, hidden, frame kept", "mem": win32::process_tree_memory()}));
    for l in &labels {
        if let Some(w) = b.app.get_webview_window(l) {
            let _ = w.eval("__s1.clear()");
        }
    }
    sleep_ms(3000);
    rows.push(json!({"windows": 4, "state": "hidden, frame released (clear)", "mem": win32::process_tree_memory()}));
    for l in &labels {
        if let Some(w) = b.app.get_webview_window(l) {
            let _ = w.destroy();
        }
    }
    sleep_ms(3000);
    rows.push(json!({"windows": 0, "state": "all destroyed", "mem": win32::process_tree_memory()}));

    // Cold show: pool created at trigger time (environment already warm).
    let mut cold = Vec::new();
    for _ in 0..5 {
        let mut pool = OverlayPool::new(ShowMode::ReadyThenShow).with_transparency(true);
        let (rec, _) = b.trigger(&mut pool, Transport::Shared, CaptureKind::GdiPar, Instant::now(), true, false);
        cold.push(rec);
        b.hide_all(&pool);
        destroy_pool(b, pool);
    }
    let cold_screen = Stats::of(&cold.iter().map(|r| r.screen_ms).collect::<Vec<_>>());
    let cold_reconcile = Stats::of(&cold.iter().map(|r| r.reconcile_ms).collect::<Vec<_>>());
    let report = json!({
        "memory": rows,
        "createTimes": create_times,
        "coldShow": {"screenMs": cold_screen, "reconcileMs": cold_reconcile, "runs": cold},
    });
    println!("{}", serde_json::to_string_pretty(&report).unwrap_or_default());
    write_json("memory", &report);
    Ok(())
}

// ----------------------------------------------------------------- hotkey --

const HOTKEY: &str = "ctrl+alt+shift+F9";
const VK_CHORD: [u16; 4] = [0x11, 0x12, 0x10, 0x78]; // Ctrl, Alt, Shift, F9

fn wait_hotkey(b: &mut Bench<'_>, timeout: Duration) -> Option<Instant> {
    let end = Instant::now() + timeout;
    if let Some(i) = b.backlog.iter().position(|m| matches!(m, Msg::Hotkey(_))) {
        if let Msg::Hotkey(t) = b.backlog.remove(i) {
            return Some(t);
        }
    }
    loop {
        let left = end.saturating_duration_since(Instant::now());
        match b.rx.recv_timeout(left) {
            Ok(Msg::Hotkey(t)) => return Some(t),
            Ok(_) => continue,
            Err(_) => return None,
        }
    }
}

fn hotkey(b: &mut Bench<'_>, args: &Args) -> Result<(), String> {
    let runs = args.num("--runs", 10);
    b.app.global_shortcut().register(HOTKEY).map_err(|e| e.to_string())?;
    let mut pool = new_pool_t(b, ShowMode::ReadyThenShow, true);
    let mut recs = Vec::new();
    let mut hotkey_latency = Vec::new();
    for _ in 0..runs {
        b.hide_all(&pool);
        sleep_ms(500);
        b.drain();
        b.backlog.clear();
        let t_send = Instant::now();
        let sent = win32::send_chord(&VK_CHORD);
        let Some(t_hk) = wait_hotkey(b, Duration::from_secs(2)) else {
            eprintln!("hotkey not received (SendInput returned {sent})");
            continue;
        };
        hotkey_latency.push(t_hk.duration_since(t_send).as_secs_f64() * 1000.0);
        let (rec, _) = b.trigger(&mut pool, Transport::Shared, CaptureKind::GdiPar, t_send, true, false);
        recs.push(rec);
    }
    b.hide_all(&pool);
    let _ = b.app.global_shortcut().unregister(HOTKEY);
    let s = summarize(&recs);
    print_summaries(std::slice::from_ref(&s));
    let report = json!({
        "hotkey": HOTKEY,
        "sendInputToHandlerMs": Stats::of(&hotkey_latency),
        "summary": s,
        "runs": recs,
    });
    println!("{}", serde_json::to_string_pretty(&report["sendInputToHandlerMs"]).unwrap_or_default());
    write_json("hotkey", &report);
    destroy_pool(b, pool);
    Ok(())
}

// ------------------------------------------------------------------ watch --

/// Interactive harness for the manual checklist (hot-plug, DPI change).
fn watch(b: &mut Bench<'_>, args: &Args) -> Result<(), String> {
    let minutes = args.num("--minutes", 10) as u64;
    let log_path = out_dir().join("watch.log");
    let log = |line: String| {
        println!("{line}");
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&log_path) {
            let _ = writeln!(f, "{line}");
        }
    };
    let tx = b.app.state::<Shared>().tx.lock().map_err(|e| e.to_string())?.clone();
    crate::watcher::spawn(Duration::from_millis(300), move |msgs| {
        let _ = tx.send(Msg::Display(msgs));
    });
    b.app.global_shortcut().register(HOTKEY).map_err(|e| e.to_string())?;
    let mut pool = new_pool_t(b, ShowMode::ReadyThenShow, true);
    log(format!("watch: press {HOTKEY} to show overlay, Esc to dismiss; layout {:?}", pool.plan.layout()));
    let start = Instant::now();
    let mut visible = false;
    let dump = |pool: &OverlayPool, app: &AppHandle| -> String {
        pool.windows(app)
            .iter()
            .map(|(e, w)| {
                format!(
                    "{} monitor={:?}@{} outer={:?}/{:?} win32={:?}",
                    e.label,
                    e.monitor.bounds,
                    e.monitor.scale_factor,
                    w.outer_position().ok(),
                    w.outer_size().ok(),
                    win32::hwnd_of(w).map(win32::window_rects)
                )
            })
            .collect::<Vec<_>>()
            .join("\n  ")
    };
    while start.elapsed() < Duration::from_secs(minutes * 60) {
        let msg = if b.backlog.is_empty() {
            match b.rx.recv_timeout(Duration::from_secs(1)) {
                Ok(m) => m,
                Err(_) => continue,
            }
        } else {
            b.backlog.remove(0)
        };
        let elapsed = start.elapsed().as_secs_f64();
        match msg {
            Msg::Hotkey(t) => {
                let (rec, _) = b.trigger(&mut pool, Transport::Shared, CaptureKind::GdiPar, t, true, false);
                visible = true;
                log(format!(
                    "[{elapsed:.1}s] trigger: capture {:.1} reconcile {:.1} encode {:.1} ready {:.1} screen {:.1} ms fg={} errors={:?}",
                    rec.capture_ms, rec.reconcile_ms, rec.encode_ms, rec.ready_ms, rec.screen_ms, rec.foreground_ours, rec.errors
                ));
            }
            Msg::Js(_, ev) if ev.kind == "dismiss" => {
                b.hide_all(&pool);
                visible = false;
                log(format!("[{elapsed:.1}s] dismissed"));
            }
            Msg::Js(..) => {}
            Msg::ScaleFactorChanged(label, f) => {
                log(format!("[{elapsed:.1}s] ScaleFactorChanged {label} → {f}"));
                if visible {
                    b.hide_all(&pool);
                    visible = false;
                    log("  overlay cancelled (DPI changed while open)".into());
                }
            }
            Msg::Display(msgs) => {
                let layout = win32::layout();
                if visible {
                    b.hide_all(&pool);
                    visible = false;
                    log("  overlay cancelled (display change while open)".into());
                }
                let rep = pool.reconcile(b.app, &layout);
                log(format!(
                    "[{elapsed:.1}s] display change {msgs:?}\n  layout {layout:?}\n  reconcile {rep:?}\n  {}",
                    dump(&pool, b.app)
                ));
            }
        }
    }
    let _ = b.app.global_shortcut().unregister(HOTKEY);
    Ok(())
}

// ------------------------------------------------------------------- run --

pub fn run(app: &AppHandle, args: &Args, rx: Receiver<Msg>, pre: Value) -> Result<(), String> {
    let mut b = Bench {
        app,
        rx,
        epoch: 0,
        backlog: Vec::new(),
        watchers: HashMap::new(),
        dxgi: None,
    };
    // Avoid racing the event loop start.
    sleep_ms(300);
    match args.mode.as_str() {
        "geometry" => {
            geometry(app, pre);
            Ok(())
        }
        "capture-bench" => capture_bench(args.num("--runs", 30)),
        "overlay-bench" => overlay_bench(&mut b, args),
        "coverage" => coverage(&mut b),
        "memory" => memory(&mut b),
        "hotkey" => hotkey(&mut b, args),
        "watch" => watch(&mut b, args),
        "place-test" => place_test(&mut b),
        other => Err(format!("unknown mode {other}")),
    }
}

/// Moves one overlay across monitors and checks the rect each time
/// (exercises the position-then-size order).
fn place_test(b: &mut Bench<'_>) -> Result<(), String> {
    let layout = win32::layout();
    let first = layout.monitors.first().ok_or("no monitor")?.bounds;
    let w = create_overlay(b.app, "ovl-place", &first, ShowMode::ReadyThenShow, false).map_err(|e| e.to_string())?;
    b.wait_js("loaded", -1, &["ovl-place".into()], Duration::from_secs(15));
    let mut rows = Vec::new();
    for round in 0..3 {
        for m in &layout.monitors {
            let t = Instant::now();
            place(&w, &m.bounds);
            let ms = ms_since(t);
            let ok = crate::pool::rect_matches(&w, &m.bounds);
            rows.push(json!({
                "round": round, "monitor": m.id.0, "placeMs": ms, "rectMatches": ok,
                "outer": [w.outer_position().ok().map(|p| [p.x, p.y]), w.outer_size().ok().map(|s| [s.width as i32, s.height as i32])],
                "scaleFactor": w.scale_factor().ok(),
            }));
        }
    }
    let _ = w.destroy();
    println!("{}", serde_json::to_string_pretty(&rows).unwrap_or_default());
    write_json("place-test", &rows);
    Ok(())
}
