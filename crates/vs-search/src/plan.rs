//! Strategy selection (architecture §7.3, spikes S2/S3).
//!
//! | Engine      | Browser                         | Drawer                            |
//! |-------------|---------------------------------|-----------------------------------|
//! | Yandex      | native_post → URL (form_post)   | native_post → URL (form_post)     |
//! | Google Lens | form_post                       | inject_file_input, then form_post |
//! | Bing        | form_post                       | form_post (inject)                |
//! | SauceNAO    | form_post                       | form_post                         |
//! | TinEye      | — (no browser strategy)         | inject_file_input                 |
//!
//! `url` strategies need the optional relay and are skipped in the MVP.
//! The system browser cannot run `inject_file_input`.

use vs_core::engines::{EngineSpec, Strategy};
use vs_core::handoff::{
    HandoffContext, form_post_payload, inject_payload, native_post_request, native_result_url,
    render_handoff_page, render_inject_script,
};
use vs_core::image_prep::EncodedImage;

use crate::handoff_server::{DEFAULT_TTL, HandoffServer};
use crate::native::NativePoster;
use crate::{SearchError, SearchResult};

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
    /// (`shared/handoff/inject.js` applied to the payload) on a page of `hosts`.
    Inject {
        page_url: String,
        hosts: Vec<String>,
        script: String,
    },
}

fn ordered_strategies(engine: &EngineSpec, target: Target) -> Vec<&Strategy> {
    let mut list: Vec<&Strategy> = engine.strategies.iter().collect();
    if target == Target::Drawer
        && let Some(preferred) = engine.drawer_first
    {
        list.sort_by_key(|s| u8::from(s.kind() != preferred));
    }
    list
}

/// Runs the engine's strategies in order for `target`, falling through to
/// the next one when a strategy is not applicable or fails.
pub fn plan(
    engine: &EngineSpec,
    target: Target,
    image: &EncodedImage,
    ctx: &HandoffContext,
    server: &HandoffServer,
    native: &dyn NativePoster,
) -> SearchResult<SearchStep> {
    let mut last_err: Option<SearchError> = None;

    for strategy in ordered_strategies(engine, target) {
        match strategy {
            Strategy::Url(_) => {}
            Strategy::InjectFileInput(_) => {
                if target == Target::Browser {
                    continue;
                }
                let payload = inject_payload(engine, image, ctx)?;
                let script = render_inject_script(&payload);
                return Ok(SearchStep::Inject {
                    page_url: payload.page_url,
                    hosts: payload.hosts,
                    script,
                });
            }
            Strategy::NativePost(_) => {
                let req = native_post_request(engine, image, ctx)?;
                let resp = match native.post(&req, &image.bytes) {
                    Ok(r) => r,
                    Err(err) => {
                        last_err = Some(err);
                        continue;
                    }
                };
                if resp.status >= 400 {
                    last_err = Some(SearchError::Response(format!(
                        "HTTP {} from {}",
                        resp.status, engine.name
                    )));
                    continue;
                }
                let url = match native_result_url(
                    &req.response,
                    resp.location.as_deref(),
                    resp.body.as_bytes(),
                ) {
                    Ok(u) => u,
                    Err(err) => {
                        if let Some(kind) = resp
                            .location
                            .as_deref()
                            .and_then(|loc| engine.detect_block(loc))
                            .or_else(|| engine.detect_block(&resp.body))
                        {
                            last_err = Some(SearchError::Blocked(format!("{kind:?}")));
                        } else {
                            last_err = Some(err.into());
                        }
                        continue;
                    }
                };
                if let Some(kind) = engine.detect_block(&url) {
                    last_err = Some(SearchError::Blocked(format!("{kind:?}")));
                    continue;
                }
                return Ok(SearchStep::OpenUrl(url));
            }
            Strategy::FormPost(_) => {
                let payload = form_post_payload(engine, image, ctx)?;
                let html = render_handoff_page(&payload);
                let url = server.publish(html, DEFAULT_TTL)?;
                return Ok(SearchStep::OpenHandoff(url));
            }
        }
    }

    Err(last_err.unwrap_or_else(|| SearchError::NoStrategy(engine.id.0.clone())))
}

#[cfg(test)]
mod tests {
    use vs_core::engines::EngineRegistry;
    use vs_core::handoff::NativePostRequest;

    use super::*;
    use crate::native::NativeResponse;

