//! YAML scenario config (doc ch. 03/07): the scenario section (experiment
//! environment) and the model section (the game itself) are physically
//! separated; partial-override semantics — omitted sections / fields fall
//! back to defaults.
//!
//! Loading flow: YAML parse → registry tree validation (unknown paths error
//! with suggestions) → schema_version check → deserialization (type checks)
//! → duration / population_mix semantic parsing →
//! [`crate::config::validate`]. config_hash is computed on the
//! deserialized struct, so key order and comments naturally have no effect
//! (doc ch. 07).

mod example;
mod experiment;
mod file;
mod loader;

pub use example::example_yaml;
pub use loader::{load_config_str, load_experiment_str, load_optimize_str, load_str};

#[cfg(test)]
mod tests;
