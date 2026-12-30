//! Routes the overlay's or drawer's choice to the right flow, off the UI thread.

use std::sync::Arc;

use crate::i18n::tr;
use image::RgbaImage;
use tauri::AppHandle;
use tauri_plugin_clipboard_manager::ClipboardExt;
use vs_core::actions::ActionKind;
use vs_core::geometry::MonitorInfo;

/// The cropped selection (lasso already masked) and where it came from.
#[derive(Debug, Clone)]
pub(crate) struct Captured {
    /// Overlay epoch; grows with every capture, so a larger id is newer.
    pub id: u64,
    /// Shared, so repeating an action does not copy the pixels.
    pub image: Arc<RgbaImage>,
    pub monitor: MonitorInfo,
}

pub(crate) fn dispatch(app: &AppHandle, action: ActionKind, captured: Captured) {
    dispatch_with_origin(app, action, captured, false);
}

pub(crate) fn dispatch_with_origin(
    app: &AppHandle,
    action: ActionKind,
    captured: Captured,
    from_drawer: bool,
) {
    let app = app.clone();
    std::thread::spawn(move || {
        let result = match &action {
            ActionKind::Search { engine_id } => {
                search_flow::run_with_origin(&app, engine_id, &captured, from_drawer)
            }
            ActionKind::CopyImage => copy_image(&app, &captured.image),
            ActionKind::Ocr => ocr_flow::run(&app, &captured, false),
            ActionKind::Translate => ocr_flow::run(&app, &captured, true),
        };
        if let Err(message) = result {
            eprintln!("lassofind: {action:?}: {message}");
            crate::drawer::show_action_error(&app, &message, &captured);
        }
    });
}

pub(crate) fn copy_image(app: &AppHandle, image: &RgbaImage) -> Result<(), String> {
    let tauri_img = tauri::image::Image::new(image.as_raw(), image.width(), image.height());
    app.clipboard().write_image(&tauri_img).map_err(|e| {
        tr!(
            "Could not copy the image to the clipboard: {e}",
            "Не удалось скопировать изображение в буфер обмена: {e}"
        )
    })
}

use crate::{ocr_flow, search_flow};
