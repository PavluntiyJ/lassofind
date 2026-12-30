//! Results drawer (spike S3): undecorated window docked to the right edge of
//! the work area, a UI child webview (tab bar, toolbar, InfoBar, engine picker,
//! text tab) and one lazily created child webview per engine tab; shared
//! persistent profile; `on_new_window` always handled; block detection by URL
//! markers and document title probes; last-crop RAM cache for one-click engine
//! switching; persisted user-resized width.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, mpsc};
use std::time::{Duration, Instant};

use crate::i18n::tr;
use tauri::webview::{NewWindowResponse, PageLoadEvent, WebviewBuilder};
use tauri::window::WindowBuilder;
use tauri::{
    AppHandle, Emitter, LogicalPosition, LogicalSize, Manager, PhysicalPosition, PhysicalSize,
    Position, Rect, Size, Url, Webview, WebviewUrl, Window, WindowEvent,
};
use tauri_plugin_opener::OpenerExt;
use vs_core::actions::{ActionKind, DrawerState, DrawerTab, TabContent, TabStatus};
use vs_core::engines::{BlockKind, EngineId, EngineSpec, host_matches};
use vs_core::geometry::{MonitorId, MonitorInfo};
use vs_core::platform::LanguageTag;
use vs_core::settings::{Settings, WebviewProfile};
use vs_search::plan::SearchStep;

use crate::actions::Captured;

const DRAWER_WINDOW: &str = "drawer";
pub(crate) const DRAWER_UI_WEBVIEW: &str = "drawer-ui";
const DEFAULT_CHROME_HEIGHT: f64 = 84.0;
const MIN_CHROME_HEIGHT: f64 = 38.0;
const TEXT_TAB_ID: &str = "ocr";
const ERROR_TAB_ID: &str = "error";
const RESIZE_SAVE_DEBOUNCE: Duration = Duration::from_millis(400);
const MIN_DRAWER_ZOOM: f64 = 0.5;
const MAX_DRAWER_ZOOM: f64 = 1.5;
const DEFAULT_DRAWER_ZOOM: f64 = 1.0;
/// Below this the text is unreadable, so a very narrow drawer scrolls instead.
const MIN_FIT_ZOOM: f64 = 0.6;

pub(crate) fn clamp_drawer_zoom(zoom: f64) -> f64 {
    if !zoom.is_finite() {
        return DEFAULT_DRAWER_ZOOM;
    }
    let clamped = zoom.clamp(MIN_DRAWER_ZOOM, MAX_DRAWER_ZOOM);
    (clamped * 20.0).round() / 20.0
}

/// Scale that makes a page needing `min_layout_width` CSS px fit `width`.
pub(crate) fn fit_zoom(width: f64, min_layout_width: Option<u32>) -> f64 {
    match min_layout_width {
        Some(min) if min > 0 && width.is_finite() => {
            (width / f64::from(min)).clamp(MIN_FIT_ZOOM, 1.0)
        }
        _ => 1.0,
    }
}

/// Zoom bookkeeping of one engine webview.
#[derive(Debug, Clone, Copy)]
struct EngineZoom {
    min_layout_width: Option<u32>,
    applied: f64,
}

#[derive(Debug, Clone, Default)]
struct TabMeta {
    url: Option<String>,
    homepage: Option<String>,
    pending_inject: Option<PendingInject>,
    /// A page load began after `pending_inject` was set. Until then a
    /// "finished" event belongs to the page being replaced.
    load_started: bool,
}

/// Script that puts the image into the engine's own page.
#[derive(Debug, Clone, PartialEq, Eq)]
struct PendingInject {
    hosts: Vec<String>,
    script: String,
}

/// Checked before the image is handed to the page at all; the script repeats it.
fn is_own_page(url: &str, hosts: &[String]) -> bool {
    Url::parse(url).is_ok_and(|u| {
        u.scheme() == "https" && u.host_str().is_some_and(|host| host_matches(host, hosts))
    })
}

/// The app's own one-shot handoff page, useless once it has been opened.
fn is_handoff_page(url: &str) -> bool {
    Url::parse(url).is_ok_and(|u| u.host_str() == Some("127.0.0.1"))
}

/// Pure drawer tab state machine, independent of Tauri so it is unit-testable.
#[derive(Debug, Default)]
pub(crate) struct DrawerModel {
    state: DrawerState,
    meta: HashMap<String, TabMeta>,
    /// The panel was hidden to start a capture from it, and comes back if that
    /// capture is cancelled.
    hidden_for_capture: bool,
}

impl DrawerModel {
    pub fn snapshot(&self) -> DrawerState {
        self.state.clone()
    }

    pub fn hide_for_capture(&mut self) {
        self.hidden_for_capture = true;
    }

    /// Whether the panel was hidden for a capture. True only once per hiding.
    pub fn take_hidden_for_capture(&mut self) -> bool {
        std::mem::take(&mut self.hidden_for_capture)
    }

    pub fn active_id(&self) -> Option<&str> {
        self.state.active.as_deref()
    }

    pub fn active_shows_engine_webview(&self) -> bool {
        let Some(active) = self.state.active.as_deref() else {
            return false;
        };
        self.state
            .tabs
            .iter()
            .find(|t| t.id == active)
            .is_some_and(|t| {
                matches!(t.content, TabContent::Engine { .. })
                    && !matches!(t.status, TabStatus::Error { .. })
            })
    }

    pub fn engine_ids(&self) -> Vec<String> {
        self.state
            .tabs
            .iter()
            .filter_map(|t| match t.content {
                TabContent::Engine { .. } => Some(t.id.clone()),
                TabContent::Text { .. } => None,
            })
            .collect()
    }

    pub fn set_last_capture_id(&mut self, value: Option<u64>) {
        self.state.last_capture_id = value;
    }

    fn capture_id(&self, id: &str) -> Option<u64> {
        self.state.tabs.iter().find(|t| t.id == id)?.capture_id
    }

    /// The tab already belongs to a newer capture than `capture_id`.
    fn is_superseded(&self, id: &str, capture_id: u64) -> bool {
        self.capture_id(id).is_some_and(|shown| shown > capture_id)
    }

    /// Shows progress before a slow upload. An existing tab keeps the capture
    /// id of the page it still displays. `false` when superseded.
    pub fn begin_engine_tab(
        &mut self,
        engine_id: &EngineId,
        title: &str,
        homepage: &str,
        capture_id: u64,
    ) -> bool {
        let id = engine_id.as_str();
        if self.is_superseded(id, capture_id) {
            return false;
        }
        if let Some(tab) = self.state.tabs.iter_mut().find(|t| t.id == id)
            && tab.url.is_some()
        {
            tab.status = TabStatus::Loading;
            self.state.active = Some(id.to_owned());
            return true;
        }
        self.open_engine_tab(engine_id, title, homepage, None, None, capture_id)
            .is_some()
    }

    /// The upload failed: a tab that never got a page goes away, an older
    /// page becomes usable again.
    pub fn fail_engine_tab(&mut self, id: &str, capture_id: u64) {
        let Some(tab) = self.state.tabs.iter_mut().find(|t| t.id == id) else {
            return;
        };
        if tab.url.is_none() {
            if tab.capture_id == Some(capture_id) {
                self.close_tab(id);
            }
        } else if matches!(tab.status, TabStatus::Loading) {
            tab.status = TabStatus::Ready;
        }
    }

