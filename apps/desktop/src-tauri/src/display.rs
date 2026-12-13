//! Display hot-plug / DPI changes → overlay pool reconcile.

use std::sync::Mutex;

use tauri::Manager;
use vs_core::platform::DisplayWatcher;

struct DisplayWatcherState {
    _watcher: Mutex<Option<Box<dyn DisplayWatcher>>>,
}

pub(crate) fn init(app: &tauri::App) -> tauri::Result<()> {
    let mut active = None;
    if let Some(mut watcher) = vs_platform::display_watcher() {
        let handle = app.handle().clone();
        match watcher.watch(Box::new(move || {
            let h = handle.clone();
            tauri::async_runtime::spawn(async move {
                crate::overlay::reconcile(&h);
            });
        })) {
            Ok(()) => active = Some(watcher),
            Err(e) => eprintln!("visual-search: display watcher failed to start: {e}"),
        }
    }
    app.manage(DisplayWatcherState {
        _watcher: Mutex::new(active),
    });
    Ok(())
}
