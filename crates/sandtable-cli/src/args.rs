//! Command-line argument surface (clap derive): global Cli / subcommand tree /
//! common overrides. Parsing only — no file or kernel access; dispatch lives
//! in main.rs's run().

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};

use sandtable_core as core;

#[derive(Parser)]
#[command(
    name = "sandtable",
    version,
    about = "配置驱动的游戏系统数字沙盘(Phase 2:YAML 场景配置 + 硬编码最小 RPG)"
)]
pub(crate) struct Cli {
    #[command(subcommand)]
    pub(crate) cmd: Cmd,
}

#[derive(Subcommand)]
pub(crate) enum Cmd {
    /// Run a simulation; SCENARIO is a YAML scenario file (built-in defaults
    /// when omitted)
    Simulate {
        /// YAML scenario file
        scenario: Option<PathBuf>,
        #[command(flatten)]
        over: Overrides,
        /// Replicate count (1 by default; increase to smooth metrics)
        #[arg(long, default_value_t = 1)]
        replicates: u32,
        /// Output directory (writes report.json and days.csv)
        #[arg(long)]
        out: Option<PathBuf>,
        /// Also write Parquet output (day_stats / power_snapshots / cohort,
        /// doc ch. 09 data contract; same source as days.csv, taking the
        /// first replicate). Requires building this CLI with --features parquet.
        #[cfg(feature = "parquet")]
        #[arg(long)]
        parquet: bool,
    },
    /// A/B comparison: arms differ only in warrior.attack, paired with the
    /// same seed (CRN)
    Compare {
        /// YAML scenario file
        scenario: Option<PathBuf>,
        #[command(flatten)]
        over: Overrides,
        #[arg(long, default_value_t = 100)]
        attack_a: i64,
        #[arg(long, default_value_t = 105)]
        attack_b: i64,
        /// Replicates per arm
        #[arg(long, default_value_t = 12)]
        replicates: u32,
        /// Comparison metric: retention_d7 | retention_d3 | win_rate |
        /// gold_per_player | power_p50 | churn_rate | gacha_pulls_to_hit |
        /// loot_gold_per_player
        #[arg(long, default_value = "retention_d7")]
        metric: String,
        /// Output directory (writes comparison.json)
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Parameter sweep: read an experiment file (scenario + model + sweep
    /// sections), evaluate candidates in parallel, write the candidate list
    /// and summary tables (doc ch. 12)
    Sweep {
        /// Experiment YAML file
        experiment: PathBuf,
        /// Override sweep.replicates (may be lowered temporarily for a coarse
        /// screen)
        #[arg(long)]
        replicates: Option<u32>,
        /// Output directory (candidates.csv / summary.csv / sweep.json,
        /// default ./sweep-out)
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Parameter optimization: read an optimization experiment file (scenario
    /// + model + optimize sections); the evolutionary algorithm searches for
    ///
    /// feasible points generation by generation (doc ch. 12 automatic
    /// optimization; serial generations are algorithmic semantics)
    Optimize {
        /// Experiment YAML file
        experiment: PathBuf,
        /// Override optimize.replicates (may be lowered temporarily for a
        /// coarse screen)
        #[arg(long)]
        replicates: Option<u32>,
        /// Output directory (opt.json / candidates.csv, default ./opt-out)
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Random-forest surrogate: train / predict / feature importance from
    /// sweep artifacts (doc ch. 12 automatic optimization; read-only artifacts,
    /// never on the simulation path)
    Surrogate {
        #[command(subcommand)]
        action: SurrogateAction,
    },
    /// Distribution testing: uniform / weighted / normal χ² tests (doc ch. 24
    /// R1/R3; a test bench, never on the simulation path)
    Disttest {
        #[command(subcommand)]
        action: DisttestAction,
    },
    /// Generate a new scenario/experiment scaffold: scenario YAML + baseline
    /// parameter table + experiment draft + README (templates live in cli
    /// `scaffold/templates/`; the web wizard reuses the same templates)
    Scaffold {
        /// Scenario name (starts with a letter; letters/digits/`-`/`_`,
        /// length ≤ 64)
        name: String,
        /// Output directory (creates the `<name>/` four-file set inside it;
        /// default: current directory)
        #[arg(long, default_value = ".")]
        out: PathBuf,
    },
    /// Validate a scenario file / parameter combination
    Validate {
        /// YAML scenario file
        scenario: Option<PathBuf>,
        #[command(flatten)]
        over: Overrides,
    },
    /// SQL after-the-fact exploration of result datasets (doc ch. 09/10;
    /// feature duckdb)
    #[cfg(feature = "duckdb")]
    Query {
        /// Input data files (CSV / Parquet); view name = file stem
        #[arg(required = true)]
        inputs: Vec<PathBuf>,
        /// SQL query (references inputs by view name)
        #[arg(long)]
        sql: String,
        /// Write results to CSV (default: table output to stdout)
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Balance recommendation: read sweep artifacts, recompute sensitivity
    /// and single-axis recommended intervals (doc ch. 14/15)
    Recommend {
        /// Experiment YAML file (reads the baseline config)
        experiment: PathBuf,
        /// Sweep output directory or sweep.json path
        sweep_json: PathBuf,
        /// Write the sensitivity matrix and recommendations to JSON (for
        /// reuse by the reporting layer)
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// HTML report: render on-disk artifacts into a single HTML file
    /// (doc ch. 09/10)
    Report {
        /// Result directories or artifact files (multiple allowed; renders
        /// whatever it finds)
        #[arg(required = true)]
        inputs: Vec<PathBuf>,
        /// Output HTML path (default ./report.html)
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Parameter table import/export: flat CSV ↔ registry numeric parameters
    /// (doc ch. 09/10)
    Params {
        #[command(subcommand)]
        cmd: ParamsCmd,
    },
    /// Project packaging: scenarios / experiments (optionally artifacts) →
    /// a single .sandtable archive (doc ch. 09/10)
    Project {
        #[command(subcommand)]
        cmd: ProjectCmd,
    },
    /// Excel workflow package: artifact directory → multi-sheet .xlsx
    /// (read-only deliverable, doc ch. 09)
    Workbook {
        /// Artifact directory (the --out of simulate / sweep / compare)
        #[arg(required = true)]
        dir: PathBuf,
        /// Output .xlsx path (default <artifact dir>/sandbox.xlsx)
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Generate an example scenario skeleton (defaults + comments, editable
    /// and runnable as-is)
    Init {
        /// Target path (default ./scenario.yaml)
        path: Option<PathBuf>,
        /// Overwrite if it already exists
        #[arg(long)]
        force: bool,
    },
    /// Analysis script execution surface: explicitly runs a Python script
    /// (scripts/scripting-design.md §5 execution policy — print script path
    /// and content hash, process isolation + timeout; `--data` paths are
    /// treated as read-only inputs and checked for changes afterwards. Local
    /// CPython has no true sandbox: safety rests on process isolation and
    /// execution policy, not the language layer; this subcommand is for the
    /// author running their own scripts locally, not a hosted "run other
    /// people's scripts" service). Note the distinction: MCP
    /// `sandtable_analyze` provides four built-in analyses (ab_compare /
    /// daily_aggregate / kpi_summary / recommend), while this subcommand
    /// executes user scripts.
    Analyze {
        /// Python script path
        script: PathBuf,
        /// Read-only input data paths (file or directory, repeatable; the
        /// content manifest must match before and after — any modification
        /// fails the run)
        #[arg(long = "data")]
        data: Vec<PathBuf>,
        /// Timeout in seconds (default 600; on timeout the process group is
        /// killed, exit code 124)
        #[arg(long, default_value_t = 600)]
        timeout: u64,
        /// Interpreter (default python3, falls back to python)
        #[arg(long)]
        python: Option<PathBuf>,
        /// Remaining arguments passed to the script (after `--`, forwarded
        /// verbatim)
        #[arg(last = true)]
        script_args: Vec<String>,
    },
}

#[derive(Subcommand)]
pub(crate) enum SurrogateAction {
    /// Train: sweep artifacts → random-forest model (model.json)
    Train {
        /// Sweep output directory or sweep.json path
        sweep_json: PathBuf,
        /// Training target metric (retention_d7 | retention_d3 | win_rate |
        /// gold_per_player | power_p50 | churn_rate | gacha_pulls_to_hit |
        /// loot_gold_per_player)
        #[arg(long, default_value = "retention_d7")]
        metric: String,
        /// Number of trees
        #[arg(long, default_value_t = core::surrogate::DEFAULT_TREES)]
        trees: u32,
        /// Maximum depth
        #[arg(long, default_value_t = core::surrogate::DEFAULT_MAX_DEPTH)]
        max_depth: u32,
        /// Minimum samples per leaf
        #[arg(long, default_value_t = core::surrogate::DEFAULT_MIN_SAMPLES_LEAF)]
        min_samples_leaf: usize,
        /// Forest seed (each tree derives in sequence; same seed, same
        /// forest)
        #[arg(long, default_value_t = 42)]
        seed: u64,
        /// Model output path (default ./model.json)
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Predict: model + parameter JSON object → metric prediction (including
    /// the spread across all trees)
    Predict {
        /// Model file (train output)
        model: PathBuf,
        /// Parameter JSON object (keys = parameter paths, must match the
        /// training feature set)
        #[arg(long)]
        params: String,
    },
    /// Feature importance: model → parameter importance ranking table
    Importance {
        /// Model file (train output)
        model: PathBuf,
    },
}

#[derive(Subcommand)]
pub(crate) enum DisttestAction {
    /// Uniform test: sample uniformly on [lo, hi) → equal-width bucket χ²
    /// test
    Uniform {
        /// Number of samples
        #[arg(long, default_value_t = 100_000)]
        samples: u64,
        /// Number of buckets
        #[arg(long, default_value_t = 10)]
        buckets: usize,
        /// Significance level α
        #[arg(long, default_value_t = 0.01)]
        alpha: f64,
        /// Random seed
        #[arg(long, default_value_t = 42)]
        seed: u64,
        /// Lower bound (inclusive)
        #[arg(long, default_value_t = 0.0)]
        lo: f64,
        /// Upper bound (exclusive)
        #[arg(long, default_value_t = 1.0)]
        hi: f64,
    },
    /// Weighted test: read a loot table from scenario YAML → sample by
    /// weight → χ² test
    Weighted {
        /// YAML scenario file (containing model.loot.tables)
        scenario: PathBuf,
        /// Table name
        table: String,
        /// Number of samples
        #[arg(long, default_value_t = 100_000)]
        samples: u64,
        /// Significance level α
        #[arg(long, default_value_t = 0.01)]
        alpha: f64,
        /// Random seed
        #[arg(long, default_value_t = 42)]
        seed: u64,
    },
    /// Normal test: Normal(μ, σ) sampling → equal-width buckets over
    /// [μ±k·σ] χ² test (tails merged into the first/last buckets)
    Normal {
        /// Number of samples
        #[arg(long, default_value_t = 100_000)]
        samples: u64,
        /// Number of buckets
        #[arg(long, default_value_t = 20)]
        buckets: usize,
        /// Half-width (multiples of σ; interval [μ−k·σ, μ+k·σ])
        #[arg(long, default_value_t = 3.0)]
        spread: f64,
        /// Mean μ
        #[arg(long, default_value_t = 0.0)]
        mu: f64,
        /// Standard deviation σ
        #[arg(long, default_value_t = 1.0)]
        sigma: f64,
        /// Significance level α
        #[arg(long, default_value_t = 0.01)]
        alpha: f64,
        /// Random seed
        #[arg(long, default_value_t = 42)]
        seed: u64,
    },
}

#[derive(Subcommand)]
pub(crate) enum ParamsCmd {
    /// Export a full numeric parameter template (path,value)
    Export {
        /// Baseline scenario (default configuration when omitted)
        scenario: Option<PathBuf>,
        /// Output path (default ./params.csv)
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Import a parameter table: override the baseline config row by row and
    /// validate (bad rows reported individually, exit code 2)
    Import {
        /// Parameter table CSV (path,value)
        csv: PathBuf,
        /// Baseline scenario (default configuration when omitted)
        scenario: Option<PathBuf>,
        /// Write the merged result as scenario YAML (directly simulatable)
        #[arg(long)]
        out: Option<PathBuf>,
    },
}

#[derive(Subcommand)]
pub(crate) enum ProjectCmd {
    /// Pack a project directory into a .sandtable archive (a single level of
    /// scenarios/ experiments/ results/)
    Pack {
        /// Project directory
        dir: PathBuf,
        /// Output archive path (default <dir name>.sandtable)
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Validate and unpack an archive (target directory must not exist or be
    /// empty; existing files are never overwritten)
    Unpack {
        /// .sandtable archive
        archive: PathBuf,
        /// Output directory (default: archive name minus extension)
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Validate an archive only (manifest, hashes, path discipline, config
    /// loading); writes nothing
    Check {
        /// .sandtable archive
        archive: PathBuf,
    },
}

#[derive(Args)]
pub(crate) struct Overrides {
    /// Number of players (scenario.population)
    #[arg(long)]
    pub(crate) players: Option<u32>,
    /// Number of days (scenario.duration)
    #[arg(long)]
    pub(crate) days: Option<u32>,
    /// Base seed (scenario.seed)
    #[arg(long)]
    pub(crate) seed: Option<u64>,
    /// Initial attack (model.warrior.attack)
    #[arg(long)]
    pub(crate) init_attack: Option<i64>,
}

impl Overrides {
    pub(crate) fn apply(&self, cfg: &mut core::config::SimConfig) {
        if let Some(v) = self.players {
            cfg.players = v;
        }
        if let Some(v) = self.days {
            cfg.days = v;
        }
        if let Some(v) = self.seed {
            cfg.base_seed = v;
        }
        if let Some(v) = self.init_attack {
            cfg.warrior.attack = v;
        }
    }
}
