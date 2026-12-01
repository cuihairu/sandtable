//! XLSX table reading (calamine; todo "Excel import + calibration round trip",
//! step ①).
//!
//! A table-reading layer isomorphic with this crate's `workbook::read_csv`:
//! one table per read, single header row, returning (header, string rows).
//! Numeric cells render as shortest round-trip numeric text (98 → "98");
//! reading back via `Cell::from_field` / `parse::<f64>` yields the same f64 —
//! the same data going through CSV and XLSX entry points is field-for-field
//! identical in the strings downstream sees (equivalence locked by tests).
//!
//! Consumers: the MCP `sandtable_calibrate` .xlsx observation-data entry
//! (calibration-design "Excel data source"), and the workbook
//! "export → edit → read back" round trip (doc ch. 09).
//!
//! Hard rules:
//! - Read-only. There is no write path here; writing back (simulating a user
//!   editing in Excel) reuses `workbook`'s deterministic packaging — no second
//!   writer is introduced in this module;
//! - Error cells (#REF! etc.) do not echo the cell value, only the sheet name
//!   and row number plus column letter: the minimum information needed to locate
//!   them (the same discipline as the calibration layer's rule that errors
//!   never echo raw data values);
//! - The header row defaults to row 1; rows above `header_row` are skipped
//!   entirely and do not take part in validation;
//! - Strings are not trimmed: same contract as `workbook::read_csv`; trim
//!   semantics belong to the caller (the calibration layer applies the same
//!   trim to both CSV and XLSX entry points);
//! - Coordinates are always worksheet-absolute: calamine's `Range` is
//!   relative to the top-left of the used range (`get` takes relative
//!   coordinates), while a user's sheet may start its used range at any cell
//!   (a blank first row followed by B2 is common). The header row number
//!   (1-based) and the row + column in error reports are converted to
//!   absolute coordinates, matching what is seen in Excel;
//! - Cell budget: an expanded size (used-range start offset + range size)
//!   over [`MAX_XLSX_CELLS`] is refused. The budget runs before densification:
//!   first sweep the bounding box of actually non-empty cells via
//!   `worksheet_cells_reader` (absolute coordinates, including the start
//!   offset), refuse if over budget, then hand off to `worksheet_range` for
//!   densification — calamine's `Range::from_sparse` allocates the entire
//!   bounding box; two far-flung cells (A1 + XFD1048576) would demand ~1.7e10
//!   cells, hundreds of GB, and downstream guards cannot stop process OOM.
//!   The budget must include the start offset: a single XFD1048576 cell has a
//!   1×1 used range but expands to 16384 × 1048576.

use std::fmt;
use std::path::Path;

use calamine::{open_workbook, Data, Reader, Xlsx};

/// Two error classes on read failure; callers use them to decide pass-through
/// policy: the file won't open (report only "unreadable", without unwrapping
/// internal errors) vs. content-level errors (with row/column, which must be
/// passed through verbatim to the end user). One-to-one with the calibration
/// layer's CSV pairing of "mapping file unreadable" / "reading table {table}
/// failed: {e}".
#[derive(Debug)]
pub enum XlsxReadError {
    /// File unreadable: missing, not an xlsx, encrypted, or a corrupt archive.
    Unreadable(String),
    /// Content-level error: error cells (with row/column), missing sheet,
    /// missing header row, header row out of range.
    Content(String),
}

impl fmt::Display for XlsxReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            XlsxReadError::Unreadable(msg) => write!(f, "{msg}"),
            XlsxReadError::Content(msg) => write!(f, "{msg}"),
        }
    }
}

impl std::error::Error for XlsxReadError {}

/// Per-sheet read budget (actual expanded size: rows × cols including the
/// start offset, in cells). Normal calibration observation sheets are far
/// smaller; hitting the line is almost always "stray cells far from the body
/// inflating the used range".
const MAX_XLSX_CELLS: usize = 2_000_000;

/// Sheet list (in workbook order).
pub fn sheet_names(path: &Path) -> Result<Vec<String>, XlsxReadError> {
    let wb: Xlsx<_> = open_workbook(path)
        .map_err(|e| XlsxReadError::Unreadable(format!("{} 不可读: {e}", path.display())))?;
    Ok(wb.sheet_names())
}

