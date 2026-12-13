//! Spike S3: results drawer = undecorated always-on-top window with a tab-bar webview
//! plus one child webview per engine (Tauri 2 `unstable` multi-webview, WebView2).

mod scenarios;
mod util;
mod wv;

use std::sync::{Arc, Mutex, OnceLock};

use tauri::http::Response;
use util::{log, Pages};

pub static PAGES: OnceLock<Pages> = OnceLock::new();

pub fn pages() -> &'static Pages {
    PAGES.get_or_init(Default::default)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let name = args.first().cloned().unwrap_or_else(|| "layout".into());
    util::init_log(&format!("{}", args.join("_").replace(['/', '\\', ':'], "-")));
    log(format!("args: {args:?}"));

    let args = Arc::new(args);
    tauri::Builder::default()
        // Custom scheme transport for the handoff page (transport "scheme"/"schemes").
        .register_uri_scheme_protocol("vsh", |_ctx, request| {
            let path = request.uri().path().trim_start_matches('/').to_owned();
            let origin = request.headers().get("origin").and_then(|v| v.to_str().ok()).unwrap_or("-").to_owned();
            log(format!("vsh protocol request: {} {} origin={origin}", request.method(), request.uri()));
            match pages().lock().unwrap().get(&path) {
                Some(html) => Response::builder()
                    .header("Content-Type", "text/html; charset=utf-8")
                    .body(html.clone().into_bytes())
                    .unwrap(),
                None => Response::builder().status(404).body(Vec::new()).unwrap(),
            }
        })
        .invoke_handler(tauri::generate_handler![wv::switch_tab, wv::nav_action, wv::sync_add])
        .setup(move |app| {
            let h = app.handle().clone();
            let args = args.clone();
            tauri::async_runtime::spawn(async move {
                let res = scenarios::run(h.clone(), &args).await;
                if let Err(e) = res {
                    log(format!("SCENARIO ERROR {name}: {e}"));
                }
                log("exit");
                h.exit(0);
            });
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("tauri run");
}

#[allow(dead_code)]
static KEEP: Mutex<()> = Mutex::new(());
