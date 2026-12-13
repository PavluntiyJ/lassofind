//! Frame delivery through WebView2 shared memory
//! (`ICoreWebView2Environment12::CreateSharedBuffer` +
//! `ICoreWebView2_17::PostSharedBufferToScript`). The page receives a
//! `sharedbufferreceived` event whose `getBuffer()` is an ArrayBuffer backed
//! by the same memory — no custom-protocol round trip, no IPC serialisation.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use tauri::WebviewWindow;
use tauri::webview::PlatformWebview;
use webview2_com::Microsoft::Web::WebView2::Win32::{
    COREWEBVIEW2_SHARED_BUFFER_ACCESS_READ_WRITE, ICoreWebView2_17, ICoreWebView2Environment12,
};
use windows::core::{HSTRING, Interface, PCWSTR};

/// Main-thread time of the last post (create buffer + memcpy + post), µs.
pub static LAST_POST_US: AtomicU64 = AtomicU64::new(0);

/// Posts `bytes` to the page. Runs on the main (UI) thread via
/// `with_webview`; returns immediately on the calling thread.
pub fn post(w: &WebviewWindow, bytes: Vec<u8>, additional_json: String) -> tauri::Result<()> {
    w.with_webview(move |pw| {
        let t = Instant::now();
        // SAFETY: COM calls on the UI thread that owns the webview.
        if let Err(e) = unsafe { post_on_ui_thread(&pw, &bytes, &additional_json) } {
            eprintln!("shared buffer post failed: {e}");
        }
        LAST_POST_US.store(t.elapsed().as_micros() as u64, Ordering::Relaxed);
    })
}

unsafe fn post_on_ui_thread(
    pw: &PlatformWebview,
    bytes: &[u8],
    additional_json: &str,
) -> windows::core::Result<()> {
    // SAFETY: interfaces obtained from the live webview; the buffer pointer
    // is valid for `bytes.len()` bytes until the buffer is released.
    unsafe {
        let env: ICoreWebView2Environment12 = pw.environment().cast()?;
        let core: ICoreWebView2_17 = pw.controller().CoreWebView2()?.cast()?;
        let buffer = env.CreateSharedBuffer(bytes.len() as u64)?;
        let mut ptr: *mut u8 = std::ptr::null_mut();
        buffer.Buffer(&mut ptr)?;
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr, bytes.len());
        let json = HSTRING::from(additional_json);
        core.PostSharedBufferToScript(
            &buffer,
            COREWEBVIEW2_SHARED_BUFFER_ACCESS_READ_WRITE,
            PCWSTR(json.as_ptr()),
        )
    }
}
