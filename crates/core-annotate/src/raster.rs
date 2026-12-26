use std::sync::OnceLock;

use ab_glyph::{Font, FontVec, PxScale, ScaleFont, point};
use core_models::{ColorRgba, ImageRegion, ModelError, Point2D, RectI32};
use thiserror::Error;
use tiny_skia::{
    Color, FillRule, LineCap, LineJoin, Paint, PathBuilder, Pixmap, Rect, Stroke, Transform,
};

use crate::{AnnotationItem, AnnotationKind, StrokeStyle, contrasting_label_color};

/// Errors produced during vector annotation rasterization.
#[derive(Debug, Error)]
pub enum AnnotateError {
    #[error("failed to create tiny-skia pixmap for dimensions {width}x{height}")]
    InvalidPixmap { width: u32, height: u32 },

    #[error("image model error: {0}")]
    Model(#[from] ModelError),
}

/// Optional settings passed to [`rasterize_annotations_with_options`].
#[derive(Debug, Default, Clone, Copy)]
pub struct RasterOptions<'a> {
    /// Optional TTF/OTF font bytes for rendering [`AnnotationKind::Text`] via [`ab_glyph`].
    /// When `None`, the rasterizer attempts to load a system sans-serif font and falls back
    /// to a built-in pure-Rust bitmap font.
    pub font_data: Option<&'a [u8]>,
}

/// Renders a list of vector [`AnnotationItem`]s onto a cloned [`ImageRegion`] using [`tiny_skia`],
/// block-averaging mosaic filtering, and [`ab_glyph`] text rendering.
pub fn rasterize_annotations(
    base: &ImageRegion,
    items: &[AnnotationItem],
) -> Result<ImageRegion, AnnotateError> {
    rasterize_annotations_with_options(base, items, RasterOptions::default())
}

/// Renders vector [`AnnotationItem`]s onto a cloned [`ImageRegion`] with custom [`RasterOptions`].
pub fn rasterize_annotations_with_options(
    base: &ImageRegion,
    items: &[AnnotationItem],
    options: RasterOptions<'_>,
) -> Result<ImageRegion, AnnotateError> {
    if items.is_empty() {
        return Ok(base.clone());
    }

    let mut pixmap =
        Pixmap::new(base.width, base.height).ok_or(AnnotateError::InvalidPixmap {
            width: base.width,
            height: base.height,
        })?;

    // Copy straight RGBA8 into tiny-skia's premultiplied RGBA8 buffer.
    let dst = pixmap.data_mut();
    for (src_px, dst_px) in base.rgba.chunks_exact(4).zip(dst.chunks_exact_mut(4)) {
        let a = src_px[3] as u16;
        dst_px[0] = ((src_px[0] as u16 * a + 127) / 255) as u8;
        dst_px[1] = ((src_px[1] as u16 * a + 127) / 255) as u8;
        dst_px[2] = ((src_px[2] as u16 * a + 127) / 255) as u8;
        dst_px[3] = src_px[3];
    }

    let custom_font = options
        .font_data
        .and_then(|bytes| FontVec::try_from_vec(bytes.to_vec()).ok());
    let font_ref: Option<&FontVec> = match custom_font.as_ref() {
        Some(f) => Some(f),
        None => system_fallback_font(),
    };

    for item in items {
        draw_item(&mut pixmap, &item.kind, font_ref);
    }

    // Convert premultiplied RGBA8 back to straight RGBA8 for ImageRegion.
    let mut out_rgba = vec![0u8; base.rgba.len()];
    for (src_px, dst_px) in pixmap.data().chunks_exact(4).zip(out_rgba.chunks_exact_mut(4)) {
        let a = src_px[3];
        if a == 0 {
            dst_px.copy_from_slice(&[0, 0, 0, 0]);
        } else if a == 255 {
            dst_px.copy_from_slice(src_px);
        } else {
            let a_u16 = a as u16;
            dst_px[0] = ((src_px[0] as u16 * 255) / a_u16).min(255) as u8;
            dst_px[1] = ((src_px[1] as u16 * 255) / a_u16).min(255) as u8;
            dst_px[2] = ((src_px[2] as u16 * 255) / a_u16).min(255) as u8;
            dst_px[3] = a;
        }
    }

    Ok(ImageRegion::from_rgba(
        base.width,
        base.height,
        out_rgba,
        base.screen_bounds,
        base.scale_factor,
    )?)
}

