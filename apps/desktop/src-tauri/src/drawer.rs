//! Results drawer (spike S3): undecorated window docked to the right edge of
//! the work area, a UI child webview (tab bar, toolbar, InfoBar, engine picker,
//! text tab) and one lazily created child webview per engine tab; shared
//! persistent profile; `on_new_window` always handled; block detection by URL
//! markers and document title probes; last-crop RAM cache for one-click engine
//! switching; persisted user-resized width.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, mpsc};
use std::time::Duration;

use tauri::webview::{NewWindowResponse, PageLoadEvent, WebviewBuilder};
use tauri::window::WindowBuilder;
use tauri::{
    AppHandle, Emitter, LogicalPosition, LogicalSize, Manager, PhysicalPosition, PhysicalSize,
    Position, Rect, Size, Url, Webview, WebviewUrl, Window, WindowEvent,
};
use tauri_plugin_opener::OpenerExt;
use vs_core::actions::{ActionKind, DrawerState, DrawerTab, TabContent, TabStatus};
use vs_core::engines::{BlockKind, EngineId, EngineSpec};
use vs_core::geometry::{MonitorId, MonitorInfo};
use vs_core::platform::LanguageTag;
use vs_core::settings::{Settings, WebviewProfile};
use vs_search::plan::SearchStep;

use crate::actions::Captured;

const DRAWER_WINDOW: &str = "drawer";
const DRAWER_UI_WEBVIEW: &str = "drawer-ui";
const DEFAULT_CHROME_HEIGHT: f64 = 84.0;
const MIN_CHROME_HEIGHT: f64 = 38.0;
const TEXT_TAB_ID: &str = "ocr";
const ERROR_TAB_ID: &str = "error";
const RESIZE_SAVE_DEBOUNCE: Duration = Duration::from_millis(400);
const MIN_DRAWER_ZOOM: f64 = 0.5;
const MAX_DRAWER_ZOOM: f64 = 1.5;
const DEFAULT_DRAWER_ZOOM: f64 = 1.0;

pub(crate) fn clamp_drawer_zoom(zoom: f64) -> f64 {
    if !zoom.is_finite() {
        return DEFAULT_DRAWER_ZOOM;
    }
    let clamped = zoom.clamp(MIN_DRAWER_ZOOM, MAX_DRAWER_ZOOM);
    (clamped * 20.0).round() / 20.0
}

#[derive(Debug, Clone, Default)]
struct TabMeta {
    url: Option<String>,
    homepage: Option<String>,
    pending_inject: Option<String>,
}

/// Pure drawer tab state machine, independent of Tauri so it is unit-testable.
#[derive(Debug, Default)]
pub(crate) struct DrawerModel {
    state: DrawerState,
    meta: HashMap<String, TabMeta>,
}

