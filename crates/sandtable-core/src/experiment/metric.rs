//! Metric keys: the primary comparison metrics extractable from RunMetrics,
//! with serialization going through name/parse.
use serde::{Deserialize, Deserializer, Serialize, Serializer};

///
/// Serialization goes through [`MetricKey::name`] / [`MetricKey::parse`]
/// (snake_case, e.g. `win_rate`), matching the CSV column names and the
/// constraint metric names in sweep.json; deserialization accepts all of
/// parse's aliases.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MetricKey {
    /// D7 retention (default primary metric)
    RetentionD7,
    /// D3 retention
    RetentionD3,
    /// Win rate over the whole run
    WinRate,
    /// Gold output per player (whole run / player count)
    GoldPerPlayer,
    /// End-of-run snapshot P50 Power
    PowerP50Final,
    /// Cumulative churn rate
    ChurnRate,
    /// Expected gacha pulls E[T] (None when gacha is unconfigured; excluded
    /// from comparison)
    GachaPullsToHit,
    /// Loot gold per player (docs/loot-settlement-design.md; None when
    /// loot is unconfigured, excluded from comparison)
    LootGoldPerPlayer,
}

impl MetricKey {
    pub const ALL: [MetricKey; 8] = [
        MetricKey::RetentionD7,
        MetricKey::RetentionD3,
        MetricKey::WinRate,
        MetricKey::GoldPerPlayer,
        MetricKey::PowerP50Final,
        MetricKey::ChurnRate,
        MetricKey::GachaPullsToHit,
        MetricKey::LootGoldPerPlayer,
    ];

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "retention_d7" | "d7" => MetricKey::RetentionD7,
            "retention_d3" | "d3" => MetricKey::RetentionD3,
            "win_rate" => MetricKey::WinRate,
            "gold_per_player" => MetricKey::GoldPerPlayer,
            "power_p50" => MetricKey::PowerP50Final,
            "churn_rate" => MetricKey::ChurnRate,
            "gacha_pulls_to_hit" => MetricKey::GachaPullsToHit,
            "loot_gold_per_player" => MetricKey::LootGoldPerPlayer,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            MetricKey::RetentionD7 => "retention_d7",
            MetricKey::RetentionD3 => "retention_d3",
            MetricKey::WinRate => "win_rate",
            MetricKey::GoldPerPlayer => "gold_per_player",
            MetricKey::PowerP50Final => "power_p50",
            MetricKey::ChurnRate => "churn_rate",
            MetricKey::GachaPullsToHit => "gacha_pulls_to_hit",
            MetricKey::LootGoldPerPlayer => "loot_gold_per_player",
        }
    }

    pub fn extract(self, m: &crate::metrics::RunMetrics) -> Option<f64> {
        match self {
            MetricKey::RetentionD7 => m.retention_d7,
            MetricKey::RetentionD3 => m.retention_d3,
            MetricKey::WinRate => Some(m.win_rate),
            MetricKey::GoldPerPlayer => Some(m.gold_earned_total as f64 / m.players.max(1) as f64),
            MetricKey::PowerP50Final => m.power_snapshots.last().map(|s| s.p50),
            MetricKey::ChurnRate => Some(m.churn_rate_total),
            MetricKey::GachaPullsToHit => m.gacha_pulls_to_hit,
            MetricKey::LootGoldPerPlayer => m.loot_gold_per_player,
        }
    }

    /// Availability precheck (audit remediation P1): for a given config,
    /// whether this metric is guaranteed to have a value. Returns the
    /// unavailability reason; None = available. Previously unavailable
    /// metrics were silently skipped in run_candidate (the constraint
    /// vanished while candidates still showed success); now loading an
    /// experiment errors out explicitly.
    pub fn unavailable_reason(self, cfg: &crate::config::SimConfig) -> Option<&'static str> {
        match self {
            MetricKey::RetentionD3 if cfg.days < 3 => {
                Some("retention_d3 需要 days ≥ 3,当前配置不足")
            }
            MetricKey::RetentionD7 if cfg.days < 7 => {
                Some("retention_d7 需要 days ≥ 7,当前配置不足")
            }
            MetricKey::GachaPullsToHit if cfg.gacha.is_none() => {
                Some("gacha_pulls_to_hit 需要 model.gacha 配置,当前未配置")
            }
            MetricKey::LootGoldPerPlayer if cfg.loot.is_none() => {
                Some("loot_gold_per_player 需要 model.loot 配置,当前未配置")
            }
            MetricKey::LootGoldPerPlayer if !cfg.loot_gold_measurable() => {
                Some("loot_gold_per_player 需要 model.loot 存在金币型奖励,当前无金币掉落")
            }
            _ => None,
        }
    }
}

impl Serialize for MetricKey {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.name())
    }
}

impl<'de> Deserialize<'de> for MetricKey {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        MetricKey::parse(&s).ok_or_else(|| {
            serde::de::Error::custom(format!(
                "未知指标 {s}(可选:{})",
                MetricKey::ALL
                    .iter()
                    .map(|k| k.name())
                    .collect::<Vec<_>>()
                    .join(", ")
            ))
        })
    }
}
