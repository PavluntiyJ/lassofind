//! KWin's `org.kde.KWin.ScreenShot2`: raw pixels of one output through a pipe.
//!
//! No PNG and no file, so it is an order of magnitude faster than the
//! portal. Older Plasma only answers a process whose installed `.desktop` file
//! has an absolute `Exec` of that very binary and lists the interface under
//! `X-KDE-DBUS-Restricted-Interfaces` (see packaging/linux). Callers fall back
//! to the portal.

use std::collections::HashMap;
use std::io::{PipeReader, Read};
use std::time::Duration;

use vs_core::platform::{PlatformError, PlatformResult};
use zbus::blocking::{Connection, connection};
use zbus::zvariant::{Fd, OwnedValue, Value};

const SERVICE: &str = "org.kde.KWin";
const PATH: &str = "/org/kde/KWin/ScreenShot2";
const INTERFACE: &str = "org.kde.KWin.ScreenShot2";
const TIMEOUT: Duration = Duration::from_secs(2);
/// Largest side we accept from the compositor (guards the allocation).
const MAX_SIDE: u32 = 32_768;

/// Byte order of a 4-byte pixel in memory. The fourth byte is ignored:
/// a screen is always opaque.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelOrder {
    Bgrx,
    Rgbx,
}

/// Maps `QImage::Format` values that need no conversion.
fn channel_order(qimage_format: u32) -> Option<ChannelOrder> {
    match qimage_format {
        // RGB32, ARGB32, ARGB32_Premultiplied: native-endian 0xAARRGGBB.
        4..=6 if cfg!(target_endian = "little") => Some(ChannelOrder::Bgrx),
        // RGBX8888, RGBA8888, RGBA8888_Premultiplied: byte order.
        16..=18 => Some(ChannelOrder::Rgbx),
        _ => None,
    }
}

/// One output, already rendered by KWin and waiting in the pipe.
#[derive(Debug)]
pub struct Shot {
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub order: ChannelOrder,
    pipe: PipeReader,
}

impl Shot {
    fn parse(meta: &HashMap<String, OwnedValue>, pipe: PipeReader) -> PlatformResult<Self> {
        let get = |key: &str| {
            meta.get(key)
                .and_then(|v| u32::try_from(v).ok())
                .ok_or_else(|| PlatformError::Backend(format!("ScreenShot2: no `{key}`")))
        };
        let (width, height, stride) = (get("width")?, get("height")?, get("stride")?);
        let sane = |side: u32| (1..=MAX_SIDE).contains(&side);
        if !sane(width) || !sane(height) || stride < width * 4 || stride > MAX_SIDE * 8 {
            return Err(PlatformError::Backend(format!(
                "ScreenShot2: bad geometry {width}x{height}, stride {stride}"
            )));
        }
        let format = get("format")?;
        let order = channel_order(format).ok_or_else(|| {
            PlatformError::Unsupported(format!("ScreenShot2: pixel format {format}"))
        })?;
        Ok(Self {
            width,
            height,
            stride,
            order,
            pipe,
        })
    }

    pub fn byte_len(&self) -> usize {
        self.stride as usize * self.height as usize
    }

    /// Reads the pixels into `out`, which must hold [`Self::byte_len`] bytes.
    pub fn read_into(mut self, out: &mut [u8]) -> PlatformResult<()> {
        self.pipe
            .read_exact(out)
            .map_err(|e| PlatformError::Backend(format!("ScreenShot2: reading pixels: {e}")))
    }
}

#[derive(Debug, Clone)]
pub struct KwinScreenshot(Connection);

impl KwinScreenshot {
    pub fn connect() -> PlatformResult<Self> {
        connection::Builder::session()
            .and_then(|b| b.method_timeout(TIMEOUT).build())
            .map(Self)
            .map_err(|e| PlatformError::Backend(format!("D-Bus: {e}")))
    }

    fn call<B>(&self, method: &str, body: &B) -> PlatformResult<HashMap<String, OwnedValue>>
    where
        B: serde::Serialize + zbus::zvariant::DynamicType,
    {
        self.0
            .call_method(Some(SERVICE), PATH, Some(INTERFACE), method, body)
            .and_then(|reply| reply.body().deserialize())
            .map_err(|e| match e {
                zbus::Error::MethodError(name, ..) if name.ends_with("NoAuthorized") => {
                    PlatformError::Unsupported("KWin: the app is not authorized".into())
                }
                e => PlatformError::Backend(format!("ScreenShot2.{method}: {e}")),
            })
    }

    /// Freezes one output by connector name (`DP-3`) at native resolution.
    /// `hide_own_windows` leaves this app's windows out of the picture.
    pub fn capture_screen(&self, name: &str, hide_own_windows: bool) -> PlatformResult<Shot> {
        let (reader, writer) = pipe()?;
        let options = HashMap::from([
            ("native-resolution", Value::from(true)),
            ("include-cursor", Value::from(false)),
            ("hide-caller-windows", Value::from(hide_own_windows)),
        ]);
        let meta = self.call("CaptureScreen", &(name, options, Fd::from(&writer)))?;
        // KWin holds its own copy. Ours must go, or a failure never reads as EOF.
        drop(writer);
        Shot::parse(&meta, reader)
    }
}

fn pipe() -> PlatformResult<(PipeReader, std::io::PipeWriter)> {
    std::io::pipe().map_err(|e| PlatformError::Backend(format!("pipe: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta(width: u32, height: u32, stride: u32, format: u32) -> HashMap<String, OwnedValue> {
        [
            ("width", width),
            ("height", height),
            ("stride", stride),
            ("format", format),
        ]
        .map(|(k, v)| (k.to_owned(), OwnedValue::from(v)))
        .into()
    }

    #[test]
    fn reads_exactly_the_announced_pixels() {
        use std::io::Write;
        let (reader, mut writer) = pipe().unwrap();
        writer.write_all(&[7; 24]).unwrap();
        drop(writer);
        let shot = Shot::parse(&meta(2, 2, 12, 16), reader).unwrap();
        assert_eq!(shot.order, ChannelOrder::Rgbx);
        let mut out = vec![0; shot.byte_len()];
        shot.read_into(&mut out).unwrap();
        assert_eq!(out, [7; 24]);
    }

    #[test]
    fn a_truncated_stream_is_an_error() {
        let (reader, writer) = pipe().unwrap();
        drop(writer);
        let shot = Shot::parse(&meta(2, 2, 8, 6), reader).unwrap();
        assert!(shot.read_into(&mut [0; 16]).is_err());
    }

    #[test]
    fn rejects_unknown_formats_and_geometry() {
        for m in [
            meta(2, 2, 8, 30),
            meta(0, 2, 8, 6),
            meta(2, 2, 4, 6),
            meta(u32::MAX, 2, 8, 6),
            HashMap::new(),
        ] {
            assert!(Shot::parse(&m, pipe().unwrap().0).is_err());
        }
    }
}
