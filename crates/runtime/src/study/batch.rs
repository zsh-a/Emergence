//! 因素对照批跑：每个条件独立从零训练，冻结后在共享的评估随机流上比较。

use super::sim::{Actor, Sim};
use super::{Measure, Observer, Study, StudyConfig};
use crate::error::{Result, RuntimeError};
use crate::experiment::Difference;
use crate::sim::{Mode, Seeds};
use crate::storage::Build;
use emergence_core::rng::derive_seed;
use emergence_core::{AgentId, Purpose};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// 一个独立训练的条件。首个条件是主配置。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Condition {
    pub key: String,
    pub label: String,
    pub config: StudyConfig,
}

/// 报告 `left − right` 的一组指标。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Contrast {
    pub left: String,
    pub right: String,
    pub measures: Vec<String>,
}

pub struct Plan {
    pub conditions: Vec<Condition>,
    pub contrasts: Vec<Contrast>,
}

impl Plan {
    /// 只保留主配置及其与参照策略的比较。
    fn main_only(mut self) -> Self {
        let dropped: Vec<String> = self.conditions.drain(1..).map(|c| c.key).collect();
        self.contrasts.retain(|c| !dropped.contains(&c.left) && !dropped.contains(&c.right));
        self
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Evaluation {
    /// 先在每条评估序列内计算，再对有样本的序列取平均。
    pub measures: Vec<Measure>,
    /// 每人每时段效用，已对序列取平均。
    pub by_agent: Vec<f64>,
}

impl Evaluation {
    fn of(streams: Vec<(Vec<Measure>, Vec<f64>)>) -> Self {
        let n = streams.len() as f64;
        let measures = (0..streams[0].0.len())
            .map(|i| {
                let values: Vec<f64> = streams.iter().filter_map(|(m, _)| m[i].value()).collect();
                let name = streams[0].0[i].name.clone();
                Measure::new(name, values.iter().sum::<f64>(), values.len() as f64)
            })
            .collect();
        let by_agent = (0..streams[0].1.len())
            .map(|a| streams.iter().map(|(_, r)| r[a]).sum::<f64>() / n)
            .collect();
        Self { measures, by_agent }
    }

    pub fn get(&self, name: &str) -> Option<f64> {
        self.measures.iter().find(|m| m.name == name)?.value()
    }
}

/// 其余人策略固定，只把一名居民换成参照策略后的每时段效用变化。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Deviation {
    pub label: String,
    pub own_change: Difference,
    pub others_change: Difference,
}

/// 每种替换在一个训练世界中的（本人变化, 其余人变化）。
type Changes = Vec<(f64, f64)>;

/// 某条件（或参照策略）在各训练种子上的结果。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Series {
    pub key: String,
    pub label: String,
    pub seeds: Vec<Evaluation>,
}

