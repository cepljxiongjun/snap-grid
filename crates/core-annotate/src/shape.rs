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
        }
    }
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
