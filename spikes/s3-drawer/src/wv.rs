//! Drawer + webview helpers.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use tauri::webview::{NewWindowResponse, PageLoadEvent, WebviewBuilder};
use tauri::window::WindowBuilder;
use tauri::{
    AppHandle, LogicalPosition, LogicalSize, Manager, PhysicalPosition, PhysicalSize, Position,
    Rect, Size, Url, Webview, WebviewUrl, Window, WindowEvent, Wry,
};
use vs_core::engines::EngineRegistry;

use crate::util::log;

pub const DRAWER_W: f64 = 480.0;
pub const TAB_H: f64 = 44.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SwitchMode {
    HideShow,
    MoveOffscreen,
}

#[derive(Clone, Debug)]
pub struct Tab {
    pub id: String,
    pub name: String,
}

#[derive(Default)]
pub struct DrawerState {
    pub tabs: Vec<Tab>,
    pub active: String,
    pub mode: Option<SwitchMode>,
}

pub fn state() -> &'static Mutex<DrawerState> {
    static S: OnceLock<Mutex<DrawerState>> = OnceLock::new();
    S.get_or_init(Default::default)
}

/// Last URL / load state per webview label, filled by navigation callbacks.
pub fn last_url() -> &'static Mutex<HashMap<String, String>> {
    static S: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
    S.get_or_init(Default::default)
}

pub fn registry() -> Arc<EngineRegistry> {
    static R: OnceLock<Arc<EngineRegistry>> = OnceLock::new();
    R.get_or_init(|| Arc::new(EngineRegistry::bundled().expect("bundled registry"))).clone()
}

#[derive(Clone, Debug, Default)]
pub enum NewWinPolicy {
    /// No handler: Tauri/WebView2 default.
    #[default]
    Default,
    /// Deny and log (host would open the URL in the system browser).
    DenyExternal,
    /// Deny and navigate the same webview.
    DenySame,
}

#[derive(Clone, Default)]
pub struct Opts {
    pub init_script: Option<String>,
    pub data_dir: Option<PathBuf>,
    pub incognito: bool,
    pub https_scheme: bool,
    pub new_win: NewWinPolicy,
    pub engine: Option<String>,
    pub bg: Option<(u8, u8, u8)>,
}

pub fn builder(app: &AppHandle, label: &str, url: WebviewUrl, o: &Opts) -> WebviewBuilder<Wry> {
    let l = label.to_owned();
    let reg = registry();
    let engine = o.engine.clone();
    let mut b = WebviewBuilder::new(label, url).on_navigation({
        let l = l.clone();
        move |u: &Url| {
            let mut msg = format!("NAV[{l}] {}", short(u.as_str()));
            if let Some(spec) = engine.as_deref().and_then(|e| reg.get(e)) {
                if let Some(k) = spec.detect_block(u.as_str()) {
                    msg.push_str(&format!("  <<BLOCK MARKER {k:?}>>"));
                }
            }
            log(msg);
            last_url().lock().unwrap().insert(l.clone(), u.to_string());
            true
        }
    });
    b = b.on_page_load({
        let l = l.clone();
        move |_wv, p| {
            let ev = match p.event() {
                PageLoadEvent::Started => "started",
                PageLoadEvent::Finished => "finished",
            };
            log(format!("LOAD[{l}] {ev} {}", short(p.url().as_str())));
        }
    });
    b = b.on_document_title_changed({
        let l = l.clone();
        move |_wv, t| log(format!("TITLE[{l}] {t}"))
    });
    match o.new_win {
        NewWinPolicy::Default => {}
        NewWinPolicy::DenyExternal => {
            let l = l.clone();
            b = b.on_new_window(move |u, _f| {
                log(format!("NEWWIN[{l}] deny -> would open in system browser: {}", short(u.as_str())));
                NewWindowResponse::Deny
            });
        }
        NewWinPolicy::DenySame => {
            let l = l.clone();
            let app = app.clone();
            b = b.on_new_window(move |u, _f| {
                log(format!("NEWWIN[{l}] deny -> navigate same webview: {}", short(u.as_str())));
                let (app, l, u) = (app.clone(), l.clone(), u.clone());
                tauri::async_runtime::spawn(async move {
                    if let Some(w) = app.get_webview(&l) {
                        let _ = w.navigate(u);
                    }
                });
                NewWindowResponse::Deny
            });
        }
    }
    if let Some(s) = &o.init_script {
        b = b.initialization_script(s.clone());
    }
    if let Some(d) = &o.data_dir {
        b = b.data_directory(d.clone());
    }
    if o.incognito {
        b = b.incognito(true);
    }
    if o.https_scheme {
        b = b.use_https_scheme(true);
    }
    if let Ok(ua) = std::env::var("S3_UA") {
        b = b.user_agent(&ua);
    }
    if std::env::var("S3_NO_BG").is_ok() {
        return b;
    }
    let (r, g, bl) = o.bg.unwrap_or((24, 27, 34));
    b.background_color(tauri::window::Color(r, g, bl, 255))
}

