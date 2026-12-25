//! 模拟玩家试玩：以新来者身份进入训练好的世界，其余人带着彼此的往来继续生活和学习。
//!
//! 只检验玩法是否有取舍，不能说明真人觉得好玩。

use super::batch;
use super::{RecordOf, Simulation, Study, StudyConfig, SupportOf};
use crate::error::{Result, RuntimeError};
use crate::experiment::Difference;
use crate::sim::{Mode, Seeds};
use crate::storage::Build;
use emergence_core::rng::derive_seed;
use emergence_core::{AgentId, Purpose};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// 过关标准，先于结果确定：达标率领先 20 个百分点，且进餐差的区间下界高于零。
pub const REQUIRED_LEAD: f64 = 0.20;

pub trait Playable: Study {
    /// 把一名居民换成互不相识的新来者。
    fn newcomer(&mut self, me: AgentId);
    /// 只把别人关于他的记忆换成 `other` 世界中的那份。
    fn borrow_reputation(&mut self, other: &Self, me: AgentId);
    fn meals(record: &RecordOf<Self>, me: AgentId) -> u32;
    /// 本时段来找他的人数。
    fn visitors(record: &RecordOf<Self>, me: AgentId) -> u32;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Goal {
    pub rounds: u64,
    pub meals: u32,
    /// 每个训练世界试玩的局数，每局换一名居民与随机流。
    pub games: u64,
}

/// 一名模拟玩家在一个训练世界中各局的平均结果。
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Score {
    pub meals: f64,
    pub won: f64,
    /// 前三分之一与后三分之一时间里，每轮来找他的人数。
    pub visitors: [f64; 2],
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Player {
    pub label: String,
    pub worlds: Vec<Score>,
}

impl Player {
    pub fn mean(&self, pick: impl Fn(&Score) -> f64) -> f64 {
        self.worlds.iter().map(pick).sum::<f64>() / self.worlds.len() as f64
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Playtest {
    pub title: String,
    pub build: Build,
    pub config: StudyConfig,
    pub goal: Goal,
    pub seeds: Vec<u64>,
    pub players: Vec<Player>,
    /// 首个参照规则（会玩的）相对第二个（不动脑的）。
    pub meals_gap: Difference,
    pub win_gap: Difference,
    /// 会玩的相对只换想要的，用于判断打听需求是否划算。
    pub notes_gap: Difference,
    /// 坏名声减好名声的每轮来客，其余条件相同；低于零说明确实被疏远。
    pub shunned: Difference,
}

impl Playtest {
    pub fn passed(&self) -> bool {
        self.win_gap.mean >= REQUIRED_LEAD
            && self.meals_gap.interval.is_some_and(|[low, _]| low > 0.0)
    }
}

/// 控制方式为空时由居民自己继续生活，并继续学习；内层为空时均匀随机。
type Control<W> = Option<Option<SupportOf<W>>>;

fn controls<W: Study>() -> Vec<(&'static str, Control<W>)> {
    let rules = W::rules().iter().map(|r| (r.label, Some(Some(r.support))));
    rules.chain([("随便乱点", Some(None)), ("居民自己", None)]).collect()
}

/// 名声检验时，换上笔记后观察的轮数。
const PROBE: u64 = 10;

/// 训练好的一个世界，可反复开局。
pub(super) struct Table<W: Playable> {
    config: Arc<StudyConfig>,
    trained: W::Sim,
    policy: <W::Sim as Simulation>::Policy,
    seed: u64,
}

impl<W: Playable> Table<W> {
    pub(super) fn prepare(config: &Arc<StudyConfig>, seed: u64) -> Result<Self> {
        let trained = batch::train::<W>(config, seed)?;
        let policy = trained.policy()?;
        Ok(Self { config: config.clone(), trained, policy, seed })
    }

    pub(super) fn sim(&self, world: W, stream: u64) -> Result<W::Sim> {
        let seeds = Seeds::same(derive_seed(self.seed, Purpose::Evaluation, stream));
        let epsilon = Some(self.config.policy.epsilon_end);
        let mode = Mode { learning: true, epsilon, replaced: Vec::new() };
        W::Sim::transplant(&self.policy, self.config.clone(), world, seeds, mode)
    }

    /// 除居民自己外，各玩法从同一开局出发的进餐次数。
    pub(super) fn rivals(
        &self,
        start: &W,
        me: AgentId,
        rounds: u64,
    ) -> Result<Vec<(&'static str, u32)>> {
        let players = controls::<W>().into_iter().filter(|(_, rule)| rule.is_some());
        players
            .map(|(label, rule)| {
                let (log, _) = self.play(start.clone(), me, rule, 0, rounds)?;
                Ok((label, log.iter().map(|x| x.0).sum()))
            })
            .collect()
    }

    /// 从 `world` 起玩若干轮，返回各轮的（进餐, 来客）与结束时的世界。
    fn play(
        &self,
        world: W,
        me: AgentId,
        rule: Control<W>,
        stream: u64,
        rounds: u64,
    ) -> Result<(Vec<(u32, u32)>, W)> {
        let mut sim = self.sim(world, stream)?;
        if let Some(rule) = rule {
            sim.take_over(me, rule);
        }
        let log = (0..rounds)
            .map(|_| sim.step().map(|r| (W::meals(&r, me), W::visitors(&r, me))))
            .collect::<Result<_>>()?;
        Ok((log, sim.world().clone()))
    }

    pub(super) fn game(&self, k: u64) -> (AgentId, W) {
        let me = AgentId((k % self.trained.population() as u64) as u32);
        let mut world = self.trained.world().clone();
        world.newcomer(me);
        (me, world)
    }

    fn score(&self, rule: Control<W>, goal: Goal) -> Result<Score> {
        let mut score = Score::default();
        let (games, third) = (goal.games as f64, (goal.rounds / 3) as usize);
        for k in 0..goal.games {
            let (me, world) = self.game(k);
            let (log, _) = self.play(world, me, rule, k, goal.rounds)?;
            let meals: u32 = log.iter().map(|x| x.0).sum();
            let came = |part: &[(u32, u32)]| {
                f64::from(part.iter().map(|x| x.1).sum::<u32>()) / third as f64 / games
            };
            score.meals += f64::from(meals) / games;
            score.won += f64::from(u8::from(meals >= goal.meals)) / games;
            score.visitors[0] += came(&log[..third]);
            score.visitors[1] += came(&log[log.len() - third..]);
        }
        Ok(score)
    }

    /// 每轮来客：带着“总是拒绝”与“总是同意”留下的名声，其余条件完全相同。
    fn reputation(&self, goal: Goal) -> Result<(f64, f64)> {
        let rule = |key: &str| {
            let found = W::rules().iter().find(|r| r.key == key);
            found
                .map(|r| Some(Some(r.support)))
                .ok_or_else(|| RuntimeError::Config(format!("缺少参照规则 {key}")))
        };
        let (refuser, agreeable) = (rule("refuser")?, rule("agreeable")?);
        let mut came = [0.0; 2];
        for k in 0..goal.games {
            let (me, start) = self.game(k);
            let (_, bad) = self.play(start.clone(), me, refuser, k, goal.rounds)?;
            let (_, good) = self.play(start, me, agreeable, k, goal.rounds)?;
            for base in [&bad, &good] {
                for (total, source) in came.iter_mut().zip([&bad, &good]) {
                    let mut world = base.clone();
                    world.borrow_reputation(source, me);
                    let (log, _) = self.play(world, me, agreeable, goal.games + k, PROBE)?;
                    let n: u32 = log.iter().map(|x| x.1).sum();
                    *total += f64::from(n) / (2 * PROBE * goal.games) as f64;
                }
            }
        }
        Ok((came[0], came[1]))
    }
}

type Played = (Vec<Score>, (f64, f64));

fn play<W: Playable>(config: &Arc<StudyConfig>, goal: Goal, seed: u64) -> Result<Played> {
    let table = Table::<W>::prepare(config, seed)?;
    let scores = controls::<W>().into_iter().map(|(_, rule)| table.score(rule, goal));
    Ok((scores.collect::<Result<_>>()?, table.reputation(goal)?))
}

pub fn run<W: Playable>(config: &StudyConfig, seeds: &[u64], goal: Goal) -> Result<Playtest> {
    config.validate()?;
    if seeds.is_empty() || goal.rounds < 3 || goal.games == 0 {
        return Err(RuntimeError::Config("试玩需要种子、至少 3 轮和 1 局".into()));
    }
    let shared = Arc::new(config.clone());
    let played: Vec<Played> =
        seeds.par_iter().map(|&s| play::<W>(&shared, goal, s)).collect::<Result<_>>()?;
    let (worlds, reputation): (Vec<_>, Vec<_>) = played.into_iter().unzip();
    let players: Vec<Player> = controls::<W>()
        .iter()
        .enumerate()
        .map(|(i, (label, _))| Player {
            label: (*label).into(),
            worlds: worlds.iter().map(|w| w[i]).collect(),
        })
        .collect();
    let gap = |a: usize, b: usize, pick: fn(&Score) -> f64| {
        let pairs: Vec<(f64, f64)> = worlds.iter().map(|w| (pick(&w[a]), pick(&w[b]))).collect();
        Difference::paired(&pairs, seeds[0])
    };
    Ok(Playtest {
        title: W::TITLE.into(),
        build: Build::current(),
        config: config.clone(),
        goal,
        seeds: seeds.to_vec(),
        meals_gap: gap(0, 1, |s| s.meals),
        win_gap: gap(0, 1, |s| s.won),
        notes_gap: gap(0, 2, |s| s.meals),
        shunned: Difference::paired(&reputation, seeds[0]),
        players,
    })
}

fn span3(d: &Difference) -> String {
    d.interval.map_or("—".into(), |[a, b]| format!("[{a:+.3}, {b:+.3}]"))
}

pub fn markdown(p: &Playtest) -> String {
    let g = p.goal;
    let mut lines = vec![
        format!("# {} 模拟试玩\n", p.title),
        format!(
            "- {} 个训练世界 × {} 局；目标：{} 轮内进餐 {} 次；居民继续学习，ε={}",
            p.seeds.len(),
            g.games,
            g.rounds,
            g.meals,
            p.config.policy.epsilon_end
        ),
        format!("- 源码摘要 {}\n", p.build.source_digest),
        "| 玩法 | 平均进餐 | 达标率 | 前段每轮来客 | 后段每轮来客 |\n|---|---:|---:|---:|---:|"
            .into(),
    ];
    for x in &p.players {
        lines.push(format!(
            "| {} | {:.2} | {:.0}% | {:.3} | {:.3} |",
            x.label,
            x.mean(|s| s.meals),
            100.0 * x.mean(|s| s.won),
            x.mean(|s| s.visitors[0]),
            x.mean(|s| s.visitors[1])
        ));
    }
    let span =
        |d: &Difference| d.interval.map_or("—".into(), |[a, b]| format!("[{a:+.2}, {b:+.2}]"));
    lines.push(format!(
        "\n“{}”减“{}”：进餐 {:+.2} {}，达标率 {:+.2} {}",
        p.players[0].label,
        p.players[1].label,
        p.meals_gap.mean,
        span(&p.meals_gap),
        p.win_gap.mean,
        span(&p.win_gap)
    ));
    lines.push(format!(
        "“{}”减“{}”：进餐 {:+.2} {}",
        p.players[0].label,
        p.players[2].label,
        p.notes_gap.mean,
        span(&p.notes_gap)
    ));
    lines.push(format!(
        "只换名声，总拒绝减总同意的每轮来客：{:+.3} {}",
        p.shunned.mean,
        span3(&p.shunned)
    ));
    lines.push(format!(
        "过关标准：达标率领先至少 {REQUIRED_LEAD:.2}，且进餐差的区间下界高于零 → **{}**",
        if p.passed() { "通过" } else { "未通过" }
    ));
    lines.join("\n")
}
