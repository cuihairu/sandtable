//! Metric dictionary (todo "KPI and templates": the metric dictionary,
//! recording computation conventions and versions).
//!
//! This table is the **machine-decidable source of truth for built-in metric
//! conventions**: dimension, display-rounding decimals, whether unavailable
//! situations exist, availability gates (days / structural dependencies).
//! Display names and translations stay in the frontend locale display layer
//! (no Chinese leaves the kernel); the raw availability-reason text still
//! flows through
//! [`crate::experiment::MetricKey::unavailable_reason`] (kernel Chinese,
//! passed verbatim through the error channel); the dictionary only supplies
//! gate parameters, and tests lock the two rule sets into agreement.

use serde::Serialize;

use crate::experiment::MetricKey;

/// Metric dictionary contract version. Bumped when entry semantics
/// (dimension / decimals / gates) change; recorded with reports and exports
/// (alongside [`crate::MODEL_VERSION`]).
pub const METRIC_DICT_VERSION: &str = "1";

/// Dimension conventions: `ratio` = kernel 0–1 proportion (×100 happens only
/// in the display layer's fmtPercent; the data channel never rescales);
/// `value` = absolute quantity (counts / amounts, never rescaled).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum MetricKind {
    /// Ratio convention (0–1)
    Ratio,
    /// Absolute-quantity convention
    Value,
}

/// One metric definition: machine-decidable convention facts.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct MetricDefinition {
    /// Kernel ID (= [`MetricKey::name`], same convention as CSV column names
    /// and sweep.json constraint names)
    pub id: &'static str,
    /// Dimension convention (decides whether the display layer ×100s)
    pub kind: MetricKind,
    /// Display-rounding decimals (never changes the underlying value)
    pub decimals: u8,
    /// Unavailable run situations exist (missing is not filled with 0;
    /// displayed as "unavailable")
    pub optional: bool,
    /// Availability gate: minimum run days required (0 = no day gate)
    pub days_required: u32,
    /// Availability gate: requires the `model.gacha` config
    pub requires_gacha: bool,
    /// Availability gate: requires the `model.loot` config
    pub requires_loot: bool,
}

/// The full dictionary. Order = [`MetricKey::ALL`] declaration order, same
/// as the CSV column order and the whitelist.
pub fn metric_definitions() -> Vec<MetricDefinition> {
    MetricKey::ALL.iter().map(|key| definition(*key)).collect()
}

/// Dictionary contract: exactly one entry per [`MetricKey`], with gates
/// matching [`MetricKey::unavailable_reason`]'s match branches one by one.
fn definition(key: MetricKey) -> MetricDefinition {
    use MetricKind::{Ratio, Value};
    match key {
        MetricKey::RetentionD7 => MetricDefinition {
            id: "retention_d7",
            kind: Ratio,
            decimals: 1,
            optional: true,
            days_required: 7,
            requires_gacha: false,
            requires_loot: false,
        },
        MetricKey::RetentionD3 => MetricDefinition {
            id: "retention_d3",
            kind: Ratio,
            decimals: 1,
            optional: true,
            days_required: 3,
            requires_gacha: false,
            requires_loot: false,
        },
        MetricKey::WinRate => MetricDefinition {
            id: "win_rate",
            kind: Ratio,
            decimals: 1,
            optional: false,
            days_required: 0,
            requires_gacha: false,
            requires_loot: false,
        },
        MetricKey::GoldPerPlayer => MetricDefinition {
            id: "gold_per_player",
            kind: Value,
            decimals: 1,
            optional: false,
            days_required: 0,
            requires_gacha: false,
            requires_loot: false,
        },
        MetricKey::PowerP50Final => MetricDefinition {
            id: "power_p50",
            kind: Value,
            decimals: 1,
            // extract's signature is Option, but snapshots only land on
            // SNAPSHOT_DAYS and day 1 is always among them, so any legal day
            // count has at least one snapshot — no unavailable situation.
            optional: false,
            days_required: 0,
            requires_gacha: false,
            requires_loot: false,
        },
        MetricKey::ChurnRate => MetricDefinition {
            id: "churn_rate",
            kind: Ratio,
            decimals: 1,
            optional: false,
            days_required: 0,
            requires_gacha: false,
            requires_loot: false,
        },
        MetricKey::GachaPullsToHit => MetricDefinition {
            id: "gacha_pulls_to_hit",
            kind: Value,
            decimals: 1,
            optional: true,
            days_required: 0,
            requires_gacha: true,
            requires_loot: false,
        },
        MetricKey::LootGoldPerPlayer => MetricDefinition {
            id: "loot_gold_per_player",
            kind: Value,
            decimals: 1,
            optional: true,
            days_required: 0,
            requires_gacha: false,
            requires_loot: true,
        },
    }
}

