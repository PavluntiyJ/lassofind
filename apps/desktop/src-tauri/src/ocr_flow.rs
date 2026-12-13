//! OCR: recognise → clipboard → drawer text tab, or straight to the translator.

use tauri::AppHandle;

use crate::actions::Captured;

pub(crate) fn init(_app: &tauri::App) -> tauri::Result<()> {
    Ok(())
}

pub(crate) fn run(_app: &AppHandle, _captured: &Captured, _translate: bool) -> Result<(), String> {
    Err("OCR is not implemented yet".into())
}

#[tauri::command]
pub(crate) fn ocr_copy(_app: AppHandle, _text: String) -> Result<(), String> {
    Err("not implemented yet".into())
}

#[tauri::command]
pub(crate) fn ocr_translate(_app: AppHandle, _text: String) -> Result<(), String> {
    Err("not implemented yet".into())
}