    /// Returns the tab id, or `None` when the tab already belongs to a newer
    /// capture (a slow result must not replace a fresh one).
    fn open_engine_tab(
        &mut self,
        engine_id: &EngineId,
        title: &str,
        homepage: &str,
        url: Option<&str>,
        pending_inject: Option<PendingInject>,
        capture_id: u64,
    ) -> Option<String> {
        let id = engine_id.0.clone();
        if self.is_superseded(&id, capture_id) {
            return None;
        }
        let tab_url = url.map(str::to_owned);
        if let Some(tab) = self.state.tabs.iter_mut().find(|t| t.id == id) {
            tab.title = title.to_owned();
            tab.status = TabStatus::Loading;
            tab.url = tab_url.clone();
            tab.capture_id = Some(capture_id);
        } else {
            self.state.tabs.push(DrawerTab {
                id: id.clone(),
                title: title.to_owned(),
                content: TabContent::Engine {
                    engine_id: engine_id.clone(),
                },
                status: TabStatus::Loading,
                url: tab_url.clone(),
                capture_id: Some(capture_id),
            });
        }
        self.meta.insert(
            id.clone(),
            TabMeta {
                url: tab_url,
                homepage: Some(homepage.to_owned()),
                pending_inject,
                load_started: false,
            },
        );
        self.state.active = Some(id.clone());
        Some(id)
    }

    pub fn open_text_tab(
        &mut self,
        text: String,
        engine: String,
        languages: Vec<LanguageTag>,
        auto_copied: bool,
        missing_languages: Vec<LanguageTag>,
        capture_id: u64,
    ) -> bool {
        if self.is_superseded(TEXT_TAB_ID, capture_id) {
            return false;
        }
        self.upsert_text_tab(
            TEXT_TAB_ID,
            &tr!("Text (OCR)", "Текст (OCR)"),
            TabContent::Text {
                text,
                engine,
                languages,
                auto_copied,
                missing_languages,
            },
            TabStatus::Ready,
            Some(capture_id),
        );
        true
    }

    pub fn open_error_tab(&mut self, message: String, capture_id: Option<u64>) {
        self.upsert_text_tab(
            ERROR_TAB_ID,
            &tr!("Error", "Ошибка"),
            TabContent::Text {
                text: message.clone(),
                engine: "Lassofind".into(),
                languages: Vec::new(),
                auto_copied: false,
                missing_languages: Vec::new(),
            },
            TabStatus::Error { message },
            capture_id,
        );
    }

    fn upsert_text_tab(
        &mut self,
        id: &str,
        title: &str,
        content: TabContent,
        status: TabStatus,
        capture_id: Option<u64>,
    ) {
        if let Some(tab) = self.state.tabs.iter_mut().find(|t| t.id == id) {
            tab.title = title.to_owned();
            tab.content = content;
            tab.status = status;
            tab.url = None;
            tab.capture_id = capture_id;
        } else {
            self.state.tabs.push(DrawerTab {
                id: id.to_owned(),
                title: title.to_owned(),
                content,
                status,
                url: None,
                capture_id,
            });
        }
        self.meta.entry(id.to_owned()).or_default();
        self.state.active = Some(id.to_owned());
    }

    pub fn select_tab(&mut self, id: &str) -> bool {
        if self.state.tabs.iter().any(|t| t.id == id) {
            self.state.active = Some(id.to_owned());
            true
        } else {
            false
        }
    }

    /// Closes `id`; returns `(closed, was_engine)`.
    pub fn close_tab(&mut self, id: &str) -> (bool, bool) {
        let Some(pos) = self.state.tabs.iter().position(|t| t.id == id) else {
            return (false, false);
        };
        let was_engine = matches!(self.state.tabs[pos].content, TabContent::Engine { .. });
        self.state.tabs.remove(pos);
        self.meta.remove(id);
        if self.state.active.as_deref() == Some(id) {
            self.state.active = self
                .state
                .tabs
                .get(pos)
                .or_else(|| pos.checked_sub(1).and_then(|i| self.state.tabs.get(i)))
                .map(|t| t.id.clone());
        }
        (true, was_engine)
    }

    pub fn set_url(&mut self, id: &str, url: String) {
        self.meta.entry(id.to_owned()).or_default().url = Some(url.clone());
        if let Some(tab) = self.state.tabs.iter_mut().find(|t| t.id == id) {
            tab.url = Some(url);
        }
    }

    pub fn external_url(&self, id: &str) -> Option<String> {
        let meta = self.meta.get(id)?;
        meta.url
            .as_ref()
            .filter(|u| u.starts_with("https://") || u.starts_with("http://"))
            .filter(|u| !is_handoff_page(u))
            .cloned()
            .or_else(|| meta.homepage.clone())
    }

    pub fn set_status(&mut self, id: &str, status: TabStatus) {
        if let Some(tab) = self.state.tabs.iter_mut().find(|t| t.id == id) {
            tab.status = status;
        }
    }

    pub fn dismiss_block(&mut self, id: &str) -> bool {
        if let Some(tab) = self.state.tabs.iter_mut().find(|t| t.id == id)
            && matches!(
                tab.status,
                TabStatus::Blocked { .. } | TabStatus::UploadFailed { .. }
            )
        {
            tab.status = TabStatus::Ready;
            return true;
        }
        false
    }

    pub fn note_load_started(&mut self, id: &str) {
        if let Some(meta) = self.meta.get_mut(id) {
            meta.load_started = true;
        }
    }

    /// The script to run in the page that finished loading at `url`. It stays
    /// pending on captcha and consent pages and on foreign sites.
    pub fn take_pending_inject(&mut self, id: &str, url: &str) -> Option<String> {
        let tab = self.state.tabs.iter().find(|t| t.id == id)?;
        if !matches!(tab.status, TabStatus::Loading) {
            return None;
        }
        let meta = self.meta.get_mut(id)?;
        if !meta.load_started || !is_own_page(url, &meta.pending_inject.as_ref()?.hosts) {
            return None;
        }
        meta.pending_inject.take().map(|p| p.script)
    }

    /// A page finished loading without a captcha: returns the script to run in
    /// it, or settles the status. If the image is still waiting because the
    /// engine sent us to another site, says so; a later page can still take it.
    pub fn page_finished(&mut self, id: &str, url: &str) -> Option<String> {
        let script = self.take_pending_inject(id, url);
        if script.is_some() {
            return script;
        }
        let stranded = url.starts_with("http")
            && self
                .meta
                .get(id)
                .is_some_and(|m| m.load_started && m.pending_inject.is_some());
        if let Some(tab) = self.state.tabs.iter_mut().find(|t| t.id == id)
            && matches!(tab.status, TabStatus::Loading)
        {
            tab.status = if stranded {
                TabStatus::UploadFailed {
                    message: upload_failed(),
                }
            } else {
                TabStatus::Ready
            };
        }
        None
    }

    /// The tab still waits for the image of `capture_id`.
    fn is_uploading(&self, id: &str, capture_id: Option<u64>) -> bool {
        self.state.tabs.iter().any(|t| {
            t.id == id && t.capture_id == capture_id && matches!(t.status, TabStatus::Loading)
        })
    }
}

/// Cross-platform document-title block/captcha/consent probe (works on WebView2
/// and WebKitGTK without platform-specific COM APIs).
pub(crate) fn detect_block_title(title: &str) -> Option<BlockKind> {
    let lower = title.to_lowercase();
    if lower.contains("before you continue") || lower.contains("прежде чем перейти")
    {
        return Some(BlockKind::Consent);
    }
    if lower.contains("вы не робот")
        || lower.contains("ой!")
        || lower.contains("captcha")
        || lower.contains("just a moment")
        || lower.contains("attention required")
        || lower.contains("unusual traffic")
        // Google's captcha page; "sorry" alone is also in ordinary results.
        || matches!(lower.trim(), "sorry..." | "sorry…")
    {
        return Some(BlockKind::Captcha);
    }
    None
}

