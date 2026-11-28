//! Random-forest surrogate (doc ch. 12 automatic-optimization incremental
//! adjudication, 2026-10-10).
//!
//! Adjudication rationale: GP needs dense matrix inversion + opaque kernel
//! hyperparameters; random forests are pure discrete trees with no linear
//! algebra dependency and work on wasm32; bootstrap reuses the SplitMix64
//! key-derivation stream, isomorphic with the determinism discipline;
//! feature importance directly answers "which parameters drive the metric",
//! sharing the explainability of "lexicographic, unweighted". Typical data
//! is 36–152 candidates — a forest is enough.
//!
//! Red line: the surrogate **only reads sweep artifacts, never enters the
//! simulation path** (doc ch. 09).
//!
//! Determinism: tree t bootstraps with `SweepRng::new(seed ^
//! t·0x9E37_79B9_7F4A_7C15)` — same seed, same forest, thread-count
//! independent. Regression trees do not subsample the feature space (all
//! features compete for splits; bootstrap already supplies diversity); split
//! points are midpoints of adjacent distinct values, minimizing weighted
//! variance, with strict first-found tie-breaking — no floating-point sort
//! ambiguity anywhere (`total_cmp`).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::experiment::MetricKey;
use crate::sweep::{CandidateResult, CandidateStatus, SweepRng};
use crate::Error;

/// Training sample: one feature row + target value.
type TrainingRow = (Vec<f64>, f64);
/// Feature-name table + training rows.
type TrainingData = (Vec<String>, Vec<TrainingRow>);

/// Default tree count (enough for small samples of 36–152 candidates).
pub const DEFAULT_TREES: u32 = 50;
/// Default maximum depth.
pub const DEFAULT_MAX_DEPTH: u32 = 8;
/// Default minimum samples per leaf.
pub const DEFAULT_MIN_SAMPLES_LEAF: usize = 2;
/// Tree-count cap: the spec is read back with model.json — an external input
/// surface; `Vec::with_capacity(trees)` preallocates the full u32 range, so
/// an over-cap value only inflates memory and time (ST-AUD-18).
pub const MAX_TREES: u32 = 1024;
/// Maximum-depth cap: bounds the recursive `build_tree` depth (ST-AUD-18).
pub const MAX_TREE_DEPTH: u32 = 32;

/// Forest hyperparameters (persisted explicitly in the model file, no hidden
/// runtime defaults).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SurrogateSpec {
    /// Tree count
    pub trees: u32,
    /// Maximum depth
    pub max_depth: u32,
    /// Minimum samples per leaf node
    pub min_samples_leaf: usize,
    /// Forest seed: tree t derives from seed ^ t·0x9E37_79B9_7F4A_7C15
    pub seed: u64,
}

impl SurrogateSpec {
    pub fn new(seed: u64) -> Self {
        Self {
            trees: DEFAULT_TREES,
            max_depth: DEFAULT_MAX_DEPTH,
            min_samples_leaf: DEFAULT_MIN_SAMPLES_LEAF,
            seed,
        }
    }

    pub fn validate(&self) -> Result<(), Error> {
        if self.trees < 1 {
            return Err(Error::Config("surrogate.trees 必须 ≥ 1".into()));
        }
        if self.trees > MAX_TREES {
            return Err(Error::Config(format!(
                "surrogate.trees 不能超过 {MAX_TREES}(超界只放大内存与训练时长)"
            )));
        }
        if self.max_depth < 1 {
            return Err(Error::Config("surrogate.max_depth 必须 ≥ 1".into()));
        }
        if self.max_depth > MAX_TREE_DEPTH {
            return Err(Error::Config(format!(
                "surrogate.max_depth 不能超过 {MAX_TREE_DEPTH}(递归建树深度上界)"
            )));
        }
        if self.min_samples_leaf < 1 {
            return Err(Error::Config("surrogate.min_samples_leaf 必须 ≥ 1".into()));
        }
        Ok(())
    }
}

