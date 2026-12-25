//! 动一下世界：训练好的居民遇到突然的改动后，几百个时段内有没有看得出来的变化。
//!
//! 每局先接着训练好的世界过一段日子，再从同一刻分出“没动过”与各种改动，使用相同的随机流。

use super::staged::{StagedRecord, StagedSim};
use super::{Simulation, StudyConfig, batch};
use crate::error::{Result, RuntimeError};
use crate::experiment::Difference;
use crate::sim::{Mode, Seeds};
use crate::storage::Build;
use emergence_core::Purpose;
use emergence_core::rng::derive_seed;
use emergence_core::society::{
    FOOD, FULL, HUNGRY, Pos, REACH, Reply, Shock, Society, SocietyEvent, distance,
};
use emergence_learning::LinearSnapshot;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// 一支世界：开头的改动，以及是否在 `REPLANT` 时段后把枯掉的麦田原地种回来。
type Arm = (Option<Shock>, bool);

const ARMS: [Arm; 7] = [
    (None, false),
    (Some(Shock::Blight), false),
    (Some(Shock::Tools), false),
    (Some(Shock::Iron), false),
    (Some(Shock::Sow), false),
    (Some(Shock::Relief), false),
    (Some(Shock::Blight), true),
];

/// 补种距麦田枯掉的时段数。
pub const REPLANT: u64 = 240;

/// （名称, 改动的一支, 作为参照的一支），后两项为 `ARMS` 的下标。
pub const COMPARISONS: [(&str, usize, usize); 7] = [
    ("麦田枯掉", 1, 0),
    ("投放工具", 2, 0),
    ("新开铁矿", 3, 0),
    ("人多处种麦田", 4, 0),
    ("挨饿处种麦田", 5, 0),
    ("枯后补种，对比一直枯着", 6, 1),
    ("枯后补种，对比从未枯掉", 6, 0),
];

/// 改动之后各观察段的终点。
pub const ENDS: [u64; 4] = [60, 240, 600, 1200];
/// 判定标准先于结果确定：前 600 时段内，路线、成交、温饱至少一项在半数以上的局里
/// 超出其余参照局的范围，且各世界的配对差值区间不跨零。
pub const REQUIRED_SEEN: f64 = 0.5;
const JUDGED: usize = 3;
/// 改动之前先过的时段数，使各局从不同的日子开始。
const WARM_UP: u64 = 240;
const BLOCK: u16 = 4;

/// 前四项用于判定，其余只供解释。
pub const METRICS: [&str; 8] = [
    "路线偏离",
    "每百人·时段成交",
    "食物充足度",
    "挨饿占比",
    "改动处附近人数",
    "每百人·时段用工具采集",
    "每百人·时段采铁",
    "每千人·时段联合完工",
];
const DECIDING: usize = 4;

/// 一局在一个观察段内的原始统计。
#[derive(Clone, Default)]
struct Window {
    /// 各方块内的人次占比。
    places: Vec<f64>,
    /// `METRICS` 去掉路线偏离与附近人数。
    values: [f64; 6],
    /// 各支改动位置附近的平均人数。
    near: [f64; ARMS.len()],
}

