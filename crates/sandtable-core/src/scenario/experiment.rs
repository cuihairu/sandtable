//! YAML surface of experiment files (doc ch. 10/12): the sweep / optimize
//! section structures plus into_spec translation into
//! [`crate::sweep::SweepSpec`] / [`crate::optimize::OptimSpec`].

use std::collections::BTreeMap;

use serde::Deserialize;

use crate::optimize::{Direction, Objective, OptimMode, OptimSpec};
use crate::sweep::{ParamRange, SweepMode, SweepSpec, Target, TargetKind};
use crate::Error;

/// Sweep parameter range (the value of sweep/optimize.parameters; doc
/// ch. 12 map form: path as key). step serves grid sweeps only and can be
/// omitted for optimization; grid-mode validation rejects the default 0.0.
#[derive(Debug, Deserialize)]
struct RangeSpec {
    min: f64,
    max: f64,
    #[serde(default)]
    step: f64,
}

/// Constraint target (an item of sweep.targets; metric uses the name of a
/// [`crate::experiment::MetricKey`], kind defaults to hard).
#[derive(Debug, Deserialize)]
struct TargetYaml {
    metric: String,
    min: Option<f64>,
    max: Option<f64>,
    #[serde(default)]
    kind: TargetKind,
}

/// The sweep section of an experiment file (doc ch. 10/12). parameters
/// uses the map form, with keys being registry paths; this shape is the
/// YAML surface, translated by [`load_experiment_str`] into [`SweepSpec`]
/// before being handed to the sweep engine.
#[derive(Debug, Deserialize)]
#[serde(default)]
pub(super) struct SweepSection {
    mode: SweepMode,
    /// Replicate count defaults to 5 (doc ch. 11: R defaults to 5–10)
    replicates: u32,
    samples: u32,
    parameters: BTreeMap<String, RangeSpec>,
    targets: Vec<TargetYaml>,
}

impl Default for SweepSection {
    fn default() -> Self {
        Self {
            mode: SweepMode::default(),
            replicates: 5,
            samples: 0,
            parameters: BTreeMap::new(),
            targets: Vec::new(),
        }
    }
}

impl SweepSection {
    pub(super) fn into_spec(self) -> Result<SweepSpec, Error> {
        let parameters = self
            .parameters
            .into_iter()
            .map(|(path, r)| ParamRange {
                path,
                min: r.min,
                max: r.max,
                step: r.step,
            })
            .collect();
        let targets = self
            .targets
            .into_iter()
            .map(|t| {
                let metric = crate::experiment::MetricKey::parse(&t.metric).ok_or_else(|| {
                    Error::Config(format!(
                        "sweep.targets: 未知指标 {:?},可选: {:?}",
                        t.metric,
                        crate::experiment::MetricKey::ALL.map(|k| k.name())
                    ))
                })?;
                Ok(Target {
                    metric,
                    min: t.min,
                    max: t.max,
                    kind: t.kind,
                })
            })
            .collect::<Result<Vec<_>, Error>>()?;
        Ok(SweepSpec {
            mode: self.mode,
            parameters,
            replicates: self.replicates,
            samples: self.samples,
            targets,
        })
    }
}

/// The optimize section of an experiment file (doc ch. 12 automatic
/// optimization). parameters uses the same map form as sweep; elite /
/// mutation_* have default values.
#[derive(Debug, Deserialize)]
#[serde(default)]
pub(super) struct OptimSection {
    mode: OptimMode,
    replicates: u32,
    population: u32,
    generations: u32,
    elite: u32,
    mutation_rate: f64,
    mutation_scale: f64,
    parameters: BTreeMap<String, RangeSpec>,
    targets: Vec<TargetYaml>,
    objective: Option<ObjectiveYaml>,
    /// Pareto multi-objective (mode: pareto; mutually exclusive with
    /// objective, rejected by spec.validate)
    objectives: Vec<ObjectiveYaml>,
}

impl Default for OptimSection {
    fn default() -> Self {
        Self {
            mode: OptimMode::default(),
            replicates: 5,
            population: 8,
            generations: 5,
            elite: 2,
            mutation_rate: 0.3,
            mutation_scale: 0.2,
            parameters: BTreeMap::new(),
            targets: Vec::new(),
            objective: None,
            objectives: Vec::new(),
        }
    }
}

/// Ranking objective (an item of optimize.objective; direction defaults
/// to maximize).
#[derive(Debug, Deserialize)]
struct ObjectiveYaml {
    metric: String,
    #[serde(default)]
    direction: Direction,
}

impl OptimSection {
    pub(super) fn into_spec(self) -> Result<OptimSpec, Error> {
        let parameters = self
            .parameters
            .into_iter()
            .map(|(path, r)| ParamRange {
                path,
                min: r.min,
                max: r.max,
                step: r.step,
            })
            .collect();
        let targets = self
            .targets
            .into_iter()
            .map(|t| {
                let metric = crate::experiment::MetricKey::parse(&t.metric).ok_or_else(|| {
                    Error::Config(format!(
                        "optimize.targets: 未知指标 {:?},可选: {:?}",
                        t.metric,
                        crate::experiment::MetricKey::ALL.map(|k| k.name())
                    ))
                })?;
                Ok(Target {
                    metric,
                    min: t.min,
                    max: t.max,
                    kind: t.kind,
                })
            })
            .collect::<Result<Vec<_>, Error>>()?;
        let objective = match self.objective {
            None => None,
            Some(o) => {
                let metric = crate::experiment::MetricKey::parse(&o.metric).ok_or_else(|| {
                    Error::Config(format!(
                        "optimize.objective: 未知指标 {:?},可选: {:?}",
                        o.metric,
                        crate::experiment::MetricKey::ALL.map(|k| k.name())
                    ))
                })?;
                Some(Objective {
                    metric,
                    direction: o.direction,
                })
            }
        };
        let objectives = self
            .objectives
            .into_iter()
            .map(|o| {
                let metric = crate::experiment::MetricKey::parse(&o.metric).ok_or_else(|| {
                    Error::Config(format!(
                        "optimize.objectives: 未知指标 {:?},可选: {:?}",
                        o.metric,
                        crate::experiment::MetricKey::ALL.map(|k| k.name())
                    ))
                })?;
                Ok(Objective {
                    metric,
                    direction: o.direction,
                })
            })
            .collect::<Result<Vec<_>, Error>>()?;
        Ok(OptimSpec {
            mode: self.mode,
            parameters,
            replicates: self.replicates,
            targets,
            population: self.population,
            generations: self.generations,
            elite: self.elite,
            mutation_rate: self.mutation_rate,
            mutation_scale: self.mutation_scale,
            objective,
            objectives,
        })
    }
}
