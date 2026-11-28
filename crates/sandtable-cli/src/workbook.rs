//! XLSX workflow data package (todo "Excel / JMP / Origin file workflows";
//! doc ch. 09 data contract).
//!
//! Artifacts are the single data source: the same fields, the same order,
//! the same escaping go straight into a multi-sheet workbook; this module
//! does not recompute numbers, does not rename columns, does not pad empty
//! columns (field mapping reuse = reading the same artifacts). The CSV /
//! JSON channels are unconditionally available; the Parquet batch input
//! channel (feature `parquet`, doc ch. 09's `cohort.parquet`) is isomorphic
//! with the CSV channel — the same cell semantics (numeric inference / empty
//! string stays empty), only the carrier changes from RFC 4180 to the Arrow
//! contract.
//! The field dictionary comes from the kernel
//! [`kpi_dict`](sandtable_core::kpi_dict), sharing the contract of CSV column
//! names and sweep.json constraint names; the shell does not duplicate the
//! metric list.
//!
//! Hard rules:
//! - A missing artifact produces **no sheet and no empty sheet**; it is only
//!   recorded as an absent row in the manifest (missing ≠ empty sheet);
//! - One sheet per table, single header row, no merged cells, no trailing
//!   blank rows — Power Query and pivot tables read columns directly, with
//!   no multi-row-header inference;
//! - Numeric cells carry real numbers (not text-numbers), so pivoting /
//!   sorting / summing never triggers "number stored as text" warnings;
//!   XLSX cell precision is 15 significant digits — a format cap;
//! - Complementary to the parameter-table import/export (two CSV paths,
//!   doc ch. 09): the workbook is a **read-only data deliverable**, not a
//!   config entry point; no multi-sheet → config-tree mapping (that decision
//!   is unchanged by this command).

use std::fs;
use std::io::Write as _;
use std::path::Path;

use anyhow::{bail, Context};

use sandtable_core::experiment::Comparison;
use sandtable_core::kpi_dict::{self, MetricKind};

/// Archive timestamp fixed at 1980-01-01 00:00:00 (same discipline as the
/// .sandtable project package): packing the same input twice yields identical
/// bytes, workbooks can be reconciled against artifacts, and no wall clock
/// leaks in.
const FIXED_MTIME: (u16, u8, u8, u8, u8, u8) = (1980, 1, 1, 0, 0, 0);

/// One sheet: single header row + data rows. Column count follows the
/// header; rows never exceed it and never pad empty columns.
pub struct Sheet {
    name: String,
    header: Vec<String>,
    rows: Vec<Vec<Cell>>,
}

/// A cell: numbers carry real numeric values; an empty field is a blank
/// cell (distinct from empty-string text).
#[derive(Debug, Clone, PartialEq)]
enum Cell {
    Text(String),
    Number(f64),
    Blank,
}

impl Cell {
    /// Artifact field → cell: parseable as a finite float means numeric,
    /// otherwise text, empty string stays blank.
    fn from_field(field: &str) -> Self {
        if field.is_empty() {
            return Cell::Blank;
        }
        match field.parse::<f64>() {
            Ok(v) if v.is_finite() => Cell::Number(v),
            _ => Cell::Text(field.to_string()),
        }
    }

    /// Identity / version-like fields → text cell: no numeric inference
    /// (version "1" is a label, not a number; inferring it to numeric would
    /// make the manifest's version column mixed-type across rows).
    fn from_text(field: &str) -> Self {
        if field.is_empty() {
            Cell::Blank
        } else {
            Cell::Text(field.to_string())
        }
    }

    fn render(&self, cell_ref: &str, out: &mut String) {
        match self {
            Cell::Blank => {}
            Cell::Text(text) => {
                out.push_str("<c r=\"");
                out.push_str(cell_ref);
                out.push_str("\" t=\"inlineStr\"><is><t xml:space=\"preserve\">");
                out.push_str(&xml_escape(text));
                out.push_str("</t></is></c>");
            }
            Cell::Number(value) => {
                out.push_str("<c r=\"");
                out.push_str(cell_ref);
                out.push_str("\"><v>");
                out.push_str(&number_text(*value));
                out.push_str("</v></c>");
            }
        }
    }
}

