//! Overlay windows: one pre-created, hidden, transparent window per monitor
//! (spike S1). On a capture: re-read the layout, reconcile the pool, capture
//! all monitors in memory, arm each window (`overlay:arm`), show a window
//! only after its page called `overlay_ready`.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};

use image::RgbaImage;
use tauri::http::{Request, Response, StatusCode, header};
use tauri::window::Color;
use tauri::{
    AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize, UriSchemeContext,
    UriSchemeResponder, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
};
use vs_core::actions::{ActionButton, ActionKind, OverlayArm, OverlaySubmit};
use vs_core::engines::EngineRegistry;
use vs_core::geometry::{DisplayLayout, MonitorId, MonitorInfo, PhysicalRect};
use vs_core::image_prep::{LASSO_FILL_OPAQUE, crop_selection};
use vs_core::platform::MonitorFrame;
use vs_core::settings::Settings;

/// Custom scheme serving frames from memory (`vsframe://localhost/<key>/<epoch>`
/// or `http://vsframe.localhost/<key>/<epoch>` on Windows).
pub(crate) const FRAME_SCHEME: &str = "vsframe";

const BMP_HEADER_LEN: usize = 14 + 40;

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
                .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
                .body(body),
            None => Response::builder()
                .status(StatusCode::NOT_FOUND)
                .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
                .body(Vec::new()),
        };
        builder.unwrap_or_else(|_| Response::new(Vec::new()))
    }
}

#[derive(Default)]
struct OverlayInner {
    epoch: u64,
    active: bool,
    capturing: bool,
    pool: PoolPlan,
    raw_frames: HashMap<MonitorId, MonitorFrame>,
}

struct OverlayState {
    inner: Mutex<OverlayInner>,
    frames: Arc<FrameStore>,
}

impl Default for OverlayState {
    fn default() -> Self {
        Self {
            inner: Mutex::new(OverlayInner::default()),
            frames: Arc::new(FrameStore::default()),
        }
    }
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
        label: "OCR".into(),
        action: ActionKind::Ocr,
        shortcut: Some("T".into()),
    });
    buttons.push(ActionButton {
        label: "Перевести".into(),
        action: ActionKind::Translate,
        shortcut: Some("R".into()),
    });
    buttons
}

pub(crate) fn init(app: &tauri::App) -> tauri::Result<()> {
    app.manage(OverlayState::default());
    let handle = app.handle().clone();
    // Pre-warm hidden overlay windows once the event loop is running so
    // PerMonitorV2 DPI awareness is active and the first capture has no delay.
    tauri::async_runtime::spawn(async move {
        reconcile(&handle);
    });
    Ok(())
}

pub(crate) fn frame_protocol(
    ctx: UriSchemeContext<'_, tauri::Wry>,
    request: Request<Vec<u8>>,
    responder: UriSchemeResponder,
) {
    let response = if let Some(state) = ctx.app_handle().try_state::<OverlayState>() {
        state.frames.respond(&request)
    } else {
        Response::builder()
            .status(StatusCode::NOT_FOUND)
            .body(Vec::new())
            .unwrap_or_else(|_| Response::new(Vec::new()))
    };
    responder.respond(response);
}

fn place(window: &WebviewWindow, rect: &PhysicalRect) {
    let _ = window.set_position(PhysicalPosition::new(rect.x, rect.y));
    let _ = window.set_size(PhysicalSize::new(rect.width, rect.height));
}

fn rect_matches(window: &WebviewWindow, rect: &PhysicalRect) -> bool {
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
    let w = WebviewWindowBuilder::new(app, label, WebviewUrl::App("overlay.html".into()))
        .title("Visual Search Overlay")
        .decorations(false)
        .resizable(false)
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
    place(&w, bounds);
    Ok(w)
}

