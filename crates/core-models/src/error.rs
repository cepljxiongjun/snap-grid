use thiserror::Error;

/// Errors originating from core IR construction or validation.
#[derive(Debug, Error)]
pub enum ModelError {
    #[error("invalid pixel buffer length: expected {expected} bytes for {width}x{height} RGBA8, got {actual}")]
    InvalidPixelBuffer {
        width: u32,
        height: u32,
        expected: usize,
        actual: usize,
    },

    #[error("crop region {region:?} is empty or outside image bounds ({image_width}x{image_height})")]
    InvalidCropRegion {
        region: crate::RectU32,
        image_width: u32,
        image_height: u32,
    },

    #[error("failed to encode image: {0}")]
    ImageEncode(String),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}
