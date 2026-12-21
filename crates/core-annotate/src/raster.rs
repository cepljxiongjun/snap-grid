use core_models::{ColorRgba, ImageRegion, ModelError};
use thiserror::Error;
use tiny_skia::{
    Color, LineCap, LineJoin, Paint, PathBuilder, Pixmap, Rect, Stroke, Transform,
};

use crate::{AnnotationItem, AnnotationKind, StrokeStyle};

/// Errors produced during vector annotation rasterization.
#[derive(Debug, Error)]
pub enum AnnotateError {
    #[error("failed to create tiny-skia pixmap for dimensions {width}x{height}")]
    InvalidPixmap { width: u32, height: u32 },

    #[error("image model error: {0}")]
    Model(#[from] ModelError),
}

/// Renders a list of vector [`AnnotationItem`]s onto a cloned [`ImageRegion`] using [`tiny_skia`].
///
/// Note: Text glyph rendering and block-averaging mosaic filters are tracked as follow-up TODOs;
/// currently geometric vector primitives (rectangle, ellipse, arrow, freehand) are rasterized.
pub fn rasterize_annotations(
    base: &ImageRegion,
    items: &[AnnotationItem],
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

    for item in items {
        draw_item(&mut pixmap, &item.kind);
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

fn draw_item(pixmap: &mut Pixmap, kind: &AnnotationKind) {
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
                    pixmap.stroke_path(&path, &paint, &to_stroke(*stroke), Transform::identity(), None);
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
                pixmap.stroke_path(&path, &paint, &to_stroke(*stroke), Transform::identity(), None);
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
                pixmap.stroke_path(&path, &paint, &to_stroke(*stroke), Transform::identity(), None);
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
                    pixmap.stroke_path(&path, &paint, &to_stroke(*stroke), Transform::identity(), None);
                }
            }
        }
        AnnotationKind::Mosaic { .. } | AnnotationKind::Text { .. } => {
            // TODO: Implement pixel-block mosaic averaging and pure-Rust font glyph rasterization.
        }
    }
}
