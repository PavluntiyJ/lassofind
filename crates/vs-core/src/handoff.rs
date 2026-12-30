//! Handoff protocol: how an encoded crop is delivered to an engine.
//!
//! * `form_post` — [`HandoffPayload`] is embedded into `shared/handoff/handoff.html`,
//!   which auto-submits a multipart form from the browser or webview.
//! * `inject_file_input` — [`InjectPayload`] is passed to
//!   `shared/handoff/inject.js`, run inside the engine's own page.
//! * `native_post` — the host performs the HTTP request ([`NativePostRequest`])
//!   and [`native_result_url`] turns the response into the result page URL.
//!
//! The payload types are cross-language contracts: the same page and script
//! are reused by WebView2, WebKitGTK and, later, Android/iOS WebViews.

use std::collections::BTreeMap;

use base64::Engine as _;
use serde::{Deserialize, Serialize};

use crate::engines::{
    EngineId, EngineSpec, FileEncoding, NativeResponse, Strategy, StrategyKind, TemplateVar,
};
use crate::image_prep::EncodedImage;
use crate::template::{self, TemplateError};

/// Bumped when the payload shape changes incompatibly.
pub const PROTOCOL_VERSION: u32 = 1;

/// The page template shared by every client.
pub const HANDOFF_TEMPLATE: &str = include_str!("../../../shared/handoff/handoff.html");
/// The DOM file-input injection script shared by embedded WebView clients.
pub const INJECT_SCRIPT: &str = include_str!("../../../shared/handoff/inject.js");
const PAYLOAD_MARKER: &str = "\"__VS_PAYLOAD__\"";

/// Request-independent values substituted into engine URL templates.
#[derive(Debug, Clone)]
pub struct HandoffContext {
    pub timestamp_ms: u64,
    /// UI language primary subtag, e.g. `ru`.
    pub lang: String,
}

