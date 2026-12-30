//! Overlay windows: one pre-created, hidden, transparent window per monitor
//! (spike S1). On a capture: re-read the layout, reconcile the pool, capture
//! all monitors in memory, arm each window (`overlay:arm` or `overlay_mounted`
//! handshake), show a window only after its page called `overlay_ready`, and
//! focus the monitor under the cursor.
//!
//! Wayland compositors with layer-shell use the native overlay in [`layer`]
//! instead, and no webview is created for them.

#[cfg(target_os = "linux")]
mod layer;
#[cfg(target_os = "linux")]
mod wayland;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;
#[cfg(target_os = "linux")]
use std::time::Instant;

use crate::i18n::tr;
use image::RgbaImage;
use tauri::http::{Request, Response, StatusCode, header};
use tauri::window::Color;
use tauri::{
    AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize, UriSchemeContext,
    UriSchemeResponder, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent,
};
use vs_core::actions::{ActionButton, ActionKind, OverlayArm, OverlaySubmit};
use vs_core::engines::EngineRegistry;
use vs_core::geometry::{DisplayLayout, MonitorId, MonitorInfo, PhysicalPoint, PhysicalRect};
use vs_core::image_prep::{LASSO_FILL_OPAQUE, crop_selection};
use vs_core::platform::MonitorFrame;
use vs_core::settings::Settings;

/// Custom scheme serving frames from memory (`vsframe://localhost/<key>/<epoch>`
/// or `http://vsframe.localhost/<key>/<epoch>` on Windows).
pub(crate) const FRAME_SCHEME: &str = "vsframe";

const BMP_HEADER_LEN: usize = 14 + 40;
const ARM_WATCHDOG_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PoolEntry {
    pub label: String,
    pub monitor: MonitorInfo,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum PoolOp {
    Create { label: String, monitor: MonitorInfo },
    Move { label: String, monitor: MonitorInfo },
    Destroy { label: String, id: MonitorId },
}

/// Pure monitor-pool diffing state, independent of Tauri so it is unit-testable.
#[derive(Debug, Default, Clone)]
pub(crate) struct PoolPlan {
    pub entries: BTreeMap<MonitorId, PoolEntry>,
    generation: u32,
}

impl PoolPlan {
    pub fn layout(&self) -> DisplayLayout {
        DisplayLayout {
            monitors: self.entries.values().map(|e| e.monitor.clone()).collect(),
        }
    }

    pub fn plan(&mut self, next: &DisplayLayout) -> Vec<PoolOp> {
        if next.monitors.is_empty() {
            return Vec::new();
        }
        let diff = self.layout().diff(next);
        let mut ops = Vec::new();
        for id in diff.removed {
            if let Some(e) = self.entries.remove(&id) {
                ops.push(PoolOp::Destroy { label: e.label, id });
            }
        }
        for m in diff.changed {
            if let Some(e) = self.entries.get_mut(&m.id) {
                e.monitor = m.clone();
                ops.push(PoolOp::Move {
                    label: e.label.clone(),
                    monitor: m,
                });
            }
        }
        for m in diff.added {
            self.generation += 1;
            // Prefix `overlay-` matches capabilities/ui.json (`"windows": ["overlay-*"]`).
            let label = format!("overlay-{}-{}", monitor_key(&m.id.0), self.generation);
            self.entries.insert(
                m.id.clone(),
                PoolEntry {
                    label: label.clone(),
                    monitor: m.clone(),
                },
            );
            ops.push(PoolOp::Create { label, monitor: m });
        }
        ops
    }

    pub fn forget(&mut self, id: &MonitorId) -> Option<PoolEntry> {
        self.entries.remove(id)
    }
}

struct StoredFrame {
    epoch: u64,
    bytes: Option<Vec<u8>>,
}

/// One-shot in-memory BMP frame store backing the `vsframe` custom protocol.
#[derive(Default)]
pub(crate) struct FrameStore {
    frames: Mutex<HashMap<String, StoredFrame>>,
}

impl FrameStore {
    pub fn put(&self, key: &str, epoch: u64, bmp_bytes: Vec<u8>) {
        if let Ok(mut guard) = self.frames.lock() {
            guard.insert(
                key.to_owned(),
                StoredFrame {
                    epoch,
                    bytes: Some(bmp_bytes),
                },
            );
        }
    }

    pub fn clear(&self) {
        if let Ok(mut guard) = self.frames.lock() {
            guard.clear();
        }
    }

    pub fn respond(&self, req: &Request<Vec<u8>>) -> Response<Vec<u8>> {
        let path = req.uri().path().trim_start_matches('/');
        let mut parts = path.splitn(2, '/');
        let key = parts.next().unwrap_or("");
        let epoch: Option<u64> = parts.next().unwrap_or("").parse().ok();

        let hit = self.frames.lock().ok().and_then(|mut guard| {
            let slot = guard.get_mut(key)?;
            if Some(slot.epoch) != epoch {
                return None;
            }
            slot.bytes.take()
        });

        let builder = match hit {
            Some(body) => Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "image/bmp")
                .header(header::CACHE_CONTROL, "no-store")
                .body(body),
            None => return not_found(),
        };
        builder.unwrap_or_else(|_| not_found())
    }
}

