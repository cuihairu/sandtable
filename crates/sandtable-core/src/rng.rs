//! Keyed randomness (doc ch. 06).
//!
//! Random values do not come from an "individually advanced stream"; they
//! are derived directly from a key:
//!
//! ```text
//! key = (seed, actor_id, day, event_index, purpose)
//! ```
//!
//! Derivation is a pure function, independent of call order: when a
//! parameter change makes some battle last a different number of rounds,
//! later battles still use their own (day, battle index) keys and never
//! shift — the foundation of Common Random Numbers (comparable A/B random
//! paths).
//!
//! Implemented as a SplitMix64 chain of mixes: each key component is folded
//! in turn, outputting a u64. No shared state, naturally parallel-safe,
//! locally replayable per key.

use crate::Error;

/// Draw purposes, centrally registered to prevent same-name-different-meaning
/// collisions (doc ch. 06 forbidden list).
///
/// Variants may only be **appended** at the end: a new purpose must not
/// change existing numbers, or every old key changes and golden snapshots
/// and A/B comparable random paths break together (doc ch. 06 / 24).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Purpose {
    /// Behavior decisions: session count, action selection
    Behavior = 0,
    /// Combat hit rolls (shared by players and monsters, ordered by
    /// event_index)
    CombatHit = 1,
    /// Combat damage variance
    CombatDamage = 2,
    /// Loot: weighted drop-table draws (doc ch. 24 R1)
    Loot = 3,
    /// Churn decision
    Churn = 4,
    /// Initial cohorting (only for day=0 initialization)
    Cohort = 5,
    /// Shuffling / sampling without replacement (doc ch. 24 R1: Fisher–
    /// Yates, partial shuffle, and A-Res share one stream; the distribution
    /// test bench's sampling stream also goes here — neither enters the
    /// simulation path, kept separate from the simulation key space)
    Shuffle = 6,
    /// Gacha hit rolls (doc ch. 24 R2): pity state-machine draws. The pity
    /// counter is actor-deterministic state and stays out of the key;
    /// changing pity parameters does not move keys, preserving CRN.
    Gacha = 7,
    /// Normal sampling (doc ch. 24 R3): Box–Muller, one logical draw
    /// consumes two uniforms (counter +2); changing μ/σ only changes the
    /// transform, not the key — the double-consume key stays stable.
    Normal = 8,
    /// Gacha "featured/UP card" roll (doc ch. 24 R2, rate-up layer): separate
    /// from the 5★ hit stream ([`Purpose::Gacha`]); the 5★ stream without a
    /// rate-up config stays byte-for-byte unchanged (CRN comparable).
    GachaFeatured = 9,
}

pub const PURPOSE_COUNT: usize = 10;

/// Single u64 key derivation: SplitMix64 finalizer.
fn mix(mut x: u64) -> u64 {
    x = x.wrapping_mul(0xff51afd7ed558ccd);
    x ^= x >> 33;
    x = x.wrapping_mul(0xc4ceb9fe1a85ec53);
    x ^= x >> 33;
    x
}

/// Derive one u64 from a key. Pure function.
pub fn derive_u64(seed: u64, actor_id: u64, day: u32, event_index: u32, purpose: Purpose) -> u64 {
    let mut h = seed ^ 0x9e37_79b9_7f4a_7c15;
    h = mix(h ^ actor_id.wrapping_mul(0x100_0000_01b3));
    h = mix(h ^ (((day as u64) << 32) | event_index as u64));
    h = mix(h ^ (purpose as u64).wrapping_mul(0xff51_afd7_ed55_8ccd));
    h
}

/// Box–Muller transform (pure function, reused by [`DayRng::normal`] and
/// tests): u1 sets the magnitude (radius), u2 the direction (angle);
/// `u1 ≤ 0` clamps to `f64::MIN_POSITIVE`.
pub fn box_muller(u1: f64, u2: f64, mu: f64, sigma: f64) -> f64 {
    let u1 = u1.max(f64::MIN_POSITIVE);
    mu + sigma.abs() * (-2.0 * u1.ln()).sqrt() * (std::f64::consts::TAU * u2).cos()
}

/// Handle to one drawn random value, offering common distributions.
#[derive(Debug, Clone, Copy)]
pub struct Draw(u64);

impl Draw {
    pub fn u64(self) -> u64 {
        self.0
    }

    /// Uniform float over [0, 1) (53-bit precision).
    pub fn f64(self) -> f64 {
        (self.0 >> 11) as f64 * (1.0 / (1u64 << 53) as f64)
    }

