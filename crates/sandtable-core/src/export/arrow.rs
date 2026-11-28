//! Arrow RecordBatch construction (doc ch. 09: data contract).
//!
//! Since the MVP, CSV / JSON column names, column order, and types have been
//! designed as "directly mappable to an Arrow RecordBatch"; this module maps
//! the same [`RunMetrics`] into three batches: `day_stats` /
//! `power_snapshots` / `cohort`, with columns matching the
//! [`super::day_csv`] headers one for one — **new wrapper, same semantics**,
//! so existing consumers stay intact.
//!
//! core only produces RecordBatches and does no file I/O (platform boundary,
//! doc ch. 04); the Parquet carrier lives in the CLI (the `parquet` feature
//! of `sandtable-cli`).

use std::sync::Arc;

use arrow::array::{
    ArrayRef, Float64Array, Int64Array, RecordBatch, StringArray, UInt32Array, UInt64Array,
};
use arrow::datatypes::{DataType, Field, Schema};
use arrow::error::ArrowError;

use crate::metrics::RunMetrics;

pub type ArrowResult<T> = Result<T, ArrowError>;

/// Builds a Schema from a (column name, type, nullable) table.
/// Nullability must agree with the data: day 1's inflation is undefined and
/// recorded as `None`, so the column must be declared nullable — otherwise
/// `RecordBatch::try_new` rejects a batch containing nulls.
fn schema_of(fields: &[(&str, DataType, bool)]) -> Arc<Schema> {
    Arc::new(Schema::new(
        fields
            .iter()
            .map(|(name, ty, nullable)| Field::new(*name, ty.clone(), *nullable))
            .collect::<Vec<_>>(),
    ))
}

/// Day-series batch (column names / order / types match the
/// [`super::day_csv`] header).
pub fn day_stats_batch(m: &RunMetrics) -> ArrowResult<RecordBatch> {
    let schema = schema_of(&[
        ("day", DataType::UInt32, false),
        ("active", DataType::UInt64, false),
        ("alive_at_start", DataType::UInt64, false),
        ("new_churned", DataType::UInt64, false),
        ("churn_rate", DataType::Float64, false),
        ("battles", DataType::UInt64, false),
        ("wins", DataType::UInt64, false),
        ("win_rate", DataType::Float64, false),
        ("gold_earned", DataType::UInt64, false),
        ("gold_spent", DataType::UInt64, false),
        ("sink_ratio", DataType::Float64, false),
        ("gold_supply", DataType::Int64, false),
        // I-008 / ST-AUD-08: day 1 has no G(d−1), inflation is None →
        // nullable column.
        ("inflation", DataType::Float64, true),
        ("income_per_active", DataType::Float64, false),
        ("spending_per_active", DataType::Float64, false),
        ("mean_power", DataType::Float64, false),
        ("levelups", DataType::UInt64, false),
        ("upgrades", DataType::UInt64, false),
    ]);
    let cols: Vec<ArrayRef> = vec![
        Arc::new(UInt32Array::from_iter_values(
            m.day_stats.iter().map(|d| d.day),
        )),
        Arc::new(UInt64Array::from_iter_values(
            m.day_stats.iter().map(|d| d.active),
        )),
        Arc::new(UInt64Array::from_iter_values(
            m.day_stats.iter().map(|d| d.alive_at_start),
        )),
        Arc::new(UInt64Array::from_iter_values(
            m.day_stats.iter().map(|d| d.new_churned),
        )),
        Arc::new(Float64Array::from_iter_values(
            m.day_stats.iter().map(|d| d.churn_rate),
        )),
        Arc::new(UInt64Array::from_iter_values(
            m.day_stats.iter().map(|d| d.battles),
        )),
        Arc::new(UInt64Array::from_iter_values(
            m.day_stats.iter().map(|d| d.wins),
        )),
        Arc::new(Float64Array::from_iter_values(
            m.day_stats.iter().map(|d| d.win_rate),
        )),
        Arc::new(UInt64Array::from_iter_values(
            m.day_stats.iter().map(|d| d.gold_earned),
        )),
        Arc::new(UInt64Array::from_iter_values(
            m.day_stats.iter().map(|d| d.gold_spent),
        )),
        Arc::new(Float64Array::from_iter_values(
            m.day_stats.iter().map(|d| d.sink_ratio),
        )),
        Arc::new(Int64Array::from_iter_values(
            m.day_stats.iter().map(|d| d.gold_supply),
        )),
        Arc::new(Float64Array::from(
            m.day_stats.iter().map(|d| d.inflation).collect::<Vec<_>>(),
        )),
        Arc::new(Float64Array::from_iter_values(
            m.day_stats.iter().map(|d| d.income_per_active),
        )),
        Arc::new(Float64Array::from_iter_values(
            m.day_stats.iter().map(|d| d.spending_per_active),
        )),
        Arc::new(Float64Array::from_iter_values(
            m.day_stats.iter().map(|d| d.mean_power),
        )),
        Arc::new(UInt64Array::from_iter_values(
            m.day_stats.iter().map(|d| d.levelups),
        )),
        Arc::new(UInt64Array::from_iter_values(
            m.day_stats.iter().map(|d| d.upgrades),
        )),
    ];
    RecordBatch::try_new(schema, cols)
}

