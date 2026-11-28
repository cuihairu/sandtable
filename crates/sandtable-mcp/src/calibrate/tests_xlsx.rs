//! XLSX data-source tests: field-for-field equivalence with the CSV fixture,
//! mapping boundaries, and the export → edit → read-back roundtrip.
//!
//! Equivalence terms: the same observation data enters
//! `sandtable_calibrate` as both .csv and .xlsx, and the output JSON is
//! field-for-field identical (equal as serde_json serialized strings) — xlsx
//! is only a carrier, with zero change to aggregation / residual / verdict
//! semantics. Existing CSV behavior does not regress (covered by tests.rs).

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use sandtable_cli::workbook::{Sheet, Workbook};
use sandtable_cli::xlsx;

use super::tests::XLSX_SCENARIO;
use super::*;

fn temp_dir(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    std::env::temp_dir().join(format!(
        "st-mcp-cal-xlsx-{tag}-{}-{nanos}",
        std::process::id()
    ))
}

fn input(dir: &Path, mapping: &str) -> CalibrationInput {
    CalibrationInput {
        yaml: XLSX_SCENARIO.to_string(),
        data_dir: dir.to_string_lossy().to_string(),
        mapping: mapping.to_string(),
        replicates: 2,
    }
}

/// Single-sheet workbook fixture: same rows and columns as the CSV; numeric
/// inference is left to the write side's from_table.
fn write_sheet(path: &Path, name: &str, header: &[&str], rows: &[&[&str]]) {
    let sheet = Sheet::from_table(
        name,
        header.iter().map(|s| s.to_string()).collect(),
        rows.iter()
            .map(|r| r.iter().map(|s| s.to_string()).collect())
            .collect(),
    );
    Workbook::from_sheets(vec![sheet]).write(path).unwrap();
}

const CSV_BYTES: &str = "date,cohort_day,retained,active\nA,3,98,100\nB,4,90,100\n";
const XLSX_HEADER: &[&str] = &["date", "cohort_day", "retained", "active"];
const XLSX_ROWS: &[&[&str]] = &[&["A", "3", "98", "100"], &["B", "4", "90", "100"]];

fn mapping(file: &str, sheet: Option<&str>) -> String {
    let sheet_line = match sheet {
        Some(name) => format!("    sheet: {name}\n"),
        None => String::new(),
    };
    format!(
        "anchors:\n  retention_d3: {{observed: 0.985}}\nseries:\n  win_rate:\n    file: {file}\n{sheet_line}    day_column: cohort_day\n    value_column: retained\n    denominator_column: active\n    aggregation: ratio\n"
    )
}

#[test]
fn xlsx_source_matches_csv_field_for_field() {
    let dir = temp_dir("equivalence");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("daily.csv"), CSV_BYTES).unwrap();
    write_sheet(&dir.join("daily.xlsx"), "daily", XLSX_HEADER, XLSX_ROWS);

    let from_csv = calibrate_native(&input(&dir, &mapping("daily.csv", None))).unwrap();
    let from_xlsx = calibrate_native(&input(&dir, &mapping("daily.xlsx", Some("daily")))).unwrap();
    assert_eq!(
        serde_json::to_string(&from_csv).unwrap(),
        serde_json::to_string(&from_xlsx).unwrap(),
    );
    // Both entries must actually produce series anchors (not identical
    // empty outputs that live and die together).
    assert_eq!(from_xlsx["summary"]["series_anchors"], 2);
    fs::remove_dir_all(&dir).ok();
}

#[test]
fn xlsx_sheet_defaults_to_first_and_missing_sheet_is_content_error() {
    let dir = temp_dir("sheet");
    fs::create_dir_all(&dir).unwrap();
    // Two-sheet workbook: no sheet field → the first sheet (alpha) is used,
    // neither an error nor a guess.
    let alpha = Sheet::from_table(
        "alpha",
        vec!["cohort_day".into(), "retained".into(), "active".into()],
        vec![vec!["3".into(), "98".into(), "100".into()]],
    );
    let beta = Sheet::from_table("beta", vec!["x".into()], vec![vec!["1".into()]]);
    Workbook::from_sheets(vec![alpha, beta])
        .write(&dir.join("book.xlsx"))
        .unwrap();
    let default_sheet = "series:\n  win_rate:\n    file: book.xlsx\n    day_column: cohort_day\n    value_column: retained\n    denominator_column: active\n    aggregation: ratio\n";
    let output = calibrate_native(&input(&dir, default_sheet)).unwrap();
    let row = output["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["anchor"] == "win_rate" && row["day"] == 3)
        .unwrap();
    assert_eq!(row["observed"], 0.98, "{row}");

    let missing = "series:\n  win_rate:\n    file: book.xlsx\n    sheet: gamma\n    day_column: cohort_day\n    value_column: retained\n    denominator_column: active\n    aggregation: ratio\n";
    let err = calibrate_native(&input(&dir, missing)).unwrap_err();
    assert!(err.contains("没有工作表「gamma」"), "{err}");
    assert!(err.contains("alpha、beta"), "{err}");
    fs::remove_dir_all(&dir).ok();
}

#[test]
fn xlsx_mapping_boundaries_stay_inside_data_dir_and_known_carriers() {
    let dir = temp_dir("boundary");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("ok.csv"), "cohort_day,v\n3,1\n").unwrap();
    write_sheet(
        &dir.join("ok.xlsx"),
        "daily",
        &["cohort_day", "v"],
        &[&["3", "1"]],
    );

    // CSV + sheet: CSV has no worksheet concept, refused at structure-check
    // time.
    let csv_sheet = "series:\n  win_rate:\n    file: ok.csv\n    sheet: daily\n    day_column: cohort_day\n    value_column: v\n    aggregation: sum\n";
    let err = calibrate_native(&input(&dir, csv_sheet)).unwrap_err();
    assert!(err.contains("只有 .xlsx 数据源才能指定 sheet"), "{err}");

    // Empty sheet name follows the same discipline as other column names.
    let empty_sheet = "series:\n  win_rate:\n    file: ok.xlsx\n    sheet: \"\"\n    day_column: cohort_day\n    value_column: v\n    aggregation: sum\n";
    let err = calibrate_native(&input(&dir, empty_sheet)).unwrap_err();
    assert!(err.contains("sheet 不可为空字符串"), "{err}");

    // Other carriers refused explicitly, no extension-name guessing.
    let json_file = "series:\n  win_rate:\n    file: ok.json\n    day_column: cohort_day\n    value_column: v\n    aggregation: sum\n";
    let err = calibrate_native(&input(&dir, json_file)).unwrap_err();
    assert!(err.contains("仅支持 .csv / .xlsx"), "{err}");

    // Traversal and drive prefixes: the XLSX entry shares the same path
    // boundary as CSV.
    let escape = "series:\n  win_rate:\n    file: ../ok.xlsx\n    day_column: cohort_day\n    value_column: v\n    aggregation: sum\n";
    let err = calibrate_native(&input(&dir, escape)).unwrap_err();
    assert!(err.contains("路径必须留在数据目录内"), "{err}");

    // Junk xlsx (not a zip): classified as "file unreadable", without
    // expanding internal errors.
    fs::write(dir.join("junk.xlsx"), b"not a zip").unwrap();
    let junk = "series:\n  win_rate:\n    file: junk.xlsx\n    day_column: cohort_day\n    value_column: v\n    aggregation: sum\n";
    let err = calibrate_native(&input(&dir, junk)).unwrap_err();
    assert!(err.contains("mapping 文件不可读"), "{err}");
    fs::remove_dir_all(&dir).ok();
}