/// Read one sheet into (header, data rows), isomorphic with CSV reading.
///
/// - `sheet`: `None` takes the first sheet; a missing named sheet errors and
///   lists available names;
/// - `header_row`: 1-based header row number; rows above it are skipped
///   entirely;
/// - Type inference: number → shortest round-trip numeric text (98 → "98"),
///   text → verbatim, boolean → "true"/"false", date/duration cells rendered
///   by their underlying value (serial number or ISO text), empty cell →
///   empty string;
/// - Validation: Excel error cells are collected one by one and reported in
///   one shot (up to 8 listed, with a total), each reporting
///   "sheet name + row number + column letter", never echoing cell values.
pub fn read_sheet(
    path: &Path,
    sheet: Option<&str>,
    header_row: usize,
) -> Result<(Vec<String>, Vec<Vec<String>>), XlsxReadError> {
    if header_row == 0 {
        return Err(XlsxReadError::Content("表头行号从 1 开始".into()));
    }
    let mut wb: Xlsx<_> = open_workbook(path)
        .map_err(|e| XlsxReadError::Unreadable(format!("{} 不可读: {e}", path.display())))?;
    let names = wb.sheet_names();
    let Some(first) = names.first() else {
        return Err(XlsxReadError::Unreadable(format!(
            "{} 不含任何工作表",
            path.display()
        )));
    };
    let name: &str = match sheet {
        Some(want) => match names.iter().find(|n| n.as_str() == want) {
            Some(found) => found.as_str(),
            None => {
                return Err(XlsxReadError::Content(format!(
                    "{} 没有工作表「{want}」;可用工作表:{}",
                    path.display(),
                    names.join("、")
                )))
            }
        },
        None => first.as_str(),
    };
    // Pre-read guard: calamine's worksheet_range densifies via
    // Range::from_sparse, allocating the entire used-range bounding box (two
    // far-flung cells A1 + XFD1048576 would demand ~1.7e10 cells, hundreds of
    // GB, process OOM); the downstream budget runs after it and cannot stop
    // that. worksheet_cells_reader produces non-empty cells sparsely from the
    // XML stream: sweep it first for the real bounding box (absolute
    // coordinates, including the start offset) and refuse if over budget;
    // once the budget passes, worksheet_range's densification is clamped
    // within MAX_XLSX_CELLS (2026-11-09 audit: the original downstream guard
    // did not protect against process OOM).
    let mut total_rows: usize = 0;
    let mut total_cols: usize = 0;
    let mut has_cells = false;
    {
        let mut reader = wb
            .worksheet_cells_reader(name)
            .map_err(|e| XlsxReadError::Unreadable(format!("{} 不可读: {e}", path.display())))?;
        let mut max_row = 0u32;
        let mut max_col = 0u32;
        while let Some(cell) = reader
            .next_cell()
            .map_err(|e| XlsxReadError::Unreadable(format!("{} 不可读: {e}", path.display())))?
        {
            let (row, col) = cell.get_position();
            has_cells = true;
            max_row = max_row.max(row);
            max_col = max_col.max(col);
        }
        if has_cells {
            // Absolute-coordinate contract: the bounding box counts from A1
            // (0,0) and includes the start offset — consistent with the
            // downstream expansion, the header row number, and error rows/cols.
            total_rows = max_row as usize + 1;
            total_cols = max_col as usize + 1;
        }
    }
    let cells = total_rows.saturating_mul(total_cols);
    if cells > MAX_XLSX_CELLS {
        return Err(XlsxReadError::Content(format!(
            "{} [{name}] 单元格数 {cells} 超出读取预算 {MAX_XLSX_CELLS}(工作表过大,或含远离主体的散落单元格)",
            path.display()
        )));
    }
    let range = wb
        .worksheet_range(name)
        .map_err(|e| XlsxReadError::Unreadable(format!("{} 不可读: {e}", path.display())))?;
    let (height, width) = range.get_size();
    if width == 0 || height == 0 {
        return Err(XlsxReadError::Content(format!(
            "{} [{name}] 是空工作表(无表头)",
            path.display()
        )));
    }
    // calamine's Range is relative to the used range's top-left (get takes
    // relative coordinates); externally everything is converted to
    // worksheet-absolute coordinates — header row number and error row +
    // column both absolute, matching Excel (2026-11-07 audit: relative
    // coordinates would misalign sheets starting at B2).
    let (start_row, start_col) = range.start().unwrap_or((0, 0));
    let (start_row, start_col) = (start_row as usize, start_col as usize);
    if header_row > total_rows {
        return Err(XlsxReadError::Content(format!(
            "{} [{name}] 表头行 {header_row} 超出数据范围(共 {total_rows} 行)",
            path.display()
        )));
    }

    let mut error_rows: Vec<String> = Vec::new();
    let mut cell_text = |cell: Option<&Data>, row: usize, col: usize| -> String {
        match cell {
            None | Some(Data::Empty) => String::new(),
            Some(Data::String(text)) => text.clone(),
            Some(Data::Bool(value)) => value.to_string(),
            Some(Data::Int(value)) => value.to_string(),
            Some(Data::Float(value)) if value.is_finite() => value.to_string(),
            Some(Data::DateTime(value)) => value.as_f64().to_string(),
            Some(Data::DateTimeIso(text)) | Some(Data::DurationIso(text)) => text.clone(),
            Some(Data::Float(_)) => {
                error_rows.push(non_finite_message(name, row, col));
                String::new()
            }
            Some(Data::Error(_)) => {
                // Never echo the cell value (an error code is a value too);
                // row number + column letter are enough to locate it.
                error_rows.push(error_cell_message(name, row, col));
                String::new()
            }
        }
    };

    // Cells outside the used range (including entire rows above / columns to
    // the left of it) are treated as empty cells.
    let cell_at = |abs_row: usize, abs_col: usize| -> Option<&Data> {
        if abs_row >= start_row
            && abs_row < start_row + height
            && abs_col >= start_col
            && abs_col < start_col + width
        {
            range.get((abs_row - start_row, abs_col - start_col))
        } else {
            None
        }
    };

    let header: Vec<String> = (0..total_cols)
        .map(|col| cell_text(cell_at(header_row - 1, col), header_row - 1, col))
        .collect();
    let mut rows: Vec<Vec<String>> = Vec::with_capacity(total_rows - header_row);
    for row in header_row..total_rows {
        rows.push(
            (0..total_cols)
                .map(|col| cell_text(cell_at(row, col), row, col))
                .collect(),
        );
    }
    if !error_rows.is_empty() {
        let total = error_rows.len();
        let shown: Vec<String> = error_rows.iter().take(8).cloned().collect();
        return Err(XlsxReadError::Content(format!(
            "{} [{name}] 含 {total} 处不可读单元格:{}{}",
            path.display(),
            shown.join(";"),
            if total > 8 {
                format!("(其余 {total} 处同型)")
            } else {
                String::new()
            }
        )));
    }
    Ok((header, rows))
}

