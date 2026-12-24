use core_models::{ColorRgba, Point2D, RectI32};
use serde::{Deserialize, Serialize};

/// Unique identifier for an annotation item inside an [`crate::AnnotationStack`].
pub type AnnotationId = u64;

/// Common stroke styling attributes for vector shapes.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct StrokeStyle {
    pub color: ColorRgba,
    pub width: f32,
}

impl Default for StrokeStyle {
    fn default() -> Self {
        Self {
            color: ColorRgba::RED,
            width: 3.0,
        }
    }
}

/// Supported vector annotation primitives.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum AnnotationKind {
    Rectangle {
        bounds: RectI32,
        stroke: StrokeStyle,
    },
    Ellipse {
        bounds: RectI32,
        stroke: StrokeStyle,
    },
    Arrow {
        start: Point2D,
        end: Point2D,
        stroke: StrokeStyle,
        head_length: f32,
    },
    Freehand {
        points: Vec<Point2D>,
        stroke: StrokeStyle,
    },
    Mosaic {
        bounds: RectI32,
        block_size: u32,
    },
    Text {
        origin: Point2D,
        content: String,
        color: ColorRgba,
        font_size: f32,
    },
    StepNumber {
        center: Point2D,
        number: u32,
        color: ColorRgba,
        radius: f32,
    },
}

impl AnnotationKind {
    /// Translates the annotation geometry by `(dx, dy)` in place.
    pub fn translate(&mut self, dx: f32, dy: f32) {
        match self {
            Self::Rectangle { bounds, .. }
            | Self::Ellipse { bounds, .. }
            | Self::Mosaic { bounds, .. } => {
                bounds.x += dx.round() as i32;
                bounds.y += dy.round() as i32;
            }
            Self::Arrow { start, end, .. } => {
                start.x += dx;
                start.y += dy;
                end.x += dx;
                end.y += dy;
            }
            Self::Freehand { points, .. } => {
                for pt in points {
                    pt.x += dx;
                    pt.y += dy;
                }
            }
            Self::Text { origin, .. } => {
                origin.x += dx;
                origin.y += dy;
            }
            Self::StepNumber { center, .. } => {
                center.x += dx;
                center.y += dy;
            }
        }
    }

    /// Returns an axis-aligned bounding box `(min_x, min_y, max_x, max_y)` for selection chrome and hit-testing.
    pub fn bounding_box(&self) -> (f32, f32, f32, f32) {
        match self {
            Self::Rectangle { bounds, .. }
            | Self::Ellipse { bounds, .. }
            | Self::Mosaic { bounds, .. } => (
                bounds.x as f32,
                bounds.y as f32,
                (bounds.x + bounds.width as i32) as f32,
                (bounds.y + bounds.height as i32) as f32,
            ),
            Self::Arrow { start, end, .. } => (
                start.x.min(end.x),
                start.y.min(end.y),
                start.x.max(end.x),
                start.y.max(end.y),
            ),
            Self::Freehand { points, .. } => {
                let Some(first) = points.first() else {
                    return (0.0, 0.0, 0.0, 0.0);
                };
                let (mut min_x, mut min_y, mut max_x, mut max_y) =
                    (first.x, first.y, first.x, first.y);
                for pt in points.iter().skip(1) {
                    min_x = min_x.min(pt.x);
                    min_y = min_y.min(pt.y);
                    max_x = max_x.max(pt.x);
                    max_y = max_y.max(pt.y);
                }
                (min_x, min_y, max_x, max_y)
            }
            Self::Text {
                origin,
                content,
                font_size,
                ..
            } => {
                let est_w = (content.chars().count().max(1) as f32) * font_size * 0.62;
                let est_h = font_size * 1.25;
                (origin.x, origin.y, origin.x + est_w, origin.y + est_h)
            }
            Self::StepNumber { center, radius, .. } => {
                let r = (*radius).max(8.0);
                (center.x - r, center.y - r, center.x + r, center.y + r)
            }
        }
    }

