//! Distribution testing (doc ch. 24 R1): a test bench for the random
//! primitives, **never on the simulation path** — same discipline as
//! DuckDB: after-the-fact verification, outside any simulation run.
//!
//! Pearson χ² = Σ(Oᵢ−Eᵢ)²/Eᵢ, df = independent buckets − 1; pass when
//! p ≥ α. Semantics cross-checked against SciPy `stats.chisquare` (not a
//! runtime dependency; the conventions are cross-validated).

use crate::Error;

/// Lower bound on a bucket's expected count (Cochran 1954 classic rule):
/// buckets below it are merged with neighbors first, otherwise the χ²
/// approximation distorts and the test is invalid.
pub const MIN_EXPECTED: f64 = 5.0;

/// χ² test result.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ChiSquare {
    /// Test statistic Σ(Oᵢ−Eᵢ)²/Eᵢ
    pub stat: f64,
    /// Degrees of freedom (independent buckets − 1)
    pub df: usize,
    /// p value (χ² survival function evaluated at stat)
    pub p_value: f64,
}

impl ChiSquare {
    /// Passes when p ≥ α.
    pub fn pass(&self, alpha: f64) -> bool {
        self.p_value >= alpha
    }
}

/// Pearson χ²: observed / expected equal length, at least 2 buckets, all
/// expected counts positive.
pub fn chi_square(observed: &[f64], expected: &[f64]) -> Result<ChiSquare, Error> {
    if observed.len() != expected.len() {
        return Err(Error::Config(format!(
            "观测桶 {} 与期望桶 {} 不等长",
            observed.len(),
            expected.len()
        )));
    }
    if observed.len() < 2 {
        return Err(Error::Config("至少 2 个桶才能做 χ² 检验".into()));
    }
    // I-033 · is_finite also catches +inf: the old check `<= 0.0 || is_nan()`
    // let +inf through, and the stat computation (o-e)²/e produced
    // inf/inf = NaN, silently yielding a NaN statistic
    if expected.iter().any(|&e| !e.is_finite() || e <= 0.0) {
        return Err(Error::Config("期望计数必须为正的有限数".into()));
    }
    let stat: f64 = observed
        .iter()
        .zip(expected.iter())
        .map(|(&o, &e)| (o - e).powi(2) / e)
        .sum();
    let df = observed.len() - 1;
    Ok(ChiSquare {
        stat,
        df,
        p_value: p_value(stat, df),
    })
}

/// Cochran bucket merging: buckets with expectation < min_expected are
/// merged into a neighbor (I-033 comment correction: bucket selection is
/// **smallest expectation first** (`min_by` total_cmp, ties to the lower
/// index), not a left-to-right scan; merge direction prefers left, the first
/// bucket merges right), round by round until all buckets qualify or fewer
/// than 2 remain. df drops accordingly after merging.
pub fn merge_buckets(
    observed: &[f64],
    expected: &[f64],
    min_expected: f64,
) -> (Vec<f64>, Vec<f64>) {
    let mut o: Vec<f64> = observed.to_vec();
    let mut e: Vec<f64> = expected.to_vec();
    loop {
        if o.len() < 2 {
            break;
        }
        let Some(i) = e
            .iter()
            .enumerate()
            .filter(|(_, &v)| v < min_expected)
            .min_by(|(i, &v), (j, &w)| v.total_cmp(&w).then(i.cmp(j)))
            .map(|(i, _)| i)
        else {
            break;
        };
        let (keep, drop) = if i == 0 { (0usize, 1usize) } else { (i - 1, i) };
        o[keep] += o[drop];
        e[keep] += e[drop];
        o.remove(drop);
        e.remove(drop);
    }
    (o, e)
}

/// χ²(df) survival function: P(X ≥ stat) = Q(df/2, stat/2), where Q is the
/// regularized upper incomplete gamma.
pub fn p_value(stat: f64, df: usize) -> f64 {
    if df == 0 {
        return f64::NAN;
    }
    if stat <= 0.0 {
        return 1.0;
    }
    gammq(df as f64 / 2.0, stat / 2.0)
}

/// Standard normal CDF Φ(x), obtained via the regularized incomplete gamma
/// at a = ½:
/// x ≥ 0 → ½·(1 + P(½, x²/2)); x < 0 → ½·(1 − P(½, x²/2)).
/// Reuses the same series / continued fraction — **zero new approximations**
/// (error on the order of the ln Γ one).
pub fn normal_cdf(x: f64) -> f64 {
    let p = gammp(0.5, 0.5 * x * x);
    if x >= 0.0 {
        0.5 * (1.0 + p)
    } else {
        0.5 * (1.0 - p)
    }
}

