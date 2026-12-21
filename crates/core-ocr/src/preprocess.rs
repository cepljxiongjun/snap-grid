//! Pure-Rust OCR image preprocessing pipeline tuned for screen captures.
//!
//! `Windows.Media.Ocr` (and most document OCR engines) are trained on high-DPI black-text-on-white
//! scans, whereas desktop screenshots often have:
//! - Small 11–14px ClearType subpixel-antialiased fonts (RGB color fringes corrupt thin glyphs like `X` into `*`)
//! - Dark-mode UI backgrounds (light text on dark slate)
//! - Low contrast gray text or tight crops touching image borders
//!
//! [`preprocess_for_ocr`] normalizes these conditions deterministically:
//! 1. Converts RGBA8 -> Rec.709 luminance grayscale (removes ClearType RGB color fringes)
//! 2. Detects dark backgrounds via border/histogram median luminance and auto-inverts to black-on-white
//! 3. Applies percentile contrast stretching (2%–98%) to boost faded screen text
//! 4. Smartly upscales screen crops (3x for <=850px, 2x for <=1300px, clamped by `max_dim`)
//! 5. Applies a mild 3x3 unsharp mask to crisp up diagonal strokes (`X`, `K`, `W`, CJK strokes)
//! 6. Adds a solid white quiet-zone border (`pad_px`) so border-adjacent glyphs are never clipped

use core_models::{ImageRegion, ModelError};
use image::{GrayImage, Luma, imageops::FilterType};

/// Result of preprocessing an [`ImageRegion`] for OCR along with inverse coordinate transform metadata.
#[derive(Debug, Clone)]
pub struct PreprocessedOcrImage {
    /// Final width including white padding border.
    pub width: u32,
    /// Final height including white padding border.
    pub height: u32,
    /// Premultiplied BGRA8 buffer ready for WinRT `SoftwareBitmap` (grayscale R=G=B, A=255).
    pub bgra_premul: Vec<u8>,
    /// Scale factor applied to the original image dimensions.
    pub scale: f32,
    /// White border padding (in scaled pixels) added around all 4 edges.
    pub pad_px: u32,
    /// Whether the image was detected as dark-background and inverted.
    pub inverted: bool,
}

impl PreprocessedOcrImage {
    /// Maps a bounding box from preprocessed image coordinates back to original `ImageRegion` coordinates.
    pub fn map_rect_to_original(
        &self,
        x: f32,
        y: f32,
        width: f32,
        height: f32,
    ) -> (f32, f32, f32, f32) {
        let pad = self.pad_px as f32;
        let inv = if self.scale > 0.01 {
            1.0 / self.scale
        } else {
            1.0
        };
        (
            ((x - pad) * inv).max(0.0),
            ((y - pad) * inv).max(0.0),
            (width * inv).max(1.0),
            (height * inv).max(1.0),
        )
    }
}