/// Roundtrip loop (calibration-design "Excel data source"): sandtable
/// workbook export → the user edits daily's win_rate observation column in
/// Excel (system columns like day untouched) → read back and calibrate; the
/// residuals reflect the edited observations row by row.
#[test]
fn workbook_export_edit_recalibrate_roundtrip() {
    let dir = temp_dir("roundtrip");
    fs::create_dir_all(&dir).unwrap();

    // ① Export: artifact directory (days.csv) → sandbox.xlsx (manifest +
    //    daily + metric_dictionary), the same assembly path as
    //    `sandtable workbook`.
    fs::write(
        dir.join("days.csv"),
        "day,win_rate,income_per_active\n1,0.50,121\n2,0.51,122\n3,0.52,123\n4,0.53,124\n5,0.54,125\n6,0.55,126\n7,0.56,127\n",
    )
    .unwrap();
    let package = sandtable_cli::workbook::build(&dir).unwrap();
    let xlsx_path = dir.join("sandbox.xlsx");
    package.workbook.write(&xlsx_path).unwrap();

    // ② Edit: read back all three sheets, swap daily's win_rate column for
    // real observations (7 days), the rest untouched.
    let (manifest_header, manifest_rows) =
        xlsx::read_sheet(&xlsx_path, Some("manifest"), 1).unwrap();
    assert_eq!(manifest_header[0], "name");
    let (dict_header, dict_rows) =
        xlsx::read_sheet(&xlsx_path, Some("metric_dictionary"), 1).unwrap();
    assert_eq!(dict_header[0], "id");
    assert!(!dict_rows.is_empty());
    let (daily_header, mut daily_rows) = xlsx::read_sheet(&xlsx_path, Some("daily"), 1).unwrap();
    assert_eq!(daily_header, vec!["day", "win_rate", "income_per_active"]);
    let win_rate_col = daily_header.iter().position(|h| h == "win_rate").unwrap();
    let observed: [&str; 7] = ["0.42", "0.44", "0.40", "0.45", "0.43", "0.46", "0.41"];
    for (row, value) in daily_rows.iter_mut().zip(observed) {
        row[win_rate_col] = value.to_string();
    }
    let edited = Workbook::from_sheets(vec![
        Sheet::from_table("manifest", manifest_header, manifest_rows),
        Sheet::from_table("daily", daily_header, daily_rows),
        Sheet::from_table("metric_dictionary", dict_header, dict_rows),
    ]);
    let edited_path = dir.join("edited.xlsx");
    edited.write(&edited_path).unwrap();

    // ③ Read back and calibrate: observations equal the edited values day
    // by day (the sim side really runs as usual).
    let mapping = "series:\n  win_rate:\n    file: edited.xlsx\n    sheet: daily\n    day_column: day\n    value_column: win_rate\n    aggregation: sum\n";
    let output = calibrate_native(&input(&dir, mapping)).unwrap();
    let rows = output["rows"].as_array().unwrap();
    assert_eq!(output["summary"]["series_anchors"], 7);
    for (day, value) in observed.iter().enumerate() {
        let row = rows
            .iter()
            .find(|row| row["anchor"] == "win_rate" && row["day"] == (day as u64 + 1))
            .unwrap_or_else(|| panic!("缺 day {} 锚点行", day + 1));
        assert_eq!(
            row["observed"],
            serde_json::to_value(value.parse::<f64>().unwrap()).unwrap(),
            "{row}"
        );
    }
    fs::remove_dir_all(&dir).ok();
}
