//! Traits for everything OS-specific. Implementations live in `vs-platform`
//! (desktop) and, later, in the mobile apps.

use std::fmt;
use std::str::FromStr;

use image::RgbaImage;
use serde::{Deserialize, Serialize};

use crate::geometry::{DisplayLayout, MonitorInfo, PhysicalRect};

#[derive(Debug, thiserror::Error)]
pub enum PlatformError {
    /// The backend cannot work in this session (e.g. no portal on Wayland).
    #[error("not supported here: {0}")]
    Unsupported(String),
    /// The user or the system refused (portal dialog, missing permission).
    #[error("permission denied: {0}")]
    PermissionDenied(String),
    /// Resource taken by someone else (hotkey owned by another app).
    #[error("conflict: {0}")]
    Conflict(String),
    /// A required external component is missing (OCR language pack, binary).
    #[error("missing component: {0}")]
    Missing(String),
    #[error("{0}")]
    Backend(String),
}

pub type PlatformResult<T> = Result<T, PlatformError>;

// ---------------------------------------------------------------- capture --

/// One monitor's frozen frame, in physical pixels.
pub struct MonitorFrame {
    pub monitor: MonitorInfo,
    pub image: RgbaImage,
}

impl fmt::Debug for MonitorFrame {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MonitorFrame")
            .field("monitor", &self.monitor.id)
            .field("size", &self.image.dimensions())
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(ts_rs::TS, schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct CaptureCapabilities {
    /// Backend name for diagnostics (`xcap-dxgi`, `xdg-portal`, ...).
    pub backend: String,
    /// Captures without any user-visible prompt.
    pub silent: bool,
    /// Can capture monitors individually (otherwise one image is split).
    pub per_monitor: bool,
}

pub trait ScreenCapturer: Send + Sync {
    fn capabilities(&self) -> CaptureCapabilities;
    /// Current monitor layout, cheap enough to call on every hotkey press.
    fn layout(&self) -> PlatformResult<DisplayLayout>;
    /// Freezes every monitor. Frames are kept in memory only.
    fn capture_all(&self) -> PlatformResult<Vec<MonitorFrame>>;
}

/// Notifies about monitor hot-plug, resolution and DPI changes so the
/// overlay window pool can be reconciled ahead of the next hotkey press.
/// Callers must also reconcile on every press: notifications can be late
/// or (on some Wayland compositors) missing.
pub trait DisplayWatcher: Send {
    fn watch(&mut self, on_change: Box<dyn Fn() + Send + Sync>) -> PlatformResult<()>;
}

// ----------------------------------------------------------------- hotkey --

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(ts_rs::TS, schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum HotkeySupport {
    /// The app can grab a global shortcut itself (Windows, X11).
    Native,
    /// Through `org.freedesktop.portal.GlobalShortcuts`; the user confirms.
    Portal,
    /// Only through a system shortcut that runs `visual-search capture`.
    ExternalOnly,
}

/// A keyboard shortcut such as `Alt+S` or `Ctrl+Shift+F12`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Accelerator {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    /// Windows/Super/Command key.
    pub meta: bool,
    /// Normalised key name: `A`–`Z`, `0`–`9`, `F1`–`F24`, `Space`, `PrintScreen`...
    pub key: String,
}

const NAMED_KEYS: &[&str] = &[
    "Space",
    "PrintScreen",
    "Insert",
    "Delete",
    "Home",
    "End",
    "PageUp",
    "PageDown",
    "Pause",
];

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum AcceleratorError {
    #[error("shortcut is empty")]
    Empty,
    #[error("unknown key or modifier `{0}`")]
    Unknown(String),
    #[error("shortcut needs exactly one non-modifier key")]
    KeyCount,
    #[error("a plain key without Ctrl/Alt/Win would block normal typing")]
    NoModifier,
}

impl FromStr for Accelerator {
    type Err = AcceleratorError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let mut acc = Self {
            ctrl: false,
            alt: false,
            shift: false,
            meta: false,
            key: String::new(),
        };
        if s.trim().is_empty() {
            return Err(AcceleratorError::Empty);
        }
        let mut keys = 0;
        for raw in s.split('+') {
            let part = raw.trim();
            match part.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => acc.ctrl = true,
                "alt" | "option" => acc.alt = true,
                "shift" => acc.shift = true,
                "meta" | "super" | "win" | "cmd" | "command" => acc.meta = true,
                lower => {
                    acc.key = normalise_key(part, lower)
                        .ok_or_else(|| AcceleratorError::Unknown(part.to_owned()))?;
                    keys += 1;
                }
            }
        }
        if keys != 1 {
            return Err(AcceleratorError::KeyCount);
        }
        let is_function_key = acc.key.starts_with('F') && acc.key.len() > 1;
        let is_print = acc.key == "PrintScreen";
        if !(acc.ctrl || acc.alt || acc.meta || is_function_key || is_print) {
            return Err(AcceleratorError::NoModifier);
        }
        Ok(acc)
    }
}