impl DrawerModel {
    pub fn snapshot(&self) -> DrawerState {
        self.state.clone()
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

    pub fn set_has_last_capture(&mut self, value: bool) {
        self.state.has_last_capture = value;
    }

    pub fn open_engine_tab(
        &mut self,
        engine_id: &EngineId,
        title: &str,
        homepage: &str,
        url: Option<&str>,
        pending_inject: Option<String>,
    ) -> String {
        let id = engine_id.0.clone();
        let tab_url = url.map(str::to_owned);
        if let Some(tab) = self.state.tabs.iter_mut().find(|t| t.id == id) {
            tab.title = title.to_owned();
            tab.status = TabStatus::Loading;
            tab.url = tab_url.clone();
        } else {
            self.state.tabs.push(DrawerTab {
                id: id.clone(),
                title: title.to_owned(),
                content: TabContent::Engine {
                    engine_id: engine_id.clone(),
                },
                status: TabStatus::Loading,
                url: tab_url.clone(),
            });
        }
        self.meta.insert(
            id.clone(),
            TabMeta {
                url: tab_url,
                homepage: Some(homepage.to_owned()),
                pending_inject,
            },
        );
        self.state.active = Some(id.clone());
        id
    }

    pub fn open_text_tab(
        &mut self,
        text: String,
        engine: String,
        languages: Vec<LanguageTag>,
        auto_copied: bool,
        missing_languages: Vec<LanguageTag>,
    ) {
        self.upsert_text_tab(
            TEXT_TAB_ID,
            "Текст (OCR)",
            TabContent::Text {
                text,
                engine,
                languages,
                auto_copied,
                missing_languages,
            },
            TabStatus::Ready,
        );
    }

    pub fn open_error_tab(&mut self, message: String) {
        self.upsert_text_tab(
            ERROR_TAB_ID,
            "Ошибка",
            TabContent::Text {
                text: message.clone(),
                engine: "Visual Search".into(),
                languages: Vec::new(),
                auto_copied: false,
                missing_languages: Vec::new(),
            },
            TabStatus::Error { message },
        );
    }

    fn upsert_text_tab(&mut self, id: &str, title: &str, content: TabContent, status: TabStatus) {
        if let Some(tab) = self.state.tabs.iter_mut().find(|t| t.id == id) {
            tab.title = title.to_owned();
            tab.content = content;
            tab.status = status;
            tab.url = None;
        } else {
            self.state.tabs.push(DrawerTab {
                id: id.to_owned(),
                title: title.to_owned(),
                content,
                status,
                url: None,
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
            && matches!(tab.status, TabStatus::Blocked { .. })
        {
            tab.status = TabStatus::Ready;
            return true;
        }
        false
    }

    pub fn mark_ready_if_loading(&mut self, id: &str) {
        if let Some(tab) = self.state.tabs.iter_mut().find(|t| t.id == id)
            && matches!(tab.status, TabStatus::Loading)
        {
            tab.status = TabStatus::Ready;
        }
    }

    pub fn take_pending_inject(&mut self, id: &str) -> Option<String> {
        self.meta.get_mut(id)?.pending_inject.take()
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
        || lower.contains("sorry")
    {
        return Some(BlockKind::Captcha);
    }
    None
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
    zoom: Mutex<f64>,
    resize_gen: AtomicU64,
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
        resize_gen: AtomicU64::new(0),
    });
    Ok(())
}

pub(crate) fn set_last_capture(app: &AppHandle, captured: Captured) {
    let Some(rt) = app.try_state::<DrawerRuntime>() else {
        return;
    };
    if let Ok(mut slot) = rt.last_capture.lock() {
        *slot = Some(captured);
    }
    if let Ok(mut model) = rt.model.lock() {
        model.set_has_last_capture(true);
    }
    emit_state(app);
}

pub(crate) fn clear_last_capture(app: &AppHandle) {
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
        let prev = model.snapshot().has_last_capture;
        model.set_has_last_capture(false);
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
        .ok_or_else(|| "Не найден монитор для панели результатов".to_owned())?;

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
        let _ = existing.show();
        let _ = existing.set_focus();
        return Ok(existing);
    }

    let window = WindowBuilder::new(app, DRAWER_WINDOW)
        .title("Visual Search")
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
                && let Some(rt) = app_for_events.try_state::<DrawerRuntime>()
            {
                let logical_w = ((f64::from(new_size.width) / scale).round() as u32)
                    .max(Settings::MIN_DRAWER_WIDTH);
                let generation = rt.resize_gen.fetch_add(1, Ordering::Relaxed) + 1;
                let h_save = app_for_events.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(RESIZE_SAVE_DEBOUNCE);
                    let matches = h_save
                        .try_state::<DrawerRuntime>()
                        .is_some_and(|rt| rt.resize_gen.load(Ordering::Relaxed) == generation);
                    if matches {
                        crate::settings_store::set_drawer_width(&h_save, logical_w);
                    }
                });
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
        let ui_h = if show_engine { chrome_h } else { inner.height };
        let _ = ui.set_bounds(Rect {
            position: LogicalPosition::new(0.0, 0.0).into(),
            size: LogicalSize::new(inner.width.max(1.0), ui_h.max(1.0)).into(),
        });
    }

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
        if let Ok(mut model) = rt.model.lock() {
            model.set_url(&id_load, url_str);
            match payload.event() {
                PageLoadEvent::Started => {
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
                        model.mark_ready_if_loading(&id_load);
                    }
                    inject_js = model.take_pending_inject(&id_load);
                }
            }
        }
        emit_state(&app_load);
        if let Some(script) = inject_js {
            let _ = wv.eval(&script);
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
    let current_zoom = rt.zoom.lock().map_or(DEFAULT_DRAWER_ZOOM, |z| *z);
    if (current_zoom - DEFAULT_DRAWER_ZOOM).abs() > 0.001 {
        let _ = wv.set_zoom(current_zoom);
    }
    Ok(wv)
}

