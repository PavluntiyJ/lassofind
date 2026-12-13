//! Search dispatch without any GUI: everything here is testable headless.
//!
//! * [`handoff_server`] — one-shot pages on `127.0.0.1:<random>/<token>` that
//!   auto-submit the image to an engine (`form_post`). Spike S2.
//! * [`native`] — the app POSTs the image itself and builds the result URL
//!   (`native_post`, Yandex). Spike S2.
//! * [`plan`] — picks the strategy for an engine and a target (system browser
//!   or drawer) and returns what the shell has to open. Spikes S2/S3.

#![forbid(unsafe_code)]

pub mod handoff_server;
pub mod native;
pub mod plan;

#[derive(Debug, thiserror::Error)]
pub enum SearchError {
    #[error("engine {0} has no strategy usable for this target")]
    NoStrategy(String),
    #[error("network: {0}")]
    Network(String),
    #[error("engine response: {0}")]
    Response(String),
    #[error("blocked by the engine ({0})")]
    Blocked(String),
    #[error("handoff server: {0}")]
    Server(String),
    #[error(transparent)]
    Handoff(#[from] vs_core::handoff::HandoffError),
    #[error("not implemented yet")]
    NotImplemented,
}

pub type SearchResult<T> = Result<T, SearchError>;
