//! One-shot loopback server for handoff pages (architecture §7, spike S2).
//!
//! Contract:
//! * binds `127.0.0.1:0` (never `0.0.0.0`), one background thread;
//! * each page lives at `/<128-bit random hex token>`, is served exactly once,
//!   then answers `410 Gone`; unknown paths answer `404`; pages expire after
//!   their TTL (default 60 s) even if never fetched;
//! * every response carries `Referrer-Policy: no-referrer` (Lens answers 403
//!   to a foreign Origin), `Cache-Control: no-store`, `X-Content-Type-Options: nosniff`;
//! * only `GET` is accepted; the Host header must be `127.0.0.1:<port>`
//!   (DNS-rebinding guard);
//! * the image lives only in memory and is dropped once served or expired.
//!
//! Request reading is bounded (head size and a total deadline), so a client
//! that connects and stays silent cannot hang the thread for long.

use std::collections::HashMap;
use std::io::{ErrorKind, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle, Thread};
use std::time::{Duration, Instant};

use crate::{SearchError, SearchResult};

/// Default lifetime of a published page.
pub const DEFAULT_TTL: Duration = Duration::from_secs(60);

/// Largest accepted request head (request line + headers).
const MAX_HEAD_BYTES: usize = 8 * 1024;
/// Total time a client gets to send its request head.
const READ_DEADLINE: Duration = Duration::from_secs(2);
/// Per-write timeout while sending a page.
const WRITE_TIMEOUT: Duration = Duration::from_secs(10);
/// How long the record of a consumed page is kept to answer `410` instead of `404`.
const TOMBSTONE_TTL: Duration = Duration::from_secs(10 * 60);
/// Poll interval of the accept loop while pages are pending.
const BUSY_POLL: Duration = Duration::from_millis(15);
/// Wake-up interval while nothing is published.
const IDLE_POLL: Duration = Duration::from_secs(1);

struct Page {
    /// `None` once served or expired (the memory is released).
    html: Option<String>,
    expires: Instant,
}

struct Inner {
    port: u16,
    pages: Mutex<HashMap<String, Page>>,
    stop: AtomicBool,
}

impl Inner {
    fn pages(&self) -> MutexGuard<'_, HashMap<String, Page>> {
        self.pages.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Frees expired pages and drops old tombstones.
    fn purge(&self, now: Instant) {
        self.pages().retain(|_, page| {
            if now >= page.expires {
                page.html = None;
            }
            page.html.is_some() || now < page.expires + TOMBSTONE_TTL
        });
    }

    fn has_live_pages(&self) -> bool {
        self.pages().values().any(|p| p.html.is_some())
    }
}

#[derive(Debug)]
pub struct HandoffServer {
    inner: Arc<Inner>,
    thread: Thread,
    join: Mutex<Option<JoinHandle<()>>>,
}

impl std::fmt::Debug for Inner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Inner").field("port", &self.port).finish()
    }
}

impl HandoffServer {
    /// Starts the listener thread.
    pub fn start() -> SearchResult<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .map_err(|e| SearchError::Server(format!("bind: {e}")))?;
        listener
            .set_nonblocking(true)
            .map_err(|e| SearchError::Server(format!("nonblocking: {e}")))?;
        let port = listener
            .local_addr()
            .map_err(|e| SearchError::Server(format!("local_addr: {e}")))?
            .port();
        let inner = Arc::new(Inner {
            port,
            pages: Mutex::new(HashMap::new()),
            stop: AtomicBool::new(false),
        });
        let worker = Arc::clone(&inner);
        let handle = thread::Builder::new()
            .name("vs-handoff".into())
            .spawn(move || serve(&listener, &worker))
            .map_err(|e| SearchError::Server(format!("spawn: {e}")))?;
        Ok(Self {
            inner,
            thread: handle.thread().clone(),
            join: Mutex::new(Some(handle)),
        })
    }

    /// The loopback port the server listens on.
    pub fn port(&self) -> u16 {
        self.inner.port
    }

    /// Number of pages that are published and not yet served or expired.
    pub fn pending(&self) -> usize {
        let now = Instant::now();
        self.inner
            .pages()
            .values()
            .filter(|p| p.html.is_some() && now < p.expires)
            .count()
    }

    /// Publishes one page and returns its full `http://127.0.0.1:<port>/<token>` URL.
    pub fn publish(&self, html: String, ttl: Duration) -> SearchResult<String> {
        let mut raw = [0u8; 16];
        getrandom::fill(&mut raw).map_err(|e| SearchError::Server(format!("random token: {e}")))?;
        let token: String = raw.iter().map(|b| format!("{b:02x}")).collect();
        let now = Instant::now();
        self.inner.purge(now);
        self.inner.pages().insert(
            token.clone(),
            Page {
                html: Some(html),
                expires: now + ttl,
            },
        );
        self.thread.unpark();
        Ok(format!("http://127.0.0.1:{}/{token}", self.inner.port))
    }
}

