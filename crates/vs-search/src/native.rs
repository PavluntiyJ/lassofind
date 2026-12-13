//! `native_post`: the app uploads the image itself over HTTPS (spike S2:
//! Yandex answers JSON with `cbir_id` in ~1.6 s; the result URL needs no cookies).

use vs_core::handoff::NativePostRequest;

use crate::SearchResult;

/// Something that can perform a [`NativePostRequest`] and return the raw
/// response. A trait so the planner is testable without network access.
pub trait NativePoster: Send + Sync {
    fn post(&self, request: &NativePostRequest) -> SearchResult<NativeResponse>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeResponse {
    pub status: u16,
    /// `Location` header for redirects.
    pub location: Option<String>,
    pub body: String,
}

/// HTTPS client (ureq, rustls) with a desktop User-Agent and a short timeout.
#[derive(Debug, Default)]
pub struct HttpPoster {
    _private: (),
}

impl NativePoster for HttpPoster {
    fn post(&self, _request: &NativePostRequest) -> SearchResult<NativeResponse> {
        Err(crate::SearchError::NotImplemented)
    }
}
