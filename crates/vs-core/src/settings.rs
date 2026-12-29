//! User settings shared by every client. Unknown or missing fields fall
//! back to defaults so old and new versions can read each other's files.

use serde::{Deserialize, Serialize};

use crate::engines::EngineId;
use crate::platform::LanguageTag;
use crate::translate::TranslateProvider;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(ts_rs::TS, schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum ResultMode {
    /// Open results in the user's default browser (most robust).
    #[default]
    Browser,
    /// Slide-in panel with one embedded webview per engine.
    Drawer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(ts_rs::TS, schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum WebviewProfile {
    /// Keeps cookies/consent between runs: fewer captchas.
    #[default]
    Persistent,
    /// Fresh profile per session, wiped on close.
    Ephemeral,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(ts_rs::TS, schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum ThemePreference {
    /// Follow the operating system dark/light theme.
    #[default]
    System,
    Dark,
    Light,
}

/// Language of the app's own interface.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(ts_rs::TS, schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum UiLanguage {
    #[default]
    En,
    Ru,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(ts_rs::TS, schemars::JsonSchema))]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub schema_version: u32,
    pub language: UiLanguage,
    /// Accelerator string, e.g. `Alt+S`.
    pub hotkey: String,
    pub result_mode: ResultMode,
    /// Visual theme preference (system / dark / light).
    pub theme: ThemePreference,
    /// Remembered logical width of the results drawer in pixels.
    pub drawer_width: u32,
    /// Engines in display order; ids missing from the registry are ignored.
    pub engine_order: Vec<EngineId>,
    pub disabled_engines: Vec<EngineId>,
    pub translate_provider: TranslateProvider,
    /// Target language for translation.
    pub translate_target: LanguageTag,
    pub ocr_languages: Vec<LanguageTag>,
    pub webview_profile: WebviewProfile,
    pub launch_at_login: bool,
    /// Engines that always open in the system browser, even in drawer mode.
    /// Spike S3: Google Lens hits captchas in a fresh embedded profile.
    pub browser_only_engines: Vec<EngineId>,
    /// Copy recognised text to the clipboard right away.
    pub copy_ocr_text: bool,
}

impl Settings {
    pub const SCHEMA_VERSION: u32 = 1;
    pub const DEFAULT_DRAWER_WIDTH: u32 = 760;
    pub const MIN_DRAWER_WIDTH: u32 = 340;
    pub const MAX_DRAWER_WIDTH: u32 = 1400;

    /// Clamps `width` to the supported drawer width range.
    pub fn clamp_drawer_width(width: u32) -> u32 {
        width.clamp(Self::MIN_DRAWER_WIDTH, Self::MAX_DRAWER_WIDTH)
    }
}

impl Default for Settings {
    fn default() -> Self {
        let ids = |list: &[&str]| list.iter().map(|s| EngineId((*s).to_owned())).collect();
        Self {
            schema_version: Self::SCHEMA_VERSION,
            language: UiLanguage::default(),
            hotkey: "Alt+S".to_owned(),
            result_mode: ResultMode::default(),
            theme: ThemePreference::default(),
            drawer_width: Self::DEFAULT_DRAWER_WIDTH,
            engine_order: ids(&["google_lens", "yandex", "bing", "saucenao", "tineye"]),
            disabled_engines: ids(&["saucenao", "tineye"]),
            translate_provider: TranslateProvider::default(),
            translate_target: LanguageTag("en".to_owned()),
            ocr_languages: vec![LanguageTag("en".to_owned())],
            webview_profile: WebviewProfile::default(),
            launch_at_login: false,
            browser_only_engines: ids(&["google_lens"]),
            copy_ocr_text: true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::Accelerator;

    #[test]
    fn defaults_are_consistent() {
        let s = Settings::default();
        assert!(s.hotkey.parse::<Accelerator>().is_ok());
        assert_eq!(s.theme, ThemePreference::System);
        assert_eq!(s.drawer_width, Settings::DEFAULT_DRAWER_WIDTH);
        let reg = crate::engines::EngineRegistry::bundled().unwrap();
        for id in s
            .engine_order
            .iter()
            .chain(&s.disabled_engines)
            .chain(&s.browser_only_engines)
        {
            assert!(reg.get(id.as_str()).is_some(), "unknown engine {id}");
        }
    }

    #[test]
    fn partial_json_fills_defaults() {
        let s: Settings =
            serde_json::from_str(r#"{"hotkey":"Ctrl+Alt+F","futureField":1}"#).unwrap();
        assert_eq!(s.hotkey, "Ctrl+Alt+F");
        assert_eq!(s.language, UiLanguage::En);
        assert_eq!(s.result_mode, ResultMode::Browser);
        assert_eq!(s.theme, ThemePreference::System);
        assert_eq!(s.drawer_width, Settings::DEFAULT_DRAWER_WIDTH);
    }

    #[test]
    fn theme_and_drawer_width_roundtrip() {
        let s: Settings = serde_json::from_str(r#"{"theme":"light","drawerWidth":640}"#).unwrap();
        assert_eq!(s.theme, ThemePreference::Light);
        assert_eq!(s.drawer_width, 640);
        assert_eq!(
            Settings::clamp_drawer_width(100),
            Settings::MIN_DRAWER_WIDTH
        );
        assert_eq!(
            Settings::clamp_drawer_width(2500),
            Settings::MAX_DRAWER_WIDTH
        );
        assert_eq!(Settings::clamp_drawer_width(620), 620);
    }
}