    /// Return true with probability p. Out-of-range p is clamped
    /// (0.0 → false, ≥1.0 → true).
    pub fn chance(self, p: f64) -> bool {
        if p <= 0.0 {
            false
        } else if p >= 1.0 {
            true
        } else {
            self.f64() < p
        }
    }

    /// Uniform integer over the closed interval [lo, hi]. Returns lo when
    /// hi < lo.
    pub fn range_i64(self, lo: i64, hi: i64) -> i64 {
        if hi <= lo {
            return lo;
        }
        let span = (hi - lo + 1) as u64;
        lo + (self.0 % span) as i64
    }
}

/// Weighted table (doc ch. 24 R1): weights → CDF prefix sums, **compiled at
/// load time**, zero strings at runtime.
///
/// A draw = one [0,1) uniform + binary search over the CDF, O(log n). A
/// linear roulette scan is the naive implementation; the alias method
/// (Walker 1977; Vose 1991) is a hot-path optimization to enable only when
/// single-day references reach the millions — readability comes first.
///
/// Zero-weight entries are never selected: the strict-less-than comparison
/// keeps them from tying with neighbors sharing the same prefix.
#[derive(Debug, Clone)]
pub struct WeightedTable {
    /// Entry names (input order; the YAML side already guarantees a
    /// deterministic order via BTreeMap)
    names: Vec<String>,
    /// CDF prefix sums; the last entry = total weight (non-decreasing)
    cums: Vec<f64>,
    /// Total weight
    total: f64,
}

impl WeightedTable {
    /// Compile and validate a weight table: non-empty table, non-empty
    /// names, finite non-negative weights, at least one positive entry.
    pub fn from_weights(weights: &[(String, f64)]) -> Result<Self, Error> {
        if weights.is_empty() {
            return Err(Error::Config("加权表不能为空".into()));
        }
        let mut names = Vec::with_capacity(weights.len());
        let mut cums = Vec::with_capacity(weights.len());
        let mut total = 0.0;
        for (name, w) in weights {
            if name.is_empty() {
                return Err(Error::Config("加权表项名不能为空".into()));
            }
            if !w.is_finite() || *w < 0.0 {
                return Err(Error::Config(format!(
                    "加权表权重必须为有限非负数({name}: {w})"
                )));
            }
            total += w;
            cums.push(total);
            names.push(name.clone());
        }
        if total <= 0.0 {
            return Err(Error::Config("加权表至少一项权重为正".into()));
        }
        // If the weight sum overflows to inf (e.g. two 1e308 entries, each
        // individually finite and valid), pick's target = u·inf would push
        // partition_point out of bounds — rejected at load time
        if !total.is_finite() {
            return Err(Error::Config(
                "加权表权重总和必须为有限数(单项有限但总和溢出)".into(),
            ));
        }
        Ok(Self { names, cums, total })
    }

    pub fn names(&self) -> &[String] {
        &self.names
    }

    pub fn len(&self) -> usize {
        self.names.len()
    }

    pub fn is_empty(&self) -> bool {
        self.names.is_empty()
    }

    /// Weight of entry i (derived by CDF differencing, not stored).
    pub fn weight(&self, i: usize) -> f64 {
        let s = if i == 0 { 0.0 } else { self.cums[i - 1] };
        self.cums[i] - s
    }

    /// Normalized probabilities (for expected counts in distribution tests):
    /// sums to 1.
    pub fn probabilities(&self) -> Vec<f64> {
        (0..self.names.len())
            .map(|i| self.weight(i) / self.total)
            .collect()
    }

    /// One draw → entry index.
    ///
    /// Out-of-bounds fix at the root (2026-11-12 audit remediation P1): with
    /// `u = 1-2^-53`, `fl(u·total)` can land exactly on total — the condition
    /// is `total - u·total ≈ 2^-53·total` being less than half an ULP of
    /// total, i.e. total's magnitude near the smallest normal/subnormal
    /// (1e-308, 1e-323, etc.; at ordinary magnitudes the gap far exceeds half
    /// an ULP and rounds to a smaller neighbor). Then the last `cums` entry
    /// ≤ target makes partition_point return len (previously an
    /// out-of-bounds panic). Fall back to the last positive-weight entry —
    /// trailing zero-weight entries tie with the last and cannot be selected,
    /// and load time already guarantees a positive-weight entry exists. The
    /// in-bounds path stays bit-for-bit identical to the existing draw
    /// semantics.
    pub fn pick(&self, draw: Draw) -> usize {
        let target = draw.f64() * self.total;
        let i = self.cums.partition_point(|&c| c <= target);
        if i < self.cums.len() {
            i
        } else {
            self.cums.partition_point(|&c| c < self.total)
        }
    }
}