fn normalise_key(original: &str, lower: &str) -> Option<String> {
    if original.len() == 1 && original.chars().all(|c| c.is_ascii_alphanumeric()) {
        return Some(original.to_ascii_uppercase());
    }
    if let Some(n) = lower.strip_prefix('f')
        && let Ok(n) = n.parse::<u8>()
    {
        return (1..=24).contains(&n).then(|| format!("F{n}"));
    }
    NAMED_KEYS
        .iter()
        .find(|k| k.eq_ignore_ascii_case(lower))
        .map(|k| (*k).to_owned())
}

impl fmt::Display for Accelerator {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (on, name) in [
            (self.ctrl, "Ctrl"),
            (self.alt, "Alt"),
            (self.shift, "Shift"),
            (self.meta, "Super"),
        ] {
            if on {
                write!(f, "{name}+")?;
            }
        }
        f.write_str(&self.key)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct HotkeyId(pub u32);

pub trait HotkeyService: Send {
    fn support(&self) -> HotkeySupport;
    /// Registers `accel`; `on_press` runs on a backend thread.
    fn register(
        &mut self,
        accel: &Accelerator,
        on_press: Box<dyn Fn() + Send + Sync>,
    ) -> PlatformResult<HotkeyId>;
    fn unregister(&mut self, id: HotkeyId) -> PlatformResult<()>;
}

// -------------------------------------------------------------------- OCR --

/// BCP 47 tag, e.g. `ru`, `en-US`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(ts_rs::TS, schemars::JsonSchema))]
#[serde(transparent)]
pub struct LanguageTag(pub String);

impl LanguageTag {
    /// Lower-case primary subtag: `en` for `en-US`.
    pub fn primary(&self) -> String {
        self.0
            .split(['-', '_'])
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase()
    }
}

/// Requested languages for which no installed language shares the primary subtag.
pub fn missing_languages(requested: &[LanguageTag], installed: &[LanguageTag]) -> Vec<LanguageTag> {
    requested
        .iter()
        .filter(|r| !installed.iter().any(|i| i.primary() == r.primary()))
        .cloned()
        .collect()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(ts_rs::TS, schemars::JsonSchema))]
pub struct OcrWord {
    pub text: String,
    /// Relative to the recognised image.
    pub bbox: PhysicalRect,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(ts_rs::TS, schemars::JsonSchema))]
pub struct OcrLine {
    pub text: String,
    pub bbox: PhysicalRect,
    pub words: Vec<OcrWord>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(ts_rs::TS, schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct OcrResult {
    pub lines: Vec<OcrLine>,
    /// Languages actually used by the engine.
    pub languages: Vec<LanguageTag>,
}

impl OcrResult {
    pub fn text(&self) -> String {
        self.lines
            .iter()
            .map(|l| l.text.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    }
}

pub trait OcrEngine: Send + Sync {
    /// Backend name for diagnostics (`windows-media-ocr`, `tesseract-cli`).
    fn name(&self) -> &'static str;
    fn available_languages(&self) -> PlatformResult<Vec<LanguageTag>>;
    fn recognize(&self, image: &RgbaImage, languages: &[LanguageTag]) -> PlatformResult<OcrResult>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_prints_accelerators() {
        let a: Accelerator = "alt+s".parse().unwrap();
        assert!(a.alt && !a.ctrl);
        assert_eq!(a.key, "S");
        assert_eq!(a.to_string(), "Alt+S");
        let b: Accelerator = "Ctrl + Shift + f12".parse().unwrap();
        assert_eq!(b.to_string(), "Ctrl+Shift+F12");
        assert_eq!(
            "PrintScreen".parse::<Accelerator>().unwrap().key,
            "PrintScreen"
        );
    }

    #[test]
    fn rejects_bad_accelerators() {
        assert_eq!("".parse::<Accelerator>(), Err(AcceleratorError::Empty));
        assert_eq!(
            "Shift+S".parse::<Accelerator>(),
            Err(AcceleratorError::NoModifier)
        );
        assert_eq!(
            "Alt+S+D".parse::<Accelerator>(),
            Err(AcceleratorError::KeyCount)
        );
        assert_eq!(
            "Alt+F25".parse::<Accelerator>(),
            Err(AcceleratorError::Unknown("F25".into()))
        );
        assert_eq!(
            "Alt".parse::<Accelerator>(),
            Err(AcceleratorError::KeyCount)
        );
    }

    #[test]
    fn reports_missing_languages_by_primary_subtag() {
        let tags = |l: &[&str]| -> Vec<LanguageTag> {
            l.iter().map(|t| LanguageTag((*t).into())).collect()
        };
        assert_eq!(
            missing_languages(&tags(&["ru", "en"]), &tags(&["en-US"])),
            tags(&["ru"])
        );
        assert!(missing_languages(&tags(&["ru-RU", "en"]), &tags(&["en-US", "ru"])).is_empty());
    }

    #[test]
    fn joins_ocr_text() {
        let line = |t: &str| OcrLine {
            text: t.into(),
            bbox: PhysicalRect::default(),
            words: vec![],
        };
        let r = OcrResult {
            lines: vec![line("Привет"), line("world")],
            languages: vec![],
        };
        assert_eq!(r.text(), "Привет\nworld");
    }
}
