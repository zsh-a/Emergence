//! 批量实验：逐种子训练、冻结评估、单因素消融与配对比较。

use crate::archive::{self, Range, Section};
use crate::config::Config;
use crate::error::{Result, RuntimeError};
use crate::metrics::{Collector, Metrics, Ratio, RelayWindow, Tally};
use crate::sim::{Mode, Seeds, SimSnapshot, Simulation};
use crate::storage::Build;
use emergence_core::rng::derive_seed;
use emergence_core::{PrivateRng, Purpose};
use emergence_learning::PolicyKind;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::Arc;

const BOOTSTRAP: usize = 10_000;

/// 单因素改动。每项只与主配置相差一处。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Ablation {
    NoTraces,
    NoFuture,
    HalfExploration,
    DoubleExploration,
    RelabeledItems,
}

impl Ablation {
    pub const ALL: [Self; 5] = [
        Self::NoTraces,
        Self::NoFuture,
        Self::HalfExploration,
        Self::DoubleExploration,
        Self::RelabeledItems,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::NoTraces => "关闭资格迹（λ=0）",
            Self::NoFuture => "关闭长期折扣（γ=0）",
            Self::HalfExploration => "训练探索率减半",
            Self::DoubleExploration => "训练探索率加倍",
            Self::RelabeledItems => "品类编号置换（对称性检查）",
        }
    }

    pub fn apply(self, base: &Config) -> Config {
        let mut c = base.clone();
        let p = &mut c.policy;
        let mut scale = |f: f64| {
            p.epsilon_start = (p.epsilon_start * f).min(1.0);
            p.epsilon_end = (p.epsilon_end * f).min(1.0);
        };
        match self {
            Self::NoTraces => p.lambda = 0.0,
            Self::NoFuture => p.gamma_per_round = 0.0,
            Self::HalfExploration => scale(0.5),
            Self::DoubleExploration => scale(2.0),
            Self::RelabeledItems => {
                c.world.item_permutation =
                    c.world.item_permutation.map(|k| [2, 0, 3, 1][k as usize]);
            }
        }
        c
    }
}

/// 同一训练世界在多条评估序列上的汇总。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Evaluation {
    /// 先对评估序列取平均的每人每轮消费率。
    pub consumption: f64,
    pub group_consumption: Vec<Ratio>,
    pub relay_acceptance: Ratio,
    pub relay: Vec<RelayWindow>,
    pub exchanges: u64,
    /// 最后四分之一时段没有任何成交的序列数。
    pub stalled_streams: u64,
    pub streams: Vec<Metrics>,
}

impl Evaluation {
    fn of(streams: Vec<Metrics>) -> Self {
        let rate = |m: &Metrics| m.consumption.value().unwrap_or(0.0);
        let mut group = vec![Ratio::default(); streams[0].group_consumption.len()];
        let mut relay = streams[0].relay.clone();
        for w in &mut relay {
            *w = RelayWindow { window: w.window, ..Default::default() };
        }
        let mut acceptance = Ratio::default();
        for m in &streams {
            group.iter_mut().zip(&m.group_consumption).for_each(|(a, b)| a.merge(*b));
            acceptance.merge(m.relay_acceptance);
            for (a, b) in relay.iter_mut().zip(&m.relay) {
                a.effective.merge(b.effective);
                a.net_effective.merge(b.net_effective);
                a.censored += b.censored;
            }
        }
        Self {
            consumption: streams.iter().map(rate).sum::<f64>() / streams.len() as f64,
            group_consumption: group,
            relay_acceptance: acceptance,
            relay,
            exchanges: streams.iter().map(|m| m.exchanges).sum(),
            stalled_streams: streams.iter().filter(|m| m.late_exchanges == 0).count() as u64,
            streams,
        }
    }

    /// 某一窗口的净有效中转率。
    pub fn net_relay(&self, window: u64) -> Option<f64> {
        self.relay.iter().find(|w| w.window == window)?.net_effective.value()
    }
}

