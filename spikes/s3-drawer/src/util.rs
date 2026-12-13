//! Logging, tiny HTTP server, memory sampling, screenshots.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

pub static T0: OnceLock<Instant> = OnceLock::new();
static LOG: Mutex<Option<std::fs::File>> = Mutex::new(None);

pub fn out_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("out")
}

pub fn init_log(name: &str) {
    T0.get_or_init(Instant::now);
    let _ = std::fs::create_dir_all(out_dir());
    let f = std::fs::File::create(out_dir().join(format!("{name}.log"))).ok();
    *LOG.lock().unwrap() = f;
}

pub fn log(msg: impl AsRef<str>) {
    let ms = T0.get().map_or(0, |t| t.elapsed().as_millis());
    let line = format!("[{ms:>6}ms] {}", msg.as_ref());
    println!("{line}");
    if let Some(f) = LOG.lock().unwrap().as_mut() {
        let _ = writeln!(f, "{line}");
    }
}

// ---------------------------------------------------------------- http ----

#[derive(Debug, Clone)]
pub struct Req {
    pub method: String,
    pub path: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Req {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

pub struct Resp {
    pub status: u16,
    pub ctype: &'static str,
    pub body: Vec<u8>,
}

impl Resp {
    pub fn html(s: impl Into<String>) -> Self {
        Self { status: 200, ctype: "text/html; charset=utf-8", body: s.into().into_bytes() }
    }
    pub fn not_found() -> Self {
        Self { status: 404, ctype: "text/plain", body: b"not found".to_vec() }
    }
}

fn read_req(s: &mut TcpStream) -> Option<Req> {
    s.set_read_timeout(Some(Duration::from_secs(10))).ok()?;
    let mut buf = Vec::new();
    let mut tmp = [0u8; 16384];
    let head_end = loop {
        if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break p;
        }
        let n = s.read(&mut tmp).ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&tmp[..n]);
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
    let mut lines = head.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let method = first.next()?.to_owned();
    let path = first.next()?.to_owned();
    let headers: Vec<(String, String)> = lines
        .filter_map(|l| l.split_once(':').map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned())))
        .collect();
    let len = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, v)| v.parse::<usize>().ok())
        .unwrap_or(0);
    let mut body = buf[head_end + 4..].to_vec();
    while body.len() < len.min(16 << 20) {
        let n = s.read(&mut tmp).ok()?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&tmp[..n]);
    }
    Some(Req { method, path, headers, body })
}

/// Starts a multi-request HTTP server on 127.0.0.1 (`port` 0 = any) and returns the port.
pub fn serve(port: u16, handler: Arc<dyn Fn(&Req) -> Resp + Send + Sync>) -> u16 {
    let l = TcpListener::bind(("127.0.0.1", port)).expect("bind loopback");
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for conn in l.incoming() {
            let Ok(mut s) = conn else { continue };
            let h = handler.clone();
            std::thread::spawn(move || {
                let Some(req) = read_req(&mut s) else { return };
                let r = h(&req);
                let head = format!(
                    "HTTP/1.1 {} X\r\nContent-Type: {}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
                    r.status,
                    r.ctype,
                    r.body.len()
                );
                let _ = s.write_all(head.as_bytes());
                let _ = s.write_all(&r.body);
            });
        }
    });
    port
}

/// One-shot page server: serves `html` once at `/<token>` (what the product would do).
pub fn serve_once(html: String, token: &str) -> u16 {
    let served = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let path = format!("/{token}");
    serve(
        0,
        Arc::new(move |r: &Req| {
            if r.path == path && !served.swap(true, std::sync::atomic::Ordering::SeqCst) {
                Resp::html(html.clone())
            } else {
                Resp::not_found()
            }
        }),
    )
}