/// Numeric text: Rust's Display is the shortest round-trip representation;
/// parsing returns the same f64 (same contract as the artifact CSV's
/// `to_string` — no numeric drift introduced between read-in and output).
fn number_text(value: f64) -> String {
    value.to_string()
}

fn xml_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            other => out.push(other),
        }
    }
    out
}

/// 0-based column index → Excel column letter (A, Z, AA). Writer and reader
/// (the xlsx module's error location) share one column-letter scheme so
/// error row/column addresses are directly usable in Excel.
pub fn col_letter(index: usize) -> String {
    let mut out = String::new();
    let mut n = index;
    loop {
        out.insert(0, (b'A' + (n % 26) as u8) as char);
        if n < 26 {
            break;
        }
        n = n / 26 - 1;
    }
    out
}

impl Sheet {
    fn new(name: &str, header: Vec<String>) -> Self {
        Sheet {
            name: name.to_string(),
            header,
            rows: Vec::new(),
        }
    }

    /// Build a sheet from a header + text rows: per-field numeric inference
    /// (same contract as `push_rows`). Used by the round-trip repack path
    /// (simulating a user editing observation columns in Excel) and tests;
    /// the artifact main assembly path still goes through `build`, not here.
    pub fn from_table(name: &str, header: Vec<String>, rows: Vec<Vec<String>>) -> Self {
        let mut sheet = Sheet::new(name, header);
        sheet.push_rows(rows);
        sheet
    }

    /// Text rows into the sheet: field by field into cells (numeric fields
    /// become real numbers).
    fn push_rows(&mut self, rows: Vec<Vec<String>>) {
        self.rows.extend(rows.into_iter().map(|r| {
            r.into_iter()
                .map(|field| Cell::from_field(&field))
                .collect()
        }));
    }

    /// All-text rows into the sheet: no numeric inference (inventory-style
    /// tables like the manifest carry label semantics in their version /
    /// count columns; mixing in numeric cells would make column types
    /// inconsistent within the column).
    fn push_text_rows(&mut self, rows: Vec<Vec<String>>) {
        self.rows.extend(
            rows.into_iter()
                .map(|r| r.into_iter().map(|field| Cell::from_text(&field)).collect()),
        );
    }

    fn row_count(&self) -> usize {
        self.rows.len()
    }

    fn col_count(&self) -> usize {
        self.header.len()
    }

    fn name(&self) -> &str {
        &self.name
    }

    /// Sheet XML: no extra nodes before the first sheetData; the single
    /// header row sits at r=1.
    fn xml(&self) -> String {
        let mut out = String::new();
        out.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n");
        out.push_str(
            "<worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\">",
        );
        out.push_str("<sheetData>");
        out.push_str("<row r=\"1\">");
        for (col, name) in self.header.iter().enumerate() {
            Cell::Text(name.clone()).render(&format!("{}1", col_letter(col)), &mut out);
        }
        out.push_str("</row>");
        for (row_index, row) in self.rows.iter().enumerate() {
            let row_num = row_index + 2;
            out.push_str("<row r=\"");
            out.push_str(&row_num.to_string());
            out.push_str("\">");
            for (col, cell) in row.iter().enumerate() {
                cell.render(&format!("{}{}", col_letter(col), row_num), &mut out);
            }
            out.push_str("</row>");
        }
        out.push_str("</sheetData></worksheet>");
        out
    }
}

/// Workbook: sheets in insertion order, the first being the manifest.
pub struct Workbook {
    sheets: Vec<Sheet>,
}

impl Workbook {
    /// Assemble a workbook from the given sheets (sheet order = worksheet
    /// order). `Workbook::write`'s empty-sheet guard and sheet-name
    /// sanitization apply here equally.
    pub fn from_sheets(sheets: Vec<Sheet>) -> Self {
        Workbook { sheets }
    }

    pub fn sheet_count(&self) -> usize {
        self.sheets.len()
    }