/// What to do with a window that reported its frame as painted.
#[derive(Debug, Clone, PartialEq, Eq)]
enum ReadyOutcome {
    /// Late reply of a cancelled or older capture: the window stays hidden.
    Stale,
    Show,
    /// Show the window and focus the given label.
    ShowAndFocus(String),
}

#[derive(Default)]
struct OverlayInner {
    epoch: u64,
    active: bool,
    capturing: bool,
    pool: PoolPlan,
    raw_frames: HashMap<MonitorId, MonitorFrame>,
    mounted: HashSet<String>,
    pending_arms: HashMap<String, OverlayArm>,
    shown: HashSet<String>,
    armed_labels: HashSet<String>,
    focus_label: Option<String>,
}

impl OverlayInner {
    fn reset_session(&mut self) -> Vec<String> {
        self.active = false;
        self.raw_frames.clear();
        self.pending_arms.clear();
        self.shown.clear();
        self.armed_labels.clear();
        self.focus_label = None;
        self.pool
            .entries
            .values()
            .map(|e| e.label.clone())
            .collect()
    }

    fn cancel_if_active(&mut self, epoch: u64) -> Option<Vec<String>> {
        if !self.active || (epoch != 0 && self.epoch != epoch) {
            return None;
        }
        Some(self.reset_session())
    }

    fn register_mounted(&mut self, label: &str) -> Option<OverlayArm> {
        self.mounted.insert(label.to_owned());
        if !self.active {
            return None;
        }
        let arm = self.pending_arms.remove(label)?;
        (arm.epoch == self.epoch).then_some(arm)
    }

    fn mark_ready(&mut self, epoch: u64, label: &str) -> ReadyOutcome {
        if !self.active || self.epoch != epoch {
            return ReadyOutcome::Stale;
        }
        self.shown.insert(label.to_owned());
        let Some(focus) = self.focus_label.as_deref() else {
            return ReadyOutcome::Show;
        };
        if label == focus
            || (!self.armed_labels.is_empty() && self.shown.len() >= self.armed_labels.len())
        {
            ReadyOutcome::ShowAndFocus(focus.to_owned())
        } else {
            ReadyOutcome::Show
        }
    }

    fn watchdog_timed_out(&self, epoch: u64) -> bool {
        self.active && self.epoch == epoch && self.shown.is_empty()
    }
}

struct OverlayState {
    inner: Mutex<OverlayInner>,
    reconcile_lock: Mutex<()>,
    frames: Arc<FrameStore>,
    /// Set when the compositor supports the native overlay.
    #[cfg(target_os = "linux")]
    layer: Option<layer::LayerOverlay>,
}

#[cfg(target_os = "linux")]
impl OverlayState {
    fn layer_finished(&self, job: u64) {
        if let Some(layer) = &self.layer {
            layer.finished(job);
        }
    }
}

impl Default for OverlayState {
    fn default() -> Self {
        Self {
            inner: Mutex::new(OverlayInner::default()),
            reconcile_lock: Mutex::new(()),
            frames: Arc::new(FrameStore::default()),
            #[cfg(target_os = "linux")]
            layer: None,
        }
    }
}

fn resolve_focus_label(
    entries: &BTreeMap<MonitorId, PoolEntry>,
    layout: &DisplayLayout,
    cursor: Option<PhysicalPoint>,
) -> Option<String> {
    if let Some(pt) = cursor
        && let Some(mon) = layout.monitor_at(pt)
        && let Some(entry) = entries.get(&mon.id)
    {
        return Some(entry.label.clone());
    }
    entries
        .values()
        .find(|e| e.monitor.is_primary)
        .or_else(|| entries.values().next())
        .map(|e| e.label.clone())
}

/// Converts monitor ids like `\\.\DISPLAY1` into URL/label-safe tokens.
pub(crate) fn monitor_key(id: &str) -> String {
    let k: String = id
        .trim_start_matches(['\\', '.'])
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if k.is_empty() { "monitor".into() } else { k }
}

pub(crate) fn frame_url(key: &str, epoch: u64) -> String {
    if cfg!(windows) {
        format!("http://{FRAME_SCHEME}.localhost/{key}/{epoch}")
    } else {
        format!("{FRAME_SCHEME}://localhost/{key}/{epoch}")
    }
}

/// Encodes an RGBA image as an uncompressed top-down 32-bpp BGRA BMP.
pub(crate) fn encode_bmp(image: &RgbaImage) -> Vec<u8> {
    let (w, h) = image.dimensions();
    let pixel_bytes = (w as usize) * (h as usize) * 4;
    let image_size = u32::try_from(pixel_bytes).unwrap_or(u32::MAX);
    let file_size = BMP_HEADER_LEN as u32 + image_size;
    let mut out = Vec::with_capacity(BMP_HEADER_LEN + pixel_bytes);
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&file_size.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&(BMP_HEADER_LEN as u32).to_le_bytes());
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&(w as i32).to_le_bytes());
    out.extend_from_slice(&(-(h as i32)).to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&image_size.to_le_bytes());
    out.extend_from_slice(&2835u32.to_le_bytes());
    out.extend_from_slice(&2835u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());

    let raw = image.as_raw();
    #[allow(clippy::chunks_exact_to_as_chunks)]
    for px in raw.chunks_exact(4) {
        out.extend_from_slice(&[px[2], px[1], px[0], px[3]]);
    }
    out
}