/// Runs the full screen-OCR preprocessing pipeline on `region`.
pub fn preprocess_for_ocr(
    region: &ImageRegion,
    max_dim: u32,
    enhance: bool,
) -> Result<PreprocessedOcrImage, ModelError> {
    let orig_w = region.width;
    let orig_h = region.height;
    let max_dim = max_dim.max(256);
    let pad_px = if enhance { 32u32 } else { 16u32 };
    let usable_max = max_dim.saturating_sub(pad_px * 2).max(64);

    // Choose upscale factor for typical desktop screen text so glyph height lands in ~28–42px.
    let longest = orig_w.max(orig_h).max(1);
    let desired_scale: f32 = if longest > usable_max {
        usable_max as f32 / longest as f32
    } else if !enhance {
        if longest < 200 { 2.0 } else { 1.0 }
    } else if longest <= 850 {
        (3.0f32).min(usable_max as f32 / longest as f32)
    } else if longest <= 1300 {
        (2.0f32).min(usable_max as f32 / longest as f32)
    } else {
        (1.5f32).min(usable_max as f32 / longest as f32)
    };

    let target_w = ((orig_w as f32) * desired_scale).round().max(1.0) as u32;
    let target_h = ((orig_h as f32) * desired_scale).round().max(1.0) as u32;
    let actual_scale = target_w as f32 / orig_w.max(1) as f32;

    if !enhance {
        // Minimal mode: direct resize + white border, no grayscale/inversion/sharpen.
        let mut rgba_img = region.to_rgba_image()?;
        if target_w != orig_w || target_h != orig_h {
            rgba_img = image::imageops::resize(&rgba_img, target_w, target_h, FilterType::CatmullRom);
        }
        let out_w = target_w + pad_px * 2;
        let out_h = target_h + pad_px * 2;
        let mut bgra_premul = vec![255u8; (out_w * out_h * 4) as usize];
        let src_raw = rgba_img.into_raw();
        for y in 0..target_h {
            let dst_row = ((y + pad_px) as usize) * (out_w as usize) * 4;
            let src_row = (y as usize) * (target_w as usize) * 4;
            for x in 0..target_w {
                let s = src_row + (x as usize) * 4;
                let d = dst_row + ((x + pad_px) as usize) * 4;
                let a = src_raw[s + 3] as u16;
                // Composite onto white background so semi-transparent pixels stay clean.
                let inv_a = 255 - a;
                let r = ((src_raw[s] as u16 * a + 255 * inv_a + 127) / 255) as u8;
                let g = ((src_raw[s + 1] as u16 * a + 255 * inv_a + 127) / 255) as u8;
                let b = ((src_raw[s + 2] as u16 * a + 255 * inv_a + 127) / 255) as u8;
                bgra_premul[d] = b;
                bgra_premul[d + 1] = g;
                bgra_premul[d + 2] = r;
                bgra_premul[d + 3] = 255;
            }
        }
        return Ok(PreprocessedOcrImage {
            width: out_w,
            height: out_h,
            bgra_premul,
            scale: actual_scale,
            pad_px,
            inverted: false,
        });
    }

    // Step 1: Convert RGBA8 -> Rec.709 luminance grayscale (composited over white).
    let mut gray_buf = Vec::with_capacity((orig_w * orig_h) as usize);
    let mut hist = [0u32; 256];
    for px in region.rgba.chunks_exact(4) {
        let a = px[3] as u32;
        let inv_a = 255 - a;
        let r = (px[0] as u32 * a + 255 * inv_a + 127) / 255;
        let g = (px[1] as u32 * a + 255 * inv_a + 127) / 255;
        let b = (px[2] as u32 * a + 255 * inv_a + 127) / 255;
        // Rec.709 luminance: 0.2126 R + 0.7152 G + 0.0722 B
        let luma = ((2126 * r + 7152 * g + 722 * b + 5000) / 10000).min(255) as u8;
        gray_buf.push(luma);
        hist[luma as usize] += 1;
    }

    // Step 2: Detect dark-mode background (median luminance < 124) and auto-invert.
    let total_px = gray_buf.len().max(1) as u32;
    let median = histogram_percentile(&hist, total_px, 0.50);
    let inverted = median < 124;
    if inverted {
        for v in &mut gray_buf {
            *v = 255 - *v;
        }
        hist.reverse();
    }

    // Step 3: Gentle percentile contrast stretch (1%..=96%) to make background crisp white and ink crisp dark.
    let p_low = histogram_percentile(&hist, total_px, 0.01) as f32;
    let p_high = histogram_percentile(&hist, total_px, 0.96) as f32;
    let span = (p_high - p_low).max(16.0);
    for v in &mut gray_buf {
        let norm = ((*v as f32 - p_low) / span).clamp(0.0, 1.0);
        // Mild gamma boost (<1 darkens midtones slightly, >1 pushes near-white background to 255)
        let stretched = (norm * 255.0).round().clamp(0.0, 255.0) as u8;
        *v = stretched;
    }

    let mut gray_img = GrayImage::from_raw(orig_w, orig_h, gray_buf).ok_or(
        ModelError::InvalidPixelBuffer {
            width: orig_w,
            height: orig_h,
            expected: (orig_w * orig_h) as usize,
            actual: 0,
        },
    )?;

    // Step 4: High-quality upscaling (CatmullRom preserves sharp glyph edges better than bilinear).
    if target_w != orig_w || target_h != orig_h {
        let filter = if target_w >= orig_w {
            FilterType::CatmullRom
        } else {
            FilterType::Lanczos3
        };
        gray_img = image::imageops::resize(&gray_img, target_w, target_h, filter);
    }

    // Step 5: Mild 3x3 unsharp mask to sharpen diagonal strokes (prevents `X` blurring into `*`).
    let sharpened = unsharp_3x3(&gray_img, 0.55);

    // Step 6: Embed into a solid white quiet-zone border as premultiplied BGRA8.
    let out_w = target_w + pad_px * 2;
    let out_h = target_h + pad_px * 2;
    let mut bgra_premul = vec![255u8; (out_w * out_h * 4) as usize];

    for y in 0..target_h {
        let dst_row = ((y + pad_px) as usize) * (out_w as usize) * 4;
        for x in 0..target_w {
            let v = sharpened.get_pixel(x, y).0[0];
            let d = dst_row + ((x + pad_px) as usize) * 4;
            bgra_premul[d] = v;
            bgra_premul[d + 1] = v;
            bgra_premul[d + 2] = v;
            bgra_premul[d + 3] = 255;
        }
    }

    Ok(PreprocessedOcrImage {
        width: out_w,
        height: out_h,
        bgra_premul,
        scale: actual_scale,
        pad_px,
        inverted,
    })
}

