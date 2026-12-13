//! Scripted experiments. Each one drives the drawer, logs, captures PNGs and exits.

use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine as _;
use image::{Rgba, RgbaImage};
use tauri::{AppHandle, LogicalSize, Manager, Size, Url, WebviewUrl};
use vs_core::handoff::{self, HandoffContext};
use vs_core::image_prep::{EncodedImage, encode_for_upload};

use crate::util::{self, Req, Resp, log, mem, px};
use crate::wv::{self, NewWinPolicy, Opts, SwitchMode, Tab, exec_js, registry};

const ENGINES: [(&str, &str); 3] = [("yandex", "Яндекс"), ("google_lens", "Google Lens"), ("bing", "Bing")];

fn tabs() -> Vec<Tab> {
    ENGINES.iter().map(|(id, n)| Tab { id: (*id).into(), name: (*n).into() }).collect()
}

pub async fn run(app: AppHandle, args: &[String]) -> Result<(), String> {
    let cmd = args.first().map_or("layout", String::as_str);
    let a = |i: usize| args.get(i).map(String::as_str);
    match cmd {
        "layout" => layout(&app, args.iter().any(|x| x == "--decorated")).await,
        "echo" => echo(&app).await,
        "handoff" => handoff(&app, a(1).ok_or("engine")?, a(2).ok_or("transport")?).await,
        "inject" => inject(&app, a(1).ok_or("engine")?, args).await,
        "nav" => nav(&app).await,
        "flash" => flash(&app).await,
        "deadlock" => deadlock(&app).await,
        "profile" => profile(&app, a(1).unwrap_or("first")).await,
        other => Err(format!("unknown scenario {other}")),
    }
}

// ------------------------------------------------------------ test image ----

/// Synthetic logo: big black blocky "VS" on white plus a red ring and a blue triangle.
pub fn test_image() -> RgbaImage {
    let (w, h) = (720u32, 480u32);
    let mut img = RgbaImage::from_pixel(w, h, Rgba([255, 255, 255, 255]));
    let black = Rgba([10, 10, 10, 255]);
    let mut rect = |x0: u32, y0: u32, x1: u32, y1: u32, c: Rgba<u8>| {
        for y in y0..y1.min(h) {
            for x in x0..x1.min(w) {
                img.put_pixel(x, y, c);
            }
        }
    };
    // "S" from five bars
    rect(60, 80, 220, 120, black);
    rect(60, 80, 100, 220, black);
    rect(60, 200, 220, 240, black);
    rect(180, 200, 220, 360, black);
    rect(60, 320, 220, 360, black);
    // "V" from thick diagonal
    for t in 0..280u32 {
        let x = 260 + t / 2;
        rect(x, 80 + t, x + 40, 80 + t + 2, black);
        let x2 = 540 - t / 2;
        rect(x2, 80 + t, x2 + 40, 80 + t + 2, black);
    }
    // ring
    for y in 0..h {
        for x in 0..w {
            let (dx, dy) = (x as f32 - 600.0, y as f32 - 120.0);
            let d = (dx * dx + dy * dy).sqrt();
            if (50.0..70.0).contains(&d) {
                img.put_pixel(x, y, Rgba([210, 30, 30, 255]));
            }
        }
    }
    // triangle
    for y in 380..460u32 {
        let half = (y - 380) as f32 * 0.9;
        for x in 0..w {
            if (x as f32 - 120.0).abs() <= half {
                img.put_pixel(x, y, Rgba([30, 60, 200, 255]));
            }
        }
    }
    img
}

fn encoded(engine: &str) -> Result<EncodedImage, String> {
    let reg = registry();
    let spec = reg.get(engine).ok_or("unknown engine")?;
    encode_for_upload(&test_image(), &spec.image).map_err(|e| e.to_string())
}

fn ctx() -> HandoffContext {
    HandoffContext {
        timestamp_ms: std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64),
        lang: "ru".into(),
    }
}

