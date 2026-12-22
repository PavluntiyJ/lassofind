//! OCR: recognise → clipboard → drawer text tab, or straight to the translator.

use tauri::AppHandle;
use tauri_plugin_clipboard_manager::ClipboardExt;
use tauri_plugin_opener::OpenerExt;
use vs_core::platform::missing_languages;
use vs_core::translate::{TranslateAction, translate_action};

use crate::actions::Captured;

pub(crate) fn init(_app: &tauri::App) -> tauri::Result<()> {
    Ok(())
}

const NO_ENGINE: &str = "Распознавание текста недоступно: не найден ни один движок OCR. \
Добавьте язык с поддержкой оптического распознавания: Параметры Windows → Время и язык → \
Язык и регион → Добавить язык (в параметрах языка должна быть включена функция \
«Оптическое распознавание символов»), затем повторите попытку.";

pub(crate) fn run(app: &AppHandle, captured: &Captured, translate: bool) -> Result<(), String> {
    let settings = crate::settings_store::current(app);
    let engine = vs_platform::available_ocr_engines()
        .into_iter()
        .next()
        .ok_or_else(|| NO_ENGINE.to_owned())?;
    let result = engine
        .recognize(&captured.image, &settings.ocr_languages)
        .map_err(|e| format!("Не удалось распознать текст: {e}"))?;
    let text = result.text().trim().to_owned();
    if text.is_empty() {
        return Err("Текст не найден".into());
    }
    if settings.copy_ocr_text {
        copy(app, &text)?;
    }
    if translate {
        open_translator(app, &text)
    } else {
        let installed = engine.available_languages().unwrap_or_default();
        let missing = if installed.is_empty() {
            Vec::new()
        } else {
            missing_languages(&settings.ocr_languages, &installed)
        };
        crate::drawer::show_text(
            app,
            text,
            engine.name().to_owned(),
            result.languages,
            settings.copy_ocr_text,
            missing,
            &captured.monitor,
        )
    }
}

fn copy(app: &AppHandle, text: &str) -> Result<(), String> {
    app.clipboard()
        .write_text(text.to_owned())
        .map_err(|e| format!("Не удалось скопировать в буфер обмена: {e}"))
}

fn open_url(app: &AppHandle, url: &str) -> Result<(), String> {
    app.opener()
        .open_url(url, None::<&str>)
        .map_err(|e| format!("Не удалось открыть переводчик: {e}"))
}

/// Opens the configured translator for `text` in the system browser.
fn open_translator(app: &AppHandle, text: &str) -> Result<(), String> {
    let settings = crate::settings_store::current(app);
    let action = translate_action(
        settings.translate_provider,
        text,
        &settings.translate_target.0,
    );
    match action {
        TranslateAction::OpenUrl { url } => open_url(app, &url),
        TranslateAction::CopyThenOpen { url, text } => {
            copy(app, &text)?;
            open_url(app, &url)
        }
    }
}

/// Copies (possibly edited) text from the drawer's text tab.
#[tauri::command]
pub(crate) fn ocr_copy(app: AppHandle, text: String) -> Result<(), String> {
    copy(&app, &text)
}

/// Copies arbitrary text (e.g. PowerShell/CLI command from Settings).
#[tauri::command]
pub(crate) fn copy_text(app: AppHandle, text: String) -> Result<(), String> {
    copy(&app, &text)
}

/// Opens Windows Language Settings so the user can install an OCR language pack.
#[tauri::command]
pub(crate) fn open_language_settings(app: AppHandle) -> Result<(), String> {
    if cfg!(windows) {
        app.opener()
            .open_url("ms-settings:regionlanguage", None::<&str>)
            .map_err(|e| format!("Не удалось открыть параметры языка: {e}"))
    } else {
        Err("Откройте параметры пакетов `tesseract-ocr` в вашей системе".into())
    }
}

/// Translates (possibly edited) text from the drawer's text tab.
#[tauri::command]
pub(crate) fn ocr_translate(app: AppHandle, text: String) -> Result<(), String> {
    if text.trim().is_empty() {
        return Err("Текст не найден".into());
    }
    open_translator(&app, &text)
}
