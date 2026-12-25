//! 荒年：麦田接连枯掉，玩家只有几份种子。比较模拟玩家种在哪里、何时种，结果有没有高下。
//!
//! 只检验玩法是否有取舍，不能说明真人觉得好玩。

use super::playtest::REQUIRED_LEAD;
use super::staged::{StagedRecord, StagedSim};
use super::{Simulation, StudyConfig, batch};
use crate::error::{Result, RuntimeError};
use crate::experiment::Difference;
use crate::sim::{Mode, Seeds};
use crate::storage::Build;
use emergence_core::rng::derive_seed;
use emergence_core::society::{FOOD, HUNGRY, Pos, Society, SocietyEvent};
use emergence_core::{PrivateRng, Purpose};
use emergence_learning::LinearSnapshot;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// 荒年的长短，与两次枯萎相隔的时段数。
pub const LENGTH: u64 = 360;
pub const GAP: u64 = 60;
pub const WAVES: u64 = 5;
/// 开局前先过的时段数；最后 `BEFORE` 个时段的挨饿人数作为平时的水平。
pub const WARM_UP: u64 = 240;
pub const BEFORE: u64 = 60;
/// 小岛采用的麦种份数与达标线：由调试种子选定，已在 30 个报告种子上验证。
pub const GAME_PACKS: usize = 2;
pub const GAME_LINE: f64 = 1.274;
/// “缺粮再种”：最近 10 个时段平均比平时多这么多人挨饿才种，两次之间至少隔 30 个时段。
const CRISIS: f64 = 3.0;
const RECENT: usize = 10;
const REST: u64 = 30;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    Random,
    Withered,
    Crowd,
    Hungry,
    Neediest,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Moment {
    AtOnce,
    EachWave,
    Crisis,
}

const PLACES: [(Place, &str); 5] = [
    (Place::Random, "随便种"),
    (Place::Withered, "枯哪补哪"),
    (Place::Crowd, "人多处"),
    (Place::Hungry, "挨饿处"),
    (Place::Neediest, "离麦田最远处"),
];
const MOMENTS: [(Moment, &str); 3] = [
    (Moment::AtOnce, "开局全种"),
    (Moment::EachWave, "枯一次种一次"),
    (Moment::Crisis, "缺粮再种"),
];

type Style = Option<(Place, Moment)>;

/// 首项不种，其后依次为各地点的各种时机。
fn styles() -> Vec<(String, Style)> {
    let sown = PLACES.iter().flat_map(|&(place, a)| {
        MOMENTS.iter().map(move |&(moment, b)| (format!("{a}·{b}"), Some((place, moment))))
    });
    std::iter::once(("不种".to_owned(), None)).chain(sown).collect()
}

/// 作为参照的“随便种·枯一次种一次”。
const BASE: usize = 2;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub label: String,
    /// 整局比平时多几人挨饿。
    pub extra: f64,
    pub won: f64,
    /// 用掉的种子数。
    pub used: f64,
    /// 与参照的配对差值。
    pub extra_gap: Difference,
    pub win_gap: Difference,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Famine {
    /// 每局有几份种子，一份种一片。
    pub packs: usize,
    pub build: Build,
    pub config: StudyConfig,
    pub seeds: Vec<u64>,
    pub games: u64,
    pub line: f64,
    pub entries: Vec<Entry>,
}

impl Entry {
    /// 是否达到事先定下的标准：达标率领先 20 个百分点，且挨饿的人确实更少。
    pub fn better(&self) -> bool {
        self.win_gap.mean >= REQUIRED_LEAD
            && self.extra_gap.interval.is_some_and(|[_, high]| high < 0.0)
    }
}

fn hungry(world: &Society) -> f64 {
    world.residents().iter().filter(|r| r.needs[FOOD] < HUNGRY).count() as f64
}

/// 一场荒年的规则与进度。实验与小岛共用，玩家遇到的就是测过的那一套。
pub struct Trial {
    fate: PrivateRng,
    /// 还剩几份麦种。
    pub packs: usize,
    /// 一份种几格，与开局时最大的那片一样大。
    pub plot: usize,
    /// 开局前平均几人挨饿。
    pub usual: f64,
    /// 已经过了几个时段。
    pub passed: u64,
    total: f64,
}

