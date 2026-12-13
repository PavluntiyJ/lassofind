//! Spike S2: does an auto-submitted form POST from http://127.0.0.1 reach
//! each engine's results page? And does Yandex accept a native POST?
//!
//!   cargo run --release -- serve            # prints one-shot URLs per engine
//!   cargo run --release -- native yandex    # native_post, prints result URL

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use image::{Rgba, RgbaImage};
use vs_core::engines::{EngineRegistry, NativeResponse};
use vs_core::handoff::{
    HandoffContext, form_post_payload, native_post_request, native_result_url, render_handoff_page,
};
use vs_core::image_prep::{EncodedImage, encode_for_upload};

/// Synthetic, non-personal test picture: a bold geometric "logo".
fn test_image() -> RgbaImage {
    let (w, h) = (640u32, 420u32);
    RgbaImage::from_fn(w, h, |x, y| {
        let (cx, cy) = (x as f32 - 320.0, y as f32 - 210.0);
        let r = (cx * cx + cy * cy).sqrt();
        if r < 120.0 {
            Rgba([230, 57, 70, 255]) // red disc
        } else if (x / 40 + y / 40) % 2 == 0 && r > 160.0 {
            Rgba([29, 53, 87, 255]) // navy checker ring
        } else {
            Rgba([241, 250, 238, 255])
        }
    })
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

fn token() -> String {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).expect("os rng");
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn encode(reg: &EngineRegistry, id: &str) -> EncodedImage {
    let engine = reg.get(id).expect("engine");
    encode_for_upload(&test_image(), &engine.image).expect("encode")
}

fn serve(reg: &EngineRegistry) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("addr").port();
    let tok = token();
    let ctx = HandoffContext { timestamp_ms: now_ms(), lang: "ru".into() };
    let mut pages: BTreeMap<String, String> = BTreeMap::new();
    for id in ["yandex", "google_lens", "bing", "saucenao"] {
        let engine = reg.get(id).expect("engine");
        let payload = form_post_payload(engine, &encode(reg, id), &ctx).expect("payload");
        let html = render_handoff_page(&payload);
        pages.insert(format!("/{tok}/{id}"), html.clone());
        // Variant with a referrer so we can see whether engines need one.
        pages.insert(
            format!("/{tok}/{id}-ref"),
            html.replace(r#"content="no-referrer""#, r#"content="strict-origin-when-cross-origin""#),
        );
        println!("http://127.0.0.1:{port}/{tok}/{id}");
    }
    let served = AtomicU64::new(0);
    for stream in listener.incoming().flatten() {
        let mut stream = stream;
        let mut reader = BufReader::new(stream.try_clone().expect("clone"));
        let mut request_line = String::new();
        if reader.read_line(&mut request_line).is_err() {
            continue;
        }
        // Drain headers.
        let mut line = String::new();
        while reader.read_line(&mut line).map(|n| n > 2).unwrap_or(false) {
            line.clear();
        }
        let path = request_line.split_whitespace().nth(1).unwrap_or("/").to_owned();
        // One-shot: each page is removed once served.
        let (status, body) = match pages.remove(&path) {
            Some(html) => ("200 OK", html),
            None => ("410 Gone", "gone".to_owned()),
        };
        let resp = format!(
            "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nX-Content-Type-Options: nosniff\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let _ = stream.write_all(resp.as_bytes());
        let n = served.fetch_add(1, Ordering::Relaxed) + 1;
        eprintln!("[{n}] {status} {path}");
    }
}

fn multipart(fields: &BTreeMap<String, String>, file_field: &str, filename: &str, mime: &str, bytes: &[u8]) -> (String, Vec<u8>) {
    let boundary = format!("----vs{}", token());
    let mut body = Vec::new();
    for (k, v) in fields {
        write!(body, "--{boundary}\r\nContent-Disposition: form-data; name=\"{k}\"\r\n\r\n{v}\r\n").ok();
    }
    write!(
        body,
        "--{boundary}\r\nContent-Disposition: form-data; name=\"{file_field}\"; filename=\"{filename}\"\r\nContent-Type: {mime}\r\n\r\n"
    )
    .ok();
    body.extend_from_slice(bytes);
    write!(body, "\r\n--{boundary}--\r\n").ok();
    (format!("multipart/form-data; boundary={boundary}"), body)
}

fn native(reg: &EngineRegistry, id: &str) {
    let engine = reg.get(id).expect("engine");
    let image = encode(reg, id);
    let ctx = HandoffContext { timestamp_ms: now_ms(), lang: "ru".into() };
    let req = native_post_request(engine, &image, &ctx).expect("strategy");
    let (content_type, body) = multipart(&req.fields, &req.file_field, &req.filename, &req.mime, &image.bytes);
    let follow = !matches!(req.response, NativeResponse::RedirectLocation);
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(if follow { 5 } else { 0 })
        .timeout_global(Some(Duration::from_secs(20)))
        .build()
        .into();
    let mut call = agent.post(&req.url).header("Content-Type", &content_type);
    for (k, v) in &req.headers {
        call = call.header(k, v);
    }
    let started = Instant::now();
    let mut resp = match call.send(&body[..]) {
        Ok(r) => r,
        Err(e) => {
            println!("request failed: {e}");
            return;
        }
    };
    let status = resp.status();
    let location = resp.headers().get("location").and_then(|v| v.to_str().ok()).map(str::to_owned);
    let mut raw = Vec::new();
    let _ = resp.body_mut().as_reader().take(4 << 20).read_to_end(&mut raw);
    println!("status {status} in {:?}, {} bytes, location {location:?}", started.elapsed(), raw.len());
    match native_result_url(&req.response, location.as_deref(), &raw) {
        Ok(url) => {
            let blocked = engine.detect_block(&url);
            println!("RESULT {url}\nblock marker: {blocked:?}");
        }
        Err(e) => {
            println!("could not build result url: {e}");
            println!("body head: {}", String::from_utf8_lossy(&raw[..raw.len().min(600)]));
        }
    }
}

fn main() {
    let reg = EngineRegistry::bundled().expect("registry");
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("serve") => serve(&reg),
        Some("native") => native(&reg, args.get(1).map_or("yandex", String::as_str)),
        _ => eprintln!("usage: s2-handoff serve | native <engine>"),
    }
}
