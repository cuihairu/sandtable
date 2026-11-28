//! Sandtable CLI library surface: data-exchange modules reused across
//! shells (workbook / xlsx reading).
//!
//! The binary entry point stays in `src/main.rs`; this lib exposes only the
//! modules other crates reuse (the MCP calibration .xlsx observation-data
//! entry, round-trip tests). Simulation and statistics are not here — the
//! kernel lives in sandtable-core; the shell does no numeric recomputation.

pub mod workbook;
pub mod xlsx;
