//! Shared memory buffers and captured frames.

use std::fs::File;

use crate::i18n::tr;
use image::RgbaImage;
use memmap2::MmapMut;
use rustix::fs::{MemfdFlags, SealFlags, ftruncate, memfd_create};
use vs_core::geometry::{PhysicalPoint, Selection};
use vs_core::image_prep::{LASSO_FILL_OPAQUE, crop_selection};
use vs_platform::capture::kwin::{ChannelOrder, Shot};
use wayland_client::protocol::wl_shm::Format;

pub(super) struct Memory {
    pub file: File,
    pub map: MmapMut,
}

impl Memory {
    pub fn new(len: usize) -> std::io::Result<Self> {
        let fd = memfd_create("lassofind", MemfdFlags::CLOEXEC | MemfdFlags::ALLOW_SEALING)?;
        ftruncate(&fd, len as u64)?;
        // The compositor maps it too: promise that it will never shrink.
        rustix::fs::fcntl_add_seals(&fd, SealFlags::SHRINK | SealFlags::SEAL)?;
        let file = File::from(fd);
        // SAFETY: the memfd is private to us and the compositor, which only
        // reads it, and the seal rules out truncation under the mapping.
        let map = unsafe { MmapMut::map_mut(&file)? };
        Ok(Self { file, map })
    }
}

/// One screen's frozen pixels, in the memory the compositor displays.
pub(super) struct Frame {
    pub memory: Memory,
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub order: ChannelOrder,
}

impl Frame {
    pub fn from_shot(shot: Shot) -> Result<Self, String> {
        let (width, height, stride, order) = (shot.width, shot.height, shot.stride, shot.order);
        let mut memory = Memory::new(shot.byte_len()).map_err(|e| e.to_string())?;
        shot.read_into(&mut memory.map).map_err(|e| e.to_string())?;
        Ok(Self {
            memory,
            width,
            height,
            stride,
            order,
        })
    }

    pub fn from_image(image: &RgbaImage) -> Result<Self, String> {
        let (width, height) = image.dimensions();
        let mut memory = Memory::new(image.as_raw().len()).map_err(|e| e.to_string())?;
        memory.map.copy_from_slice(image.as_raw());
        Ok(Self {
            memory,
            width,
            height,
            stride: width * 4,
            order: ChannelOrder::Rgbx,
        })
    }

    /// The `wl_shm` format, converting the pixels if RGBX is not supported.
    /// XRGB8888 (BGRX in memory) is mandatory for every compositor.
    pub fn shm_format(&mut self, rgbx_supported: bool) -> Format {
        match self.order {
            ChannelOrder::Bgrx => Format::Xrgb8888,
            ChannelOrder::Rgbx if rgbx_supported => Format::Xbgr8888,
            ChannelOrder::Rgbx => {
                for px in self.memory.map.as_chunks_mut::<4>().0 {
                    px.swap(0, 2);
                }
                self.order = ChannelOrder::Bgrx;
                Format::Xrgb8888
            }
        }
    }

    /// Copies only the selected part out of the frame.
    pub fn crop(&self, selection: &Selection) -> Result<RgbaImage, String> {
        let too_small = || {
            tr!(
                "The selected area is too small",
                "Выделенная область слишком мала"
            )
        };
        let area = selection
            .crop_rect(self.width, self.height)
            .ok_or_else(too_small)?;
        let origin = PhysicalPoint {
            x: area.x,
            y: area.y,
        };
        let (left, top) = (area.x as usize * 4, area.y as usize);
        let row_len = area.width as usize * 4;
        let mut pixels = Vec::with_capacity(row_len * area.height as usize);
        for y in top..top + area.height as usize {
            let start = y * self.stride as usize + left;
            for px in self.memory.map[start..start + row_len].as_chunks::<4>().0 {
                pixels.extend_from_slice(&match self.order {
                    ChannelOrder::Bgrx => [px[2], px[1], px[0], 255],
                    ChannelOrder::Rgbx => [px[0], px[1], px[2], 255],
                });
            }
        }
        let image = RgbaImage::from_raw(area.width, area.height, pixels).ok_or_else(too_small)?;
        let local = match selection {
            Selection::Rect { .. } => return Ok(image),
            Selection::Lasso { points } => Selection::Lasso {
                points: points
                    .iter()
                    .map(|p| PhysicalPoint {
                        x: p.x - origin.x,
                        y: p.y - origin.y,
                    })
                    .collect(),
            },
        };
        crop_selection(&image, &local, LASSO_FILL_OPAQUE).map_err(|_| too_small())
    }
}

#[cfg(test)]
mod tests {
    use image::Rgba;
    use vs_core::geometry::PhysicalRect;

    use super::*;

    fn image() -> RgbaImage {
        RgbaImage::from_fn(20, 10, |x, y| Rgba([x as u8, y as u8, 200, 255]))
    }

    #[test]
    fn crop_matches_the_core_for_both_channel_orders() {
        let rect = Selection::Rect {
            rect: PhysicalRect::new(3, 2, 8, 6),
        };
        let lasso = Selection::Lasso {
            points: [(2, 1), (15, 2), (9, 8)]
                .map(|(x, y)| PhysicalPoint { x, y })
                .to_vec(),
        };
        let mut frame = Frame::from_image(&image()).unwrap();
        for _ in 0..2 {
            for s in [&rect, &lasso] {
                let expected = crop_selection(&image(), s, LASSO_FILL_OPAQUE).unwrap();
                assert_eq!(frame.crop(s).unwrap(), expected);
            }
            assert_eq!(frame.shm_format(false), Format::Xrgb8888);
        }
    }

    #[test]
    fn crop_is_clipped_to_the_frame() {
        let frame = Frame::from_image(&image()).unwrap();
        let rect = PhysicalRect::new(10, 5, 100, 100);
        assert_eq!(
            frame.crop(&Selection::Rect { rect }).unwrap().dimensions(),
            (10, 5)
        );
        let outside = PhysicalRect::new(50, 5, 10, 10);
        assert!(frame.crop(&Selection::Rect { rect: outside }).is_err());
    }
}