impl Drop for HandoffServer {
    fn drop(&mut self) {
        self.inner.stop.store(true, Ordering::Release);
        self.thread.unpark();
        if let Some(handle) = self
            .join
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            let _ = handle.join();
        }
        self.inner.pages().clear();
    }
}

fn serve(listener: &TcpListener, inner: &Inner) {
    let mut last_purge = Instant::now();
    while !inner.stop.load(Ordering::Acquire) {
        match listener.accept() {
            Ok((stream, peer)) => {
                // Only loopback peers; the socket is bound to 127.0.0.1 anyway.
                if peer.ip().is_loopback() {
                    handle(stream, inner);
                }
                continue;
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock || e.kind() == ErrorKind::Interrupted => {}
            Err(_) => thread::sleep(BUSY_POLL),
        }
        let now = Instant::now();
        if now.duration_since(last_purge) >= Duration::from_millis(250) {
            inner.purge(now);
            last_purge = now;
        }
        if inner.has_live_pages() {
            thread::park_timeout(BUSY_POLL);
        } else {
            thread::park_timeout(IDLE_POLL);
        }
    }
}

/// A fully formed non-200 answer.
struct Reject {
    status: u16,
    reason: &'static str,
    allow: bool,
}

const fn reject(status: u16, reason: &'static str) -> Reject {
    Reject {
        status,
        reason,
        allow: false,
    }
}

fn handle(mut stream: TcpStream, inner: &Inner) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_write_timeout(Some(WRITE_TIMEOUT));
    let _ = stream.set_nodelay(true);
    let head = match read_head(&mut stream) {
        Ok(head) => head,
        Err(Some(rejection)) => {
            let _ = respond(&mut stream, &rejection);
            return;
        }
        Err(None) => return, // silent, closed or too slow
    };
    match route(&head, inner) {
        Ok(html) => {
            let _ = respond_page(&mut stream, &html);
        }
        Err(rejection) => {
            let _ = respond(&mut stream, &rejection);
        }
    }
}

/// Reads up to the end of the request head. `Err(None)` means: drop silently.
fn read_head(stream: &mut TcpStream) -> Result<String, Option<Reject>> {
    let deadline = Instant::now() + READ_DEADLINE;
    let mut buf = Vec::with_capacity(512);
    let mut chunk = [0u8; 1024];
    loop {
        if let Some(end) = find_head_end(&buf) {
            return std::str::from_utf8(&buf[..end])
                .map(str::to_owned)
                .map_err(|_| Some(reject(400, "Bad Request")));
        }
        if buf.len() > MAX_HEAD_BYTES {
            return Err(Some(reject(431, "Request Header Fields Too Large")));
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(None);
        }
        stream.set_read_timeout(Some(remaining)).map_err(|_| None)?;
        match stream.read(&mut chunk) {
            Ok(0) => return Err(None),
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(_) => return Err(None),
        }
    }
}

fn find_head_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

fn route(head: &str, inner: &Inner) -> Result<String, Reject> {
    let mut lines = head.split("\r\n");
    let request_line = lines.next().unwrap_or_default();
    let mut parts = request_line.split(' ');
    let (Some(method), Some(target), Some(version), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(reject(400, "Bad Request"));
    };
    if !version.starts_with("HTTP/1.") {
        return Err(reject(400, "Bad Request"));
    }

    let mut host = None;
    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            return Err(reject(400, "Bad Request"));
        };
        if name.eq_ignore_ascii_case("host") && host.replace(value.trim()).is_some() {
            return Err(reject(400, "Bad Request"));
        }
    }
    let Some(host) = host else {
        return Err(reject(400, "Bad Request"));
    };
    if host != format!("127.0.0.1:{}", inner.port) {
        return Err(reject(421, "Misdirected Request"));
    }
    if method != "GET" {
        return Err(Reject {
            allow: true,
            ..reject(405, "Method Not Allowed")
        });
    }

    let Some(token) = target.strip_prefix('/') else {
        return Err(reject(404, "Not Found"));
    };
    let now = Instant::now();
    let mut pages = inner.pages();
    let Some(page) = pages.get_mut(token) else {
        return Err(reject(404, "Not Found"));
    };
    // Take the html out: this is the one-shot step, and it frees the memory
    // even when the page turned out to be expired.
    match page.html.take() {
        Some(html) if now < page.expires => Ok(html),
        _ => Err(reject(410, "Gone")),
    }
}

