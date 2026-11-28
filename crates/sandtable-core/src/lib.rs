//! Sandtable simulation kernel.
//!
//! Phase 1 vertical slice: a hardcoded minimal RPG loop (Actor behavior →
//! resolved combat → rewards → progression → churn), advanced by discrete
//! events over 30 days, with keyed random numbers guaranteeing reproducible
//! and comparable random paths, online metric aggregation, and A/B
//! comparisons with confidence intervals.
//!
//! Platform boundary (see doc ch. 04): this crate depends on pure Rust
//! only; no file / network I/O, no wall clock, no platform libraries; file
//! writing is done by the shell (sandtable-cli).

pub mod config;
pub mod disttest;
pub mod experiment;
pub mod export;
pub mod formula;
pub mod kernel;
pub mod kpi_custom;
pub mod kpi_dict;
pub mod metrics;
pub mod optimize;
pub mod recommend;
pub mod registry;
pub mod rng;
pub mod scenario;
pub mod sensitivity;
pub mod sim;
pub mod surrogate;
pub mod sweep;
pub mod systems;
pub mod world;

/// Config schema version (written into meta and the config_hash input).
pub const SCHEMA_VERSION: &str = "1";

/// Kernel semantic version.
pub const MODEL_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Core error type.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("配置无效: {0}")]
    Config(String),
}

pub type Result<T> = std::result::Result<T, Error>;