/// 只把一名居民换成随机策略，其余人的策略固定。
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Replacement {
    /// 被替换者本人的消费率变化（替换后 − 替换前）。
    pub own_change: f64,
    pub others_change: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SeedResult {
    pub seed: u64,
    /// 训练最后十分之一时段（仍含探索）的消费率。
    pub late_training: Ratio,
    pub standard: Evaluation,
    pub continued: Evaluation,
    pub random: Evaluation,
    pub myopic: Evaluation,
    pub replacement: Replacement,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AblationResult {
    pub ablation: Ablation,
    pub seeds: Vec<(u64, Evaluation)>,
    /// 主配置 − 消融配置。
    pub difference: Difference,
}

/// 以训练世界为独立单位的配对差值。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Difference {
    pub worlds: usize,
    pub mean: f64,
    /// 95% 百分位 bootstrap 区间。少于两个世界时没有区间。
    pub interval: Option<[f64; 2]>,
}

impl Difference {
    pub fn paired(pairs: &[(f64, f64)], seed: u64) -> Self {
        let d: Vec<f64> = pairs.iter().map(|(a, b)| a - b).collect();
        let n = d.len();
        let mean = d.iter().sum::<f64>() / n.max(1) as f64;
        let interval = (n >= 2).then(|| {
            let mut rng = PrivateRng::at(seed, Purpose::Bootstrap, 0, 0);
            let mut means: Vec<f64> = (0..BOOTSTRAP)
                .map(|_| (0..n).map(|_| d[rng.below(n)]).sum::<f64>() / n as f64)
                .collect();
            means.sort_unstable_by(f64::total_cmp);
            let at = |q: f64| means[((BOOTSTRAP - 1) as f64 * q).round() as usize];
            [at(0.025), at(0.975)]
        });
        Self { worlds: n, mean, interval }
    }

    pub fn verdict(&self) -> &'static str {
        match self.interval {
            None => "样本不足，无区间",
            Some([0.0, 0.0]) if self.mean == 0.0 => "每个世界的差值都恰为零",
            Some([low, _]) if low > 0.0 => "区间高于零",
            Some([_, high]) if high < 0.0 => "区间低于零",
            Some(_) => "区间跨零，证据不足",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Report {
    pub build: Build,
    pub config: Config,
    pub seeds: Vec<SeedResult>,
    pub versus_random: Difference,
    pub versus_myopic: Difference,
    pub ablations: Vec<AblationResult>,
}

fn evaluate(mut sim: Simulation, config: &Config) -> Result<Metrics> {
    let mut collector = Collector::new(sim.world().agents(), &config.windows());
    for _ in 0..config.experiment.evaluation_rounds {
        collector.observe(&sim.step()?);
    }
    sim.world().audit().map_err(RuntimeError::Archive)?;
    Ok(collector.finish())
}

struct Trained {
    sim: Simulation,
    late: Ratio,
}

fn train(config: &Arc<Config>, seed: u64) -> Result<Trained> {
    let mut sim = Simulation::new(config.clone(), Seeds::same(seed), Mode::training())?;
    let rounds = config.experiment.training_rounds;
    let mut late = Ratio::default();
    for round in 1..=rounds {
        let record = sim.step()?;
        if round > rounds - rounds.div_ceil(10) {
            let t = Tally::of(&record);
            late.merge(Ratio { hits: t.consumed.into(), total: t.agents.into() });
        }
    }
    sim.world().audit().map_err(RuntimeError::Archive)?;
    // 训练在此技术性截断：保留延续估值，完成最后一次更新
    sim.prepare()?;
    Ok(Trained { sim, late })
}

/// 所有条件在同一训练种子下共享评估相遇序列。
fn streams(config: &Config, seed: u64) -> Vec<Seeds> {
    (0..config.experiment.evaluation_streams)
        .map(|k| Seeds::same(derive_seed(seed, Purpose::Evaluation, k)))
        .collect()
}

fn frozen_eval(
    config: &Config,
    seeds: &[Seeds],
    make: impl Fn(Seeds, Mode) -> Result<Simulation>,
) -> Result<Evaluation> {
    let mode = Mode::frozen(config.experiment.evaluation_epsilon);
    let runs: Result<Vec<Metrics>> =
        seeds.iter().map(|&s| evaluate(make(s, mode.clone())?, config)).collect();
    Ok(Evaluation::of(runs?))
}

fn run_seed(config: &Arc<Config>, seed: u64) -> Result<(SeedResult, SimSnapshot)> {
    let Trained { sim, late } = train(config, seed)?;
    let eval = streams(config, seed);
    let standard = frozen_eval(config, &eval, |s, m| sim.fresh_world(s, m))?;
    let continued = frozen_eval(config, &eval, |s, m| sim.continued_world(s, m))?;
    let baseline = |kind| {
        let mut c = Config::clone(config);
        c.policy.kind = kind;
        let c = Arc::new(c);
        frozen_eval(config, &eval, |s, m| Simulation::new(c.clone(), s, m))
    };

    let agents = sim.world().agents().to_vec();
    let (mut own, mut others) = (0.0, 0.0);
    for (k, (&s, before)) in eval.iter().zip(&standard.streams).enumerate() {
        // 每条序列换一名不同组的居民
        let i =
            (seed as usize % agents.len() + k * (config.world.agents_per_group + 1)) % agents.len();
        let mode = Mode {
            replaced: vec![agents[i].id],
            ..Mode::frozen(config.experiment.evaluation_epsilon)
        };
        let after = evaluate(sim.fresh_world(s, mode)?, config)?;
        let split = |m: &Metrics| {
            let mine = m.agent_consumption[i];
            let total = m.consumption;
            let rest = Ratio { hits: total.hits - mine.hits, total: total.total - mine.total };
            (mine.value().unwrap_or(0.0), rest.value().unwrap_or(0.0))
        };
        let ((a, b), (c, d)) = (split(&after), split(before));
        own += (a - c) / eval.len() as f64;
        others += (b - d) / eval.len() as f64;
    }
    let result = SeedResult {
        seed,
        late_training: late,
        standard,
        continued,
        random: baseline(PolicyKind::Random)?,
        myopic: baseline(PolicyKind::Myopic)?,
        replacement: Replacement { own_change: own, others_change: others },
    };
    Ok((result, sim.snapshot()?))
}

/// 每个任务拥有独立世界；结果按种子顺序收集，与完成先后无关。
pub fn run_batch(
    config: &Config,
    seeds: &[u64],
    ablations: &[Ablation],
    checkpoints: Option<&Path>,
    progress: impl Fn(&str) + Sync,
) -> Result<Report> {
    config.validate()?;
    if seeds.is_empty() {
        return Err(RuntimeError::Config("至少需要一个种子".into()));
    }
    let base = Arc::new(config.clone());
    let variants: Vec<Arc<Config>> = ablations.iter().map(|a| Arc::new(a.apply(config))).collect();
    for v in &variants {
        v.validate()?;
    }

    enum Done {
        Main(Box<SeedResult>),
        Ablated(usize, u64, Box<Evaluation>),
    }
    let jobs: Vec<(Option<usize>, u64)> = std::iter::once(None)
        .chain((0..ablations.len()).map(Some))
        .flat_map(|v| seeds.iter().map(move |&s| (v, s)))
        .collect();
    let done: Vec<Done> = jobs
        .into_par_iter()
        .map(|(variant, seed)| match variant {
            None => {
                let (result, state) = run_seed(&base, seed)?;
                if let Some(dir) = checkpoints {
                    let round = state.round();
                    let range =
                        Range { first_round: round, last_round: round, ..Default::default() };
                    let bytes = archive::encode(Section::Checkpoint, range, &state)?;
                    archive::write_atomic(&dir.join(format!("seed-{seed}.bin")), &bytes)?;
                }
                progress(&format!("种子 {seed}：消费率 {:.4}", result.standard.consumption));
                Ok(Done::Main(Box::new(result)))
            }
            Some(i) => {
                let c = &variants[i];
                let sim = train(c, seed)?.sim;
                let e = frozen_eval(c, &streams(c, seed), |s, m| sim.fresh_world(s, m))?;
                progress(&format!("种子 {seed}｜{}：{:.4}", ablations[i].label(), e.consumption));
                Ok(Done::Ablated(i, seed, Box::new(e)))
            }
        })
        .collect::<Result<_>>()?;

    let mut results: Vec<SeedResult> = Vec::new();
    let mut ablated: Vec<Vec<(u64, Evaluation)>> = vec![Vec::new(); ablations.len()];
    for d in done {
        match d {
            Done::Main(r) => results.push(*r),
            Done::Ablated(i, seed, e) => ablated[i].push((seed, *e)),
        }
    }
    let versus = |other: &dyn Fn(usize) -> f64| {
        let pairs: Vec<(f64, f64)> =
            results.iter().enumerate().map(|(i, r)| (r.standard.consumption, other(i))).collect();
        Difference::paired(&pairs, seeds[0])
    };
    Ok(Report {
        build: Build::current(),
        config: config.clone(),
        versus_random: versus(&|i| results[i].random.consumption),
        versus_myopic: versus(&|i| results[i].myopic.consumption),
        ablations: ablations
            .iter()
            .zip(&ablated)
            .map(|(&ablation, runs)| AblationResult {
                ablation,
                seeds: runs.clone(),
                difference: versus(&|i| runs[i].1.consumption),
            })
            .collect(),
        seeds: results,
    })
}
