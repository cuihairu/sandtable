//! Sandtable game-engine adapter (engine-agnostic JSON contract).
//!
//! Positioning (design doc §0): the sandtable's core asset is its **config
//! semantics**, not any engine's runtime. This crate hands the sandtable's
//! validated semantic layer to the engine side as machine-readable JSON,
//! reducing the drift of "two sets of numbers: sandtable and live build"; the
//! engine is a consumer, not an isomorphic reimplementation.
//!
//! Three capability surfaces:
//! - **Export** ([`export`] / [`export_from_yaml`] / [`export_json`]):
//!   semantic layer → contract JSON (`.engine.json`), passing the same-source
//!   `validate_config` validation first;
//! - **Reference importer** ([`importer::load`]): contract JSON → validated
//!   [`EngineContract`], with two-layer structural and domain-value checks —
//!   the reference implementation for engine-side integration;
//! - **Backflow conventions** ([`backflow_load`] / [`backflow_matches`]):
//!   engine-side run results point back to the contract's `config_hash` for
//!   A/B comparison against sandtable distributions (never written back into
//!   the contract).
//!
//! The contract surface, versioning discipline, and three integration steps
//! are in the repo's `docs/engine-adapter-design.md` §7.

pub mod backflow;
pub mod contract;
pub mod error;
pub mod importer;

pub use backflow::{backflow_load, backflow_matches, BackflowReport, MetricPoint};
pub use contract::{
    export, export_from_yaml, export_json, EngineContract, FILE_EXTENSION, KIND_BACKFLOW,
    KIND_CONTRACT, SCHEMA_VERSION,
};
pub use error::{Error, Result};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contract_json_is_stable_and_loadable() {
        let cfg = sandtable_core::config::SimConfig::default();
        let json = export_json(&cfg).unwrap();
        let loaded = importer::load(&json).unwrap();
        assert_eq!(loaded, export(&cfg).unwrap());
    }
}