    /// Tests whether `point` hits this annotation within `tolerance` logical pixels.
    pub fn hit_test(&self, point: Point2D, tolerance: f32) -> bool {
        match self {
            Self::Rectangle { bounds, stroke } => {
                let pad = tolerance.max(stroke.width * 0.5 + 3.0);
                let x0 = bounds.x as f32;
                let y0 = bounds.y as f32;
                let x1 = x0 + bounds.width as f32;
                let y1 = y0 + bounds.height as f32;
                let in_outer = point.x >= x0 - pad
                    && point.x <= x1 + pad
                    && point.y >= y0 - pad
                    && point.y <= y1 + pad;
                let in_inner = point.x >= x0 + pad
                    && point.x <= x1 - pad
                    && point.y >= y0 + pad
                    && point.y <= y1 - pad;
                in_outer && !in_inner
            }
            Self::Ellipse { bounds, stroke } => {
                let rx = (bounds.width as f32 * 0.5).max(1.0);
                let ry = (bounds.height as f32 * 0.5).max(1.0);
                let cx = bounds.x as f32 + rx;
                let cy = bounds.y as f32 + ry;
                let nx = (point.x - cx) / rx;
                let ny = (point.y - cy) / ry;
                let dist = (nx * nx + ny * ny).sqrt();
                let band = (tolerance.max(stroke.width) / rx.min(ry)).clamp(0.08, 0.5);
                (dist - 1.0).abs() <= band
            }
            Self::Arrow {
                start, end, stroke, ..
            } => point_to_segment_distance(point, *start, *end) <= tolerance.max(stroke.width + 4.0),
            Self::Freehand { points, stroke } => {
                let thresh = tolerance.max(stroke.width + 4.0);
                if points.len() == 1 {
                    let dx = point.x - points[0].x;
                    let dy = point.y - points[0].y;
                    return (dx * dx + dy * dy).sqrt() <= thresh;
                }
                points
                    .windows(2)
                    .any(|w| point_to_segment_distance(point, w[0], w[1]) <= thresh)
            }
            Self::Mosaic { .. } | Self::Text { .. } => {
                let (min_x, min_y, max_x, max_y) = self.bounding_box();
                point.x >= min_x - tolerance
                    && point.x <= max_x + tolerance
                    && point.y >= min_y - tolerance
                    && point.y <= max_y + tolerance
            }
            Self::StepNumber { center, radius, .. } => {
                let dx = point.x - center.x;
                let dy = point.y - center.y;
                (dx * dx + dy * dy).sqrt() <= (*radius).max(8.0) + tolerance
            }
        }
    }

    /// Maps this annotation from a parent coordinate space (e.g. logical overlay)
    /// into a cropped target space (e.g. physical cropped `ImageRegion`) by subtracting
    /// `(origin_x, origin_y)` and scaling by `(scale_x, scale_y)`.
    pub fn transform_to_crop(
        &self,
        origin_x: f32,
        origin_y: f32,
        scale_x: f32,
        scale_y: f32,
    ) -> Self {
        let avg_scale = ((scale_x + scale_y) * 0.5).max(0.1);
        match self {
            Self::Rectangle { bounds, stroke } => Self::Rectangle {
                bounds: transform_rect(*bounds, origin_x, origin_y, scale_x, scale_y),
                stroke: StrokeStyle {
                    color: stroke.color,
                    width: stroke.width * avg_scale,
                },
            },
            Self::Ellipse { bounds, stroke } => Self::Ellipse {
                bounds: transform_rect(*bounds, origin_x, origin_y, scale_x, scale_y),
                stroke: StrokeStyle {
                    color: stroke.color,
                    width: stroke.width * avg_scale,
                },
            },
            Self::Arrow {
                start,
                end,
                stroke,
                head_length,
            } => Self::Arrow {
                start: Point2D::new((start.x - origin_x) * scale_x, (start.y - origin_y) * scale_y),
                end: Point2D::new((end.x - origin_x) * scale_x, (end.y - origin_y) * scale_y),
                stroke: StrokeStyle {
                    color: stroke.color,
                    width: stroke.width * avg_scale,
                },
                head_length: head_length * avg_scale,
            },
            Self::Freehand { points, stroke } => Self::Freehand {
                points: points
                    .iter()
                    .map(|p| Point2D::new((p.x - origin_x) * scale_x, (p.y - origin_y) * scale_y))
                    .collect(),
                stroke: StrokeStyle {
                    color: stroke.color,
                    width: stroke.width * avg_scale,
                },
            },
            Self::Mosaic { bounds, block_size } => Self::Mosaic {
                bounds: transform_rect(*bounds, origin_x, origin_y, scale_x, scale_y),
                block_size: ((*block_size as f32) * avg_scale).round().max(4.0) as u32,
            },
            Self::Text {
                origin,
                content,
                color,
                font_size,
            } => Self::Text {
                origin: Point2D::new(
                    (origin.x - origin_x) * scale_x,
                    (origin.y - origin_y) * scale_y,
                ),
                content: content.clone(),
                color: *color,
                font_size: (font_size * avg_scale).max(8.0),
            },
            Self::StepNumber {
                center,
                number,
                color,
                radius,
            } => Self::StepNumber {
                center: Point2D::new(
                    (center.x - origin_x) * scale_x,
                    (center.y - origin_y) * scale_y,
                ),
                number: *number,
                color: *color,
                radius: (radius * avg_scale).max(8.0),
            },
        }
    }
}

