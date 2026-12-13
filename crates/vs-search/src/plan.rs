//! Strategy selection (architecture §7.3, spikes S2/S3).
//!
//! | Engine      | Browser                         | Drawer                          |
//! |-------------|---------------------------------|---------------------------------|
//! | Yandex      | native_post → URL (form_post)   | native_post → URL (form_post)   |
//! | Google Lens | form_post                       | inject_file_input, then form_post |
//! | Bing        | form_post                       | form_post (inject)              |
//! | SauceNAO    | form_post                       | form_post                       |
//! | TinEye      | — (no browser strategy)         | inject_file_input               |
//!
//! `url` strategies need the optional relay and are skipped in the MVP.
//! The system browser cannot run `inject_file_input`.

use vs_core::engines::EngineSpec;
use vs_core::handoff::HandoffContext;
use vs_core::image_prep::EncodedImage;

use crate::SearchResult;
use crate::handoff_server::HandoffServer;
use crate::native::NativePoster;

/// Where the results will be shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Browser,
    Drawer,
}

/// What the shell must do to show results.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SearchStep {
    /// Open this `https` results URL.
    OpenUrl(String),
    /// Open this one-shot loopback page; it auto-submits the image.
    OpenHandoff(String),
    /// Drawer only: load `page_url`, then evaluate `script`
    /// (`shared/handoff/inject.js` applied to the payload).
    Inject { page_url: String, script: String },
}

/// Runs the engine's strategies in order for `target`, falling through to
/// the next one when a strategy is not applicable or fails.
pub fn plan(
    _engine: &EngineSpec,
    _target: Target,
    _image: &EncodedImage,
    _ctx: &HandoffContext,
    _server: &HandoffServer,
    _native: &dyn NativePoster,
) -> SearchResult<SearchStep> {
    Err(crate::SearchError::NotImplemented)
}
