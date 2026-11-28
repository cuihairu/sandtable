//! HTML report (Phase 5, doc ch. 9/10): read persisted artifacts → a single
//! self-contained HTML file.
//!
//! Discipline:
//! - Reads files only, never re-simulates (the same rule as `query`:
//!   artifacts → report, outside the simulation path);
//! - Render whatever is found, skip missing sections, list the sources
//!   actually read at the top of the page;
//! - Output is inline CSS + hand-written inline SVG: no CDN, no JS, opens
//!   offline with a double click;
//! - Errors if not a single source file is found (the caller exits with
//!   code 2).

use std::path::PathBuf;

use anyhow::bail;

mod data;
mod html;
mod svg;

pub(crate) use data::*;
pub(crate) use html::*;

/// Render the report. Inputs are directories (convention files discovered)
/// or artifact files given directly.
pub fn render(inputs: &[PathBuf]) -> anyhow::Result<String> {
    let mut src = Sources::default();
    for input in inputs {
        if input.is_dir() {
            for name in KNOWN {
                let p = input.join(name);
                if p.is_file() {
                    load(&mut src, &p)?;
                }
            }
        } else if input.is_file() {
            load(&mut src, input)?;
        } else {
            bail!("{} 不存在", input.display());
        }
    }
    if src.is_empty() {
        bail!("给定路径中没有报告源(可识别:{})", KNOWN.join(" / "));
    }
    Ok(page(&src))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// I-026 · consistency of the HTML cohort profile with report.json: when
    /// some replicate lacks a cohort (index misalignment / empty cohorts
    /// omitted), the mean's divisor must match the actually matched entry
    /// count — the old code divided by results.len(), so absence diluted the
    /// mean by half; mean aggregation goes through the kernel's summarize,
    /// and churn rate uses the merged contract (churned total / count
    /// total).
    #[test]
    fn population_means_divide_by_matched_entries() {
        let report = json!({
            "results": [
                {
                    "config_hash": "aaaaaaaa1111",
                    "cohort_stats": [
                        {"cohort": "casual", "count": 80, "churned": 8,
                         "mean_level": 2.0, "mean_power": 100.0, "mean_gold": 10.0},
                        {"cohort": "core", "count": 20, "churned": 2,
                         "mean_level": 5.0, "mean_power": 200.0, "mean_gold": 40.0}
                    ]
                },
                {
                    "config_hash": "aaaaaaaa1111",
                    "cohort_stats": [
                        {"cohort": "casual", "count": 80, "churned": 16,
                         "mean_level": 4.0, "mean_power": 140.0, "mean_gold": 30.0}
                    ]
                }
            ]
        });
        let mut src = Sources::default();
        src.push_json("report.json", report);
        let mut body = String::new();
        section_population(&mut body, &src);
        // casual: both replicates present, mean = (2+4)/2 etc.; churn merged
        // 24/160 = 15%
        assert!(body.contains(
            "<tr><td>casual</td><td>80</td><td>15.00%</td><td>3.0000</td><td>120.00</td><td>20.0000</td></tr>"
        ));
        // core: present in only 1 replicate, the mean must not be diluted by
        // n=2 (the old code gave 2.5000/100.00/20.0000)
        assert!(body.contains(
            "<tr><td>core</td><td>20</td><td>10.00%</td><td>5.0000</td><td>200.00</td><td>40.0000</td></tr>"
        ));
    }
}
