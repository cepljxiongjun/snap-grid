//! Pure-Rust spatial clustering and bilingual OCR fusion.
//!
//! - [`merge_bilingual_phrases`] combines `zh-Hans` and `en-US` OCR passes so pure alphanumeric
//!   codes (e.g., `SOMX000938`, which `zh-Hans` often misreads as `SOM×佣0938`) use the clean
//!   `en-US` recognition while genuine Chinese text retains the `zh-Hans` recognition.
//! - [`cluster_words_into_table`] groups positioned words into rows and columns using
//!   horizontal X-interval overlap projection (supporting left, center, and right alignment).

use core_models::{RectU32, TableCell, TableDocument};

/// A single recognized OCR token or merged phrase paired with its bounding box in image coordinates.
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

    pub fn center_x(&self) -> f32 {
        self.x + self.width * 0.5
    }

    pub fn right(&self) -> f32 {
        self.x + self.width
    }

    pub fn bottom(&self) -> f32 {
        self.y + self.height
    }

    pub fn to_rect_u32(&self) -> RectU32 {
        RectU32::new(
            self.x.round().max(0.0) as u32,
            self.y.round().max(0.0) as u32,
            self.width.round().max(1.0) as u32,
            self.height.round().max(1.0) as u32,
        )
    }

    fn overlap_ratio(&self, other: &Self) -> f32 {
        let ix0 = self.x.max(other.x);
        let iy0 = self.y.max(other.y);
        let ix1 = self.right().min(other.right());
        let iy1 = self.bottom().min(other.bottom());
        let iw = (ix1 - ix0).max(0.0);
        let ih = (iy1 - iy0).max(0.0);
        let inter = iw * ih;
        if inter <= 0.0 {
            return 0.0;
        }
        let area_a = (self.width * self.height).max(1.0);
        let area_b = (other.width * other.height).max(1.0);
        inter / area_a.min(area_b)
    }
}

