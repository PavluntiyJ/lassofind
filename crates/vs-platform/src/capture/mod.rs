//! Screen capture backends.

#[cfg(target_os = "linux")]
pub mod kde;
#[cfg(target_os = "linux")]
pub mod kwin;
mod xcap_backend;

pub use xcap_backend::XcapCapturer;
