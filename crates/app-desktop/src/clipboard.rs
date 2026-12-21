//! Pure-Rust cross-platform clipboard helper backed by [`arboard`] (MIT OR Apache-2.0).
//!
//! Supports RGBA image copy, plain text / Markdown / LaTeX copy, and rich HTML copy
//! with plain-text fallback.

use std::borrow::Cow;

use arboard::{Clipboard, ImageData};
use core_models::ImageRegion;
use thiserror::Error;

/// Errors emitted while accessing the OS clipboard.
#[derive(Debug, Error)]
pub enum ClipboardError {
    #[error("failed to access system clipboard: {0}")]
    Backend(#[from] arboard::Error),
}

/// Copies an [`ImageRegion`] (straight RGBA8) into the OS clipboard.
pub fn copy_image(region: &ImageRegion) -> Result<(), ClipboardError> {
    let mut clipboard = Clipboard::new()?;
    let image = ImageData {
        width: region.width as usize,
        height: region.height as usize,
        bytes: Cow::Borrowed(&region.rgba),
    };
    clipboard.set_image(image)?;
    Ok(())
}

/// Copies UTF-8 plain text (or Markdown / LaTeX / Typst) into the OS clipboard.
pub fn copy_text(text: &str) -> Result<(), ClipboardError> {
    let mut clipboard = Clipboard::new()?;
    clipboard.set_text(text.to_owned())?;
    Ok(())
}

/// Copies rich HTML along with a plain-text fallback into the OS clipboard.
pub fn copy_html(html: &str, alt_text: &str) -> Result<(), ClipboardError> {
    let mut clipboard = Clipboard::new()?;
    clipboard.set_html(html.to_owned(), Some(alt_text.to_owned()))?;
    Ok(())
}