impl Trial {
    fn new(world: &Society, seed: u64, packs: usize, usual: f64) -> Self {
        // 荒年的随机流与玩家的随机流分开，玩家怎么种不影响抽签
        let fate = PrivateRng::at(seed, Purpose::Map, 1, 0);
        Self { fate, packs, plot: world.largest_field(), usual, passed: 0, total: 0.0 }
    }

    /// 同一进度，换一组之后的抽签；用于往后推演。
    pub(super) fn fork(&self, seed: u64) -> Self {
        Self { fate: PrivateRng::at(seed, Purpose::Map, 1, 0), ..*self }
    }

    pub fn over(&self) -> bool {
        self.passed >= LENGTH
    }

    /// 每个时段开始前调用。轮到枯萎时返回枯掉的中心与格子。
    pub fn strike(&mut self, sim: &mut StagedSim<Society>) -> Result<Option<(Pos, Vec<Pos>)>> {
        if !self.passed.is_multiple_of(GAP) || self.passed / GAP >= WAVES {
            return Ok(None);
        }
        let draw = self.fate.below(1 << 20);
        let sites = sim.world().sites().iter();
        let fields: Vec<Pos> =
            sites.filter(|s| usize::from(s.good) == FOOD).map(|s| s.pos).collect();
        if fields.is_empty() {
            return Ok(None);
        }
        let center = fields[draw % fields.len()];
        let gone = sim.world().field(center);
        sim.alter(|w| w.close(&gone))?;
        Ok(Some((center, gone)))
    }

    /// 每个时段结算后调用。
    pub fn record(&mut self, world: &Society) {
        self.total += hungry(world);
        self.passed += 1;
    }

    /// 至今平均几人挨饿。
    pub fn average(&self) -> f64 {
        self.total / self.passed.max(1) as f64
    }
}

/// 开局：先接着训练好的世界过一段日子，再从这一刻开始荒年。
#[derive(Clone)]
pub struct Opening {
    config: Arc<StudyConfig>,
    policy: LinearSnapshot,
    world: Society,
    seed: u64,
    usual: f64,
}

impl Opening {
    pub fn seed(&self) -> u64 {
        self.seed
    }

    /// `each` 依次收到开局前每个时段的结算。
    pub fn new(
        config: &Arc<StudyConfig>,
        policy: &LinearSnapshot,
        world: &Society,
        seed: u64,
        mut each: impl FnMut(&Society, &StagedRecord<SocietyEvent>),
    ) -> Result<Self> {
        let mut before = start(config, policy, world.clone(), seed, 0)?;
        let mut usual = 0.0;
        for t in 0..WARM_UP {
            let r = before.step()?;
            each(before.world(), &r);
            if t >= WARM_UP - BEFORE {
                usual += hungry(before.world()) / BEFORE as f64;
            }
        }
        let (policy, world) = (before.policy()?, before.world().clone());
        Ok(Self { config: config.clone(), policy, world, seed, usual })
    }

    /// 从 `sim` 此刻接着走，之后的运气换成 `seed`。
    pub(super) fn resume(&self, sim: &StagedSim<Society>, seed: u64) -> Result<StagedSim<Society>> {
        start(&self.config, &sim.policy()?, sim.world().clone(), seed, 1)
    }

    pub fn begin(&self, packs: usize) -> Result<(StagedSim<Society>, Trial)> {
        let sim = start(&self.config, &self.policy, self.world.clone(), self.seed, 1)?;
        let trial = Trial::new(sim.world(), self.seed, packs, self.usual);
        Ok((sim, trial))
    }