fn upload_failed() -> String {
    tr!(
        "The site did not accept the image automatically.",
        "Сайт не принял картинку автоматически."
    )
}
const INJECT_POLL: Duration = Duration::from_millis(300);
/// Longer than any `waitTimeoutMs` in engines.json; the script reports first.
const INJECT_WATCH_LIMIT: Duration = Duration::from_secs(40);

/// `window.__vsInject` as published by `shared/handoff/inject.js`.
#[derive(Debug, serde::Deserialize)]
struct InjectReport {
    state: String,
    #[serde(default)]
    detail: String,
}

/// `None` while the script is still working.
fn inject_outcome(report: &InjectReport) -> Option<TabStatus> {
    match report.state.as_str() {
        "waiting" | "clicking" => None,
        "injected" | "skipped" => Some(TabStatus::Ready),
        _ => Some(TabStatus::UploadFailed {
            message: upload_failed(),
        }),
    }
}

/// Follows the injected script and turns its result into the tab status.
fn watch_inject(app: AppHandle, wv: Webview, id: String, capture_id: Option<u64>) {
    std::thread::spawn(move || {
        let started = Instant::now();
        let mut seen = false;
        let outcome = loop {
            let waiting = app.try_state::<DrawerRuntime>().is_some_and(|rt| {
                rt.model
                    .lock()
                    .is_ok_and(|m| m.is_uploading(&id, capture_id))
            });
            if !waiting {
                return;
            }
            let (tx, rx) = mpsc::channel();
            let sent = wv.eval_with_callback(
                "window.__vsInject ? { state: window.__vsInject.state, \
                 detail: window.__vsInject.detail } : null",
                move |json| {
                    let _ = tx.send(json);
                },
            );
            let report = sent
                .ok()
                .and_then(|()| rx.recv_timeout(Duration::from_secs(5)).ok())
                .and_then(|json| serde_json::from_str::<Option<InjectReport>>(&json).ok())
                .flatten();
            match report {
                Some(report) => {
                    seen = true;
                    if let Some(status) = inject_outcome(&report) {
                        if matches!(status, TabStatus::UploadFailed { .. }) {
                            eprintln!(
                                "lassofind: {id}: inject {}: {}",
                                report.state, report.detail
                            );
                        }
                        break status;
                    }
                }
                // The page moved on; its own load events set the status.
                None if seen => return,
                None => {
                    break TabStatus::UploadFailed {
                        message: upload_failed(),
                    };
                }
            }
            if started.elapsed() > INJECT_WATCH_LIMIT {
                break TabStatus::UploadFailed {
                    message: upload_failed(),
                };
            }
            std::thread::sleep(INJECT_POLL);
        };
        if let Some(rt) = app.try_state::<DrawerRuntime>()
            && let Ok(mut model) = rt.model.lock()
            && model.is_uploading(&id, capture_id)
        {
            model.set_status(&id, outcome);
        }
        emit_state(&app);
    });
}

fn tab_webview_label(id: &str) -> String {
    format!("drawer-tab-{id}")
}

struct DrawerRuntime {
    model: Mutex<DrawerModel>,
    profile_dir: Option<PathBuf>,
    last_capture: Mutex<Option<Captured>>,
    last_monitor: Mutex<Option<MonitorId>>,
    chrome_height: Mutex<f64>,
    /// User zoom; 1.0 means "page fits the drawer".
    zoom: Mutex<f64>,
    engine_zoom: Mutex<HashMap<String, EngineZoom>>,
    /// Width to save once resizing stops, and when that is due.
    pending_width: Mutex<Option<(u32, Instant)>>,
}

pub(crate) fn init(app: &tauri::App) -> tauri::Result<()> {
    let profile_dir = app
        .path()
        .app_data_dir()
        .ok()
        .map(|d| d.join("webview-profile"));
    app.manage(DrawerRuntime {
        model: Mutex::new(DrawerModel::default()),
        profile_dir,
        last_capture: Mutex::new(None),
        last_monitor: Mutex::new(None),
        chrome_height: Mutex::new(DEFAULT_CHROME_HEIGHT),
        zoom: Mutex::new(DEFAULT_DRAWER_ZOOM),
        engine_zoom: Mutex::new(HashMap::new()),
        pending_width: Mutex::new(None),
    });
    Ok(())
}

/// Keeps the capture for repeated actions. Called only when the drawer shows
/// something made from it, so copying or a browser search retains no pixels.
fn remember_capture(rt: &DrawerRuntime, captured: &Captured) {
    let Ok(mut slot) = rt.last_capture.lock() else {
        return;
    };
    if slot.as_ref().is_some_and(|kept| kept.id > captured.id) {
        return;
    }
    *slot = Some(captured.clone());
    if let Ok(mut model) = rt.model.lock() {
        model.set_last_capture_id(Some(captured.id));
    }
}

/// Saves the drawer width after resizing stops, with one waiting thread.
fn save_width_later(app: &AppHandle, width: u32) {
    let Some(rt) = app.try_state::<DrawerRuntime>() else {
        return;
    };
    let Ok(mut slot) = rt.pending_width.lock() else {
        return;
    };
    let already_waiting = slot
        .replace((width, Instant::now() + RESIZE_SAVE_DEBOUNCE))
        .is_some();
    drop(slot);
    if already_waiting {
        return;
    }
    let app = app.clone();
    std::thread::spawn(move || {
        let Some(rt) = app.try_state::<DrawerRuntime>() else {
            return;
        };
        loop {
            let left = {
                let Ok(mut slot) = rt.pending_width.lock() else {
                    return;
                };
                let Some((width, due)) = *slot else {
                    return;
                };
                let left = due.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    *slot = None;
                    drop(slot);
                    crate::settings_store::set_drawer_width(&app, width);
                    return;
                }
                left
            };
            std::thread::sleep(left);
        }
    });
}

/// Hides the panel before a capture started from it. Returns `false` when it
/// was not on screen.
pub(crate) fn hide_for_capture(app: &AppHandle) -> bool {
    let Some(window) = app.get_window(DRAWER_WINDOW) else {
        return false;
    };
    if !window.is_visible().unwrap_or(false) {
        return false;
    }
    if let Some(rt) = app.try_state::<DrawerRuntime>()
        && let Ok(mut model) = rt.model.lock()
    {
        model.hide_for_capture();
    }
    crate::appearance::set_window_transitions_disabled(&window, true);
    let _ = window.hide();
    true
}

fn take_hidden_for_capture(app: &AppHandle) -> bool {
    app.try_state::<DrawerRuntime>().is_some_and(|rt| {
        rt.model
            .lock()
            .is_ok_and(|mut m| m.take_hidden_for_capture())
    })
}

/// The capture was cancelled: shows the panel again if it was hidden for it.
pub(crate) fn capture_cancelled(app: &AppHandle) {
    if !take_hidden_for_capture(app) {
        return;
    }
    if let Some(window) = app.get_window(DRAWER_WINDOW) {
        crate::appearance::set_window_transitions_disabled(&window, false);
        let _ = window.show();
        let _ = window.set_focus();
    }
}