/// Returns a high-contrast label color (dark slate or white) for a filled badge background.
pub fn contrasting_label_color(bg: ColorRgba) -> ColorRgba {
    let luma = 0.299 * (bg.r as f32) + 0.587 * (bg.g as f32) + 0.114 * (bg.b as f32);
    if luma > 180.0 {
        ColorRgba::new(15, 23, 42, 255)
    } else {
        ColorRgba::WHITE
    }
}

fn transform_rect(
    bounds: RectI32,
    origin_x: f32,
    origin_y: f32,
    scale_x: f32,
    scale_y: f32,
) -> RectI32 {
    RectI32::new(
        ((bounds.x as f32 - origin_x) * scale_x).round() as i32,
        ((bounds.y as f32 - origin_y) * scale_y).round() as i32,
        ((bounds.width as f32) * scale_x).round().max(0.0) as u32,
        ((bounds.height as f32) * scale_y).round().max(0.0) as u32,
    )
}

fn point_to_segment_distance(p: Point2D, a: Point2D, b: Point2D) -> f32 {
    let ab_x = b.x - a.x;
    let ab_y = b.y - a.y;
    let len_sq = ab_x * ab_x + ab_y * ab_y;
    if len_sq <= 1e-6 {
        let dx = p.x - a.x;
        let dy = p.y - a.y;
        return (dx * dx + dy * dy).sqrt();
    }
    let t = (((p.x - a.x) * ab_x + (p.y - a.y) * ab_y) / len_sq).clamp(0.0, 1.0);
    let proj_x = a.x + t * ab_x;
    let proj_y = a.y + t * ab_y;
    let dx = p.x - proj_x;
    let dy = p.y - proj_y;
    (dx * dx + dy * dy).sqrt()
}

/// A single identifiable vector annotation layer item.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AnnotationItem {
    pub id: AnnotationId,
    pub kind: AnnotationKind,
}

impl AnnotationItem {
    pub const fn new(id: AnnotationId, kind: AnnotationKind) -> Self {
        Self { id, kind }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn step_number_geometry_and_crop() {
        let mut badge = AnnotationKind::StepNumber {
            center: Point2D::new(100.0, 80.0),
            number: 3,
            color: ColorRgba::RED,
            radius: 13.0,
        };

        assert_eq!(badge.bounding_box(), (87.0, 67.0, 113.0, 93.0));
        assert!(badge.hit_test(Point2D::new(100.0, 80.0), 0.0));
        assert!(badge.hit_test(Point2D::new(115.0, 80.0), 3.0));
        assert!(!badge.hit_test(Point2D::new(125.0, 80.0), 3.0));

        badge.translate(10.0, -20.0);
        assert_eq!(badge.bounding_box(), (97.0, 47.0, 123.0, 73.0));

        let cropped = badge.transform_to_crop(50.0, 20.0, 2.0, 2.0);
        assert_eq!(
            cropped,
            AnnotationKind::StepNumber {
                center: Point2D::new(120.0, 80.0),
                number: 3,
                color: ColorRgba::RED,
                radius: 26.0,
            }
        );

        assert_eq!(
            contrasting_label_color(ColorRgba::YELLOW),
            ColorRgba::new(15, 23, 42, 255)
        );
        assert_eq!(contrasting_label_color(ColorRgba::RED), ColorRgba::WHITE);
    }
}