impl Draw {
    /// Draw an entry from a weighted table (consumes one uniform).
    pub fn weighted(self, table: &WeightedTable) -> usize {
        table.pick(self)
    }
}

/// Per-actor, per-day random number generator.
///
/// `draw(purpose)` advances each purpose's own event_index;
/// `draw_indexed(purpose, i)` takes a value at an explicit index without
/// advancing the counter — combat rounds use the latter: round r of battle
/// k keys on `battle_index * MAX_ROUND_SLOTS + r`, independent of how many
/// rounds earlier battles lasted (doc ch. 06).
///
/// Convention: at most [`MAX_ROUND_SLOTS`] rounds per battle.
pub struct DayRng {
    seed: u64,
    actor_id: u64,
    day: u32,
    counters: [u32; PURPOSE_COUNT],
}

/// Slots one battle occupies in the event_index space (i.e. max rounds).
pub const MAX_ROUND_SLOTS: u32 = 32;

impl DayRng {
    pub fn new(seed: u64, actor_id: u64, day: u32) -> Self {
        Self {
            seed,
            actor_id,
            day,
            counters: [0; PURPOSE_COUNT],
        }
    }

    /// Take the next event index for this purpose and derive from it.
    pub fn draw(&mut self, purpose: Purpose) -> Draw {
        let idx = self.counters[purpose as usize];
        self.counters[purpose as usize] = idx.wrapping_add(1);
        self.draw_indexed(purpose, idx)
    }

    /// Derive at an explicit index without advancing the counter.
    pub fn draw_indexed(&self, purpose: Purpose, event_index: u32) -> Draw {
        Draw(derive_u64(
            self.seed,
            self.actor_id,
            self.day,
            event_index,
            purpose,
        ))
    }

    /// Convenience: draw in purpose order and decide with probability p.
    pub fn chance(&mut self, purpose: Purpose, p: f64) -> bool {
        self.draw(purpose).chance(p)
    }

    /// Convenience: draw once from a weighted table in purpose order
    /// (doc ch. 24 R1).
    pub fn weighted(&mut self, purpose: Purpose, table: &WeightedTable) -> usize {
        self.draw(purpose).weighted(table)
    }

    /// Normal sampling (Box–Muller 1958, doc ch. 24 R3): consumes two keyed
    /// uniforms u1, u2 → `mu + sigma·√(−2 ln u1)·cos(2π u2)`.
    ///
    /// Key discipline: one logical draw consumes two uniforms, counter +2 —
    /// changing μ/σ only changes the transform, not the key (A/B arms stay
    /// comparable on the same keys; `u1 = 0` defended with a
    /// `f64::MIN_POSITIVE` floor, probability 2⁻⁵³). `sigma < 0` and
    /// non-finite `sigma` are the config layer's job; this handles
    /// `sigma.abs()`, and `sigma = 0` degenerates to the constant mu.
    pub fn normal(&mut self, purpose: Purpose, mu: f64, sigma: f64) -> f64 {
        let u1 = self.draw(purpose).f64();
        let u2 = self.draw(purpose).f64();
        box_muller(u1, u2, mu, sigma)
    }

    /// Clamped normal (doc ch. 24 R3): a normal is unbounded; attribute-like
    /// uses must clamp. Clamping is deterministic post-processing — it
    /// consumes no extra draws and does not disturb key stability.
    pub fn normal_clamped(
        &mut self,
        purpose: Purpose,
        mu: f64,
        sigma: f64,
        lo: f64,
        hi: f64,
    ) -> f64 {
        self.normal(purpose, mu, sigma).clamp(lo, hi)
    }

    /// Take n consecutive draws for this purpose, advancing the counter once
    /// (shuffling / sampling without replacement). Only this purpose's
    /// counter moves; other purposes' key spaces are untouched.
    pub fn draw_stream(&mut self, purpose: Purpose, n: usize) -> Vec<Draw> {
        let base = self.counters[purpose as usize];
        self.counters[purpose as usize] = base.wrapping_add(n as u32);
        (0..n as u32)
            .map(|i| {
                Draw(derive_u64(
                    self.seed,
                    self.actor_id,
                    self.day,
                    base.wrapping_add(i),
                    purpose,
                ))
            })
            .collect()
    }