/// The capture goes on without the panel, which stays closed until there is
/// something to show, so its old image is dropped as in [`drawer_hide`].
pub(crate) fn capture_submitted(app: &AppHandle) {
    if take_hidden_for_capture(app) {
        clear_last_capture(app);
    }
}

fn clear_last_capture(app: &AppHandle) {
    let Some(rt) = app.try_state::<DrawerRuntime>() else {
        return;
    };
    let had = rt
        .last_capture
        .lock()
        .ok()
        .and_then(|mut slot| slot.take())
        .is_some();
    let changed = rt.model.lock().is_ok_and(|mut model| {
        let prev = model.state.last_capture_id.is_some();
        model.set_last_capture_id(None);
        prev
    });
    if had || changed {
        emit_state(app);
    }
}

fn emit_state(app: &AppHandle) {
    let Some(rt) = app.try_state::<DrawerRuntime>() else {
        return;
    };
    let Ok(model) = rt.model.lock() else {
        return;
    };
    let snapshot = model.snapshot();
    drop(model);
    let _ = app.emit_to(DRAWER_UI_WEBVIEW, "drawer:state", &snapshot);
}

fn target_drawer_rect(
    app: &AppHandle,
    near: Option<&MonitorInfo>,
) -> Result<(PhysicalPosition<i32>, PhysicalSize<u32>), String> {
    let monitors = app.available_monitors().map_err(|e| e.to_string())?;
    let chosen = near
        .and_then(|n| {
            monitors.iter().find(|m| {
                m.position().x == n.bounds.x
                    && m.position().y == n.bounds.y
                    && m.size().width == n.bounds.width
                    && m.size().height == n.bounds.height
            })
        })
        .or_else(|| monitors.iter().max_by_key(|m| m.position().x))
        .ok_or_else(|| {
            tr!(
                "No monitor found for the results panel",
                "Не найден монитор для панели результатов"
            )
        })?;

    let wa = chosen.work_area();
    let scale = chosen.scale_factor();
    let logical_width = f64::from(Settings::clamp_drawer_width(
        crate::settings_store::current(app).drawer_width,
    ));
    let width = ((logical_width * scale).round() as u32).min(wa.size.width);
    let x = wa.position.x + wa.size.width as i32 - width as i32;
    Ok((
        PhysicalPosition::new(x, wa.position.y),
        PhysicalSize::new(width, wa.size.height),
    ))
}

fn dock_window(window: &Window, pos: PhysicalPosition<i32>, size: PhysicalSize<u32>) {
    let _ = window.set_position(Position::Physical(pos));
    let _ = window.set_size(Size::Physical(size));
    // Undecorated Windows 11 windows keep an invisible resize frame (outer != inner);
    // compensate so the inner webviews sit flush at the monitor edge (spike S3).
    if let (Ok(inner), Ok(outer)) = (window.inner_position(), window.outer_position()) {
        let dx = inner.x - outer.x;
        let dy = inner.y - outer.y;
        if dx != 0 || dy != 0 {
            let _ = window.set_position(Position::Physical(PhysicalPosition::new(
                pos.x - dx,
                pos.y - dy,
            )));
        }
    }
}

fn inner_logical_size(window: &Window) -> Result<LogicalSize<f64>, String> {
    let scale = window.scale_factor().map_err(|e| e.to_string())?;
    let phys = window.inner_size().map_err(|e| e.to_string())?;
    Ok(phys.to_logical::<f64>(scale))
}

/// Must only be called from an async context (spike S3: sync `add_child` deadlocks on Windows).
fn ensure_drawer_window(app: &AppHandle, near: Option<&MonitorInfo>) -> Result<Window, String> {
    let (pos, size) = target_drawer_rect(app, near)?;
    let settings = crate::settings_store::current(app);
    let near_id = near.map(|m| m.id.clone());

    if let Some(existing) = app.get_window(DRAWER_WINDOW) {
        let was_visible = existing.is_visible().unwrap_or(false);
        let same_monitor = app.try_state::<DrawerRuntime>().is_some_and(|rt| {
            rt.last_monitor
                .lock()
                .ok()
                .is_some_and(|m| m.as_ref() == near_id.as_ref())
        });
        if !was_visible || (near_id.is_some() && !same_monitor) {
            dock_window(&existing, pos, size);
        }
        if let Some(rt) = app.try_state::<DrawerRuntime>()
            && let Some(id) = near_id
            && let Ok(mut slot) = rt.last_monitor.lock()
        {
            *slot = Some(id);
        }
        let ui = app.get_webview(DRAWER_UI_WEBVIEW);
        crate::appearance::apply_drawer_window(&existing, ui.as_ref(), settings.theme);
        take_hidden_for_capture(app);
        crate::appearance::set_window_transitions_disabled(&existing, false);
        let _ = existing.show();
        let _ = existing.set_focus();
        return Ok(existing);
    }

    let window = WindowBuilder::new(app, DRAWER_WINDOW)
        .title("Lassofind")
        .decorations(false)
        .always_on_top(true)
        .resizable(true)
        .min_inner_size(f64::from(Settings::MIN_DRAWER_WIDTH), 320.0)
        .visible(false)
        .build()
        .map_err(|e| e.to_string())?;

    dock_window(&window, pos, size);
    if let Some(rt) = app.try_state::<DrawerRuntime>()
        && let Some(id) = near_id
        && let Ok(mut slot) = rt.last_monitor.lock()
    {
        *slot = Some(id);
    }
    crate::appearance::apply_drawer_window(&window, None, settings.theme);
    let _ = window.show();
    let _ = window.set_focus();

    let inner = inner_logical_size(&window)?;
    let ui_builder = WebviewBuilder::new(DRAWER_UI_WEBVIEW, WebviewUrl::App("drawer.html".into()))
        .background_color(crate::appearance::drawer_ui_initial_color(settings.theme));
    let ui_wv = window
        .add_child(
            ui_builder,
            LogicalPosition::new(0.0, 0.0),
            LogicalSize::new(inner.width.max(1.0), inner.height.max(1.0)),
        )
        .map_err(|e| format!("drawer-ui add_child: {e}"))?;
    crate::appearance::apply_drawer_window(&window, Some(&ui_wv), settings.theme);

    let app_for_events = app.clone();
    window.on_window_event(move |event| match event {
        WindowEvent::Resized(new_size) => {
            let h = app_for_events.clone();
            tauri::async_runtime::spawn(async move {
                let _ = relayout(&h);
            });
            if new_size.width > 0
                && new_size.height > 0
                && let Some(w) = app_for_events.get_window(DRAWER_WINDOW)
                && w.is_visible().unwrap_or(false)
                && let Ok(scale) = w.scale_factor()
            {
                let logical_w = ((f64::from(new_size.width) / scale).round() as u32)
                    .max(Settings::MIN_DRAWER_WIDTH);
                save_width_later(&app_for_events, logical_w);
            }
        }
        WindowEvent::ScaleFactorChanged { .. } => {
            let h = app_for_events.clone();
            tauri::async_runtime::spawn(async move {
                let _ = relayout(&h);
            });
        }
        WindowEvent::CloseRequested { api, .. } => {
            api.prevent_close();
            clear_last_capture(&app_for_events);
            if let Some(w) = app_for_events.get_window(DRAWER_WINDOW) {
                let _ = w.hide();
            }
        }
        _ => {}
    });

    Ok(window)
}

