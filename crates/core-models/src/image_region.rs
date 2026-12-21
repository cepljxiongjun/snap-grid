use image::{ImageBuffer, Rgba, RgbaImage};
use serde::{Deserialize, Serialize};

use crate::{ModelError, RectI32, RectU32};

/// A captured or cropped RGBA8 image region with desktop coordinate metadata.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ImageRegion {
    /// Pixel width of the RGBA8 buffer.
    pub width: u32,
    /// Pixel height of the RGBA8 buffer.
    pub height: u32,
    /// Tightly packed RGBA8 pixel buffer (`width * height * 4` bytes).
    pub rgba: Vec<u8>,
    /// Origin rectangle in virtual desktop coordinates, if captured from screen.
    pub screen_bounds: Option<RectI32>,
    /// Display DPI scale factor at capture time (1.0 on standard displays).
    pub scale_factor: f32,
}

impl ImageRegion {
    /// Creates an [`ImageRegion`] from a raw RGBA8 buffer after verifying its size.
    pub fn from_rgba(
        width: u32,
        height: u32,
        rgba: Vec<u8>,
        screen_bounds: Option<RectI32>,
        scale_factor: f32,
    ) -> Result<Self, ModelError> {
        let expected = (width as usize)
            .saturating_mul(height as usize)
            .saturating_mul(4);
        if rgba.len() != expected {
            return Err(ModelError::InvalidPixelBuffer {
                width,
                height,
                expected,
                actual: rgba.len(),
            });
        }
        Ok(Self {
            width,
            height,
            rgba,
            screen_bounds,
            scale_factor,
        })
    }

    /// Creates an [`ImageRegion`] from an [`image::RgbaImage`].
    pub fn from_rgba_image(
        img: RgbaImage,
        screen_bounds: Option<RectI32>,
        scale_factor: f32,
    ) -> Self {
        let (width, height) = img.dimensions();
        Self {
            width,
            height,
            rgba: img.into_raw(),
            screen_bounds,
            scale_factor,
        }
    }

    /// Converts this region into an [`image::RgbaImage`].
    pub fn to_rgba_image(&self) -> Result<RgbaImage, ModelError> {
        ImageBuffer::<Rgba<u8>, Vec<u8>>::from_raw(self.width, self.height, self.rgba.clone())
            .ok_or(ModelError::InvalidPixelBuffer {
                width: self.width,
                height: self.height,
                expected: (self.width as usize) * (self.height as usize) * 4,
                actual: self.rgba.len(),
            })
    }

    /// Crops a sub-region in local image coordinates.
    pub fn crop(&self, region: RectU32) -> Result<Self, ModelError> {
        let clamped = region.clamp_to(self.width, self.height);
        if clamped.is_empty() {
            return Err(ModelError::InvalidCropRegion {
                region,
                image_width: self.width,
                image_height: self.height,
            });
        }

        let mut out = Vec::with_capacity((clamped.width * clamped.height * 4) as usize);
        let stride = (self.width as usize) * 4;
        let row_bytes = (clamped.width as usize) * 4;
        let x_offset = (clamped.x as usize) * 4;

        for row in clamped.y..(clamped.y + clamped.height) {
            let start = (row as usize) * stride + x_offset;
            out.extend_from_slice(&self.rgba[start..start + row_bytes]);
        }

        let screen_bounds = self.screen_bounds.map(|b| RectI32 {
            x: b.x + clamped.x as i32,
            y: b.y + clamped.y as i32,
            width: clamped.width,
            height: clamped.height,
        });

        Ok(Self {
            width: clamped.width,
            height: clamped.height,
            rgba: out,
            screen_bounds,
            scale_factor: self.scale_factor,
        })
    }
}
