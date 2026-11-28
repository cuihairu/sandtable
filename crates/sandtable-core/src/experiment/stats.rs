//! Sample statistics and A/B verdicts: summary statistics
//! (t_critical_975 / summarize / SampleStats) and comparison outcomes
//! (Verdict / Comparison / compare).
use serde::{Deserialize, Serialize};

/// t(0.975, df), df = 1..=30; out of range uses 1.96.
const T975: [f64; 30] = [
    12.706, 4.303, 3.182, 2.776, 2.571, 2.447, 2.365, 2.306, 2.262, 2.228, 2.201, 2.179, 2.160,
    2.145, 2.131, 2.120, 2.110, 2.101, 2.093, 2.086, 2.080, 2.074, 2.069, 2.064, 2.060, 2.056,
    2.052, 2.048, 2.045, 2.042,
];

pub fn t_critical_975(df: usize) -> f64 {
    if df == 0 {
        return f64::INFINITY;
    }
    if df <= 30 {
        T975[df - 1]
    } else {
        1.96
    }
}

/// Summary statistics over a set of replicate values.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SampleStats {
    pub n: usize,
    pub mean: f64,
    pub sd: f64,
    pub ci95_lo: f64,
    pub ci95_hi: f64,
}

/// Compute mean / sd / CI₉₅ over a series of replicate values. For n = 1 or
/// an all-identical series the CI degenerates to zero width
/// ([`SampleStats::ci_degraded`]); the verdict layer must flag it explicitly
/// and must not emit it as a significant conclusion.
pub fn summarize(values: &[f64]) -> SampleStats {
    let n = values.len();
    if n == 0 {
        return SampleStats {
            n: 0,
            mean: 0.0,
            sd: 0.0,
            ci95_lo: 0.0,
            ci95_hi: 0.0,
        };
    }
    let mean = values.iter().sum::<f64>() / n as f64;
    let sd = if n == 1 {
        0.0
    } else {
        let ss: f64 = values.iter().map(|v| (v - mean).powi(2)).sum();
        (ss / (n - 1) as f64).sqrt()
    };
    // n = 1: CI degenerates to a point estimate (the df=0 t value is ∞ and
    // ∞·0 = NaN, so this path must be avoided)
    let half = if n == 1 {
        0.0
    } else {
        t_critical_975(n - 1) * sd / (n as f64).sqrt()
    };
    SampleStats {
        n,
        mean,
        sd,
        ci95_lo: mean - half,
        ci95_hi: mean + half,
    }
}

impl SampleStats {
    /// Whether the CI is zero-width degenerate: n<2 (sd/half undefined,
    /// recorded as 0) or CI upper == lower.
    /// The true zero-width condition under f64 is `ci95_lo == ci95_hi`:
    /// sd==0 is only a subset. When sd is tiny but non-zero and the mean is
    /// huge, mean±t·sd/√n can round-collapse into the same value — also
    /// zero width — and the sd==0 proxy would miss it (2026-11-05 audit
    /// finding). A zero-width CI carries no sampling-noise information;
    /// calling it "significant" puts a single point in a confidence
    /// interval's clothing (ST-AUD-01 / I-001).
    pub fn ci_degraded(&self) -> bool {
        self.n < 2 || self.ci95_lo == self.ci95_hi
    }
}

/// Comparison verdict (doc ch. 13: based on confidence intervals, not point
/// estimates).
/// Deserialize: comparison.json is a two-way contract; the shell reads it
/// back with the same structure.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub enum Verdict {
    /// B's paired-difference CI lies entirely above 0
    BHigher,
    /// A higher than B
    AHigher,
    /// CI contains 0, no significant difference
    NoDifference,
    /// Zero-width degenerate CI (n<2 or zero paired-difference variance):
    /// the sample carries no sampling-noise information and no statistical
    /// conclusion is possible (ST-AUD-01: must not be emitted impersonating
    /// "significant")
    InsufficientEvidence,
}

impl Verdict {
    pub fn as_str(self) -> &'static str {
        match self {
            Verdict::BHigher => "B 高于 A(配对 CI 不含 0)",
            Verdict::AHigher => "A 高于 B(配对 CI 不含 0)",
            Verdict::NoDifference => "无显著差异(配对 CI 含 0)",
            Verdict::InsufficientEvidence => {
                "证据不足(CI 零宽退化:replicates < 2 或配对差零方差,请加 replicates)"
            }
        }
    }
}