fn to_paint(color: ColorRgba) -> Paint<'static> {
    let mut paint = Paint::default();
    paint.set_color(Color::from_rgba8(color.r, color.g, color.b, color.a));
    paint.anti_alias = true;
    paint
}

fn to_stroke(style: StrokeStyle) -> Stroke {
    Stroke {
        width: style.width.max(0.5),
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Stroke::default()
    }
}

fn draw_item(pixmap: &mut Pixmap, kind: &AnnotationKind, font: Option<&FontVec>) {
    match kind {
        AnnotationKind::Rectangle { bounds, stroke } => {
            if let Some(rect) = Rect::from_xywh(
                bounds.x as f32,
                bounds.y as f32,
                bounds.width as f32,
                bounds.height as f32,
            ) {
                let mut pb = PathBuilder::new();
                pb.push_rect(rect);
                if let Some(path) = pb.finish() {
                    let paint = to_paint(stroke.color);
                    pixmap.stroke_path(
                        &path,
                        &paint,
                        &to_stroke(*stroke),
                        Transform::identity(),
                        None,
                    );
                }
            }
        }
        AnnotationKind::Ellipse { bounds, stroke } => {
            if let Some(rect) = Rect::from_xywh(
                bounds.x as f32,
                bounds.y as f32,
                bounds.width as f32,
                bounds.height as f32,
            ) && let Some(path) = PathBuilder::from_oval(rect)
            {
                let paint = to_paint(stroke.color);
                pixmap.stroke_path(
                    &path,
                    &paint,
                    &to_stroke(*stroke),
                    Transform::identity(),
                    None,
                );
            }
        }
        AnnotationKind::Arrow {
            start,
            end,
            stroke,
            head_length,
        } => {
            let mut pb = PathBuilder::new();
            pb.move_to(start.x, start.y);
            pb.line_to(end.x, end.y);

            let angle = (end.y - start.y).atan2(end.x - start.x);
            let wing_angle = 0.45_f32;
            let len = head_length.max(6.0);
            let left_x = end.x - len * (angle - wing_angle).cos();
            let left_y = end.y - len * (angle - wing_angle).sin();
            let right_x = end.x - len * (angle + wing_angle).cos();
            let right_y = end.y - len * (angle + wing_angle).sin();

            pb.move_to(left_x, left_y);
            pb.line_to(end.x, end.y);
            pb.line_to(right_x, right_y);

            if let Some(path) = pb.finish() {
                let paint = to_paint(stroke.color);
                pixmap.stroke_path(
                    &path,
                    &paint,
                    &to_stroke(*stroke),
                    Transform::identity(),
                    None,
                );
            }
        }
        AnnotationKind::Freehand { points, stroke } => {
            if let Some((first, rest)) = points.split_first() {
                let mut pb = PathBuilder::new();
                pb.move_to(first.x, first.y);
                for pt in rest {
                    pb.line_to(pt.x, pt.y);
                }
                if let Some(path) = pb.finish() {
                    let paint = to_paint(stroke.color);
                    pixmap.stroke_path(
                        &path,
                        &paint,
                        &to_stroke(*stroke),
                        Transform::identity(),
                        None,
                    );
                }
            }
        }
        AnnotationKind::Mosaic { bounds, block_size } => {
            apply_mosaic(pixmap, *bounds, (*block_size).max(2));
        }
        AnnotationKind::Text {
            origin,
            content,
            color,
            font_size,
        } => {
            if content.is_empty() {
                return;
            }
            if let Some(font) = font {
                draw_text_ab_glyph(pixmap, *origin, content, *color, (*font_size).max(8.0), font);
            } else {
                draw_text_bitmap_fallback(pixmap, *origin, content, *color, (*font_size).max(8.0));
            }
        }
        AnnotationKind::StepNumber {
            center,
            number,
            color,
            radius,
        } => {
            let r = (*radius).max(8.0);
            if let Some(path) = PathBuilder::from_circle(center.x, center.y, r) {
                let paint = to_paint(*color);
                pixmap.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
            }

            let label = number.to_string();
            let text_color = contrasting_label_color(*color);
            let font_size = if label.len() >= 2 {
                r * 1.15
            } else {
                r * 1.35
            };

            if let Some(font) = font {
                let scale = PxScale::from(font_size);
                let scaled = font.as_scaled(scale);
                let mut text_w = 0.0_f32;
                let mut prev = None;
                for ch in label.chars() {
                    let glyph_id = scaled.glyph_id(ch);
                    if let Some(p) = prev {
                        text_w += scaled.kern(p, glyph_id);
                    }
                    text_w += scaled.h_advance(glyph_id);
                    prev = Some(glyph_id);
                }
                let cap_h = scaled.ascent() * 0.72;
                let origin = Point2D::new(
                    center.x - text_w * 0.5,
                    center.y + cap_h * 0.5 - scaled.ascent(),
                );
                draw_text_ab_glyph(pixmap, origin, &label, text_color, font_size, font);
            } else {
                let scale = (font_size / 8.0).round().max(1.0);
                let approx_w = (label.chars().count() as f32) * 6.0 * scale - scale;
                let approx_h = 7.0 * scale;
                let origin = Point2D::new(center.x - approx_w * 0.5, center.y - approx_h * 0.5);
                draw_text_bitmap_fallback(pixmap, origin, &label, text_color, font_size);
            }
        }
    }
}