/// Decide from the dictionary gates whether this metric has unavailable
/// situations under the given config.
/// Mirrors [`MetricKey::unavailable_reason`]'s **existence-of-a-reason**
/// verdict (same gate set); the message text remains
/// `unavailable_reason`'s authority; tests lock the two into agreement.
pub fn is_gated(def: &MetricDefinition, cfg: &crate::config::SimConfig) -> bool {
    (def.days_required > 0 && cfg.days < def.days_required)
        || (def.requires_gacha && cfg.gacha.is_none())
        || (def.requires_loot && !cfg.loot_gold_measurable())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::SimConfig;
    use crate::metrics::SNAPSHOT_DAYS;

    /// Build a minimal config over the three axes (days / gacha / loot);
    /// other fields take the kernel defaults.
    fn cfg(days: u32, gacha: bool, loot: bool) -> SimConfig {
        let yaml = format!(
            "schema_version: '1'\nscenario: {{population: 40, duration: '{days}d', seed: 7}}\n",
        );
        let cfg = crate::scenario::load_str(&yaml).unwrap();
        let mut cfg = cfg;
        if !gacha {
            cfg.gacha = None;
        } else {
            cfg.gacha = Some(crate::config::GachaConfig::default());
        }
        if !loot {
            cfg.loot = None;
        } else {
            // The default LootConfig has no rewards; build a config with a
            // gold-type reward so "loot present and measurable" represents
            // the gold-drop convention in tests (consistent with existing
            // assertions).
            use crate::config::{LootConfig, LootReward, LootTableConfig};
            let mut tables = std::collections::BTreeMap::new();
            tables.insert(
                "chest".to_string(),
                LootTableConfig {
                    weights: [("gold_pouch".to_string(), 1.0)].into(),
                },
            );
            let mut rewards = std::collections::BTreeMap::new();
            rewards.insert("gold_pouch".to_string(), LootReward { gold: 10, xp: 0 });
            cfg.loot = Some(LootConfig {
                rate_mult: 1.0,
                on_victory: "chest".to_string(),
                tables,
                rewards,
            });
        }
        cfg
    }

    #[test]
    fn dictionary_covers_every_metric_in_declaration_order() {
        let defs = metric_definitions();
        assert_eq!(defs.len(), MetricKey::ALL.len(), "每个内置指标恰一条");
        let want: Vec<&str> = MetricKey::ALL.iter().map(|key| key.name()).collect();
        assert_eq!(
            defs.iter().map(|d| d.id).collect::<Vec<_>>(),
            want,
            "字典顺序 = MetricKey::ALL 声明序(与 CSV 列序、KPI 白名单同序)"
        );
        // Every id round-trips through parse back to the same enum item (no
        // alias ambiguity)
        for (def, key) in defs.iter().zip(MetricKey::ALL.iter()) {
            assert_eq!(MetricKey::parse(def.id), Some(*key), "id 与枚举项一一对应");
        }
    }

    #[test]
    fn ratio_metrics_are_the_percent_metrics() {
        let defs = metric_definitions();
        let ratio_ids: Vec<&str> = defs
            .iter()
            .filter(|d| d.kind == MetricKind::Ratio)
            .map(|d| d.id)
            .collect();
        assert_eq!(
            ratio_ids,
            vec!["retention_d7", "retention_d3", "win_rate", "churn_rate"],
            "比例口径 = 四个比率指标(×100 只发生在显示层)"
        );
        let value_ids: Vec<&str> = defs
            .iter()
            .filter(|d| d.kind == MetricKind::Value)
            .map(|d| d.id)
            .collect();
        assert_eq!(
            value_ids,
            vec![
                "gold_per_player",
                "power_p50",
                "gacha_pulls_to_hit",
                "loot_gold_per_player"
            ],
            "绝对量口径 = 四个绝对量指标(不换算)"
        );
    }

    #[test]
    fn optional_flags_match_the_kernels_unavailable_shapes() {
        let defs = metric_definitions();
        let optional_ids: Vec<&str> = defs.iter().filter(|d| d.optional).map(|d| d.id).collect();
        assert_eq!(
            optional_ids,
            vec![
                "retention_d7",
                "retention_d3",
                "gacha_pulls_to_hit",
                "loot_gold_per_player"
            ],
            "可空 = 天数门槛或结构依赖的四个指标(power_p50 总有 day 1 快照)"
        );
    }

    #[test]
    fn dictionary_gates_agree_with_kernel_reasons() {
        // Config matrix: days 2/3/7 × gacha/loot each two states — enough to
        // cover every gate branch
        for days in [2u32, 3, 7] {
            for gacha in [true, false] {
                for loot in [true, false] {
                    let cfg = cfg(days, gacha, loot);
                    for key in MetricKey::ALL {
                        let def = definition(key);
                        let gated = is_gated(&def, &cfg);
                        let id = def.id;
                        assert_eq!(
                            gated,
                            key.unavailable_reason(&cfg).is_some(),
                            "门槛判定必须与内核原文原因一致:id={id} days={days} gacha={gacha} loot={loot}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn reason_text_carries_the_dictionary_thresholds() {
        // The day-gate reason text must name the id and threshold, matching
        // the dictionary fields
        for (key, days_required) in [
            (MetricKey::RetentionD7, 7u32),
            (MetricKey::RetentionD3, 3u32),
        ] {
            let cfg = cfg(1, false, false);
            let reason = key
                .unavailable_reason(&cfg)
                .expect("1 天配置下 d3/d7 必不可用");
            let def = definition(key);
            assert_eq!(def.days_required, days_required, "字典阈值 = 门槛语义");
            assert!(reason.starts_with(def.id), "原因要点名内核 ID");
            assert!(
                reason.contains(&format!("days ≥ {days_required}")),
                "原因要点名阈值"
            );
        }
        let gacha = cfg(7, false, false);
        assert_eq!(
            MetricKey::GachaPullsToHit.unavailable_reason(&gacha),
            Some("gacha_pulls_to_hit 需要 model.gacha 配置,当前未配置"),
            "结构依赖原因逐字稳定(前端词典按前缀归类)"
        );
        let loot = cfg(7, true, false);
        assert_eq!(
            MetricKey::LootGoldPerPlayer.unavailable_reason(&loot),
            Some("loot_gold_per_player 需要 model.loot 配置,当前未配置"),
        );
        // All gates pass: everything available
        let full = cfg(7, true, true);
        assert!(MetricKey::ALL
            .iter()
            .all(|k| (*k).unavailable_reason(&full).is_none()));
    }

    #[test]
    fn power_p50_needs_at_least_the_day_one_snapshot() {
        // Rationale for optional=false: snapshots only land on SNAPSHOT_DAYS,
        // and day 1 is always among them
        assert!(SNAPSHOT_DAYS.contains(&1u32), "day 1 必须在快照日集合内");
        let def = definition(MetricKey::PowerP50Final);
        assert!(
            !def.optional && def.days_required == 0,
            "power_p50 无不可用情形(任何合法天数都至少有一次快照)"
        );
    }

    #[test]
    fn dictionary_version_is_recorded() {
        assert_eq!(METRIC_DICT_VERSION, "1");
    }
}