/// Applies user zoom x fit-to-width to the engine webviews. Unless `force` is
/// set, webviews whose target did not change keep their Ctrl+wheel zoom.
fn apply_engine_zoom(app: &AppHandle, width: f64, force: bool) {
    let Some(rt) = app.try_state::<DrawerRuntime>() else {
        return;
    };
    let user = rt.zoom.lock().map_or(DEFAULT_DRAWER_ZOOM, |z| *z);
    let mut pending = Vec::new();
    if let Ok(mut zooms) = rt.engine_zoom.lock() {
        for (id, entry) in zooms.iter_mut() {
            let target = user * fit_zoom(width, entry.min_layout_width);
            if force || (entry.applied - target).abs() > 0.001 {
                entry.applied = target;
                pending.push((id.clone(), target));
            }
        }
    }
    for (id, target) in pending {
        if let Some(wv) = app.get_webview(&tab_webview_label(&id)) {
            let _ = wv.set_zoom(target);
        }
    }
}

fn relayout(app: &AppHandle) -> Result<(), String> {
    let Some(window) = app.get_window(DRAWER_WINDOW) else {
        return Ok(());
    };
    let Some(rt) = app.try_state::<DrawerRuntime>() else {
        return Ok(());
    };
    let inner = inner_logical_size(&window)?;
    let (active_id, show_engine, engine_ids) = {
        let model = rt.model.lock().map_err(|_| "drawer lock poisoned")?;
        (
            model.active_id().map(str::to_owned),
            model.active_shows_engine_webview(),
            model.engine_ids(),
        )
    };
    let raw_chrome = rt
        .chrome_height
        .lock()
        .map_or(DEFAULT_CHROME_HEIGHT, |g| *g);
    let chrome_h = raw_chrome
        .clamp(MIN_CHROME_HEIGHT, inner.height.max(MIN_CHROME_HEIGHT))
        .min(inner.height);

    if let Some(ui) = app.get_webview(DRAWER_UI_WEBVIEW) {
        // On Windows the UI webview always spans the window and the engine
        // webview is stacked above it. When the chrome grows (engine picker,
        // banners) the new area is already painted, so nothing flashes white.
        let ui_h = if show_engine && !cfg!(windows) {
            chrome_h
        } else {
            inner.height
        };
        let _ = ui.set_bounds(Rect {
            position: LogicalPosition::new(0.0, 0.0).into(),
            size: LogicalSize::new(inner.width.max(1.0), ui_h.max(1.0)).into(),
        });
    }

    apply_engine_zoom(app, inner.width, false);

    let content_h = (inner.height - chrome_h).max(1.0);
    for id in engine_ids {
        let Some(wv) = app.get_webview(&tab_webview_label(&id)) else {
            continue;
        };
        let show = show_engine && active_id.as_deref() == Some(id.as_str());
        if show {
            let _ = wv.set_bounds(Rect {
                position: LogicalPosition::new(0.0, chrome_h).into(),
                size: LogicalSize::new(inner.width.max(1.0), content_h).into(),
            });
            let _ = wv.show();
        } else {
            let _ = wv.hide();
        }
    }
    Ok(())
}

fn create_engine_webview(
    app: &AppHandle,
    window: &Window,
    engine: &EngineSpec,
    initial_url: Url,
) -> Result<Webview, String> {
    let tab_id = engine.id.0.clone();
    let label = tab_webview_label(&tab_id);
    let inner = inner_logical_size(window)?;
    let rt = app.state::<DrawerRuntime>();
    let chrome_h = rt
        .chrome_height
        .lock()
        .map_or(DEFAULT_CHROME_HEIGHT, |g| *g)
        .clamp(MIN_CHROME_HEIGHT, inner.height.max(MIN_CHROME_HEIGHT));
    let content_h = (inner.height - chrome_h).max(1.0);

    let settings = crate::settings_store::current(app);
    let mut builder = WebviewBuilder::new(&label, WebviewUrl::External(initial_url))
        .zoom_hotkeys_enabled(true)
        .background_color(crate::appearance::drawer_content_background(
            settings.theme,
            window.theme().ok(),
        ));

    match settings.webview_profile {
        WebviewProfile::Persistent => {
            if let Some(dir) = &rt.profile_dir {
                builder = builder.data_directory(dir.clone());
            }
        }
        WebviewProfile::Ephemeral => {
            builder = builder.incognito(true);
        }
    }

    let engine_nav = engine.clone();
    let app_nav = app.clone();
    let id_nav = tab_id.clone();
    builder = builder.on_navigation(move |url| {
        if let Some(rt) = app_nav.try_state::<DrawerRuntime>()
            && let Ok(mut model) = rt.model.lock()
        {
            model.set_url(&id_nav, url.to_string());
            if let Some(kind) = engine_nav.detect_block(url.as_str()) {
                model.set_status(&id_nav, TabStatus::Blocked { kind });
            }
        }
        emit_state(&app_nav);
        true
    });

    let app_title = app.clone();
    let id_title = tab_id.clone();
    builder = builder.on_document_title_changed(move |_wv, title| {
        if let Some(kind) = detect_block_title(&title) {
            if let Some(rt) = app_title.try_state::<DrawerRuntime>()
                && let Ok(mut model) = rt.model.lock()
            {
                model.set_status(&id_title, TabStatus::Blocked { kind });
            }
            emit_state(&app_title);
        }
    });

    let engine_load = engine.clone();
    let app_load = app.clone();
    let id_load = tab_id.clone();
    builder = builder.on_page_load(move |wv, payload| {
        let Some(rt) = app_load.try_state::<DrawerRuntime>() else {
            return;
        };
        let url_str = payload.url().to_string();
        let blocked = engine_load.detect_block(&url_str);
        let mut inject_js = None;
        let mut capture_id = None;
        if let Ok(mut model) = rt.model.lock() {
            model.set_url(&id_load, url_str.clone());
            match payload.event() {
                PageLoadEvent::Started => {
                    model.note_load_started(&id_load);
                    if let Some(kind) = blocked {
                        model.set_status(&id_load, TabStatus::Blocked { kind });
                    } else {
                        model.set_status(&id_load, TabStatus::Loading);
                    }
                }
                PageLoadEvent::Finished => {
                    if let Some(kind) = blocked {
                        model.set_status(&id_load, TabStatus::Blocked { kind });
                    } else {
                        // Still "loading" until the script reports a result.
                        inject_js = model.page_finished(&id_load, &url_str);
                    }
                    capture_id = model.capture_id(&id_load);
                }
            }
        }
        emit_state(&app_load);
        if let Some(script) = inject_js {
            let _ = wv.eval(&script);
            watch_inject(app_load.clone(), wv, id_load.clone(), capture_id);
        }
    });

    let app_newwin = app.clone();
    builder = builder.on_new_window(move |url, _features| {
        let target = url.to_string();
        if target.starts_with("https://") || target.starts_with("http://") {
            let h = app_newwin.clone();
            tauri::async_runtime::spawn(async move {
                let _ = h.opener().open_url(&target, None::<&str>);
            });
        }
        NewWindowResponse::Deny
    });

    let wv = window
        .add_child(
            builder,
            LogicalPosition::new(0.0, chrome_h),
            LogicalSize::new(inner.width.max(1.0), content_h),
        )
        .map_err(|e| format!("engine webview add_child: {e}"))?;
    if let Ok(mut zooms) = rt.engine_zoom.lock() {
        zooms.insert(
            tab_id,
            EngineZoom {
                min_layout_width: engine.min_layout_width,
                applied: DEFAULT_DRAWER_ZOOM,
            },
        );
    }
    apply_engine_zoom(app, inner.width, false);
    Ok(wv)
}

