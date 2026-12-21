//! Non-destructive vector annotation model, undo/redo command stack, and
//! [`tiny_skia`]-backed software rasterizer for compositing onto captured images.

pub mod command;
pub mod raster;
pub mod shape;

pub use command::{AnnotationCommand, AnnotationStack};
pub use raster::{AnnotateError, rasterize_annotations};
pub use shape::{AnnotationId, AnnotationItem, AnnotationKind, StrokeStyle};