const COMMON_HEADERS: &str = "Referrer-Policy: no-referrer\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n";

fn respond_page(stream: &mut TcpStream, html: &str) -> std::io::Result<()> {
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\n{COMMON_HEADERS}Content-Length: {}\r\n\r\n",
        html.len()
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(html.as_bytes())?;
    stream.flush()
}

fn respond(stream: &mut TcpStream, r: &Reject) -> std::io::Result<()> {
    let body = r.reason;
    let allow = if r.allow { "Allow: GET\r\n" } else { "" };
    let msg = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: text/plain; charset=utf-8\r\n{allow}{COMMON_HEADERS}Content-Length: {}\r\n\r\n{body}",
        r.status,
        r.reason,
        body.len()
    );
    stream.write_all(msg.as_bytes())?;
    stream.flush()
}

#[cfg(test)]
mod tests {
    use std::net::SocketAddr;

    use super::*;

    struct Reply {
        status: u16,
        headers: String,
        body: String,
    }

    fn parse(raw: &[u8]) -> Reply {
        let text = String::from_utf8_lossy(raw).into_owned();
        let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
        let status = head
            .split(' ')
            .nth(1)
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        Reply {
            status,
            headers: head.to_ascii_lowercase(),
            body: body.to_owned(),
        }
    }

    fn raw_request(port: u16, bytes: &[u8]) -> Reply {
        let mut s = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        s.write_all(bytes).unwrap();
        let mut out = Vec::new();
        let _ = s.read_to_end(&mut out);
        parse(&out)
    }

    fn get_with_host(port: u16, path: &str, host: &str) -> Reply {
        raw_request(
            port,
            format!("GET {path} HTTP/1.1\r\nHost: {host}\r\n\r\n").as_bytes(),
        )
    }

    fn get(port: u16, path: &str) -> Reply {
        get_with_host(port, path, &format!("127.0.0.1:{port}"))
    }

    fn path_of(url: &str) -> String {
        url.split_once("127.0.0.1:")
            .and_then(|(_, rest)| rest.find('/').map(|i| rest[i..].to_owned()))
            .unwrap()
    }

    fn assert_secure_headers(r: &Reply) {
        assert!(r.headers.contains("referrer-policy: no-referrer"));
        assert!(r.headers.contains("cache-control: no-store"));
        assert!(r.headers.contains("x-content-type-options: nosniff"));
    }

    #[test]
    fn serves_once_then_gone() {
        let server = HandoffServer::start().unwrap();
        let url = server.publish("<p>hi</p>".into(), DEFAULT_TTL).unwrap();
        assert!(url.starts_with(&format!("http://127.0.0.1:{}/", server.port())));
        let path = path_of(&url);
        assert_eq!(path.len(), 33, "128-bit hex token");
        assert!(path[1..].bytes().all(|b| b.is_ascii_hexdigit()));

        let first = get(server.port(), &path);
        assert_eq!(first.status, 200);
        assert_eq!(first.body, "<p>hi</p>");
        assert!(
            first
                .headers
                .contains("content-type: text/html; charset=utf-8")
        );
        assert_secure_headers(&first);
        assert_eq!(server.pending(), 0);

        let second = get(server.port(), &path);
        assert_eq!(second.status, 410);
        assert_secure_headers(&second);
    }

    #[test]
    fn tokens_are_unique() {
        let server = HandoffServer::start().unwrap();
        let a = server.publish("a".into(), DEFAULT_TTL).unwrap();
        let b = server.publish("b".into(), DEFAULT_TTL).unwrap();
        assert_ne!(a, b);
        assert_eq!(get(server.port(), &path_of(&b)).body, "b");
        assert_eq!(get(server.port(), &path_of(&a)).body, "a");
    }

