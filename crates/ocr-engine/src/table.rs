use crate::OcrLine;

/// Cluster OCR line bounding boxes into a 2D table grid (`rows[row][col]`).
///
/// 1. Lines whose vertical centers fall within `0.6 * median_height` are grouped into the same row.
/// 2. Rows are ordered top-to-bottom; items in each row are ordered left-to-right.
/// 3. Column anchor x-positions are clustered across all rows so sparse cells align cleanly.
pub fn reconstruct_table(lines: &[OcrLine]) -> Vec<Vec<String>> {
    let valid: Vec<&OcrLine> = lines
        .iter()
        .filter(|l| !l.text.trim().is_empty())
        .collect();
    if valid.is_empty() {
        return Vec::new();
    }

    let mut heights: Vec<i32> = valid.iter().map(|l| l.bbox[3].max(1)).collect();
    heights.sort_unstable();
    let median_h = heights[heights.len() / 2].max(8) as f32;
    let row_tol = (median_h * 0.65).max(8.0);

    // Sort by vertical center first.
    let mut sorted = valid;
    sorted.sort_by(|a, b| {
        let ay = a.bbox[1] as f32 + a.bbox[3] as f32 * 0.5;
        let by = b.bbox[1] as f32 + b.bbox[3] as f32 * 0.5;
        ay.total_cmp(&by).then_with(|| a.bbox[0].cmp(&b.bbox[0]))
    });

    let mut raw_rows: Vec<(f32, Vec<&OcrLine>)> = Vec::new();
    for line in sorted {
        let cy = line.bbox[1] as f32 + line.bbox[3] as f32 * 0.5;
        if let Some(last) = raw_rows.last_mut() {
            if (cy - last.0).abs() <= row_tol {
                let n = last.1.len() as f32;
                last.0 = (last.0 * n + cy) / (n + 1.0);
                last.1.push(line);
                continue;
            }
        }
        raw_rows.push((cy, vec![line]));
    }

    for (_, row) in &mut raw_rows {
        row.sort_by_key(|l| l.bbox[0]);
    }

    // Build column anchor clusters from left-edge x positions.
    let mut all_xs: Vec<i32> = raw_rows
        .iter()
        .flat_map(|(_, r)| r.iter().map(|l| l.bbox[0]))
        .collect();
    all_xs.sort_unstable();

    let col_tol = (median_h * 1.4).max(20.0);
    let mut col_anchors: Vec<f32> = Vec::new();
    for x in all_xs {
        let xf = x as f32;
        if let Some(last) = col_anchors.last_mut() {
            if (xf - *last).abs() <= col_tol {
                *last = (*last + xf) * 0.5;
                continue;
            }
        }
        col_anchors.push(xf);
    }

    if col_anchors.is_empty() {
        return Vec::new();
    }

    let num_cols = col_anchors.len();
    let mut grid: Vec<Vec<String>> = Vec::with_capacity(raw_rows.len());

    for (_, row) in raw_rows {
        let mut cells = vec![String::new(); num_cols];
        for line in row {
            let lx = line.bbox[0] as f32;
            let best_col = col_anchors
                .iter()
                .enumerate()
                .min_by(|(_, a), (_, b)| (lx - **a).abs().total_cmp(&(lx - **b).abs()))
                .map(|(i, _)| i)
                .unwrap_or(0);
            if !cells[best_col].is_empty() {
                cells[best_col].push(' ');
            }
            cells[best_col].push_str(line.text.trim());
        }
        grid.push(cells);
    }

    grid
}

/// Format a reconstructed 2D table as a GitHub-Flavored Markdown table.
pub fn table_to_markdown(rows: &[Vec<String>]) -> String {
    if rows.is_empty() {
        return String::new();
    }
    let cols = rows.iter().map(|r| r.len()).max().unwrap_or(0);
    if cols == 0 {
        return String::new();
    }

    let escape = |s: &str| s.replace('|', "\\|").replace('\n', " ");
    let mut out = String::new();

    for (row_idx, row) in rows.iter().enumerate() {
        out.push('|');
        for c in 0..cols {
            let val = row.get(c).map(String::as_str).unwrap_or("");
            out.push(' ');
            out.push_str(&escape(val));
            out.push_str(" |");
        }
        out.push('\n');
        if row_idx == 0 {
            out.push('|');
            for _ in 0..cols {
                out.push_str(" --- |");
            }
            out.push('\n');
        }
    }

    out.trim_end().to_owned()
}

/// Format a reconstructed 2D table as RFC 4180 CSV.
pub fn table_to_csv(rows: &[Vec<String>]) -> String {
    if rows.is_empty() {
        return String::new();
    }
    let cols = rows.iter().map(|r| r.len()).max().unwrap_or(0);
    if cols == 0 {
        return String::new();
    }

    let mut out = String::new();
    for (r_idx, row) in rows.iter().enumerate() {
        if r_idx > 0 {
            out.push('\n');
        }
        for c in 0..cols {
            if c > 0 {
                out.push(',');
            }
            let val = row.get(c).map(String::as_str).unwrap_or("");
            if val.contains(',') || val.contains('"') || val.contains('\n') || val.contains('\r') {
                out.push('"');
                out.push_str(&val.replace('"', "\"\""));
                out.push('"');
            } else {
                out.push_str(val);
            }
        }
    }
    out
}

/// Convenience: directly convert OCR lines to Markdown table string.
pub fn ocr_lines_to_markdown(lines: &[OcrLine]) -> String {
    table_to_markdown(&reconstruct_table(lines))
}

/// Convenience: directly convert OCR lines to CSV string.
pub fn ocr_lines_to_csv(lines: &[OcrLine]) -> String {
    table_to_csv(&reconstruct_table(lines))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(text: &str, x: i32, y: i32, w: i32, h: i32) -> OcrLine {
        OcrLine {
            text: text.to_owned(),
            confidence: 0.99,
            bbox: [x, y, w, h],
        }
    }

    #[test]
    fn reconstructs_table_markdown_and_csv_with_sparse_cells() {
        let lines = vec![
            line("Name", 10, 10, 60, 20),
            line("Score", 150, 12, 60, 20),
            line("Notes", 300, 10, 80, 20),
            line("Alice", 12, 50, 60, 20),
            line("98.5", 152, 51, 50, 20),
            line("Top, \"A\"", 302, 49, 90, 20),
            line("Bob", 10, 90, 50, 20),
            // Missing middle column in row 2
            line("N|A", 300, 92, 40, 20),
        ];

        let table = reconstruct_table(&lines);
        assert_eq!(table.len(), 3);
        assert_eq!(table[0], vec!["Name", "Score", "Notes"]);
        assert_eq!(table[1], vec!["Alice", "98.5", "Top, \"A\""]);
        assert_eq!(table[2], vec!["Bob", "", "N|A"]);

        let md = table_to_markdown(&table);
        assert!(md.contains("| Name | Score | Notes |"));
        assert!(md.contains("| --- | --- | --- |"));
        assert!(md.contains("| Bob |  | N\\|A |"));

        let csv = table_to_csv(&table);
        assert_eq!(
            csv,
            "Name,Score,Notes\nAlice,98.5,\"Top, \"\"A\"\"\"\nBob,,N|A"
        );
    }

    #[test]
    fn empty_lines_produce_empty_outputs() {
        assert!(reconstruct_table(&[]).is_empty());
        assert_eq!(ocr_lines_to_markdown(&[]), "");
        assert_eq!(ocr_lines_to_csv(&[]), "");
    }
}
