//! Thin Win32 helpers used to cross-check xcap and Tauri (geometry, DPI,
//! window rects, z-order, memory). Windows only.

use std::ffi::c_void;
use std::mem;

use serde::Serialize;
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, POINT, RECT, TRUE};
use windows::Win32::Graphics::Dwm::{
    DWMWA_CLOAK, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
    DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    DEVMODEW, ENUM_CURRENT_SETTINGS, EnumDisplayMonitors, EnumDisplaySettingsW, GetDC,
    GetMonitorInfoW, GetPixel, HDC, HMONITOR, MONITORINFO, MONITORINFOEXW, ReleaseDC,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentProcessId, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::HiDpi::{
    AreDpiAwarenessContextsEqual, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE,
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, DPI_AWARENESS_CONTEXT_SYSTEM_AWARE,
    DPI_AWARENESS_CONTEXT_UNAWARE, DPI_AWARENESS_CONTEXT_UNAWARE_GDISCALED, GetDpiForMonitor,
    GetDpiForWindow, GetProcessDpiAwareness, GetThreadDpiAwarenessContext, MDT_ANGULAR_DPI,
    MDT_EFFECTIVE_DPI, MDT_RAW_DPI,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput,
    VIRTUAL_KEY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, GA_ROOT, GW_HWNDPREV, GetAncestor, GetClassNameW, GetClientRect,
    GetForegroundWindow, GetWindow, GetWindowRect, MONITORINFOF_PRIMARY, SW_SHOWNA,
    SetForegroundWindow, ShowWindow, WindowFromPoint,
};
use windows::core::{BOOL, PCWSTR, w};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Win32Monitor {
    pub device: String,
    /// `rcMonitor` from GetMonitorInfoW (units depend on caller DPI awareness).
    pub rect: [i32; 4],
    pub work: [i32; 4],
    pub primary: bool,
    pub dpi_effective: u32,
    pub dpi_angular: u32,
    pub dpi_raw: u32,
    /// dmPosition / dmPelsWidth / dmPelsHeight from EnumDisplaySettingsW
    /// (always physical, independent of DPI awareness).
    pub devmode: [i32; 4],
    pub refresh_hz: u32,
}

fn rect4(r: RECT) -> [i32; 4] {
    [r.left, r.top, r.right - r.left, r.bottom - r.top]
}

fn wide_to_string(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}

unsafe extern "system" fn collect_monitor(h: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
    // SAFETY: `data` is the `&mut Vec<HMONITOR>` passed by `enum_hmonitors`.
    let list = unsafe { &mut *(data.0 as *mut Vec<HMONITOR>) };
    list.push(h);
    TRUE
}

pub fn enum_hmonitors() -> Vec<HMONITOR> {
    let mut list: Vec<HMONITOR> = Vec::new();
    // SAFETY: the callback only touches `list`, which outlives the call.
    unsafe {
        let _ = EnumDisplayMonitors(
            None,
            None,
            Some(collect_monitor),
            LPARAM(&mut list as *mut _ as isize),
        );
    }
    list
}

pub fn monitor_info(h: HMONITOR) -> Option<Win32Monitor> {
    let mut mi = MONITORINFOEXW::default();
    mi.monitorInfo.cbSize = mem::size_of::<MONITORINFOEXW>() as u32;
    // SAFETY: plain out-parameter calls with correctly sized structs.
    unsafe {
        if !GetMonitorInfoW(h, &mut mi as *mut _ as *mut MONITORINFO).as_bool() {
            return None;
        }
        let dpi = |kind| {
            let (mut x, mut y) = (0u32, 0u32);
            GetDpiForMonitor(h, kind, &mut x, &mut y).map(|_| x).unwrap_or(0)
        };
        let mut dm = DEVMODEW {
            dmSize: mem::size_of::<DEVMODEW>() as u16,
            ..Default::default()
        };
        let _ = EnumDisplaySettingsW(PCWSTR(mi.szDevice.as_ptr()), ENUM_CURRENT_SETTINGS, &mut dm);
        let pos = dm.Anonymous1.Anonymous2.dmPosition;
        Some(Win32Monitor {
            device: wide_to_string(&mi.szDevice),
            rect: rect4(mi.monitorInfo.rcMonitor),
            work: rect4(mi.monitorInfo.rcWork),
            primary: mi.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
            dpi_effective: dpi(MDT_EFFECTIVE_DPI),
            dpi_angular: dpi(MDT_ANGULAR_DPI),
            dpi_raw: dpi(MDT_RAW_DPI),
            devmode: [
                pos.x,
                pos.y,
                dm.dmPelsWidth as i32,
                dm.dmPelsHeight as i32,
            ],
            refresh_hz: dm.dmDisplayFrequency,
        })
    }
}

pub fn monitors() -> Vec<Win32Monitor> {
    enum_hmonitors().into_iter().filter_map(monitor_info).collect()
}

/// Cheapest possible layout: EnumDisplayMonitors + GetMonitorInfoW +
/// GetDpiForMonitor. This is what a Windows `DisplayWatcher::snapshot`
/// should do on every hotkey press.
pub fn layout() -> vs_core::geometry::DisplayLayout {
    use vs_core::geometry::{MonitorId, MonitorInfo, PhysicalRect};
    let monitors = enum_hmonitors()
        .into_iter()
        .filter_map(|h| {
            let mut mi = MONITORINFOEXW::default();
            mi.monitorInfo.cbSize = mem::size_of::<MONITORINFOEXW>() as u32;
            // SAFETY: out-parameter calls with correctly sized structs.
            unsafe {
                if !GetMonitorInfoW(h, &mut mi as *mut _ as *mut MONITORINFO).as_bool() {
                    return None;
                }
                let (mut dx, mut dy) = (96u32, 96u32);
                let _ = GetDpiForMonitor(h, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
                let r = mi.monitorInfo.rcMonitor;
                let device = wide_to_string(&mi.szDevice);
                Some(MonitorInfo {
                    id: MonitorId(device.clone()),
                    name: device,
                    bounds: PhysicalRect::new(
                        r.left,
                        r.top,
                        (r.right - r.left) as u32,
                        (r.bottom - r.top) as u32,
                    ),
                    scale_factor: f64::from(dx) / 96.0,
                    is_primary: mi.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
                })
            }
        })
        .collect();
    vs_core::geometry::DisplayLayout { monitors }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DpiState {
    pub thread_context: &'static str,
    pub process_awareness: String,
}

pub fn dpi_state() -> DpiState {
    // SAFETY: read-only queries on pseudo handles.
    unsafe {
        let ctx = GetThreadDpiAwarenessContext();
        let named = [
            (DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, "PerMonitorV2"),
            (DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE, "PerMonitor"),
            (DPI_AWARENESS_CONTEXT_SYSTEM_AWARE, "System"),
            (DPI_AWARENESS_CONTEXT_UNAWARE_GDISCALED, "UnawareGdiScaled"),
            (DPI_AWARENESS_CONTEXT_UNAWARE, "Unaware"),
        ];
        let thread_context = named
            .iter()
            .find(|(c, _)| AreDpiAwarenessContextsEqual(ctx, *c).as_bool())
            .map_or("other", |(_, n)| n);
        let process_awareness = GetProcessDpiAwareness(Some(GetCurrentProcess()))
            .map(|a| format!("{}", a.0))
            .unwrap_or_else(|e| format!("err {e}"));
        DpiState {
            thread_context,
            process_awareness,
        }
    }
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WindowRects {
    pub window_rect: [i32; 4],
    pub frame_bounds: [i32; 4],
    pub client_size: [i32; 2],
    pub dpi: u32,
    pub cloaked: u32,
}

pub fn window_rects(hwnd: HWND) -> WindowRects {
    // SAFETY: out-parameter calls on a window owned by this process.
    unsafe {
        let mut wr = RECT::default();
        let _ = GetWindowRect(hwnd, &mut wr);
        let mut fb = RECT::default();
        let _ = DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut fb as *mut _ as *mut c_void,
            mem::size_of::<RECT>() as u32,
        );
        let mut cr = RECT::default();
        let _ = GetClientRect(hwnd, &mut cr);
        let mut cloaked = 0u32;
        let _ = DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            &mut cloaked as *mut _ as *mut c_void,
            4,
        );
        WindowRects {
            window_rect: rect4(wr),
            frame_bounds: rect4(fb),
            client_size: [cr.right, cr.bottom],
            dpi: GetDpiForWindow(hwnd),
            cloaked,
        }
    }
}

/// DWM cloak: the window stays "shown" for Win32/WebView2 (keeps rendering)
/// but is not composed on screen.
pub fn set_cloak(hwnd: HWND, cloak: bool) -> windows::core::Result<()> {
    let value: BOOL = cloak.into();
    // SAFETY: DWMWA_CLOAK takes a BOOL; window belongs to this process.
    unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_CLOAK,
            &value as *const _ as *const c_void,
            mem::size_of::<BOOL>() as u32,
        )
    }
}

