//! Behavior profile config domain (doc ch. 03): per-cohort behavior
//! probabilities and the training band.
//!
//! [`BehaviorConfig`] has a hand-written `Deserialize`: partially overriding
//! a cohort merges field-by-field against that cohort's defaults
//! (`PartialActorBehavior` / `PartialBehavior` are module-private serde
//! intermediates).

use serde::{Deserialize, Serialize};

use super::Cohort;

/// Behavior probabilities of a single cohort (doc ch. 03 Actor behavior
/// model, MVP form).
///
/// `Default` is the casual profile default; the core / whale defaults are
/// given explicitly in [`BehaviorConfig::default`] — when a cohort is
/// partially overridden, missing fields fall back to that cohort's
/// defaults.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ActorBehaviorConfig {
    /// Daily session count: integer part
    pub sessions_int: u32,
    /// Fractional part, credited as a +1 probability
    pub sessions_frac: f64,
    /// Per-session action probabilities: dungeon / upgrade / training, the
    /// remainder being idle strolling (fighting one tier lower).
    /// p_training only takes effect once the model.training payout surface
    /// is configured (default 0; old config semantics unchanged)
    pub p_dungeon: f64,
    pub p_upgrade: f64,
    #[serde(skip_serializing_if = "p_training_is_default")]
    pub p_training: f64,
}

/// The p_training default 0.0 stays out of canonical JSON (so old configs
/// keep their config_hash).
fn p_training_is_default(v: &f64) -> bool {
    *v == 0.0
}

impl Default for ActorBehaviorConfig {
    fn default() -> Self {
        Self {
            sessions_int: 1,
            sessions_frac: 0.5,
            p_dungeon: 0.7,
            p_upgrade: 0.2,
            p_training: 0.1,
        }
    }
}

/// Behavior probabilities (named per cohort, doc ch. 03
/// behavior.casual/core/whale).
///
/// Hand-written deserialization: partial fields per cohort merge against
/// **that cohort's** defaults (not type zero values), i.e.
/// `behavior: {whale: {sessions_int: 8}}` changes only whale's session
/// count, whale's other fields fall back to whale defaults, and casual /
/// core are untouched.
#[derive(Debug, Clone, Serialize)]
pub struct BehaviorConfig {
    pub casual: ActorBehaviorConfig,
    pub core: ActorBehaviorConfig,
    pub whale: ActorBehaviorConfig,
}

/// Partial fields (missing = fall back to the baseline when overriding).
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct PartialActorBehavior {
    sessions_int: Option<u32>,
    sessions_frac: Option<f64>,
    p_dungeon: Option<f64>,
    p_upgrade: Option<f64>,
    p_training: Option<f64>,
}

impl PartialActorBehavior {
    fn merge(self, base: ActorBehaviorConfig) -> ActorBehaviorConfig {
        ActorBehaviorConfig {
            sessions_int: self.sessions_int.unwrap_or(base.sessions_int),
            sessions_frac: self.sessions_frac.unwrap_or(base.sessions_frac),
            p_dungeon: self.p_dungeon.unwrap_or(base.p_dungeon),
            p_upgrade: self.p_upgrade.unwrap_or(base.p_upgrade),
            p_training: self.p_training.unwrap_or(base.p_training),
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct PartialBehavior {
    casual: Option<PartialActorBehavior>,
    core: Option<PartialActorBehavior>,
    whale: Option<PartialActorBehavior>,
}

impl<'de> Deserialize<'de> for BehaviorConfig {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let p = PartialBehavior::deserialize(d)?;
        let base = BehaviorConfig::default();
        Ok(BehaviorConfig {
            casual: match p.casual {
                Some(x) => x.merge(base.casual),
                None => base.casual,
            },
            core: match p.core {
                Some(x) => x.merge(base.core),
                None => base.core,
            },
            whale: match p.whale {
                Some(x) => x.merge(base.whale),
                None => base.whale,
            },
        })
    }
}

impl Default for BehaviorConfig {
    fn default() -> Self {
        Self {
            casual: ActorBehaviorConfig::default(),
            core: ActorBehaviorConfig {
                sessions_int: 2,
                sessions_frac: 0.5,
                p_dungeon: 0.6,
                p_upgrade: 0.3,
                p_training: 0.1,
            },
            whale: ActorBehaviorConfig {
                sessions_int: 5,
                sessions_frac: 0.0,
                p_dungeon: 0.65,
                p_upgrade: 0.3,
                p_training: 0.05,
            },
        }
    }
}

impl BehaviorConfig {
    pub fn for_cohort(&self, c: Cohort) -> &ActorBehaviorConfig {
        match c {
            Cohort::Casual => &self.casual,
            Cohort::Core => &self.core,
            Cohort::Whale => &self.whale,
        }
    }

    pub fn for_cohort_mut(&mut self, c: Cohort) -> &mut ActorBehaviorConfig {
        match c {
            Cohort::Casual => &mut self.casual,
            Cohort::Core => &mut self.core,
            Cohort::Whale => &mut self.whale,
        }
    }
}
