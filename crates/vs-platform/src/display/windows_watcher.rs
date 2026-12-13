//! Windows display watcher: a hidden **top-level** window on its own thread
//! that forwards display configuration changes, debounced.
//!
//! # Why a top-level window
//!
//! Message-only windows (`HWND_MESSAGE`) do not receive broadcasts, and
//! `WM_DISPLAYCHANGE` / `WM_SETTINGCHANGE` are broadcasts. The window is
//! created without `WS_VISIBLE`, with `WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE`,
//! and is never shown, so it has no taskbar button and never takes focus.
//!
//! # Which messages a change produces
//!
//! | Change                                   | Messages (documented / reported)                                  |
//! |------------------------------------------|-------------------------------------------------------------------|
//! | Monitor plugged / unplugged, resolution  | `WM_DISPLAYCHANGE` (broadcast to all top-level windows)           |
//! | Scale changed in Settings → Display      | `WM_DPICHANGED` to per-monitor-aware top-level windows on that monitor; `WM_SETTINGCHANGE` with `SPI_SETWORKAREA` (the taskbar re-lays out); for the primary monitor also `SPI_SETLOGICALDPIOVERRIDE` |
//! | Taskbar moved / resized                  | `WM_SETTINGCHANGE` with `SPI_SETWORKAREA`                         |
//!
//! `WM_DPICHANGED` alone is not enough: it only reaches windows on the
//! monitor whose scale changed, and this window sits on the primary monitor.
//! A scale change on a secondary monitor is therefore picked up through the
//! `WM_SETTINGCHANGE`/`SPI_SETWORKAREA` broadcast. The thread is made
//! per-monitor-v2 aware explicitly so the behaviour does not depend on when
//! Tauri sets the process awareness.
//!
//! **Not verified live:** changing the display scale is a system setting, so
//! the table above comes from the Win32 documentation and public reports, not
//! from a measurement on the development machine. Every burst is logged to
//! stderr with the message names (`display watcher: WM_DPICHANGED, ...`) so a
//! manual check shows what actually arrived. False positives are harmless:
//! the consumer diffs the layout and does nothing when it is unchanged.
//!
//! # Threads
//!
//! - *window thread*: owns the window and runs the message loop;
//! - *debounce thread*: collects message names and calls the callback once
//!   per burst, [`DEFAULT_DEBOUNCE`] after the last message (but no later
//!   than [`MAX_DELAY`] after the first one).
//!
//! Dropping the watcher posts `WM_CLOSE`, which destroys the window, ends the
//! message loop and drops the sender, so the debounce thread exits too; both
//! threads are joined.

use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle, ThreadId};
use std::time::{Duration, Instant};

use vs_core::platform::{DisplayWatcher, PlatformError, PlatformResult};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CREATESTRUCTW, CreateWindowExW, DefWindowProcW, DispatchMessageW, GWLP_USERDATA, GetMessageW,
    GetWindowLongPtrW, MSG, PostMessageW, PostQuitMessage, RegisterClassW,
    SPI_SETLOGICALDPIOVERRIDE, SPI_SETNONCLIENTMETRICS, SPI_SETWORKAREA, SetWindowLongPtrW,
    TranslateMessage, WM_CLOSE, WM_DESTROY, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_NCCREATE,
    WM_NCDESTROY, WM_SETTINGCHANGE, WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
};
use windows::core::w;

/// Quiet period after the last message before the callback runs.
pub const DEFAULT_DEBOUNCE: Duration = Duration::from_millis(250);
/// Upper bound on how long a continuous stream of messages can postpone it.
pub const MAX_DELAY: Duration = Duration::from_secs(2);

type Callback = Box<dyn Fn() + Send + Sync>;

/// See the module docs.
#[derive(Debug)]
pub struct WindowsDisplayWatcher {
    debounce: Duration,
    running: Option<Running>,
}

#[derive(Debug)]
struct Running {
    /// `HWND` as an integer: `HWND` itself is not `Send`.
    hwnd: isize,
    window_thread: Option<JoinHandle<()>>,
    debounce_thread: Option<JoinHandle<()>>,
    debounce_thread_id: ThreadId,
}