/// Show without activating (keeps the current foreground window).
pub fn show_no_activate(hwnd: HWND) {
    // SAFETY: plain window call.
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOWNA);
    }
}

pub fn set_foreground(hwnd: HWND) -> bool {
    // SAFETY: plain window call.
    unsafe { SetForegroundWindow(hwnd).as_bool() }
}

pub fn foreground() -> HWND {
    // SAFETY: plain query.
    unsafe { GetForegroundWindow() }
}

pub fn class_name(hwnd: HWND) -> String {
    let mut buf = [0u16; 256];
    // SAFETY: buffer is large enough and owned.
    let n = unsafe { GetClassNameW(hwnd, &mut buf) } as usize;
    String::from_utf16_lossy(&buf[..n])
}

/// Top-level window that receives a click at `(x, y)` (physical).
pub fn root_window_at(x: i32, y: i32) -> HWND {
    // SAFETY: plain queries.
    unsafe { GetAncestor(WindowFromPoint(POINT { x, y }), GA_ROOT) }
}

/// Is the (primary) taskbar above `hwnd` in z-order?
pub fn taskbar_above(hwnd: HWND) -> Option<bool> {
    // SAFETY: plain window queries.
    unsafe {
        let taskbar = FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()).ok()?;
        let mut cur = hwnd;
        for _ in 0..10_000 {
            match GetWindow(cur, GW_HWNDPREV) {
                Ok(prev) if !prev.is_invalid() => {
                    if prev == taskbar {
                        return Some(true);
                    }
                    cur = prev;
                }
                _ => return Some(false),
            }
        }
        None
    }
}