/// Immediately shows the drawer tab in `Loading` state before slow HTTP uploads.
pub(crate) fn begin_engine_loading(
    app: &AppHandle,
    engine: &EngineSpec,
    captured: &Captured,
) -> Result<(), String> {
    let (tx, rx) = mpsc::sync_channel(1);
    let app_h = app.clone();
    let engine = engine.clone();
    let captured = captured.clone();
    tauri::async_runtime::spawn(async move {
        let res = (|| -> Result<(), String> {
            ensure_drawer_window(&app_h, Some(&captured.monitor))?;
            {
                let rt = app_h.state::<DrawerRuntime>();
                remember_capture(&rt, &captured);
                let mut model = rt.model.lock().map_err(|_| "drawer lock poisoned")?;
                model.begin_engine_tab(&engine.id, &engine.name, &engine.homepage, captured.id);
            }
            relayout(&app_h)?;
            emit_state(&app_h);
            Ok(())
        })();
        let _ = tx.send(res);
    });
    rx.recv().map_err(|_| {
        tr!(
            "The results panel closed unexpectedly",
            "Панель результатов завершилась неожиданно"
        )
    })?
}

/// Takes back the `Loading` state after a failed upload.
pub(crate) fn fail_engine_loading(app: &AppHandle, engine_id: &EngineId, capture_id: u64) {
    if let Some(rt) = app.try_state::<DrawerRuntime>()
        && let Ok(mut model) = rt.model.lock()
    {
        model.fail_engine_tab(engine_id.as_str(), capture_id);
    }
}

async fn open_engine_async(
    app: AppHandle,
    engine: EngineSpec,
    step: SearchStep,
    captured: Captured,
) -> Result<(), String> {
    let (target_url, pending_inject) = match step {
        SearchStep::OpenUrl(u) | SearchStep::OpenHandoff(u) => (u, None),
        SearchStep::Inject {
            page_url,
            hosts,
            script,
        } => (page_url, Some(PendingInject { hosts, script })),
    };
    let parsed =
        Url::parse(&target_url).map_err(|e| tr!("Invalid URL: {e}", "Некорректный URL: {e}"))?;
    let window = ensure_drawer_window(&app, Some(&captured.monitor))?;

    let opened = {
        let rt = app.state::<DrawerRuntime>();
        remember_capture(&rt, &captured);
        let mut model = rt.model.lock().map_err(|_| "drawer lock poisoned")?;
        model.open_engine_tab(
            &engine.id,
            &engine.name,
            &engine.homepage,
            Some(&target_url),
            pending_inject,
            captured.id,
        )
    };
    let Some(tab_id) = opened else {
        emit_state(&app);
        return Ok(());
    };

    let label = tab_webview_label(&tab_id);
    if let Some(wv) = app.get_webview(&label) {
        wv.navigate(parsed).map_err(|e| e.to_string())?;
    } else {
        create_engine_webview(&app, &window, &engine, parsed)?;
    }

    relayout(&app)?;
    emit_state(&app);
    Ok(())
}

/// Opens (or reuses) the engine's tab and performs `step` in it.
pub(crate) fn open_engine(
    app: &AppHandle,
    engine: &EngineSpec,
    step: SearchStep,
    captured: &Captured,
) -> Result<(), String> {
    let (tx, rx) = mpsc::sync_channel(1);
    let app_h = app.clone();
    let engine = engine.clone();
    let captured = captured.clone();
    tauri::async_runtime::spawn(async move {
        let res = open_engine_async(app_h, engine, step, captured).await;
        let _ = tx.send(res);
    });
    rx.recv().map_err(|_| {
        tr!(
            "The results panel closed unexpectedly",
            "Панель результатов завершилась неожиданно"
        )
    })?
}

/// Shows recognised text in the drawer's text tab.
pub(crate) fn show_text(
    app: &AppHandle,
    text: String,
    engine: String,
    languages: Vec<LanguageTag>,
    auto_copied: bool,
    missing_languages: Vec<LanguageTag>,
    captured: &Captured,
) -> Result<(), String> {
    let (tx, rx) = mpsc::sync_channel(1);
    let app_h = app.clone();
    let captured = captured.clone();
    tauri::async_runtime::spawn(async move {
        let res = (|| -> Result<(), String> {
            ensure_drawer_window(&app_h, Some(&captured.monitor))?;
            {
                let rt = app_h.state::<DrawerRuntime>();
                remember_capture(&rt, &captured);
                let mut model = rt.model.lock().map_err(|_| "drawer lock poisoned")?;
                model.open_text_tab(
                    text,
                    engine,
                    languages,
                    auto_copied,
                    missing_languages,
                    captured.id,
                );
            }
            relayout(&app_h)?;
            emit_state(&app_h);
            Ok(())
        })();
        let _ = tx.send(res);
    });
    rx.recv().map_err(|_| {
        tr!(
            "The results panel closed unexpectedly",
            "Панель результатов завершилась неожиданно"
        )
    })?
}

/// Shows an error to the user (drawer tab or, failing that, stderr).
pub(crate) fn show_error(app: &AppHandle, message: &str) {
    open_error(app, message, None);
}

/// Like [`show_error`], but the failed capture stays available for a retry.
pub(crate) fn show_action_error(app: &AppHandle, message: &str, captured: &Captured) {
    open_error(app, message, Some(captured.clone()));
}

fn open_error(app: &AppHandle, message: &str, captured: Option<Captured>) {
    eprintln!("lassofind: {message}");
    let app_h = app.clone();
    let msg = message.to_owned();
    tauri::async_runtime::spawn(async move {
        if ensure_drawer_window(&app_h, captured.as_ref().map(|c| &c.monitor)).is_ok() {
            if let Some(rt) = app_h.try_state::<DrawerRuntime>() {
                if let Some(captured) = &captured {
                    remember_capture(&rt, captured);
                }
                if let Ok(mut model) = rt.model.lock() {
                    model.open_error_tab(msg, captured.as_ref().map(|c| c.id));
                }
            }
            let _ = relayout(&app_h);
            emit_state(&app_h);
        }
    });
}

#[tauri::command]
pub(crate) fn drawer_get_state(app: AppHandle) -> DrawerState {
    app.try_state::<DrawerRuntime>()
        .and_then(|rt| rt.model.lock().ok().map(|m| m.snapshot()))
        .unwrap_or_default()
}

#[tauri::command]
pub(crate) async fn drawer_select_tab(app: AppHandle, id: String) {
    let changed = app
        .try_state::<DrawerRuntime>()
        .and_then(|rt| rt.model.lock().ok().map(|mut m| m.select_tab(&id)))
        .unwrap_or(false);
    if changed {
        let _ = relayout(&app);
        emit_state(&app);
    }
}

#[tauri::command]
pub(crate) async fn drawer_close_tab(app: AppHandle, id: String) {
    let (closed, was_engine) = app
        .try_state::<DrawerRuntime>()
        .and_then(|rt| rt.model.lock().ok().map(|mut m| m.close_tab(&id)))
        .unwrap_or((false, false));
    if closed {
        if was_engine && let Some(wv) = app.get_webview(&tab_webview_label(&id)) {
            let _ = wv.close();
        }
        if let Some(rt) = app.try_state::<DrawerRuntime>()
            && let Ok(mut zooms) = rt.engine_zoom.lock()
        {
            zooms.remove(&id);
        }
        let _ = relayout(&app);
        emit_state(&app);
    }
}