    /// 同一场荒年里，几种现成的种法平均各有几人挨饿。随便种全凭运气，取多次的平均。
    pub fn rivals(&self, packs: usize) -> Result<Vec<(&'static str, f64)>> {
        const LUCK: u64 = 6;
        let each = |place| Some((place, Moment::EachWave));
        [
            ("一片不种", None, 1),
            ("随便种", each(Place::Random), LUCK),
            ("补最远的空缺", each(Place::Neediest), 1),
        ]
        .into_par_iter()
        .map(|(label, style, times)| {
            let runs = (0..times).into_par_iter().map(|luck| Ok(play(self, style, packs, luck)?.0));
            let runs: Vec<f64> = runs.collect::<Result<_>>()?;
            Ok((label, runs.iter().sum::<f64>() / times as f64 + self.usual))
        })
        .collect()
    }
}

fn start(
    config: &Arc<StudyConfig>,
    policy: &LinearSnapshot,
    world: Society,
    seed: u64,
    stream: u64,
) -> Result<StagedSim<Society>> {
    let epsilon = Some(config.policy.epsilon_end);
    let mode = Mode { learning: true, epsilon, replaced: Vec::new() };
    let seeds = Seeds::same(derive_seed(seed, Purpose::Evaluation, stream));
    StagedSim::transplant(policy, config.clone(), world, seeds, mode)
}

/// 一局的（比平时多几人挨饿, 用掉的种子）。`luck` 只影响随便种落在哪里。
fn play(opening: &Opening, style: Style, packs: usize, luck: u64) -> Result<(f64, f64)> {
    let (mut sim, mut trial) = opening.begin(packs)?;
    let mut whim = PrivateRng::at(opening.seed, Purpose::Map, 2, luck);
    let size = sim.world().params().size;
    let mut last = None;
    let mut lost: Option<Pos> = None;
    let mut counts = Vec::new();
    while !trial.over() {
        let t = trial.passed;
        let wave = t.is_multiple_of(GAP) && t / GAP < WAVES;
        if let Some((center, _)) = trial.strike(&mut sim)? {
            lost = Some(center);
        }
        if let Some((place, moment)) = style {
            let recent = &counts[counts.len().saturating_sub(RECENT)..];
            let average = recent.iter().sum::<f64>() / recent.len().max(1) as f64;
            let rested = last.is_none_or(|l| t - l >= REST);
            let now = match moment {
                Moment::AtOnce if t == 0 => trial.packs,
                Moment::EachWave if wave => 1,
                Moment::Crisis if rested && average >= trial.usual + CRISIS => 1,
                _ => 0,
            };
            for _ in 0..now.min(trial.packs) {
                let world = sim.world();
                let center = match place {
                    Place::Random => [0; 2].map(|_: u16| whim.below(size.into()) as u16),
                    Place::Withered => lost.unwrap_or_else(|| world.busiest()),
                    Place::Crowd => world.busiest(),
                    Place::Hungry => world.hungriest(),
                    Place::Neediest => world.neediest(),
                };
                let tiles = world.vacant(center, trial.plot);
                sim.alter(|w| w.open(FOOD, &tiles))?;
                (trial.packs, last) = (trial.packs - 1, Some(t));
            }
        }
        sim.step()?;
        trial.record(sim.world());
        counts.push(hungry(sim.world()));
    }
    sim.audit()?;
    Ok((trial.average() - trial.usual, (packs - trial.packs) as f64))
}

/// 一个训练世界里每局、每种种法的结果；同一局从同一刻开始。
fn world(
    config: &Arc<StudyConfig>,
    seed: u64,
    games: u64,
    packs: usize,
) -> Result<Vec<Vec<(f64, f64)>>> {
    let trained = batch::train::<Society>(config, seed)?;
    let (world, policy) = (trained.world().clone(), trained.policy()?);
    let game = |k: u64| {
        let seed = derive_seed(seed, Purpose::Evaluation, k);
        let opening = Opening::new(config, &policy, &world, seed, |_, _| {})?;
        styles().into_iter().map(|(_, style)| play(&opening, style, packs, 0)).collect()
    };
    (0..games).into_par_iter().map(game).collect()
}

pub(super) fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    (v[(v.len() - 1) / 2] + v[v.len() / 2]) / 2.0
}

