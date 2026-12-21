//! Core intermediate representation (IR) models shared across `snap-grid` crates.
//!
//! This crate intentionally contains no UI or platform-specific I/O code so that
//! capture, annotation, OCR, and export modules can exchange strongly typed data.

pub mod document;
pub mod error;
pub mod geometry;
pub mod image_region;

pub use document::{
    CellAlignment, FormulaDisplayMode, FormulaDocument, RecognizedBlock, RecognizedDocument,
    TableCell, TableDocument,
};
pub use error::ModelError;
pub use geometry::{
    ColorRgba, MonitorDescriptor, Point2D, RectI32, RectU32, logical_rect_to_physical,
    virtual_desktop_bounds,
};
pub use image_region::ImageRegion;