impl HandoffContext {
    fn vars(&self) -> BTreeMap<&'static str, String> {
        BTreeMap::from([
            (
                TemplateVar::TimestampMs.name(),
                self.timestamp_ms.to_string(),
            ),
            (TemplateVar::Lang.name(), self.lang.clone()),
        ])
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(ts_rs::TS, schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct HandoffPayload {
    pub protocol_version: u32,
    pub engine_id: EngineId,
    pub engine_name: String,
    pub action: String,
    pub file_field: String,
    pub encoding: FileEncoding,
    pub fields: BTreeMap<String, String>,
    pub filename: String,
    pub mime: String,
    /// Raw base64 (no `data:` prefix).
    pub image_base64: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(ts_rs::TS, schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct InjectPayload {
    pub protocol_version: u32,
    pub engine_id: EngineId,
    pub page_url: String,
    /// See [`crate::engines::InjectFileInput::hosts`].
    pub hosts: Vec<String>,
    pub click_before: Vec<String>,
    pub input_selector: String,
    pub wait_timeout_ms: u32,
    pub filename: String,
    pub mime: String,
    pub image_base64: String,
}

/// Everything a host needs to perform a `native_post`.
#[derive(Clone, PartialEq, Eq)]
pub struct NativePostRequest {
    pub url: String,
    pub file_field: String,
    pub fields: BTreeMap<String, String>,
    pub headers: BTreeMap<String, String>,
    pub filename: String,
    pub mime: String,
    pub response: NativeResponse,
}

impl std::fmt::Debug for NativePostRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NativePostRequest")
            .field("url", &self.url)
            .field("file_field", &self.file_field)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum HandoffError {
    #[error("engine `{engine}` has no `{kind:?}` strategy")]
    NoStrategy {
        engine: EngineId,
        kind: StrategyKind,
    },
    #[error(transparent)]
    Template(#[from] TemplateError),
    #[error("engine response has no redirect location")]
    MissingLocation,
    #[error("engine response is not the expected JSON: {0}")]
    BadJson(String),
}

fn filename(image: &EncodedImage) -> String {
    format!("lassofind.{}", image.extension)
}

pub fn form_post_payload(
    engine: &EngineSpec,
    image: &EncodedImage,
    ctx: &HandoffContext,
) -> Result<HandoffPayload, HandoffError> {
    let Some(Strategy::FormPost(s)) = engine.strategy(StrategyKind::FormPost) else {
        return Err(HandoffError::NoStrategy {
            engine: engine.id.clone(),
            kind: StrategyKind::FormPost,
        });
    };
    Ok(HandoffPayload {
        protocol_version: PROTOCOL_VERSION,
        engine_id: engine.id.clone(),
        engine_name: engine.name.clone(),
        action: template::render(&s.action, &ctx.vars(), true)?,
        file_field: s.file_field.clone(),
        encoding: s.encoding,
        fields: s.fields.clone(),
        filename: filename(image),
        mime: image.mime.to_owned(),
        image_base64: base64::engine::general_purpose::STANDARD.encode(&image.bytes),
    })
}

pub fn inject_payload(
    engine: &EngineSpec,
    image: &EncodedImage,
    ctx: &HandoffContext,
) -> Result<InjectPayload, HandoffError> {
    let Some(Strategy::InjectFileInput(s)) = engine.strategy(StrategyKind::InjectFileInput) else {
        return Err(HandoffError::NoStrategy {
            engine: engine.id.clone(),
            kind: StrategyKind::InjectFileInput,
        });
    };
    Ok(InjectPayload {
        protocol_version: PROTOCOL_VERSION,
        engine_id: engine.id.clone(),
        page_url: template::render(&s.page_url, &ctx.vars(), true)?,
        hosts: s.hosts.clone(),
        click_before: s.click_before.clone(),
        input_selector: s.input_selector.clone(),
        wait_timeout_ms: s.wait_timeout_ms,
        filename: filename(image),
        mime: image.mime.to_owned(),
        image_base64: base64::engine::general_purpose::STANDARD.encode(&image.bytes),
    })
}

pub fn native_post_request(
    engine: &EngineSpec,
    image: &EncodedImage,
    ctx: &HandoffContext,
) -> Result<NativePostRequest, HandoffError> {
    let Some(Strategy::NativePost(s)) = engine.strategy(StrategyKind::NativePost) else {
        return Err(HandoffError::NoStrategy {
            engine: engine.id.clone(),
            kind: StrategyKind::NativePost,
        });
    };
    Ok(NativePostRequest {
        url: template::render(&s.endpoint, &ctx.vars(), true)?,
        file_field: s.file_field.clone(),
        fields: s.fields.clone(),
        headers: s.headers.clone(),
        filename: filename(image),
        mime: image.mime.to_owned(),
        response: s.response.clone(),
    })
}

/// Turns a `native_post` response into the result page URL.
pub fn native_result_url(
    response: &NativeResponse,
    location: Option<&str>,
    body: &[u8],
) -> Result<String, HandoffError> {
    match response {
        NativeResponse::RedirectLocation => location
            .filter(|l| l.starts_with("https://"))
            .map(str::to_owned)
            .ok_or(HandoffError::MissingLocation),
        NativeResponse::Json {
            extract,
            result_url,
        } => {
            let json: serde_json::Value =
                serde_json::from_slice(body).map_err(|e| HandoffError::BadJson(e.to_string()))?;
            let mut vars = BTreeMap::new();
            for (name, pointer) in extract {
                let value = match json.pointer(pointer) {
                    Some(serde_json::Value::String(s)) if !s.is_empty() => s.clone(),
                    Some(serde_json::Value::Number(n)) => n.to_string(),
                    _ => return Err(HandoffError::BadJson(format!("no value at {pointer}"))),
                };
                vars.insert(name.as_str(), value);
            }
            Ok(template::render(result_url, &vars, true)?)
        }
    }
}

/// Renders the self-submitting handoff page for a `form_post` payload.
pub fn render_handoff_page(payload: &HandoffPayload) -> String {
    HANDOFF_TEMPLATE.replacen(PAYLOAD_MARKER, &escape_json_for_script(payload), 1)
}

/// Renders the JS call that invokes [`INJECT_SCRIPT`] with an [`InjectPayload`].
pub fn render_inject_script(payload: &InjectPayload) -> String {
    let json = escape_json_for_script(payload);
    // An assignment, not `(script)(json)`: the file ends with `;`.
    format!("(() => {{\nconst inject = {INJECT_SCRIPT}\n;return inject({json});\n}})()")
}

fn escape_json_for_script<T: Serialize>(value: &T) -> String {
    // serde_json never emits raw '<', '>' or '&' once escaped below, so the
    // payload cannot close a surrounding <script> element.
    serde_json::to_string(value)
        .unwrap_or_else(|_| "null".to_owned())
        .replace('<', "\\u003c")
        .replace('>', "\\u003e")
        .replace('&', "\\u0026")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engines::EngineRegistry;

    fn image() -> EncodedImage {
        EncodedImage {
            bytes: vec![0xFF, 0xD8, 0xFF],
            mime: "image/jpeg",
            extension: "jpg",
            width: 1,
            height: 1,
        }
    }

    fn ctx() -> HandoffContext {
        HandoffContext {
            timestamp_ms: 1_700_000_000_000,
            lang: "ru".into(),
        }
    }

    #[test]
    fn template_contains_marker_once() {
        assert_eq!(HANDOFF_TEMPLATE.matches(PAYLOAD_MARKER).count(), 1);
    }

    /// Spike S2: Google Lens answers 403 when the POST carries a foreign
    /// origin (Referer/Origin http://127.0.0.1). With `no-referrer` the
    /// browser sends `Origin: null` and the upload is accepted. Do not relax.
    #[test]
    fn template_suppresses_referrer() {
        assert!(HANDOFF_TEMPLATE.contains(r#"<meta name="referrer" content="no-referrer" />"#));
    }

    #[test]
    fn renders_lens_page() {
        let reg = EngineRegistry::bundled().unwrap();
        let p = form_post_payload(reg.get("google_lens").unwrap(), &image(), &ctx()).unwrap();
        assert!(p.action.contains("st=1700000000000"));
        assert!(p.action.contains("hl=ru"));
        assert_eq!(p.image_base64, "/9j/");
        let html = render_handoff_page(&p);
        assert!(!html.contains(PAYLOAD_MARKER));
        assert!(html.contains("\"engineId\":\"google_lens\""));
    }

    #[test]
    fn payload_cannot_break_out_of_script() {
        let reg = EngineRegistry::bundled().unwrap();
        let mut p = form_post_payload(reg.get("bing").unwrap(), &image(), &ctx()).unwrap();
        p.engine_name = "</script><script>alert(1)</script>".into();
        let html = render_handoff_page(&p);
        assert!(!html.contains("</script><script>alert"));
    }

    #[test]
    fn missing_strategy_is_reported() {
        let reg = EngineRegistry::bundled().unwrap();
        let err = form_post_payload(reg.get("tineye").unwrap(), &image(), &ctx()).unwrap_err();
        assert!(matches!(err, HandoffError::NoStrategy { .. }));
        assert!(inject_payload(reg.get("tineye").unwrap(), &image(), &ctx()).is_ok());
    }

    #[test]
    fn yandex_json_response_builds_result_url() {
        let reg = EngineRegistry::bundled().unwrap();
        let req = native_post_request(reg.get("yandex").unwrap(), &image(), &ctx()).unwrap();
        assert_eq!(req.file_field, "upfile");
        let body = br#"{"blocks":[{"params":{"cbirId":"123/abc","originalImageUrl":"https://avatars.mds.yandex.net/x?a=1"}}]}"#;
        let url = native_result_url(&req.response, None, body).unwrap();
        assert_eq!(
            url,
            "https://yandex.ru/images/search?cbir_id=123%2Fabc&rpt=imageview&url=https%3A%2F%2Favatars.mds.yandex.net%2Fx%3Fa%3D1"
        );
        assert!(native_result_url(&req.response, None, b"{}").is_err());
    }

    #[test]
    fn redirect_requires_https_location() {
        let r = NativeResponse::RedirectLocation;
        assert_eq!(
            native_result_url(&r, Some("https://lens.google.com/search?p=1"), b"").unwrap(),
            "https://lens.google.com/search?p=1"
        );
        assert!(native_result_url(&r, Some("javascript:alert(1)"), b"").is_err());
        assert!(native_result_url(&r, None, b"").is_err());
    }

    #[test]
    fn renders_inject_script_safely() {
        let reg = EngineRegistry::bundled().unwrap();
        let mut p = inject_payload(reg.get("google_lens").unwrap(), &image(), &ctx()).unwrap();
        p.input_selector = "</script><script>alert(1)</script>".into();
        let js = render_inject_script(&p);
        assert!(js.starts_with('('));
        assert!(js.contains("window.__vsInject"));
        assert!(js.contains("\"engineId\":\"google_lens\""));
        assert!(!js.contains("</script><script>alert"));
    }

    /// Runs the rendered script in Node with a stubbed page at `location` and
    /// returns its state. Node is a build requirement of the repo.
    fn inject_state_at(engine: &str, location: &str) -> String {
        use std::io::Write as _;
        use std::process::{Command, Stdio};

        let reg = EngineRegistry::bundled().unwrap();
        let p = inject_payload(reg.get(engine).unwrap(), &image(), &ctx()).unwrap();
        let js = format!(
            "globalThis.window = globalThis;\n\
             globalThis.location = new URL('{location}');\n\
             globalThis.document = {{ readyState: 'loading', addEventListener() {{}} }};\n\
             const result = {};\n\
             process.stdout.write(result.state);",
            render_inject_script(&p)
        );
        let mut child = Command::new("node")
            .arg("-")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("node is required to check the injected script");
        child
            .stdin
            .take()
            .unwrap()
            .write_all(js.as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    #[test]
    fn inject_script_refuses_foreign_sites() {
        assert_eq!(inject_state_at("tineye", "https://example.com/"), "error");
        for url in [
            "https://google.com.example.org/",
            "https://notgoogle.com/",
            "http://www.google.com/",
        ] {
            assert_eq!(inject_state_at("google_lens", url), "error", "{url}");
        }
    }

    #[test]
    fn inject_script_runs_on_regional_domains() {
        for (engine, url) in [
            ("google_lens", "https://www.google.com/?olud"),
            ("google_lens", "https://www.google.de/"),
            ("google_lens", "https://www.google.co.uk/"),
            ("yandex", "https://ya.ru/images/"),
            ("yandex", "https://yandex.com.tr/gorsel/"),
        ] {
            assert_eq!(inject_state_at(engine, url), "waiting", "{url}");
        }
    }
}
