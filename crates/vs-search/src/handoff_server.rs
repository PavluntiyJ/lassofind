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

use std::time::Duration;

use crate::SearchResult;

/// Default lifetime of a published page.
pub const DEFAULT_TTL: Duration = Duration::from_secs(60);

#[derive(Debug)]
pub struct HandoffServer {
    _private: (),
}

impl HandoffServer {
    /// Starts the listener thread.
    pub fn start() -> SearchResult<Self> {
        Err(crate::SearchError::NotImplemented)
    }

    /// Publishes one page and returns its full `http://127.0.0.1:<port>/<token>` URL.
    pub fn publish(&self, _html: String, _ttl: Duration) -> SearchResult<String> {
        Err(crate::SearchError::NotImplemented)
    }
}