/// Applies strong opaque pixelation (mosaic) directly onto `pixmap` within `bounds`.
///
/// For privacy-sized blocks (`block_size >= 6`), applies coarse block averaging followed by
/// 3×3 block-neighborhood diffusion and subtle deterministic block tone mixing so high-contrast
/// characters (black text on white background) cannot be reconstructed from block silhouettes.
fn apply_mosaic(pixmap: &mut Pixmap, bounds: RectI32, block_size: u32) {
    let img_w = pixmap.width() as i32;
    let img_h = pixmap.height() as i32;
    if img_w <= 0 || img_h <= 0 || bounds.is_empty() {
        return;
    }

    let x0 = bounds.x.clamp(0, img_w);
    let y0 = bounds.y.clamp(0, img_h);
    let x1 = bounds.x.saturating_add(bounds.width as i32).clamp(0, img_w);
    let y1 = bounds.y.saturating_add(bounds.height as i32).clamp(0, img_h);
    if x0 >= x1 || y0 >= y1 {
        return;
    }

    let step = (block_size as i32).max(2);
    let stride = pixmap.width() as usize * 4;
    let data = pixmap.data_mut();

    let cols = ((x1 - x0) + step - 1) / step;
    let rows = ((y1 - y0) + step - 1) / step;
    let mut grid = vec![[0u8; 4]; (rows * cols) as usize];

    for gy in 0..rows {
        let by = y0 + gy * step;
        let cell_y1 = (by + step).min(y1);
        for gx in 0..cols {
            let bx = x0 + gx * step;
            let cell_x1 = (bx + step).min(x1);
            let mut sum_r = 0u64;
            let mut sum_g = 0u64;
            let mut sum_b = 0u64;
            let mut sum_a = 0u64;
            let mut count = 0u64;

            for py in by..cell_y1 {
                let row_off = (py as usize) * stride;
                for px in bx..cell_x1 {
                    let off = row_off + (px as usize) * 4;
                    sum_r += data[off] as u64;
                    sum_g += data[off + 1] as u64;
                    sum_b += data[off + 2] as u64;
                    sum_a += data[off + 3] as u64;
                    count += 1;
                }
            }

            if count > 0 {
                grid[(gy * cols + gx) as usize] = [
                    (sum_r / count) as u8,
                    (sum_g / count) as u8,
                    (sum_b / count) as u8,
                    (sum_a / count) as u8,
                ];
            }
        }
    }

    // For real privacy redaction (step >= 6), diffuse each block with its 3×3 block neighborhood
    // and add deterministic micro-dither so stroke edges of underlying letters are completely erased.
    let final_grid = if step >= 6 {
        let mut diffused = vec![[0u8; 4]; grid.len()];
        for gy in 0..rows {
            for gx in 0..cols {
                let mut acc_r = 0u32;
                let mut acc_g = 0u32;
                let mut acc_b = 0u32;
                let mut w_sum = 0u32;

                for dy in -1..=1 {
                    let ny = (gy + dy).clamp(0, rows - 1);
                    for dx in -1..=1 {
                        let nx = (gx + dx).clamp(0, cols - 1);
                        let w = if dx == 0 && dy == 0 {
                            2u32
                        } else if dx == 0 || dy == 0 {
                            2u32
                        } else {
                            1u32
                        };
                        let c = grid[(ny * cols + nx) as usize];
                        acc_r += c[0] as u32 * w;
                        acc_g += c[1] as u32 * w;
                        acc_b += c[2] as u32 * w;
                        w_sum += w;
                    }
                }

                // Deterministic tile hash breaks up residual letter-baseline alignment.
                let hash = ((gx as u32).wrapping_mul(374_761_393)
                    ^ (gy as u32).wrapping_mul(668_265_263))
                    .wrapping_mul(1_274_126_177);
                let jitter = ((hash >> 24) as i32 % 17) - 8;

                let r = ((acc_r / w_sum) as i32 + jitter).clamp(0, 255) as u8;
                let g = ((acc_g / w_sum) as i32 + jitter).clamp(0, 255) as u8;
                let b = ((acc_b / w_sum) as i32 + jitter).clamp(0, 255) as u8;
                diffused[(gy * cols + gx) as usize] = [r, g, b, 255];
            }
        }
        diffused
    } else {
        grid
    };

    for gy in 0..rows {
        let by = y0 + gy * step;
        let cell_y1 = (by + step).min(y1);
        for gx in 0..cols {
            let bx = x0 + gx * step;
            let cell_x1 = (bx + step).min(x1);
            let tile = final_grid[(gy * cols + gx) as usize];
            for py in by..cell_y1 {
                let row_off = (py as usize) * stride;
                for px in bx..cell_x1 {
                    let off = row_off + (px as usize) * 4;
                    data[off..off + 4].copy_from_slice(&tile);
                }
            }
        }
    }
}