/// Logs every request including the interesting headers.
pub fn echo_server() -> u16 {
    serve(
        0,
        Arc::new(|r: &Req| {
            let h = |n: &str| r.header(n).unwrap_or("-").to_owned();
            let body = String::from_utf8_lossy(&r.body[..r.body.len().min(2000)]).to_string();
            let parts: Vec<&str> = body
                .lines()
                .filter(|l| l.to_ascii_lowercase().starts_with("content-disposition"))
                .collect();
            log(format!(
                "ECHO {} {} origin={} referer={} sec-fetch-site={} sec-fetch-mode={} sec-fetch-dest={} ctype={} len={} parts={:?}",
                r.method,
                r.path,
                h("origin"),
                h("referer"),
                h("sec-fetch-site"),
                h("sec-fetch-mode"),
                h("sec-fetch-dest"),
                h("content-type").chars().take(40).collect::<String>(),
                r.body.len(),
                parts
            ));
            Resp::html("<title>echo ok</title><body style='background:#223;color:#fff'>echo ok")
        }),
    )
}

// ------------------------------------------------------------- memory ----

/// Sums working set / private bytes over all descendants of this process.
pub fn mem(tag: &str) -> String {
    let script = format!(
        r#"$root={pid}
$p=@{{}}; foreach($x in Get-CimInstance Win32_Process){{$p[[int]$x.ProcessId]=$x}}
$set=[System.Collections.Generic.HashSet[int]]::new(); [void]$set.Add($root)
$ch=$true; while($ch){{$ch=$false; foreach($x in @($p.Values)){{ if($set.Contains([int]$x.ParentProcessId) -and $set.Add([int]$x.ProcessId)){{$ch=$true}} }} }}
[void]$set.Remove($root)
$ws=0;$pv=0;$n=0;$br=0
foreach($i in $set){{ $q=Get-Process -Id $i -ErrorAction SilentlyContinue; if($q){{ $ws+=$q.WorkingSet64; $pv+=$q.PrivateMemorySize64; $n++ }}
  $c=$p[$i].CommandLine; if($c -and $c -match 'user-data-dir' -and $c -notmatch '--type='){{$br++}} }}
$me=Get-Process -Id $root
'main_ws={{0:N0}}MB wv2_procs={{1}} browser_procs={{2}} wv2_ws={{3:N0}}MB wv2_private={{4:N0}}MB' -f ($me.WorkingSet64/1MB),$n,$br,($ws/1MB),($pv/1MB)"#,
        pid = std::process::id()
    );
    let out = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .output();
    let s = match out {
        Ok(o) => String::from_utf8_lossy(&o.stdout).trim().to_owned(),
        Err(e) => format!("mem error: {e}"),
    };
    let line = format!("MEM[{tag}] {s}");
    log(&line);
    line
}

// --------------------------------------------------------- screenshots ----

/// Captures the screen region occupied by `rect` (physical px) and saves it as out/<name>.png.
/// Only the drawer region is cropped out and stored; the rest of the monitor is discarded.
pub fn shot(rect: (i32, i32, u32, u32), name: &str) -> Option<image::RgbaImage> {
    let (x, y, w, h) = rect;
    let mons = xcap::Monitor::all().ok()?;
    let mon = mons.into_iter().find(|m| {
        let (mx, my, mw, mh) = (m.x().unwrap_or(0), m.y().unwrap_or(0), m.width().unwrap_or(0) as i32, m.height().unwrap_or(0) as i32);
        x >= mx && x < mx + mw && y >= my && y < my + mh
    })?;
    let full = mon.capture_image().ok()?;
    let (mx, my) = (mon.x().ok()?, mon.y().ok()?);
    let cx = (x - mx).max(0) as u32;
    let cy = (y - my).max(0) as u32;
    let cw = w.min(full.width().saturating_sub(cx));
    let ch = h.min(full.height().saturating_sub(cy));
    let crop = image::imageops::crop_imm(&full, cx, cy, cw, ch).to_image();
    drop(full);
    crop.save(out_dir().join(format!("{name}.png"))).ok()?;
    Some(crop)
}

pub fn px(img: &image::RgbaImage, x: u32, y: u32) -> [u8; 3] {
    let p = img.get_pixel(x.min(img.width() - 1), y.min(img.height() - 1));
    [p[0], p[1], p[2]]
}

pub type Pages = Mutex<HashMap<String, String>>;