    /// Write the .xlsx (deflate archive; fixed timestamps, same input same
    /// bytes).
    pub fn write(&self, path: &Path) -> anyhow::Result<()> {
        if self.sheets.is_empty() {
            bail!("工作簿没有工作表");
        }
        // Add sheets one by one: compare against **already-added** names,
        // never against itself.
        let mut names: Vec<String> = Vec::with_capacity(self.sheets.len());
        for sheet in &self.sheets {
            let taken: Vec<&str> = names.iter().map(String::as_str).collect();
            names.push(sanitize_sheet_name(sheet.name(), &taken));
        }
        let (y, mo, d, h, mi, s) = FIXED_MTIME;
        let mtime = zip::DateTime::from_date_and_time(y, mo, d, h, mi, s)
            .map_err(|e| anyhow::anyhow!("固定时间戳非法: {e:?}"))?;
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated)
            .last_modified_time(mtime);

        let file =
            fs::File::create(path).with_context(|| format!("创建 {} 失败", path.display()))?;
        let mut zw = zip::ZipWriter::new(file);
        let mut entry = |name: &str, body: &str| -> anyhow::Result<()> {
            zw.start_file(name, opts)
                .with_context(|| format!("写入 {name} 失败"))?;
            zw.write_all(body.as_bytes())?;
            Ok(())
        };

        entry("[Content_Types].xml", &content_types_xml(names.len()))?;
        entry("_rels/.rels", ROOT_RELS)?;
        entry("xl/workbook.xml", &workbook_xml(&names))?;
        entry(
            "xl/_rels/workbook.xml.rels",
            &workbook_rels_xml(names.len()),
        )?;
        for (index, sheet) in self.sheets.iter().enumerate() {
            entry(
                &format!("xl/worksheets/sheet{}.xml", index + 1),
                &sheet.xml(),
            )?;
        }
        zw.finish().context("收尾工作簿失败")?;
        Ok(())
    }
}

/// Sheet-name sanitization: strip forbidden characters, truncate to 31
/// characters (not bytes), and suffix duplicates with a sequence number.
fn sanitize_sheet_name(raw: &str, taken: &[&str]) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| match c {
            '[' | ']' | ':' | '*' | '?' | '/' | '\\' => '_',
            other => other,
        })
        .collect();
    let name: String = cleaned.chars().take(31).collect();
    if !taken.contains(&name.as_str()) {
        return name;
    }
    let mut suffixed: String = name.chars().take(29).collect();
    suffixed.push_str(&format!("-{}", taken.len() + 1));
    suffixed
}