/// Builds the ordered action-bar buttons from user settings and the registry.
pub(crate) fn build_action_buttons(
    settings: &Settings,
    registry: &EngineRegistry,
) -> Vec<ActionButton> {
    let mut buttons = Vec::new();
    let mut seen = Vec::new();
    let mut idx = 1usize;

    let mut push_engine = |id: &vs_core::engines::EngineId| {
        if seen.contains(id) || settings.disabled_engines.contains(id) {
            return;
        }
        let Some(spec) = registry.get(id.as_str()) else {
            return;
        };
        seen.push(id.clone());
        let shortcut = (idx <= 9).then(|| idx.to_string());
        idx += 1;
        buttons.push(ActionButton {
            label: spec.name.clone(),
            action: ActionKind::Search {
                engine_id: spec.id.clone(),
            },
            shortcut,
        });
    };

    for id in &settings.engine_order {
        push_engine(id);
    }
    for spec in &registry.engines {
        push_engine(&spec.id);
    }

    buttons.push(ActionButton {
        label: tr!("Copy", "Копировать"),
        action: ActionKind::CopyImage,
        shortcut: Some("C".into()),
    });
    buttons.push(ActionButton {
        label: "OCR".into(),
        action: ActionKind::Ocr,
        shortcut: Some("T".into()),
    });
    buttons.push(ActionButton {
        label: tr!("Translate", "Перевести"),
        action: ActionKind::Translate,
        shortcut: Some("R".into()),
    });
    buttons
}

pub(crate) fn init(app: &tauri::App) -> tauri::Result<()> {
    #[cfg(target_os = "linux")]
    if app.state::<crate::AppState>().session.is_wayland()
        // Escape hatch for a compositor with a broken layer-shell.
        && std::env::var_os("LASSOFIND_WEBVIEW_OVERLAY").is_none()
        && layer::supported()
    {
        app.manage(OverlayState {
            layer: Some(layer::LayerOverlay::spawn(app.handle().clone())),
            ..Default::default()
        });
        return Ok(());
    }
    app.manage(OverlayState::default());
    let handle = app.handle().clone();
    // Pre-warm hidden overlay windows once the event loop is running so
    // PerMonitorV2 DPI awareness is active and the first capture has no delay.
    tauri::async_runtime::spawn(async move {
        reconcile(&handle);
    });
    Ok(())
}

fn not_found() -> Response<Vec<u8>> {
    let mut response = Response::new(Vec::new());
    *response.status_mut() = StatusCode::NOT_FOUND;
    response
}

/// The scheme exists in every webview, including the search engine tabs, so a
/// remote page can request it too. Only the overlay may see the whole screen.
fn may_read_frames(webview_label: &str) -> bool {
    webview_label.starts_with("overlay-")
}

pub(crate) fn frame_protocol(
    ctx: UriSchemeContext<'_, tauri::Wry>,
    request: Request<Vec<u8>>,
    responder: UriSchemeResponder,
) {
    let response = match ctx.app_handle().try_state::<OverlayState>() {
        Some(state) if may_read_frames(ctx.webview_label()) => state.frames.respond(&request),
        _ => not_found(),
    };
    responder.respond(response);
}

fn place(window: &WebviewWindow, rect: &PhysicalRect) {
    #[cfg(target_os = "linux")]
    if window.state::<crate::AppState>().session.is_wayland() {
        wayland::fullscreen(window, *rect);
        return;
    }
    let _ = window.set_position(PhysicalPosition::new(rect.x, rect.y));
    let _ = window.set_size(PhysicalSize::new(rect.width, rect.height));
}

fn rect_matches(window: &WebviewWindow, rect: &PhysicalRect) -> bool {
    // A hidden Wayland toplevel has no compositor-assigned geometry yet.
    if window.state::<crate::AppState>().session.is_wayland() {
        return true;
    }
    let (Ok(pos), Ok(size)) = (window.outer_position(), window.outer_size()) else {
        return false;
    };
    pos.x == rect.x && pos.y == rect.y && size.width == rect.width && size.height == rect.height
}

fn create_overlay_window(
    app: &AppHandle,
    label: &str,
    bounds: &PhysicalRect,
) -> tauri::Result<WebviewWindow> {
    let wayland = app.state::<crate::AppState>().session.is_wayland();
    let w = WebviewWindowBuilder::new(app, label, WebviewUrl::App("overlay.html".into()))
        .title("Lassofind Overlay")
        .decorations(false)
        .resizable(wayland)
        .maximizable(false)
        .minimizable(false)
        .shadow(false)
        .skip_taskbar(true)
        .always_on_top(true)
        .focused(false)
        .visible(false)
        .disable_drag_drop_handler()
        .transparent(true)
        .background_color(Color(0, 0, 0, 0))
        .build()?;
    // Alt+F4 must cancel the whole capture. Destroying just this window
    // would leave a dead entry in the pool until the monitor layout changes.
    let handle = app.clone();
    w.on_window_event(move |event| {
        if let WindowEvent::CloseRequested { api, .. } = event {
            api.prevent_close();
            cancel_active(&handle);
        }
    });
    #[cfg(target_os = "linux")]
    wayland::prefer_native_refresh(&w);
    place(&w, bounds);
    Ok(w)
}

