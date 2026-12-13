//! Windows `DisplayWatcher` prototype: a hidden **top-level** window on its
//! own thread (message-only windows do not get broadcasts such as
//! WM_DISPLAYCHANGE / WM_SETTINGCHANGE). Every relevant message restarts a
//! debounce timer; when it fires the callback runs once.

use std::sync::OnceLock;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, MSG, RegisterClassW,
    TranslateMessage, WINDOW_EX_STYLE, WM_DEVICECHANGE, WM_DISPLAYCHANGE, WM_DPICHANGED,
    WM_SETTINGCHANGE, WNDCLASSW, WS_OVERLAPPED,
};
use windows::core::w;

static EVENTS: OnceLock<mpsc::Sender<(u32, Instant)>> = OnceLock::new();

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if matches!(
        msg,
        WM_DISPLAYCHANGE | WM_DPICHANGED | WM_SETTINGCHANGE | WM_DEVICECHANGE
    ) && let Some(tx) = EVENTS.get()
    {
        let _ = tx.send((msg, Instant::now()));
    }
    // SAFETY: default processing for everything.
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

pub fn message_name(msg: u32) -> &'static str {
    match msg {
        WM_DISPLAYCHANGE => "WM_DISPLAYCHANGE",
        WM_DPICHANGED => "WM_DPICHANGED",
        WM_SETTINGCHANGE => "WM_SETTINGCHANGE",
        WM_DEVICECHANGE => "WM_DEVICECHANGE",
        _ => "other",
    }
}

/// Starts the watcher. `on_change(messages)` runs on the debounce thread
/// after `debounce` of quiet following any display-related message.
/// Only one watcher per process (the window proc is a plain fn).
pub fn spawn(debounce: Duration, on_change: impl Fn(Vec<&'static str>) + Send + 'static) {
    let (tx, rx) = mpsc::channel();
    if EVENTS.set(tx).is_err() {
        return;
    }
    thread::spawn(|| {
        // SAFETY: standard window class / message loop on this thread.
        unsafe {
            let Ok(hinst) = GetModuleHandleW(None) else {
                return;
            };
            let class = WNDCLASSW {
                lpfnWndProc: Some(wndproc),
                hInstance: hinst.into(),
                lpszClassName: w!("VsDisplayWatcher"),
                ..Default::default()
            };
            RegisterClassW(&class);
            let Ok(_hwnd) = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("VsDisplayWatcher"),
                w!("vs display watcher"),
                WS_OVERLAPPED, // never shown
                0,
                0,
                0,
                0,
                None,
                None,
                Some(hinst.into()),
                None,
            ) else {
                return;
            };
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    });
    thread::spawn(move || {
        let mut pending: Vec<&'static str> = Vec::new();
        loop {
            let timeout = if pending.is_empty() {
                Duration::from_secs(3600)
            } else {
                debounce
            };
            match rx.recv_timeout(timeout) {
                Ok((msg, _)) => {
                    let name = message_name(msg);
                    if !pending.contains(&name) {
                        pending.push(name);
                    }
                }
                Err(RecvTimeoutError::Timeout) => {
                    if !pending.is_empty() {
                        on_change(std::mem::take(&mut pending));
                    }
                }
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    });
}
