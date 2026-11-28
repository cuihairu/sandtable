//! Built-in game systems (doc ch. 03/16). Phase 1 is a hardcoded
//! implementation; Phase 2 migrates to config-driven with the System trait.
//!
//! Determinism constraint: all random consumption goes through keyed
//! derivation via [`crate::rng::DayRng`]; battle rounds use explicit index
//! keys, independent of how many rounds earlier battles took.

pub mod behavior;
pub mod churn;
pub mod combat;
pub mod gacha;
pub mod progression;
