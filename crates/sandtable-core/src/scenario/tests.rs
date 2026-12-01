use super::file::parse_duration;
use super::*;
use crate::config::config_hash;
use crate::config::{SimConfig, WarriorConfig};
use crate::optimize::Direction;
use crate::sweep::{SweepMode, TargetKind};

const FULL: &str = include_str!("../../tests/fixtures/scenario_full.yaml");

#[test]
fn key_order_and_comments_do_not_affect_hash() {
    let a = load_str(FULL).unwrap();
    // same config: key order shuffled + different comments and whitespace
    let b = load_str(
        r#"# 注释在前
model:
  churn: {stall_days: 2, p_stall: 0.05, p_base: 0.003}
  warrior: {hp: 1000, defense: 80, attack: 100}
scenario:
  seed: 12345
  population_mix: {casual: 0.6, core: 0.3, whale: 0.1}
  duration: "30d"
  population: 10000
schema_version: "1"
"#,
    )
    .unwrap();
    assert_eq!(config_hash(&a), config_hash(&b));
}

#[test]
fn full_template_equals_default() {
    let cfg = load_str(FULL).unwrap();
    assert_eq!(config_hash(&cfg), config_hash(&SimConfig::default()));
}

#[test]
fn partial_override_rest_defaults() {
    let cfg = load_str(
        r#"schema_version: "1"
scenario:
  population: 500
model:
  churn:
    p_stall: 0.2
  warrior:
    attack: 90
"#,
    )
    .unwrap();
    assert_eq!(cfg.players, 500);
    assert_eq!(cfg.days, 30);
    assert_eq!(cfg.churn.p_stall, 0.2);
    assert_eq!(cfg.churn.p_base, SimConfig::default().churn.p_base);
    // warrior partial override: when only attack is given, defense / hp fall
    // back to defaults and must not be zeroed (example_yaml promises "omitting
    // any section or field falls back to defaults")
    assert_eq!(cfg.warrior.attack, 90);
    assert_eq!(cfg.warrior.defense, SimConfig::default().warrior.defense);
    assert_eq!(cfg.warrior.hp, SimConfig::default().warrior.hp);
}

#[test]
fn warrior_default_is_single_sourced() {
    // WarriorConfig::Default once derived to all zeros, forking from
    // SimConfig::default()'s 100/80/1000; with a partially overridden
    // section the sibling fields were silently zeroed. Lock single-sourcing
    // here.
    let d = SimConfig::default();
    let w = WarriorConfig::default();
    assert_eq!((w.attack, w.defense, w.hp), (100, 80, 1000));
    assert_eq!(
        (w.attack, w.defense, w.hp),
        (d.warrior.attack, d.warrior.defense, d.warrior.hp)
    );
}

#[test]
fn missing_schema_version_rejected() {
    let err = load_str("scenario:\n  population: 10\n").unwrap_err();
    assert!(err.to_string().contains("schema_version"));
}

#[test]
fn load_config_accepts_experiment_sections() {
    // the validation channel accepts experiment YAML: after extracting the
    // sweep / optimize sections, the base config is validated under the same
    // convention
    let cfg = load_config_str(
        r#"schema_version: "1"
scenario: {population: 40, duration: "3d", seed: 7}
model:
  warrior:
    attack: 100
sweep:
  mode: grid
  replicates: 2
  parameters:
    model.warrior.attack: {min: 90, max: 110, step: 10}
  targets:
    - {metric: win_rate, min: 0.0, max: 1.0, kind: hard}
"#,
    )
    .unwrap();
    assert_eq!(cfg.players, 40);
    assert_eq!(cfg.days, 3);
    // field-by-field equivalent to loading the same base config directly
    // (config_hash shares its source)
    let base = load_str(
        r#"schema_version: "1"
scenario: {population: 40, duration: "3d", seed: 7}
model:
  warrior:
    attack: 100
"#,
    )
    .unwrap();
    assert_eq!(
        crate::config::config_hash(&cfg),
        crate::config::config_hash(&base),
        "实验节不进配置身份"
    );
}