    /// Fisher–Yates shuffle, O(n), consumes n−1 draws (doc ch. 24 R1).
    /// The result depends on input order — the card order IS configuration;
    /// same keys, same shuffle, CRN holds.
    pub fn shuffle<T>(&mut self, purpose: Purpose, xs: &mut [T]) {
        let n = xs.len();
        if n < 2 {
            return;
        }
        let draws = self.draw_stream(purpose, n - 1);
        for i in (1..n).rev() {
            let j = (draws[i - 1].u64() % (i + 1) as u64) as usize;
            xs.swap(i, j);
        }
    }

    /// Uniform sampling without replacement = partial Fisher–Yates on the
    /// first k positions, O(k).
    pub fn sample<T: Clone>(&mut self, purpose: Purpose, xs: &[T], k: usize) -> Vec<T> {
        let m = xs.len().min(k);
        if m == 0 {
            return Vec::new();
        }
        let draws = self.draw_stream(purpose, m.saturating_sub(1));
        let mut out: Vec<T> = xs[..m].to_vec();
        for i in (1..m).rev() {
            let j = (draws[i - 1].u64() % (i + 1) as u64) as usize;
            out.swap(i, j);
        }
        out
    }

    /// **Weighted** sampling without replacement: the A-Res key method
    /// (Efraimidis & Spirakis 2006), keying each item `u^(1/w)` and taking
    /// the top k, O(n log k); one-shot streaming, scale-free. Zero-weight
    /// entries key to 0 and are never selected.
    pub fn sample_weighted<T: Clone>(
        &mut self,
        purpose: Purpose,
        xs: &[T],
        table: &WeightedTable,
        k: usize,
    ) -> Result<Vec<T>, Error> {
        if xs.len() != table.len() {
            return Err(Error::Config(format!(
                "无放回加权抽样:项数 {} 与权重表 {} 不一致",
                xs.len(),
                table.len()
            )));
        }
        let k = xs.len().min(k);
        if k == 0 {
            return Ok(Vec::new());
        }
        let draws = self.draw_stream(purpose, xs.len());
        let mut keyed: Vec<(f64, usize)> = (0..xs.len())
            .map(|i| (draws[i].f64().powf(1.0 / table.weight(i)), i))
            .collect();
        // Keys descending; ties broken by smaller index, deterministic
        keyed.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
        Ok(keyed.iter().take(k).map(|(_, i)| xs[*i].clone()).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::disttest;

    /// New purposes may only be appended, never renumbered: once a number
    /// changes every old key changes, breaking golden snapshots and A/B
    /// comparable random paths together (doc ch. 06 / 24 R1 acceptance).
    #[test]
    fn purpose_ids_frozen_appending_keeps_keys() {
        let nums: [u8; PURPOSE_COUNT] = [
            Purpose::Behavior as u8,
            Purpose::CombatHit as u8,
            Purpose::CombatDamage as u8,
            Purpose::Loot as u8,
            Purpose::Churn as u8,
            Purpose::Cohort as u8,
            Purpose::Shuffle as u8,
            Purpose::Gacha as u8,
            Purpose::Normal as u8,
            Purpose::GachaFeatured as u8,
        ];
        assert_eq!(nums, [0, 1, 2, 3, 4, 5, 6, 7, 8, 9]);
        // Each purpose takes a distinct value under the same key (orthogonal
        // key spaces)
        let all = [
            Purpose::Behavior,
            Purpose::CombatHit,
            Purpose::CombatDamage,
            Purpose::Loot,
            Purpose::Churn,
            Purpose::Cohort,
            Purpose::Shuffle,
            Purpose::Gacha,
            Purpose::Normal,
        ];
        let vals: Vec<u64> = all.iter().map(|p| derive_u64(42, 7, 3, 1, *p)).collect();
        assert_eq!(
            vals.iter()
                .cloned()
                .collect::<std::collections::BTreeSet<_>>()
                .len(),
            9
        );
    }

    fn table(weights: &[f64]) -> WeightedTable {
        let names = ["a", "b", "c"];
        WeightedTable::from_weights(
            &weights
                .iter()
                .enumerate()
                .map(|(i, &w)| (names[i].to_string(), w))
                .collect::<Vec<_>>(),
        )
        .unwrap()
    }

    #[test]
    fn weighted_table_validation() {
        assert!(WeightedTable::from_weights(&[]).is_err());
        assert!(WeightedTable::from_weights(&[("".to_string(), 1.0)])
            .unwrap_err()
            .to_string()
            .contains("项名"));
        assert!(WeightedTable::from_weights(&[("a".to_string(), -1.0)])
            .unwrap_err()
            .to_string()
            .contains("非负"));
        assert!(WeightedTable::from_weights(&[("a".to_string(), f64::NAN)])
            .unwrap_err()
            .to_string()
            .contains("非负"));
        assert!(WeightedTable::from_weights(&[("a".to_string(), 0.0)]).is_err());
    }

    /// 2026-11-12 audit remediation P1: when each entry is finite and valid
    /// but the sum overflows to inf, pick's target = u·inf used to push
    /// partition_point out of bounds — rejected at load time.
    #[test]
    fn weighted_table_rejects_overflowing_total() {
        let w = vec![("a".to_string(), 1e308), ("b".to_string(), 1e308)];
        let err = WeightedTable::from_weights(&w).unwrap_err().to_string();
        assert!(err.contains("总和"), "{err}");
    }

    /// Reachable trigger of the out-of-bounds fix (2026-11-12 audit
    /// recheck): with `u = 1-2^-53` and total's magnitude near the smallest
    /// normal (gap 2^-53·total below half an ULP of total), `fl(u·total)`
    /// rounds back to exactly total; the last `cums` entry ≤ target used to
    /// make partition_point return len, panicking out of bounds. Now falls
    /// back to the last positive-weight entry; trailing zero-weight entries
    /// stay unselected. Ordinary magnitudes (e.g. [1,1]) still take the
    /// in-bounds path, draw semantics bit-for-bit unchanged.
    #[test]
    fn weighted_table_pick_at_upper_draw_stays_in_bounds() {
        // total = 2e-308: no smaller neighbor exists on the f64 grid to
        // round down to, exactly triggering the overflow
        let t = table(&[1e-308, 1e-308]);
        assert_eq!(t.pick(Draw(u64::MAX)), 1);
        let t = table(&[1e-308, 1e-308, 0.0]);
        assert_eq!(t.pick(Draw(u64::MAX)), 1);
        // Ordinary magnitudes: in-bounds path, the last entry stays in bounds
        // too
        let t = table(&[1.0, 1.0]);
        assert_eq!(t.pick(Draw(u64::MAX)), 1);
        let t = table(&[1.0, 1.0, 0.0]);
        assert_eq!(t.pick(Draw(u64::MAX)), 1);
        // Ordinary draw path unchanged: zero-weight entries still never win
        let t = table(&[5.0, 0.0, 5.0]);
        for i in 0..64u32 {
            let idx = Draw(derive_u64(3, 1, 1, i, Purpose::Loot)).weighted(&t);
            assert_ne!(idx, 1);
        }
    }

    #[test]
    fn weighted_table_edges_and_zero_weights() {
        let t = WeightedTable::from_weights(&[("a".to_string(), 1.0)]).unwrap();
        // Single entry: every draw points at it
        for i in 0..64u32 {
            let d = Draw(derive_u64(1, 1, 1, i, Purpose::Loot));
            assert_eq!(d.weighted(&t), 0);
        }
        // Zero-weight entries never win (strict-less-than keeps them from
        // tying with neighbors)
        let t = WeightedTable::from_weights(&[
            ("a".to_string(), 5.0),
            ("zero".to_string(), 0.0),
            ("c".to_string(), 5.0),
        ])
        .unwrap();
        assert_eq!(t.len(), 3);
        for i in 0..2000u32 {
            let d = Draw(derive_u64(9, 2, 1, i, Purpose::Loot));
            assert_ne!(d.weighted(&t), 1, "零权重项被抽中");
        }
        // Probabilities sum to 1
        let probs = t.probabilities();
        assert!((probs.iter().sum::<f64>() - 1.0).abs() < 1e-12);
    }

    #[test]
    fn weighted_table_10k_chi_square() {
        // R1 acceptance: chi-square over a 100k-sample draw passes
        // (70/25/5 three-tier drops)
        let t = table(&[70.0, 25.0, 5.0]);
        let mut rng = DayRng::new(42, 7, 3);
        let mut obs = [0.0f64; 3];
        for _ in 0..100_000 {
            obs[rng.weighted(Purpose::Loot, &t)] += 1.0;
        }
        let exp: Vec<f64> = t.probabilities().iter().map(|p| p * 100_000.0).collect();
        let (o, e) = disttest::merge_buckets(&obs, &exp, disttest::MIN_EXPECTED);
        let chi = disttest::chi_square(&o, &e).unwrap();
        assert!(
            chi.pass(0.01),
            "χ² {} p={} 未过 α=0.01",
            chi.stat,
            chi.p_value
        );
    }

    #[test]
    fn uniform_10k_two_tier_table() {
        for weights in [[1.0, 1.0, 1.0], [1.0, 99.0, 0.5]] {
            let t = table(&weights);
            let mut rng = DayRng::new(7, 1, 1);
            let mut obs = [0.0f64; 3];
            for _ in 0..100_000 {
                obs[rng.weighted(Purpose::Loot, &t)] += 1.0;
            }
            let exp: Vec<f64> = t.probabilities().iter().map(|p| p * 100_000.0).collect();
            let (o, e) = disttest::merge_buckets(&obs, &exp, disttest::MIN_EXPECTED);
            assert!(
                disttest::chi_square(&o, &e).unwrap().pass(0.01),
                "权重 {weights:?} 未过检验"
            );
        }
    }

    #[test]
    fn stream_draw_advances_own_counter_only() {
        let mut rng = DayRng::new(5, 1, 1);
        let a = rng.draw_stream(Purpose::Shuffle, 4);
        assert_eq!(a.len(), 4);
        // After the shuffle, Behavior's draw 0 is still the original one
        // (counters did not disturb each other)
        assert_eq!(
            rng.draw(Purpose::Behavior).u64(),
            derive_u64(5, 1, 1, 0, Purpose::Behavior)
        );
        // In-stream values = explicit-index derivation (item i ↔ event_index
        // = i)
        let mut rng2 = DayRng::new(5, 1, 1);
        let stream = rng2.draw_stream(Purpose::Shuffle, 3);
        for (i, d) in stream.iter().enumerate() {
            assert_eq!(d.u64(), rng2.draw_indexed(Purpose::Shuffle, i as u32).u64());
        }
        // Taking a stream after the counter advanced continues the sequence
        let mut rng3 = DayRng::new(5, 1, 1);
        rng3.draw_stream(Purpose::Shuffle, 2); // consumes 0,1
        let c = rng3.draw_stream(Purpose::Shuffle, 2);
        assert_eq!(c[0].u64(), rng3.draw_indexed(Purpose::Shuffle, 2).u64());
        assert_eq!(c[1].u64(), rng3.draw_indexed(Purpose::Shuffle, 3).u64());
    }

    #[test]
    fn shuffle_deterministic_permutation() {
        let xs = [0i32, 1, 2, 3, 4, 5, 6, 7];
        let mut a = DayRng::new(11, 1, 1);
        let mut x = xs.to_vec();
        a.shuffle(Purpose::Shuffle, &mut x);
        let mut b = DayRng::new(11, 1, 1);
        let mut y = xs.to_vec();
        b.shuffle(Purpose::Shuffle, &mut y);
        assert_eq!(x, y, "同种子洗牌必须逐位一致");
        let mut sorted = x.clone();
        sorted.sort_unstable();
        assert_eq!(sorted, xs.to_vec(), "洗牌必须是不含重复的排列");
        let mut c = DayRng::new(12, 1, 1);
        let mut z = xs.to_vec();
        c.shuffle(Purpose::Shuffle, &mut z);
        assert_ne!(x, z, "换种子洗牌应不同");
        // Single-element / empty arrays consume no draws
        let mut rng = DayRng::new(1, 1, 1);
        let mut one = [42i32];
        rng.shuffle(Purpose::Shuffle, &mut one);
        assert_eq!(one, [42]);
        assert_eq!(
            rng.draw(Purpose::Shuffle).u64(),
            derive_u64(1, 1, 1, 0, Purpose::Shuffle)
        );
    }

    #[test]
    fn sample_without_replacement_unique() {
        let xs: Vec<i32> = (0..20).collect();
        let a = DayRng::new(3, 1, 1).sample(Purpose::Shuffle, &xs, 7);
        let b = DayRng::new(3, 1, 1).sample(Purpose::Shuffle, &xs, 7);
        assert_eq!(a.len(), 7);
        assert_eq!(a, b);
        assert!(
            a.iter().collect::<std::collections::BTreeSet<_>>().len() == 7,
            "抽样须无重复"
        );
        // k beyond the length truncates to the length, no panic
        let s = DayRng::new(3, 1, 1).sample(Purpose::Shuffle, &xs, 99);
        assert_eq!(s.len(), xs.len());
        assert!(s.iter().collect::<std::collections::BTreeSet<_>>().len() == xs.len());
        // k = 0 consumes no draws
        let mut rng = DayRng::new(3, 1, 1);
        assert!(rng.sample(Purpose::Shuffle, &xs, 0).is_empty());
        assert_eq!(
            rng.draw(Purpose::Shuffle).u64(),
            derive_u64(3, 1, 1, 0, Purpose::Shuffle)
        );
    }

    #[test]
    fn weighted_sample_without_replacement_proportional() {
        // A-Res: three items with weights 80/15/5, one item drawn 10k times
        // → "a" dominates
        let xs = ["a", "b", "c"];
        let t = table(&[80.0, 15.0, 5.0]);
        let mut rng = DayRng::new(9, 1, 1);
        let mut counts = [0usize; 3];
        for _ in 0..10_000 {
            let got = rng.sample_weighted(Purpose::Shuffle, &xs, &t, 1).unwrap();
            assert_eq!(got.len(), 1, "k=1 时须恰好 1 项");
            counts[got[0].as_bytes()[0] as usize - b'a' as usize] += 1;
        }
        assert!(
            counts[0] > counts[1] && counts[1] > counts[2],
            "频次 {counts:?} 未按权重降序"
        );
        assert!(
            counts[0] > 7500 && counts[2] < 1000,
            "频次 {counts:?} 偏离权重 80/15/5"
        );

        // k = n draws everything, no duplicates
        let all = DayRng::new(4, 1, 1)
            .sample_weighted(Purpose::Shuffle, &xs, &t, 3)
            .unwrap();
        assert_eq!(all.len(), 3);
        assert_eq!(
            all.len(),
            all.iter().collect::<std::collections::BTreeSet<_>>().len()
        );

        // Item count vs weight table mismatch → config error
        let mut rng = DayRng::new(4, 1, 1);
        assert!(rng
            .sample_weighted(Purpose::Shuffle, &[1i32], &t, 1)
            .unwrap_err()
            .to_string()
            .contains("不一致"));

        // Chi-square over all buckets passes at 10k draws (1 item drawn,
        // proportional expectation)
        let (o, e) = disttest::merge_buckets(
            &counts.map(|c| c as f64),
            &[8000.0, 1500.0, 500.0],
            disttest::MIN_EXPECTED,
        );
        assert!(disttest::chi_square(&o, &e).unwrap().pass(0.01));
    }

    #[test]
    fn same_key_same_value() {
        let a = derive_u64(42, 7, 3, 1, Purpose::CombatHit);
        let b = derive_u64(42, 7, 3, 1, Purpose::CombatHit);
        assert_eq!(a, b);
    }

    #[test]
    fn key_component_change_changes_value() {
        let base = derive_u64(42, 7, 3, 1, Purpose::CombatHit);
        assert_ne!(base, derive_u64(43, 7, 3, 1, Purpose::CombatHit));
        assert_ne!(base, derive_u64(42, 8, 3, 1, Purpose::CombatHit));
        assert_ne!(base, derive_u64(42, 7, 4, 1, Purpose::CombatHit));
        assert_ne!(base, derive_u64(42, 7, 3, 2, Purpose::CombatHit));
        assert_ne!(base, derive_u64(42, 7, 3, 1, Purpose::CombatDamage));
    }

    #[test]
    fn draw_order_independent() {
        // Values depend on (purpose, event_index), not on call order:
        // draw() assigns 0, 1, 2… in sequence; draw_indexed(i) always equals
        // the i-th sequential draw
        let mut a = DayRng::new(9, 1, 1);
        let x0 = a.draw(Purpose::Behavior).u64();
        let x1 = a.draw(Purpose::Behavior).u64();
        let b = DayRng::new(9, 1, 1);
        let y1 = b.draw_indexed(Purpose::Behavior, 1).u64();
        let y0 = b.draw_indexed(Purpose::Behavior, 0).u64();
        assert_eq!(x0, y0);
        assert_eq!(x1, y1);
        // Different purposes' key spaces do not interfere
        let c1 = derive_u64(9, 1, 1, 0, Purpose::Churn);
        assert_ne!(x0, c1);
    }

    #[test]
    fn draw_indexed_does_not_advance_counter() {
        let mut rng = DayRng::new(9, 1, 1);
        let x = rng.draw_indexed(Purpose::CombatHit, 5);
        let _ = x;
        let y = rng.draw(Purpose::CombatHit); // event_index must be 0, not 6
        let z = derive_u64(9, 1, 1, 0, Purpose::CombatHit);
        assert_eq!(y.u64(), z);
    }

    #[test]
    fn chance_boundaries() {
        let d = Draw(u64::MAX);
        assert!(!d.chance(0.0));
        assert!(d.chance(1.0));
    }

    /// R3 acceptance (doc ch. 24): Box–Muller double-consume key stability —
    /// normal consumes exactly two uniforms, value = box_muller(u1, u2);
    /// **changing μ/σ does not move keys**: on the same keys across A/B arms,
    /// the draw right after normal is identical (both arms consumed the same
    /// uniform pair).
    #[test]
    fn normal_two_consumes_key_stable() {
        let mut a = DayRng::new(42, 7, 3);
        let mut b = DayRng::new(42, 7, 3);
        let na = a.normal(Purpose::Normal, 0.0, 1.0);
        let nb = b.normal(Purpose::Normal, 5.0, 2.0);
        // Each equals the transform of the first two uniforms
        let u1 = DayRng::new(42, 7, 3).draw_indexed(Purpose::Normal, 0).f64();
        let u2 = DayRng::new(42, 7, 3).draw_indexed(Purpose::Normal, 1).f64();
        assert_eq!(na, box_muller(u1, u2, 0.0, 1.0));
        assert_eq!(nb, box_muller(u1, u2, 5.0, 2.0));
        // After changing μ/σ, later draws stay same-key same-value (A/B
        // comparability intact)
        let na2 = a.draw(Purpose::Normal).f64();
        let nb2 = b.draw(Purpose::Normal).f64();
        assert_eq!(na2, nb2, "改 μ/σ 只改变换不挪键");
        assert_ne!(na, nb);
    }

    /// sigma = 0 degenerates to a constant; clamp applies; negative sigma
    /// takes the absolute value.
    #[test]
    fn normal_clamp_and_degenerate() {
        let mut rng = DayRng::new(42, 7, 3);
        assert_eq!(rng.normal(Purpose::Normal, 3.5, 0.0), 3.5);
        let mut rng2 = DayRng::new(42, 7, 3);
        let v = rng2.normal_clamped(Purpose::Normal, 0.0, 1.0, -0.5, 0.5);
        assert!((-0.5..=0.5).contains(&v), "钳位后应落在界内:{v}");
        // Negative and positive sigma share the distribution (absolute
        // value): same key, same value
        let mut rng3 = DayRng::new(42, 7, 3);
        let mut rng4 = DayRng::new(42, 7, 3);
        assert_eq!(
            rng3.normal(Purpose::Normal, 0.0, -1.0),
            rng4.normal(Purpose::Normal, 0.0, 1.0)
        );
    }

    /// Mean/variance against the closed form (R3 acceptance: CI coverage):
    /// 100k samples, mean tolerance 4·σ/√N, variance relative tolerance
    /// 4·√(2/N) (the chi-square variance approximation).
    #[test]
    fn normal_mean_variance_matches_closed_form() {
        let n = 100_000usize;
        let (mu, sigma) = (7.0, 2.5);
        let mut rng = DayRng::new(2026, 1, 0);
        let sum: f64 = (0..n).map(|_| rng.normal(Purpose::Normal, mu, sigma)).sum();
        let mean = sum / n as f64;
        let sq_sum: f64 = (0..n)
            .map(|_| rng.normal(Purpose::Normal, mu, sigma))
            .map(|x| (x - mean) * (x - mean))
            .sum();
        let var = sq_sum / (n - 1) as f64;
        assert!(
            (mean - mu).abs() < 4.0 * sigma / (n as f64).sqrt(),
            "均值 {mean} 应在 {mu} ± {} 内",
            4.0 * sigma / (n as f64).sqrt()
        );
        let rel = (var - sigma * sigma).abs() / (sigma * sigma);
        assert!(
            rel < 4.0 * (2.0 / n as f64).sqrt(),
            "方差 {var} 相对偏差 {rel} 应 < {}",
            4.0 * (2.0 / n as f64).sqrt()
        );
    }

    #[test]
    fn range_inclusive() {
        assert_eq!(Draw(0).range_i64(3, 7), 3); // remainder 0 → lo
        assert_eq!(Draw(4).range_i64(3, 7), 7); // remainder 4 → hi
        assert_eq!(Draw(5).range_i64(5, 5), 5); // single-point interval
        assert_eq!(Draw(9).range_i64(7, 3), 7); // degenerate input (hi < lo) returns lo
    }
}