fn content_types_xml(sheet_count: usize) -> String {
    let mut out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n");
    out.push_str("<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">");
    out.push_str("<Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>");
    out.push_str("<Default Extension=\"xml\" ContentType=\"application/xml\"/>");
    out.push_str("<Override PartName=\"/xl/workbook.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml\"/>");
    for index in 1..=sheet_count {
        out.push_str(&format!(
            "<Override PartName=\"/xl/worksheets/sheet{index}.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml\"/>"
        ));
    }
    out.push_str("</Types>");
    out
}

fn workbook_xml(names: &[String]) -> String {
    let mut out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n");
    out.push_str("<workbook xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"><sheets>");
    for (index, name) in names.iter().enumerate() {
        out.push_str(&format!(
            "<sheet name=\"{}\" sheetId=\"{}\" r:id=\"rId{}\"/>",
            xml_escape(name),
            index + 1,
            index + 1
        ));
    }
    out.push_str("</sheets></workbook>");
    out
}

fn workbook_rels_xml(sheet_count: usize) -> String {
    let mut out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n");
    out.push_str(
        "<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">",
    );
    for index in 1..=sheet_count {
        out.push_str(&format!(
            "<Relationship Id=\"rId{index}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet\" Target=\"worksheets/sheet{index}.xml\"/>"
        ));
    }
    out.push_str("</Relationships>");
    out
}

const ROOT_RELS: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"xl/workbook.xml\"/></Relationships>";

/// Read an artifact CSV: first line is the header; quoted fields supported
/// (embedded commas / newlines / escaped double quotes), the same RFC 4180
/// contract as this CLI's `csv_field` writer.
fn read_csv(path: &Path) -> anyhow::Result<(Vec<String>, Vec<Vec<String>>)> {
    let text = fs::read_to_string(path).with_context(|| format!("读 {} 失败", path.display()))?;
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut field = String::new();
    let mut row: Vec<String> = Vec::new();
    let mut in_quotes = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if in_quotes {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                field.push(c);
            }
            continue;
        }
        match c {
            '"' => in_quotes = true,
            ',' => {
                row.push(std::mem::take(&mut field));
            }
            '\r' => {}
            '\n' => {
                row.push(std::mem::take(&mut field));
                if !(row.len() == 1 && row[0].is_empty()) {
                    rows.push(std::mem::take(&mut row));
                } else {
                    row.clear();
                }
            }
            other => field.push(other),
        }
    }
    if in_quotes {
        bail!("{} 的引号字段未闭合", path.display());
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    let Some(header) = rows.first() else {
        bail!("{} 是空文件(缺表头)", path.display());
    };
    Ok((header.clone(), rows.into_iter().skip(1).collect()))
}

/// The manifest sheet: the workbook's self-description (sheet list +
/// versions + absent-artifact records). `data` is every sheet in this
/// workbook except the manifest (already including metric_dictionary);
/// the manifest's own size is given by `self_rows`, so the listing has no
/// missing entries.
fn manifest_sheet(
    data: &[(&'static str, usize, usize)],
    self_rows: usize,
    absent: &[&'static str],
    model_version: &str,
    dict_version: &str,
) -> Sheet {
    let mut sheet = Sheet::new(
        "manifest",
        vec![
            "name".into(),
            "kind".into(),
            "source".into(),
            "rows".into(),
            "cols".into(),
            "note".into(),
        ],
    );
    let version_rows = [
        ("model_version", "version", "core", model_version),
        (
            "metric_dict_version",
            "version",
            "core::kpi_dict",
            dict_version,
        ),
    ];
    for (name, kind, source, version) in version_rows {
        sheet.push_text_rows(vec![vec![
            name.to_string(),
            kind.to_string(),
            source.to_string(),
            version.to_string(),
            String::new(),
            String::new(),
        ]]);
    }
    for (name, rows, cols) in [("manifest", self_rows, 6)]
        .into_iter()
        .chain(data.iter().map(|(n, r, c)| (*n, *r, *c)))
    {
        sheet.push_text_rows(vec![vec![
            name.to_string(),
            "sheet".into(),
            source_of(name).to_string(),
            rows.to_string(),
            cols.to_string(),
            String::new(),
        ]]);
    }
    for artifact in absent {
        sheet.push_text_rows(vec![vec![
            (*artifact).to_string(),
            "absent".into(),
            String::new(),
            String::new(),
            String::new(),
            "产物缺失,未生成工作表(不补空表)".into(),
        ]]);
    }
    sheet
}

/// Read `cohort.parquet` (feature `parquet`'s Arrow batches; doc ch. 09)
/// into a sheet: fields / column order / numeric semantics are isomorphic
/// with the CSV channel (null → blank cell, numbers via Display → real
/// numbers through `from_field`, text verbatim, other types explicitly
/// error). An empty batch (schema only) still produces a sheet (header,
/// zero data rows) — no fabricated rows.
#[cfg(feature = "parquet")]
fn read_parquet_csv(path: &Path) -> anyhow::Result<(Vec<String>, Vec<Vec<String>>)> {
    use anyhow::Context as _;
    use arrow::array::{
        Array as _, BooleanArray, Float32Array, Float64Array, Int16Array, Int32Array, Int64Array,
        Int8Array, LargeStringArray, StringArray, StringViewArray, UInt16Array, UInt32Array,
        UInt64Array, UInt8Array,
    };
    use arrow::datatypes::DataType;
    use parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;

    let file = fs::File::open(path).with_context(|| format!("打开 {} 失败", path.display()))?;
    let builder = ParquetRecordBatchReaderBuilder::try_new(file)
        .with_context(|| format!("打开 {} 失败", path.display()))?;
    let header: Vec<String> = builder
        .schema()
        .fields()
        .iter()
        .map(|field| field.name().clone())
        .collect();

    if builder.metadata().num_row_groups() == 0 {
        return Ok((header, Vec::new()));
    }

    let reader = builder
        .with_batch_size(1024)
        .build()
        .with_context(|| format!("读取 {} 失败", path.display()))?;
    let mut rows: Vec<Vec<String>> = Vec::new();
    for batch in reader {
        let batch = batch.with_context(|| format!("读取 {} 失败", path.display()))?;
        for row_index in 0..batch.num_rows() {
            let mut row = Vec::with_capacity(batch.num_columns());
            for column in batch.columns() {
                if column.is_null(row_index) {
                    row.push(String::new());
                    continue;
                }
                macro_rules! push_value {
                    ($ty:ty) => {{
                        let array = column.as_any().downcast_ref::<$ty>().unwrap();
                        row.push(array.value(row_index).to_string());
                    }};
                }
                match column.data_type() {
                    DataType::Boolean => push_value!(BooleanArray),
                    DataType::Int8 => push_value!(Int8Array),
                    DataType::Int16 => push_value!(Int16Array),
                    DataType::Int32 => push_value!(Int32Array),
                    DataType::Int64 => push_value!(Int64Array),
                    DataType::UInt8 => push_value!(UInt8Array),
                    DataType::UInt16 => push_value!(UInt16Array),
                    DataType::UInt32 => push_value!(UInt32Array),
                    DataType::UInt64 => push_value!(UInt64Array),
                    DataType::Float32 => push_value!(Float32Array),
                    DataType::Float64 => push_value!(Float64Array),
                    DataType::Utf8 => push_value!(StringArray),
                    DataType::LargeUtf8 => push_value!(LargeStringArray),
                    DataType::Utf8View => push_value!(StringViewArray),
                    other => bail!(
                        "{} 含暂不支持的 Arrow 类型 {other:?}(cohort.parquet 输入通道)",
                        path.display()
                    ),
                }
            }
            rows.push(row);
        }
    }
    Ok((header, rows))
}

/// Sheet name → data source (artifact file or kernel source); total
/// function, no fallback guessing.
fn source_of(sheet_name: &str) -> &'static str {
    match sheet_name {
        "manifest" => "this workbook",
        "metric_dictionary" => "core::kpi_dict",
        "parameters" => "params.csv",
        "candidates" => "candidates.csv",
        "summary" => "summary.csv",
        "comparison" => "comparison.json",
        "daily" => "days.csv",
        "cohort" => "cohort.parquet",
        _ => "unknown",
    }
}

/// Field dictionary sheet: kernel metric contracts (same terms as CSV
/// column names and sweep.json constraint names).
fn metric_dictionary_sheet(dict_version: &str) -> Sheet {
    let mut sheet = Sheet::new(
        "metric_dictionary",
        vec![
            "id".into(),
            "kind".into(),
            "decimals".into(),
            "optional".into(),
            "days_required".into(),
            "requires_gacha".into(),
            "requires_loot".into(),
            "dict_version".into(),
        ],
    );
    for definition in kpi_dict::metric_definitions() {
        let kind = match definition.kind {
            MetricKind::Ratio => "ratio",
            MetricKind::Value => "value",
        };
        sheet.push_rows(vec![vec![
            definition.id.to_string(),
            kind.to_string(),
            definition.decimals.to_string(),
            definition.optional.to_string(),
            definition.days_required.to_string(),
            definition.requires_gacha.to_string(),
            definition.requires_loot.to_string(),
            dict_version.to_string(),
        ]]);
    }
    sheet
}

/// Comparison sheet: one row per metric for the A/B comparison; field
/// names and meanings match comparison.json.
fn comparison_sheet(comparison: &Comparison) -> Sheet {
    let mut sheet = Sheet::new(
        "comparison",
        vec![
            "metric".into(),
            "arm_a_mean".into(),
            "arm_a_ci95_lo".into(),
            "arm_a_ci95_hi".into(),
            "arm_a_n".into(),
            "arm_b_mean".into(),
            "arm_b_ci95_lo".into(),
            "arm_b_ci95_hi".into(),
            "arm_b_n".into(),
            "diff_mean".into(),
            "diff_ci95_lo".into(),
            "diff_ci95_hi".into(),
            "effect_size_d".into(),
            "verdict".into(),
        ],
    );
    let verdict = match serde_json::to_value(comparison.verdict) {
        Ok(serde_json::Value::String(text)) => text,
        _ => comparison.verdict.as_str().to_string(),
    };
    sheet.push_rows(vec![vec![
        comparison.metric.clone(),
        number_text(comparison.arm_a.mean),
        number_text(comparison.arm_a.ci95_lo),
        number_text(comparison.arm_a.ci95_hi),
        comparison.arm_a.n.to_string(),
        number_text(comparison.arm_b.mean),
        number_text(comparison.arm_b.ci95_lo),
        number_text(comparison.arm_b.ci95_hi),
        comparison.arm_b.n.to_string(),
        number_text(comparison.diff_mean),
        number_text(comparison.diff_ci95_lo),
        number_text(comparison.diff_ci95_hi),
        number_text(comparison.effect_size_d),
        verdict,
    ]]);
    sheet
}

/// Assembly result: workbook + per-sheet sizes + absent-artifact list (for
/// the CLI receipt).
pub struct Package {
    pub workbook: Workbook,
    pub present: Vec<(&'static str, usize, usize)>,
    pub absent: Vec<&'static str>,
}

#[cfg(feature = "parquet")]
const KNOWN_ARTIFACTS: &str =
    "params.csv / candidates.csv / summary.csv / comparison.json / days.csv / cohort.parquet";
#[cfg(not(feature = "parquet"))]
const KNOWN_ARTIFACTS: &str =
    "params.csv / candidates.csv / summary.csv / comparison.json / days.csv";

/// Assemble the workflow data package: read the artifacts present under
/// dir, record absences in the manifest, never emit empty sheets.
pub fn build(dir: &Path) -> anyhow::Result<Package> {
    if !dir.is_dir() {
        bail!(
            "{} 不是目录(应指向 simulate/sweep/compare 的 --out 产物目录)",
            dir.display()
        );
    }
    let mut data_present: Vec<(&'static str, usize, usize)> = Vec::new();
    let mut absent: Vec<&'static str> = Vec::new();
    let mut sheets: Vec<Sheet> = Vec::new();

    push_csv(
        dir,
        "parameters",
        "params.csv",
        &mut sheets,
        &mut data_present,
        &mut absent,
    )?;
    push_csv(
        dir,
        "candidates",
        "candidates.csv",
        &mut sheets,
        &mut data_present,
        &mut absent,
    )?;
    push_csv(
        dir,
        "summary",
        "summary.csv",
        &mut sheets,
        &mut data_present,
        &mut absent,
    )?;

    let comparison_path = dir.join("comparison.json");
    if comparison_path.exists() {
        let text = fs::read_to_string(&comparison_path).context("读 comparison.json 失败")?;
        #[derive(serde::Deserialize)]
        struct Artifact {
            comparison: Comparison,
        }
        let artifact: Artifact = serde_json::from_str(&text)
            .with_context(|| format!("解析 {} 失败", comparison_path.display()))?;
        let sheet = comparison_sheet(&artifact.comparison);
        let row_count = sheet.row_count();
        let col_count = sheet.col_count();
        sheets.push(sheet);
        data_present.push(("comparison", row_count, col_count));
    } else {
        absent.push("comparison.json");
    }

    push_csv(
        dir,
        "daily",
        "days.csv",
        &mut sheets,
        &mut data_present,
        &mut absent,
    )?;
    #[cfg(feature = "parquet")]
    push_parquet(
        dir,
        "cohort",
        "cohort.parquet",
        &mut sheets,
        &mut data_present,
        &mut absent,
    )?;

    if data_present.is_empty() {
        bail!(
            "{} 里没有任何已知产物(期待 {KNOWN_ARTIFACTS} 之一,文档 09 章)",
            dir.display()
        );
    }

    let dict_version = kpi_dict::METRIC_DICT_VERSION;
    let dict_rows = kpi_dict::metric_definitions().len();
    // Fix the full sheet listing first (including metric_dictionary and the
    // manifest itself), then generate the manifest from it — otherwise the
    // manifest under-reports itself and the dictionary sheet.
    data_present.push(("metric_dictionary", dict_rows, 8));
    let self_rows = manifest_row_count(&data_present, &absent);
    let mut present: Vec<(&'static str, usize, usize)> = vec![("manifest", self_rows, 6)];
    present.extend(data_present.iter().copied());
    let mut wb_sheets = sheets;
    wb_sheets.insert(
        0,
        manifest_sheet(
            &data_present,
            self_rows,
            &absent,
            sandtable_core::MODEL_VERSION,
            dict_version,
        ),
    );
    wb_sheets.push(metric_dictionary_sheet(dict_version));
    Ok(Package {
        workbook: Workbook { sheets: wb_sheets },
        present,
        absent,
    })
}

/// Manifest row count: two version rows + the full sheet listing (including
/// the manifest itself) + absent.
fn manifest_row_count(data: &[(&'static str, usize, usize)], absent: &[&'static str]) -> usize {
    2 + 1 + data.len() + absent.len()
}

/// Read one artifact CSV into a sheet: absence is recorded in absent
/// (missing ≠ empty sheet — no empty sheet is generated).
fn push_csv(
    dir: &Path,
    sheet_name: &'static str,
    artifact: &'static str,
    sheets: &mut Vec<Sheet>,
    data_present: &mut Vec<(&'static str, usize, usize)>,
    absent: &mut Vec<&'static str>,
) -> anyhow::Result<()> {
    let path = dir.join(artifact);
    if !path.exists() {
        absent.push(artifact);
        return Ok(());
    }
    match read_csv(&path) {
        Ok((header, rows)) => {
            let mut sheet = Sheet::new(sheet_name, header);
            let row_count = rows.len();
            let col_count = sheet.col_count();
            sheet.push_rows(rows);
            sheets.push(sheet);
            data_present.push((sheet_name, row_count, col_count));
            Ok(())
        }
        Err(e) => bail!("读 {} 失败: {e:#}", artifact),
    }
}

#[cfg(feature = "parquet")]
/// Read one artifact Parquet into a sheet (edge ①: cohort.parquet's Arrow
/// batch channel): absence is recorded in absent, no empty sheet generated;
/// presence converts cells by the Arrow contract.
fn push_parquet(
    dir: &Path,
    sheet_name: &'static str,
    artifact: &'static str,
    sheets: &mut Vec<Sheet>,
    data_present: &mut Vec<(&'static str, usize, usize)>,
    absent: &mut Vec<&'static str>,
) -> anyhow::Result<()> {
    let path = dir.join(artifact);
    if !path.exists() {
        absent.push(artifact);
        return Ok(());
    }
    match read_parquet_csv(&path) {
        Ok((header, rows)) => {
            let mut sheet = Sheet::new(sheet_name, header);
            let row_count = rows.len();
            let col_count = sheet.col_count();
            sheet.push_rows(rows);
            sheets.push(sheet);
            data_present.push((sheet_name, row_count, col_count));
            Ok(())
        }
        Err(e) => bail!("读 {} 失败: {e:#}", artifact),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn column_letters() {
        assert_eq!(col_letter(0), "A");
        assert_eq!(col_letter(25), "Z");
        assert_eq!(col_letter(26), "AA");
        assert_eq!(col_letter(27), "AB");
        assert_eq!(col_letter(51), "AZ");
        assert_eq!(col_letter(52), "BA");
    }

    #[test]
    fn xml_escaping_and_cells() {
        assert_eq!(
            xml_escape("a<b>&\"c\"'"),
            "a&lt;b&gt;&amp;&quot;c&quot;&apos;"
        );
        assert_eq!(Cell::from_field(""), Cell::Blank);
        assert_eq!(Cell::from_field("10"), Cell::Number(10.0));
        assert_eq!(Cell::from_field("0.125"), Cell::Number(0.125));
        assert_eq!(
            Cell::from_field("model.warrior.attack"),
            Cell::Text("model.warrior.attack".into())
        );
        assert_eq!(Cell::from_field("inf"), Cell::Text("inf".into()));
        // Versions are labels: no numeric inference, so the manifest version
        // column stays type-consistent
        assert_eq!(Cell::from_text("1"), Cell::Text("1".into()));
        assert_eq!(Cell::from_text("0.1.0"), Cell::Text("0.1.0".into()));
        assert_eq!(Cell::from_text(""), Cell::Blank);
        let mut out = String::new();
        Cell::Text("说<话>".into()).render("A1", &mut out);
        assert_eq!(
            out,
            "<c r=\"A1\" t=\"inlineStr\"><is><t xml:space=\"preserve\">说&lt;话&gt;</t></is></c>"
        );
        let mut out = String::new();
        Cell::Number(0.125).render("B2", &mut out);
        assert_eq!(out, "<c r=\"B2\"><v>0.125</v></c>");
    }

    #[test]
    fn csv_reader_matches_writer_escaping() {
        let dir = std::env::temp_dir().join("st-workbook-csv-test");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("in.csv");
        fs::write(&path, "a,\"b,1\"\n1,\"x\"\"y\"\nlast,\n").unwrap();
        let (header, rows) = read_csv(&path).unwrap();
        assert_eq!(header, vec!["a", "b,1"]);
        assert_eq!(rows, vec![vec!["1", "x\"y"], vec!["last", ""]]);
    }

    #[test]
    fn sheet_name_sanitized_and_deduped() {
        assert_eq!(sanitize_sheet_name("daily", &[]), "daily");
        assert_eq!(sanitize_sheet_name("da/ily:*?", &["daily"]), "da_ily___");
        assert_eq!(
            sanitize_sheet_name("daily", &["daily", "da_ily___"]),
            "daily-3"
        );
        let long = "很长的表名".repeat(10);
        assert_eq!(sanitize_sheet_name(&long, &[]).chars().count(), 31);
    }

    #[cfg(feature = "parquet")]
    #[test]
    fn parquet_reader_matches_cohort_batch() {
        use parquet::arrow::ArrowWriter;

        let cfg = sandtable_core::config::SimConfig {
            players: 20,
            days: 4,
            ..sandtable_core::config::SimConfig::default()
        };
        let metrics = sandtable_core::sim::run(&cfg, 0);
        let batch = sandtable_core::export::arrow::cohort_batch(&metrics).unwrap();

        let dir = std::env::temp_dir().join(format!(
            "st-workbook-parquet-reader-{}-{}",
            std::process::id(),
            std::thread::current().name().unwrap_or("test")
        ));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("cohort.parquet");
        let file = fs::File::create(&path).unwrap();
        let mut writer = ArrowWriter::try_new(file, batch.schema(), None).unwrap();
        writer.write(&batch).unwrap();
        writer.close().unwrap();

        let (header, rows) = read_parquet_csv(&path).unwrap();
        assert_eq!(
            header,
            vec![
                "cohort",
                "count",
                "churned",
                "mean_power",
                "mean_gold",
                "mean_level"
            ]
        );
        assert_eq!(rows.len(), metrics.cohort_stats.len());
        for (row, stat) in rows.iter().zip(&metrics.cohort_stats) {
            assert_eq!(row[0], stat.cohort);
            assert_eq!(row[1], stat.count.to_string());
            assert_eq!(row[2], stat.churned.to_string());
            assert_eq!(row[3], stat.mean_power.to_string());
            assert_eq!(row[4], stat.mean_gold.to_string());
            assert_eq!(row[5], stat.mean_level.to_string());
        }
        fs::remove_dir_all(&dir).ok();
    }
}
