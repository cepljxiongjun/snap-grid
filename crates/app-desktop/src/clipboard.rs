//! Pure-Rust cross-platform clipboard helper backed by [`arboard`] (MIT OR Apache-2.0).
//!
//! Supports RGBA image copy & paste, plain text / Markdown / LaTeX copy, and rich HTML copy
//! with plain-text fallback.

use std::borrow::Cow;

use arboard::{Clipboard, ImageData};
use core_models::{ImageRegion, ModelError};
use thiserror::Error;

/// Errors emitted while accessing the OS clipboard.
#[derive(Debug, Error)]
pub enum ClipboardError {
    #[error("访问系统剪贴板失败: {0}")]
    Backend(#[from] arboard::Error),

    #[error("剪贴板图像缓冲格式无效: {0}")]
    Model(#[from] ModelError),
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

/// Reads an RGBA8 image from the OS clipboard (used by `Ctrl+V` when no text input is focused).
pub fn paste_image() -> Result<ImageRegion, ClipboardError> {
    let mut clipboard = Clipboard::new()?;
    let data = clipboard.get_image()?;
    let width = u32::try_from(data.width).unwrap_or(0);
    let height = u32::try_from(data.height).unwrap_or(0);
    Ok(ImageRegion::from_rgba(
        width,
        height,
        data.bytes.into_owned(),
        None,
        1.0,
    )?)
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