/// Renders anti-aliased UTF-8 text via [`ab_glyph`] onto premultiplied `pixmap`.
fn draw_text_ab_glyph(
    pixmap: &mut Pixmap,
    origin: Point2D,
    content: &str,
    color: ColorRgba,
    font_size: f32,
    font: &FontVec,
) {
    let scale = PxScale::from(font_size);
    let scaled_font = font.as_scaled(scale);
    let img_w = pixmap.width() as i32;
    let img_h = pixmap.height() as i32;
    let line_height = scaled_font.height() + scaled_font.line_gap();
    let ascent = scaled_font.ascent();

    let mut caret_x = origin.x;
    let mut baseline_y = origin.y + ascent;
    let mut prev_glyph = None;

    for ch in content.chars() {
        if ch == '\n' {
            caret_x = origin.x;
            baseline_y += line_height;
            prev_glyph = None;
            continue;
        }

        let glyph_id = scaled_font.glyph_id(ch);
        if let Some(prev) = prev_glyph {
            caret_x += scaled_font.kern(prev, glyph_id);
        }
        prev_glyph = Some(glyph_id);

        let glyph = glyph_id.with_scale_and_position(scale, point(caret_x, baseline_y));
        if let Some(outlined) = font.outline_glyph(glyph) {
            let bounds = outlined.px_bounds();
            let min_x = bounds.min.x.floor() as i32;
            let min_y = bounds.min.y.floor() as i32;
            let data = pixmap.data_mut();
            let stride = img_w as usize * 4;

            outlined.draw(|gx, gy, coverage| {
                let px = min_x + gx as i32;
                let py = min_y + gy as i32;
                if px < 0 || py < 0 || px >= img_w || py >= img_h {
                    return;
                }
                let alpha = (coverage.clamp(0.0, 1.0) * (color.a as f32 / 255.0)).clamp(0.0, 1.0);
                if alpha <= 0.001 {
                    return;
                }
                let off = (py as usize) * stride + (px as usize) * 4;
                blend_premul_pixel(&mut data[off..off + 4], color, alpha);
            });
        }

        caret_x += scaled_font.h_advance(glyph_id);
    }
}