/// `back` | `forward` | `reload` for the active engine tab.
#[tauri::command]
pub(crate) async fn drawer_nav(app: AppHandle, action: String) {
    let active = app.try_state::<DrawerRuntime>().and_then(|rt| {
        rt.model
            .lock()
            .ok()
            .and_then(|m| m.active_id().map(str::to_owned))
    });
    let Some(id) = active else {
        return;
    };
    let Some(wv) = app.get_webview(&tab_webview_label(&id)) else {
        return;
    };
    let js = match action.as_str() {
        "back" => "history.back()",
        "forward" => "history.forward()",
        "reload" => "location.reload()",
        _ => return,
    };
    let _ = wv.eval(js);
}

#[tauri::command]
pub(crate) async fn drawer_open_external(app: AppHandle, id: String) {
    let url = app.try_state::<DrawerRuntime>().and_then(|rt| {
        rt.model.lock().ok().and_then(|m| {
            let target = if id.is_empty() {
                m.active_id()?
            } else {
                id.as_str()
            };
            m.external_url(target)
        })
    });
    if let Some(url) = url {
        let _ = app.opener().open_url(&url, None::<&str>);
    }
}

#[tauri::command]
pub(crate) async fn drawer_hide(app: AppHandle) {
    clear_last_capture(&app);
    if let Some(w) = app.get_window(DRAWER_WINDOW) {
        let _ = w.hide();
    }
}

#[tauri::command]
pub(crate) async fn drawer_set_chrome_height(app: AppHandle, height: f64) {
    let Some(rt) = app.try_state::<DrawerRuntime>() else {
        return;
    };
    let clamped = height.clamp(MIN_CHROME_HEIGHT, 640.0);
    let changed = rt.chrome_height.lock().is_ok_and(|mut h| {
        if (*h - clamped).abs() >= 0.5 {
            *h = clamped;
            true
        } else {
            false
        }
    });
    if changed {
        let _ = relayout(&app);
    }
}

#[tauri::command]
pub(crate) async fn drawer_run_action(
    app: AppHandle,
    action: ActionKind,
    capture_id: u64,
) -> Result<(), String> {
    let captured = app
        .try_state::<DrawerRuntime>()
        .and_then(|rt| rt.last_capture.lock().ok().and_then(|g| g.clone()))
        // The user acts on the fragment they see; never send a different one.
        .filter(|kept| kept.id == capture_id)
        .ok_or_else(|| {
            tr!(
                "This image is no longer available, make a new capture",
                "Этот фрагмент больше недоступен — выполните новый захват"
            )
        })?;
    if action == ActionKind::CopyImage {
        // The panel confirms the copy, so wait for the real result.
        return tauri::async_runtime::spawn_blocking(move || {
            crate::actions::copy_image(&app, &captured.image)
        })
        .await
        .map_err(|e| e.to_string())?;
    }
    crate::actions::dispatch_with_origin(&app, action, captured, true);
    Ok(())
}

#[tauri::command]
pub(crate) fn drawer_open_settings(app: AppHandle) {
    crate::show_main(&app);
}

#[tauri::command]
pub(crate) fn drawer_get_zoom(app: AppHandle) -> f64 {
    app.try_state::<DrawerRuntime>()
        .and_then(|rt| rt.zoom.lock().ok().map(|z| *z))
        .unwrap_or(DEFAULT_DRAWER_ZOOM)
}

#[tauri::command]
pub(crate) async fn drawer_set_zoom(app: AppHandle, zoom: f64) -> f64 {
    let clamped = clamp_drawer_zoom(zoom);
    let Some(rt) = app.try_state::<DrawerRuntime>() else {
        return clamped;
    };
    if let Ok(mut slot) = rt.zoom.lock() {
        *slot = clamped;
    }
    if let Some(window) = app.get_window(DRAWER_WINDOW)
        && let Ok(inner) = inner_logical_size(&window)
    {
        apply_engine_zoom(&app, inner.width, true);
    }
    clamped
}

