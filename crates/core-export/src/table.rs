use std::path::Path;

use core_models::{CellAlignment, TableDocument};
use rust_xlsxwriter::{Format, FormatAlign, Workbook};

use crate::{ExportError, escape_html};

/// Exports a [`TableDocument`] to GitHub-Flavored Markdown table syntax.
pub fn export_table_markdown(table: &TableDocument) -> String {
    if table.rows == 0 || table.cols == 0 {
        return String::new();
    }

    let grid = table.to_dense_grid();
    let mut lines = Vec::with_capacity(grid.len() + 1);

    for (row_idx, row) in grid.iter().enumerate() {
        let escaped: Vec<String> = row
            .iter()
            .map(|cell| cell.replace('|', "\\|").replace('\n', "<br>"))
            .collect();
        lines.push(format!("| {} |", escaped.join(" | ")));

        if row_idx == 0 {
            let separators: Vec<&str> = (0..table.cols)
                .map(|col| match table.cell_at(0, col).map(|c| c.alignment) {
                    Some(CellAlignment::Center) => ":---:",
                    Some(CellAlignment::Right) => "---:",
                    _ => "---",
                })
                .collect();
            lines.push(format!("| {} |", separators.join(" | ")));
        }
    }

    lines.join("\n")
}

/// Exports a [`TableDocument`] to semantic HTML `<table>` markup with span support.
pub fn export_table_html(table: &TableDocument) -> String {
    if table.rows == 0 || table.cols == 0 {
        return "<table></table>".to_owned();
    }

    let mut covered = vec![vec![false; table.cols as usize]; table.rows as usize];
    let mut html = String::from("<table>\n");

    for r in 0..table.rows {
        html.push_str("  <tr>\n");
        for c in 0..table.cols {
            if covered[r as usize][c as usize] {
                continue;
            }
            if let Some(cell) = table.cell_at(r, c) {
                let rs = cell.row_span.max(1);
                let cs = cell.col_span.max(1);
                for dr in 0..rs {
                    for dc in 0..cs {
                        if let Some(slot) = covered
                            .get_mut((r + dr) as usize)
                            .and_then(|row| row.get_mut((c + dc) as usize))
                        {
                            *slot = true;
                        }
                    }
                }

                let tag = if cell.is_header { "th" } else { "td" };
                html.push_str(&format!("    <{tag}"));
                if rs > 1 {
                    html.push_str(&format!(" rowspan=\"{rs}\""));
                }
                if cs > 1 {
                    html.push_str(&format!(" colspan=\"{cs}\""));
                }
                html.push('>');
                html.push_str(&escape_html(&cell.text));
                html.push_str(&format!("</{tag}>\n"));
            } else {
                html.push_str("    <td></td>\n");
            }
        }
        html.push_str("  </tr>\n");
    }

    html.push_str("</table>");
    html
}

/// Exports a [`TableDocument`] into an in-memory `.xlsx` binary payload using [`rust_xlsxwriter`].
pub fn export_table_xlsx_bytes(table: &TableDocument) -> Result<Vec<u8>, ExportError> {
    let mut workbook = Workbook::new();
    let worksheet = workbook.add_worksheet();
    if let Some(title) = &table.title {
        let sanitized: String = title
            .chars()
            .filter(|c| !matches!(c, '[' | ']' | ':' | '*' | '?' | '/' | '\\'))
            .take(31)
            .collect();
        if !sanitized.is_empty() {
            worksheet.set_name(&sanitized)?;
        }
    }

    for cell in &table.cells {
        let mut format = Format::new();
        if cell.is_header {
            format = format.set_bold();
        }
        format = match cell.alignment {
            CellAlignment::Left => format.set_align(FormatAlign::Left),
            CellAlignment::Center => format.set_align(FormatAlign::Center),
            CellAlignment::Right => format.set_align(FormatAlign::Right),
        };

        let row_span = cell.row_span.max(1);
        let col_span = cell.col_span.max(1);
        let col_u16 = u16::try_from(cell.col).unwrap_or(u16::MAX);

        if row_span > 1 || col_span > 1 {
            let last_row = cell.row.saturating_add(row_span - 1);
            let last_col = u16::try_from(cell.col.saturating_add(col_span - 1)).unwrap_or(u16::MAX);
            worksheet.merge_range(cell.row, col_u16, last_row, last_col, &cell.text, &format)?;
        } else {
            worksheet.write_string_with_format(cell.row, col_u16, &cell.text, &format)?;
        }
    }

    Ok(workbook.save_to_buffer()?)
}

/// Exports a [`TableDocument`] directly to a `.xlsx` file on disk.
pub fn export_table_xlsx_file(table: &TableDocument, path: &Path) -> Result<(), ExportError> {
    let bytes = export_table_xlsx_bytes(table)?;
    std::fs::write(path, bytes)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use core_models::TableCell;

    use super::*;

    #[test]
    fn exports_markdown_html_and_xlsx() {
        let mut table = TableDocument::new(2, 2);
        table.cells = vec![
            TableCell::header(0, 0, "Item"),
            TableCell::header(0, 1, "Price"),
            TableCell::new(1, 0, "Apple"),
            TableCell::new(1, 1, "3.50"),
        ];

        let md = export_table_markdown(&table);
        assert!(md.contains("| Item | Price |"));
        assert!(md.contains("| Apple | 3.50 |"));

        let html = export_table_html(&table);
        assert!(html.contains("<th>Item</th>"));
        assert!(html.contains("<td>3.50</td>"));

        let xlsx = export_table_xlsx_bytes(&table).expect("xlsx generation should succeed");
        // XLSX files are ZIP archives beginning with PK\x03\x04
        assert!(xlsx.starts_with(b"PK\x03\x04"));
    }
}