impl Default for WindowsDisplayWatcher {
    fn default() -> Self {
        Self::new(DEFAULT_DEBOUNCE)
    }
}

impl WindowsDisplayWatcher {
    pub fn new(debounce: Duration) -> Self {
        Self {
            debounce,
            running: None,
        }
    }

    /// The hidden window, while watching. Tests post synthetic messages to it.
    #[cfg(test)]
    pub fn hwnd(&self) -> Option<isize> {
        self.running.as_ref().map(|r| r.hwnd)
    }

    fn stop(&mut self) {
        let Some(mut running) = self.running.take() else {
            return;
        };
        // SAFETY: posting to a window we created; if it is already gone the
        // call fails harmlessly.
        let _ = unsafe {
            PostMessageW(
                Some(HWND(running.hwnd as *mut _)),
                WM_CLOSE,
                WPARAM(0),
                LPARAM(0),
            )
        };
        if let Some(t) = running.window_thread.take() {
            let _ = t.join();
        }
        // Joining ourselves would deadlock if the callback dropped the watcher.
        if thread::current().id() != running.debounce_thread_id
            && let Some(t) = running.debounce_thread.take()
        {
            let _ = t.join();
        }
    }
}

impl Drop for WindowsDisplayWatcher {
    fn drop(&mut self) {
        self.stop();
    }
}

impl DisplayWatcher for WindowsDisplayWatcher {
    fn watch(&mut self, on_change: Callback) -> PlatformResult<()> {
        self.stop();

        let (event_tx, event_rx) = mpsc::channel::<&'static str>();
        let debounce = self.debounce;
        let debounce_thread = thread::Builder::new()
            .name("vs-display-debounce".into())
            .spawn(move || debounce_loop(&event_rx, debounce, &on_change))
            .map_err(|e| PlatformError::Backend(format!("display watcher thread: {e}")))?;
        let debounce_thread_id = debounce_thread.thread().id();

        let (ready_tx, ready_rx) = mpsc::channel::<Result<isize, String>>();
        let window_thread = thread::Builder::new()
            .name("vs-display-watcher".into())
            .spawn(move || window_thread(event_tx, &ready_tx))
            .map_err(|e| PlatformError::Backend(format!("display watcher thread: {e}")))?;

        match ready_rx.recv() {
            Ok(Ok(hwnd)) => {
                self.running = Some(Running {
                    hwnd,
                    window_thread: Some(window_thread),
                    debounce_thread: Some(debounce_thread),
                    debounce_thread_id,
                });
                Ok(())
            }
            Ok(Err(e)) => {
                // The window thread dropped the sender: both threads end.
                let _ = window_thread.join();
                let _ = debounce_thread.join();
                Err(PlatformError::Backend(e))
            }
            Err(_) => Err(PlatformError::Backend(
                "display watcher thread exited during start-up".into(),
            )),
        }
    }
}

/// Maps a window message to the name logged for it, or `None` if it is not
/// display related.
pub(crate) fn classify(msg: u32, wparam: usize) -> Option<&'static str> {
    match msg {
        WM_DISPLAYCHANGE => Some("WM_DISPLAYCHANGE"),
        WM_DPICHANGED => Some("WM_DPICHANGED"),
        // `wParam` carries the SPI_* action; other broadcasts (theme,
        // environment, locale, policy) arrive with unrelated values.
        WM_SETTINGCHANGE => match u32::try_from(wparam).ok() {
            Some(a) if a == SPI_SETWORKAREA.0 => Some("WM_SETTINGCHANGE(SPI_SETWORKAREA)"),
            Some(a) if a == SPI_SETLOGICALDPIOVERRIDE.0 => {
                Some("WM_SETTINGCHANGE(SPI_SETLOGICALDPIOVERRIDE)")
            }
            Some(a) if a == SPI_SETNONCLIENTMETRICS.0 => {
                Some("WM_SETTINGCHANGE(SPI_SETNONCLIENTMETRICS)")
            }
            _ => None,
        },
        _ => None,
    }
}