/// Regression tree node: a leaf stores the mean; a split stores
/// (feature index, threshold); left = value ≤ threshold.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TreeNode {
    Leaf {
        value: f64,
    },
    Split {
        feature: usize,
        threshold: f64,
        left: Box<TreeNode>,
        right: Box<TreeNode>,
    },
}

/// Random-forest surrogate: a predictor for a metric + feature importance.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RandomForest {
    /// Trained target metric (snake_case name, for read-back hints)
    pub metric: String,
    /// Feature names (parameter paths, matching the column order of
    /// training rows / predict_row)
    pub features: Vec<String>,
    /// Hyperparameters (used at training time)
    pub spec: SurrogateSpec,
    /// The forest
    pub forest: Vec<TreeNode>,
    /// Impurity importance (split variance reduction, normalized to sum 1;
    /// same order as features)
    pub importance: Vec<f64>,
}

/// Single-point surrogate prediction: forest mean + between-tree disagreement
/// envelope.
///
/// Between-tree disagreement is a **descriptive spread** — the minimum and
/// maximum of all trees' individual predictions for the same parameter set.
/// It answers "how much do these N trees disagree with each other", not
/// "the true value falls in the interval with some probability". Field names
/// and documentation therefore never use ci / confidence / interval / band,
/// so downstream cannot draw it as a statistical confidence band; a real
/// confidence band can only come from kernel aggregation
/// (`experiment::daily_aggregate_metrics`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct SurrogatePrediction {
    /// Forest prediction (mean of all trees, same value as
    /// [`RandomForest::predict`])
    pub mean: f64,
    /// Between-tree disagreement lower bound (minimum tree prediction)
    pub spread_min: f64,
    /// Between-tree disagreement upper bound (maximum tree prediction)
    pub spread_max: f64,
    /// Number of trees participating in the prediction
    pub trees: usize,
}

impl RandomForest {
    /// Fit from sweep artifacts: filter config-error candidates → training
    /// matrix → forest.
    pub fn fit(
        results: &[CandidateResult],
        metric: MetricKey,
        spec: SurrogateSpec,
    ) -> Result<Self, Error> {
        spec.validate()?;
        let (feature_names, rows) = training_rows(results, metric)?;
        Self::train(metric.name(), feature_names, rows, spec)
    }

    /// Training sample count (same filtering as [`Self::fit`]). Lets binding
    /// layers report honestly "N candidates entered training; the rest were
    /// filtered by the kernel for config errors / missing metrics" without
    /// recomputing the matrix.
    pub fn trained_row_count(
        results: &[CandidateResult],
        metric: MetricKey,
    ) -> Result<usize, Error> {
        Ok(training_rows(results, metric)?.1.len())
    }

    /// Pure matrix training entry point (for tests and reuse; `fit` is the
    /// convenience wrapper over sweep artifacts).
    pub fn train(
        metric: &str,
        feature_names: Vec<String>,
        rows: Vec<TrainingRow>,
        spec: SurrogateSpec,
    ) -> Result<Self, Error> {
        spec.validate()?;
        if rows.is_empty() {
            return Err(Error::Config("surrogate: 训练样本为空".into()));
        }
        let width = rows[0].0.len();
        if width == 0 {
            return Err(Error::Config("surrogate: 特征数为 0".into()));
        }
        if feature_names.len() != width {
            return Err(Error::Config(format!(
                "surrogate: 特征名 {} 个,数据 {} 维,不一致",
                feature_names.len(),
                width
            )));
        }
        if rows.iter().any(|r| r.0.len() != width) {
            return Err(Error::Config("surrogate: 训练行特征维数不一致".into()));
        }
        // Center the targets before training: the uncentered
        // Σy²−(Σy)²/n suffers catastrophic cancellation at large mean /
        // small variance, leaving variance reduction as pure rounding noise
        // (inconsistent with experiment::summarize's centered definition,
        // ST-AUD-18). After the trees are built the mean is added back to
        // leaf values — predictions are mathematically unchanged; the
        // add-back walks the forest in fixed order, preserving determinism.
        let mean = rows.iter().map(|(_, y)| *y).sum::<f64>() / rows.len() as f64;
        let rows: Vec<TrainingRow> = rows.into_iter().map(|(x, y)| (x, y - mean)).collect();
        let mut importance = vec![0.0; width];
        let mut forest = Vec::with_capacity(spec.trees as usize);
        for t in 0..spec.trees {
            let mut rng = SweepRng::new(spec.seed ^ (t as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15));
            let sample: Vec<(Vec<f64>, f64)> = (0..rows.len())
                .map(|_| {
                    let i = (rng.next_u64() % rows.len() as u64) as usize;
                    rows[i].clone()
                })
                .collect();
            forest.push(build_tree(&sample, 0, &spec, &mut importance));
        }
        for tree in &mut forest {
            add_leaf_offset(tree, mean);
        }
        // Normalize variance reduction (all-zero = no split at all, honestly
        // kept as 0)
        let total: f64 = importance.iter().sum();
        if total > 0.0 {
            for v in &mut importance {
                *v /= total;
            }
        }
        Ok(Self {
            metric: metric.to_string(),
            features: feature_names,
            spec,
            forest,
            importance,
        })
    }

