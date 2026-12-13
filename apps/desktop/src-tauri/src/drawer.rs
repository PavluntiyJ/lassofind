//! Results drawer (spike S3): undecorated window docked to the right edge of
//! the work area, a UI child webview (tab bar, text tab) and one lazily created
//! child webview per engine tab; shared persistent profile; `on_new_window`
//! always handled; block detection by URL markers and document title probes.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, mpsc};

use tauri::webview::{NewWindowResponse, PageLoadEvent, WebviewBuilder};
use tauri::window::WindowBuilder;
use tauri::{
    AppHandle, Emitter, LogicalPosition, LogicalSize, Manager, PhysicalPosition, PhysicalSize,
    Position, Rect, Size, Url, Webview, WebviewUrl, Window, WindowEvent,
};
use tauri_plugin_opener::OpenerExt;
use vs_core::actions::{DrawerState, DrawerTab, TabContent, TabStatus};
use vs_core::engines::{BlockKind, EngineId, EngineSpec};
use vs_core::geometry::MonitorInfo;
use vs_core::settings::WebviewProfile;
use vs_search::plan::SearchStep;

const DRAWER_WINDOW: &str = "drawer";
const DRAWER_UI_WEBVIEW: &str = "drawer-ui";
const DRAWER_WIDTH_LOGICAL: f64 = 500.0;
const TAB_BAR_HEIGHT: f64 = 48.0;
const TEXT_TAB_ID: &str = "ocr";
const ERROR_TAB_ID: &str = "error";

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

    pub fn active_is_engine(&self) -> bool {
        let Some(active) = self.state.active.as_deref() else {
            return false;
        };
        self.state
            .tabs
            .iter()
            .find(|t| t.id == active)
            .is_some_and(|t| matches!(t.content, TabContent::Engine { .. }))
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

    pub fn open_engine_tab(
        &mut self,
        engine_id: &EngineId,
        title: &str,
        homepage: &str,
        url: &str,
        pending_inject: Option<String>,
    ) -> String {
        let id = engine_id.0.clone();
        if let Some(tab) = self.state.tabs.iter_mut().find(|t| t.id == id) {
            tab.title = title.to_owned();
            tab.status = TabStatus::Loading;
        } else {
            self.state.tabs.push(DrawerTab {
                id: id.clone(),
                title: title.to_owned(),
                content: TabContent::Engine {
                    engine_id: engine_id.clone(),
                },
                status: TabStatus::Loading,
            });
        }
        self.meta.insert(
            id.clone(),
            TabMeta {
                url: Some(url.to_owned()),
                homepage: Some(homepage.to_owned()),
                pending_inject,
            },
        );
        self.state.active = Some(id.clone());
        id
    }

    pub fn open_text_tab(&mut self, text: String, engine: String) {
        self.upsert_text_tab(
            TEXT_TAB_ID,
            "Текст (OCR)",
            TabContent::Text { text, engine },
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
            },
            TabStatus::Error { message },
        );
    }

    fn upsert_text_tab(&mut self, id: &str, title: &str, content: TabContent, status: TabStatus) {
        if let Some(tab) = self.state.tabs.iter_mut().find(|t| t.id == id) {
            tab.title = title.to_owned();
            tab.content = content;
            tab.status = status;
        } else {
            self.state.tabs.push(DrawerTab {
                id: id.to_owned(),
                title: title.to_owned(),
                content,
                status,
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

    /// Closes `id`; returns whether it was an engine tab (caller destroys its webview).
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
        self.meta.entry(id.to_owned()).or_default().url = Some(url);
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
    });
    Ok(())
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
    let width = ((DRAWER_WIDTH_LOGICAL * scale).round() as u32).min(wa.size.width);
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
    if let Some(existing) = app.get_window(DRAWER_WINDOW) {
        dock_window(&existing, pos, size);
        let _ = existing.show();
        let _ = existing.set_focus();
        return Ok(existing);
    }

    let window = WindowBuilder::new(app, DRAWER_WINDOW)
        .title("Visual Search")
        .decorations(false)
        .always_on_top(true)
        .resizable(true)
        .visible(false)
        .build()
        .map_err(|e| e.to_string())?;

    dock_window(&window, pos, size);
    let _ = window.show();
    let _ = window.set_focus();

    let inner = inner_logical_size(&window)?;
    let ui_builder = WebviewBuilder::new(DRAWER_UI_WEBVIEW, WebviewUrl::App("drawer.html".into()))
        .background_color(tauri::window::Color(15, 17, 21, 255));
    window
        .add_child(
            ui_builder,
            LogicalPosition::new(0.0, 0.0),
            LogicalSize::new(inner.width.max(1.0), inner.height.max(1.0)),
        )
        .map_err(|e| format!("drawer-ui add_child: {e}"))?;

    let app_for_events = app.clone();
    window.on_window_event(move |event| match event {
        WindowEvent::Resized(_) => {
            let h = app_for_events.clone();
            tauri::async_runtime::spawn(async move {
                let _ = relayout(&h);
            });
        }
        WindowEvent::CloseRequested { api, .. } => {
            api.prevent_close();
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
    let (active_id, is_engine, engine_ids) = {
        let model = rt.model.lock().map_err(|_| "drawer lock poisoned")?;
        (
            model.active_id().map(str::to_owned),
            model.active_is_engine(),
            model.engine_ids(),
        )
    };

    if let Some(ui) = app.get_webview(DRAWER_UI_WEBVIEW) {
        let ui_h = if is_engine {
            TAB_BAR_HEIGHT.min(inner.height)
        } else {
            inner.height
        };
        let _ = ui.set_bounds(Rect {
            position: LogicalPosition::new(0.0, 0.0).into(),
            size: LogicalSize::new(inner.width.max(1.0), ui_h.max(1.0)).into(),
        });
    }

    let content_h = (inner.height - TAB_BAR_HEIGHT).max(1.0);
    for id in engine_ids {
        let Some(wv) = app.get_webview(&tab_webview_label(&id)) else {
            continue;
        };
        let show = is_engine && active_id.as_deref() == Some(id.as_str());
        if show {
            let _ = wv.set_bounds(Rect {
                position: LogicalPosition::new(0.0, TAB_BAR_HEIGHT).into(),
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
    let content_h = (inner.height - TAB_BAR_HEIGHT).max(1.0);

    let settings = crate::settings_store::current(app);
    let rt = app.state::<DrawerRuntime>();
    let mut builder = WebviewBuilder::new(&label, WebviewUrl::External(initial_url))
        .background_color(tauri::window::Color(20, 23, 30, 255));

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

    let app_load = app.clone();
    let id_load = tab_id.clone();
    builder = builder.on_page_load(move |wv, payload| {
        let Some(rt) = app_load.try_state::<DrawerRuntime>() else {
            return;
        };
        let mut inject_js = None;
        if let Ok(mut model) = rt.model.lock() {
            model.set_url(&id_load, payload.url().to_string());
            match payload.event() {
                PageLoadEvent::Started => {
                    model.set_status(&id_load, TabStatus::Loading);
                }
                PageLoadEvent::Finished => {
                    model.mark_ready_if_loading(&id_load);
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

    window
        .add_child(
            builder,
            LogicalPosition::new(0.0, TAB_BAR_HEIGHT),
            LogicalSize::new(inner.width.max(1.0), content_h),
        )
        .map_err(|e| format!("engine webview add_child: {e}"))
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
            &target_url,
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
pub(crate) fn show_text(
    app: &AppHandle,
    text: String,
    engine: String,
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
                model.open_text_tab(text, engine);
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
    if let Some(w) = app.get_window(DRAWER_WINDOW) {
        let _ = w.hide();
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
            "https://yandex.ru/images/search?cbir_id=1",
            None,
        );
        assert_eq!(model.active_id(), Some("yandex"));
        assert!(model.active_is_engine());

        model.open_engine_tab(
            &bing,
            "Bing",
            "https://www.bing.com/visualsearch",
            "http://127.0.0.1:1234/abc",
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
            "https://yandex.ru/images/search?cbir_id=2",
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
        model.open_text_tab("Привет".into(), "windows-media-ocr".into());
        assert_eq!(model.active_id(), Some("ocr"));
        assert!(!model.active_is_engine());

        model.open_error_tab("Сбой сети".into());
        assert_eq!(model.active_id(), Some("error"));
        assert!(matches!(
            &model.snapshot().tabs.last().unwrap().status,
            TabStatus::Error { message } if message == "Сбой сети"
        ));
    }

    #[test]
    fn external_url_prefers_last_http_url_then_homepage() {
        let mut model = DrawerModel::default();
        model.open_engine_tab(
            &EngineId("bing".into()),
            "Bing",
            "https://www.bing.com/visualsearch",
            "about:blank",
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
        assert_eq!(
            detect_block_title("Just a moment..."),
            Some(BlockKind::Captcha)
        );
        assert_eq!(detect_block_title("Яндекс Картинки"), None);
    }
}
