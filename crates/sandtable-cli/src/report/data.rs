//! Report data surface: artifact discovery / classified loading (Sources) /
//! candidate stats and days.csv column extraction. Read-only parsing, no
//! rendering (rendering lives in html, charts in svg).

use std::path::Path;

use anyhow::Context;
use serde_json::Value;

/// Recognizable artifact file names (directory discovery order).
pub(crate) const KNOWN: [&str; 5] = [
    "report.json",
    "comparison.json",
    "sweep.json",
    "rec.json",
    "days.csv",
];

/// Discovered sources. JSON is classified by content; file names are only
/// hints.
#[derive(Default)]

pub(crate) struct Sources {
    pub(crate) reports: Vec<Value>,
    pub(crate) comparisons: Vec<Value>,
    pub(crate) sweeps: Vec<Value>,
    pub(crate) recs: Vec<Value>,
    pub(crate) days: Vec<String>,
    /// The actually-read list shown at the top of the page
    pub(crate) found: Vec<String>,
}

impl Sources {
    pub(crate) fn push_json(&mut self, name: &str, v: Value) {
        // Classification looks at content, not file names (report.json and
        // sweep.json both have results)
        let kind = if v.get("comparison").is_some() {
            1
        } else if v.get("recommendation").is_some() || v.get("elasticities").is_some() {
            2
        } else if v.get("spec").is_some() && v.get("results").is_some() {
            3
        } else if v.get("results").is_some() {
            0
        } else {
            return;
        };
        self.found.push(name.to_string());
        match kind {
            1 => self.comparisons.push(v),
            2 => self.recs.push(v),
            3 => self.sweeps.push(v),
            _ => self.reports.push(v),
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.found.is_empty()
    }
}

pub(crate) fn load(src: &mut Sources, path: &Path) -> anyhow::Result<()> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string());
    let text =
        std::fs::read_to_string(path).with_context(|| format!("读取 {} 失败", path.display()))?;
    if name.ends_with(".json") || text.trim_start().starts_with('{') {
        let v: Value =
            serde_json::from_str(&text).with_context(|| format!("{} 解析失败", path.display()))?;
        src.push_json(&name, v);
    } else if name.ends_with(".csv") {
        // Currently only the daily time-series chart is produced (the
        // convention days.csv); other CSVs are not report sources
        if name == "days.csv" {
            src.found.push(name);
            src.days.push(text);
        }
    }
    Ok(())
}

// ---------------------------------------------------------------- HTML skeleton

/// One metric's stats: name → (mean, ci95_lo, ci95_hi).
pub(crate) type Stat = (String, (f64, f64, f64));

/// One candidate's metric stats (name → mean / CI).
pub(crate) fn stat_map(r: &Value) -> Vec<Stat> {
    r.get("metric_stats")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|e| {
                    let name = e.get(0)?.as_str()?.to_string();
                    let s = e.get(1)?;
                    Some((
                        name,
                        (
                            s.get("mean")?.as_f64()?,
                            s.get("ci95_lo")?.as_f64()?,
                            s.get("ci95_hi")?.as_f64()?,
                        ),
                    ))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Parse days.csv into (header, numeric rows); rows with ragged lengths or
/// parse failures are dropped.
pub(crate) fn days_frame(csv: &str) -> Option<(Vec<&str>, Vec<Vec<f64>>)> {
    let mut lines = csv.lines();
    let header = lines.next()?;
    let cols: Vec<&str> = header.split(',').collect();
    if cols.len() < 2 {
        return None;
    }
    let rows: Vec<Vec<f64>> = lines
        .filter_map(|l| {
            let cells: Vec<&str> = l.split(',').collect();
            (cells.len() == cols.len())
                .then(|| cells.iter().map(|c| c.trim().parse::<f64>().ok()).collect())
                .flatten()
        })
        .collect();
    (!rows.is_empty()).then_some((cols, rows))
}

/// Take a numeric column by name.
pub(crate) fn days_col(cols: &[&str], rows: &[Vec<f64>], name: &str) -> Option<Vec<f64>> {
    let i = cols.iter().position(|c| *c == name)?;
    Some(rows.iter().map(|r| r[i]).collect())
}