    /// Predict: assemble parameters in model feature order and take the mean
    /// over all trees.
    pub fn predict(&self, params: &BTreeMap<String, f64>) -> Result<f64, Error> {
        let row = self.resolve(params)?;
        self.predict_row(&row)
    }

    /// Read-back validation (serde deserialization does not self-validate;
    /// model.json is an external input surface): non-empty forest, split-node
    /// feature indices all within the feature table, importance table the
    /// same width as the feature table. Each shell (CLI / wasm / desktop)
    /// runs this after reading a model back, before predicting.
    pub fn validate(&self) -> Result<(), Error> {
        if self.forest.is_empty() {
            return Err(Error::Config("surrogate: 模型森林为空".into()));
        }
        let width = self.features.len();
        if self.importance.len() != width {
            return Err(Error::Config(format!(
                "surrogate: 重要性 {} 项与特征 {} 个不一致",
                self.importance.len(),
                width
            )));
        }
        if !self.forest.iter().all(|t| tree_indices_valid(t, width)) {
            return Err(Error::Config(
                "surrogate: 分裂节点特征下标越界(模型文件损坏或被篡改)".into(),
            ));
        }
        Ok(())
    }

    /// Prediction + between-tree disagreement envelope (the kernel computes
    /// min/max; the frontend only displays, never recomputes).
    pub fn predict_envelope(
        &self,
        params: &BTreeMap<String, f64>,
    ) -> Result<SurrogatePrediction, Error> {
        let row = self.resolve(params)?;
        let values = self.tree_values(&row)?;
        let mut spread_min = f64::INFINITY;
        let mut spread_max = f64::NEG_INFINITY;
        for &v in &values {
            spread_min = spread_min.min(v);
            spread_max = spread_max.max(v);
        }
        Ok(SurrogatePrediction {
            mean: values.iter().sum::<f64>() / values.len() as f64,
            spread_min,
            spread_max,
            trees: values.len(),
        })
    }

    /// Single-row prediction (row in [`Self::features`] order; a prior API,
    /// faster than per-candidate map lookups). The row width must match the
    /// feature table — trained trees index by column, a wrong-width row
    /// panics out of bounds.
    pub fn predict_row(&self, row: &[f64]) -> Result<f64, Error> {
        self.check_row(row)?;
        let sum: f64 = self.forest.iter().map(|t| eval_tree(t, row)).sum();
        Ok(sum / self.forest.len() as f64)
    }

    /// Per-tree prediction (forest disagreement = the spread of these
    /// values).
    pub fn tree_values(&self, row: &[f64]) -> Result<Vec<f64>, Error> {
        self.check_row(row)?;
        Ok(self.forest.iter().map(|t| eval_tree(t, row)).collect())
    }

    fn check_row(&self, row: &[f64]) -> Result<(), Error> {
        if row.len() != self.features.len() {
            return Err(Error::Config(format!(
                "surrogate: 行宽 {} 与特征数 {} 不一致",
                row.len(),
                self.features.len()
            )));
        }
        Ok(())
    }