#[test]
fn load_config_still_rejects_unknown_params() {
    // the sweep section is extracted wholesale; illegal paths inside it are
    // reported by load_experiment_str, this channel lets them through
    load_config_str(
        r#"schema_version: "1"
scenario: {population: 40, duration: "3d", seed: 7}
model:
  warrior:
    attack: 100
sweep:
  parameters:
    model.warrior.atk: {min: 1, max: 2, step: 1}
"#,
    )
    .unwrap();
    // unknown top-level keys in the base tree are still rejected (the
    // validation channel does not accept just anything)
    let err = load_config_str(
        r#"schema_version: "1"
scenario: {population: 40, duration: "3d", seed: 7}
extra: {a: 1}
"#,
    )
    .unwrap_err();
    assert!(err.to_string().contains("extra"), "{}", err);
}

#[test]
fn duration_formats() {
    assert_eq!(parse_duration("30d").unwrap(), 30);
    assert!(parse_duration("30").is_err());
    assert!(parse_duration("1w").is_err());
    assert!(parse_duration("0d").is_err());
}

#[test]
fn mix_invalid_value_rejected() {
    let err = load_str(
        r#"schema_version: "1"
scenario:
  population_mix: {casual: -0.1, core: 0.3, whale: 0.1}
"#,
    )
    .unwrap_err();
    assert!(err.to_string().contains("population_mix"));
    let err = load_str(
        r#"schema_version: "1"
scenario:
  population_mix: {casual: 0, core: 0, whale: 0}
"#,
    )
    .unwrap_err();
    assert!(err.to_string().contains("population_mix"));
}

#[test]
fn behavior_named_cohort_overrides() {
    let cfg = load_str(
        r#"schema_version: "1"
model:
  behavior:
    whale:
      sessions_int: 8
"#,
    )
    .unwrap();
    assert_eq!(cfg.behavior.whale.sessions_int, 8);
    assert_eq!(cfg.behavior.casual.sessions_int, 1);
    assert_eq!(
        cfg.behavior.whale.p_dungeon,
        SimConfig::default().behavior.whale.p_dungeon
    );
}

/// Formula slot: a YAML override enters the config; an invalid expression
/// reports the slot name at load time (validate).
#[test]
fn formula_override_and_invalid_rejected() {
    let cfg = load_str(
        r#"schema_version: "1"
model:
  formulas:
    xp_needed: "level * 10"
"#,
    )
    .unwrap();
    assert_eq!(cfg.formulas.xp_needed, "level * 10");
    // unoverridden formula slots stay at their defaults
    let d = SimConfig::default();
    assert_eq!(d.formulas.xp_needed, "xp_base * level ^ xp_pow");

    let err = load_str(
        r#"schema_version: "1"
model:
  formulas:
    xp_needed: "xp_base * level ^"
"#,
    )
    .unwrap_err();
    let msg = err.to_string();
    assert!(msg.contains("formulas.xp_needed"), "{msg}");

    // variables outside the whitelist also error at load time
    let err = load_str(
        r#"schema_version: "1"
model:
  formulas:
    xp_needed: "xp_base * atk"
"#,
    )
    .unwrap_err();
    let msg = err.to_string();
    assert!(msg.contains("atk") && msg.contains("未知变量"), "{msg}");
}

/// The init template itself must be a valid scenario (the default-value
/// template runs as-is).
#[test]
fn example_templates_load() {
    let cfg = load_str(&example_yaml()).unwrap();
    assert_eq!(config_hash(&cfg), config_hash(&SimConfig::default()));
}

