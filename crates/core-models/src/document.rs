use serde::{Deserialize, Serialize};

use crate::RectU32;

/// Horizontal text alignment inside a table cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum CellAlignment {
    #[default]
    Left,
    Center,
    Right,
}

/// A single cell in a [`TableDocument`], supporting merged cells (`row_span`, `col_span`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TableCell {
    pub row: u32,
    pub col: u32,
    pub row_span: u32,
    pub col_span: u32,
    pub text: String,
    pub alignment: CellAlignment,
    pub is_header: bool,
    pub confidence: Option<f32>,
    pub bbox: Option<RectU32>,
}

impl TableCell {
    pub fn new(row: u32, col: u32, text: impl Into<String>) -> Self {
        Self {
            row,
            col,
            row_span: 1,
            col_span: 1,
            text: text.into(),
            alignment: CellAlignment::Left,
            is_header: false,
            confidence: None,
            bbox: None,
        }
    }

    pub fn header(row: u32, col: u32, text: impl Into<String>) -> Self {
        Self {
            is_header: true,
            ..Self::new(row, col, text)
        }
    }
}

/// Structured table IR produced by OCR / table structure recognition and consumed by exporters.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct TableDocument {
    pub title: Option<String>,
    pub rows: u32,
    pub cols: u32,
    pub cells: Vec<TableCell>,
    pub source_region: Option<RectU32>,
}

impl TableDocument {
    pub fn new(rows: u32, cols: u32) -> Self {
        Self {
            title: None,
            rows,
            cols,
            cells: Vec::new(),
            source_region: None,
        }
    }

    /// Looks up the cell anchored at `(row, col)`.
    pub fn cell_at(&self, row: u32, col: u32) -> Option<&TableCell> {
        self.cells.iter().find(|c| c.row == row && c.col == col)
    }

    /// Returns a mutable reference to the text at `(row, col)`, inserting a cell if absent.
    pub fn cell_text_mut(&mut self, row: u32, col: u32) -> &mut String {
        if row >= self.rows {
            self.rows = row + 1;
        }
        if col >= self.cols {
            self.cols = col + 1;
        }
        if let Some(idx) = self.cells.iter().position(|c| c.row == row && c.col == col) {
            return &mut self.cells[idx].text;
        }
        let cell = if row == 0 {
            TableCell::header(row, col, String::new())
        } else {
            TableCell::new(row, col, String::new())
        };
        self.cells.push(cell);
        &mut self.cells.last_mut().expect("just pushed").text
    }

    /// Appends an empty row at the bottom of the table.
    pub fn add_row(&mut self) {
        self.rows = self.rows.saturating_add(1);
    }

    /// Appends an empty column on the right side of the table.
    pub fn add_col(&mut self) {
        self.cols = self.cols.saturating_add(1);
    }

    /// Converts the sparse cell list into a dense `rows x cols` grid of display strings.
    pub fn to_dense_grid(&self) -> Vec<Vec<String>> {
        let mut grid = vec![vec![String::new(); self.cols as usize]; self.rows as usize];
        for cell in &self.cells {
            if let Some(row) = grid.get_mut(cell.row as usize)
                && let Some(slot) = row.get_mut(cell.col as usize)
            {
                *slot = cell.text.clone();
            }
        }
        grid
    }
}

/// Rendering mode for a mathematical formula.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum FormulaDisplayMode {
    Inline,
    #[default]
    Block,
}

/// Structured math formula IR holding canonical LaTeX and optional converted formats.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct FormulaDocument {
    pub latex: String,
    pub display_mode: FormulaDisplayMode,
    pub mathml: Option<String>,
    pub typst: Option<String>,
    pub confidence: Option<f32>,
    pub source_region: Option<RectU32>,
}

impl FormulaDocument {
    pub fn from_latex(latex: impl Into<String>, display_mode: FormulaDisplayMode) -> Self {
        Self {
            latex: latex.into(),
            display_mode,
            mathml: None,
            typst: None,
            confidence: None,
            source_region: None,
        }
    }
}

/// A single recognized layout block within a mixed OCR document.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum RecognizedBlock {
    Text {
        content: String,
        bbox: Option<RectU32>,
        confidence: Option<f32>,
    },
    Table(TableDocument),
    Formula(FormulaDocument),
}

/// Top-level document IR returned by OCR pipelines and accepted by export pipelines.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum RecognizedDocument {
    PlainText(String),
    Table(TableDocument),
    Formula(FormulaDocument),
    Mixed(Vec<RecognizedBlock>),
}
