//! Engine search: encode → `vs_search::plan` → system browser or drawer.

use std::time::{SystemTime, UNIX_EPOCH};

use crate::i18n::tr;
use tauri::{AppHandle, Manager};
use tauri_plugin_opener::OpenerExt;
use vs_core::engines::{EngineId, Strategy};
use vs_core::handoff::HandoffContext;
use vs_core::image_prep::encode_for_upload;
use vs_core::settings::ResultMode;
use vs_search::handoff_server::HandoffServer;
use vs_search::native::HttpPoster;
use vs_search::plan::{self, SearchStep, Target};

use crate::actions::Captured;

struct SearchFlowState {
    server: HandoffServer,
    poster: HttpPoster,
}

pub(crate) fn init(app: &tauri::App) -> tauri::Result<()> {
    let server = HandoffServer::start().map_err(std::io::Error::other)?;
    app.manage(SearchFlowState {
        server,
        poster: HttpPoster::new(),
    });
    Ok(())
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

pub(crate) fn run_with_origin(
    app: &AppHandle,
    engine_id: &EngineId,
    captured: &Captured,
    from_drawer: bool,
) -> Result<(), String> {
    let app_state = app.state::<crate::AppState>();
    let engine = app_state.registry.get(engine_id.as_str()).ok_or_else(|| {
        tr!(
            "Unknown search engine: {}",
            "Неизвестный поисковик: {}",
            engine_id.0
        )
    })?;
    let encoded = encode_for_upload(&captured.image, &engine.image).map_err(|e| {
        tr!(
            "Could not prepare the image: {e}",
            "Не удалось подготовить изображение: {e}"
        )
    })?;

    let settings = crate::settings_store::current(app);
    let lang = if settings.translate_target.0.trim().is_empty() {
        "en".to_owned()
    } else {
        settings.translate_target.0.clone()
    };
    let ctx = HandoffContext {
        timestamp_ms: now_ms(),
        lang,
    };

    let drawer_only = engine
        .strategies
        .iter()
        .all(|s| matches!(s, Strategy::InjectFileInput(_)));

    let target = if settings.browser_only_engines.contains(engine_id) && !drawer_only {
        Target::Browser
    } else if from_drawer || settings.result_mode == ResultMode::Drawer || drawer_only {
        Target::Drawer
    } else {
        Target::Browser
    };

    if target == Target::Drawer {
        let _ = crate::drawer::begin_engine_loading(app, engine, captured);
    }

    let flow = app.state::<SearchFlowState>();
    let step =
        plan::plan(engine, target, &encoded, &ctx, &flow.server, &flow.poster).map_err(|e| {
            if target == Target::Drawer {
                crate::drawer::fail_engine_loading(app, engine_id, captured.id);
            }
            tr!(
                "Could not send the image to {}: {e}",
                "Ошибка отправки в {}: {e}",
                engine.name
            )
        })?;

    match target {
        Target::Browser => match step {
            SearchStep::OpenUrl(url) | SearchStep::OpenHandoff(url) => {
                app.opener().open_url(&url, None::<&str>).map_err(|e| {
                    tr!(
                        "Could not open the browser: {e}",
                        "Не удалось открыть браузер: {e}"
                    )
                })
            }
            SearchStep::Inject { .. } => Err(tr!(
                "{} works only in the results panel",
                "{} поддерживает только встроенную панель результатов",
                engine.name
            )),
        },
        Target::Drawer => crate::drawer::open_engine(app, engine, step, captured),
    }
}