/// Legacy field reward_growth (doc ch. 21 friction #2, pre-split form): on
/// load it fills both new fields gold / xp (old config semantics unchanged);
/// explicitly given new fields take precedence; the legacy field does not
/// enter the registry numeric channel.
#[test]
fn legacy_reward_growth_maps_two_rates() {
    let cfg = load_str(
        r#"schema_version: "1"
model:
  dungeon:
    reward_growth: 1.31
"#,
    )
    .unwrap();
    assert_eq!(cfg.dungeon.reward_gold_growth, 1.31);
    assert_eq!(cfg.dungeon.reward_xp_growth, 1.31);

    let cfg = load_str(
        r#"schema_version: "1"
model:
  dungeon:
    reward_growth: 1.31
    reward_gold_growth: 1.26
"#,
    )
    .unwrap();
    assert_eq!(cfg.dungeon.reward_gold_growth, 1.26);
    assert_eq!(cfg.dungeon.reward_xp_growth, 1.31);

    assert!(crate::registry::lookup("model.dungeon.reward_growth").is_none());
}

/// Tier array (doc ch. 21 friction #3): overrides geometry cell by cell;
/// missing outputs fall back to geometry; the tier count and array length
/// must match and hp must be positive.
#[test]
fn tier_table_override_and_validation() {
    let yaml = |tiers: u32| {
        format!(
            r#"schema_version: "1"
model:
  dungeon:
    tiers: {tiers}
    reward_gold: 100
    reward_gold_growth: 1.5
    tier_table:
      - {{hp: 100, attack: 50, defense: 10}}
      - {{hp: 200, attack: 60, defense: 20, gold: 999}}
"#
        )
    };
    let cfg = load_str(&yaml(2)).unwrap();
    let m0 = crate::systems::combat::monster_of(&cfg, 0);
    let m1 = crate::systems::combat::monster_of(&cfg, 1);
    assert_eq!((m0.hp, m0.attack, m0.defense), (100, 50, 10));
    assert_eq!((m1.hp, m1.attack, m1.defense), (200, 60, 20));
    // missing outputs fall back to geometry; explicit rows take table values
    assert_eq!(m0.gold, 100);
    assert_eq!(m1.gold, 999);
    // Out-of-range table indices fall back to geometry (defensive; validate
    // already guarantees table length == tiers). Fallback formula =
    // m_hp · tier_growth^tier; the expected value reads the default
    // parameters from the loaded config and applies the same formula (since
    // 62e1185 the defaults changed m_hp 300→250 and tier_growth 1.5→1.3,
    // and hardcoding old defaults would break again on the next retune) —
    // what is asserted is the "fallback grows geometrically" contract
    // itself.
    let m5 = crate::systems::combat::monster_of(&cfg, 5);
    let g5 = cfg.dungeon.tier_growth.powi(5);
    assert_eq!(m5.hp, (cfg.dungeon.m_hp as f64 * g5) as i64);

    let err = load_str(&yaml(8)).unwrap_err();
    assert!(err.to_string().contains("tier_table"), "{err}");

    let err = load_str(
        r#"schema_version: "1"
model:
  dungeon:
    tiers: 1
    tier_table:
      - {hp: 0, attack: 50, defense: 10}
"#,
    )
    .unwrap_err();
    assert!(err.to_string().contains("hp"), "{err}");
}

