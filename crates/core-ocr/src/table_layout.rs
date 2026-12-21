//! Pure-Rust spatial clustering that converts positioned OCR words/tokens
//! into a structured [`core_models::TableDocument`].

use core_models::{RectU32, TableCell, TableDocument};

/// A single recognized OCR token paired with its bounding box in image coordinates.
#[derive(Debug, Clone, PartialEq)]
pub struct PositionedWord {
    pub text: String,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl PositionedWord {
    pub fn center_y(&self) -> f32 {
        self.y + self.height * 0.5
    }

    pub fn right(&self) -> f32 {
        self.x + self.width
    }

    pub fn to_rect_u32(&self) -> RectU32 {
        RectU32::new(
            self.x.round().max(0.0) as u32,
            self.y.round().max(0.0) as u32,
            self.width.round().max(1.0) as u32,
            self.height.round().max(1.0) as u32,
        )
    }
}

/// Clusters recognized words into rows (by vertical overlap / center distance) and columns
/// (by horizontal gap projection) to build a [`TableDocument`].
pub fn cluster_words_into_table(words: &[PositionedWord], title: Option<String>) -> TableDocument {
    let mut tokens: Vec<&PositionedWord> = words
        .iter()
        .filter(|w| !w.text.trim().is_empty())
        .collect();
    if tokens.is_empty() {
        let mut doc = TableDocument::new(0, 0);
        doc.title = title;
        return doc;
    }

    // 1. Sort top-to-bottom and group into horizontal rows using median token height.
    let mut heights: Vec<f32> = tokens.iter().map(|w| w.height.max(1.0)).collect();
    heights.sort_by(|a, b| a.total_cmp(b));
    let median_h = heights[heights.len() / 2];
    let row_tol = (median_h * 0.6).max(6.0);

    tokens.sort_by(|a, b| {
        a.center_y()
            .total_cmp(&b.center_y())
            .then_with(|| a.x.total_cmp(&b.x))
    });

    let mut rows: Vec<(f32, Vec<&PositionedWord>)> = Vec::new();
    for tok in tokens {
        let cy = tok.center_y();
        if let Some((row_y, row_words)) = rows
            .iter_mut()
            .find(|(ry, _)| (cy - *ry).abs() <= row_tol)
        {
            let n = row_words.len() as f32;
            *row_y = (*row_y * n + cy) / (n + 1.0);
            row_words.push(tok);
        } else {
            rows.push((cy, vec![tok]));
        }
    }
    rows.sort_by(|a, b| a.0.total_cmp(&b.0));

    // Sort words inside each row left-to-right and merge closely spaced tokens into cell phrases.
    let phrase_gap = (median_h * 0.9).max(10.0);
    let mut row_phrases: Vec<Vec<PositionedWord>> = Vec::with_capacity(rows.len());

    for (_, mut row_words) in rows {
        row_words.sort_by(|a, b| a.x.total_cmp(&b.x));
        let mut phrases: Vec<PositionedWord> = Vec::new();
        for w in row_words {
            if let Some(prev) = phrases.last_mut()
                && (w.x - prev.right()) <= phrase_gap
            {
                let needs_space = should_insert_space(&prev.text, &w.text);
                if needs_space {
                    prev.text.push(' ');
                }
                prev.text.push_str(w.text.trim());
                let new_right = prev.right().max(w.right());
                let new_bottom = (prev.y + prev.height).max(w.y + w.height);
                prev.y = prev.y.min(w.y);
                prev.width = new_right - prev.x;
                prev.height = new_bottom - prev.y;
            } else {
                phrases.push(PositionedWord {
                    text: w.text.trim().to_owned(),
                    x: w.x,
                    y: w.y,
                    width: w.width,
                    height: w.height,
                });
            }
        }
        row_phrases.push(phrases);
    }

    // 2. Discover column anchor x-positions across all rows.
    let col_tol = (median_h * 1.4).max(18.0);
    let mut col_anchors: Vec<f32> = Vec::new();
    let mut all_xs: Vec<f32> = row_phrases
        .iter()
        .flat_map(|r| r.iter().map(|p| p.x))
        .collect();
    all_xs.sort_by(|a, b| a.total_cmp(b));

    for x in all_xs {
        if let Some(last) = col_anchors.last_mut()
            && (x - *last).abs() <= col_tol
        {
            *last = (*last + x) * 0.5;
        } else {
            col_anchors.push(x);
        }
    }

    let num_rows = row_phrases.len() as u32;
    let num_cols = col_anchors.len().max(1) as u32;
    let mut doc = TableDocument::new(num_rows, num_cols);
    doc.title = title;

    for (r_idx, phrases) in row_phrases.into_iter().enumerate() {
        let mut row_slots: Vec<Option<TableCell>> = vec![None; num_cols as usize];
        for phrase in phrases {
            let col_idx = col_anchors
                .iter()
                .enumerate()
                .min_by(|(_, a), (_, b)| {
                    (phrase.x - **a)
                        .abs()
                        .total_cmp(&(phrase.x - **b).abs())
                })
                .map(|(i, _)| i)
                .unwrap_or(0);

            if let Some(existing) = &mut row_slots[col_idx] {
                if should_insert_space(&existing.text, &phrase.text) {
                    existing.text.push(' ');
                }
                existing.text.push_str(&phrase.text);
            } else {
                let mut cell = if r_idx == 0 {
                    TableCell::header(r_idx as u32, col_idx as u32, phrase.text.clone())
                } else {
                    TableCell::new(r_idx as u32, col_idx as u32, phrase.text.clone())
                };
                cell.bbox = Some(phrase.to_rect_u32());
                row_slots[col_idx] = Some(cell);
            }
        }
        for slot in row_slots.into_iter().flatten() {
            doc.cells.push(slot);
        }
    }

    doc
}

/// Inserts a space between adjacent Latin/digit tokens, while keeping CJK characters compact.
fn should_insert_space(left: &str, right: &str) -> bool {
    let Some(last) = left.chars().last() else {
        return false;
    };
    let Some(first) = right.chars().next() else {
        return false;
    };
    last.is_ascii_alphanumeric() && first.is_ascii_alphanumeric()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clusters_chinese_and_numeric_words_into_table() {
        let words = vec![
            PositionedWord { text: "项目".into(), x: 10.0, y: 10.0, width: 32.0, height: 16.0 },
            PositionedWord { text: "数量".into(), x: 120.0, y: 11.0, width: 32.0, height: 16.0 },
            PositionedWord { text: "金额".into(), x: 240.0, y: 10.0, width: 32.0, height: 16.0 },
            PositionedWord { text: "苹果".into(), x: 12.0, y: 40.0, width: 32.0, height: 16.0 },
            PositionedWord { text: "3".into(), x: 122.0, y: 41.0, width: 12.0, height: 16.0 },
            PositionedWord { text: "15.50".into(), x: 238.0, y: 40.0, width: 40.0, height: 16.0 },
        ];

        let table = cluster_words_into_table(&words, Some("清单".into()));
        assert_eq!((table.rows, table.cols), (2, 3));
        assert_eq!(table.cell_at(0, 0).map(|c| c.text.as_str()), Some("项目"));
        assert!(table.cell_at(0, 0).unwrap().is_header);
        assert_eq!(table.cell_at(1, 2).map(|c| c.text.as_str()), Some("15.50"));
    }
}
