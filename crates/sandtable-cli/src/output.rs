//! Output shaping surface: meta environment JSON, CSV escaping / rows,
//! candidate and summary tables, Parquet persistence. Shapes results only —
//! no command dispatch (doc ch. 09 output contract).

#[cfg(feature = "parquet")]
use std::fs;
use std::time::{SystemTime, UNIX_EPOCH};

use sandtable_core as core;

#[cfg(feature = "parquet")]
use std::path::Path;

#[cfg(feature = "parquet")]
use anyhow::Context;

pub(crate) fn meta_json() -> serde_json::Value {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    serde_json::json!({
        // Environment fields take no part in determinism: rerunning with the
        // same seed keeps the results part byte-for-byte identical
        "generated_at_unix": ts,
        "git_sha": option_env!("SANDTABLE_GIT_SHA").unwrap_or("unknown"),
        "schema_version": core::SCHEMA_VERSION,
        "model_version": core::MODEL_VERSION,
    })
}

/// CSV field escaping (RFC 4180): quoted as a whole when containing
/// separators/quotes/newlines, inner quotes doubled; formula injection
/// protection (I-037): a leading `=` / `@`, or a non-numeric leading `+` /
/// `-`, would be executed as a formula by Excel/WPS, so a `'` prefix
/// neutralizes it — real numbers (-1.5) stay untouched, preserving
/// downstream parsing.
fn csv_field(s: &str) -> String {
    let head = s.chars().next();
    let formula_like = matches!(head, Some('=') | Some('@'))
        || (matches!(head, Some('+') | Some('-')) && s.parse::<f64>().is_err());
    let s = if formula_like {
        format!("'{s}")
    } else {
        s.to_string()
    };
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s
    }
}

/// One CSV row: fields escaped one by one, joined with commas, trailing
/// newline.
pub(crate) fn csv_row<'a>(fields: impl IntoIterator<Item = &'a str>) -> String {
    let mut line = String::new();
    for f in fields {
        if !line.is_empty() {
            line.push(',');
        }
        line.push_str(&csv_field(f));
    }
    line.push('\n');
    line
}

fn status_str(status: &core::sweep::CandidateStatus) -> &'static str {
    match status {
        core::sweep::CandidateStatus::Ok => "ok",
        core::sweep::CandidateStatus::ConfigError(_) => "config_error",
    }
}

/// Candidate list (doc ch. 12: parameter combos + status; failed candidates
/// are never silently dropped).
pub(crate) fn candidates_csv(
    parameters: &[core::sweep::ParamRange],
    results: &[core::sweep::CandidateResult],
) -> String {
    let mut header: Vec<String> = vec!["candidate".into(), "status".into()];
    header.extend(parameters.iter().map(|p| p.path.clone()));
    let mut out = csv_row(header.iter().map(String::as_str));
    for (i, r) in results.iter().enumerate() {
        let mut row: Vec<String> = vec![i.to_string(), status_str(&r.status).into()];
        for p in parameters {
            row.push(
                r.values
                    .get(&p.path)
                    .map(|v| v.to_string())
                    .unwrap_or_default(),
            );
        }
        out.push_str(&csv_row(row.iter().map(String::as_str)));
    }
    out
}

