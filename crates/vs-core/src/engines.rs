//! Search-engine registry: the data-driven description of how an image
//! reaches each reverse-image-search engine.
//!
//! The registry lives in `shared/engines/engines.json` so that every client
//! (desktop today, mobile later) shares one source of truth. Engines change
//! their upload endpoints often; fixing them should be a data change.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::template;

/// The registry bundled into the binary at build time.
pub const BUNDLED_ENGINES_JSON: &str = include_str!("../../../shared/engines/engines.json");

/// Stable engine identifier, e.g. `yandex`, `google_lens`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(ts_rs::TS, schemars::JsonSchema))]
#[serde(transparent)]
pub struct EngineId(pub String);

impl EngineId {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for EngineId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(ts_rs::TS, schemars::JsonSchema))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EngineRegistry {
    /// Editor hint pointing at the JSON Schema; ignored at runtime.
    #[serde(rename = "$schema", default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<String>,
    /// Bumped on incompatible format changes. See [`EngineRegistry::SCHEMA_VERSION`].
    pub schema_version: u32,
    pub engines: Vec<EngineSpec>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(ts_rs::TS, schemars::JsonSchema))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EngineSpec {
    pub id: EngineId,
    /// Display name, shown as is in every locale.
    pub name: String,
    pub homepage: String,
    #[serde(default)]
    pub enabled_by_default: bool,
    pub image: ImagePolicy,
    /// Tried in order until one succeeds.
    pub strategies: Vec<Strategy>,
    /// In the embedded drawer, try this strategy kind before the others
    /// (spike S3: Lens `form_post` hit captchas in a fresh profile).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drawer_first: Option<StrategyKind>,
    /// Narrowest viewport (CSS px, scrollbar included) the results page fits
    /// without clipping. A narrower drawer zooms the page out to match.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_layout_width: Option<u32>,
    /// URL fragments that mean the engine blocked us (captcha, consent wall).
    #[serde(default)]
    pub block_markers: Vec<BlockMarker>,
    /// Free-form maintainer notes: sources, verification status.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(ts_rs::TS, schemars::JsonSchema))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ImagePolicy {
    pub format: ImageFormat,
    /// Longest side in pixels; larger crops are downscaled.
    pub max_dimension: u32,
    /// Upper bound on the encoded size.
    pub max_bytes: u64,
    #[serde(default = "default_jpeg_quality")]
    pub jpeg_quality: u8,
}