fn apply_ops(app: &AppHandle, pool: &mut PoolPlan, ops: Vec<PoolOp>, destroyed: &mut Vec<String>) {
    for op in ops {
        match op {
            PoolOp::Destroy { label, .. } => {
                destroyed.push(label.clone());
                if let Some(w) = app.get_webview_window(&label) {
                    let _ = w.destroy();
                }
            }
            PoolOp::Move { label, monitor } => {
                if let Some(w) = app.get_webview_window(&label) {
                    place(&w, &monitor.bounds);
                }
            }
            PoolOp::Create { label, monitor } => {
                if let Err(e) = create_overlay_window(app, &label, &monitor.bounds) {
                    eprintln!("lassofind: create overlay {label}: {e}");
                    pool.forget(&monitor.id);
                }
            }
        }
    }
}

/// Closes the overlay after a capture that ends without a selection.
fn clear_and_hide_labels(app: &AppHandle, state: &OverlayState, labels: Vec<String>) {
    state.frames.clear();
    crate::hotkey::disarm_escape(app);
    for label in labels {
        let _ = app.emit_to(&label, "overlay:disarm", ());
        if let Some(w) = app.get_webview_window(&label) {
            let _ = w.hide();
        }
    }
    crate::drawer::capture_cancelled(app);
}

fn hide_all_and_clear(app: &AppHandle, state: &OverlayState) {
    let labels: Vec<String> = if let Ok(mut inner) = state.inner.lock() {
        inner.reset_session()
    } else {
        Vec::new()
    };
    clear_and_hide_labels(app, state, labels);
}

fn reconcile_layout(app: &AppHandle, layout: &DisplayLayout) {
    let Some(state) = app.try_state::<OverlayState>() else {
        return;
    };
    let Ok(_reconcile_guard) = state.reconcile_lock.lock() else {
        return;
    };
    let mut labels_to_hide = Vec::new();
    let ops = {
        let Ok(mut inner) = state.inner.lock() else {
            return;
        };
        let ops = inner.pool.plan(layout);
        if inner.active && !ops.is_empty() {
            labels_to_hide = inner.reset_session();
        }
        ops
    };
    if !labels_to_hide.is_empty() {
        clear_and_hide_labels(app, &state, labels_to_hide);
    }
    if ops.is_empty() {
        return;
    }

    let mut plan_copy = if let Ok(inner) = state.inner.lock() {
        inner.pool.clone()
    } else {
        return;
    };
    let mut destroyed = Vec::new();
    apply_ops(app, &mut plan_copy, ops, &mut destroyed);

    // Re-check geometry after move/create (WM_DPICHANGED can resize on move).
    let mismatched: Vec<(MonitorId, String)> = plan_copy
        .entries
        .values()
        .filter_map(|e| {
            let w = app.get_webview_window(&e.label)?;
            (!rect_matches(&w, &e.monitor.bounds)).then(|| (e.monitor.id.clone(), e.label.clone()))
        })
        .collect();
    for (id, label) in mismatched {
        destroyed.push(label.clone());
        plan_copy.forget(&id);
        if let Some(w) = app.get_webview_window(&label) {
            let _ = w.destroy();
        }
    }
    let fix_ops = plan_copy.plan(layout);
    if !fix_ops.is_empty() {
        apply_ops(app, &mut plan_copy, fix_ops, &mut destroyed);
    }

    if let Ok(mut inner) = state.inner.lock() {
        inner.pool = plan_copy;
        if !destroyed.is_empty() {
            inner.mounted.retain(|label| !destroyed.contains(label));
        }
    }
}

/// Brings the window pool in line with the current display layout.
pub(crate) fn reconcile(app: &AppHandle) {
    #[cfg(target_os = "linux")]
    if app
        .try_state::<OverlayState>()
        .is_none_or(|state| state.layer.is_some())
    {
        return;
    }
    let Ok(layout) = vs_platform::default_capturer().layout() else {
        return;
    };
    reconcile_layout(app, &layout);
}

/// Cancels any active capture session (global Escape or a window close).
pub(crate) fn cancel_active(app: &AppHandle) {
    #[cfg(target_os = "linux")]
    if let Some(state) = app.try_state::<OverlayState>()
        && let Some(layer) = &state.layer
    {
        layer.cancel();
        return;
    }
    if let Some(state) = app.try_state::<OverlayState>()
        && let Ok(mut inner) = state.inner.lock()
        && let Some(labels) = inner.cancel_if_active(0)
    {
        drop(inner);
        clear_and_hide_labels(app, &state, labels);
    }
}

/// Prints how long each step of a capture took when `LASSOFIND_TIMINGS` is set.
#[cfg(target_os = "linux")]
fn trace_stage(start: Instant, stage: &str) {
    if std::env::var_os("LASSOFIND_TIMINGS").is_some() {
        eprintln!(
            "lassofind: {stage} {:.1} ms",
            start.elapsed().as_secs_f64() * 1000.
        );
    }
}

type PreparedFrames = Vec<(String, Vec<u8>, MonitorFrame)>;