/// Blends straight `color` with effective `alpha` onto a premultiplied RGBA8 destination pixel.
fn blend_premul_pixel(dst: &mut [u8], color: ColorRgba, alpha: f32) {
    let inv = 1.0 - alpha;
    let sr = (color.r as f32) * alpha;
    let sg = (color.g as f32) * alpha;
    let sb = (color.b as f32) * alpha;
    let sa = 255.0 * alpha;

    dst[0] = (sr + dst[0] as f32 * inv).round().clamp(0.0, 255.0) as u8;
    dst[1] = (sg + dst[1] as f32 * inv).round().clamp(0.0, 255.0) as u8;
    dst[2] = (sb + dst[2] as f32 * inv).round().clamp(0.0, 255.0) as u8;
    dst[3] = (sa + dst[3] as f32 * inv).round().clamp(0.0, 255.0) as u8;
}

/// Discovers and caches a CJK-capable system sans-serif TTF/TTC font for text rasterization.
fn system_fallback_font() -> Option<&'static FontVec> {
    static FONT: OnceLock<Option<FontVec>> = OnceLock::new();
    FONT.get_or_init(|| {
        let candidates: &[&str] = &[
            // Windows (CJK-capable first so Chinese & English both render crisply)
            r"C:\Windows\Fonts\msyh.ttc",
            r"C:\Windows\Fonts\msyh.ttf",
            r"C:\Windows\Fonts\simhei.ttf",
            r"C:\Windows\Fonts\Deng.ttf",
            r"C:\Windows\Fonts\simsun.ttc",
            r"C:\Windows\Fonts\segoeui.ttf",
            r"C:\Windows\Fonts\arial.ttf",
            // Linux (Noto CJK / WenQuanYi first, then DejaVu/Liberation)
            "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/truetype/noto/NotoSansSC-Regular.otf",
            "/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc",
            "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
            "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
            "/usr/share/fonts/truetype/ubuntu/Ubuntu-R.ttf",
            // macOS
            "/System/Library/Fonts/PingFang.ttc",
            "/System/Library/Fonts/STHeiti Medium.ttc",
            "/System/Library/Fonts/Supplemental/Arial.ttf",
            "/System/Library/Fonts/SFNS.ttf",
        ];
        for path in candidates {
            if let Ok(bytes) = std::fs::read(path)
                && let Ok(font) = FontVec::try_from_vec_and_index(bytes, 0)
            {
                return Some(font);
            }
        }
        None
    })
    .as_ref()
}