fn apply_ops(app: &AppHandle, pool: &mut PoolPlan, ops: Vec<PoolOp>) {
    for op in ops {
        match op {
            PoolOp::Destroy { label, .. } => {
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
                    eprintln!("visual-search: create overlay {label}: {e}");
                    pool.forget(&monitor.id);
                }
            }
        }
    }
}

fn hide_all_and_clear(app: &AppHandle, state: &OverlayState) {
    let labels: Vec<String> = if let Ok(mut inner) = state.inner.lock() {
        inner.active = false;
        inner.raw_frames.clear();
        inner
            .pool
            .entries
            .values()
            .map(|e| e.label.clone())
            .collect()
    } else {
        Vec::new()
    };
    state.frames.clear();
    for label in labels {
        let _ = app.emit_to(&label, "overlay:disarm", ());
        if let Some(w) = app.get_webview_window(&label) {
            let _ = w.hide();
        }
    }
}

fn reconcile_layout(app: &AppHandle, layout: &DisplayLayout) {
    let Some(state) = app.try_state::<OverlayState>() else {
        return;
    };
    let mut labels_to_hide = Vec::new();
    let ops = {
        let Ok(mut inner) = state.inner.lock() else {
            return;
        };
        let ops = inner.pool.plan(layout);
        if inner.active && !ops.is_empty() {
            inner.active = false;
            inner.raw_frames.clear();
            labels_to_hide = inner
                .pool
                .entries
                .values()
                .map(|e| e.label.clone())
                .collect();
        }
        ops
    };
    if !labels_to_hide.is_empty() {
        state.frames.clear();
        for label in labels_to_hide {
            let _ = app.emit_to(&label, "overlay:disarm", ());
            if let Some(w) = app.get_webview_window(&label) {
                let _ = w.hide();
            }
        }
    }
    if ops.is_empty() {
        return;
    }

    let mut plan_copy = if let Ok(inner) = state.inner.lock() {
        inner.pool.clone()
    } else {
        return;
    };
    apply_ops(app, &mut plan_copy, ops);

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
        plan_copy.forget(&id);
        if let Some(w) = app.get_webview_window(&label) {
            let _ = w.destroy();
        }
    }
    let fix_ops = plan_copy.plan(layout);
    if !fix_ops.is_empty() {
        apply_ops(app, &mut plan_copy, fix_ops);
    }

    if let Ok(mut inner) = state.inner.lock() {
        inner.pool = plan_copy;
    }
}

/// Brings the window pool in line with the current display layout.
pub(crate) fn reconcile(app: &AppHandle) {
    let Ok(layout) = vs_platform::default_capturer().layout() else {
        return;
    };
    reconcile_layout(app, &layout);
}

/// Starts a capture session (hotkey, tray, CLI).
pub(crate) fn start_capture(app: &AppHandle) {
    let Some(state) = app.try_state::<OverlayState>() else {
        return;
    };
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
        let capturer = vs_platform::default_capturer();
        let captured = capturer.capture_all();
        let Some(state) = app.try_state::<OverlayState>() else {
            return;
        };

        let frames = match captured {
            Ok(frames) if !frames.is_empty() => frames,
            Ok(_) => {
                if let Ok(mut inner) = state.inner.lock() {
                    inner.capturing = false;
                }
                crate::drawer::show_error(&app, "Не найден ни один монитор для захвата", None);
                return;
            }
            Err(e) => {
                if let Ok(mut inner) = state.inner.lock() {
                    inner.capturing = false;
                }
                crate::drawer::show_error(&app, &format!("Не удалось захватить экран: {e}"), None);
                return;
            }
        };

        let layout = DisplayLayout {
            monitors: frames.iter().map(|f| f.monitor.clone()).collect(),
        };
        reconcile_layout(&app, &layout);

        let settings = crate::settings_store::current(&app);
        let actions = build_action_buttons(&settings, &app.state::<crate::AppState>().registry);

        let mut arms: Vec<(String, OverlayArm)> = Vec::new();
        {
            let Ok(mut inner) = state.inner.lock() else {
                return;
            };
            inner.capturing = false;
            inner.epoch += 1;
            let epoch = inner.epoch;
            inner.active = true;
            inner.raw_frames.clear();
            state.frames.clear();

            for frame in frames {
                let key = monitor_key(&frame.monitor.id.0);
                let bmp = encode_bmp(&frame.image);
                state.frames.put(&key, epoch, bmp);
                if let Some(entry) = inner.pool.entries.get(&frame.monitor.id) {
                    arms.push((
                        entry.label.clone(),
                        OverlayArm {
                            epoch,
                            monitor: frame.monitor.clone(),
                            frame_url: frame_url(&key, epoch),
                            actions: actions.clone(),
                        },
                    ));
                }
                inner.raw_frames.insert(frame.monitor.id.clone(), frame);
            }
        }

        for (label, arm) in arms {
            let _ = app.emit_to(&label, "overlay:arm", &arm);
        }
    });
}