const fn default_jpeg_quality() -> u8 {
    90
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(ts_rs::TS, schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum ImageFormat {
    Jpeg,
    Png,
}

/// How an image is delivered to an engine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(ts_rs::TS, schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Strategy {
    /// The app POSTs the image itself and opens the result URL.
    NativePost(NativePost),
    /// The handoff page auto-submits a multipart form from the browser.
    FormPost(FormPost),
    /// An embedded webview opens the engine page and a script puts the file
    /// into the engine's own `<input type=file>`.
    InjectFileInput(InjectFileInput),
    /// Search by public image URL; requires the optional relay.
    Url(UrlSearch),
}

impl Strategy {
    pub fn kind(&self) -> StrategyKind {
        match self {
            Self::NativePost(_) => StrategyKind::NativePost,
            Self::FormPost(_) => StrategyKind::FormPost,
            Self::InjectFileInput(_) => StrategyKind::InjectFileInput,
            Self::Url(_) => StrategyKind::Url,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(ts_rs::TS, schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum StrategyKind {
    NativePost,
    FormPost,
    InjectFileInput,
    Url,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(ts_rs::TS, schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct NativePost {
    /// URL template; see [`TemplateVar`] for placeholders.
    pub endpoint: String,
    pub file_field: String,
    #[serde(default)]
    pub fields: BTreeMap<String, String>,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    pub response: NativeResponse,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(ts_rs::TS, schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum NativeResponse {
    /// Result page is the `Location` header of a 3xx response.
    RedirectLocation,
    /// Values are pulled from a JSON body by JSON Pointer (RFC 6901) and
    /// substituted into `result_url`.
    Json {
        extract: BTreeMap<String, String>,
        #[serde(rename = "resultUrl")]
        result_url: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(ts_rs::TS, schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct FormPost {
    /// Form `action` URL template.
    pub action: String,
    pub file_field: String,
    pub encoding: FileEncoding,
    #[serde(default)]
    pub fields: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(ts_rs::TS, schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum FileEncoding {
    /// A real file part (`<input type=file>` filled through `DataTransfer`).
    Multipart,
    /// The base64 payload (no `data:` prefix) in a plain text field.
    Base64Field,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(ts_rs::TS, schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct InjectFileInput {
    pub page_url: String,
    /// The engine's own domains, subdomains included. The image is given only
    /// to `https` pages on them; engines redirect to regional domains.
    pub hosts: Vec<String>,
    /// Selectors clicked in order before looking for the input.
    #[serde(default)]
    pub click_before: Vec<String>,
    pub input_selector: String,
    #[serde(default = "default_wait_ms")]
    pub wait_timeout_ms: u32,
}

const fn default_wait_ms() -> u32 {
    10_000
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(ts_rs::TS, schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct UrlSearch {
    /// Must contain `{image_url}`.
    pub template: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(ts_rs::TS, schemars::JsonSchema))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BlockMarker {
    pub url_contains: String,
    pub kind: BlockKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(ts_rs::TS, schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum BlockKind {
    Captcha,
    Consent,
    Blocked,
}

/// Placeholders allowed in engine URL templates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TemplateVar {
    /// Unix time in milliseconds.
    TimestampMs,
    /// UI language, BCP 47 primary subtag (`ru`, `en`).
    Lang,
    /// Public URL of the image (relay only, [`Strategy::Url`]).
    ImageUrl,
}

impl TemplateVar {
    pub const fn name(self) -> &'static str {
        match self {
            Self::TimestampMs => "timestamp_ms",
            Self::Lang => "lang",
            Self::ImageUrl => "image_url",
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum RegistryError {
    #[error("engines.json is not valid: {0}")]
    Parse(#[from] serde_json::Error),
    #[error("unsupported engines.json schemaVersion {found}, expected {expected}")]
    SchemaVersion { found: u32, expected: u32 },
    #[error("engine `{engine}`: {problem}")]
    Invalid { engine: String, problem: String },
}

impl EngineRegistry {
    pub const SCHEMA_VERSION: u32 = 1;

    /// Parses and validates the registry compiled into the binary.
    pub fn bundled() -> Result<Self, RegistryError> {
        Self::from_json(BUNDLED_ENGINES_JSON)
    }

    pub fn from_json(json: &str) -> Result<Self, RegistryError> {
        let registry: Self = serde_json::from_str(json)?;
        registry.validate()?;
        Ok(registry)
    }

    pub fn get(&self, id: &str) -> Option<&EngineSpec> {
        self.engines.iter().find(|e| e.id.as_str() == id)
    }

    pub fn validate(&self) -> Result<(), RegistryError> {
        if self.schema_version != Self::SCHEMA_VERSION {
            return Err(RegistryError::SchemaVersion {
                found: self.schema_version,
                expected: Self::SCHEMA_VERSION,
            });
        }
        let mut seen = BTreeSet::new();
        for engine in &self.engines {
            let fail = |problem: String| RegistryError::Invalid {
                engine: engine.id.0.clone(),
                problem,
            };
            let id = engine.id.as_str();
            if id.is_empty()
                || !id
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
            {
                return Err(fail("id must match [a-z0-9_]+".into()));
            }
            if !seen.insert(id) {
                return Err(fail("duplicate id".into()));
            }
            if !engine.homepage.starts_with("https://") {
                return Err(fail("homepage must be https".into()));
            }
            if engine.strategies.is_empty() {
                return Err(fail("at least one strategy is required".into()));
            }
            let img = &engine.image;
            if img.max_dimension < 64 || img.max_bytes < 16 * 1024 {
                return Err(fail("image limits are unrealistically small".into()));
            }
            if !(1..=100).contains(&img.jpeg_quality) {
                return Err(fail("jpegQuality must be 1..=100".into()));
            }
            for strategy in &engine.strategies {
                validate_strategy(strategy).map_err(fail)?;
            }
            if let Some(kind) = engine.drawer_first
                && engine.strategy(kind).is_none()
            {
                return Err(fail(format!(
                    "drawerFirst `{kind:?}` is not among the strategies"
                )));
            }
        }
        Ok(())
    }
}

fn validate_strategy(strategy: &Strategy) -> Result<(), String> {
    const BASIC: &[TemplateVar] = &[TemplateVar::TimestampMs, TemplateVar::Lang];
    match strategy {
        Strategy::NativePost(s) => {
            check_url_template(&s.endpoint, BASIC)?;
            check_field(&s.file_field)?;
            if let NativeResponse::Json {
                extract,
                result_url,
            } = &s.response
            {
                if extract.is_empty() {
                    return Err("json response needs at least one extract".into());
                }
                for pointer in extract.values() {
                    if !pointer.starts_with('/') {
                        return Err(format!("`{pointer}` is not a JSON pointer"));
                    }
                }
                check_https(result_url)?;
                for name in template::placeholders(result_url).map_err(|e| e.to_string())? {
                    if !extract.contains_key(name) {
                        return Err(format!(
                            "resultUrl uses `{{{name}}}` which is not extracted"
                        ));
                    }
                }
            }
        }
        Strategy::FormPost(s) => {
            check_url_template(&s.action, BASIC)?;
            check_field(&s.file_field)?;
        }
        Strategy::InjectFileInput(s) => {
            check_url_template(&s.page_url, BASIC)?;
            check_hosts(s)?;
            if s.input_selector.trim().is_empty() {
                return Err("inputSelector is empty".into());
            }
        }
        Strategy::Url(s) => {
            check_url_template(&s.template, &[TemplateVar::ImageUrl, TemplateVar::Lang])?;
            if !s.template.contains("{image_url}") {
                return Err("url template must contain {image_url}".into());
            }
        }
    }
    Ok(())
}

fn check_https(url: &str) -> Result<(), String> {
    if url.starts_with("https://") {
        Ok(())
    } else {
        Err(format!("`{url}` must be an https URL"))
    }
}

fn check_url_template(url: &str, allowed: &[TemplateVar]) -> Result<(), String> {
    check_https(url)?;
    for name in template::placeholders(url).map_err(|e| e.to_string())? {
        if !allowed.iter().any(|v| v.name() == name) {
            return Err(format!(
                "placeholder `{{{name}}}` is not allowed in `{url}`"
            ));
        }
    }
    Ok(())
}

fn check_hosts(s: &InjectFileInput) -> Result<(), String> {
    for host in &s.hosts {
        let labels: Vec<&str> = host.split('.').collect();
        let valid = labels.len() >= 2
            && labels.iter().all(|l| {
                !l.is_empty()
                    && l.bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            });
        if !valid {
            return Err(format!("`{host}` in hosts is not a lowercase domain"));
        }
    }
    let rest = s.page_url.trim_start_matches("https://");
    let page_host = rest.split(['/', '?', '#']).next().unwrap_or("");
    if host_matches(page_host, &s.hosts) {
        Ok(())
    } else {
        Err(format!("hosts must cover pageUrl `{}`", s.page_url))
    }
}

/// Whether `host` is one of `domains` or a subdomain of one. Same rule as in
/// `shared/handoff/inject.js`.
pub fn host_matches(host: &str, domains: &[String]) -> bool {
    domains.iter().any(|domain| {
        host.strip_suffix(domain.as_str())
            .is_some_and(|sub| sub.is_empty() || sub.ends_with('.'))
    })
}

fn check_field(name: &str) -> Result<(), String> {
    if name.trim().is_empty() {
        Err("fileField is empty".into())
    } else {
        Ok(())
    }
}

impl EngineSpec {
    /// Returns the block kind if `url` looks like a captcha/consent/block page.
    pub fn detect_block(&self, url: &str) -> Option<BlockKind> {
        self.block_markers
            .iter()
            .find(|m| url.contains(&m.url_contains))
            .map(|m| m.kind)
    }

    pub fn strategy(&self, kind: StrategyKind) -> Option<&Strategy> {
        self.strategies.iter().find(|s| s.kind() == kind)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_registry_is_valid() {
        let reg = EngineRegistry::bundled().expect("bundled engines.json must be valid");
        for id in ["yandex", "google_lens", "bing", "saucenao", "tineye"] {
            assert!(reg.get(id).is_some(), "missing engine {id}");
        }
    }

    #[test]
    fn drawer_first_must_exist() {
        let json = minimal(
            r#"{"type":"form_post","action":"https://x","fileField":"f","encoding":"multipart"}"#,
        )
        .replace(
            "\"strategies\"",
            "\"drawerFirst\":\"native_post\",\"strategies\"",
        );
        let err = EngineRegistry::from_json(&json).unwrap_err();
        assert!(err.to_string().contains("drawerFirst"), "{err}");
        let reg = EngineRegistry::bundled().unwrap();
        assert_eq!(
            reg.get("google_lens").unwrap().drawer_first,
            Some(StrategyKind::InjectFileInput)
        );
    }

    #[test]
    fn detects_block_pages() {
        let reg = EngineRegistry::bundled().unwrap();
        let yandex = reg.get("yandex").unwrap();
        assert_eq!(
            yandex.detect_block("https://yandex.ru/showcaptcha?retpath=x"),
            Some(BlockKind::Captcha)
        );
        assert_eq!(yandex.detect_block("https://yandex.ru/images/search"), None);
    }

    fn minimal(strategy: &str) -> String {
        format!(
            r#"{{"schemaVersion":1,"engines":[{{"id":"x","name":"X","homepage":"https://x",
            "image":{{"format":"jpeg","maxDimension":1024,"maxBytes":1048576}},
            "strategies":[{strategy}]}}]}}"#
        )
    }

    #[test]
    fn inject_hosts_are_domains_that_cover_the_page() {
        let load = |hosts: &str| {
            EngineRegistry::from_json(&minimal(&format!(
                r#"{{"type":"inject_file_input","pageUrl":"https://www.x.com/a","hosts":{hosts},"inputSelector":"input"}}"#
            )))
        };
        assert!(load(r#"["x.com","x.co.uk"]"#).is_ok());
        for bad in ["[]", r#"["y.com"]"#, r#"["com"]"#, r#"["x.com",".x.org"]"#] {
            assert!(load(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn rejects_unknown_placeholder() {
        let json = minimal(
            r#"{"type":"form_post","action":"https://x/{secret}","fileField":"f","encoding":"multipart"}"#,
        );
        let err = EngineRegistry::from_json(&json).unwrap_err();
        assert!(err.to_string().contains("not allowed"), "{err}");
    }

    #[test]
    fn rejects_plain_http_and_unextracted_vars() {
        let http = minimal(
            r#"{"type":"form_post","action":"http://x","fileField":"f","encoding":"multipart"}"#,
        );
        assert!(EngineRegistry::from_json(&http).is_err());
        let json = minimal(
            r#"{"type":"native_post","endpoint":"https://x","fileField":"f",
               "response":{"kind":"json","extract":{"a":"/a"},"resultUrl":"https://x/{b}"}}"#,
        );
        let err = EngineRegistry::from_json(&json).unwrap_err();
        assert!(err.to_string().contains("not extracted"), "{err}");
    }

    #[test]
    fn rejects_unknown_fields_and_versions() {
        let json = minimal(
            r#"{"type":"form_post","action":"https://x","fileField":"f","encoding":"multipart"}"#,
        );
        let bad_version = json.replace("\"schemaVersion\":1", "\"schemaVersion\":99");
        assert!(matches!(
            EngineRegistry::from_json(&bad_version),
            Err(RegistryError::SchemaVersion { .. })
        ));
        let extra = json.replace("\"name\":\"X\"", "\"name\":\"X\",\"typo\":1");
        assert!(matches!(
            EngineRegistry::from_json(&extra),
            Err(RegistryError::Parse(_))
        ));
    }
}