    struct StubPoster {
        reply: fn() -> SearchResult<NativeResponse>,
    }

    impl NativePoster for StubPoster {
        fn post(
            &self,
            _request: &NativePostRequest,
            _image_bytes: &[u8],
        ) -> SearchResult<NativeResponse> {
            (self.reply)()
        }
    }

    fn image() -> EncodedImage {
        EncodedImage {
            bytes: vec![0xFF, 0xD8, 0xFF],
            mime: "image/jpeg",
            extension: "jpg",
            width: 10,
            height: 10,
        }
    }

    fn ctx() -> HandoffContext {
        HandoffContext {
            timestamp_ms: 1_700_000_000_000,
            lang: "ru".into(),
        }
    }

    #[test]
    fn yandex_uses_native_post_then_falls_back_to_form_post() {
        let reg = EngineRegistry::bundled().unwrap();
        let yandex = reg.get("yandex").unwrap();
        let server = HandoffServer::start().unwrap();

        let ok = StubPoster {
            reply: || {
                Ok(NativeResponse {
                    status: 200,
                    location: None,
                    body: r#"{"blocks":[{"params":{"cbirId":"123/abc","originalImageUrl":"https://avatars.mds.yandex.net/i"}}]}"#.into(),
                })
            },
        };
        for target in [Target::Browser, Target::Drawer] {
            let step = plan(yandex, target, &image(), &ctx(), &server, &ok).unwrap();
            assert!(matches!(step, SearchStep::OpenUrl(u) if u.contains("cbir_id=123%2Fabc")));
        }

        let net_err = StubPoster {
            reply: || Err(SearchError::Network("timeout".into())),
        };
        let fallback = plan(yandex, Target::Browser, &image(), &ctx(), &server, &net_err).unwrap();
        assert!(
            matches!(fallback, SearchStep::OpenHandoff(u) if u.starts_with("http://127.0.0.1:"))
        );

        let captcha = StubPoster {
            reply: || {
                Ok(NativeResponse {
                    status: 200,
                    location: None,
                    body: r#"{"type":"captcha","captcha":{"captcha-page":"https://yandex.ru/showcaptcha"}}"#.into(),
                })
            },
        };
        let fallback2 = plan(yandex, Target::Drawer, &image(), &ctx(), &server, &captcha).unwrap();
        assert!(matches!(fallback2, SearchStep::OpenHandoff(_)));
    }

    #[test]
    fn google_lens_prefers_form_in_browser_and_inject_in_drawer() {
        let reg = EngineRegistry::bundled().unwrap();
        let lens = reg.get("google_lens").unwrap();
        let server = HandoffServer::start().unwrap();
        let poster = StubPoster {
            reply: || unreachable!("lens has no native_post"),
        };

        let browser = plan(lens, Target::Browser, &image(), &ctx(), &server, &poster).unwrap();
        assert!(matches!(browser, SearchStep::OpenHandoff(_)));

        let drawer = plan(lens, Target::Drawer, &image(), &ctx(), &server, &poster).unwrap();
        assert!(
            matches!(drawer, SearchStep::Inject { page_url, script, .. } if page_url == "https://lens.google.com/" && script.contains("google_lens"))
        );
    }

    #[test]
    fn bing_saucenao_and_tineye_match_target_capabilities() {
        let reg = EngineRegistry::bundled().unwrap();
        let server = HandoffServer::start().unwrap();
        let poster = StubPoster {
            reply: || unreachable!("unused"),
        };

        for id in ["bing", "saucenao"] {
            let eng = reg.get(id).unwrap();
            assert!(matches!(
                plan(eng, Target::Browser, &image(), &ctx(), &server, &poster).unwrap(),
                SearchStep::OpenHandoff(_)
            ));
            assert!(matches!(
                plan(eng, Target::Drawer, &image(), &ctx(), &server, &poster).unwrap(),
                SearchStep::OpenHandoff(_)
            ));
        }

        let tineye = reg.get("tineye").unwrap();
        let err = plan(tineye, Target::Browser, &image(), &ctx(), &server, &poster).unwrap_err();
        assert!(matches!(err, SearchError::NoStrategy(_)));
        assert!(matches!(
            plan(tineye, Target::Drawer, &image(), &ctx(), &server, &poster).unwrap(),
            SearchStep::Inject { .. }
        ));
    }
}