/// Groups raw per-word tokens into row-ordered cell phrases (merging tightly spaced characters).
pub fn group_words_into_row_phrases(words: &[PositionedWord]) -> Vec<Vec<PositionedWord>> {
    let mut tokens: Vec<&PositionedWord> = words
        .iter()
        .filter(|w| !w.text.trim().is_empty())
        .collect();
    if tokens.is_empty() {
        return Vec::new();
    }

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

    let phrase_gap = (median_h * 0.85).max(8.0);
    let mut row_phrases: Vec<Vec<PositionedWord>> = Vec::with_capacity(rows.len());

    for (_, mut row_words) in rows {
        row_words.sort_by(|a, b| a.x.total_cmp(&b.x));
        let mut phrases: Vec<PositionedWord> = Vec::new();
        for w in row_words {
            if let Some(prev) = phrases.last_mut()
                && (w.x - prev.right()) <= phrase_gap
            {
                let gap = w.x - prev.right();
                if gap >= median_h * 0.20 && should_insert_space(&prev.text, &w.text) {
                    prev.text.push(' ');
                }
                prev.text.push_str(w.text.trim());
                let new_right = prev.right().max(w.right());
                let new_bottom = prev.bottom().max(w.bottom());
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

    row_phrases
}

/// Fuses a `zh-Hans` OCR pass and an `en-US` OCR pass at the phrase level.
///
/// Rationale: `Windows.Media.Ocr` runs one language pack per engine instance.
/// `zh-Hans` frequently hallucinates CJK characters or `×`/`*` inside ASCII serial numbers
/// (e.g., `SOMX000938` -> `SOM×佣0938`), whereas `en-US` reads ASCII/digit codes cleanly
/// but mangles real Chinese words. This merger keeps `en-US` whenever an overlapping phrase
/// is clearly an ASCII/numeric/symbol code and keeps `zh-Hans` for genuine CJK text.
pub fn merge_bilingual_words(
    zh_words: &[PositionedWord],
    en_words: &[PositionedWord],
) -> Vec<PositionedWord> {
    if en_words.is_empty() {
        return zh_words.to_vec();
    }
    if zh_words.is_empty() {
        return en_words.to_vec();
    }

    let zh_phrases: Vec<PositionedWord> = group_words_into_row_phrases(zh_words)
        .into_iter()
        .flatten()
        .collect();
    let en_phrases: Vec<PositionedWord> = group_words_into_row_phrases(en_words)
        .into_iter()
        .flatten()
        .collect();

    let mut used_en = vec![false; en_phrases.len()];
    let mut merged = Vec::with_capacity(zh_phrases.len());

    for zh in &zh_phrases {
        // Collect all en phrases overlapping this zh phrase (handles en splitting a code into 2 tokens).
        let mut overlapping_indices: Vec<usize> = en_phrases
            .iter()
            .enumerate()
            .filter(|(_, en)| zh.overlap_ratio(en) >= 0.35)
            .map(|(idx, _)| idx)
            .collect();
        overlapping_indices.sort_by(|&a, &b| en_phrases[a].x.total_cmp(&en_phrases[b].x));

        if overlapping_indices.is_empty() {
            merged.push(zh.clone());
            continue;
        }

        let mut combined_en_text = String::new();
        for &idx in &overlapping_indices {
            used_en[idx] = true;
            let part = en_phrases[idx].text.trim();
            if !combined_en_text.is_empty() && should_insert_space(&combined_en_text, part) {
                combined_en_text.push(' ');
            }
            combined_en_text.push_str(part);
        }

        if prefer_english_phrase(&zh.text, &combined_en_text) {
            merged.push(PositionedWord {
                text: combined_en_text,
                x: zh.x,
                y: zh.y,
                width: zh.width,
                height: zh.height,
            });
        } else {
            merged.push(zh.clone());
        }
    }

    // Keep any clean ASCII phrases detected only by the English recognizer.
    for (idx, en) in en_phrases.into_iter().enumerate() {
        if !used_en[idx] && is_clean_ascii_code(&en.text) {
            merged.push(en);
        }
    }

    merged
}

/// Decides whether `en_text` is a cleaner recognition than `zh_text` for the same bounding box.
fn prefer_english_phrase(zh_text: &str, en_text: &str) -> bool {
    let en_trimmed = en_text.trim();
    if en_trimmed.is_empty() {
        return false;
    }

    let zh_chars: Vec<char> = zh_text.chars().filter(|c| !c.is_whitespace()).collect();
    let en_chars: Vec<char> = en_trimmed.chars().filter(|c| !c.is_whitespace()).collect();
    if zh_chars.is_empty() || en_chars.is_empty() {
        return false;
    }

    let zh_cjk = zh_chars.iter().filter(|&&c| is_cjk(c)).count();
    let zh_ascii_alnum = zh_chars.iter().filter(|c| c.is_ascii_alphanumeric()).count();
    let zh_suspicious_sym = zh_chars
        .iter()
        .filter(|&&c| matches!(c, '×' | '÷' | '·' | '•' | '*' | '—' | '一' | '丨' | '口'))
        .count();

    let en_alnum = en_chars.iter().filter(|c| c.is_ascii_alphanumeric()).count();
    let en_clean = is_clean_ascii_code(en_trimmed);

    // Case 1: zh phrase has ZERO CJK characters (pure ASCII/symbols) -> prefer clean en-US
    // (fixes `X` -> `*` / `×`, `0` -> `O`, etc. on codes and English words).
    if zh_cjk == 0 && en_clean && en_alnum >= zh_ascii_alnum {
        return true;
    }

    // Case 2: zh phrase is mostly ASCII/digits with 1–2 suspicious CJK/symbol glitches
    // (classic `SOMX000938` -> `SOM×佣0938` pattern), while en-US sees a clean alphanumeric string!
    if zh_ascii_alnum >= 2
        && zh_cjk <= 2
        && (zh_ascii_alnum as f32 / zh_chars.len() as f32) >= 0.5
        && en_clean
        && en_alnum > zh_ascii_alnum
    {
        return true;
    }

    // Case 3: Single or short suspicious glyph (`×`, `*`, `一`) where en-US sees a clean letter/digit (`X`).
    if zh_chars.len() <= 2 && zh_suspicious_sym > 0 && en_clean && en_alnum >= 1 {
        return true;
    }

    false
}

fn is_cjk(c: char) -> bool {
    matches!(
        c as u32,
        0x4E00..=0x9FFF | 0x3400..=0x4DBF | 0xF900..=0xFAFF
    )
}

fn is_clean_ascii_code(s: &str) -> bool {
    let non_ws: Vec<char> = s.chars().filter(|c| !c.is_whitespace()).collect();
    if non_ws.is_empty() {
        return false;
    }
    let alnum = non_ws.iter().filter(|c| c.is_ascii_alphanumeric()).count();
    let allowed = non_ws
        .iter()
        .filter(|c| {
            c.is_ascii_alphanumeric()
                || matches!(
                    **c,
                    '-' | '_' | '.' | '/' | ':' | '+' | '=' | '(' | ')' | '%' | ',' | '@' | '#' | '$'
                )
        })
        .count();
    alnum >= 1 && allowed == non_ws.len()
}

/// Determines whether recognized positioned words genuinely exhibit a multi-row,
/// multi-column tabular layout (as opposed to a prose paragraph, single line, code block,
/// or sparse scattered UI labels).
pub fn is_likely_table(words: &[PositionedWord]) -> bool {
    let row_phrases = group_words_into_row_phrases(words);
    if row_phrases.len() < 2 {
        return false;
    }

    let col_bands = discover_column_bands(&row_phrases);
    let num_rows = row_phrases.len();
    let num_cols = col_bands.len();
    if num_cols < 2 {
        return false;
    }

    let mut multi_col_rows = 0usize;
    let mut populated_cells = 0usize;
    let mut col_hit_counts = vec![0usize; num_cols];

    for phrases in &row_phrases {
        let mut row_cols = vec![false; num_cols];
        for phrase in phrases {
            let col_idx = nearest_column_band(phrase.center_x(), &col_bands);
            row_cols[col_idx] = true;
        }
        let distinct_cols = row_cols.iter().filter(|&&hit| hit).count();
        if distinct_cols >= 2 {
            multi_col_rows += 1;
        }
        populated_cells += distinct_cols;
        for (c, &hit) in row_cols.iter().enumerate() {
            if hit {
                col_hit_counts[c] += 1;
            }
        }
    }

    // Require at least 2 rows that span multiple columns and at least 2 columns
    // populated across multiple rows (rejects single-column prose with 1 indented line).
    let active_cols = col_hit_counts.iter().filter(|&&cnt| cnt >= 2).count();
    let fill_ratio = populated_cells as f32 / (num_rows * num_cols).max(1) as f32;

    multi_col_rows >= 2 && active_cols >= 2 && populated_cells >= 4 && fill_ratio >= 0.35
}

/// Clusters positioned words into a [`TableDocument`] only if they form a valid tabular layout.
/// Returns `None` when the screenshot is plain prose, a single line, or non-tabular content.
pub fn try_cluster_words_into_table(
    words: &[PositionedWord],
    title: Option<String>,
) -> Option<TableDocument> {
    if !is_likely_table(words) {
        return None;
    }
    Some(cluster_words_into_table(words, title))
}

fn discover_column_bands(row_phrases: &[Vec<PositionedWord>]) -> Vec<(f32, f32)> {
    let mut intervals: Vec<(f32, f32)> = row_phrases
        .iter()
        .flat_map(|row| row.iter().map(|p| (p.x, p.right())))
        .collect();
    intervals.sort_by(|a, b| a.0.total_cmp(&b.0));

    let mut col_bands: Vec<(f32, f32)> = Vec::new();
    for (start, end) in intervals {
        if let Some(last) = col_bands.last_mut()
            && start <= last.1 + 4.0
        {
            last.1 = last.1.max(end);
        } else {
            col_bands.push((start, end));
        }
    }
    col_bands
}

fn nearest_column_band(cx: f32, col_bands: &[(f32, f32)]) -> usize {
    col_bands
        .iter()
        .enumerate()
        .min_by(|(_, (a0, a1)), (_, (b0, b1))| {
            let da = distance_to_interval(cx, *a0, *a1);
            let db = distance_to_interval(cx, *b0, *b1);
            da.total_cmp(&db)
        })
        .map(|(i, _)| i)
        .unwrap_or(0)
}

/// Clusters recognized words into rows and columns using X-interval overlap projection
/// to build a [`TableDocument`] supporting left-, center-, and right-aligned columns.
pub fn cluster_words_into_table(words: &[PositionedWord], title: Option<String>) -> TableDocument {
    let row_phrases = group_words_into_row_phrases(words);
    if row_phrases.is_empty() {
        let mut doc = TableDocument::new(0, 0);
        doc.title = title;
        return doc;
    }

    let col_bands = discover_column_bands(&row_phrases);
    let num_rows = row_phrases.len() as u32;
    let num_cols = col_bands.len().max(1) as u32;
    let mut doc = TableDocument::new(num_rows, num_cols);
    doc.title = title;

    for (r_idx, phrases) in row_phrases.into_iter().enumerate() {
        let mut row_slots: Vec<Option<TableCell>> = vec![None; num_cols as usize];
        for phrase in phrases {
            let col_idx = nearest_column_band(phrase.center_x(), &col_bands);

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

fn distance_to_interval(x: f32, lo: f32, hi: f32) -> f32 {
    if x < lo {
        lo - x
    } else if x > hi {
        x - hi
    } else {
        0.0
    }
}

/// Formats positioned words back into reading-order lines for plain text output.
pub fn words_to_plain_text(words: &[PositionedWord]) -> String {
    group_words_into_row_phrases(words)
        .into_iter()
        .map(|row| {
            row.into_iter()
                .map(|p| p.text)
                .collect::<Vec<_>>()
                .join("  ")
        })
        .collect::<Vec<_>>()
        .join("\n")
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
    fn clusters_chinese_and_right_aligned_numeric_columns() {
        let words = vec![
            PositionedWord { text: "项目".into(), x: 10.0, y: 10.0, width: 32.0, height: 16.0 },
            PositionedWord { text: "数量".into(), x: 120.0, y: 11.0, width: 32.0, height: 16.0 },
            PositionedWord { text: "金额".into(), x: 240.0, y: 10.0, width: 32.0, height: 16.0 },
            PositionedWord { text: "苹果".into(), x: 12.0, y: 40.0, width: 32.0, height: 16.0 },
            PositionedWord { text: "3".into(), x: 140.0, y: 41.0, width: 10.0, height: 16.0 },
            PositionedWord { text: "15.50".into(), x: 232.0, y: 40.0, width: 40.0, height: 16.0 },
        ];

        assert!(is_likely_table(&words));
        let table = try_cluster_words_into_table(&words, Some("清单".into()))
            .expect("valid multi-row multi-col table");
        assert_eq!((table.rows, table.cols), (2, 3));
        assert_eq!(table.cell_at(0, 0).map(|c| c.text.as_str()), Some("项目"));
        assert!(table.cell_at(0, 0).unwrap().is_header);
        assert_eq!(table.cell_at(1, 1).map(|c| c.text.as_str()), Some("3"));
        assert_eq!(table.cell_at(1, 2).map(|c| c.text.as_str()), Some("15.50"));
    }

    #[test]
    fn rejects_non_table_prose_and_single_line() {
        let prose = vec![
            PositionedWord {
                text: "这是一段普通的中文说明文字，没有表格列对齐结构。".into(),
                x: 10.0,
                y: 10.0,
                width: 320.0,
                height: 16.0,
            },
            PositionedWord {
                text: "第二行同样是连续段落文本，不应该被强制识别成表格。".into(),
                x: 10.0,
                y: 36.0,
                width: 330.0,
                height: 16.0,
            },
        ];
        assert!(!is_likely_table(&prose));
        assert!(try_cluster_words_into_table(&prose, None).is_none());

        let single_line = vec![
            PositionedWord { text: "SOMX000938".into(), x: 10.0, y: 10.0, width: 90.0, height: 16.0 },
            PositionedWord { text: "状态正常".into(), x: 160.0, y: 10.0, width: 64.0, height: 16.0 },
        ];
        assert!(!is_likely_table(&single_line));
    }

    #[test]
    fn bilingual_fusion_fixes_alphanumeric_codes_and_preserves_chinese() {
        let zh_words = vec![
            PositionedWord { text: "物料编码".into(), x: 10.0, y: 10.0, width: 70.0, height: 16.0 },
            PositionedWord { text: "SOM×佣0938".into(), x: 120.0, y: 10.0, width: 96.0, height: 16.0 },
            PositionedWord { text: "*".into(), x: 240.0, y: 10.0, width: 12.0, height: 16.0 },
        ];
        let en_words = vec![
            PositionedWord { text: "#$@!".into(), x: 10.0, y: 10.0, width: 70.0, height: 16.0 },
            PositionedWord { text: "SOMX000938".into(), x: 120.0, y: 10.0, width: 96.0, height: 16.0 },
            PositionedWord { text: "X".into(), x: 240.0, y: 10.0, width: 12.0, height: 16.0 },
        ];

        let fused = merge_bilingual_words(&zh_words, &en_words);
        assert_eq!(fused.len(), 3);
        assert_eq!(fused[0].text, "物料编码");
        assert_eq!(fused[1].text, "SOMX000938");
        assert_eq!(fused[2].text, "X");
    }
}