/// 按世界平均后与第 `base` 种玩法配对比较。`worlds` 依次为世界、局、玩法。
pub(super) fn compare(
    labels: Vec<String>,
    worlds: &[Vec<Vec<(f64, f64)>>],
    line: f64,
    base: usize,
    seed: u64,
) -> Vec<Entry> {
    // 每个世界的平均：（多挨饿, 达标率, 种子）
    let mean = |games: &Vec<Vec<(f64, f64)>>, i: usize| {
        let n = games.len() as f64;
        let sum = |f: &dyn Fn(&(f64, f64)) -> f64| games.iter().map(|g| f(&g[i])).sum::<f64>() / n;
        [sum(&|g| g.0), sum(&|g| f64::from(u8::from(g.0 <= line))), sum(&|g| g.1)]
    };
    let entry = |(i, label)| {
        let rows: Vec<_> = worlds.iter().map(|w| (mean(w, i), mean(w, base))).collect();
        let average = |k: usize| rows.iter().map(|r| r.0[k]).sum::<f64>() / rows.len() as f64;
        let gap = |k: usize| {
            let pairs: Vec<_> = rows.iter().map(|r| (r.0[k], r.1[k])).collect();
            Difference::paired(&pairs, seed)
        };
        Entry {
            label,
            extra: average(0),
            won: average(1),
            used: average(2),
            extra_gap: gap(0),
            win_gap: gap(1),
        }
    };
    labels.into_iter().enumerate().map(entry).collect()
}

pub fn run(
    config: &StudyConfig,
    seeds: &[u64],
    games: u64,
    packs: usize,
    line: Option<f64>,
) -> Result<Famine> {
    config.validate()?;
    if seeds.is_empty() || games == 0 || packs == 0 {
        return Err(RuntimeError::Config("需要种子编号、至少 1 局与 1 份麦种".into()));
    }
    let shared = Arc::new(config.clone());
    let worlds: Vec<Vec<Vec<(f64, f64)>>> =
        seeds.par_iter().map(|&s| world(&shared, s, games, packs)).collect::<Result<_>>()?;
    let line =
        line.unwrap_or_else(|| median(worlds.iter().flatten().map(|game| game[BASE].0).collect()));
    let labels = styles().into_iter().map(|s| s.0).collect();
    let entries = compare(labels, &worlds, line, BASE, seeds[0]);
    Ok(Famine {
        packs,
        build: Build::current(),
        config: config.clone(),
        seeds: seeds.to_vec(),
        games,
        line,
        entries,
    })
}

pub fn markdown(r: &Famine) -> String {
    let span = |d: &Difference| {
        let range = d.interval.map_or("—".into(), |[a, b]| format!("[{a:+.2}, {b:+.2}]"));
        format!("{:+.2} {range}", d.mean)
    };
    let mut lines = vec![
        "# 荒年：种法的对比\n".to_owned(),
        format!(
            "- {} 个训练世界 × {} 局；{LENGTH} 时段内枯掉 {WAVES} 片，{} 份种子；源码摘要 {}",
            r.seeds.len(),
            r.games,
            r.packs,
            r.build.source_digest
        ),
        format!(
            "- 达标：整局比平时平均最多多 {:.3} 人挨饿；差值以“{}”为参照",
            r.line, r.entries[BASE].label
        ),
        format!("- 过关标准：达标率领先至少 {REQUIRED_LEAD:.2}，且多挨饿人数的差值区间低于零\n"),
        "| 种法 | 多挨饿人数 | 达标率 | 用掉种子 | 多挨饿差值 | 达标率差值 | 过关 |".into(),
        "|---|---:|---:|---:|---:|---:|---|".into(),
    ];
    for e in &r.entries {
        lines.push(format!(
            "| {} | {:.2} | {:.0}% | {:.1} | {} | {} | {} |",
            e.label,
            e.extra,
            100.0 * e.won,
            e.used,
            span(&e.extra_gap),
            span(&e.win_gap),
            if e.better() { "✓" } else { "" }
        ));
    }
    lines.join("\n")
}