/// Minimal pure-Rust crisp block fallback used only if no TTF font is supplied or installed.
fn draw_text_bitmap_fallback(
    pixmap: &mut Pixmap,
    origin: Point2D,
    content: &str,
    color: ColorRgba,
    font_size: f32,
) {
    let scale = ((font_size / 8.0).round() as i32).max(1);
    let img_w = pixmap.width() as i32;
    let img_h = pixmap.height() as i32;
    let stride = img_w as usize * 4;
    let data = pixmap.data_mut();
    let alpha = color.a as f32 / 255.0;

    let mut cx = origin.x.round() as i32;
    let mut cy = origin.y.round() as i32;

    for ch in content.chars() {
        if ch == '\n' {
            cx = origin.x.round() as i32;
            cy += 9 * scale;
            continue;
        }
        if ch != ' ' {
            // Draw a legible placeholder glyph frame when running in a fontless container.
            for gy in 0..7 {
                for gx in 0..5 {
                    let border = gx == 0 || gx == 4 || gy == 0 || gy == 6;
                    if !border {
                        continue;
                    }
                    for sy in 0..scale {
                        for sx in 0..scale {
                            let px = cx + gx * scale + sx;
                            let py = cy + gy * scale + sy;
                            if px >= 0 && py >= 0 && px < img_w && py < img_h {
                                let off = (py as usize) * stride + (px as usize) * 4;
                                blend_premul_pixel(&mut data[off..off + 4], color, alpha);
                            }
                        }
                    }
                }
            }
        }
        cx += 6 * scale;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mosaic_averages_pixels_in_block() {
        // 4x4 image: top-left 2x2 has two red pixels and two blue pixels -> average (127, 0, 127, 255).
        let mut rgba = vec![0u8; 4 * 4 * 4];
        for y in 0..4 {
            for x in 0..4 {
                let off = (y * 4 + x) * 4;
                let px = if x == 0 {
                    [200, 0, 0, 255]
                } else {
                    [0, 0, 200, 255]
                };
                rgba[off..off + 4].copy_from_slice(&px);
            }
        }
        let region = ImageRegion::from_rgba(4, 4, rgba, None, 1.0).expect("valid region");
        let items = vec![AnnotationItem::new(
            1,
            AnnotationKind::Mosaic {
                bounds: RectI32::new(0, 0, 2, 2),
                block_size: 2,
            },
        )];

        let out = rasterize_annotations(&region, &items).expect("mosaic raster");
        let p00 = out.sample_rgba(0, 0).expect("pixel");
        let p11 = out.sample_rgba(1, 1).expect("pixel");
        assert_eq!(p00, p11);
        assert_eq!((p00.r, p00.g, p00.b), (100, 0, 100));
        // Untouched outside mosaic bounds
        let p33 = out.sample_rgba(3, 3).expect("pixel");
        assert_eq!((p33.r, p33.g, p33.b), (0, 0, 200));
    }

    #[test]
    fn text_rasterizer_paints_pixels() {
        let rgba = vec![255u8; 120 * 40 * 4];
        let region = ImageRegion::from_rgba(120, 40, rgba, None, 1.0).expect("valid region");
        let items = vec![AnnotationItem::new(
            1,
            AnnotationKind::Text {
                origin: Point2D::new(8.0, 8.0),
                content: "SnapGrid".to_owned(),
                color: ColorRgba::RED,
                font_size: 20.0,
            },
        )];

        let out = rasterize_annotations(&region, &items).expect("text raster");
        let painted_pixels = out
            .rgba
            .chunks_exact(4)
            .filter(|px| px[0] != 255 || px[1] != 255 || px[2] != 255)
            .count();
        assert!(painted_pixels > 20, "expected text to paint non-white pixels");
    }

    #[test]
    fn step_number_rasterizer_paints_circle_and_label() {
        let rgba = vec![255u8; 64 * 64 * 4];
        let region = ImageRegion::from_rgba(64, 64, rgba, None, 1.0).expect("valid region");
        let items = vec![AnnotationItem::new(
            1,
            AnnotationKind::StepNumber {
                center: Point2D::new(32.0, 32.0),
                number: 1,
                color: ColorRgba::RED,
                radius: 14.0,
            },
        )];

        let out = rasterize_annotations(&region, &items).expect("step number raster");
        // Verify red circle pixels were painted inside radius.
        let red_pixels = out
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|px| px[0] > 200 && px[1] < 100 && px[2] < 100)
            .count();
        assert!(
            red_pixels > 300,
            "expected filled red circle pixels, got {red_pixels}"
        );

        // Verify contrasting light label pixels exist near the circle center.
        let mut bright_near_center = 0usize;
        for y in 22..42 {
            for x in 22..42 {
                let p = out.sample_rgba(x, y).expect("pixel");
                if p.r > 235 && p.g > 150 && p.b > 150 {
                    bright_near_center += 1;
                }
            }
        }
        assert!(
            bright_near_center > 5,
            "expected contrasting label pixels near center, got {bright_near_center}"
        );
    }

    #[test]
    fn mosaic_strong_privacy_obscures_high_contrast_text_stripes() {
        // 80x40 white canvas with crisp black letter-like vertical bars in the middle.
        let mut rgba = vec![255u8; 80 * 40 * 4];
        for y in 8..32 {
            for x in [12, 13, 20, 21, 34, 35, 48, 49, 60, 61] {
                let off = (y * 80 + x) * 4;
                rgba[off..off + 4].copy_from_slice(&[10, 10, 10, 255]);
            }
        }
        let region = ImageRegion::from_rgba(80, 40, rgba, None, 1.0).expect("valid region");
        let items = vec![AnnotationItem::new(
            1,
            AnnotationKind::Mosaic {
                bounds: RectI32::new(4, 4, 72, 32),
                block_size: 22,
            },
        )];

        let out = rasterize_annotations(&region, &items).expect("strong privacy mosaic");
        // Verify every pixel inside the mosaic is 100% opaque and no crisp dark letter stroke remains.
        let mut min_luma = 255u8;
        for y in 4..36 {
            for x in 4..76 {
                let p = out.sample_rgba(x, y).expect("pixel");
                assert_eq!(p.a, 255);
                min_luma = min_luma.min(p.r);
            }
        }
        assert!(
            min_luma > 120,
            "expected dark text strokes to be thoroughly diffused, got min_luma={min_luma}"
        );
    }
}
