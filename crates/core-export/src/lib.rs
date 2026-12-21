//! Exporters translating [`core_models`] IR documents into HTML, Markdown,
//! Excel (`.xlsx`), LaTeX, MathML, and Typst formats.

pub mod formula;
pub mod table;

use core_models::{RecognizedBlock, RecognizedDocument};
use thiserror::Error;

pub use formula::{export_formula_latex, export_formula_mathml, export_formula_typst};
pub use table::{
    export_table_html, export_table_markdown, export_table_xlsx_bytes, export_table_xlsx_file,
};

/// Supported output formats for recognized documents.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ExportFormat {
    Markdown,
    Html,
    Xlsx,
    Latex,
    MathMl,
    Typst,
}

/// Serialized export output (either UTF-8 text or binary bytes such as `.xlsx`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExportPayload {
    Text(String),
    Binary(Vec<u8>),
}

/// Errors returned by export pipelines.
#[derive(Debug, Error)]
pub enum ExportError {
    #[error("export format {format:?} is not supported for this document variant")]
    UnsupportedFormat { format: ExportFormat },

    #[error("failed to generate xlsx workbook: {0}")]
    Xlsx(#[from] rust_xlsxwriter::XlsxError),

    #[error("failed to convert LaTeX to MathML: {0}")]
    MathMl(String),

    #[error("failed to convert LaTeX to Typst via mitex: {0}")]
    Typst(String),

    #[error("I/O error writing exported file: {0}")]
    Io(#[from] std::io::Error),
}

/// Dispatches a [`RecognizedDocument`] to the requested [`ExportFormat`].
pub fn export_document(
    document: &RecognizedDocument,
    format: ExportFormat,
) -> Result<ExportPayload, ExportError> {
    match (document, format) {
        (RecognizedDocument::PlainText(text), ExportFormat::Markdown) => {
            Ok(ExportPayload::Text(text.clone()))
        }
        (RecognizedDocument::PlainText(text), ExportFormat::Html) => {
            Ok(ExportPayload::Text(format!("<p>{}</p>", escape_html(text))))
        }
        (RecognizedDocument::Table(table), ExportFormat::Markdown) => {
            Ok(ExportPayload::Text(export_table_markdown(table)))
        }
        (RecognizedDocument::Table(table), ExportFormat::Html) => {
            Ok(ExportPayload::Text(export_table_html(table)))
        }
        (RecognizedDocument::Table(table), ExportFormat::Xlsx) => {
            Ok(ExportPayload::Binary(export_table_xlsx_bytes(table)?))
        }
        (RecognizedDocument::Formula(formula), ExportFormat::Latex | ExportFormat::Markdown) => {
            Ok(ExportPayload::Text(export_formula_latex(formula)))
        }
        (RecognizedDocument::Formula(formula), ExportFormat::MathMl | ExportFormat::Html) => {
            Ok(ExportPayload::Text(export_formula_mathml(formula)?))
        }
        (RecognizedDocument::Formula(formula), ExportFormat::Typst) => {
            Ok(ExportPayload::Text(export_formula_typst(formula)?))
        }
        (RecognizedDocument::Mixed(blocks), ExportFormat::Markdown) => {
            let mut parts = Vec::with_capacity(blocks.len());
            for block in blocks {
                match block {
                    RecognizedBlock::Text { content, .. } => parts.push(content.clone()),
                    RecognizedBlock::Table(table) => parts.push(export_table_markdown(table)),
                    RecognizedBlock::Formula(formula) => parts.push(export_formula_latex(formula)),
                }
            }
            Ok(ExportPayload::Text(parts.join("\n\n")))
        }
        (RecognizedDocument::Mixed(blocks), ExportFormat::Html) => {
            let mut parts = Vec::with_capacity(blocks.len());
            for block in blocks {
                match block {
                    RecognizedBlock::Text { content, .. } => {
                        parts.push(format!("<p>{}</p>", escape_html(content)));
                    }
                    RecognizedBlock::Table(table) => parts.push(export_table_html(table)),
                    RecognizedBlock::Formula(formula) => {
                        parts.push(export_formula_mathml(formula)?);
                    }
                }
            }
            Ok(ExportPayload::Text(parts.join("\n")))
        }
        (_, format) => Err(ExportError::UnsupportedFormat { format }),
    }
}

pub(crate) fn escape_html(input: &str) -> String {
    let mut escaped = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&#39;"),
            _ => escaped.push(ch),
        }
    }
    escaped
}