#[tauri::command]
pub(crate) async fn drawer_dismiss_block(app: AppHandle, id: String) {
    let changed = app
        .try_state::<DrawerRuntime>()
        .and_then(|rt| rt.model.lock().ok().map(|mut m| m.dismiss_block(&id)))
        .unwrap_or(false);
    if changed {
        emit_state(&app);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_zoom_shrinks_only_pages_wider_than_the_drawer() {
        assert!((fit_zoom(806.0, None) - 1.0).abs() < 1e-9);
        assert!((fit_zoom(1400.0, Some(1100)) - 1.0).abs() < 1e-9);
        // The page gets its full layout width once zoomed out.
        assert!((806.0 / fit_zoom(806.0, Some(1100)) - 1100.0).abs() < 1e-6);
        assert!((fit_zoom(340.0, Some(1100)) - MIN_FIT_ZOOM).abs() < 1e-9);
    }

    #[test]
    fn drawer_model_opens_reuses_and_closes_tabs() {
        let mut model = DrawerModel::default();
        let yandex = EngineId("yandex".into());
        let bing = EngineId("bing".into());

        model.open_engine_tab(
            &yandex,
            "Yandex",
            "https://yandex.ru/images/",
            Some("https://yandex.ru/images/search?cbir_id=1"),
            None,
            1,
        );
        assert_eq!(model.active_id(), Some("yandex"));
        assert!(model.active_shows_engine_webview());

        model.open_engine_tab(
            &bing,
            "Bing",
            "https://www.bing.com/visualsearch",
            Some("http://127.0.0.1:1234/abc"),
            Some(PendingInject {
                hosts: vec!["bing.com".into()],
                script: "inject()".into(),
            }),
            1,
        );
        assert_eq!(model.snapshot().tabs.len(), 2);
        assert_eq!(model.active_id(), Some("bing"));
        let page = "https://www.bing.com/images/?x=1";
        // A "finished" event of the page being replaced.
        assert!(model.take_pending_inject("bing", page).is_none());
        model.note_load_started("bing");
        assert!(
            model
                .take_pending_inject("bing", "https://example.com/")
                .is_none()
        );
        assert_eq!(
            model.take_pending_inject("bing", page).as_deref(),
            Some("inject()")
        );
        assert!(model.take_pending_inject("bing", page).is_none());

        // Reopening yandex reuses the existing tab instead of duplicating.
        model.open_engine_tab(
            &yandex,
            "Yandex",
            "https://yandex.ru/images/",
            Some("https://yandex.ru/images/search?cbir_id=2"),
            None,
            1,
        );
        assert_eq!(model.snapshot().tabs.len(), 2);
        assert_eq!(model.active_id(), Some("yandex"));

        // Closing active tab selects the remaining neighbor.
        let (closed, was_engine) = model.close_tab("yandex");
        assert!(closed && was_engine);
        assert_eq!(model.active_id(), Some("bing"));
    }

    #[test]
    fn text_and_error_tabs_switch_active_non_engine_mode() {
        let mut model = DrawerModel::default();
        model.open_text_tab(
            "Привет".into(),
            "windows-media-ocr".into(),
            vec![LanguageTag("ru".into())],
            true,
            Vec::new(),
            1,
        );
        assert_eq!(model.active_id(), Some("ocr"));
        assert!(!model.active_shows_engine_webview());

        model.open_error_tab("Сбой сети".into(), None);
        assert_eq!(model.active_id(), Some("error"));
        assert!(matches!(
            &model.snapshot().tabs.last().unwrap().status,
            TabStatus::Error { message } if message == "Сбой сети"
        ));
    }

    #[test]
    fn tracks_last_capture_and_dismisses_block() {
        let mut model = DrawerModel::default();
        assert!(!model.snapshot().last_capture_id.is_some());
        model.set_last_capture_id(Some(1));
        assert!(model.snapshot().last_capture_id.is_some());

        model.open_engine_tab(
            &EngineId("yandex".into()),
            "Yandex",
            "https://yandex.ru/images/",
            Some("https://yandex.ru/showcaptcha"),
            None,
            1,
        );
        model.set_status(
            "yandex",
            TabStatus::Blocked {
                kind: BlockKind::Captcha,
            },
        );
        assert!(model.dismiss_block("yandex"));
        assert_eq!(model.snapshot().tabs[0].status, TabStatus::Ready);
    }

    #[test]
    fn external_url_prefers_last_http_url_then_homepage() {
        let mut model = DrawerModel::default();
        model.open_engine_tab(
            &EngineId("bing".into()),
            "Bing",
            "https://www.bing.com/visualsearch",
            Some("about:blank"),
            None,
            1,
        );
        assert_eq!(
            model.external_url("bing").as_deref(),
            Some("https://www.bing.com/visualsearch")
        );
        model.set_url("bing", "https://www.bing.com/images/search?id=9".into());
        assert_eq!(
            model.external_url("bing").as_deref(),
            Some("https://www.bing.com/images/search?id=9")
        );
        // The one-shot handoff page is already used up.
        model.set_url("bing", "http://127.0.0.1:40123/token".into());
        assert_eq!(
            model.external_url("bing").as_deref(),
            Some("https://www.bing.com/visualsearch")
        );
    }

    #[test]
    fn detects_block_titles() {
        assert_eq!(
            detect_block_title("Before you continue to Google"),
            Some(BlockKind::Consent)
        );
        assert_eq!(
            detect_block_title("Прежде чем перейти к Google"),
            Some(BlockKind::Consent)
        );
        assert_eq!(
            detect_block_title("Ой! Вы не робот?"),
            Some(BlockKind::Captcha)
        );
        assert_eq!(detect_block_title("Sorry..."), Some(BlockKind::Captcha));
        assert_eq!(detect_block_title("Yandex Images"), None);
        assert_eq!(detect_block_title("Sorry! board game - Bing"), None);
    }

    #[test]
    fn clamps_and_rounds_drawer_zoom() {
        assert_eq!(clamp_drawer_zoom(0.1), 0.5);
        assert_eq!(clamp_drawer_zoom(3.0), 1.5);
        assert_eq!(clamp_drawer_zoom(f64::NAN), 1.0);
        assert_eq!(clamp_drawer_zoom(0.81), 0.8);
        assert_eq!(clamp_drawer_zoom(1.0), 1.0);
    }

    fn open(model: &mut DrawerModel, url: &str, capture_id: u64) -> Option<String> {
        model.open_engine_tab(
            &EngineId("bing".into()),
            "Bing",
            "https://www.bing.com/",
            Some(url),
            None,
            capture_id,
        )
    }

    #[test]
    fn slow_result_of_an_older_capture_does_not_replace_a_newer_one() {
        let mut model = DrawerModel::default();
        assert!(open(&mut model, "https://www.bing.com/b", 2).is_some());
        assert!(open(&mut model, "https://www.bing.com/a", 1).is_none());
        let tab = &model.snapshot().tabs[0];
        assert_eq!(tab.capture_id, Some(2));
        assert_eq!(tab.url.as_deref(), Some("https://www.bing.com/b"));

        let text = |model: &mut DrawerModel, text: &str, id| {
            model.open_text_tab(
                text.into(),
                String::new(),
                Vec::new(),
                false,
                Vec::new(),
                id,
            )
        };
        assert!(text(&mut model, "B", 2));
        assert!(!text(&mut model, "A", 1));
    }

    #[test]
    fn failed_upload_keeps_the_old_page_under_its_own_capture() {
        let bing = EngineId("bing".into());
        let mut model = DrawerModel::default();
        // No page yet: the placeholder tab goes away.
        assert!(model.begin_engine_tab(&bing, "Bing", "https://www.bing.com/", 1));
        model.fail_engine_tab("bing", 1);
        assert!(model.snapshot().tabs.is_empty());

        open(&mut model, "https://www.bing.com/a", 1);
        model.begin_engine_tab(&bing, "Bing", "https://www.bing.com/", 2);
        assert_eq!(model.snapshot().tabs[0].status, TabStatus::Loading);
        model.fail_engine_tab("bing", 2);
        let tab = &model.snapshot().tabs[0];
        assert_eq!(tab.status, TabStatus::Ready);
        assert_eq!(tab.capture_id, Some(1));
    }

    #[test]
    fn image_goes_only_to_the_engines_https_site() {
        let google = ["google.com".to_owned(), "google.co.uk".to_owned()];
        assert!(is_own_page("https://www.google.com/?olud", &google));
        assert!(is_own_page("https://google.co.uk/", &google));
        assert!(!is_own_page("https://google.com.example.org/", &google));
        assert!(!is_own_page("https://notgoogle.com/", &google));
        assert!(!is_own_page("https://example.co.uk/", &google));
        assert!(!is_own_page("http://lens.google.com/", &google));
        assert!(!is_own_page("about:blank", &google));
    }

    #[test]
    fn panel_hidden_for_a_capture_comes_back_once() {
        let mut model = DrawerModel::default();
        assert!(!model.take_hidden_for_capture());
        model.hide_for_capture();
        assert!(model.take_hidden_for_capture());
        assert!(!model.take_hidden_for_capture());
    }

    #[test]
    fn image_left_waiting_on_a_foreign_page_is_reported() {
        let mut model = DrawerModel::default();
        let start = |model: &mut DrawerModel| {
            model.set_status("bing", TabStatus::Loading);
            model.note_load_started("bing");
        };
        model.open_engine_tab(
            &EngineId("bing".into()),
            "Bing",
            "https://www.bing.com/",
            Some("https://www.bing.com/images/"),
            Some(PendingInject {
                hosts: vec!["bing.com".into()],
                script: "inject()".into(),
            }),
            1,
        );
        start(&mut model);
        assert_eq!(model.page_finished("bing", "https://example.com/"), None);
        assert!(matches!(
            model.snapshot().tabs[0].status,
            TabStatus::UploadFailed { .. }
        ));

        // The engine's own page still gets the image afterwards.
        start(&mut model);
        let script = model.page_finished("bing", "https://www.bing.com/images/");
        assert_eq!(script.as_deref(), Some("inject()"));
        assert_eq!(model.snapshot().tabs[0].status, TabStatus::Loading);

        // Nothing is waiting any more, so any page is simply ready.
        start(&mut model);
        assert_eq!(model.page_finished("bing", "https://example.com/"), None);
        assert_eq!(model.snapshot().tabs[0].status, TabStatus::Ready);
    }

    #[test]
    fn inject_report_decides_the_tab_status() {
        let outcome = |json: &str| {
            let report: Option<InjectReport> = serde_json::from_str(json).unwrap();
            inject_outcome(&report.unwrap())
        };
        assert_eq!(outcome(r#"{"state":"waiting","detail":""}"#), None);
        assert_eq!(outcome(r#"{"state":"injected"}"#), Some(TabStatus::Ready));
        assert!(matches!(
            outcome(r#"{"state":"timeout","detail":"input missing"}"#),
            Some(TabStatus::UploadFailed { .. })
        ));
    }
}