fn color_server() -> u16 {
    util::serve(
        0,
        Arc::new(|r: &Req| match r.path.as_str() {
            p if p.starts_with("/c/") => {
                let (name, hex) = match &p[3..] {
                    "yandex" => ("yandex", "#c0392b"),
                    "google_lens" => ("google_lens", "#2e8b3d"),
                    _ => ("bing", "#2a5bd7"),
                };
                Resp::html(format!("<title>{name}</title><body style='margin:0;background:{hex};color:#fff;font:700 40px sans-serif'><div style='padding:40px'>{name}</div>"))
            }
            _ => Resp::not_found(),
        }),
    )
}

async fn sleep(ms: u64) {
    tokio::time::sleep(Duration::from_millis(ms)).await;
}

// ------------------------------------------------------------- Q1 layout ----

async fn layout(app: &AppHandle, decorated: bool) -> Result<(), String> {
    let port = color_server();
    mem("baseline (no window)");
    let placed = wv::create_drawer(app, decorated, tabs(), SwitchMode::HideShow).await?;
    sleep(600).await;
    mem("window + tabbar webview");
    let scale = placed.scale;

    // Create the three engine webviews, timing each and sampling memory.
    for (i, (id, _)) in ENGINES.iter().enumerate() {
        let t = Instant::now();
        let url = WebviewUrl::External(Url::parse(&format!("http://127.0.0.1:{port}/c/{id}")).unwrap());
        wv::add_tab_view(app, id, url, &Opts::default()).await?;
        log(format!("webview #{} ({id}) created+layout in {} ms", i + 1, t.elapsed().as_millis()));
        sleep(1500).await;
        mem(&format!("after webview #{} ({id}) loaded", i + 1));
    }
    wv::state().lock().unwrap().active = "yandex".into();
    wv::layout(app)?;
    wv::set_tabs_ui(app).await;
    sleep(500).await;
    wv::snap(app, "layout-initial").await;

    // Tab switching, hide/show. Sample the content centre right after the call and 250 ms later.
    let expect = |id: &str| match id {
        "yandex" => [0xc0, 0x39, 0x2b],
        "google_lens" => [0x2e, 0x8b, 0x3d],
        _ => [0x2a, 0x5b, 0xd7],
    };
    let close = |a: [u8; 3], b: [u8; 3]| a.iter().zip(b).all(|(x, y)| (*x as i32 - y as i32).abs() < 12);
    for mode in [SwitchMode::HideShow, SwitchMode::MoveOffscreen] {
        wv::state().lock().unwrap().mode = Some(mode);
        wv::layout(app)?;
        log(format!("--- switch mode {mode:?}"));
        for id in ["google_lens", "bing", "yandex", "bing", "google_lens"] {
            let t = Instant::now();
            wv::activate(app, id).await?;
            let call_ms = t.elapsed().as_millis();
            let early = wv::snap(app, &format!("sw-{mode:?}-{id}-early")).await;
            sleep(250).await;
            let late = wv::snap(app, &format!("sw-{mode:?}-{id}-late")).await;
            let (cx, cy) = ((200.0 * scale) as u32, (400.0 * scale) as u32);
            let e = early.as_ref().map(|i| px(i, cx, cy));
            let l = late.as_ref().map(|i| px(i, cx, cy));
            log(format!(
                "SWITCH {mode:?} -> {id}: call={call_ms}ms early_px={e:?} ok={} late_px={l:?} ok={}",
                e.is_some_and(|p| close(p, expect(id))),
                l.is_some_and(|p| close(p, expect(id)))
            ));
        }
    }
    wv::state().lock().unwrap().mode = Some(SwitchMode::HideShow);
    wv::layout(app)?;
    wv::activate(app, "bing").await?;

    // Focus: which webview thinks it has focus after set_focus?
    for id in ["yandex", "bing"] {
        wv::activate(app, id).await?;
        sleep(300).await;
        for lab in ["tabbar", &wv::tab_label(id), &wv::tab_label("google_lens")] {
            if let Some(w) = app.get_webview(lab) {
                log(format!("FOCUS after activate({id}): {lab} document.hasFocus={:?}", exec_js(&w, "document.hasFocus()").await));
            }
        }
    }
    log(format!("window focused={:?}", placed.window.is_focused()));

    // Resize: wider and shorter, then back.
    let (_, _) = wv::inner_logical(&placed.window)?;
    let orig = placed.window.outer_size().map_err(|e| e.to_string())?;
    placed.window.set_size(Size::Logical(LogicalSize::new(640.0, 700.0))).map_err(|e| e.to_string())?;
    sleep(600).await;
    for lab in ["tabbar", "tab-bing", "tab-yandex"] {
        if let Some(w) = app.get_webview(lab) {
            log(format!("RESIZE bounds {lab}: {:?}", w.bounds().map(|b| (b.position, b.size))));
        }
    }
    log(format!("RESIZE window inner={:?}", placed.window.inner_size()));
    wv::snap(app, "layout-resized").await;
    placed.window.set_size(Size::Physical(orig)).map_err(|e| e.to_string())?;
    sleep(600).await;
    for lab in ["tabbar", "tab-bing"] {
        if let Some(w) = app.get_webview(lab) {
            log(format!("RESTORED bounds {lab}: {:?}", w.bounds().map(|b| (b.position, b.size))));
        }
    }
    wv::snap(app, "layout-restored").await;

    // Closing one webview frees memory?
    let t = Instant::now();
    if let Some(w) = app.get_webview("tab-google_lens") {
        w.close().map_err(|e| e.to_string())?;
    }
    log(format!("close webview took {} ms", t.elapsed().as_millis()));
    sleep(2500).await;
    mem("after closing google_lens webview");
    Ok(())
}

