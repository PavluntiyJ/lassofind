//! Contracts between the capture overlay, the action dispatcher and the
//! results drawer. Exported to TypeScript (`shared/contracts/ts`).

use serde::{Deserialize, Serialize};

use crate::engines::{BlockKind, EngineId};
use crate::geometry::{MonitorId, MonitorInfo, Selection};
use crate::platform::LanguageTag;

/// What the user asked to do with the selected region.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(ts_rs::TS, schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ActionKind {
    /// Reverse image search with one engine.
    Search {
        #[serde(rename = "engineId")]
        engine_id: EngineId,
    },
    /// Copy the cropped image directly to the clipboard.
    CopyImage,
    /// Recognise text and show it (copied to the clipboard when enabled).
    Ocr,
    /// Recognise text, then open it in the translator.
    Translate,
}

/// One button of the glass action bar, in display order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(ts_rs::TS, schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct ActionButton {
    pub label: String,
    pub action: ActionKind,
    /// Single keyboard key that triggers the button while the bar is shown.
    pub shortcut: Option<String>,
}

/// Sent to an overlay window (event `overlay:arm`) right after a capture.
/// The page loads `frameUrl`, then calls `overlay_ready(epoch)`; only then
/// is the window shown (spike S1: no white flash).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(ts_rs::TS, schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct OverlayArm {
    /// Increments on every capture; stale replies are ignored.
    #[cfg_attr(feature = "codegen", ts(type = "number"))]
    pub epoch: u64,
    pub monitor: MonitorInfo,
    /// Uncompressed frame of this monitor, served from memory.
    pub frame_url: String,
    pub actions: Vec<ActionButton>,
}

/// The user's choice, sent with `overlay_submit`. Coordinates are physical
/// pixels relative to the monitor's frame.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(ts_rs::TS, schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct OverlaySubmit {
    #[cfg_attr(feature = "codegen", ts(type = "number"))]
    pub epoch: u64,
    pub monitor_id: MonitorId,
    pub selection: Selection,
    pub action: ActionKind,
}

/// State of one drawer tab.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(ts_rs::TS, schemars::JsonSchema))]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum TabStatus {
    Loading,
    Ready,
    /// Captcha, consent wall or block page detected (URL or DOM probe).
    Blocked {
        kind: BlockKind,
    },
    /// The engine's page is open, but the image could not be put into it.
    /// The page stays visible so the user can upload by hand.
    UploadFailed {
        message: String,
    },
    Error {
        message: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(ts_rs::TS, schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TabContent {
    /// An engine's results page in an embedded webview.
    Engine {
        #[serde(rename = "engineId")]
        engine_id: EngineId,
    },
    /// Recognised text, rendered by the drawer UI itself.
    Text {
        text: String,
        engine: String,
        #[serde(default)]
        languages: Vec<LanguageTag>,
        #[serde(default, rename = "autoCopied")]
        auto_copied: bool,
        /// Requested OCR languages that are not installed; the text may be wrong.
        #[serde(default, rename = "missingLanguages")]
        missing_languages: Vec<LanguageTag>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(ts_rs::TS, schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct DrawerTab {
    pub id: String,
    pub title: String,
    pub content: TabContent,
    pub status: TabStatus,
    #[serde(default)]
    pub url: Option<String>,
    /// Capture (overlay epoch) this tab was made from.
    #[serde(default)]
    #[cfg_attr(feature = "codegen", ts(type = "number | null"))]
    pub capture_id: Option<u64>,
}

/// Emitted to the drawer UI as `drawer:state` after every change.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(ts_rs::TS, schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct DrawerState {
    pub tabs: Vec<DrawerTab>,
    pub active: Option<String>,
    /// The only capture kept in memory for repeated actions. A tab may offer
    /// them only while its own `captureId` equals this one.
    #[serde(default)]
    #[cfg_attr(feature = "codegen", ts(type = "number | null"))]
    pub last_capture_id: Option<u64>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn action_json_shape() {
        let a = ActionKind::Search {
            engine_id: EngineId("bing".into()),
        };
        assert_eq!(
            serde_json::to_string(&a).unwrap(),
            r#"{"kind":"search","engineId":"bing"}"#
        );
        let ocr: ActionKind = serde_json::from_str(r#"{"kind":"ocr"}"#).unwrap();
        assert_eq!(ocr, ActionKind::Ocr);
        let copy: ActionKind = serde_json::from_str(r#"{"kind":"copy_image"}"#).unwrap();
        assert_eq!(copy, ActionKind::CopyImage);
    }

    #[test]
    fn drawer_state_defaults_backwards_compatible() {
        let s: DrawerState = serde_json::from_str(r#"{"tabs":[],"active":null}"#).unwrap();
        assert!(s.last_capture_id.is_none());
    }
}
