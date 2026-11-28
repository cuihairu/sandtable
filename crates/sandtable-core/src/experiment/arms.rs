//! Entry point of A/B two-arm CRN paired comparison: both arms' configs +
//! both arms' finished results enter the kernel, and the verdict comes
//! straight from [`compare`]; pairing premises all fail explicitly, never
//! silently degrade.
use super::metric::MetricKey;
use super::stats::{compare, Comparison};

/// Entry point of the A/B two-arm CRN paired comparison (WB-03.10): both
/// arms' configs + both arms' **finished** result arrays enter the kernel,
/// and the verdict comes straight from [`compare`] — the bridge layers
/// (wasm / desktop) only do YAML → SimConfig and results JSON → RunMetrics
/// deserialization; all statistical verdicts live in the kernel and the
/// front-end computes none of its own.
///
/// Pairing premises all fail explicitly here, never silently degrade:
/// - both arms' base_seed must match (CRN pairs by replicate index; with
///   seeds misaligned the paired differences are meaningless);
/// - a metric unavailable in either arm (insufficient days / gacha / loot
///   unconfigured, [`MetricKey::unavailable_reason`]) errors out directly,
///   no single-arm skipping;
/// - both arms' replicate counts are equal and non-zero;
/// - if some replicate's [`MetricKey::extract`] is None (this metric does
///   not produce a value on that arm) it errors out, never filled with 0
///   (WB-03.02 missing-value semantics).
pub fn compare_arms(
    cfg_a: &crate::config::SimConfig,
    cfg_b: &crate::config::SimConfig,
    key: MetricKey,
    arm_a: &[crate::metrics::RunMetrics],
    arm_b: &[crate::metrics::RunMetrics],
) -> crate::Result<Comparison> {
    if cfg_a.base_seed != cfg_b.base_seed {
        return Err(crate::Error::Config(format!(
            "双臂 base_seed 不一致(base={} cand={}),CRN 成对比较要求同种子",
            cfg_a.base_seed, cfg_b.base_seed
        )));
    }
    let name = key.name();
    if let Some(reason) = key.unavailable_reason(cfg_a) {
        return Err(crate::Error::Config(format!(
            "指标 {name} 在 base 臂不可用:{reason}"
        )));
    }
    if let Some(reason) = key.unavailable_reason(cfg_b) {
        return Err(crate::Error::Config(format!(
            "指标 {name} 在 cand 臂不可用:{reason}"
        )));
    }
    if arm_a.is_empty() || arm_a.len() != arm_b.len() {
        return Err(crate::Error::Config(format!(
            "双臂 replicate 数不一致或为 0(base={} cand={}),CRN 成对要求等长非零",
            arm_a.len(),
            arm_b.len()
        )));
    }
    let extract_all = |arm: &[crate::metrics::RunMetrics]| -> crate::Result<Vec<f64>> {
        arm.iter()
            .enumerate()
            .map(|(i, m)| {
                key.extract(m).ok_or_else(|| {
                    crate::Error::Config(format!(
                        "指标 {name} 在 replicate {i} 不可用(extract None),\
                             不用 0 填充;检查该臂的快照日/系统配置"
                    ))
                })
            })
            .collect()
    };
    let vals_a = extract_all(arm_a)?;
    let vals_b = extract_all(arm_b)?;
    Ok(compare(name, &vals_a, &vals_b))
}
