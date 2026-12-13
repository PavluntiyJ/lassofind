//! Which kind of desktop session we are running in.

use std::env;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionKind {
    Windows,
    MacOs,
    X11,
    Wayland,
    Unknown,
}

impl SessionKind {
    /// True when screen capture and global shortcuts go through portals.
    pub fn is_wayland(self) -> bool {
        self == Self::Wayland
    }
}

pub fn detect() -> SessionKind {
    if cfg!(windows) {
        SessionKind::Windows
    } else if cfg!(target_os = "macos") {
        SessionKind::MacOs
    } else {
        classify(
            env::var("XDG_SESSION_TYPE").ok().as_deref(),
            env::var_os("WAYLAND_DISPLAY").is_some(),
            env::var_os("DISPLAY").is_some(),
        )
    }
}

/// `XDG_SESSION_TYPE` wins; otherwise a Wayland socket beats an X display
/// (XWayland sets both, and its global capture cannot see Wayland windows).
fn classify(xdg_session_type: Option<&str>, wayland_display: bool, x_display: bool) -> SessionKind {
    match xdg_session_type.map(str::to_ascii_lowercase).as_deref() {
        Some("wayland") => SessionKind::Wayland,
        Some("x11") => SessionKind::X11,
        _ if wayland_display => SessionKind::Wayland,
        _ if x_display => SessionKind::X11,
        _ => SessionKind::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_sessions() {
        assert_eq!(classify(Some("wayland"), false, true), SessionKind::Wayland);
        assert_eq!(classify(Some("X11"), true, true), SessionKind::X11);
        assert_eq!(classify(None, true, true), SessionKind::Wayland);
        assert_eq!(classify(Some("tty"), false, true), SessionKind::X11);
        assert_eq!(classify(None, false, false), SessionKind::Unknown);
    }
}