/// Reads one screen pixel as `[r, g, b]` (physical virtual-desktop coords).
pub fn screen_pixel(x: i32, y: i32) -> [u8; 3] {
    // SAFETY: screen DC acquired and released in the same scope.
    unsafe {
        let dc = GetDC(None);
        let c = GetPixel(dc, x, y).0;
        ReleaseDC(None, dc);
        [(c & 0xff) as u8, ((c >> 8) & 0xff) as u8, ((c >> 16) & 0xff) as u8]
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryTotals {
    pub processes: u32,
    pub working_set_mb: f64,
    pub private_mb: f64,
    /// Just this (host) process.
    pub host_working_set_mb: f64,
    pub host_private_mb: f64,
}

/// Working set and private bytes of this process plus all descendants
/// (the WebView2 browser/renderer/GPU processes).
pub fn process_tree_memory() -> MemoryTotals {
    // SAFETY: snapshot handle closed at the end; out-parameters sized.
    unsafe {
        let me = GetCurrentProcessId();
        let mut pairs = Vec::new();
        if let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) {
            let mut e = PROCESSENTRY32W {
                dwSize: mem::size_of::<PROCESSENTRY32W>() as u32,
                ..Default::default()
            };
            if Process32FirstW(snap, &mut e).is_ok() {
                loop {
                    pairs.push((e.th32ProcessID, e.th32ParentProcessID));
                    if Process32NextW(snap, &mut e).is_err() {
                        break;
                    }
                }
            }
            let _ = CloseHandle(snap);
        }
        let mut tree = vec![me];
        let mut i = 0;
        while i < tree.len() {
            let parent = tree[i];
            for &(pid, ppid) in &pairs {
                if ppid == parent && pid != parent && !tree.contains(&pid) {
                    tree.push(pid);
                }
            }
            i += 1;
        }
        let mut totals = MemoryTotals::default();
        for pid in tree {
            let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
                continue;
            };
            let mut c = PROCESS_MEMORY_COUNTERS_EX {
                cb: mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
                ..Default::default()
            };
            if K32GetProcessMemoryInfo(h, &mut c as *mut _ as *mut _, c.cb).as_bool() {
                let ws = c.WorkingSetSize as f64 / 1048576.0;
                let pv = c.PrivateUsage as f64 / 1048576.0;
                totals.processes += 1;
                totals.working_set_mb += ws;
                totals.private_mb += pv;
                if pid == me {
                    totals.host_working_set_mb = ws;
                    totals.host_private_mb = pv;
                }
            }
            let _ = CloseHandle(h);
        }
        totals
    }
}

/// Synthesises a key chord (press all, release in reverse) with SendInput.
pub fn send_chord(keys: &[u16]) -> u32 {
    let key = |vk: u16, up: bool| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(vk),
                wScan: 0,
                dwFlags: if up {
                    KEYEVENTF_KEYUP
                } else {
                    KEYBD_EVENT_FLAGS(0)
                },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    let mut inputs: Vec<INPUT> = keys.iter().map(|&k| key(k, false)).collect();
    inputs.extend(keys.iter().rev().map(|&k| key(k, true)));
    // SAFETY: inputs slice is valid for the call.
    unsafe { SendInput(&inputs, mem::size_of::<INPUT>() as i32) }
}

pub fn hwnd_of(w: &tauri::WebviewWindow) -> Option<HWND> {
    // Tauri and this crate may link different `windows` versions; go via the raw pointer.
    w.hwnd().ok().map(|h| HWND(h.0 as *mut c_void))
}