pub fn short(u: &str) -> String {
    if u.len() > 220 {
        format!("{}…(+{})", &u[..220], u.len() - 220)
    } else {
        u.to_owned()
    }
}

// ---------------------------------------------------------------- JS ----

/// Evaluate JS and get the JSON-encoded result back (WebView2 ExecuteScript).
pub async fn exec_js(wv: &Webview, js: &str) -> Result<String, String> {
    use webview2_com::ExecuteScriptCompletedHandler;
    use windows::core::HSTRING;
    let (tx, rx) = tokio::sync::oneshot::channel::<Result<String, String>>();
    let tx = Mutex::new(Some(tx));
    let js = js.to_owned();
    wv.with_webview(move |w| unsafe {
        let core = match w.controller().CoreWebView2() {
            Ok(c) => c,
            Err(e) => {
                if let Some(tx) = tx.lock().unwrap().take() {
                    let _ = tx.send(Err(format!("CoreWebView2: {e}")));
                }
                return;
            }
        };
        let tx2 = Arc::new(Mutex::new(tx.lock().unwrap().take()));
        let tx3 = tx2.clone();
        let handler = ExecuteScriptCompletedHandler::create(Box::new(move |res, s| {
            if let Some(tx) = tx3.lock().unwrap().take() {
                let _ = tx.send(res.map(|_| s).map_err(|e| e.to_string()));
            }
            Ok(())
        }));
        if let Err(e) = core.ExecuteScript(&HSTRING::from(js), &handler) {
            if let Some(tx) = tx2.lock().unwrap().take() {
                let _ = tx.send(Err(format!("ExecuteScript: {e}")));
            }
        }
    })
    .map_err(|e| e.to_string())?;
    match tokio::time::timeout(Duration::from_secs(15), rx).await {
        // ExecuteScript JSON-encodes the result; unwrap plain strings for readability.
        Ok(Ok(r)) => r.map(|s| serde_json::from_str::<String>(&s).unwrap_or(s)),
        Ok(Err(_)) => Err("channel closed".into()),
        Err(_) => Err("timeout".into()),
    }
}

/// Chrome DevTools Protocol call (used for trusted mouse clicks).
pub async fn cdp(wv: &Webview, method: &str, params: &str) -> Result<String, String> {
    use webview2_com::CallDevToolsProtocolMethodCompletedHandler;
    use windows::core::HSTRING;
    let (tx, rx) = tokio::sync::oneshot::channel::<Result<String, String>>();
    let tx = Arc::new(Mutex::new(Some(tx)));
    let (m, p) = (method.to_owned(), params.to_owned());
    wv.with_webview(move |w| unsafe {
        let core = w.controller().CoreWebView2().expect("core");
        let tx3 = tx.clone();
        let handler = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |res, s| {
            if let Some(tx) = tx3.lock().unwrap().take() {
                let _ = tx.send(res.map(|_| s).map_err(|e| e.to_string()));
            }
            Ok(())
        }));
        if let Err(e) = core.CallDevToolsProtocolMethod(&HSTRING::from(m), &HSTRING::from(p), &handler) {
            if let Some(tx) = tx.lock().unwrap().take() {
                let _ = tx.send(Err(e.to_string()));
            }
        }
    })
    .map_err(|e| e.to_string())?;
    match tokio::time::timeout(Duration::from_secs(10), rx).await {
        Ok(Ok(r)) => r,
        _ => Err("cdp timeout".into()),
    }
}