/// Summary table (doc ch. 12: candidates × metric mean ± CI + constraint
/// verdicts; failed candidates carry the reason in the error column, with
/// metric and verdict columns left empty).
pub(crate) fn summary_csv(
    parameters: &[core::sweep::ParamRange],
    targets: &[core::sweep::Target],
    results: &[core::sweep::CandidateResult],
) -> String {
    let mut header: Vec<String> = vec!["candidate".into(), "status".into(), "error".into()];
    header.extend(parameters.iter().map(|p| p.path.clone()));
    for k in core::experiment::MetricKey::ALL {
        for s in ["mean", "ci95_lo", "ci95_hi"] {
            header.push(format!("{}_{}", k.name(), s));
        }
    }
    for (i, t) in targets.iter().enumerate() {
        header.push(format!("t{}_{}", i + 1, t.metric.name()));
    }
    let mut out = csv_row(header.iter().map(String::as_str));

    for (i, r) in results.iter().enumerate() {
        let mut row: Vec<String> = vec![
            i.to_string(),
            status_str(&r.status).into(),
            match &r.status {
                core::sweep::CandidateStatus::ConfigError(e) => e.clone(),
                core::sweep::CandidateStatus::Ok => String::new(),
            },
        ];
        for p in parameters {
            row.push(
                r.values
                    .get(&p.path)
                    .map(|v| v.to_string())
                    .unwrap_or_default(),
            );
        }
        for k in core::experiment::MetricKey::ALL {
            match r.metric_stats.iter().find(|(mk, _)| *mk == k) {
                Some((_, s)) => {
                    row.push(s.mean.to_string());
                    row.push(s.ci95_lo.to_string());
                    row.push(s.ci95_hi.to_string());
                }
                None => row.extend(["".into(), "".into(), "".into()]),
            }
        }
        // target_outcomes are generated in declaration order, but targets
        // lacking enough metrics are skipped: match them back to their
        // original position consumptively by (metric, range, kind), gaps
        // recorded as n/a
        let mut used = vec![false; r.target_outcomes.len()];
        for t in targets {
            let pos = r.target_outcomes.iter().enumerate().position(|(idx, o)| {
                !used[idx]
                    && o.metric == t.metric.name()
                    && o.min == t.min
                    && o.max == t.max
                    && o.kind == t.kind
            });
            match pos {
                Some(p) => {
                    used[p] = true;
                    row.push(r.target_outcomes[p].verdict.as_str().into());
                }
                None => row.push("n/a".into()),
            }
        }
        out.push_str(&csv_row(row.iter().map(String::as_str)));
    }
    out
}