/// Loot surface (doc ch. 24 R1): settlement is wired into the simulation
/// (loot_gold_per_player and other metrics), and YAML with loot configured
/// loads normally (a comment once claimed "not wired in, rejected", the
/// opposite of reality; corrected by I-033); when unconfigured it is None
/// (absent from the canonical JSON). Contract changes are in the docs/review
/// remediation record.
#[test]
fn loot_yaml_roundtrip() {
    // loot configured (with on_victory / rewards): settlement is wired in,
    // loading passes
    let cfg = load_str(
        r#"schema_version: "1"
scenario:
  population: 100
  duration: "3d"
model:
  loot:
    rate_mult: 1.5
    on_victory: chest
    tables:
      chest:
        weights:
          gold_small: 70
          gold_mid: 25
          xp_charm: 5
      bag:
        weights:
          coin: 99
          charm: 1
    rewards:
      gold_small: { gold: 10, xp: 0 }
      gold_mid: { gold: 50, xp: 0 }
      xp_charm: { gold: 0, xp: 20 }
      coin: { gold: 1, xp: 0 }
      charm: { gold: 0, xp: 1 }
"#,
    )
    .expect("loot 配置应可加载(结算已接入)");
    let loot = cfg.loot.as_ref().expect("loot 应被保留(不得静默丢弃)");
    assert!((loot.rate_mult - 1.5).abs() < 1e-12);
    assert_eq!(loot.on_victory, "chest");
    assert_eq!(loot.tables.len(), 2);
    let chest = &loot.tables["chest"];
    assert_eq!(chest.weights.len(), 3);
    assert_eq!(chest.weights["gold_small"], 70.0);
    assert_eq!(chest.weights["gold_mid"], 25.0);
    assert_eq!(chest.weights["xp_charm"], 5.0);
    assert_eq!(loot.tables["bag"].weights["charm"], 1.0);
    assert_eq!(loot.rewards["gold_mid"].gold, 50);
    assert_eq!(loot.rewards["xp_charm"].xp, 20);
    // the numeric channel reopened along with settlement: rate_mult is
    // readable and writable (param-table export / merge / sweep numeric axis
    // restore this slot; test-first then code, see the design doc)
    assert!(
        (crate::registry::read_numeric(&cfg, "model.loot.rate_mult").unwrap() - 1.5).abs() < 1e-12
    );
    let mut cfg2 = cfg.clone();
    crate::registry::apply_numeric(&mut cfg2, "model.loot.rate_mult", 2.0)
        .expect("通道重开,应可写");

    // loot unconfigured → None
    let plain = load_str(
        r#"schema_version: "1"
scenario:
  population: 100
  duration: "3d"
"#,
    )
    .unwrap();
    assert!(plain.loot.is_none());

    // bad weights (all zero) error at load time
    let err = load_str(
        r#"schema_version: "1"
scenario:
  population: 100
  duration: "3d"
model:
  loot:
    tables:
      bad:
        weights:
          a: 0
"#,
    )
    .unwrap_err();
    assert!(err.to_string().contains("权重"), "{err}");
}

/// Gacha surface (doc ch. 24 R2): model.gacha YAML enters cfg with all
/// four pity parameters preserved intact; when unconfigured it is None;
/// base_rate is readable/writable through the numeric channel (mirror
/// convention).
#[test]
fn gacha_yaml_roundtrip() {
    let cfg = load_str(
        r#"schema_version: "1"
scenario:
  population: 100
  duration: "3d"
model:
  gacha:
    base_rate: 0.02
    pity_hard: 50
    pity_soft_start: 40
    pity_soft_step: 0.05
"#,
    )
    .unwrap();
    let g = cfg.gacha.as_ref().expect("gacha 应被加载(不得静默丢弃)");
    assert_eq!(g.base_rate, 0.02);
    assert_eq!(g.pity_hard, 50);
    assert_eq!(g.pity_soft_start, 40);
    assert_eq!(g.pity_soft_step, 0.05);
    // numeric-channel read/write (mirror convention)
    assert_eq!(
        crate::registry::read_numeric(&cfg, "model.gacha.pity_hard").unwrap(),
        50.0
    );
    let mut cfg2 = cfg.clone();
    crate::registry::apply_numeric(&mut cfg2, "model.gacha.pity_hard", 90.0).unwrap();
    assert_eq!(cfg2.gacha.as_ref().unwrap().pity_hard, 90);
    // a scenario without gacha still allows apply (slot get_or_insert)
    crate::registry::apply_numeric(&mut cfg2, "model.gacha.pity_soft_start", 70.0).unwrap();
    assert_eq!(cfg2.gacha.as_ref().unwrap().pity_soft_start, 70);

    // gacha unconfigured → None; the numeric slot reads the default
    let plain = load_str(
        r#"schema_version: "1"
scenario:
  population: 100
  duration: "3d"
"#,
    )
    .unwrap();
    assert!(plain.gacha.is_none());
    assert_eq!(
        crate::registry::read_numeric(&plain, "model.gacha.base_rate").unwrap(),
        0.02
    );

    // base_rate ≤ 0 errors at load time (prevents a never-terminating pull
    // loop)
    let err = load_str(
        r#"schema_version: "1"
scenario:
  population: 100
  duration: "3d"
model:
  gacha:
    base_rate: 0
"#,
    )
    .unwrap_err();
    assert!(err.to_string().contains("base_rate"), "{err}");
}