/// Normal bucketing (doc ch. 24 R3): splits [μ − spread·σ, μ + spread·σ]
/// evenly into `buckets` buckets; samples outside the range join the first /
/// last bucket (tail mass goes into the expectation, nothing lost);
/// expected count = n·(Φ(bᵢ) − Φ(bᵢ₋₁)). Returns (observed, expected),
/// ready to feed [`chi_square`] after Cochran merging.
pub fn normal_buckets(
    samples: &[f64],
    mu: f64,
    sigma: f64,
    buckets: usize,
    spread: f64,
) -> Result<(Vec<f64>, Vec<f64>), Error> {
    if buckets < 2 {
        return Err(Error::Config("正态分桶至少 2 桶".into()));
    }
    if !mu.is_finite() || !sigma.is_finite() || sigma <= 0.0 || !spread.is_finite() || spread <= 0.0
    {
        return Err(Error::Config(
            "正态分桶需要有限 mu、正 sigma 与正 spread(σ 的倍数)".into(),
        ));
    }
    let lo = mu - spread * sigma;
    let hi = mu + spread * sigma;
    let step = (hi - lo) / buckets as f64;
    let mut observed = vec![0.0f64; buckets];
    for &x in samples {
        if x <= lo {
            observed[0] += 1.0;
        } else if x >= hi {
            observed[buckets - 1] += 1.0;
        } else {
            let i = ((x - lo) / step).floor() as usize;
            observed[i.min(buckets - 1)] += 1.0;
        }
    }
    let n = samples.len() as f64;
    let mut edges = vec![normal_cdf((lo - mu) / sigma)];
    for i in 1..=buckets {
        edges.push(normal_cdf((lo + i as f64 * step - mu) / sigma));
    }
    let mut expected: Vec<f64> = (0..buckets)
        .map(|i| n * (edges[i + 1] - edges[i]))
        .collect();
    // The first/last buckets absorb the ±∞ tail mass (aligned with the
    // observed side's "out-of-range samples join the first/last bucket";
    // expected sum = n, otherwise χ² carries a systematic bias)
    expected[0] = n * edges[1];
    expected[buckets - 1] = n * (1.0 - edges[buckets - 1]);
    Ok((observed, expected))
}

/// Q(a, x) = 1 − P(a, x): series (P) for x < a+1, continued fraction (Q)
/// otherwise.
fn gammq(a: f64, x: f64) -> f64 {
    if x < a + 1.0 {
        1.0 - gammp(a, x)
    } else {
        gammp_cf(a, x)
    }
}

/// Series expansion of P(a, x) (converges for x < a+1).
fn gammp(a: f64, x: f64) -> f64 {
    if x <= 0.0 {
        return 0.0;
    }
    let mut ap = a;
    let mut sum = 1.0 / a;
    let mut del = sum;
    for _ in 0..1000 {
        ap += 1.0;
        del *= x / ap;
        sum += del;
        if del.abs() < sum.abs() * 1e-15 {
            break;
        }
    }
    sum * (-x + a * x.ln() - ln_gamma(a)).exp()
}

/// Continued fraction for Q(a, x) (modified Lentz method, converges for
/// x ≥ a+1).
fn gammp_cf(a: f64, x: f64) -> f64 {
    const TINY: f64 = 1e-300;
    let mut b = x + 1.0 - a;
    let mut c = 1.0 / TINY;
    let mut d = 1.0 / b;
    let mut h = d;
    for i in 1..1000 {
        let an = -(i as f64) * (i as f64 - a);
        b += 2.0;
        d = an * d + b;
        if d.abs() < TINY {
            d = TINY;
        }
        c = b + an / c;
        if c.abs() < TINY {
            c = TINY;
        }
        d = 1.0 / d;
        let del = d * c;
        h *= del;
        if (del - 1.0).abs() < 1e-15 {
            break;
        }
    }
    h * (-x + a * x.ln() - ln_gamma(a)).exp()
}