fn debounce_loop(rx: &Receiver<&'static str>, debounce: Duration, on_change: &Callback) {
    let mut burst: Vec<&'static str> = Vec::new();
    let mut first_at = Instant::now();
    loop {
        let event = if burst.is_empty() {
            rx.recv().map_err(|_| RecvTimeoutError::Disconnected)
        } else {
            let until_cap = MAX_DELAY.saturating_sub(first_at.elapsed());
            rx.recv_timeout(debounce.min(until_cap))
        };
        match event {
            Ok(name) => {
                if burst.is_empty() {
                    first_at = Instant::now();
                }
                if !burst.contains(&name) {
                    burst.push(name);
                }
            }
            Err(RecvTimeoutError::Timeout) => {
                eprintln!("display watcher: {}", burst.join(", "));
                burst.clear();
                on_change();
            }
            // Window destroyed: the watcher is stopping, drop the burst.
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

/// Runs on the window thread. Sends the window handle (or an error) through
/// `ready`, then pumps messages until `WM_QUIT`.
fn window_thread(events: Sender<&'static str>, ready: &Sender<Result<isize, String>>) {
    // SAFETY: plain Win32 calls on this thread. The `Sender` box handed to
    // the window through `lpParam` is owned by the window from WM_NCCREATE and
    // freed in WM_NCDESTROY (see `wndproc`); if creation fails before
    // WM_NCCREATE it is freed here.
    unsafe {
        // Physical coordinates and WM_DPICHANGED regardless of when the
        // process awareness is set. Failure (pre-1703 Windows) is harmless.
        let _ = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);

        let hinstance = match GetModuleHandleW(None) {
            Ok(h) => h,
            Err(e) => {
                let _ = ready.send(Err(format!("GetModuleHandleW: {e}")));
                return;
            }
        };
        let class_name = w!("VisualSearchDisplayWatcher");
        let class = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: hinstance.into(),
            lpszClassName: class_name,
            ..Default::default()
        };
        // Returns 0 when the class already exists (second watcher in the same
        // process); CreateWindowExW below reports any real problem.
        RegisterClassW(&class);

        let context = Box::into_raw(Box::new(events));
        let created = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class_name,
            w!("Visual Search display watcher"),
            // No WS_VISIBLE, and ShowWindow is never called.
            WS_POPUP,
            0,
            0,
            1,
            1,
            None,
            None,
            Some(hinstance.into()),
            Some(context as *const _),
        );
        let hwnd = match created {
            Ok(hwnd) => hwnd,
            Err(e) => {
                // WM_NCCREATE may have taken ownership and WM_NCDESTROY freed
                // it; only free the box if the window never saw it.
                if !CONTEXT_TAKEN.with(std::cell::Cell::get) {
                    drop(Box::from_raw(context));
                }
                let _ = ready.send(Err(format!("CreateWindowExW: {e}")));
                return;
            }
        };
        let _ = ready.send(Ok(hwnd.0 as isize));

        let mut msg = MSG::default();
        // GetMessageW returns 0 on WM_QUIT and -1 on error: stop on both.
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

thread_local! {
    /// Set once WM_NCCREATE stored the context pointer in the window.
    static CONTEXT_TAKEN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_NCCREATE => {
            // SAFETY: for WM_NCCREATE lParam points to the CREATESTRUCTW whose
            // lpCreateParams is the `Box<Sender>` pointer passed by
            // `window_thread`.
            unsafe {
                let create = &*(lparam.0 as *const CREATESTRUCTW);
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, create.lpCreateParams as isize);
            }
            CONTEXT_TAKEN.with(|c| c.set(true));
        }
        WM_DESTROY => {
            // SAFETY: called on the thread that owns the message loop.
            unsafe { PostQuitMessage(0) };
        }
        WM_NCDESTROY => {
            // SAFETY: the pointer was stored in WM_NCCREATE and is cleared
            // here, so it is freed exactly once.
            unsafe {
                let ptr = SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) as *mut Sender<&'static str>;
                if !ptr.is_null() {
                    drop(Box::from_raw(ptr));
                }
            }
        }
        _ => {
            if let Some(name) = classify(msg, wparam.0) {
                // SAFETY: the pointer is valid between WM_NCCREATE and
                // WM_NCDESTROY, and messages are dispatched on this thread only.
                unsafe {
                    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Sender<&'static str>;
                    if let Some(tx) = ptr.as_ref() {
                        let _ = tx.send(name);
                    }
                }
            }
        }
    }
    // SAFETY: default processing for everything (WM_CLOSE → DestroyWindow).
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use windows::Win32::Foundation::RECT;
    use windows::Win32::UI::WindowsAndMessaging::{
        GWL_STYLE, GetWindowLongW, IsWindow, SendMessageW, WS_VISIBLE,
    };

    use super::*;

    fn post(hwnd: isize, msg: u32, wparam: usize) {
        let rect = RECT {
            left: 0,
            top: 0,
            right: 100,
            bottom: 100,
        };
        let lparam = if msg == WM_DPICHANGED {
            (&raw const rect) as isize
        } else {
            0
        };
        // SAFETY: delivering a synthetic message to the watcher's own hidden window.
        // WM_SETTINGCHANGE requires synchronous delivery (ERROR_MESSAGE_SYNC_ONLY),
        // and WM_DPICHANGED expects lParam to point to a RECT.
        unsafe {
            SendMessageW(
                HWND(hwnd as *mut _),
                msg,
                Some(WPARAM(wparam)),
                Some(LPARAM(lparam)),
            )
        };
    }

    #[test]
    fn classifies_messages() {
        assert_eq!(classify(WM_DISPLAYCHANGE, 32), Some("WM_DISPLAYCHANGE"));
        assert_eq!(classify(WM_DPICHANGED, 0x0060_0060), Some("WM_DPICHANGED"));
        assert!(classify(WM_SETTINGCHANGE, SPI_SETWORKAREA.0 as usize).is_some());
        assert!(classify(WM_SETTINGCHANGE, SPI_SETLOGICALDPIOVERRIDE.0 as usize).is_some());
        // Theme / environment broadcasts come with wParam 0.
        assert_eq!(classify(WM_SETTINGCHANGE, 0), None);
        assert_eq!(classify(WM_CLOSE, 0), None);
    }

    #[test]
    fn synthetic_burst_fires_once_and_stops_cleanly() {
        let fired = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&fired);
        let mut watcher = WindowsDisplayWatcher::new(Duration::from_millis(100));
        watcher
            .watch(Box::new(move || {
                counter.fetch_add(1, Ordering::SeqCst);
            }))
            .expect("watch");
        let hwnd = watcher.hwnd().expect("hwnd");

        // SAFETY: querying our own window.
        let style = unsafe { GetWindowLongW(HWND(hwnd as *mut _), GWL_STYLE) } as u32;
        assert_eq!(style & WS_VISIBLE.0, 0, "watcher window must stay hidden");

        post(hwnd, WM_DISPLAYCHANGE, 32);
        post(hwnd, WM_SETTINGCHANGE, SPI_SETWORKAREA.0 as usize);
        post(hwnd, WM_DISPLAYCHANGE, 32);
        post(hwnd, WM_SETTINGCHANGE, 0); // ignored
        thread::sleep(Duration::from_millis(50));
        assert_eq!(fired.load(Ordering::SeqCst), 0, "fired before debounce");
        thread::sleep(Duration::from_millis(400));
        assert_eq!(fired.load(Ordering::SeqCst), 1, "one callback per burst");

        // A second, later burst fires again.
        post(hwnd, WM_DPICHANGED, 0);
        thread::sleep(Duration::from_millis(400));
        assert_eq!(fired.load(Ordering::SeqCst), 2);

        drop(watcher);
        // SAFETY: IsWindow accepts stale handles.
        assert!(!unsafe { IsWindow(Some(HWND(hwnd as *mut _))) }.as_bool());
    }

    #[test]
    fn unrelated_messages_do_not_fire() {
        let fired = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&fired);
        let mut watcher = WindowsDisplayWatcher::new(Duration::from_millis(50));
        watcher
            .watch(Box::new(move || {
                counter.fetch_add(1, Ordering::SeqCst);
            }))
            .expect("watch");
        let hwnd = watcher.hwnd().expect("hwnd");
        post(hwnd, WM_SETTINGCHANGE, 0);
        thread::sleep(Duration::from_millis(250));
        assert_eq!(fired.load(Ordering::SeqCst), 0);
    }
}