/// Experiment file (docs 10/12): scenario + model + sweep all present; the
/// sweep section does not enter the registry tree validation, but its
/// parameter paths are checked against the registry by spec validation.
#[test]
fn experiment_full_sections_grid_and_overrides() {
    let (cfg, spec) = load_experiment_str(
        r#"schema_version: "1"
scenario:
  population: 200
  duration: "10d"
model:
  warrior: {attack: 100, defense: 80, hp: 1000}
sweep:
  replicates: 2
  parameters:
    model.warrior.attack: {min: 90, max: 110, step: 10}
  targets:
    - metric: win_rate
      min: 0.3
      max: 0.9
"#,
    )
    .unwrap();
    assert_eq!(cfg.players, 200);
    assert_eq!(cfg.warrior.attack, 100);
    assert_eq!(spec.replicates, 2);
    assert_eq!(spec.parameters.len(), 1);
    assert_eq!(spec.targets.len(), 1);
    assert_eq!(spec.targets[0].kind, TargetKind::Hard);
    let cands = spec.plan(cfg.base_seed).unwrap();
    assert_eq!(cands.len(), 3);
    assert_eq!(cands[0]["model.warrior.attack"], 90.0);
    assert_eq!(cands[2]["model.warrior.attack"], 110.0);
}

#[test]
fn experiment_missing_sweep_rejected() {
    let e =
        load_experiment_str("schema_version: \"1\"\nscenario:\n  population: 100\n").unwrap_err();
    assert!(e.to_string().contains("sweep"), "{e}");
}

/// Target-availability precheck (audit remediation P1): with insufficient
/// days retention_d7 has no value, so loading errors out rather than being
/// silently skipped in run_candidate.
#[test]
fn experiment_unavailable_target_rejected_at_load() {
    let e = load_experiment_str(
        r#"schema_version: "1"
scenario:
  population: 200
  duration: "5d"
sweep:
  replicates: 2
  parameters:
    model.warrior.attack: {min: 90, max: 110, step: 10}
  targets:
    - metric: retention_d7
      min: 0.5
"#,
    )
    .unwrap_err();
    assert!(e.to_string().contains("retention_d7"), "{e}");

    // gacha metric: also errors at load time when model.gacha is
    // unconfigured
    let e = load_optimize_str(
        r#"schema_version: "1"
scenario:
  population: 200
  duration: "30d"
optimize:
  mode: evolutionary
  population: 6
  generations: 2
  replicates: 2
  parameters:
    model.warrior.attack: {min: 90, max: 110, step: 10}
  objective:
    metric: gacha_pulls_to_hit
"#,
    )
    .unwrap_err();
    assert!(e.to_string().contains("gacha_pulls_to_hit"), "{e}");
}