type Run = Vec<Window>;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Effect {
    pub shock: String,
    pub until: u64,
    pub metric: String,
    /// 参照与改动后的水平。
    pub levels: [f64; 2],
    pub change: Difference,
    /// 居民停止学习时的同一差值。
    pub frozen: Difference,
    /// 单看一局就超出其余参照局范围的占比；没有差别时约为 5%。
    pub seen: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ShockReport {
    pub build: Build,
    pub config: StudyConfig,
    pub seeds: Vec<u64>,
    pub games: u64,
    pub effects: Vec<Effect>,
}

impl Effect {
    /// 是否达到事先定下的标准。
    pub fn visible(&self) -> bool {
        METRICS[..DECIDING].contains(&self.metric.as_str())
            && ENDS[..JUDGED].contains(&self.until)
            && self.seen >= REQUIRED_SEEN
            && self.change.interval.is_some_and(|[a, b]| a > 0.0 || b < 0.0)
    }
}

impl Window {
    fn add(&mut self, world: &Society, r: &StagedRecord<SocietyEvent>, spots: &[Vec<Pos>]) {
        let across = world.params().size.div_ceil(BLOCK);
        self.places.resize(usize::from(across * across), 0.0);
        let people = world.residents();
        let n = people.len() as f64;
        for p in people {
            self.places[usize::from(p.pos[0] / BLOCK * across + p.pos[1] / BLOCK)] += 1.0 / n;
            self.values[1] += f64::from(p.needs[FOOD]) / f64::from(FULL) / n;
            self.values[2] += f64::from(u8::from(p.needs[FOOD] < HUNGRY)) / n;
            for (total, spot) in self.near.iter_mut().zip(spots) {
                *total += f64::from(u8::from(spot.iter().any(|s| distance(*s, p.pos) <= REACH)));
            }
        }
        for e in &r.events {
            match e {
                SocietyEvent::Answered { proposal, reply: Reply::Accepted, .. }
                    if proposal.terms.is_some() =>
                {
                    self.values[0] += 100.0 / n;
                }
                SocietyEvent::Gathered { good, tool, .. } => {
                    self.values[3] += f64::from(u8::from(*tool)) * 100.0 / n;
                    let iron = usize::from(*good) == emergence_core::society::IRON;
                    self.values[4] += f64::from(u8::from(iron)) * 100.0 / n;
                }
                SocietyEvent::Completed { .. } => self.values[5] += 1000.0 / n,
                _ => {}
            }
        }
    }

    fn average(&mut self, ticks: f64) {
        let all = self.places.iter_mut().chain(&mut self.values).chain(&mut self.near);
        all.for_each(|v| *v /= ticks);
    }

    /// 与 `usual` 的人流分布相差多少，0 为相同，1 为完全不重叠。
    fn metrics(&self, usual: &[f64], spot: usize) -> [f64; METRICS.len()] {
        let moved = self.places.iter().zip(usual).map(|(a, b)| (a - b).abs()).sum::<f64>() / 2.0;
        let [trades, food, hungry, tooled, iron, joint] = self.values;
        [moved, trades, food, hungry, self.near[spot], tooled, iron, joint]
    }
}

/// `replant` 为到时要种回来的格子。
fn observe(
    mut sim: StagedSim<Society>,
    spots: &[Vec<Pos>],
    replant: Option<&[Pos]>,
) -> Result<Run> {
    let mut from = 0;
    let mut run = Vec::new();
    for end in ENDS {
        let mut w = Window::default();
        for t in from..end {
            if let Some(tiles) = replant.filter(|_| t == REPLANT) {
                sim.alter(|w| w.open(FOOD, tiles))?;
            }
            let r = sim.step()?;
            w.add(sim.world(), &r, spots);
        }
        w.average((end - from) as f64);
        run.push(w);
        from = end;
    }
    sim.audit()?;
    Ok(run)
}

/// 一局的所有分支：学习与不学习各一组，每组依次为 `ARMS`。
fn game(
    config: &Arc<StudyConfig>,
    (world, policy): (&Society, &LinearSnapshot),
    seed: u64,
) -> Result<Vec<Run>> {
    let epsilon = config.policy.epsilon_end;
    let learning = Mode { learning: true, epsilon: Some(epsilon), replaced: Vec::new() };
    let start = |policy: &_, world: Society, mode: &Mode, stream| {
        let seeds = Seeds::same(derive_seed(seed, Purpose::Evaluation, stream));
        StagedSim::transplant(policy, config.clone(), world, seeds, mode.clone())
    };
    let mut before = start(policy, world.clone(), &learning, 0)?;
    for _ in 0..WARM_UP {
        before.step()?;
    }
    let policy = before.policy()?;
    let calm = before.world().clone();
    let (mut worlds, mut spots) = (Vec::new(), Vec::new());
    for (shock, _) in ARMS {
        let mut world = calm.clone();
        spots.push(shock.map_or(Vec::new(), |s| world.shock(s)));
        worlds.push(world);
    }
    let mut runs = Vec::new();
    for mode in [learning, Mode::frozen(epsilon)] {
        for (k, world) in worlds.iter().enumerate() {
            let replant = ARMS[k].1.then_some(&spots[k][..]);
            runs.push(observe(start(&policy, world.clone(), &mode, 1)?, &spots, replant)?);
        }
    }
    Ok(runs)
}

/// 除第 `k` 局外，各参照局的平均人流分布。
fn usual(calm: &[&Window], k: usize) -> Vec<f64> {
    let others = (calm.len() - 1) as f64;
    let mut mean = vec![0.0; calm[0].places.len()];
    for (_, w) in calm.iter().enumerate().filter(|(j, _)| *j != k) {
        mean.iter_mut().zip(&w.places).for_each(|(m, v)| *m += v / others);
    }
    mean
}

/// 一个世界中某对分支、某段的结果：各指标的（参照, 改动, 不学习时的变化, 看得出来的占比）。
fn compare(games: &[Vec<Run>], [other, base]: [usize; 2], window: usize) -> Vec<[f64; 4]> {
    let arm = |a: usize| games.iter().map(|g| &g[a][window]).collect::<Vec<_>>();
    let group = ARMS.len();
    let measured = |calm: usize, arm_of: usize| -> Vec<[f64; METRICS.len()]> {
        let base = arm(calm);
        let of = |(k, w): (usize, &&Window)| w.metrics(&usual(&base, k), other);
        arm(arm_of).iter().enumerate().map(of).collect()
    };
    let (calm, moved) = (measured(base, base), measured(base, other));
    let (calm_frozen, moved_frozen) =
        (measured(group + base, group + base), measured(group + base, group + other));
    let n = games.len() as f64;
    (0..METRICS.len())
        .map(|m| {
            let mean = |v: &[[f64; METRICS.len()]]| v.iter().map(|x| x[m]).sum::<f64>() / n;
            let outside = |k: usize| {
                let others = calm.iter().enumerate().filter(|(j, _)| *j != k).map(|(_, x)| x[m]);
                let (low, high) =
                    others.fold((f64::MAX, f64::MIN), |(a, b), v| (a.min(v), b.max(v)));
                // 路线只有偏得更远才算
                moved[k][m] > high || (m > 0 && moved[k][m] < low)
            };
            let seen = (0..games.len()).filter(|&k| outside(k)).count() as f64 / n;
            [mean(&calm), mean(&moved), mean(&moved_frozen) - mean(&calm_frozen), seen]
        })
        .collect()
}

pub fn run(config: &StudyConfig, seeds: &[u64], games: u64) -> Result<ShockReport> {
    config.validate()?;
    if seeds.is_empty() || games < 2 {
        return Err(RuntimeError::Config("需要种子与至少 2 局".into()));
    }
    let shared = Arc::new(config.clone());
    let worlds: Vec<Vec<Vec<Run>>> = seeds
        .par_iter()
        .map(|&seed| {
            let trained = batch::train::<Society>(&shared, seed)?;
            let (world, policy) = (trained.world().clone(), trained.policy()?);
            let play =
                |k| game(&shared, (&world, &policy), derive_seed(seed, Purpose::Evaluation, k));
            (0..games).into_par_iter().map(play).collect()
        })
        .collect::<Result<_>>()?;
    let mut effects = Vec::new();
    for (label, other, base) in COMPARISONS {
        for (w, until) in ENDS.into_iter().enumerate() {
            let results: Vec<Vec<[f64; 4]>> =
                worlds.iter().map(|g| compare(g, [other, base], w)).collect();
            for (m, metric) in METRICS.iter().enumerate() {
                let mean =
                    |i: usize| results.iter().map(|r| r[m][i]).sum::<f64>() / results.len() as f64;
                let paired = |pick: fn(&[f64; 4]) -> (f64, f64)| {
                    let pairs: Vec<_> = results.iter().map(|r| pick(&r[m])).collect();
                    Difference::paired(&pairs, seeds[0])
                };
                effects.push(Effect {
                    shock: label.into(),
                    until,
                    metric: (*metric).into(),
                    levels: [mean(0), mean(1)],
                    change: paired(|r| (r[1], r[0])),
                    frozen: paired(|r| (r[2], 0.0)),
                    seen: mean(3),
                });
            }
        }
    }
    Ok(ShockReport {
        build: Build::current(),
        config: config.clone(),
        seeds: seeds.to_vec(),
        games,
        effects,
    })
}

pub fn markdown(r: &ShockReport) -> String {
    let span = |d: &Difference| {
        let range = d.interval.map_or("—".into(), |[a, b]| format!("[{a:+.3}, {b:+.3}]"));
        format!("{:+.3} {range}", d.mean)
    };
    let mut lines = vec![
        "# 动一下世界：改动与参照的对比\n".to_owned(),
        format!(
            "- {} 个训练世界 × {} 局；源码摘要 {}",
            r.seeds.len(),
            r.games,
            r.build.source_digest
        ),
        format!(
            "- “看得出来”：单看一局，超出同一世界其余参照局的范围；补种发生在第 {REPLANT} 时段后；标准为前 {} 时段内至少 {:.0}% 且区间不跨零",
            ENDS[JUDGED - 1],
            100.0 * REQUIRED_SEEN
        ),
    ];
    for (label, ..) in COMPARISONS {
        let mine: Vec<&Effect> = r.effects.iter().filter(|e| e.shock == label).collect();
        let passed = mine.iter().any(|e| e.visible());
        lines.push(format!("\n## {label}：{}\n", if passed { "看得见" } else { "看不见" }));
        lines.push("| 指标 | 时段 | 参照 | 改动后 | 变化 | 不学习时的变化 | 看得出来 |".into());
        lines.push("|---|---:|---:|---:|---:|---:|---:|".into());
        for metric in METRICS {
            let mut from = 1;
            for e in mine.iter().filter(|e| e.metric == metric) {
                lines.push(format!(
                    "| {metric} | {from}～{} | {:.3} | {:.3} | {} | {} | {:.0}%{} |",
                    e.until,
                    e.levels[0],
                    e.levels[1],
                    span(&e.change),
                    span(&e.frozen),
                    100.0 * e.seen,
                    if e.visible() { " ✓" } else { "" }
                ));
                from = e.until + 1;
            }
        }
    }
    lines.join("\n")
}