/// Hands every overlay window its frozen bitmap. Returns the new epoch.
fn arm_windows(
    app: &AppHandle,
    layout: &DisplayLayout,
    cursor: Option<PhysicalPoint>,
    prepared: PreparedFrames,
) -> Option<u64> {
    let state = app.try_state::<OverlayState>()?;
    let settings = crate::settings_store::current(app);
    let actions = build_action_buttons(&settings, &app.state::<crate::AppState>().registry);
    let mut immediate = Vec::new();
    let mut inner = state.inner.lock().ok()?;
    inner.capturing = false;
    if !layout
        .monitors
        .iter()
        .any(|m| inner.pool.entries.contains_key(&m.id))
    {
        drop(inner);
        crate::drawer::show_error(
            app,
            &tr!(
                "Could not prepare the selection windows",
                "Не удалось подготовить окна выделения для мониторов"
            ),
        );
        return None;
    }
    inner.reset_session();
    inner.epoch += 1;
    inner.active = true;
    inner.focus_label = resolve_focus_label(&inner.pool.entries, layout, cursor);
    state.frames.clear();
    let epoch = inner.epoch;
    for (key, bmp, frame) in prepared {
        state.frames.put(&key, epoch, bmp);
        if let Some(entry) = inner.pool.entries.get(&frame.monitor.id) {
            let label = entry.label.clone();
            let arm = OverlayArm {
                epoch,
                monitor: frame.monitor.clone(),
                frame_url: frame_url(&key, epoch),
                actions: actions.clone(),
            };
            inner.armed_labels.insert(label.clone());
            if inner.mounted.contains(&label) {
                immediate.push((label, arm));
            } else {
                inner.pending_arms.insert(label, arm);
            }
        }
        inner.raw_frames.insert(frame.monitor.id.clone(), frame);
    }
    drop(inner);
    crate::hotkey::arm_escape(app);
    for (label, arm) in immediate {
        let _ = app.emit_to(&label, "overlay:arm", &arm);
    }
    Some(epoch)
}

/// Continues with what the user selected in the native overlay.
#[cfg(target_os = "linux")]
fn dispatch_native(app: &AppHandle, action: ActionKind, image: RgbaImage, monitor: MonitorInfo) {
    let Some(state) = app.try_state::<OverlayState>() else {
        return;
    };
    let id = {
        let Ok(mut inner) = state.inner.lock() else {
            return;
        };
        inner.epoch += 1;
        inner.epoch
    };
    crate::drawer::capture_submitted(app);
    let captured = crate::actions::Captured {
        id,
        image: Arc::new(image),
        monitor,
    };
    crate::actions::dispatch(app, action, captured);
}

/// Whether the capture itself can leave this app's windows out of the picture,
/// so there is no need to wait until they have disappeared from the screen.
pub(crate) fn hides_own_windows(app: &AppHandle) -> bool {
    #[cfg(target_os = "linux")]
    if vs_platform::capture::kde::enabled() {
        return app
            .try_state::<OverlayState>()
            .is_some_and(|state| state.layer.is_some());
    }
    let _ = app;
    false
}

/// Starts a capture session (hotkey, tray, CLI, settings window).
pub(crate) fn start_capture(app: &AppHandle, hide_own_windows: bool) {
    let Some(state) = app.try_state::<OverlayState>() else {
        return;
    };
    #[cfg(target_os = "linux")]
    if let Some(layer) = &state.layer {
        layer.toggle(hide_own_windows);
        return;
    }
    let _ = hide_own_windows;
    {
        let Ok(mut inner) = state.inner.lock() else {
            return;
        };
        if inner.active {
            drop(inner);
            hide_all_and_clear(app, &state);
            return;
        }
        if inner.capturing {
            return;
        }
        inner.capturing = true;
    }

    let app = app.clone();
    std::thread::spawn(move || {
        let wayland = app.state::<crate::AppState>().session.is_wayland();
        let cursor = (!wayland)
            .then(|| app.cursor_position().ok())
            .flatten()
            .map(|p| PhysicalPoint {
                x: p.x.round() as i32,
                y: p.y.round() as i32,
            });

        let captured = vs_platform::default_capturer().capture_all();
        let Some(state) = app.try_state::<OverlayState>() else {
            return;
        };

        let frames = match captured {
            Ok(frames) if !frames.is_empty() => frames,
            failure => {
                if let Ok(mut inner) = state.inner.lock() {
                    inner.capturing = false;
                }
                let message = match failure {
                    Err(e) => tr!(
                        "Could not capture the screen: {e}",
                        "Не удалось захватить экран: {e}"
                    ),
                    Ok(_) => tr!(
                        "No monitor found to capture",
                        "Не найден ни один монитор для захвата"
                    ),
                };
                crate::drawer::show_error(&app, &message);
                return;
            }
        };

        let layout = DisplayLayout {
            monitors: frames.iter().map(|f| f.monitor.clone()).collect(),
        };
        reconcile_layout(&app, &layout);

        // Pre-encode BMPs outside the inner mutex so lock hold time stays sub-millisecond.
        // One thread per monitor so the frozen bitmaps arrive together.
        let bmps: Vec<Vec<u8>> = std::thread::scope(|s| {
            let jobs: Vec<_> = frames
                .iter()
                .map(|frame| s.spawn(|| encode_bmp(&frame.image)))
                .collect();
            jobs.into_iter()
                .zip(&frames)
                .map(|(job, frame)| job.join().unwrap_or_else(|_| encode_bmp(&frame.image)))
                .collect()
        });
        let prepared: PreparedFrames = frames
            .into_iter()
            .zip(bmps)
            .map(|(frame, bmp)| (monitor_key(&frame.monitor.id.0), bmp, frame))
            .collect();

        if let Some(epoch) = arm_windows(&app, &layout, cursor, prepared) {
            let watchdog_app = app.clone();
            std::thread::spawn(move || {
                std::thread::sleep(ARM_WATCHDOG_TIMEOUT);
                let Some(state) = watchdog_app.try_state::<OverlayState>() else {
                    return;
                };
                let timed_out = state
                    .inner
                    .lock()
                    .is_ok_and(|inner| inner.watchdog_timed_out(epoch));
                if timed_out {
                    eprintln!(
                        "lassofind: overlay arm timed out for epoch {epoch}, resetting state"
                    );
                    hide_all_and_clear(&watchdog_app, &state);
                }
            });
        }
    });
}

