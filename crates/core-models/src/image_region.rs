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

    /// Samples a single pixel at `(x, y)` in physical image coordinates (used by the pixel magnifier).
    pub fn sample_rgba(&self, x: u32, y: u32) -> Option<crate::ColorRgba> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let idx = ((y as usize) * (self.width as usize) + (x as usize)) * 4;
        let px = self.rgba.get(idx..idx + 4)?;
        Some(crate::ColorRgba::new(px[0], px[1], px[2], px[3]))
    }

    /// Encodes the RGBA8 buffer as PNG bytes in memory.
    pub fn encode_png(&self) -> Result<Vec<u8>, ModelError> {
        let img = self.to_rgba_image()?;
        let mut cursor = std::io::Cursor::new(Vec::new());
        img.write_to(&mut cursor, image::ImageFormat::Png)
            .map_err(|err| ModelError::ImageEncode(err.to_string()))?;
        Ok(cursor.into_inner())
    }

    /// Saves the RGBA8 buffer to disk as a PNG file.
    pub fn save_png(&self, path: &std::path::Path) -> Result<(), ModelError> {
        let bytes = self.encode_png()?;
        std::fs::write(path, bytes)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ColorRgba;

    #[test]
    fn crop_sample_and_encode_png() {
        let mut rgba = vec![0u8; 4 * 4 * 4];
        // Paint pixel (2, 1) red.
        let idx = (4 + 2) * 4;
        rgba[idx..idx + 4].copy_from_slice(&[255, 0, 0, 255]);

        let region = ImageRegion::from_rgba(4, 4, rgba, Some(RectI32::new(-100, 0, 4, 4)), 2.0)
            .expect("valid region");
        assert_eq!(region.sample_rgba(2, 1), Some(ColorRgba::new(255, 0, 0, 255)));

        let cropped = region.crop(RectU32::new(1, 1, 2, 2)).expect("valid crop");
        assert_eq!((cropped.width, cropped.height), (2, 2));
        assert_eq!(cropped.sample_rgba(1, 0), Some(ColorRgba::new(255, 0, 0, 255)));
        assert_eq!(cropped.screen_bounds, Some(RectI32::new(-99, 1, 2, 2)));

        let png = cropped.encode_png().expect("png encode");
        assert!(png.starts_with(&[0x89, b'P', b'N', b'G']));
    }
}
