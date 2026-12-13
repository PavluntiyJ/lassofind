//! Routes the overlay's choice to the right flow, off the UI thread.

use image::RgbaImage;
use tauri::AppHandle;
use vs_core::actions::ActionKind;
use vs_core::geometry::MonitorInfo;

/// The cropped selection (lasso already masked) and where it came from.
#[derive(Debug, Clone)]
pub(crate) struct Captured {
    pub image: RgbaImage,
    pub monitor: MonitorInfo,
}

pub(crate) fn dispatch(app: &AppHandle, action: ActionKind, captured: Captured) {
    let app = app.clone();
    std::thread::spawn(move || {
        let result = match &action {
            ActionKind::Search { engine_id } => search_flow::run(&app, engine_id, &captured),
            ActionKind::Ocr => ocr_flow::run(&app, &captured, false),
            ActionKind::Translate => ocr_flow::run(&app, &captured, true),
        };
        if let Err(message) = result {
            eprintln!("visual-search: {action:?}: {message}");
            crate::drawer::show_error(&app, &message, Some(&captured.monitor));
        }
    });
}

use crate::{ocr_flow, search_flow};