#[tauri::command]
pub(crate) fn overlay_mounted(app: AppHandle, label: String) -> Option<OverlayArm> {
    let state = app.try_state::<OverlayState>()?;
    let mut inner = state.inner.lock().ok()?;
    inner.register_mounted(&label)
}

#[tauri::command]
pub(crate) fn overlay_ready(app: AppHandle, epoch: u64, label: String) {
    let Some(state) = app.try_state::<OverlayState>() else {
        return;
    };
    let outcome = {
        let Ok(mut inner) = state.inner.lock() else {
            return;
        };
        inner.mark_ready(epoch, &label)
    };
    if outcome == ReadyOutcome::Stale {
        return;
    }
    if let Some(window) = app.get_webview_window(&label) {
        let _ = window.show();
    }
    if let ReadyOutcome::ShowAndFocus(target_label) = outcome
        && let Some(target_win) = app.get_webview_window(&target_label)
    {
        focus_overlay(&target_win);
    }
}

fn focus_overlay(window: &WebviewWindow) {
    let _ = window.set_focus();
    // On Windows the host window can have focus while WebView2 gets no
    // keyboard input until the first click, especially after hiding it.
    #[cfg(windows)]
    let _ = window.as_ref().set_focus();
    #[cfg(target_os = "linux")]
    let _ = window.with_webview(|webview| {
        use gtk::prelude::WidgetExt;
        webview.inner().grab_focus();
    });
}

#[tauri::command]
pub(crate) fn overlay_active_selection(app: AppHandle, window: WebviewWindow, epoch: u64) {
    let source_label = window.label();
    let Some(state) = app.try_state::<OverlayState>() else {
        return;
    };
    let others: Vec<String> = {
        let Ok(mut inner) = state.inner.lock() else {
            return;
        };
        if !inner.active || inner.epoch != epoch || !inner.armed_labels.contains(source_label) {
            return;
        }
        // A slower output may still report ready after the first click.
        inner.focus_label = Some(source_label.to_owned());
        inner
            .armed_labels
            .iter()
            .filter(|label| label.as_str() != source_label)
            .cloned()
            .collect()
    };
    focus_overlay(&window);
    for label in others {
        let _ = app.emit_to(&label, "overlay:clear-selection", ());
    }
}

#[tauri::command]
pub(crate) fn overlay_submit(app: AppHandle, submit: OverlaySubmit) -> Result<(), String> {
    let Some(state) = app.try_state::<OverlayState>() else {
        return Err("overlay is not initialised".into());
    };
    let (cropped, monitor, labels) = {
        let Ok(mut inner) = state.inner.lock() else {
            return Err("overlay lock poisoned".into());
        };
        if !inner.active || inner.epoch != submit.epoch {
            return Ok(());
        }
        let Some(frame) = inner.raw_frames.get(&submit.monitor_id) else {
            let labels = inner.reset_session();
            drop(inner);
            clear_and_hide_labels(&app, &state, labels);
            return Err(tr!(
                "The captured frame is already gone",
                "Кадр монитора уже освобождён"
            ));
        };

        let cropped =
            crop_selection(&frame.image, &submit.selection, LASSO_FILL_OPAQUE).map_err(|e| {
                tr!(
                    "The selected area is too small: {e}",
                    "Выделенная область слишком мала: {e}"
                )
            })?;
        let monitor = frame.monitor.clone();
        let labels = inner.reset_session();
        (cropped, monitor, labels)
    };

    state.frames.clear();
    crate::hotkey::disarm_escape(&app);
    for label in labels {
        let _ = app.emit_to(&label, "overlay:disarm", ());
        if let Some(w) = app.get_webview_window(&label) {
            let _ = w.hide();
        }
    }

    crate::drawer::capture_submitted(&app);
    let captured = crate::actions::Captured {
        id: submit.epoch,
        image: Arc::new(cropped),
        monitor,
    };
    crate::actions::dispatch(&app, submit.action, captured);
    Ok(())
}

#[tauri::command]
pub(crate) fn overlay_cancel(app: AppHandle, epoch: u64) {
    if let Some(state) = app.try_state::<OverlayState>()
        && let Ok(mut inner) = state.inner.lock()
        && let Some(labels) = inner.cancel_if_active(epoch)
    {
        drop(inner);
        clear_and_hide_labels(&app, &state, labels);
    }
}

#[cfg(test)]
mod tests {
    use image::Rgba;
    use vs_core::engines::EngineId;

    use super::*;

    fn mon(id: &str, x: i32, y: i32, w: u32, h: u32, scale: f64) -> MonitorInfo {
        MonitorInfo {
            id: MonitorId(id.into()),
            name: id.into(),
            bounds: PhysicalRect::new(x, y, w, h),
            scale_factor: scale,
            is_primary: x == 0 && y == 0,
        }
    }

