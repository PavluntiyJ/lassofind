//! System theme helpers: Windows accent colour, Windows 11 detection, and
//! DWM backdrop / corner-preference hooks. Non-Windows platforms return safe
//! no-op fallbacks.

/// Accent fills resolved from the OS theme, as WinUI picks them:
/// `accent` is `SystemAccentColorDark1` (light theme) and `accent_light` is
/// `SystemAccentColorLight2` (dark theme).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SystemAccentRgb {
    pub accent: (u8, u8, u8),
    pub accent_light: (u8, u8, u8),
}

impl SystemAccentRgb {
    pub fn accent_hex(&self) -> String {
        let (r, g, b) = self.accent;
        format!("#{r:02x}{g:02x}{b:02x}")
    }

    pub fn accent_light_hex(&self) -> String {
        let (r, g, b) = self.accent_light;
        format!("#{r:02x}{g:02x}{b:02x}")
    }
}

#[cfg(windows)]
mod imp {
    use std::mem::{size_of, size_of_val, transmute};

    use windows::UI::ViewManagement::{UIColorType, UISettings};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::Graphics::Dwm::{
        DWMWA_TRANSITIONS_FORCEDISABLED, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
        DwmExtendFrameIntoClientArea, DwmFlush, DwmSetWindowAttribute,
    };
    use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    use windows::Win32::UI::Controls::MARGINS;
    use windows::core::{BOOL, s, w};

    use super::SystemAccentRgb;

    #[repr(C)]
    struct OsVersionInfoW {
        dw_os_version_info_size: u32,
        dw_major_version: u32,
        dw_minor_version: u32,
        dw_build_number: u32,
        dw_platform_id: u32,
        sz_csd_version: [u16; 128],
    }

    pub fn system_accent() -> Option<SystemAccentRgb> {
        let ui = UISettings::new().ok()?;
        let base = ui.GetColorValue(UIColorType::Accent).ok()?;
        let accent = ui.GetColorValue(UIColorType::AccentDark1).unwrap_or(base);
        let light = ui.GetColorValue(UIColorType::AccentLight2).unwrap_or(base);
        Some(SystemAccentRgb {
            accent: (accent.R, accent.G, accent.B),
            accent_light: (light.R, light.G, light.B),
        })
    }

    pub fn is_windows_11() -> bool {
        // SAFETY: `ntdll.dll` is always loaded in every Win32 process and
        // `RtlGetVersion` accepts a zero-initialised `OSVERSIONINFOW` struct
        // with `dwOSVersionInfoSize` set to its byte size.
        unsafe {
            let Ok(ntdll) = GetModuleHandleW(w!("ntdll.dll")) else {
                return false;
            };
            let Some(proc) = GetProcAddress(ntdll, s!("RtlGetVersion")) else {
                return false;
            };
            let rtl_get_version: unsafe extern "system" fn(*mut OsVersionInfoW) -> i32 =
                transmute(proc);
            let mut info = OsVersionInfoW {
                dw_os_version_info_size: size_of::<OsVersionInfoW>() as u32,
                dw_major_version: 0,
                dw_minor_version: 0,
                dw_build_number: 0,
                dw_platform_id: 0,
                sz_csd_version: [0; 128],
            };
            if rtl_get_version(&raw mut info) != 0 {
                return false;
            }
            info.dw_major_version >= 10 && info.dw_build_number >= 22000
        }
    }

    pub fn extend_frame_for_backdrop(hwnd: isize) {
        let margins = MARGINS {
            cxLeftWidth: -1,
            cxRightWidth: -1,
            cyTopHeight: -1,
            cyBottomHeight: -1,
        };
        // SAFETY: caller passes a valid top-level window HWND obtained from Tauri.
        unsafe {
            let _ = DwmExtendFrameIntoClientArea(HWND(hwnd as *mut _), &margins);
        }
    }

    pub fn set_rounded_corners(hwnd: isize) {
        let pref = DWMWCP_ROUND;
        // SAFETY: caller passes a valid top-level window HWND; `pref` is a stack
        // value whose size matches `DWM_WINDOW_CORNER_PREFERENCE` (4 bytes).
        unsafe {
            let _ = DwmSetWindowAttribute(
                HWND(hwnd as *mut _),
                DWMWA_WINDOW_CORNER_PREFERENCE,
                (&raw const pref).cast(),
                size_of_val(&pref) as u32,
            );
        }
    }

    pub fn set_transitions_disabled(hwnd: isize, disabled: bool) {
        let val = BOOL::from(disabled);
        // SAFETY: caller passes a valid top-level window HWND; `val` is a 4-byte Win32 BOOL.
        unsafe {
            let _ = DwmSetWindowAttribute(
                HWND(hwnd as *mut _),
                DWMWA_TRANSITIONS_FORCEDISABLED,
                (&raw const val).cast(),
                size_of_val(&val) as u32,
            );
        }
    }

    pub fn flush_dwm() {
        // SAFETY: DwmFlush has no preconditions and safely returns an error if DWM is inactive.
        unsafe {
            let _ = DwmFlush();
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::SystemAccentRgb;

    pub fn system_accent() -> Option<SystemAccentRgb> {
        None
    }

    pub fn is_windows_11() -> bool {
        false
    }

    pub fn extend_frame_for_backdrop(_hwnd: isize) {}

    pub fn set_rounded_corners(_hwnd: isize) {}

    pub fn set_transitions_disabled(_hwnd: isize, _disabled: bool) {}

    pub fn flush_dwm() {}
}

/// Returns the current OS accent colour if supported on this platform.
pub fn system_accent() -> Option<SystemAccentRgb> {
    imp::system_accent()
}

/// Returns `true` when running on Windows 11 (build >= 22000).
pub fn is_windows_11() -> bool {
    imp::is_windows_11()
}

/// Extends the DWM glass frame over the entire client area so Mica/Acrylic
/// renders cleanly behind a transparent WebView2 surface.
pub fn extend_frame_for_backdrop(hwnd: isize) {
    imp::extend_frame_for_backdrop(hwnd);
}

/// Requests standard Windows 11 rounded corners for an undecorated window.
pub fn set_rounded_corners(hwnd: isize) {
    imp::set_rounded_corners(hwnd);
}

/// Temporarily disables or re-enables DWM open/close/hide animations for `hwnd`.
pub fn set_transitions_disabled(hwnd: isize, disabled: bool) {
    imp::set_transitions_disabled(hwnd, disabled);
}

/// Waits for DWM to finish composing the current desktop frame.
pub fn flush_dwm() {
    imp::flush_dwm();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_accent_hex() {
        let a = SystemAccentRgb {
            accent: (0, 95, 184),
            accent_light: (96, 205, 255),
        };
        assert_eq!(a.accent_hex(), "#005fb8");
        assert_eq!(a.accent_light_hex(), "#60cdff");
    }
}
