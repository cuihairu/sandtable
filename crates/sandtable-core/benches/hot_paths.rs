//! Fine-grained hot-path benches (docs 19 "performance guard"): criterion
//! covers the hot paths the docs call out — formula evaluation / keyed RNG
//! derivation / combat resolution / the full event loop (including online
//! aggregation). Run (repo root): `cargo bench -p sandtable-core`; see docs
//! 19 for interpretation and the regression convention. **Not part of the
//! regular CI gate** (slow, and shared-runner noise is large); triggered
//! manually, locally.

use std::hint::black_box;

use criterion::{criterion_group, criterion_main, Criterion};
use sandtable_core::config::SimConfig;
use sandtable_core::formula::{compile, XP_NEEDED_VARS};
use sandtable_core::rng::{derive_u64, DayRng, Purpose};
use sandtable_core::sim;
use sandtable_core::systems::combat::{monster_of, settle_battle};

/// Full-run benchmark scale: same convention as the case KPI anchor (200
/// players × 30 days × 1 replicate), tens of milliseconds per release run —
/// large enough to average out scheduling noise, small enough to finish a
/// whole round.
fn small_cfg() -> SimConfig {
    SimConfig {
        players: 200,
        days: 30,
        ..Default::default()
    }
}

pub fn bench_formula_eval(c: &mut Criterion) {
    let src = SimConfig::default().formulas.xp_needed;
    let formula = compile(&src, XP_NEEDED_VARS).expect("默认公式编译失败");
    // env order = XP_NEEDED_VARS:[level, xp_base, xp_pow]
    let env = [12.0, 15.0, 2.0];
    c.bench_function("formula_eval_xp_needed", |b| {
        b.iter(|| black_box(formula.eval(black_box(&env))))
    });
}

pub fn bench_rng_derive(c: &mut Criterion) {
    c.bench_function("rng_derive_u64", |b| {
        b.iter(|| {
            black_box(derive_u64(
                black_box(12345),
                black_box(42),
                black_box(7),
                black_box(3),
                black_box(Purpose::CombatHit),
            ))
        })
    });
}

pub fn bench_settle_battle(c: &mut Criterion) {
    let cfg = SimConfig::default();
    let monster = monster_of(&cfg, 2);
    let mut rng = DayRng::new(999, 7, 5);
    c.bench_function("combat_settle_battle", |b| {
        b.iter(|| {
            black_box(settle_battle(
                black_box(120),
                black_box(40),
                black_box(600),
                black_box(&monster),
                black_box(&mut rng),
                black_box(3),
                black_box(&cfg),
            ))
        })
    });
}

pub fn bench_sim_pipeline(c: &mut Criterion) {
    let cfg = small_cfg();
    c.bench_function("sim_pipeline_200x30", |b| {
        b.iter(|| black_box(sim::run(black_box(&cfg), black_box(1))))
    });
}

criterion_group!(
    name = hot_paths;
    config = Criterion::default();
    targets = bench_formula_eval,
        bench_rng_derive,
        bench_settle_battle,
        bench_sim_pipeline
);
criterion_main!(hot_paths);