/// ln Γ(x), x > 0.5: Lanczos g=7 approximation (NR coefficients,
/// |ε| < 2×10⁻¹⁰).
fn ln_gamma(x: f64) -> f64 {
    const COF: [f64; 6] = [
        76.180_091_729_471_46,
        -86.505_320_329_416_77,
        24.014_098_240_830_91,
        -1.231_739_572_450_155,
        0.120_865_097_386_617_9e-2,
        -0.539_523_938_495_3e-5,
    ];
    let y = x;
    let mut tmp = y + 5.5;
    tmp -= (y + 0.5) * tmp.ln();
    let mut ser = 1.000_000_000_190_015;
    for (i, &c) in COF.iter().enumerate() {
        ser += c / (y + 1.0 + i as f64);
    }
    -tmp + (2.506_628_274_631_000_5 * ser / y).ln()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Chi-square critical values against the standard χ² table:
    /// stat=3.8415/df=1 → p≈0.05; stat=10.828/df=1 → p≈0.001. The p-value
    /// convention matches scipy chisquare.
    #[test]
    fn p_value_against_critical_table() {
        let p1 = p_value(3.8415, 1);
        assert!((p1 - 0.05).abs() < 1e-3, "p = {p1}");
        let p2 = p_value(10.828, 1);
        assert!((p2 - 0.001).abs() < 1e-4, "p = {p2}");
        assert_eq!(p_value(0.0, 5), 1.0);
        assert!(p_value(5.991, 2) > 0.049 && p_value(5.991, 2) < 0.051);
    }

    #[test]
    fn chi_square_uniform_passes_deviation_fails() {
        // Perfectly uniform → p = 1
        let chi = chi_square(&[500.0; 4], &[500.0; 4]).unwrap();
        assert!((chi.stat - 0.0).abs() < 1e-12);
        assert_eq!(chi.df, 3);
        assert!(chi.p_value > 0.999);
        // Slight deviation still passes α=0.01
        let chi = chi_square(&[505.0, 495.0, 498.0, 502.0], &[500.0; 4]).unwrap();
        assert!(chi.pass(0.01), "轻偏离应过 α=0.01: p={}", chi.p_value);
        // Severe deviation → fails
        let chi = chi_square(&[800.0, 100.0, 50.0, 50.0], &[250.0; 4]).unwrap();
        assert!(!chi.pass(0.01), "重偏离应失败: p={}", chi.p_value);
    }

    #[test]
    fn bucket_merging_when_expected_low() {
        // A bucket with expectation 2.0 (< 5) merges into its left neighbor
        let (o, e) = merge_buckets(
            &[10.0, 10.0, 2.0, 20.0],
            &[10.0, 10.0, 2.0, 20.0],
            MIN_EXPECTED,
        );
        assert_eq!(o.len(), 3);
        assert_eq!(o, &[10.0, 12.0, 20.0]);
        assert!(
            e.iter().all(|&v| v >= MIN_EXPECTED),
            "合并后 {e:?} 仍有桶低于阈值"
        );
        // All buckets qualify: no merging
        let (o, e) = merge_buckets(&[1.0; 5], &[5.0; 5], MIN_EXPECTED);
        assert_eq!(o.len(), 5);
        assert_eq!(o, &[1.0; 5]);
        assert_eq!(e, &[5.0; 5]);
        // Extreme: both buckets short → merged into 1 (the caller should
        // judge the sample insufficient)
        let (o, _e) = merge_buckets(&[3.0, 4.0], &[3.0, 4.0], MIN_EXPECTED);
        assert_eq!(o.len(), 1);
        assert_eq!(o, &[7.0]);
    }

    #[test]
    fn chi_square_input_validation() {
        assert!(chi_square(&[1.0], &[1.0]).is_err(), "单桶不可检验");
        assert!(chi_square(&[1.0, 2.0], &[1.0, 2.0, 3.0]).is_err(), "不等长");
        assert!(chi_square(&[1.0, 2.0], &[1.0, 0.0]).is_err(), "零期望");
        assert!(chi_square(&[1.0, 2.0], &[1.0, -1.0]).is_err(), "负期望");
        assert!(
            chi_square(&[1.0, 2.0], &[1.0, f64::INFINITY]).is_err(),
            "+inf 期望(I-033:放过会算出 NaN 统计量)"
        );
        assert!(
            chi_square(&[1.0, 2.0], &[1.0, f64::NAN]).is_err(),
            "NaN 期望"
        );
    }

    #[test]
    fn uniform_10k_samples_pass() {
        // R1 acceptance: 100k uniform samples pass χ² (10 buckets)
        use crate::rng::{DayRng, Purpose};
        let buckets = 10usize;
        let mut rng = DayRng::new(42, 7, 3);
        let mut obs = vec![0.0f64; buckets];
        for _ in 0..100_000 {
            let u = rng.draw(Purpose::Shuffle).f64();
            let b = (u * buckets as f64).floor() as usize;
            obs[b.min(buckets - 1)] += 1.0;
        }
        let exp = vec![10_000.0; buckets];
        let (o, e) = merge_buckets(&obs, &exp, MIN_EXPECTED);
        let chi = chi_square(&o, &e).unwrap();
        assert!(chi.pass(0.01), "均匀 χ² {} p={}", chi.stat, chi.p_value);
    }

    #[test]
    fn deviating_distribution_10k_fails() {
        // Biased sampling (first 5 buckets doubled) should be caught at α=0.01
        use crate::rng::{DayRng, Purpose};
        let buckets = 10usize;
        let mut rng = DayRng::new(42, 7, 3);
        let mut obs = vec![0.0f64; buckets];
        for _ in 0..100_000 {
            let u = rng.draw(Purpose::Shuffle).f64();
            let biased = (u * 10.0).floor() as usize;
            let b = if biased < 5 { biased } else { biased - 5 };
            obs[b] += 1.0;
        }
        let exp = vec![10_000.0; buckets];
        let (o, e) = merge_buckets(&obs, &exp, MIN_EXPECTED);
        let chi = chi_square(&o, &e).unwrap();
        assert!(!chi.pass(0.01), "有偏分布应失败: p={}", chi.p_value);
    }

    /// Φ against the standard table: Φ(0)=0.5, Φ(1)≈0.8413, Φ(2)≈0.9772,
    /// Φ(1.96)=0.975, Φ(−1.96)=0.025 (symmetry).
    #[test]
    fn normal_cdf_against_standard_table() {
        assert_eq!(normal_cdf(0.0), 0.5);
        assert!(
            (normal_cdf(1.0) - 0.8413).abs() < 1e-4,
            "{}",
            normal_cdf(1.0)
        );
        assert!(
            (normal_cdf(2.0) - 0.9772).abs() < 1e-4,
            "{}",
            normal_cdf(2.0)
        );
        assert!((normal_cdf(1.96) - 0.975).abs() < 1e-4);
        assert!((normal_cdf(-1.96) - 0.025).abs() < 1e-4);
        assert!((normal_cdf(-3.0) - 0.00135).abs() < 1e-5);
    }

    /// Normal bucketing validation: invalid buckets / sigma / spread each
    /// raise their own error.
    #[test]
    fn normal_buckets_input_validation() {
        let xs = [0.0f64; 10];
        assert!(normal_buckets(&xs, 0.0, 1.0, 1, 3.0).is_err(), "单桶");
        assert!(normal_buckets(&xs, 0.0, 0.0, 10, 3.0).is_err(), "sigma 0");
        assert!(normal_buckets(&xs, 0.0, -1.0, 10, 3.0).is_err(), "负 sigma");
        assert!(normal_buckets(&xs, 0.0, 1.0, 10, 0.0).is_err(), "spread 0");
        assert!(normal_buckets(&xs, f64::NAN, 1.0, 10, 3.0).is_err());
        // Valid input: expected sum = n, observed sum = n
        let xs: Vec<f64> = (0..1000).map(|i| i as f64 * 0.01).collect();
        let (o, e) = normal_buckets(&xs, 5.0, 1.0, 20, 3.0).unwrap();
        assert!((o.iter().sum::<f64>() - 1000.0).abs() < 1e-9);
        assert!((e.iter().sum::<f64>() - 1000.0).abs() < 1e-9);
    }

    /// R3 acceptance: 100k normal samples, 20 buckets (±3σ), all pass χ²;
    /// out-of-range samples join the first/last buckets, expectations carry
    /// the tail mass.
    #[test]
    fn normal_100k_samples_pass() {
        use crate::rng::{DayRng, Purpose};
        let (mu, sigma) = (7.0, 2.5);
        let mut rng = DayRng::new(2026, 1, 0);
        let samples: Vec<f64> = (0..100_000)
            .map(|_| rng.normal(Purpose::Normal, mu, sigma))
            .collect();
        let (o, e) = normal_buckets(&samples, mu, sigma, 20, 3.0).unwrap();
        let (o, e) = merge_buckets(&o, &e, MIN_EXPECTED);
        let chi = chi_square(&o, &e).unwrap();
        assert!(chi.pass(0.01), "正态 χ² {} p={}", chi.stat, chi.p_value);
    }

    /// Uniform samples against normal expectations: center-bucket observed
    /// counts are off by orders of magnitude; α=0.01 must catch it.
    #[test]
    fn normal_chi_square_rejects_uniform() {
        use crate::rng::{DayRng, Purpose};
        let (mu, sigma) = (0.0, 1.0);
        let mut rng = DayRng::new(42, 7, 3);
        let samples: Vec<f64> = (0..100_000)
            .map(|_| (rng.draw(Purpose::Shuffle).f64() - 0.5) * 6.0)
            .collect();
        let (o, e) = normal_buckets(&samples, mu, sigma, 20, 3.0).unwrap();
        let (o, e) = merge_buckets(&o, &e, MIN_EXPECTED);
        let chi = chi_square(&o, &e).unwrap();
        assert!(
            !chi.pass(0.01),
            "均匀样本喂正态期望应失败: p={}",
            chi.p_value
        );
    }
}