    #[test]
    fn monitor_keys_and_labels_match_ui_capability() {
        assert_eq!(monitor_key(r"\\.\DISPLAY1"), "DISPLAY1");
        assert_eq!(monitor_key("HDMI-A-1"), "HDMI-A-1");
        assert_eq!(monitor_key(""), "monitor");

        let mut plan = PoolPlan::default();
        let layout = DisplayLayout {
            monitors: vec![mon(r"\\.\DISPLAY1", 0, 0, 1920, 1080, 1.0)],
        };
        let ops = plan.plan(&layout);
        assert_eq!(ops.len(), 1);
        assert!(matches!(&ops[0], PoolOp::Create { label, .. } if label.starts_with("overlay-")));
    }

    #[test]
    fn pool_plan_handles_hotplug_scale_and_empty_layouts() {
        let mut plan = PoolPlan::default();
        let two = DisplayLayout {
            monitors: vec![
                mon(r"\\.\DISPLAY2", 0, 0, 2560, 1440, 1.0),
                mon(r"\\.\DISPLAY1", 2560, 0, 2560, 1440, 1.0),
            ],
        };
        assert_eq!(plan.plan(&two).len(), 2);
        assert!(plan.plan(&two).is_empty());
        assert!(plan.plan(&DisplayLayout::default()).is_empty());

        let scaled = DisplayLayout {
            monitors: vec![
                mon(r"\\.\DISPLAY2", 0, 0, 2560, 1440, 1.0),
                mon(r"\\.\DISPLAY1", 2560, 0, 2560, 1440, 1.5),
            ],
        };
        let ops = plan.plan(&scaled);
        assert!(matches!(&ops[..], [PoolOp::Move { monitor, .. }] if monitor.scale_factor == 1.5));

        let one = DisplayLayout {
            monitors: vec![mon(r"\\.\DISPLAY2", 0, 0, 2560, 1440, 1.0)],
        };
        let ops = plan.plan(&one);
        assert!(matches!(&ops[..], [PoolOp::Destroy { .. }]));
    }

    #[test]
    fn bmp_encoding_swaps_rb_and_writes_top_down_header() {
        let mut img = RgbaImage::new(2, 2);
        img.put_pixel(0, 0, Rgba([10, 20, 30, 255]));
        let bmp = encode_bmp(&img);
        assert_eq!(bmp.len(), BMP_HEADER_LEN + 16);
        assert_eq!(&bmp[0..2], b"BM");
        assert_eq!(i32::from_le_bytes(bmp[22..26].try_into().unwrap()), -2);
        assert_eq!(&bmp[BMP_HEADER_LEN..BMP_HEADER_LEN + 4], &[30, 20, 10, 255]);
    }

    #[test]
    fn only_overlay_webviews_may_read_frames() {
        assert!(may_read_frames("overlay-DISPLAY1-1"));
        for label in [
            "main",
            "drawer-ui",
            "drawer-tab-yandex",
            "tab-overlay-1",
            "",
        ] {
            assert!(!may_read_frames(label), "{label}");
        }
    }

    #[test]
    fn frame_store_serves_each_epoch_once() {
        let store = FrameStore::default();
        store.put("DISPLAY1", 7, vec![1, 2, 3]);

        let req = Request::builder()
            .uri("http://vsframe.localhost/DISPLAY1/7")
            .body(Vec::new())
            .unwrap();
        let first = store.respond(&req);
        assert_eq!(first.status(), StatusCode::OK);
        assert_eq!(first.body(), &[1, 2, 3]);

        let second = store.respond(&req);
        assert_eq!(second.status(), StatusCode::NOT_FOUND);
    }

    #[test]
    fn action_buttons_respect_order_and_disabled_engines() {
        let reg = EngineRegistry::bundled().unwrap();
        let settings = Settings {
            engine_order: vec![EngineId("bing".into()), EngineId("yandex".into())],
            disabled_engines: vec![
                EngineId("google_lens".into()),
                EngineId("saucenao".into()),
                EngineId("tineye".into()),
            ],
            ..Default::default()
        };
        let buttons = build_action_buttons(&settings, &reg);
        assert_eq!(buttons.len(), 5);
        assert_eq!(buttons[0].label, "Bing");
        assert_eq!(buttons[0].shortcut.as_deref(), Some("1"));
        assert_eq!(buttons[1].label, "Yandex");
        assert_eq!(buttons[1].shortcut.as_deref(), Some("2"));
        assert_eq!(buttons[2].action, ActionKind::CopyImage);
        assert_eq!(buttons[2].shortcut.as_deref(), Some("C"));
        assert_eq!(buttons[3].action, ActionKind::Ocr);
        assert_eq!(buttons[4].action, ActionKind::Translate);
    }