/// Optimization experiment (docs ch. 12 automatic optimization): scenario
/// + model + optimize sections; field defaults and the objective direction
///
/// defaulting to maximize; mutually exclusive with the sweep section.
#[test]
fn experiment_optimize_section_exclusive() {
    let (cfg, spec) = load_optimize_str(
        r#"schema_version: "1"
scenario:
  population: 200
  duration: "10d"
model:
  warrior: {attack: 100, defense: 80, hp: 1000}
optimize:
  mode: evolutionary
  population: 6
  generations: 4
  replicates: 2
  parameters:
    model.warrior.attack: {min: 90, max: 110, step: 10}
  targets:
    - metric: churn_rate
      max: 0.3
  objective:
    metric: power_p50
"#,
    )
    .unwrap();
    assert_eq!(cfg.players, 200);
    assert_eq!(spec.population, 6);
    assert_eq!(spec.generations, 4);
    assert_eq!(spec.replicates, 2);
    assert_eq!(spec.parameters.len(), 1);
    assert_eq!(spec.targets.len(), 1);
    // defaults: elite 2 / mutation 0.3 / 0.2 / direction maximize
    assert_eq!(spec.elite, 2);
    assert_eq!(spec.mutation_rate, 0.3);
    assert_eq!(spec.mutation_scale, 0.2);
    let obj = spec.objective.unwrap();
    assert_eq!(obj.direction, Direction::Maximize);

    // mutually exclusive with the sweep section (both directions report)
    let both = r#"schema_version: "1"
sweep:
  parameters:
    model.warrior.attack: {min: 90, max: 110, step: 10}
optimize:
  parameters:
    model.warrior.attack: {min: 90, max: 110, step: 10}
"#;
    let e = load_experiment_str(both).unwrap_err();
    assert!(e.to_string().contains("互斥"), "{e}");
    let e = load_optimize_str(both).unwrap_err();
    assert!(e.to_string().contains("互斥"), "{e}");

    // missing optimize section errors
    let e = load_optimize_str("schema_version: \"1\"\nscenario:\n  population: 100\n").unwrap_err();
    assert!(e.to_string().contains("optimize"), "{e}");

    // an unknown metric errors and lists the options
    let e = load_optimize_str(
        r#"schema_version: "1"
optimize:
  parameters:
    model.warrior.attack: {min: 90, max: 110, step: 10}
  objective:
    metric: dps
"#,
    )
    .unwrap_err();
    assert!(e.to_string().contains("optimize.objective"), "{e}");
}

#[test]
fn experiment_unknown_path_suggests() {
    let e = load_experiment_str(
        r#"schema_version: "1"
sweep:
  parameters:
    model.warrior.atk: {min: 90, max: 110, step: 10}
"#,
    )
    .unwrap_err();
    assert!(
        e.to_string().contains("model.warrior.atk") && e.to_string().contains("attack"),
        "{e}"
    );
}

#[test]
fn experiment_unknown_metric_lists_options() {
    let e = load_experiment_str(
        r#"schema_version: "1"
sweep:
  parameters:
    model.warrior.attack: {min: 90, max: 110, step: 10}
  targets:
    - metric: dps
      min: 0.3
"#,
    )
    .unwrap_err();
    let msg = e.to_string();
    assert!(msg.contains("dps") && msg.contains("win_rate"), "{msg}");
}

#[test]
fn experiment_random_mode_defaults_and_override() {
    let (_, spec) = load_experiment_str(
        r#"schema_version: "1"
sweep:
  mode: random
  samples: 9
  parameters:
    model.warrior.attack: {min: 90, max: 110, step: 1}
"#,
    )
    .unwrap();
    assert_eq!(spec.mode, SweepMode::Random);
    assert_eq!(spec.replicates, 5, "缺省复跑数 5(文档 11 章)");
    assert_eq!(spec.plan(7).unwrap().len(), 9);
}

/// Shape errors inside the sweep section (missing min/max/step) must
/// report clearly and must not bleed into scenario/model error messages.
#[test]
fn experiment_range_missing_step_rejected() {
    let e = load_experiment_str(
        r#"schema_version: "1"
sweep:
  parameters:
    model.warrior.attack: {min: 90, max: 110}
"#,
    )
    .unwrap_err();
    assert!(
        e.to_string().contains("sweep 节解析失败") || e.to_string().contains("step"),
        "{e}"
    );
}