/// Comparison result of a pair of arms on one metric.
/// Deserialize: comparison.json is a two-way contract; the shell (workbook
/// export) reads it back with the same structure.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Comparison {
    pub metric: String,
    pub arm_a: SampleStats,
    pub arm_b: SampleStats,
    /// Mean and CI of the paired differences (B_r − A_r) (CRN pairing)
    pub diff_mean: f64,
    pub diff_ci95_lo: f64,
    pub diff_ci95_hi: f64,
    /// Standardized paired effect size d_z = Δ / s_d (mean / sd of the
    /// paired-difference series; sourced from the paired-difference CI —
    /// the independent two-sample pooled_sd, which conflicts with the
    /// pairing discipline, was removed by ST-AUD-05)
    pub effect_size_d: f64,
    /// Zero-width degenerate CI (n<2 or zero paired-difference variance):
    /// in that case the verdict is always InsufficientEvidence; the CI/mean
    /// are recorded only, forming no statistical conclusion.
    /// When legacy comparison.json lacks this field or wrongly has false
    /// under the old convention (sd==0), deserialization re-derives it from
    /// the zero-width diff CI, so a "single point wearing a confidence
    /// interval" is not read back as significant (2026-11-05 audit finding 7).
    #[serde(default)]
    pub degraded: bool,
    pub verdict: Verdict,
}

impl<'de> serde::Deserialize<'de> for Comparison {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(serde::Deserialize)]
        struct Raw {
            metric: String,
            arm_a: SampleStats,
            arm_b: SampleStats,
            diff_mean: f64,
            diff_ci95_lo: f64,
            diff_ci95_hi: f64,
            effect_size_d: f64,
            #[serde(default)]
            degraded: Option<bool>,
            verdict: Verdict,
        }
        let raw = Raw::deserialize(deserializer)?;
        // The true zero-width degenerate condition is diff CI upper == lower
        // (no reliance on the sd proxy); an explicit field that exists and
        // is non-degenerate is respected, otherwise re-derive from the CI;
        // when degenerate, re-flag the verdict as InsufficientEvidence too,
        // so a legacy BHigher is not read back as significant.
        let degraded = raw.degraded.unwrap_or(false) || raw.diff_ci95_lo == raw.diff_ci95_hi;
        let verdict = if degraded {
            Verdict::InsufficientEvidence
        } else {
            raw.verdict
        };
        Ok(Comparison {
            metric: raw.metric,
            arm_a: raw.arm_a,
            arm_b: raw.arm_b,
            diff_mean: raw.diff_mean,
            diff_ci95_lo: raw.diff_ci95_lo,
            diff_ci95_hi: raw.diff_ci95_hi,
            effect_size_d: raw.effect_size_d,
            degraded,
            verdict,
        })
    }
}

/// Paired comparison: takes both arms' same-metric values per replicate
/// (order is the replicate index).
pub fn compare(metric: &str, arm_a: &[f64], arm_b: &[f64]) -> Comparison {
    debug_assert_eq!(arm_a.len(), arm_b.len(), "两臂 replicate 数应一致");
    let diffs: Vec<f64> = arm_a.iter().zip(arm_b.iter()).map(|(a, b)| b - a).collect();
    let diff = summarize(&diffs);
    let sa = summarize(arm_a);
    let sb = summarize(arm_b);
    // ST-AUD-05 / I-005: a CRN paired design's effect-size convention must
    // be sourced from the paired-difference CI (d_z = Δ / s_d). The old
    // pooled_sd was an independent two-sample formula: as ρ→1, s_d →
    // |sa−sb| but pooled_sd does not collapse accordingly, systematically
    // underestimating the paired effect and forking the CI convention.
    let effect = if diff.sd > 0.0 {
        diff.mean / diff.sd
    } else {
        0.0
    };
    // ST-AUD-01 / I-001: check for degeneracy before verdicts. When the
    // paired-difference CI has zero width (n<2 or sd==0), ci95_lo ==
    // ci95_hi, and sign judgment would necessarily land in the "CI excludes
    // 0" branch — a single point impersonating a confidence interval. On
    // degeneracy, flag insufficient evidence explicitly; the CI numbers are
    // recorded only.
    let degraded = diff.ci_degraded();
    let verdict = if degraded {
        Verdict::InsufficientEvidence
    } else if diff.ci95_lo > 0.0 {
        Verdict::BHigher
    } else if diff.ci95_hi < 0.0 {
        Verdict::AHigher
    } else {
        Verdict::NoDifference
    };
    Comparison {
        metric: metric.to_string(),
        arm_a: sa,
        arm_b: sb,
        diff_mean: diff.mean,
        diff_ci95_lo: diff.ci95_lo,
        diff_ci95_hi: diff.ci95_hi,
        effect_size_d: effect,
        degraded,
        verdict,
    }
}