    fn resolve(&self, params: &BTreeMap<String, f64>) -> Result<Vec<f64>, Error> {
        self.features
            .iter()
            .map(|f| {
                params
                    .get(f)
                    .copied()
                    .ok_or_else(|| Error::Config(format!("surrogate: 缺少特征 {}", f)))
            })
            .collect()
    }
}

/// Sweep artifacts → training matrix: only Ok candidates enter (config
/// errors stay out of the surrogate); the parameter set must be identical,
/// and every candidate must carry the target metric.
fn training_rows(results: &[CandidateResult], metric: MetricKey) -> Result<TrainingData, Error> {
    let ok: Vec<&CandidateResult> = results
        .iter()
        .filter(|r| matches!(r.status, CandidateStatus::Ok))
        .collect();
    if ok.is_empty() {
        return Err(Error::Config("surrogate: 无有效候选(全部配置错误)".into()));
    }
    let features: Vec<String> = ok[0].values.keys().cloned().collect();
    if features.is_empty() {
        return Err(Error::Config("surrogate: 候选参数为空".into()));
    }
    let mut rows = Vec::with_capacity(ok.len());
    for r in ok {
        let mismatch =
            r.values.len() != features.len() || features.iter().any(|f| !r.values.contains_key(f));
        if mismatch {
            return Err(Error::Config(
                "surrogate: 候选参数集不一致,无法组训练矩阵".into(),
            ));
        }
        let y = r
            .metric_stats
            .iter()
            .find(|(k, _)| *k == metric)
            .map(|(_, s)| s.mean)
            .ok_or_else(|| Error::Config(format!("surrogate: 候选缺指标 {}", metric.name())))?;
        rows.push((features.iter().map(|f| r.values[f]).collect(), y));
    }
    Ok((features, rows))
}

/// CART regression tree: falls to a leaf (the mean) on any stopping
/// condition (depth limit / too few samples to split / constant target / no
/// valid split); otherwise scans all features at midpoints of adjacent
/// distinct values, taking the split with the largest variance reduction.
/// Adds the target mean back into leaf values: training ran on centered
/// targets (see [`RandomForest::train`]).
fn add_leaf_offset(node: &mut TreeNode, offset: f64) {
    match node {
        TreeNode::Leaf { value } => *value += offset,
        TreeNode::Split { left, right, .. } => {
            add_leaf_offset(left, offset);
            add_leaf_offset(right, offset);
        }
    }
}

/// Whether all split-node feature indices lie within `[0, width)`.
/// model.json is an external input surface; an out-of-range index would
/// panic when `eval_tree` indexes the row vector (ST-AUD-18).
fn tree_indices_valid(node: &TreeNode, width: usize) -> bool {
    match node {
        TreeNode::Leaf { .. } => true,
        TreeNode::Split {
            feature,
            left,
            right,
            ..
        } => {
            *feature < width && tree_indices_valid(left, width) && tree_indices_valid(right, width)
        }
    }
}

fn build_tree(
    rows: &[TrainingRow],
    depth: u32,
    spec: &SurrogateSpec,
    importance: &mut [f64],
) -> TreeNode {
    let n = rows.len();
    let first_y = rows[0].1;
    let constant = rows.iter().all(|(_, y)| *y == first_y);
    if depth >= spec.max_depth || n < 2 * spec.min_samples_leaf || constant {
        return leaf_of(rows);
    }
    match best_split(rows, spec.min_samples_leaf, importance) {
        Some((feature, threshold)) => {
            let (left, right) = partition(rows, feature, threshold);
            TreeNode::Split {
                feature,
                threshold,
                left: Box::new(build_tree(&left, depth + 1, spec, importance)),
                right: Box::new(build_tree(&right, depth + 1, spec, importance)),
            }
        }
        None => leaf_of(rows),
    }
}

fn leaf_of(rows: &[TrainingRow]) -> TreeNode {
    let sum: f64 = rows.iter().map(|(_, y)| y).sum();
    TreeNode::Leaf {
        value: sum / rows.len() as f64,
    }
}