fn error_cell_message(sheet: &str, row: usize, col: usize) -> String {
    format!(
        "[{sheet}] 第 {} 行 {} 列:Excel 错误单元格,值不可读",
        row + 1,
        crate::workbook::col_letter(col)
    )
}

fn non_finite_message(sheet: &str, row: usize, col: usize) -> String {
    format!(
        "[{sheet}] 第 {} 行 {} 列:非有限数值,不可读",
        row + 1,
        crate::workbook::col_letter(col)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workbook::{Sheet, Workbook};
    use std::fs;
    use std::io::Write as _;

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("st-cli-xlsx-{tag}-{}-{nanos}", std::process::id()))
    }

    /// Single-sheet workbook fixture: header + text rows (numeric inference
    /// is the writer's `from_table`'s job).
    fn write_book(path: &Path, sheets: Vec<Sheet>) {
        Workbook::from_sheets(sheets).write(path).unwrap();
    }

    fn table(name: &str, header: &[&str], rows: &[&[&str]]) -> Sheet {
        Sheet::from_table(
            name,
            header.iter().map(|s| s.to_string()).collect(),
            rows.iter()
                .map(|r| r.iter().map(|s| s.to_string()).collect())
                .collect(),
        )
    }

    #[test]
    fn read_back_is_csv_isomorphic() {
        let dir = temp_dir("iso");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("daily.xlsx");
        write_book(
            &path,
            vec![table(
                "daily",
                &["day", "win_rate", "note"],
                &[&["1", "0.5", "题词"], &["2", "0.985", ""]],
            )],
        );
        let (header, rows) = read_sheet(&path, Some("daily"), 1).unwrap();
        assert_eq!(header, vec!["day", "win_rate", "note"]);
        assert_eq!(
            rows,
            vec![
                vec!["1".to_string(), "0.5".to_string(), "题词".to_string()],
                vec!["2".to_string(), "0.985".to_string(), String::new()],
            ]
        );
        // Numeric text reads back to the same f64 (shortest round trip, no drift).
        assert_eq!(rows[1][1].parse::<f64>().unwrap(), 0.985);
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn sheet_selection_defaults_to_first_and_reports_missing() {
        let dir = temp_dir("sheets");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("book.xlsx");
        write_book(
            &path,
            vec![
                table("alpha", &["a"], &[&["1"]]),
                table("beta", &["b"], &[&["2"]]),
            ],
        );
        let (header, _) = read_sheet(&path, None, 1).unwrap();
        assert_eq!(header, vec!["a"]);
        let (header, rows) = read_sheet(&path, Some("beta"), 1).unwrap();
        assert_eq!(header, vec!["b"]);
        assert_eq!(rows, vec![vec!["2".to_string()]]);

        let err = read_sheet(&path, Some("gamma"), 1).unwrap_err();
        let message = err.to_string();
        assert!(message.contains("没有工作表「gamma」"), "{message}");
        assert!(message.contains("alpha、beta"), "{message}");

        assert_eq!(
            sheet_names(&path).unwrap(),
            vec!["alpha".to_string(), "beta".to_string()]
        );
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn header_row_maps_and_skips_leading_rows() {
        let dir = temp_dir("header");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("titled.xlsx");
        // Row 1 is a title row (one cell); the real header is row 2:
        // header_row=2 reads it.
        write_book(
            &path,
            vec![table(
                "t",
                &["标题"],
                &[&["day", "value"], &["1", "10"], &["2", "20"]],
            )],
        );
        let (header, rows) = read_sheet(&path, Some("t"), 2).unwrap();
        assert_eq!(header, vec!["day", "value"]);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0], vec!["1".to_string(), "10".to_string()]);

        let err = read_sheet(&path, Some("t"), 9).unwrap_err();
        assert!(err.to_string().contains("超出数据范围"), "{err}");
        let err = read_sheet(&path, Some("t"), 0).unwrap_err();
        assert!(err.to_string().contains("从 1 开始"), "{err}");
        fs::remove_dir_all(&dir).ok();
    }

    /// Replace sheet1.xml via zip surgery, constructing cell types the
    /// writer never produces (boolean, Excel error values): the reader must
    /// render by type inference / report errors by row and column.
    fn patch_sheet1(src: &Path, dst: &Path, xml: &str) {
        let file = fs::File::open(src).unwrap();
        let mut archive = zip::ZipArchive::new(file).unwrap();
        let out = fs::File::create(dst).unwrap();
        let mut zw = zip::ZipWriter::new(out);
        for index in 0..archive.len() {
            let entry = archive.by_index(index).unwrap();
            let is_sheet1 = entry
                .name()
                .map(|name| name == "xl/worksheets/sheet1.xml")
                .unwrap_or(false);
            if is_sheet1 {
                let opts = zip::write::SimpleFileOptions::default()
                    .compression_method(zip::CompressionMethod::Deflated);
                zw.start_file("xl/worksheets/sheet1.xml", opts).unwrap();
                zw.write_all(xml.as_bytes()).unwrap();
            } else {
                zw.raw_copy_file(entry).unwrap();
            }
        }
        zw.finish().unwrap();
    }

    const TYPED_SHEET_XML: &str = concat!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>",
        "<worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\">",
        "<sheetData>",
        "<row r=\"1\"><c r=\"A1\" t=\"inlineStr\"><is><t>flag</t></is></c>",
        "<c r=\"B1\" t=\"inlineStr\"><is><t>num</t></is></c></row>",
        "<row r=\"2\"><c r=\"A2\" t=\"b\"><v>1</v></c><c r=\"B2\"><v>1.5</v></c></row>",
        "<row r=\"3\"><c r=\"A3\" t=\"b\"><v>0</v></c><c r=\"B3\"></c></row>",
        "</sheetData></worksheet>"
    );

    const ERROR_SHEET_XML: &str = concat!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>",
        "<worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\">",
        "<sheetData>",
        "<row r=\"1\"><c r=\"A1\" t=\"inlineStr\"><is><t>v</t></is></c></row>",
        "<row r=\"2\"><c r=\"A2\" t=\"e\"><v>#REF!</v></c></row>",
        "<row r=\"4\"><c r=\"A4\" t=\"e\"><v>#DIV/0!</v></c></row>",
        "</sheetData></worksheet>"
    );

    #[test]
    fn typed_cells_render_and_error_cells_report_row_numbers() {
        let dir = temp_dir("typed");
        fs::create_dir_all(&dir).unwrap();
        let base = dir.join("base.xlsx");
        write_book(&base, vec![table("s", &["x"], &[&["1"]])]);

        let typed = dir.join("typed.xlsx");
        patch_sheet1(&base, &typed, TYPED_SHEET_XML);
        let (header, rows) = read_sheet(&typed, None, 1).unwrap();
        assert_eq!(header, vec!["flag", "num"]);
        assert_eq!(
            rows,
            vec![
                vec!["true".to_string(), "1.5".to_string()],
                vec!["false".to_string(), String::new()],
            ]
        );

        let error = dir.join("error.xlsx");
        patch_sheet1(&base, &error, ERROR_SHEET_XML);
        let err = read_sheet(&error, None, 1).unwrap_err();
        let message = err.to_string();
        assert!(matches!(err, XlsxReadError::Content(_)), "{message}");
        // Rows reported (rows 2 and 4, column A); error cell values (#REF!
        // etc.) are never echoed.
        assert!(message.contains("第 2 行 A 列"), "{message}");
        assert!(message.contains("第 4 行 A 列"), "{message}");
        assert!(message.contains("2 处不可读单元格"), "{message}");
        assert!(!message.contains("#REF!"), "{message}");
        assert!(!message.contains("#DIV/0!"), "{message}");
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn header_only_sheet_yields_zero_rows_and_garbage_file_is_unreadable() {
        let dir = temp_dir("edges");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("header_only.xlsx");
        write_book(&path, vec![table("s", &["a", "b"], &[])]);
        let (header, rows) = read_sheet(&path, None, 1).unwrap();
        assert_eq!(header, vec!["a", "b"]);
        assert!(rows.is_empty());

        let junk = dir.join("junk.xlsx");
        fs::write(&junk, b"not a zip").unwrap();
        let err = read_sheet(&junk, None, 1).unwrap_err();
        assert!(
            matches!(err, XlsxReadError::Unreadable(_)),
            "垃圾文件应归 Unreadable: {err}"
        );
        fs::remove_dir_all(&dir).ok();
    }

    /// Used range starting at B2 (a blank first row and column are common in
    /// user files): calamine's Range.get takes relative coordinates, so the
    /// reader must convert back to worksheet-absolute coordinates — header
    /// row number, data row numbers, and error row + column all match Excel
    /// (2026-11-07 audit).
    const OFFSET_SHEET_XML: &str = concat!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>",
        "<worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\">",
        "<sheetData>",
        "<row r=\"2\"><c r=\"B2\" t=\"inlineStr\"><is><t>day</t></is></c>",
        "<c r=\"C2\" t=\"inlineStr\"><is><t>win_rate</t></is></c></row>",
        "<row r=\"3\"><c r=\"B3\"><v>1</v></c><c r=\"C3\"><v>0.5</v></c></row>",
        "<row r=\"5\"><c r=\"B5\"><v>2</v></c><c r=\"C5\"><v>0.985</v></c></row>",
        "</sheetData></worksheet>"
    );

    const OFFSET_ERROR_SHEET_XML: &str = concat!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>",
        "<worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\">",
        "<sheetData>",
        "<row r=\"2\"><c r=\"B2\" t=\"inlineStr\"><is><t>day</t></is></c></row>",
        "<row r=\"3\"><c r=\"B3\"><v>1</v></c></row>",
        "<row r=\"4\"><c r=\"C4\" t=\"e\"><v>#REF!</v></c></row>",
        "</sheetData></worksheet>"
    );

    #[test]
    fn offset_used_range_reads_by_absolute_coordinates() {
        let dir = temp_dir("offset");
        fs::create_dir_all(&dir).unwrap();
        let base = dir.join("base.xlsx");
        write_book(&base, vec![table("anchor", &["a"], &[&["1"]])]);

        let offset = dir.join("offset.xlsx");
        patch_sheet1(&base, &offset, OFFSET_SHEET_XML);
        // Header is at absolute row 2; row 1 is outside the used range and
        // entirely empty.
        let header_row_1 = read_sheet(&offset, None, 1).unwrap();
        assert_eq!(
            header_row_1.0,
            vec![String::new(), String::new(), String::new()]
        );
        // Header = absolute row 2: B2/C2; data starts at absolute row 3;
        // row 4 and column A, outside the used range, are treated as empty.
        let (header, rows) = read_sheet(&offset, None, 2).unwrap();
        assert_eq!(header, vec![String::new(), "day".into(), "win_rate".into()]);
        assert_eq!(
            rows,
            vec![
                vec![String::new(), "1".into(), "0.5".into()],
                vec![String::new(), String::new(), String::new()],
                vec![String::new(), "2".into(), "0.985".into()],
            ]
        );

        // Error cell reports absolute coordinates: C4 → row 4, column C
        // (not the relative row 3, column B).
        let error = dir.join("offset_error.xlsx");
        patch_sheet1(&base, &error, OFFSET_ERROR_SHEET_XML);
        let err = read_sheet(&error, None, 2).unwrap_err();
        let message = err.to_string();
        assert!(matches!(err, XlsxReadError::Content(_)), "{message}");
        assert!(message.contains("第 4 行 C 列"), "{message}");
        assert!(!message.contains("#REF!"), "{message}");
        fs::remove_dir_all(&dir).ok();
    }

    /// Far-flung cell: the used range is only 1×1 but the expanded size is
    /// 20000 × 300 ≈ 6M — the budget must count the expansion including the
    /// start offset, or such a sheet bypasses the budget and blows up the
    /// expansion (2026-11-07 re-review).
    const FAR_CELL_SHEET_XML: &str = concat!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>",
        "<worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\">",
        "<sheetData>",
        "<row r=\"20000\"><c r=\"KX20000\"><v>1</v></c></row>",
        "</sheetData></worksheet>"
    );

    #[test]
    fn far_flung_cell_budget_covers_expansion_size() {
        let dir = temp_dir("far");
        fs::create_dir_all(&dir).unwrap();
        let base = dir.join("base.xlsx");
        write_book(&base, vec![table("anchor", &["a"], &[&["1"]])]);

        let far = dir.join("far.xlsx");
        patch_sheet1(&base, &far, FAR_CELL_SHEET_XML);
        let err = read_sheet(&far, None, 1).unwrap_err();
        let message = err.to_string();
        assert!(matches!(err, XlsxReadError::Content(_)), "{message}");
        assert!(message.contains("超出读取预算"), "{message}");
        fs::remove_dir_all(&dir).ok();
    }

    /// Original audit case: two extremely far-apart cells, A1 and
    /// XFD1048576. The pre-read guard must refuse before worksheet_range's
    /// densification — otherwise calamine's Range::from_sparse allocates
    /// ~1.7e10 cells, hundreds of GB, process OOM, and downstream guards
    /// never run (2026-11-09).
    const EXTREME_CELL_SHEET_XML: &str = concat!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>",
        "<worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\">",
        "<sheetData>",
        "<row r=\"1\"><c r=\"A1\" t=\"inlineStr\"><is><t>x</t></is></c></row>",
        "<row r=\"1048576\"><c r=\"XFD1048576\"><v>1</v></c></row>",
        "</sheetData></worksheet>"
    );

    #[test]
    fn extreme_far_apart_cells_rejected_before_dense_allocation() {
        let dir = temp_dir("extreme");
        fs::create_dir_all(&dir).unwrap();
        let base = dir.join("base.xlsx");
        write_book(&base, vec![table("anchor", &["a"], &[&["1"]])]);

        let extreme = dir.join("extreme.xlsx");
        patch_sheet1(&base, &extreme, EXTREME_CELL_SHEET_XML);
        // The pre-read guard refuses; worksheet_range's dense allocation is
        // never triggered.
        let err = read_sheet(&extreme, None, 1).unwrap_err();
        let message = err.to_string();
        assert!(matches!(err, XlsxReadError::Content(_)), "{message}");
        assert!(message.contains("超出读取预算"), "{message}");
        fs::remove_dir_all(&dir).ok();
    }
}
