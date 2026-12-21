//! Unified OCR trait definitions for plain text, table structure, and math formula recognition.
//!
//! Concrete backends (local ONNX / Candle / platform native OCR / optional HTTP APIs)
//! implement [`OcrEngine`] and run on background worker threads via `crossbeam-channel`.

use core_models::{
    FormulaDisplayMode, FormulaDocument, ImageRegion, RecognizedDocument, TableCell, TableDocument,
};
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Recognition mode requested by the caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum OcrMode {
    #[default]
    Auto,
    Text,
    Table,
    Formula,
}

/// Runtime options passed to an [`OcrEngine`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OcrOptions {
    pub mode: OcrMode,
    /// BCP-47 language hints (e.g., `["zh-Hans", "en"]`).
    pub languages: Vec<String>,
    pub timeout_ms: Option<u64>,
}

impl Default for OcrOptions {
    fn default() -> Self {
        Self {
            mode: OcrMode::Auto,
            languages: vec!["zh-Hans".to_owned(), "en".to_owned()],
            timeout_ms: Some(15_000),
        }
    }
}

/// Capability advertisement for an [`OcrEngine`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct OcrCapabilities {
    pub supports_text: bool,
    pub supports_table: bool,
    pub supports_formula: bool,
    pub requires_network: bool,
}

/// Errors produced during OCR inference or engine initialization.
#[derive(Debug, Error)]
pub enum OcrError {
    #[error("OCR mode {0:?} is not supported by engine '{1}'")]
    UnsupportedMode(OcrMode, &'static str),

    #[error("OCR engine '{0}' is unavailable: {1}")]
    Unavailable(&'static str, String),

    #[error("OCR recognition failed: {0}")]
    RecognitionFailed(String),

    #[error("unexpected recognition output kind: expected {expected}")]
    UnexpectedOutput { expected: &'static str },
}

/// Unified, thread-safe OCR engine trait.
pub trait OcrEngine: Send + Sync {
    /// Stable machine identifier (e.g., `"stub"`, `"local-onnx"`, `"vision-macos"`).
    fn id(&self) -> &'static str;

    /// Human-readable display name shown in UI settings.
    fn display_name(&self) -> &'static str;

    /// Declares which document types this engine supports.
    fn capabilities(&self) -> OcrCapabilities;

    /// Runs OCR on the provided [`ImageRegion`] and returns a unified [`RecognizedDocument`].
    fn recognize(
        &self,
        image: &ImageRegion,
        options: &OcrOptions,
    ) -> Result<RecognizedDocument, OcrError>;

    /// Convenience helper that requests table recognition and unwraps a [`TableDocument`].
    fn recognize_table(
        &self,
        image: &ImageRegion,
        options: &OcrOptions,
    ) -> Result<TableDocument, OcrError> {
        let mut table_opts = options.clone();
        table_opts.mode = OcrMode::Table;
        match self.recognize(image, &table_opts)? {
            RecognizedDocument::Table(table) => Ok(table),
            _ => Err(OcrError::UnexpectedOutput { expected: "Table" }),
        }
    }

    /// Convenience helper that requests formula recognition and unwraps a [`FormulaDocument`].
    fn recognize_formula(
        &self,
        image: &ImageRegion,
        options: &OcrOptions,
    ) -> Result<FormulaDocument, OcrError> {
        let mut formula_opts = options.clone();
        formula_opts.mode = OcrMode::Formula;
        match self.recognize(image, &formula_opts)? {
            RecognizedDocument::Formula(formula) => Ok(formula),
            _ => Err(OcrError::UnexpectedOutput {
                expected: "Formula",
            }),
        }
    }
}

/// Placeholder OCR engine for end-to-end pipeline wiring and offline testing.
#[derive(Debug, Default, Clone, Copy)]
pub struct StubOcrEngine;

impl StubOcrEngine {
    pub const fn new() -> Self {
        Self
    }
}

impl OcrEngine for StubOcrEngine {
    fn id(&self) -> &'static str {
        "stub"
    }

    fn display_name(&self) -> &'static str {
        "Stub OCR Engine (Placeholder)"
    }

    fn capabilities(&self) -> OcrCapabilities {
        OcrCapabilities {
            supports_text: true,
            supports_table: true,
            supports_formula: true,
            requires_network: false,
        }
    }

    fn recognize(
        &self,
        image: &ImageRegion,
        options: &OcrOptions,
    ) -> Result<RecognizedDocument, OcrError> {
        match options.mode {
            OcrMode::Table => {
                let mut table = TableDocument::new(2, 2);
                table.title = Some(format!("Captured {}x{}", image.width, image.height));
                table.cells = vec![
                    TableCell::header(0, 0, "Metric"),
                    TableCell::header(0, 1, "Value"),
                    TableCell::new(1, 0, "Width"),
                    TableCell::new(1, 1, image.width.to_string()),
                ];
                Ok(RecognizedDocument::Table(table))
            }
            OcrMode::Formula => Ok(RecognizedDocument::Formula(FormulaDocument::from_latex(
                r"E = mc^2",
                FormulaDisplayMode::Block,
            ))),
            OcrMode::Text | OcrMode::Auto => Ok(RecognizedDocument::PlainText(format!(
                "[stub-ocr] {}x{} image region",
                image.width, image.height
            ))),
        }
    }
}