fn histogram_percentile(hist: &[u32; 256], total: u32, pct: f32) -> u8 {
    let target = ((total as f32) * pct).round() as u32;
    let mut acc = 0u32;
    for (idx, &count) in hist.iter().enumerate() {
        acc = acc.saturating_add(count);
        if acc >= target {
            return idx as u8;
        }
    }
    255
}

/// Fast 3x3 unsharp mask: `out = orig + amount * (orig - box_blur_3x3(orig))`.
fn unsharp_3x3(src: &GrayImage, amount: f32) -> GrayImage {
    let (w, h) = src.dimensions();
    if w < 3 || h < 3 {
        return src.clone();
    }
    let mut out = src.clone();
    let raw = src.as_raw();
    let stride = w as usize;

    for y in 1..(h as usize - 1) {
        for x in 1..(w as usize - 1) {
            let center = raw[y * stride + x] as f32;
            let sum = raw[(y - 1) * stride + (x - 1)] as u32
                + raw[(y - 1) * stride + x] as u32
                + raw[(y - 1) * stride + (x + 1)] as u32
                + raw[y * stride + (x - 1)] as u32
                + raw[y * stride + x] as u32
                + raw[y * stride + (x + 1)] as u32
                + raw[(y + 1) * stride + (x - 1)] as u32
                + raw[(y + 1) * stride + x] as u32
                + raw[(y + 1) * stride + (x + 1)] as u32;
            let blur = sum as f32 / 9.0;
            let val = (center + amount * (center - blur)).round().clamp(0.0, 255.0) as u8;
            out.put_pixel(x as u32, y as u32, Luma([val]));
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dark_background_is_inverted_and_upscaled_with_white_border() {
        // 100x40 dark slate background with a bright white pixel in the middle.
        let mut rgba = vec![0u8; 100 * 40 * 4];
        for px in rgba.chunks_exact_mut(4) {
            px.copy_from_slice(&[20, 24, 34, 255]);
        }
        let mid = (20 * 100 + 50) * 4;
        rgba[mid..mid + 4].copy_from_slice(&[245, 248, 255, 255]);

        let region = ImageRegion::from_rgba(100, 40, rgba, None, 1.0).expect("valid region");
        let prep = preprocess_for_ocr(&region, 2600, true).expect("preprocess ok");

        assert!(prep.inverted, "dark background should be auto-inverted");
        assert!((prep.scale - 3.0).abs() < 0.05, "small crop should upscale 3x");
        assert_eq!(prep.width, 300 + prep.pad_px * 2);
        assert_eq!(prep.height, 120 + prep.pad_px * 2);

        // Top-left padding corner must be pure white (255, 255, 255, 255).
        assert_eq!(&prep.bgra_premul[0..4], &[255, 255, 255, 255]);

        // Inverse coordinate mapping round-trips cleanly.
        let (ox, oy, ow, oh) = prep.map_rect_to_original(
            prep.pad_px as f32 + 30.0,
            prep.pad_px as f32 + 15.0,
            60.0,
            30.0,
        );
        assert!((ox - 10.0).abs() < 0.1);
        assert!((oy - 5.0).abs() < 0.1);
        assert!((ow - 20.0).abs() < 0.1);
        assert!((oh - 10.0).abs() < 0.1);
    }
}