#[tauri::command]
pub(crate) fn overlay_ready(app: AppHandle, epoch: u64, label: String) {
    let Some(state) = app.try_state::<OverlayState>() else {
        return;
    };
    let is_primary = {
        let Ok(inner) = state.inner.lock() else {
            return;
        };
        if !inner.active || inner.epoch != epoch {
            return;
        }
        inner
            .pool
            .entries
            .values()
            .find(|e| e.label == label)
            .is_some_and(|e| e.monitor.is_primary)
    };
    if let Some(window) = app.get_webview_window(&label) {
        let _ = window.show();
        if is_primary {
            let _ = window.set_focus();
        }
    }
}

#[tauri::command]
pub(crate) fn overlay_submit(app: AppHandle, submit: OverlaySubmit) -> Result<(), String> {
    let Some(state) = app.try_state::<OverlayState>() else {
        return Err("overlay is not initialised".into());
    };
    let (frame, labels) = {
        let Ok(mut inner) = state.inner.lock() else {
            return Err("overlay lock poisoned".into());
        };
        if !inner.active || inner.epoch != submit.epoch {
            return Ok(());
        }
        inner.active = false;
        let frame = inner.raw_frames.remove(&submit.monitor_id);
        inner.raw_frames.clear();
        let labels: Vec<String> = inner
            .pool
            .entries
            .values()
            .map(|e| e.label.clone())
            .collect();
        (frame, labels)
    };

    state.frames.clear();
    for label in labels {
        let _ = app.emit_to(&label, "overlay:disarm", ());
        if let Some(w) = app.get_webview_window(&label) {
            let _ = w.hide();
        }
    }

    let Some(frame) = frame else {
        return Err("Кадр монитора уже освобождён".into());
    };
    let cropped = crop_selection(&frame.image, &submit.selection, LASSO_FILL_OPAQUE)
        .map_err(|e| format!("Выделенная область слишком мала: {e}"))?;

    crate::actions::dispatch(
        &app,
        submit.action,
        crate::actions::Captured {
            image: cropped,
            monitor: frame.monitor,
        },
    );
    Ok(())
}

#[tauri::command]
pub(crate) fn overlay_cancel(app: AppHandle, epoch: u64) {
    let Some(state) = app.try_state::<OverlayState>() else {
        return;
    };
    let should_hide = state
        .inner
        .lock()
        .is_ok_and(|inner| inner.active && (epoch == 0 || inner.epoch == epoch));
    if should_hide {
        hide_all_and_clear(&app, &state);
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
        assert_eq!(buttons.len(), 4);
        assert_eq!(buttons[0].label, "Bing");
        assert_eq!(buttons[0].shortcut.as_deref(), Some("1"));
        assert_eq!(buttons[1].label, "Яндекс");
        assert_eq!(buttons[1].shortcut.as_deref(), Some("2"));
        assert_eq!(buttons[2].action, ActionKind::Ocr);
        assert_eq!(buttons[3].action, ActionKind::Translate);
    }
}