impl Series {
    /// 各训练世界的均值，以及有样本的世界数。
    pub fn mean(&self, name: &str) -> (Option<f64>, usize) {
        let v: Vec<f64> = self.seeds.iter().filter_map(|e| e.get(name)).collect();
        ((!v.is_empty()).then(|| v.iter().sum::<f64>() / v.len() as f64), v.len())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Compared {
    pub left: String,
    pub right: String,
    pub measure: String,
    /// 双方都有样本的世界才进入配对。
    pub difference: Difference,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StudyReport {
    pub title: String,
    pub build: Build,
    pub config: StudyConfig,
    pub notes: Vec<String>,
    pub seeds: Vec<u64>,
    /// 标准开局冻结评估；首项为主配置。
    pub series: Vec<Series>,
    pub contrasts: Vec<Compared>,
    pub deviations: Vec<Deviation>,
}

pub fn evaluate<W: Study>(mut sim: Sim<W>, ticks: u64) -> Result<(Vec<Measure>, Vec<f64>)> {
    let mut observer = sim.world().observer();
    let mut total = vec![0.0; sim.world().population()];
    let (mut drawn, mut open) = (0u32, 0u32);
    for _ in 0..ticks {
        let record = sim.step()?;
        total.iter_mut().zip(&record.rewards).for_each(|(t, r)| *t += r / ticks as f64);
        // 有多个合法动作却没有唯一选择：估值并列，由抽签决定
        for p in record.picks.iter().filter(|p| p.cue.legal.count_ones() > 1) {
            open += 1;
            drawn += u32::from(p.probability < 1.0);
        }
        observer.observe(sim.world(), &record);
    }
    sim.world().audit().map_err(RuntimeError::Archive)?;
    let mut measures = observer.finish();
    measures.push(Measure::new("抽签决定的决策占比", drawn, open));
    Ok((measures, total))
}

pub fn train<W: Study>(config: &Arc<StudyConfig>, seed: u64) -> Result<Sim<W>> {
    let world = W::from_params(&config.world)?;
    let mut sim = Sim::learner(config.clone(), world, Seeds::same(seed), Mode::training())?;
    for _ in 0..config.experiment.training_ticks {
        sim.step()?;
    }
    sim.world().audit().map_err(RuntimeError::Archive)?;
    sim.decide()?;
    Ok(sim)
}

fn streams(config: &StudyConfig, seed: u64) -> Vec<Seeds> {
    (0..config.experiment.evaluation_streams)
        .map(|k| Seeds::same(derive_seed(seed, Purpose::Evaluation, k)))
        .collect()
}

type Results = Vec<(String, String, Evaluation)>;

fn learned<W: Study>(c: &Condition, main: bool, seed: u64) -> Result<(Results, Option<Changes>)> {
    let config = Arc::new(c.config.clone());
    let e = &config.experiment;
    let sim = train::<W>(&config, seed)?;
    let policy = sim.policy()?;
    let seeds = streams(&config, seed);
    let frozen = Mode::frozen(e.evaluation_epsilon);
    let run = |world: W, s: Seeds, mode: Mode| {
        evaluate(Sim::transplant(&policy, config.clone(), world, s, mode)?, e.evaluation_ticks)
    };
    let fresh = || W::from_params(&config.world);
    let standard = Evaluation::of(
        seeds.iter().map(|&s| run(fresh()?, s, frozen.clone())).collect::<Result<_>>()?,
    );
    let mut results = vec![(c.key.clone(), c.label.clone(), standard.clone())];
    if !main {
        return Ok((results, None));
    }
    let continued = seeds
        .iter()
        .map(|&s| run(sim.world().clone(), s, frozen.clone()))
        .collect::<Result<_>>()?;
    let label = format!("{}·继续运行", c.label);
    results.push(("continued".into(), label, Evaluation::of(continued)));

    let n = fresh()?.population();
    let mut changes = vec![(0.0, 0.0); 1 + W::rules().len()];
    for (k, &s) in seeds.iter().enumerate() {
        // 每条序列换一名居民，相邻两次跨越半区与奇偶
        let i = (seed as usize + k * (n / 2 + 1)) % n;
        let others = |v: &[f64]| (v.iter().sum::<f64>() - v[i]) / (n - 1) as f64;
        let (_, before) = run(fresh()?, s, frozen.clone())?;
        for (r, change) in changes.iter_mut().enumerate() {
            let mode = Mode { replaced: vec![AgentId(i as u32)], ..frozen.clone() };
            let mut sim = Sim::transplant(&policy, config.clone(), fresh()?, s, mode)?;
            sim.substitute = r.checked_sub(1).map(|r| W::rules()[r]);
            let (_, after) = evaluate(sim, e.evaluation_ticks)?;
            change.0 += (after[i] - before[i]) / seeds.len() as f64;
            change.1 += (others(&after) - others(&before)) / seeds.len() as f64;
        }
    }
    Ok((results, Some(changes)))
}

fn reference<W: Study>(config: &StudyConfig, index: usize, seed: u64) -> Result<Results> {
    let (key, label) = match index.checked_sub(1) {
        None => ("random", "随机基线"),
        Some(i) => (W::rules()[i].key, W::rules()[i].label),
    };
    let shared = Arc::new(config.clone());
    let runs = streams(config, seed)
        .into_iter()
        .map(|s| {
            let actor = index.checked_sub(1).map_or(Actor::Random, |i| Actor::Rule(W::rules()[i]));
            let world = W::from_params(&config.world)?;
            let mode = Mode::frozen(0.0);
            let sim = Sim::with_actor(shared.clone(), world, actor, s, mode);
            evaluate(sim, config.experiment.evaluation_ticks)
        })
        .collect::<Result<_>>()?;
    Ok(vec![(key.into(), label.into(), Evaluation::of(runs))])
}

pub fn run<W: Study>(
    config: &StudyConfig,
    seeds: &[u64],
    ablations: bool,
    progress: impl Fn(&str) + Sync,
) -> Result<StudyReport> {
    config.validate()?;
    if seeds.is_empty() {
        return Err(RuntimeError::Config("至少需要一个种子".into()));
    }
    let plan = W::plan(config);
    let plan = if ablations { plan } else { plan.main_only() };
    for c in &plan.conditions {
        c.config.validate()?;
    }
    let references = 1 + W::rules().len();
    let jobs: Vec<(usize, u64)> = (0..plan.conditions.len() + references)
        .flat_map(|j| seeds.iter().map(move |&s| (j, s)))
        .collect();
    // 每个任务拥有独立世界；结果按任务顺序收集，与完成先后无关
    let done: Vec<(Results, Option<Changes>)> = jobs
        .into_par_iter()
        .map(|(j, seed)| {
            let out = match plan.conditions.get(j) {
                Some(c) => learned::<W>(c, j == 0, seed)?,
                None => (reference::<W>(config, j - plan.conditions.len(), seed)?, None),
            };
            let (_, label, e) = &out.0[0];
            let main = e.measures[0].value().unwrap_or(f64::NAN);
            progress(&format!("种子 {seed}｜{label}：{main:.4}"));
            Ok(out)
        })
        .collect::<Result<_>>()?;

    let mut series: Vec<Series> = Vec::new();
    let mut changes: Vec<Changes> = Vec::new();
    for (results, r) in done {
        changes.extend(r);
        for (key, label, e) in results {
            match series.iter_mut().find(|s| s.key == key) {
                Some(s) => s.seeds.push(e),
                None => series.push(Series { key, label, seeds: vec![e] }),
            }
        }
    }
    let find = |key: &str| series.iter().find(|s| s.key == key);
    let mut contrasts = Vec::new();
    for c in &plan.contrasts {
        let (Some(left), Some(right)) = (find(&c.left), find(&c.right)) else {
            return Err(RuntimeError::Config(format!("对照缺少条件 {} 或 {}", c.left, c.right)));
        };
        for measure in &c.measures {
            let pairs: Vec<(f64, f64)> = left
                .seeds
                .iter()
                .zip(&right.seeds)
                .filter_map(|(a, b)| Some((a.get(measure)?, b.get(measure)?)))
                .collect();
            contrasts.push(Compared {
                left: left.label.clone(),
                right: right.label.clone(),
                measure: measure.clone(),
                difference: Difference::paired(&pairs, seeds[0]),
            });
        }
    }
    let labels = std::iter::once("随机策略").chain(W::rules().iter().map(|r| r.label));
    let deviations = labels
        .enumerate()
        .map(|(i, label)| {
            let change = |pick: fn(&(f64, f64)) -> f64| {
                let pairs: Vec<(f64, f64)> = changes.iter().map(|c| (pick(&c[i]), 0.0)).collect();
                Difference::paired(&pairs, seeds[0])
            };
            let (own_change, others_change) = (change(|c| c.0), change(|c| c.1));
            Deviation { label: label.into(), own_change, others_change }
        })
        .collect();
    Ok(StudyReport {
        title: W::TITLE.into(),
        build: Build::current(),
        config: config.clone(),
        notes: W::notes(config),
        seeds: seeds.to_vec(),
        series,
        contrasts,
        deviations,
    })
}