/// Parquet persistence (doc ch. 09: the carrier of the Arrow contract,
/// feature `parquet`). Same source as days.csv: the first replicate's three
/// batches.
#[cfg(feature = "parquet")]
pub(crate) fn write_parquet(dir: &Path, m: &core::metrics::RunMetrics) -> anyhow::Result<()> {
    use parquet::arrow::ArrowWriter;

    for (name, batch) in [
        ("day_stats", core::export::arrow::day_stats_batch(m)?),
        (
            "power_snapshots",
            core::export::arrow::power_snapshots_batch(m)?,
        ),
        ("cohort", core::export::arrow::cohort_batch(m)?),
    ] {
        let path = dir.join(format!("{name}.parquet"));
        let file =
            fs::File::create(&path).with_context(|| format!("创建 {} 失败", path.display()))?;
        let mut w = ArrowWriter::try_new(file, batch.schema(), None)?;
        w.write(&batch)?;
        w.close()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use core::experiment::{MetricKey, SampleStats};
    use core::sweep::{
        CandidateResult, CandidateStatus, ConstraintVerdict, ParamRange, SweepMode, SweepSpec,
        Target, TargetKind, TargetOutcome,
    };
    use sandtable_core as core;

    use super::*;

    #[test]
    fn csv_field_escaping() {
        assert_eq!(csv_field("plain"), "plain");
        assert_eq!(csv_field("a,b"), "\"a,b\"");
        assert_eq!(csv_field("说\"话\""), "\"说\"\"话\"\"\"");
    }

    /// I-037 · formula injection protection: leading = / @ neutralized with
    /// a ' prefix; real numbers untouched (preserving downstream parsing)
    #[test]
    fn csv_field_formula_prefix_neutralized() {
        assert_eq!(csv_field("=cmd()"), "'=cmd()");
        assert_eq!(csv_field("@sum"), "'@sum");
        assert_eq!(csv_field("-1.5"), "-1.5", "数值不得被改写");
        assert_eq!(csv_field("+2.5"), "+2.5", "数值不得被改写");
        assert_eq!(csv_field("-2+3"), "'-2+3", "非数值的 - 开头按公式处理");
        assert_eq!(csv_field("1+2"), "1+2", "非前导符号不受影响");
    }

    fn stats(v: f64) -> SampleStats {
        SampleStats {
            n: 3,
            mean: v,
            sd: 0.01,
            ci95_lo: v - 0.01,
            ci95_hi: v + 0.01,
        }
    }

    /// Summary table column order: candidate/status/error/parameter
    /// columns/6 metrics × 3 columns/t verdict columns; failed candidates
    /// carry the error, with metric and verdict columns empty.
    #[test]
    fn summary_table_columns_and_failed_candidates() {
        let spec = SweepSpec {
            mode: SweepMode::Grid,
            parameters: vec![ParamRange {
                path: "model.warrior.attack".into(),
                min: 90.0,
                max: 100.0,
                step: 10.0,
            }],
            replicates: 2,
            samples: 0,
            targets: vec![Target {
                metric: MetricKey::WinRate,
                min: Some(0.0),
                max: Some(1.0),
                kind: TargetKind::Hard,
            }],
        };
        let mut values = BTreeMap::new();
        values.insert("model.warrior.attack".to_string(), 90.0);
        let ok = CandidateResult {
            values,
            status: CandidateStatus::Ok,
            metric_stats: vec![(MetricKey::WinRate, stats(0.5))],
            target_outcomes: vec![TargetOutcome {
                metric: "win_rate".into(),
                kind: TargetKind::Hard,
                min: Some(0.0),
                max: Some(1.0),
                stats: stats(0.5),
                verdict: ConstraintVerdict::Pass,
            }],
        };
        let err = CandidateResult {
            values: BTreeMap::new(),
            status: CandidateStatus::ConfigError("配置无效: 命中概率必须在 [0, 1]".into()),
            metric_stats: vec![],
            target_outcomes: vec![],
        };
        let csv = summary_csv(&spec.parameters, &spec.targets, &[ok, err]);
        let lines: Vec<&str> = csv.lines().collect();
        assert_eq!(lines.len(), 3);
        let header = lines[0];
        assert!(
            header.starts_with("candidate,status,error,model.warrior.attack,"),
            "{header}"
        );
        assert!(header.contains("win_rate_mean,win_rate_ci95_lo,win_rate_ci95_hi"));
        assert!(header.ends_with("t1_win_rate"), "{header}");

        // Success row: win_rate is the 3rd metric → columns 10..13; last
        // column = t1 verdict
        let cells: Vec<&str> = lines[1].split(',').collect();
        assert_eq!(cells[1], "ok");
        assert_eq!(cells[3], "90");
        assert_eq!(cells[4], "", "缺提取的指标列留空");
        assert_eq!(cells[10], "0.5");
        assert_eq!(*cells.last().unwrap(), "PASS", "{:?}", cells.last());

        // Failed row: error column quote-escaped (message contains commas),
        // metric columns all empty
        assert!(lines[2].contains("config_error"));
        assert!(lines[2].contains("\"配置无效: 命中概率必须在 [0, 1]\""));
        assert!(lines[2].ends_with("n/a"));
    }

    /// Consumptive alignment of target_outcomes against spec.targets:
    /// verdict gaps recorded as n/a.
    #[test]
    fn summary_table_na_for_missing_verdict() {
        let spec = SweepSpec {
            mode: SweepMode::Grid,
            parameters: vec![ParamRange {
                path: "model.warrior.attack".into(),
                min: 90.0,
                max: 90.0,
                step: 1.0,
            }],
            replicates: 1,
            samples: 0,
            targets: vec![
                Target {
                    metric: MetricKey::RetentionD7,
                    min: Some(0.0),
                    max: Some(1.0),
                    kind: TargetKind::Hard,
                },
                Target {
                    metric: MetricKey::WinRate,
                    min: Some(0.0),
                    max: Some(1.0),
                    kind: TargetKind::Hard,
                },
            ],
        };
        let r = CandidateResult {
            values: BTreeMap::new(),
            status: CandidateStatus::Ok,
            // Only win_rate has stats (d7 has no value for insufficient
            // days) → the first verdict gap
            metric_stats: vec![(MetricKey::WinRate, stats(0.5))],
            target_outcomes: vec![TargetOutcome {
                metric: "win_rate".into(),
                kind: TargetKind::Hard,
                min: Some(0.0),
                max: Some(1.0),
                stats: stats(0.5),
                verdict: ConstraintVerdict::Pass,
            }],
        };
        let csv = summary_csv(&spec.parameters, &spec.targets, &[r]);
        let row = csv.lines().nth(1).unwrap();
        assert!(row.ends_with("n/a,PASS"), "{row}");
    }
}