/// Immediately shows the drawer tab in `Loading` state before slow HTTP uploads.
pub(crate) fn begin_engine_loading(
    app: &AppHandle,
    engine: &EngineSpec,
    near: &MonitorInfo,
) -> Result<(), String> {
    let (tx, rx) = mpsc::sync_channel(1);
    let app_h = app.clone();
    let engine = engine.clone();
    let near = near.clone();
    tauri::async_runtime::spawn(async move {
        let res = (|| -> Result<(), String> {
            ensure_drawer_window(&app_h, Some(&near))?;
            {
                let rt = app_h.state::<DrawerRuntime>();
                let mut model = rt.model.lock().map_err(|_| "drawer lock poisoned")?;
                model.open_engine_tab(&engine.id, &engine.name, &engine.homepage, None, None);
            }
            relayout(&app_h)?;
            emit_state(&app_h);
            Ok(())
        })();
        let _ = tx.send(res);
    });
    rx.recv()
        .map_err(|_| "Панель результатов завершилась неожиданно".to_owned())?
}

async fn open_engine_async(
    app: AppHandle,
    engine: EngineSpec,
    step: SearchStep,
    near: MonitorInfo,
) -> Result<(), String> {
    let (target_url, pending_inject) = match step {
        SearchStep::OpenUrl(u) | SearchStep::OpenHandoff(u) => (u, None),
        SearchStep::Inject { page_url, script } => (page_url, Some(script)),
    };
    let parsed = Url::parse(&target_url).map_err(|e| format!("Некорректный URL: {e}"))?;
    let window = ensure_drawer_window(&app, Some(&near))?;

    let tab_id = {
        let rt = app.state::<DrawerRuntime>();
        let mut model = rt.model.lock().map_err(|_| "drawer lock poisoned")?;
        model.open_engine_tab(
            &engine.id,
            &engine.name,
            &engine.homepage,
            Some(&target_url),
            pending_inject,
        )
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
    near: &MonitorInfo,
) -> Result<(), String> {
    let (tx, rx) = mpsc::sync_channel(1);
    let app_h = app.clone();
    let engine = engine.clone();
    let near = near.clone();
    tauri::async_runtime::spawn(async move {
        let res = open_engine_async(app_h, engine, step, near).await;
        let _ = tx.send(res);
    });
    rx.recv()
        .map_err(|_| "Панель результатов завершилась неожиданно".to_owned())?
}

/// Shows recognised text in the drawer's text tab.
#[allow(clippy::too_many_arguments)]
pub(crate) fn show_text(
    app: &AppHandle,
    text: String,
    engine: String,
    languages: Vec<LanguageTag>,
    auto_copied: bool,
    missing_languages: Vec<LanguageTag>,
    near: &MonitorInfo,
) -> Result<(), String> {
    let (tx, rx) = mpsc::sync_channel(1);
    let app_h = app.clone();
    let near = near.clone();
    tauri::async_runtime::spawn(async move {
        let res = (|| -> Result<(), String> {
            ensure_drawer_window(&app_h, Some(&near))?;
            {
                let rt = app_h.state::<DrawerRuntime>();
                let mut model = rt.model.lock().map_err(|_| "drawer lock poisoned")?;
                model.open_text_tab(text, engine, languages, auto_copied, missing_languages);
            }
            relayout(&app_h)?;
            emit_state(&app_h);
            Ok(())
        })();
        let _ = tx.send(res);
    });
    rx.recv()
        .map_err(|_| "Панель результатов завершилась неожиданно".to_owned())?
}

/// Shows an error to the user (drawer tab or, failing that, stderr).
pub(crate) fn show_error(app: &AppHandle, message: &str, near: Option<&MonitorInfo>) {
    eprintln!("visual-search: {message}");
    let app_h = app.clone();
    let msg = message.to_owned();
    let near = near.cloned();
    tauri::async_runtime::spawn(async move {
        if ensure_drawer_window(&app_h, near.as_ref()).is_ok() {
            if let Some(rt) = app_h.try_state::<DrawerRuntime>()
                && let Ok(mut model) = rt.model.lock()
            {
                model.open_error_tab(msg);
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
pub(crate) async fn drawer_run_action(app: AppHandle, action: ActionKind) -> Result<(), String> {
    let captured = app
        .try_state::<DrawerRuntime>()
        .and_then(|rt| rt.last_capture.lock().ok().and_then(|g| g.clone()))
        .ok_or_else(|| "Нет сохранённого фрагмента — выполните новый захват".to_owned())?;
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
    let engine_ids = rt.model.lock().map(|m| m.engine_ids()).unwrap_or_default();
    for id in engine_ids {
        if let Some(wv) = app.get_webview(&tab_webview_label(&id)) {
            let _ = wv.set_zoom(clamped);
        }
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
    fn drawer_model_opens_reuses_and_closes_tabs() {
        let mut model = DrawerModel::default();
        let yandex = EngineId("yandex".into());
        let bing = EngineId("bing".into());

        model.open_engine_tab(
            &yandex,
            "Яндекс",
            "https://yandex.ru/images/",
            Some("https://yandex.ru/images/search?cbir_id=1"),
            None,
        );
        assert_eq!(model.active_id(), Some("yandex"));
        assert!(model.active_shows_engine_webview());

        model.open_engine_tab(
            &bing,
            "Bing",
            "https://www.bing.com/visualsearch",
            Some("http://127.0.0.1:1234/abc"),
            Some("inject()".into()),
        );
        assert_eq!(model.snapshot().tabs.len(), 2);
        assert_eq!(model.active_id(), Some("bing"));
        assert_eq!(
            model.take_pending_inject("bing").as_deref(),
            Some("inject()")
        );
        assert!(model.take_pending_inject("bing").is_none());

        // Reopening yandex reuses the existing tab instead of duplicating.
        model.open_engine_tab(
            &yandex,
            "Яндекс",
            "https://yandex.ru/images/",
            Some("https://yandex.ru/images/search?cbir_id=2"),
            None,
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
        );
        assert_eq!(model.active_id(), Some("ocr"));
        assert!(!model.active_shows_engine_webview());

        model.open_error_tab("Сбой сети".into());
        assert_eq!(model.active_id(), Some("error"));
        assert!(matches!(
            &model.snapshot().tabs.last().unwrap().status,
            TabStatus::Error { message } if message == "Сбой сети"
        ));
    }

    #[test]
    fn tracks_last_capture_and_dismisses_block() {
        let mut model = DrawerModel::default();
        assert!(!model.snapshot().has_last_capture);
        model.set_has_last_capture(true);
        assert!(model.snapshot().has_last_capture);

        model.open_engine_tab(
            &EngineId("yandex".into()),
            "Яндекс",
            "https://yandex.ru/images/",
            Some("https://yandex.ru/showcaptcha"),
            None,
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
        assert_eq!(detect_block_title("Yandex Images"), None);
    }

    #[test]
    fn clamps_and_rounds_drawer_zoom() {
        assert_eq!(clamp_drawer_zoom(0.1), 0.5);
        assert_eq!(clamp_drawer_zoom(3.0), 1.5);
        assert_eq!(clamp_drawer_zoom(f64::NAN), 1.0);
        assert_eq!(clamp_drawer_zoom(0.81), 0.8);
        assert_eq!(clamp_drawer_zoom(1.0), 1.0);
    }
}