// -------------------------------------------------------------- Q2 echo ----

#[derive(Clone, Copy, Debug, PartialEq)]
enum Transport {
    Loopback,
    Scheme,
    Schemes,
    DocWrite,
    Data,
}

fn transport(s: &str) -> Result<Transport, String> {
    Ok(match s {
        "loopback" => Transport::Loopback,
        "scheme" => Transport::Scheme,
        "schemes" => Transport::Schemes,
        "docwrite" => Transport::DocWrite,
        "data" => Transport::Data,
        _ => return Err(format!("transport {s}")),
    })
}

/// Opens `html` in webview tab `id` using the given transport. Returns the webview.
async fn open_html(app: &AppHandle, id: &str, html: String, t: Transport, o: &Opts) -> Result<(), String> {
    let token: String = (0..16).map(|i| format!("{:02x}", (Instant::now().elapsed().subsec_nanos() as usize + i * 37) % 256)).collect::<String>() + &format!("{:x}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos());
    let existing = app.get_webview(&wv::tab_label(id));
    let nav = |url: String| -> Result<(), String> {
        let u = Url::parse(&url).map_err(|e| e.to_string())?;
        match &existing {
            Some(w) => w.navigate(u).map_err(|e| e.to_string()),
            None => Ok(()),
        }
    };
    match t {
        Transport::Loopback => {
            let port = util::serve_once(html, &token);
            let url = format!("http://127.0.0.1:{port}/{token}");
            if existing.is_some() {
                nav(url)?;
            } else {
                wv::add_tab_view(app, id, WebviewUrl::External(Url::parse(&url).unwrap()), o).await?;
            }
        }
        Transport::Scheme | Transport::Schemes => {
            crate::pages().lock().unwrap().insert(token.clone(), html);
            let url = if t == Transport::Scheme { format!("http://vsh.localhost/{token}") } else { format!("https://vsh.localhost/{token}") };
            if existing.is_some() {
                nav(url)?;
            } else {
                let mut o = o.clone();
                o.https_scheme = t == Transport::Schemes;
                wv::add_tab_view(app, id, WebviewUrl::External(Url::parse(&url).unwrap()), &o).await?;
            }
        }
        Transport::Data => {
            let b64 = base64::engine::general_purpose::STANDARD.encode(html);
            let url = format!("data:text/html;base64,{b64}");
            if existing.is_some() {
                nav(url)?;
            } else {
                wv::add_tab_view(app, id, WebviewUrl::External(Url::parse(&url).unwrap()), o).await?;
            }
        }
        Transport::DocWrite => {
            let w = match existing {
                Some(w) => {
                    w.navigate(Url::parse("about:blank").unwrap()).map_err(|e| e.to_string())?;
                    w
                }
                None => wv::add_tab_view(app, id, WebviewUrl::External(Url::parse("about:blank").unwrap()), o).await?,
            };
            sleep(700).await;
            let js = format!("document.open();document.write({});document.close();'written'", serde_json::to_string(&html).unwrap());
            log(format!("docwrite eval result: {:?}", exec_js(&w, &js).await));
        }
    }
    Ok(())
}

async fn echo(app: &AppHandle) -> Result<(), String> {
    let ep = util::echo_server();
    wv::create_drawer(app, false, tabs(), SwitchMode::HideShow).await?;
    wv::state().lock().unwrap().active = "yandex".into();
    let reg = registry();
    let spec = reg.get("yandex").unwrap();
    let image = encoded("yandex")?;
    let mut payload = handoff::form_post_payload(spec, &image, &ctx()).map_err(|e| e.to_string())?;
    log(format!("test image encoded: {}x{} {} bytes {}", image.width, image.height, image.bytes.len(), image.mime));
    for t in [Transport::Loopback, Transport::Scheme, Transport::Schemes, Transport::DocWrite] {
        payload.action = format!("http://127.0.0.1:{ep}/upload/{t:?}");
        // The shipped CSP only allows form-action https:; widen for the echo target only.
        let html = handoff::render_handoff_page(&payload).replace("form-action https:", "form-action *");
        log(format!("=== echo transport {t:?}"));
        // Fresh webview per transport: https custom scheme must be chosen at webview creation.
        if let Some(w) = app.get_webview("tab-yandex") {
            w.close().map_err(|e| e.to_string())?;
            sleep(600).await;
        }
        open_html(app, "yandex", html, t, &Opts::default()).await?;
        wv::layout(app)?;
        sleep(4500).await;
        if let Some(w) = app.get_webview("tab-yandex") {
            log(format!("ECHO-RESULT {t:?}: url={:?} title={:?}", w.url().map(|u| wv::short(u.as_str())), exec_js(&w, "document.title+' | origin='+location.origin").await));
        }
        wv::snap(app, &format!("echo-{t:?}")).await;
        // Back button after the POST: does the handoff page re-submit (re-upload)?
        if let Some(w) = app.get_webview("tab-yandex") {
            log(format!("BACK-TEST {t:?}: history.back() ..."));
            let _ = w.eval("history.back()");
            sleep(3500).await;
            log(format!("BACK-TEST {t:?}: now at {:?}", w.url().map(|u| wv::short(u.as_str()))));
        }
    }
    Ok(())
}

// --------------------------------------------------------- Q2 real handoff ----

async fn describe(app: &AppHandle, id: &str, engine: &str, tag: &str) {
    let Some(w) = app.get_webview(&wv::tab_label(id)) else { return };
    let url = w.url().map(|u| u.to_string()).unwrap_or_default();
    let reg = registry();
    let block = reg.get(engine).and_then(|s| s.detect_block(&url));
    let info = exec_js(
        &w,
        r#"JSON.stringify({title:document.title, host:location.host, text:(document.body?document.body.innerText:'').replace(/\s+/g,' ').slice(0,400), imgs:document.images.length, links:document.links.length})"#,
    )
    .await;
    log(format!("RESULT[{tag}] url={}\n    block_marker={block:?}\n    page={info:?}", wv::short(&url)));
}

async fn handoff(app: &AppHandle, engine: &str, t: &str) -> Result<(), String> {
    let t = transport(t)?;
    let reg = registry();
    let spec = reg.get(engine).ok_or("unknown engine")?;
    let image = encoded(engine)?;
    let payload = handoff::form_post_payload(spec, &image, &ctx()).map_err(|e| e.to_string())?;
    log(format!("image {}x{} {} bytes; action={}", image.width, image.height, image.bytes.len(), wv::short(&payload.action)));
    let html = handoff::render_handoff_page(&payload);
    wv::create_drawer(app, false, tabs(), SwitchMode::HideShow).await?;
    wv::state().lock().unwrap().active = engine.into();
    wv::set_tabs_ui(app).await;
    let o = Opts { engine: Some(engine.into()), ..Default::default() };
    let t0 = Instant::now();
    open_html(app, engine, html, t, &o).await?;
    wv::layout(app)?;
    mem("handoff: webview created");
    for step in 1..=4 {
        sleep(4000).await;
        describe(app, engine, engine, &format!("{engine}/{t:?} +{}s", step * 4)).await;
    }
    wv::snap(app, &format!("handoff-{engine}-{t:?}")).await;
    log(format!("handoff total observed {} s", t0.elapsed().as_secs()));
    mem("handoff: results loaded");
    Ok(())
}

// ----------------------------------------------------------- Q3 inject ----

async fn inject(app: &AppHandle, engine: &str, args: &[String]) -> Result<(), String> {
    let as_init = args.iter().any(|x| x == "--init");
    let reject_consent = args.iter().any(|x| x == "--reject-consent");
    let profile = args.iter().position(|x| x == "--profile").and_then(|i| args.get(i + 1)).cloned();
    let reg = registry();
    let spec = reg.get(engine).ok_or("unknown engine")?;
    let image = encoded(engine)?;
    let p = handoff::inject_payload(spec, &image, &ctx()).map_err(|e| e.to_string())?;
    let js = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/inject.js")).map_err(|e| e.to_string())?;
    let call = format!("({js})({})", serde_json::to_string(&p).unwrap());
    wv::create_drawer(app, false, tabs(), SwitchMode::HideShow).await?;
    wv::state().lock().unwrap().active = engine.into();
    wv::set_tabs_ui(app).await;
    let mut o = Opts { engine: Some(engine.into()), ..Default::default() };
    if let Some(p) = &profile {
        o.data_dir = Some(app.path().app_local_data_dir().map_err(|e| e.to_string())?.join("profiles").join(p));
    }
    if as_init {
        o.init_script = Some(format!("try{{ if (window.top===window) {{ {call}; }} }}catch(e){{}}"));
    }
    let url = WebviewUrl::External(Url::parse(&p.page_url).unwrap());
    log(format!("inject[{engine}] page_url={} init_script={as_init}", p.page_url));
    let t0 = Instant::now();
    let w = wv::add_tab_view(app, engine, url, &o).await?;
    wv::layout(app)?;

    let mut injected = false;
    let mut last = String::new();
    for i in 0..140 {
        sleep(200).await;
        let url = w.url().map(|u| u.to_string()).unwrap_or_default();
        if !as_init && !injected {
            // Post-load eval: run (idempotently) on every poll until the script reports success.
            let st = exec_js(&w, &format!("JSON.stringify(window.__vsInject||null)")).await.unwrap_or_default();
            if st == "null" || st.is_empty() {
                let r = exec_js(&w, &format!("JSON.stringify(({call}).state)")).await;
                if i % 10 == 0 {
                    log(format!("eval inject -> {r:?}"));
                }
            }
        }
        let st = exec_js(&w, "JSON.stringify(window.__vsInject?{s:window.__vsInject.state,d:window.__vsInject.detail,at:window.__vsInject.at}:null)").await.unwrap_or_default();
        if reject_consent && url.contains("consent.google.") && i % 10 == 5 {
            // Privacy-preserving choice on the cookie wall: "Reject all" (throwaway spike profile).
            let r = exec_js(&w, r#"(()=>{const b=[...document.querySelectorAll('button')].find(b=>/^(reject all|отклонить все)/i.test(b.innerText.trim()));if(b){b.click();return 'clicked '+b.innerText.trim()}return 'no reject button'})()"#).await;
            log(format!("consent wall: {r:?}"));
        }
        if i % 30 == 29 {
            let r = exec_js(&w, r#"JSON.stringify([...document.querySelectorAll('input[type=file]')].map(e=>({name:e.name,id:e.id,accept:e.accept,vis:e.offsetParent!==null,parent:e.parentElement&&e.parentElement.tagName+'.'+e.parentElement.className})))"#).await;
            log(format!("file inputs on page: {r:?}"));
        }
        let line = format!("{} | {}", wv::short(&url), st);
        if line != last {
            log(format!("INJECT[{engine}] +{}ms {line}", t0.elapsed().as_millis()));
            last = line;
        }
        if st.contains("injected") {
            injected = true;
        }
        if injected && !url.starts_with(&p.page_url) && i > 4 {
            // Navigated away from the upload page = probably results.
        }
        if t0.elapsed() > Duration::from_secs(28) {
            break;
        }
    }
    describe(app, engine, engine, &format!("{engine}/inject")).await;
    wv::snap(app, &format!("inject-{engine}{}", if as_init { "-init" } else { "" })).await;
    mem("inject: end");
    Ok(())
}

// -------------------------------------------------------------- Q4 nav ----

fn nav_server() -> u16 {
    util::serve(
        47832,
        Arc::new(|r: &Req| {
            let p = r.path.split('?').next().unwrap_or("");
            match p {
                "/nav/index" => Resp::html(
                    r##"<title>index</title><body style="font:20px sans-serif;margin:0">
<a id="blank" target="_blank" href="/nav/b?via=target_blank" style="position:absolute;left:20px;top:20px">A target=_blank</a>
<a id="noopener" target="_blank" rel="noopener" href="/nav/b?via=noopener" style="position:absolute;left:20px;top:80px">B _blank noopener</a>
<a id="winopen" href="#" onclick="window.open('/nav/b?via=window.open');return false" style="position:absolute;left:20px;top:140px">C window.open</a>
<a id="same" href="/nav/c?via=same" style="position:absolute;left:20px;top:200px">D same-frame</a>
<a id="cross" target="_blank" href="http://localhost:47832/nav/b?via=cross-origin" style="position:absolute;left:20px;top:260px">E _blank cross-origin host</a>"##,
                ),
                "/nav/b" => Resp::html(format!("<title>B {}</title><body>page B <code>{}</code><script>document.title='B opener='+(window.opener?'yes':'null')+' {}'</script>", r.path, r.path, r.path)),
                "/nav/c" => Resp::html("<title>C</title><body>page C <a id=next href='/nav/d'>to D</a>"),
                "/nav/d" => Resp::html("<title>D</title><body>page D"),
                _ => Resp::not_found(),
            }
        }),
    )
}

async fn click_el(w: &tauri::Webview, id: &str) -> Result<(), String> {
    let r = exec_js(w, &format!("(()=>{{const r=document.getElementById('{id}').getBoundingClientRect();return JSON.stringify([r.x+r.width/2,r.y+r.height/2])}})()")).await?;
    let v: Vec<f64> = serde_json::from_str(&r).map_err(|e| format!("{e}: {r}"))?;
    wv::trusted_click(w, v[0], v[1]).await
}

async fn nav(app: &AppHandle) -> Result<(), String> {
    nav_server();
    wv::create_drawer(app, false, tabs(), SwitchMode::HideShow).await?;
    wv::state().lock().unwrap().active = "yandex".into();
    let reg = registry();
    log(format!(
        "detect_block samples: yandex={:?} lens={:?} lens-consent={:?} bing={:?}",
        reg.get("yandex").unwrap().detect_block("https://yandex.ru/showcaptcha?cc=1"),
        reg.get("google_lens").unwrap().detect_block("https://www.google.com/sorry/index?continue=x"),
        reg.get("google_lens").unwrap().detect_block("https://consent.google.com/m?continue=x"),
        reg.get("bing").unwrap().detect_block("https://www.bing.com/images/search")
    ));

    for (policy, label) in [(NewWinPolicy::Default, "default"), (NewWinPolicy::DenyExternal, "deny-external"), (NewWinPolicy::DenySame, "deny-same")] {
        log(format!("######## policy {label}"));
        let id = "yandex";
        if let Some(w) = app.get_webview("tab-yandex") {
            w.close().map_err(|e| e.to_string())?;
            sleep(500).await;
        }
        let o = Opts { new_win: policy, engine: Some("yandex".into()), ..Default::default() };
        let w = wv::add_tab_view(app, id, WebviewUrl::External(Url::parse("http://127.0.0.1:47832/nav/index").unwrap()), &o).await?;
        wv::layout(app)?;
        sleep(1500).await;
        for el in ["blank", "noopener", "winopen", "cross"] {
            let before_urls = app.webview_windows().len();
            // A synthetic JS click (no user activation) vs a trusted click.
            click_el(&w, el).await?;
            sleep(1500).await;
            log(format!(
                "CLICK {label}/{el}: windows={} (was {before_urls}) tab-url={}",
                app.webview_windows().len(),
                w.url().map(|u| u.to_string()).unwrap_or_default()
            ));
            if let Ok(ws) = xcap::Window::all() {
                let mine: Vec<String> = ws
                    .iter()
                    .filter(|w| w.pid().ok() == Some(std::process::id()))
                    .map(|w| format!("{:?} {}x{}@{},{}", w.title().unwrap_or_default(), w.width().unwrap_or(0), w.height().unwrap_or(0), w.x().unwrap_or(0), w.y().unwrap_or(0)))
                    .collect();
                log(format!("   OS top-level windows of this process: {mine:?}"));
            }
            for (lab, win) in app.webview_windows() {
                if lab != "drawer" {
                    log(format!("   extra window {lab}: url={:?} title={:?}", win.url().map(|u| u.to_string()), win.title()));
                }
            }
            // back to the index if the same webview navigated
            if !w.url().map(|u| u.path() == "/nav/index").unwrap_or(false) {
                w.eval("history.back()").map_err(|e| e.to_string())?;
                sleep(1200).await;
            }
            // close extra windows
            for (lab, win) in app.webview_windows() {
                if lab != "drawer" && lab != "tabbar" && !lab.starts_with("tab-") {
                    let _ = win.close();
                }
            }
        }
        // back/forward
        click_el(&w, "same").await?;
        sleep(1000).await;
        log(format!("same-frame nav -> {}", w.url().map(|u| u.to_string()).unwrap_or_default()));
        click_el(&w, "next").await.ok();
        w.eval("document.getElementById('next')&&document.getElementById('next').click()").ok();
        sleep(1000).await;
        log(format!("-> {}", w.url().map(|u| u.to_string()).unwrap_or_default()));
        w.eval("history.back()").ok();
        sleep(800).await;
        log(format!("back -> {}", w.url().map(|u| u.to_string()).unwrap_or_default()));
        w.eval("history.back()").ok();
        sleep(800).await;
        log(format!("back -> {}", w.url().map(|u| u.to_string()).unwrap_or_default()));
        w.eval("history.forward()").ok();
        sleep(800).await;
        log(format!("forward -> {}", w.url().map(|u| u.to_string()).unwrap_or_default()));
    }
    Ok(())
}

// ----------------------------------------------------------- Q5 profile ----

async fn profile(app: &AppHandle, run: &str) -> Result<(), String> {
    let base = app.path().app_local_data_dir().map_err(|e| e.to_string())?;
    log(format!("app_local_data_dir = {}", base.display()));
    util::serve(
        47831,
        Arc::new(|r: &Req| {
            if r.path.starts_with("/prof") {
                Resp::html(
                    r#"<title>x</title><body><script>
const had_c=document.cookie, had_l=localStorage.getItem('vs');
if(!had_c) document.cookie='vs='+Math.random().toString(36).slice(2,8)+';max-age=86400;path=/';
if(!had_l) localStorage.setItem('vs','ls'+Math.random().toString(36).slice(2,8));
document.title='cookie_before=['+had_c+'] ls_before=['+had_l+'] cookie_now=['+document.cookie+']';
document.body.innerText=document.title;</script>"#,
                )
            } else {
                Resp::not_found()
            }
        }),
    );
    wv::create_drawer(app, false, tabs(), SwitchMode::HideShow).await?;
    wv::state().lock().unwrap().active = "yandex".into();
    let specs: Vec<(&str, Opts)> = vec![
        ("yandex", Opts { data_dir: Some(base.join("profiles").join("persist-a")), ..Default::default() }),
        ("google_lens", Opts { incognito: true, ..Default::default() }),
        ("bing", Opts { data_dir: Some(base.join("profiles").join("persist-b")), ..Default::default() }),
    ];
    mem(&format!("profile[{run}] before webviews"));
    for (id, o) in specs {
        let t = Instant::now();
        let url = WebviewUrl::External(Url::parse("http://127.0.0.1:47831/prof").unwrap());
        match wv::add_tab_view(app, id, url, &o).await {
            Ok(_) => log(format!("profile webview {id} (dir={:?}, incognito={}) created in {} ms", o.data_dir.as_ref().map(|d| d.display().to_string()), o.incognito, t.elapsed().as_millis())),
            Err(e) => log(format!("profile webview {id} FAILED: {e}")),
        }
        sleep(1500).await;
        mem(&format!("profile[{run}] after {id}"));
    }
    // Extra webview without data_directory (app default environment).
    let w = wv::add_tab_view(app, "default", WebviewUrl::External(Url::parse("http://127.0.0.1:47831/prof").unwrap()), &Opts::default()).await;
    log(format!("default-env webview: {:?}", w.as_ref().map(|_| "ok")));
    sleep(2000).await;
    for id in ["yandex", "google_lens", "bing", "default"] {
        if let Some(w) = app.get_webview(&wv::tab_label(id)) {
            log(format!("PROFILE[{run}] {id}: {:?}", exec_js(&w, "document.title").await));
        }
    }
    mem(&format!("profile[{run}] end"));
    Ok(())
}

// ------------------------------------------------------ flash / deadlock ----

/// Samples the content area while a slow page loads: is there a white flash before first paint?
async fn flash(app: &AppHandle) -> Result<(), String> {
    let port = util::serve(
        0,
        Arc::new(|_r: &Req| {
            std::thread::sleep(Duration::from_millis(1500));
            Resp::html("<title>slow</title><body style='margin:0;background:#2a5bd7'>slow page")
        }),
    );
    let bg = std::env::var("S3_NO_BG").is_err();
    log(format!("flash test, background_color set = {bg}"));
    let placed = wv::create_drawer(app, false, tabs(), SwitchMode::HideShow).await?;
    wv::state().lock().unwrap().active = "yandex".into();
    sleep(800).await;
    let url = WebviewUrl::External(Url::parse(&format!("http://127.0.0.1:{port}/")).unwrap());
    wv::add_tab_view(app, "yandex", url, &Opts::default()).await?;
    let t0 = Instant::now();
    let scale = placed.scale;
    for _ in 0..8 {
        if let Some(img) = wv::snap(app, "flash-tmp").await {
            let p = px(&img, (200.0 * scale) as u32, (400.0 * scale) as u32);
            log(format!("FLASH +{}ms content centre px = {p:?}", t0.elapsed().as_millis()));
        }
        sleep(250).await;
    }
    Ok(())
}

async fn deadlock(app: &AppHandle) -> Result<(), String> {
    wv::create_drawer(app, false, tabs(), SwitchMode::HideShow).await?;
    sleep(1500).await;
    let tb = app.get_webview("tabbar").ok_or("no tabbar")?;
    log("invoking sync add_child command from the tabbar webview");
    tb.eval("window.__TAURI__.core.invoke('sync_add').then(()=>1,()=>2)").map_err(|e| e.to_string())?;
    for i in 1..=8 {
        sleep(1000).await;
        log(format!("watchdog {i}s: webview tab-sync exists = {}", app.get_webview("tab-sync").is_some()));
    }
    Ok(())
}