    #[test]
    fn mounted_handshake_delivers_pending_arm_and_ignores_stale_epoch() {
        let mut inner = OverlayInner {
            epoch: 3,
            active: true,
            ..Default::default()
        };
        let m = mon(r"\\.\DISPLAY1", 0, 0, 1920, 1080, 1.0);
        inner.pending_arms.insert(
            "overlay-DISPLAY1-1".into(),
            OverlayArm {
                epoch: 3,
                monitor: m.clone(),
                frame_url: "http://vsframe.localhost/DISPLAY1/3".into(),
                actions: Vec::new(),
            },
        );
        inner.pending_arms.insert(
            "overlay-DISPLAY2-2".into(),
            OverlayArm {
                epoch: 2,
                monitor: m,
                frame_url: "http://vsframe.localhost/DISPLAY2/2".into(),
                actions: Vec::new(),
            },
        );

        let arm = inner.register_mounted("overlay-DISPLAY1-1");
        assert_eq!(arm.map(|a| a.epoch), Some(3));
        assert!(inner.mounted.contains("overlay-DISPLAY1-1"));
        // Stale epoch is dropped, not delivered.
        assert!(inner.register_mounted("overlay-DISPLAY2-2").is_none());
    }

    #[test]
    fn focus_label_prefers_cursor_monitor_and_prevents_focus_steal() {
        let mut plan = PoolPlan::default();
        let layout = DisplayLayout {
            monitors: vec![
                mon(r"\\.\DISPLAY1", 0, 0, 1920, 1080, 1.0),
                mon(r"\\.\DISPLAY2", 1920, 0, 2560, 1440, 1.0),
            ],
        };
        plan.plan(&layout);
        let focus = resolve_focus_label(
            &plan.entries,
            &layout,
            Some(PhysicalPoint { x: 2200, y: 500 }),
        );
        let display2_label = plan.entries[&MonitorId(r"\\.\DISPLAY2".into())]
            .label
            .clone();
        let display1_label = plan.entries[&MonitorId(r"\\.\DISPLAY1".into())]
            .label
            .clone();
        assert_eq!(focus.as_deref(), Some(display2_label.as_str()));

        let mut inner = OverlayInner {
            epoch: 1,
            active: true,
            armed_labels: HashSet::from([display1_label.clone(), display2_label.clone()]),
            focus_label: focus,
            ..Default::default()
        };
        // Non-focused monitor becomes ready first: must NOT steal focus.
        assert_eq!(inner.mark_ready(1, &display1_label), ReadyOutcome::Show);
        // Target monitor becomes ready: focuses it.
        assert_eq!(
            inner.mark_ready(1, &display2_label),
            ReadyOutcome::ShowAndFocus(display2_label)
        );
    }

    #[test]
    fn late_ready_of_a_cancelled_capture_is_ignored() {
        let mut inner = OverlayInner {
            epoch: 1,
            active: true,
            ..Default::default()
        };
        assert!(inner.cancel_if_active(1).is_some());
        assert_eq!(inner.mark_ready(1, "a"), ReadyOutcome::Stale);

        inner.epoch = 2;
        inner.active = true;
        assert_eq!(inner.mark_ready(1, "a"), ReadyOutcome::Stale);
        assert!(inner.shown.is_empty());
        assert_eq!(inner.mark_ready(2, "a"), ReadyOutcome::Show);
    }

    #[test]
    fn watchdog_detects_stuck_unshown_epoch() {
        let mut inner = OverlayInner {
            epoch: 4,
            active: true,
            ..Default::default()
        };
        assert!(inner.watchdog_timed_out(4));
        assert!(!inner.watchdog_timed_out(3));
        inner.shown.insert("overlay-DISPLAY1-1".into());
        assert!(!inner.watchdog_timed_out(4));
    }

    #[test]
    fn cancelling_from_one_monitor_preserves_all_mounted_windows() {
        let layout = DisplayLayout {
            monitors: vec![
                mon("A", 0, 0, 2560, 1440, 1.0),
                mon("B", 2560, 0, 1920, 1080, 1.5),
            ],
        };
        let mut inner = OverlayInner::default();
        inner.pool.plan(&layout);
        let labels: HashSet<_> = inner
            .pool
            .entries
            .values()
            .map(|e| e.label.clone())
            .collect();
        inner.mounted = labels.clone();
        inner.shown = labels.clone();
        inner.armed_labels = labels.clone();
        inner.active = true;
        let hidden = inner.cancel_if_active(0).expect("active capture");
        assert_eq!(hidden.into_iter().collect::<HashSet<_>>(), labels);
        assert!(!inner.active);
        assert!(inner.shown.is_empty());
        assert!(inner.pool.plan(&layout).is_empty());
        assert_eq!(inner.mounted, labels);
    }

    #[test]
    fn cancel_if_active_is_atomic_and_respects_epoch() {
        let mut plan = PoolPlan::default();
        plan.plan(&DisplayLayout {
            monitors: vec![mon(r"\\.\DISPLAY1", 0, 0, 1920, 1080, 1.0)],
        });
        let mut inner = OverlayInner {
            epoch: 5,
            active: true,
            pool: plan,
            ..Default::default()
        };

        // Stale epoch is ignored without clearing active state.
        assert!(inner.cancel_if_active(4).is_none());
        assert!(inner.active);

        // Matching epoch claims cancellation once; subsequent cancel sees inactive.
        let labels = inner.cancel_if_active(5).unwrap();
        assert_eq!(labels.len(), 1);
        assert!(!inner.active);
        assert!(inner.cancel_if_active(0).is_none());

        // Epoch 0 cancels any active epoch.
        inner.epoch = 6;
        inner.active = true;
        assert!(inner.cancel_if_active(0).is_some());
        assert!(!inner.active);
    }
}
