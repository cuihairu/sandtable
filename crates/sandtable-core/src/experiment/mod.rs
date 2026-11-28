//! Experiment statistics (doc ch. 11/13/15).
//!
//! The unit of statistics is the replicate: R replicates each produce a
//! metric value m_r, and mean / sd / CI₉₅ = mean ± t(0.975, R−1) · sd / √R
//! are computed over {m_r}. The t critical values come from a hardcoded
//! table (df 1..=30); df > 30 falls back to the normal approximation 1.96 —
//! with enough replicates the error is far below the sample noise.
//!
//! A/B comparison: both arms use the same seed per replicate (CRN pairing),
//! and the main report gives the confidence interval of the paired
//! differences and the paired effect size d_z = Δ / s_d (numerator and
//! denominator both sourced from the paired-difference series).

mod arms;
mod daily;
mod metric;
mod stats;

pub use arms::compare_arms;
pub use daily::{
    daily_aggregate_metrics, AggregateMetricStats, DailyAggregatedDay, DailyAggregation,
    DAILY_CI_METHOD, DAILY_SD_METHOD,
};
pub use metric::MetricKey;
pub use stats::{compare, summarize, t_critical_975, Comparison, SampleStats, Verdict};

#[cfg(test)]
mod tests;
