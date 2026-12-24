//! Non-destructive vector annotation model, undo/redo command stack, and
//! [`tiny_skia`]-backed software rasterizer for compositing onto captured images.

pub mod command;
pub mod raster;
pub mod shape;

pub use command::{AnnotationCommand, AnnotationStack};
pub use raster::{
    AnnotateError, RasterOptions, rasterize_annotations, rasterize_annotations_with_options,
};
pub use shape::{
    AnnotationId, AnnotationItem, AnnotationKind, StrokeStyle, contrasting_label_color,
};
