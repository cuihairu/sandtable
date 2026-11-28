//! Optimization engine surface: the optimize main loop (evolutionary /
//! Pareto) and uniform sampling of the initial population.

use super::fitness::{Fitness, ParetoFit};
use super::ranking::Ranking;
use super::result::OptimResult;
use super::spec::{OptimMode, OptimSpec};
use crate::config::SimConfig;
use crate::experiment::MetricKey;
use crate::sweep::{run_candidate, CandidateResult, ParamRange, SweepRng};
use crate::Error;
use std::collections::BTreeMap;

/// Run the optimization (pure kernel, single-threaded, generation-by-generation
/// dependency; doc ch. 12). Evolutionary and Pareto share the main loop:
/// fitness shape, elite order, and tournament branch inside [`Ranking`]; the
/// sampling/crossover/mutation sequences are identical in both modes (RNG
/// consumption order unchanged).
pub fn optimize(base: &SimConfig, spec: &OptimSpec) -> Result<OptimResult, Error> {
    spec.validate()?;
    // Objective availability backstop (audit remediation P1; the loader
    // scenario::load_optimize_str already pre-checks, this covers direct calls
    // that bypass the loader): objectives/objective on metrics without values
    // would be silently skipped in run_candidate.
    let check_metric = |m: MetricKey| -> Result<(), Error> {
        if let Some(reason) = m.unavailable_reason(base) {
            return Err(Error::Config(format!("optimize: {reason}")));
        }
        Ok(())
    };
    for t in &spec.targets {
        check_metric(t.metric)?;
    }
    for o in &spec.objectives {
        check_metric(o.metric)?;
    }
    if let Some(o) = &spec.objective {
        check_metric(o.metric)?;
    }
    let eval_spec = spec.eval_spec();

    // The optimization stream is separate from the sweep stream: a sweep and
    // an optimization with the same base_seed do not share sampling sequences
    let mut rng = SweepRng::new(base.base_seed ^ 0x9E37_79B9_7F4A_7C15);
    let pop_n = spec.population as usize;
    let offspring_n = pop_n - spec.elite as usize;
    let hard_total = spec.targets.len() as u32;

    // Initial population: uniform over each dimension's [min, max]
    let mut pop: Vec<BTreeMap<String, f64>> = (0..pop_n)
        .map(|_| sample_uniform(&spec.parameters, &mut rng))
        .collect();
    let mut results: Vec<CandidateResult> = pop
        .iter()
        .map(|v| run_candidate(base, &eval_spec, v))
        .collect();

    let mut evaluated = pop_n;
    let mut ranking = Ranking::compute(spec.mode, &results, spec);
    let mut history = vec![ranking.gen_stats(0, &results, spec, hard_total, pop_n)];
    let mut all: Vec<CandidateResult> = results.clone();
    // evolutionary accumulates the all-history best generation by generation
    // (pareto only answers the final front, see final_best)
    let mut best: Option<(Fitness, CandidateResult)> = None;

    for gen in 1..=spec.generations {
        // Elites: the top elite by descending fitness
        let elites = ranking.elite_order(spec.elite as usize);

        // Offspring: tournament (size 2) × per-dimension uniform crossover ×
        // uniform mutation
        let mut offspring = Vec::with_capacity(offspring_n);
        while offspring.len() < offspring_n {
            let pa = ranking.tournament(&mut rng);
            let pb = ranking.tournament(&mut rng);
            let mut child = BTreeMap::new();
            for p in &spec.parameters {
                let va = pop[pa].get(&p.path).copied().unwrap_or(p.min);
                let vb = pop[pb].get(&p.path).copied().unwrap_or(p.min);
                let v = if rng.next_f64() < 0.5 { va } else { vb };
                let v = if rng.next_f64() < spec.mutation_rate {
                    let w = p.max - p.min;
                    (v + (rng.next_f64() * 2.0 - 1.0) * spec.mutation_scale * w).clamp(p.min, p.max)
                } else {
                    v
                };
                child.insert(p.path.clone(), v);
            }
            offspring.push(child);
        }
        let off_results: Vec<CandidateResult> = offspring
            .iter()
            .map(|v| run_candidate(base, &eval_spec, v))
            .collect();
        evaluated += offspring_n;
        all.extend(off_results.iter().cloned());

        // Merge: elites verbatim + offspring. pop and results swap
        // generations in sync — elite genes re-enter the mating pool
        // (pre-fix bug: pop stayed at the initial population, so from
        // generation 2 on pop[pa] read the initial genes, the genes of
        // tournament-selected current individuals were ignored, and the GA
        // degenerated into recombination of the initial population)
        let mut next_results = Vec::with_capacity(pop_n);
        let mut next_pop = Vec::with_capacity(pop_n);
        for &e in &elites {
            next_results.push(results[e].clone());
            next_pop.push(pop[e].clone());
        }
        next_results.extend(off_results);
        next_pop.extend(offspring);
        results = next_results;
        pop = next_pop;

        ranking = Ranking::compute(spec.mode, &results, spec);
        history.push(ranking.gen_stats(gen, &results, spec, hard_total, offspring_n));
        if spec.mode == OptimMode::Evolutionary {
            for r in &results {
                let f = Fitness::of(r, spec.objective.as_ref());
                match best {
                    None => best = Some((f, r.clone())),
                    Some((bf, _)) if f.better(bf) => best = Some((f, r.clone())),
                    _ => {}
                }
            }
        }
    }

    let (best_fitness, best, front0) = match spec.mode {
        OptimMode::Evolutionary => (
            best.as_ref().map(|(f, _)| *f),
            best.map(|(_, r)| r),
            Vec::new(),
        ),
        OptimMode::Pareto => {
            // A final generation with no valid front = all candidates are
            // config errors (audit remediation P2: the previous expect panicked
            // directly; now returned as a readable error)
            let (max_pass, front) = ranking.pareto_front().ok_or_else(|| {
                Error::Config("寻优无有效前沿:所有候选均为配置错误,请检查参数范围与基础配置".into())
            })?;
            let candidates: Vec<CandidateResult> =
                front.iter().map(|&i| results[i].clone()).collect();
            let (rep, best) = match front.first() {
                None => (None, None),
                Some(&i) => (
                    Some(Fitness {
                        hard_pass: max_pass,
                        score: ParetoFit::objective_values(&results[i], &spec.objectives)
                            .first()
                            .copied()
                            .unwrap_or(f64::NEG_INFINITY),
                    }),
                    Some(results[i].clone()),
                ),
            };
            (rep, best, candidates)
        }
    };
    Ok(OptimResult {
        spec: spec.clone(),
        best,
        best_fitness,
        history,
        all,
        evaluated,
        total_sims: evaluated * spec.replicates as usize,
        front0,
    })
}

fn sample_uniform(parameters: &[ParamRange], rng: &mut SweepRng) -> BTreeMap<String, f64> {
    parameters
        .iter()
        .map(|p| {
            let v = p.min + rng.next_f64() * (p.max - p.min);
            (p.path.clone(), v)
        })
        .collect()
}