/// Real (trusted) left click at CSS-pixel coordinates inside the webview.
pub async fn trusted_click(wv: &Webview, x: f64, y: f64) -> Result<(), String> {
    for (ty, extra) in [("mouseMoved", ""), ("mousePressed", r#","button":"left","clickCount":1"#), ("mouseReleased", r#","button":"left","clickCount":1"#)] {
        cdp(wv, "Input.dispatchMouseEvent", &format!(r#"{{"type":"{ty}","x":{x},"y":{y}{extra}}}"#)).await?;
    }
    Ok(())
}

// -------------------------------------------------------------- drawer ----

pub struct Placed {
    pub window: Window,
    pub scale: f64,
}

/// Right-most monitor, work area (excludes the taskbar).
pub fn target_rect(app: &AppHandle) -> Result<(PhysicalPosition<i32>, PhysicalSize<u32>, f64), String> {
    let mons = app.available_monitors().map_err(|e| e.to_string())?;
    for m in &mons {
        log(format!(
            "monitor {:?} pos={:?} size={:?} work={:?} scale={}",
            m.name(),
            m.position(),
            m.size(),
            m.work_area(),
            m.scale_factor()
        ));
    }
    let m = mons.iter().max_by_key(|m| m.position().x).ok_or("no monitors")?;
    let wa = m.work_area();
    let scale = m.scale_factor();
    let w = (DRAWER_W * scale).round() as u32;
    let x = wa.position.x + wa.size.width as i32 - w as i32;
    Ok((PhysicalPosition::new(x, wa.position.y), PhysicalSize::new(w, wa.size.height), scale))
}

pub async fn create_drawer(app: &AppHandle, decorated: bool, tabs: Vec<Tab>, mode: SwitchMode) -> Result<Placed, String> {
    let (pos, size, scale) = target_rect(app)?;
    let t = std::time::Instant::now();
    let window = WindowBuilder::new(app, "drawer")
        .title("S3 Drawer")
        .decorations(decorated)
        .always_on_top(true)
        .resizable(true)
        .visible(false)
        .build()
        .map_err(|e| e.to_string())?;
    window.set_position(Position::Physical(pos)).map_err(|e| e.to_string())?;
    // `inner_size` with decorations: set the *outer* size to the work-area rect so it docks flush.
    window.set_size(Size::Physical(size)).map_err(|e| e.to_string())?;
    window.show().map_err(|e| e.to_string())?;
    // Undecorated Windows 11 windows keep an invisible ~8 px resize frame: outer != inner.
    // Shift so the *inner* rect (where webviews live) sits flush at the monitor edge.
    if let (Ok(ip), Ok(op)) = (window.inner_position(), window.outer_position()) {
        let (dx, dy) = (ip.x - op.x, ip.y - op.y);
        log(format!("frame offset inner-outer = ({dx},{dy})"));
        window.set_position(Position::Physical(PhysicalPosition::new(pos.x - dx, pos.y - dy))).map_err(|e| e.to_string())?;
    }
    log(format!("window created+placed in {} ms (decorated={decorated}) outer={:?}@{:?} inner={:?}", t.elapsed().as_millis(), window.outer_size().ok(), window.outer_position().ok(), window.inner_size().ok()));

    {
        let mut s = state().lock().unwrap();
        s.tabs = tabs;
        s.mode = Some(mode);
    }
    let t = std::time::Instant::now();
    let (inner, _) = inner_logical(&window)?;
    let tabbar = WebviewBuilder::new("tabbar", WebviewUrl::App("index.html".into())).background_color(tauri::window::Color(24, 27, 34, 255));
    window
        .add_child(tabbar, LogicalPosition::new(0.0, 0.0), LogicalSize::new(inner.width, TAB_H))
        .map_err(|e| e.to_string())?;
    log(format!("tabbar webview created in {} ms", t.elapsed().as_millis()));

    // Keep the layout when the window is resized. Event handlers are sync: spawn.
    let app2 = app.clone();
    window.on_window_event(move |e| {
        if let WindowEvent::Resized(_) = e {
            let app = app2.clone();
            tauri::async_runtime::spawn(async move {
                let _ = layout(&app);
            });
        }
    });
    Ok(Placed { window, scale })
}

pub fn inner_logical(window: &Window) -> Result<(LogicalSize<f64>, f64), String> {
    let scale = window.scale_factor().map_err(|e| e.to_string())?;
    let phys = window.inner_size().map_err(|e| e.to_string())?;
    Ok((phys.to_logical::<f64>(scale), scale))
}

/// Positions every child webview from the current window size. Safe from async contexts.
pub fn layout(app: &AppHandle) -> Result<(), String> {
    let window = app.get_window("drawer").ok_or("no drawer window")?;
    let (inner, _) = inner_logical(&window)?;
    let st = state().lock().unwrap();
    let mode = st.mode.unwrap_or(SwitchMode::HideShow);
    if let Some(tb) = app.get_webview("tabbar") {
        tb.set_bounds(Rect {
            position: LogicalPosition::new(0.0, 0.0).into(),
            size: LogicalSize::new(inner.width, TAB_H).into(),
        })
        .map_err(|e| e.to_string())?;
    }
    for t in &st.tabs {
        let label = tab_label(&t.id);
        let Some(wv) = app.get_webview(&label) else { continue };
        let active = t.id == st.active;
        let (x, y) = if mode == SwitchMode::MoveOffscreen && !active { (-20000.0, TAB_H) } else { (0.0, TAB_H) };
        wv.set_bounds(Rect {
            position: LogicalPosition::new(x, y).into(),
            size: LogicalSize::new(inner.width, (inner.height - TAB_H).max(1.0)).into(),
        })
        .map_err(|e| e.to_string())?;
        if mode == SwitchMode::HideShow {
            if active { wv.show() } else { wv.hide() }.map_err(|e| e.to_string())?;
        } else {
            wv.show().map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

pub fn tab_label(id: &str) -> String {
    format!("tab-{id}")
}

/// Adds a content webview (as a child of the drawer) for tab `id`.
pub async fn add_tab_view(app: &AppHandle, id: &str, url: WebviewUrl, o: &Opts) -> Result<Webview, String> {
    let window = app.get_window("drawer").ok_or("no drawer")?;
    let (inner, _) = inner_logical(&window)?;
    let t = std::time::Instant::now();
    let b = builder(app, &tab_label(id), url, o);
    let wv = window
        .add_child(b, LogicalPosition::new(0.0, TAB_H), LogicalSize::new(inner.width, (inner.height - TAB_H).max(1.0)))
        .map_err(|e| e.to_string())?;
    log(format!("add_child[{id}] returned in {} ms", t.elapsed().as_millis()));
    Ok(wv)
}

pub async fn set_tabs_ui(app: &AppHandle) {
    let Some(tb) = app.get_webview("tabbar") else { return };
    for _ in 0..50 {
        if exec_js(&tb, "window.__ready===true").await.as_deref() == Ok("true") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let (tabs, active) = {
        let s = state().lock().unwrap();
        (s.tabs.clone(), s.active.clone())
    };
    let list: Vec<_> = tabs.iter().map(|t| serde_json::json!({"id": t.id, "name": t.name})).collect();
    let js = format!("setTabs({}, {})", serde_json::Value::Array(list), serde_json::json!(active));
    let _ = exec_js(&tb, &js).await;
}

pub async fn activate(app: &AppHandle, id: &str) -> Result<(), String> {
    let t = std::time::Instant::now();
    state().lock().unwrap().active = id.to_owned();
    layout(app)?;
    if let Some(tb) = app.get_webview("tabbar") {
        let _ = tb.eval(format!("setActive({})", serde_json::json!(id)));
    }
    if let Some(wv) = app.get_webview(&tab_label(id)) {
        let _ = wv.set_focus();
    }
    log(format!("activate[{id}] took {} ms", t.elapsed().as_millis()));
    Ok(())
}

#[tauri::command]
pub async fn switch_tab(app: AppHandle, id: String) -> Result<(), String> {
    log(format!("cmd switch_tab {id}"));
    activate(&app, &id).await
}

#[tauri::command]
pub async fn nav_action(app: AppHandle, action: String) -> Result<(), String> {
    let id = state().lock().unwrap().active.clone();
    let Some(wv) = app.get_webview(&tab_label(&id)) else { return Ok(()) };
    log(format!("cmd nav_action {action} on {id}"));
    match action.as_str() {
        "back" => wv.eval("history.back()").map_err(|e| e.to_string()),
        "forward" => wv.eval("history.forward()").map_err(|e| e.to_string()),
        "reload" => wv.eval("location.reload()").map_err(|e| e.to_string()),
        "external" => {
            let u = wv.url().map_err(|e| e.to_string())?;
            log(format!("would open externally: {}", short(u.as_str())));
            Ok(())
        }
        _ => Ok(()),
    }
}

pub fn drawer_rect(app: &AppHandle) -> Option<(i32, i32, u32, u32)> {
    let w = app.get_window("drawer")?;
    let p = w.inner_position().ok()?;
    let s = w.inner_size().ok()?;
    Some((p.x, p.y, s.width, s.height))
}

pub async fn snap(app: &AppHandle, name: &str) -> Option<image::RgbaImage> {
    let r = drawer_rect(app)?;
    let n = name.to_owned();
    tokio::task::spawn_blocking(move || crate::util::shot(r, &n)).await.ok().flatten()
}

/// Deliberately *sync* command that creates a child webview: expected to deadlock on Windows.
#[tauri::command]
pub fn sync_add(app: AppHandle) -> Result<(), String> {
    log("sync_add: entered (sync command, main thread)");
    let window = app.get_window("drawer").ok_or("no drawer")?;
    let b = WebviewBuilder::new("tab-sync", WebviewUrl::External(Url::parse("about:blank").unwrap()));
    let r = window.add_child(b, LogicalPosition::new(0.0, TAB_H), LogicalSize::new(100.0, 100.0)).map(|_| ());
    log(format!("sync_add: returned {r:?}"));
    r.map_err(|e| e.to_string())
}