/// Snapshot-day Power distribution batch.
pub fn power_snapshots_batch(m: &RunMetrics) -> ArrowResult<RecordBatch> {
    let schema = schema_of(&[
        ("day", DataType::UInt32, false),
        ("n", DataType::UInt64, false),
        ("p50", DataType::Float64, false),
        ("p90", DataType::Float64, false),
        ("p99", DataType::Float64, false),
    ]);
    let cols: Vec<ArrayRef> = vec![
        Arc::new(UInt32Array::from_iter_values(
            m.power_snapshots.iter().map(|s| s.day),
        )),
        Arc::new(UInt64Array::from_iter_values(
            m.power_snapshots.iter().map(|s| s.n),
        )),
        Arc::new(Float64Array::from_iter_values(
            m.power_snapshots.iter().map(|s| s.p50),
        )),
        Arc::new(Float64Array::from_iter_values(
            m.power_snapshots.iter().map(|s| s.p90),
        )),
        Arc::new(Float64Array::from_iter_values(
            m.power_snapshots.iter().map(|s| s.p99),
        )),
    ];
    RecordBatch::try_new(schema, cols)
}

/// End-of-run cohort slice batch.
pub fn cohort_batch(m: &RunMetrics) -> ArrowResult<RecordBatch> {
    let schema = schema_of(&[
        ("cohort", DataType::Utf8, false),
        ("count", DataType::UInt64, false),
        ("churned", DataType::UInt64, false),
        ("mean_power", DataType::Float64, false),
        ("mean_gold", DataType::Float64, false),
        ("mean_level", DataType::Float64, false),
    ]);
    let cols: Vec<ArrayRef> = vec![
        Arc::new(StringArray::from_iter_values(
            m.cohort_stats.iter().map(|c| c.cohort.clone()),
        )),
        Arc::new(UInt64Array::from_iter_values(
            m.cohort_stats.iter().map(|c| c.count),
        )),
        Arc::new(UInt64Array::from_iter_values(
            m.cohort_stats.iter().map(|c| c.churned),
        )),
        Arc::new(Float64Array::from_iter_values(
            m.cohort_stats.iter().map(|c| c.mean_power),
        )),
        Arc::new(Float64Array::from_iter_values(
            m.cohort_stats.iter().map(|c| c.mean_gold),
        )),
        Arc::new(Float64Array::from_iter_values(
            m.cohort_stats.iter().map(|c| c.mean_level),
        )),
    ];
    RecordBatch::try_new(schema, cols)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::SimConfig;

    fn small_run() -> RunMetrics {
        let cfg = SimConfig {
            players: 20,
            days: 4,
            ..SimConfig::default()
        };
        crate::sim::run(&cfg, 0)
    }

    /// Data contract (doc ch. 09): Arrow batch column names and order must
    /// match the CSV header.
    #[test]
    fn arrow_day_columns_match_csv() {
        let m = small_run();
        let batch = day_stats_batch(&m).unwrap();
        let schema = batch.schema();
        let arrow_names: Vec<&str> = schema.fields().iter().map(|f| f.name().as_str()).collect();
        let csv = super::super::day_csv(&m);
        let csv_header = csv.lines().next().unwrap();
        let csv_names: Vec<&str> = csv_header.split(',').collect();
        assert_eq!(arrow_names, csv_names);
    }

    #[test]
    fn arrow_day_rows_match_values() {
        let m = small_run();
        let batch = day_stats_batch(&m).unwrap();
        assert_eq!(batch.num_rows(), m.day_stats.len());

        let day = batch
            .column(0)
            .as_any()
            .downcast_ref::<UInt32Array>()
            .unwrap();
        for (i, d) in m.day_stats.iter().enumerate() {
            assert_eq!(day.value(i), d.day);
        }
        let gold = batch
            .column(8)
            .as_any()
            .downcast_ref::<UInt64Array>()
            .unwrap();
        for (i, d) in m.day_stats.iter().enumerate() {
            assert_eq!(gold.value(i), d.gold_earned);
        }
        let supply = batch
            .column(11)
            .as_any()
            .downcast_ref::<Int64Array>()
            .unwrap();
        assert_eq!(supply.value(0), m.day_stats[0].gold_supply);
    }

    #[test]
    fn arrow_snapshot_and_cohort_rows() {
        let m = small_run();
        let ps = power_snapshots_batch(&m).unwrap();
        assert_eq!(ps.num_rows(), m.power_snapshots.len());
        let cohort = cohort_batch(&m).unwrap();
        assert_eq!(cohort.num_rows(), m.cohort_stats.len());
        let names = cohort
            .column(0)
            .as_any()
            .downcast_ref::<StringArray>()
            .unwrap();
        for (i, c) in m.cohort_stats.iter().enumerate() {
            assert_eq!(names.value(i), c.cohort);
        }
        // Column contract: types and nullability
        assert_eq!(ps.schema().field(0).data_type(), &DataType::UInt32);
        assert!(!cohort.schema().field(0).is_nullable());
    }
}
