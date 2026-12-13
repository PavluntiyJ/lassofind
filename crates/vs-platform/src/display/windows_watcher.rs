//! Hidden message-only window on its own thread that forwards display
//! configuration changes. No visible window is ever created.

use vs_core::platform::{DisplayWatcher, PlatformError, PlatformResult};

#[derive(Debug, Default)]
pub struct WindowsDisplayWatcher {
    _private: (),
}

impl DisplayWatcher for WindowsDisplayWatcher {
    fn watch(&mut self, _on_change: Box<dyn Fn() + Send + Sync>) -> PlatformResult<()> {
        Err(PlatformError::Unsupported("not implemented yet".into()))
    }
}