fn partition(
    rows: &[TrainingRow],
    feature: usize,
    threshold: f64,
) -> (Vec<TrainingRow>, Vec<TrainingRow>) {
    let mut left = Vec::new();
    let mut right = Vec::new();
    for r in rows {
        if r.0[feature] <= threshold {
            left.push(r.clone());
        } else {
            right.push(r.clone());
        }
    }
    (left, right)
}

/// Full-feature scan: after sorting by each feature, try splits only at
/// midpoints of adjacent **distinct** values (both sides satisfying
/// min_samples_leaf), minimizing SSE left + SSE right (prefix sums, O(n));
/// variance reduction accumulates into importance (impurity importance),
/// with strict-greater tie-breaking → first-found wins, deterministic.
fn best_split(
    rows: &[TrainingRow],
    min_leaf: usize,
    importance: &mut [f64],
) -> Option<(usize, f64)> {
    let n = rows.len();
    let n_features = rows[0].0.len();
    let (total_sum, total_sumsq) = rows
        .iter()
        .fold((0.0, 0.0), |(s, q), (_, y)| (s + y, q + y * y));
    let parent = total_sumsq - total_sum * total_sum / n as f64;
    // Minimum reduction threshold = parent variance × an f64 rounding
    // margin: filters out reduction-noise at the rounding level (targets are
    // already centered with a healthy magnitude; this threshold only guards
    // the degenerate all-identical-values case). Ties still break strictly
    // greater — determinism unchanged.
    let min_red = parent * 1e-12;
    let mut best: Option<(usize, f64, f64)> = None;
    let mut best_red = 0.0;
    for f in 0..n_features {
        let mut idx: Vec<usize> = (0..n).collect();
        idx.sort_by(|&i, &j| rows[i].0[f].total_cmp(&rows[j].0[f]));
        let (mut sum_l, mut sumsq_l) = (0.0, 0.0);
        for w in 0..n - 1 {
            let i = idx[w];
            let y = rows[i].1;
            sum_l += y;
            sumsq_l += y * y;
            let cnt_l = w + 1;
            if cnt_l < min_leaf || n - cnt_l < min_leaf {
                continue;
            }
            let (x_here, x_next) = (rows[i].0[f], rows[idx[w + 1]].0[f]);
            if x_here == x_next {
                continue;
            }
            let (sum_r, sumsq_r) = (total_sum - sum_l, total_sumsq - sumsq_l);
            let sse_l = sumsq_l - sum_l * sum_l / cnt_l as f64;
            let sse_r = sumsq_r - sum_r * sum_r / (n - cnt_l) as f64;
            let reduction = parent - sse_l - sse_r;
            if reduction > best_red && reduction > min_red {
                best_red = reduction;
                best = Some((f, (x_here + x_next) / 2.0, reduction));
            }
        }
    }
    match best {
        Some((f, threshold, red)) => {
            importance[f] += red;
            Some((f, threshold))
        }
        None => None,
    }
}

