//! 荒年：麦田接连枯掉，玩家只有几份种子。比较模拟玩家种在哪里、何时种，结果有没有高下。
//!
//! 只检验玩法是否有取舍，不能说明真人觉得好玩。

use super::playtest::REQUIRED_LEAD;
use super::staged::StagedSim;
use super::{Simulation, StudyConfig, batch};
use crate::error::{Result, RuntimeError};
use crate::experiment::Difference;
use crate::sim::{Mode, Seeds};
use crate::storage::Build;
use emergence_core::rng::derive_seed;
use emergence_core::society::{FOOD, HUNGRY, Pos, Society};
use emergence_core::{PrivateRng, Purpose};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// 荒年的长短，与两次枯萎相隔的时段数。
pub const LENGTH: u64 = 360;
const GAP: u64 = 60;
const WAVES: u64 = 5;
/// 开局前先过的时段数；最后 `BEFORE` 个时段的挨饿人数作为平时的水平。
const WARM_UP: u64 = 240;
const BEFORE: u64 = 60;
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

/// 一局的（比平时多几人挨饿, 用掉的种子）。
fn play(
    mut sim: StagedSim<Society>,
    style: Style,
    packs: usize,
    usual: f64,
    seed: u64,
) -> Result<(f64, f64)> {
    // 荒年的随机流与玩家的随机流分开，玩家怎么种不影响抽签
    let mut fate = PrivateRng::at(seed, Purpose::Map, 1, 0);
    let mut whim = PrivateRng::at(seed, Purpose::Map, 2, 0);
    let plot = sim.world().largest_field();
    let size = sim.world().params().size;
    let (mut left, mut last) = (packs, None);
    let mut lost: Vec<Pos> = Vec::new();
    let mut counts = Vec::new();
    for t in 0..LENGTH {
        let wave = t.is_multiple_of(GAP) && t / GAP < WAVES;
        if wave {
            let draw = fate.below(1 << 20);
            let world = sim.world();
            let fields: Vec<Pos> = world
                .sites()
                .iter()
                .filter(|s| usize::from(s.good) == FOOD)
                .map(|s| s.pos)
                .collect();
            if !fields.is_empty() {
                let center = fields[draw % fields.len()];
                let gone = world.field(center);
                sim.alter(|w| w.close(&gone))?;
                lost.push(center);
            }
        }
        if let Some((place, moment)) = style {
            let recent = &counts[counts.len().saturating_sub(RECENT)..];
            let average = recent.iter().sum::<f64>() / recent.len().max(1) as f64;
            let rested = last.is_none_or(|l| t - l >= REST);
            let now = match moment {
                Moment::AtOnce if t == 0 => left,
                Moment::EachWave if wave => 1,
                Moment::Crisis if rested && average >= usual + CRISIS => 1,
                _ => 0,
            };
            for _ in 0..now.min(left) {
                let world = sim.world();
                let center = match place {
                    Place::Random => [0; 2].map(|_: u16| whim.below(size.into()) as u16),
                    Place::Withered => lost.last().copied().unwrap_or_else(|| world.busiest()),
                    Place::Crowd => world.busiest(),
                    Place::Hungry => world.hungriest(),
                    Place::Neediest => world.neediest(),
                };
                let tiles = world.vacant(center, plot);
                sim.alter(|w| w.open(FOOD, &tiles))?;
                (left, last) = (left - 1, Some(t));
            }
        }
        sim.step()?;
        counts.push(hungry(sim.world()));
    }
    sim.audit()?;
    Ok((counts.iter().sum::<f64>() / LENGTH as f64 - usual, (packs - left) as f64))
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
    let mode =
        Mode { learning: true, epsilon: Some(config.policy.epsilon_end), replaced: Vec::new() };
    let game = |k: u64| {
        let seed = derive_seed(seed, Purpose::Evaluation, k);
        let start = |policy: &_, world: Society, stream| {
            let seeds = Seeds::same(derive_seed(seed, Purpose::Evaluation, stream));
            StagedSim::transplant(policy, config.clone(), world, seeds, mode.clone())
        };
        let mut before = start(&policy, world.clone(), 0)?;
        let mut usual = 0.0;
        for t in 0..WARM_UP {
            before.step()?;
            if t >= WARM_UP - BEFORE {
                usual += hungry(before.world()) / BEFORE as f64;
            }
        }
        let policy = before.policy()?;
        let one = |(_, style): (String, Style)| {
            play(start(&policy, before.world().clone(), 1)?, style, packs, usual, seed)
        };
        styles().into_iter().map(one).collect()
    };
    (0..games).into_par_iter().map(game).collect()
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    (v[(v.len() - 1) / 2] + v[v.len() / 2]) / 2.0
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
    // 每个世界的平均：（多挨饿, 达标率, 种子）
    let mean = |games: &Vec<Vec<(f64, f64)>>, i: usize| {
        let n = games.len() as f64;
        let sum = |f: &dyn Fn(&(f64, f64)) -> f64| games.iter().map(|g| f(&g[i])).sum::<f64>() / n;
        [sum(&|g| g.0), sum(&|g| f64::from(u8::from(g.0 <= line))), sum(&|g| g.1)]
    };
    let entries = styles().into_iter().enumerate().map(|(i, (label, _))| {
        let rows: Vec<_> = worlds.iter().map(|w| (mean(w, i), mean(w, BASE))).collect();
        let average = |k: usize| rows.iter().map(|r| r.0[k]).sum::<f64>() / rows.len() as f64;
        let gap = |k: usize| {
            let pairs: Vec<_> = rows.iter().map(|r| (r.0[k], r.1[k])).collect();
            Difference::paired(&pairs, seeds[0])
        };
        Entry {
            label,
            extra: average(0),
            won: average(1),
            used: average(2),
            extra_gap: gap(0),
            win_gap: gap(1),
        }
    });
    Ok(Famine {
        packs,
        build: Build::current(),
        config: config.clone(),
        seeds: seeds.to_vec(),
        games,
        line,
        entries: entries.collect(),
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