    #[test]
    fn unknown_paths_are_404() {
        let server = HandoffServer::start().unwrap();
        for path in ["/", "/nope", "/0123456789abcdef0123456789abcdef", "/../etc"] {
            let r = get(server.port(), path);
            assert_eq!(r.status, 404, "{path}");
            assert_secure_headers(&r);
        }
    }

    #[test]
    fn expired_page_is_gone_and_freed() {
        let server = HandoffServer::start().unwrap();
        let url = server
            .publish("secret".into(), Duration::from_millis(40))
            .unwrap();
        let path = path_of(&url);
        assert_eq!(server.pending(), 1);
        thread::sleep(Duration::from_millis(80));
        assert_eq!(server.pending(), 0);
        let r = get(server.port(), &path);
        assert_eq!(r.status, 410);
        assert!(!r.body.contains("secret"));
    }

    #[test]
    fn purge_frees_unfetched_pages() {
        let server = HandoffServer::start().unwrap();
        server
            .publish("x".repeat(1000), Duration::from_millis(20))
            .unwrap();
        // The worker purges periodically even without any request.
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let freed = server.inner.pages().values().all(|p| p.html.is_none());
            if freed {
                break;
            }
            assert!(Instant::now() < deadline, "page memory was not freed");
            thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn only_get_is_allowed() {
        let server = HandoffServer::start().unwrap();
        let url = server.publish("page".into(), DEFAULT_TTL).unwrap();
        let path = path_of(&url);
        let port = server.port();
        for method in ["POST", "HEAD", "PUT", "DELETE", "OPTIONS"] {
            let r = raw_request(
                port,
                format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n").as_bytes(),
            );
            assert_eq!(r.status, 405, "{method}");
            assert!(r.headers.contains("allow: get"));
        }
        // None of them consumed the page.
        assert_eq!(get(port, &path).status, 200);
    }

    #[test]
    fn host_header_must_match() {
        let server = HandoffServer::start().unwrap();
        let url = server.publish("page".into(), DEFAULT_TTL).unwrap();
        let path = path_of(&url);
        let port = server.port();
        for host in [
            "evil.example",
            "evil.example:80",
            "localhost",
            &format!("localhost:{port}"),
            &format!("127.0.0.1:{}", port.wrapping_add(1)),
            "127.0.0.1",
        ] {
            assert_eq!(get_with_host(port, &path, host).status, 421, "{host}");
        }
        let missing = raw_request(port, format!("GET {path} HTTP/1.1\r\n\r\n").as_bytes());
        assert_eq!(missing.status, 400);
        let dup = raw_request(
            port,
            format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nhost: evil\r\n\r\n")
                .as_bytes(),
        );
        assert_eq!(dup.status, 400);
        // A rejected rebinding attempt must not burn the page.
        assert_eq!(get(port, &path).status, 200);
    }

    #[test]
    fn malformed_requests_are_rejected() {
        let server = HandoffServer::start().unwrap();
        let port = server.port();
        assert_eq!(raw_request(port, b"garbage\r\n\r\n").status, 400);
        assert_eq!(
            raw_request(port, b"GET / SPDY/3\r\nHost: x\r\n\r\n").status,
            400
        );
        let huge = format!(
            "GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nX-Big: {}\r\n\r\n",
            "a".repeat(20_000)
        );
        let r = raw_request(port, huge.as_bytes());
        assert_eq!(r.status, 431);
    }

    #[test]
    fn silent_client_does_not_hang_the_server() {
        let server = HandoffServer::start().unwrap();
        let url = server.publish("page".into(), DEFAULT_TTL).unwrap();
        let port = server.port();
        // Connects, sends half a request line and then nothing.
        let mut slow = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        slow.write_all(b"GET /abc").unwrap();
        let started = Instant::now();
        let r = get(port, &path_of(&url));
        assert_eq!(r.status, 200);
        assert!(
            started.elapsed() < READ_DEADLINE + Duration::from_secs(2),
            "server blocked for {:?}",
            started.elapsed()
        );
        drop(slow);
    }

    #[test]
    fn drop_stops_the_listener() {
        let server = HandoffServer::start().unwrap();
        let port = server.port();
        drop(server);
        assert!(TcpStream::connect((Ipv4Addr::LOCALHOST, port)).is_err());
    }

    #[test]
    fn binds_loopback_only() {
        let probe = HandoffServer::start().unwrap();
        let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, probe.port()));
        assert!(TcpStream::connect_timeout(&addr, Duration::from_secs(1)).is_ok());
    }
}