fn eval_tree(node: &TreeNode, row: &[f64]) -> f64 {
    match node {
        TreeNode::Leaf { value } => *value,
        TreeNode::Split {
            feature,
            threshold,
            left,
            right,
        } => {
            let next = if row[*feature] <= *threshold {
                left
            } else {
                right
            };
            eval_tree(next, row)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::experiment::SampleStats;

    /// Two-feature synthetic data: y = 2a + 0.5b (piecewise structure gives
    /// the tree something to do).
    fn synth_rows() -> Vec<(Vec<f64>, f64)> {
        let mut rows = Vec::new();
        for a in [10.0, 30.0, 50.0, 70.0, 90.0, 110.0] {
            for b in [1.0, 5.0, 9.0] {
                let y = 2.0 * a + 0.5 * b;
                rows.push((vec![a, b], y));
            }
        }
        rows
    }

    /// ST-AUD-18: hyperparameter caps — the spec is read back with
    /// model.json, an external input surface.
    #[test]
    fn spec_caps_trees_and_depth() {
        let mut spec = SurrogateSpec::new(1);
        spec.trees = MAX_TREES + 1;
        let err = spec.validate().unwrap_err();
        assert!(err.to_string().contains("trees"), "{err}");
        spec.trees = MAX_TREES;
        spec.max_depth = MAX_TREE_DEPTH + 1;
        let err = spec.validate().unwrap_err();
        assert!(err.to_string().contains("max_depth"), "{err}");
        spec.max_depth = MAX_TREE_DEPTH;
        assert!(spec.validate().is_ok(), "边界值应放行");
    }

    /// ST-AUD-18: predict_row / tree_values validate row width — a
    /// wrong-width row indexes out of bounds.
    #[test]
    fn predict_row_rejects_wrong_width() {
        let model = RandomForest::train(
            "win_rate",
            vec!["a".into(), "b".into()],
            synth_rows(),
            SurrogateSpec::new(3),
        )
        .unwrap();
        let err = model.predict_row(&[1.0]).unwrap_err();
        assert!(err.to_string().contains("不一致"), "{err}");
        assert!(model.tree_values(&[1.0]).is_err());
        assert!(model.predict_row(&[1.0, 2.0]).is_ok());
        assert!(model.tree_values(&[1.0, 2.0]).is_ok());
    }

    /// ST-AUD-18: read-back validation rejects out-of-range split-node
    /// feature indices (simulating a corrupted / tampered model.json; serde
    /// deserialization does not self-validate).
    #[test]
    fn model_json_feature_index_out_of_range_rejected() {
        let mut model = RandomForest::train(
            "win_rate",
            vec!["x".into()],
            (1..=8).map(|i| (vec![i as f64], i as f64 * 2.0)).collect(),
            SurrogateSpec::new(3),
        )
        .unwrap();
        assert!(
            model
                .forest
                .iter()
                .any(|t| matches!(t, TreeNode::Split { .. })),
            "测试数据应产出分裂节点"
        );
        for tree in &mut model.forest {
            if let TreeNode::Split { feature, .. } = tree {
                *feature = 999;
            }
        }
        let json = serde_json::to_string(&model).unwrap();
        let back: RandomForest = serde_json::from_str(&json).unwrap();
        let err = back.validate().unwrap_err();
        assert!(err.to_string().contains("特征下标"), "{err}");
        // An untampered model validates fine
        let clean = RandomForest::train(
            "win_rate",
            vec!["x".into()],
            (1..=8).map(|i| (vec![i as f64], i as f64 * 2.0)).collect(),
            SurrogateSpec::new(3),
        )
        .unwrap();
        assert!(clean.validate().is_ok());
    }

    /// ST-AUD-18: large-mean small-variance targets — the uncentered
    /// Σy²−(Σy)²/n cancels catastrophically at ~1e9 magnitudes, variance
    /// reduction is pure rounding noise, and the tree cannot split the
    /// {0,1} difference; centering restores a healthy reduction magnitude.
    #[test]
    fn large_mean_small_variance_targets_still_split() {
        let rows: Vec<(Vec<f64>, f64)> = (1..=8)
            .map(|i| (vec![i as f64], 1e9 + if i <= 4 { 0.0 } else { 1.0 }))
            .collect();
        let model =
            RandomForest::train("win_rate", vec!["x".into()], rows, SurrogateSpec::new(5)).unwrap();
        let lo = model.predict_row(&[1.0]).unwrap();
        let hi = model.predict_row(&[8.0]).unwrap();
        assert!(
            (hi - lo).abs() > 0.5,
            "大均值目标应仍能分裂出两群:lo={lo} hi={hi}"
        );
        assert!((lo - 1e9).abs() < 0.5, "左叶 ≈ 1e9:{lo}");
        assert!((hi - 1e9 - 1.0).abs() < 0.5, "右叶 ≈ 1e9+1:{hi}");
    }

    fn stats(mean: f64) -> SampleStats {
        SampleStats {
            n: 3,
            mean,
            sd: 0.0,
            ci95_lo: mean,
            ci95_hi: mean,
        }
    }

    fn cand(params: &[(&str, f64)], win_rate: f64) -> CandidateResult {
        CandidateResult {
            values: params.iter().map(|(k, v)| (k.to_string(), *v)).collect(),
            status: CandidateStatus::Ok,
            metric_stats: vec![(MetricKey::WinRate, stats(win_rate))],
            target_outcomes: Vec::new(),
        }
    }

    #[test]
    fn forest_same_seed_identical() {
        let rows = synth_rows();
        let a = RandomForest::train(
            "win_rate",
            vec!["a".into(), "b".into()],
            rows.clone(),
            SurrogateSpec::new(7),
        )
        .unwrap();
        let b = RandomForest::train(
            "win_rate",
            vec!["a".into(), "b".into()],
            rows,
            SurrogateSpec::new(7),
        )
        .unwrap();
        assert_eq!(
            serde_json::to_string(&a).unwrap(),
            serde_json::to_string(&b).unwrap()
        );
    }

    #[test]
    fn forest_different_seed_differs() {
        let rows = synth_rows();
        let a = RandomForest::train(
            "win_rate",
            vec!["a".into(), "b".into()],
            rows.clone(),
            SurrogateSpec::new(7),
        )
        .unwrap();
        let b = RandomForest::train(
            "win_rate",
            vec!["a".into(), "b".into()],
            rows,
            SurrogateSpec::new(8),
        )
        .unwrap();
        assert_ne!(
            serde_json::to_string(&a).unwrap(),
            serde_json::to_string(&b).unwrap()
        );
    }

    #[test]
    fn linear_fit_importance_dominates() {
        let rows = synth_rows();
        let model = RandomForest::train(
            "win_rate",
            vec!["a".into(), "b".into()],
            rows.clone(),
            SurrogateSpec::new(11),
        )
        .unwrap();
        // In-training MAE far below the target range (≈200)
        let mae: f64 = rows
            .iter()
            .map(|(x, y)| (model.predict_row(x).unwrap() - y).abs())
            .sum::<f64>()
            / rows.len() as f64;
        assert!(mae < 20.0, "训练内 MAE {} 过大", mae);
        // The main driver feature a outweighs b in importance
        assert!(
            model.importance[0] > model.importance[1],
            "importance = {:?}",
            model.importance
        );
        assert!((model.importance.iter().sum::<f64>() - 1.0).abs() < 1e-9);
    }

    #[test]
    fn constant_target_single_leaf() {
        let rows: Vec<(Vec<f64>, f64)> = (0..8).map(|i| (vec![i as f64], 7.0)).collect();
        let model =
            RandomForest::train("win_rate", vec!["x".into()], rows, SurrogateSpec::new(3)).unwrap();
        for tree in &model.forest {
            assert!(matches!(tree, TreeNode::Leaf { value } if (*value - 7.0).abs() < 1e-12));
        }
        assert_eq!(model.predict_row(&[3.0]).unwrap(), 7.0);
        assert!(model.importance.iter().all(|v| *v == 0.0));
    }

    #[test]
    fn predict_envelope_brackets_mean_and_matches_predict() {
        let rows = synth_rows();
        let spec = SurrogateSpec::new(7);
        let model = RandomForest::train(
            "win_rate",
            vec!["a".into(), "b".into()],
            rows.clone(),
            spec.clone(),
        )
        .unwrap();
        let params = std::collections::BTreeMap::from([
            ("a".to_string(), 55.0_f64),
            ("b".to_string(), 5.0_f64),
        ]);
        let env = model.predict_envelope(&params).unwrap();
        assert!(env.spread_min <= env.mean, "下界应不高于均值");
        assert!(env.mean <= env.spread_max, "上界应不低于均值");
        assert!(
            (model.predict(&params).unwrap() - env.mean).abs() < 1e-12,
            "包络均值应与 predict 同值"
        );
        assert_eq!(env.trees, model.forest.len(), "树数 = 森林规模");

        // Constant forest: every tree holds the same leaf value; the
        // disagreement envelope degenerates to a point (min == max == mean)
        let const_rows: Vec<(Vec<f64>, f64)> = (0..8).map(|i| (vec![i as f64], 7.0)).collect();
        let constant = RandomForest::train(
            "win_rate",
            vec!["x".into()],
            const_rows,
            SurrogateSpec::new(3),
        )
        .unwrap();
        let const_params = std::collections::BTreeMap::from([("x".to_string(), 4.0_f64)]);
        let cenv = constant.predict_envelope(&const_params).unwrap();
        assert_eq!(cenv.spread_min, cenv.spread_max, "常数森林无分歧");
        assert_eq!(cenv.spread_min, cenv.mean, "无分歧时包络 = 均值");

        // Field-name lock: between-tree disagreement must not serialize with
        // confidence-interval semantics (downstream would draw a confidence
        // band from it)
        let text = serde_json::to_string(&env).unwrap();
        assert!(
            !text.contains("ci")
                && !text.contains("confidence")
                && !text.contains("interval")
                && !text.contains("band"),
            "树间分歧字段不得携带置信区间语义:{text}"
        );
        assert!(text.contains("spread_min") && text.contains("spread_max"));

        // Missing feature: same error channel as predict (no silent zero-fill)
        assert!(model.predict_envelope(&BTreeMap::new()).is_err());
        // The original training rows are not mutated by envelope calls
        assert_eq!(rows.len(), 18);
    }

    #[test]
    fn training_rows_filter_and_validation() {
        let results = vec![
            cand(&[("a", 1.0), ("b", 2.0)], 0.5),
            CandidateResult {
                values: cand(&[("a", 9.0), ("b", 9.0)], 0.0).values,
                status: CandidateStatus::ConfigError("越界".into()),
                metric_stats: Vec::new(),
                target_outcomes: Vec::new(),
            },
            cand(&[("a", 2.0), ("b", 3.0)], 0.6),
        ];
        let (features, rows) = training_rows(&results, MetricKey::WinRate).unwrap();
        assert_eq!(features, vec!["a".to_string(), "b".to_string()]);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0], (vec![1.0, 2.0], 0.5));

        // Mismatched parameter sets → error
        let bad = vec![
            cand(&[("a", 1.0)], 0.5),
            cand(&[("a", 1.0), ("b", 2.0)], 0.6),
        ];
        assert!(training_rows(&bad, MetricKey::WinRate).is_err());
        // Missing metric → error
        let no_metric = vec![CandidateResult {
            values: cand(&[("a", 1.0)], 0.0).values,
            status: CandidateStatus::Ok,
            metric_stats: vec![(MetricKey::ChurnRate, stats(0.1))],
            target_outcomes: Vec::new(),
        }];
        assert!(training_rows(&no_metric, MetricKey::WinRate).is_err());
        // All config errors → error
        let all_bad = vec![CandidateResult {
            values: cand(&[("a", 1.0)], 0.0).values,
            status: CandidateStatus::ConfigError("越界".into()),
            metric_stats: Vec::new(),
            target_outcomes: Vec::new(),
        }];
        assert!(training_rows(&all_bad, MetricKey::WinRate).is_err());
    }

    #[test]
    fn predict_missing_feature_model_roundtrip() {
        let model = RandomForest::train(
            "win_rate",
            vec!["a".into(), "b".into()],
            synth_rows(),
            SurrogateSpec::new(5),
        )
        .unwrap();
        let mut params = BTreeMap::new();
        params.insert("a".to_string(), 50.0);
        assert!(model.predict(&params).is_err());
        params.insert("b".to_string(), 5.0);
        let v = model.predict(&params).unwrap();
        assert!((50.0..=250.0).contains(&v), "预测 {} 越谱", v);

        let json = serde_json::to_string(&model).unwrap();
        let back: RandomForest = serde_json::from_str(&json).unwrap();
        assert_eq!(back.predict(&params).unwrap(), v);
    }

    #[test]
    fn hyperparam_validation() {
        let mut spec = SurrogateSpec::new(1);
        spec.trees = 0;
        assert!(spec.validate().is_err());
        spec.trees = 1;
        spec.max_depth = 0;
        assert!(spec.validate().is_err());
        spec.max_depth = 1;
        spec.min_samples_leaf = 0;
        assert!(spec.validate().is_err());
        spec.min_samples_leaf = 1;
        assert!(spec.validate().is_ok());
    }
}
