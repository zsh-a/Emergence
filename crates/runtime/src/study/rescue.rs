//! 麦田枯掉之前先发黄：花麦种救它，还是另种一片？
//!
//! 检验“看情况决定”能否胜过最好的固定玩法；不能说明真人觉得好玩。

use super::famine::{Entry, GAP, LENGTH, Opening, Trial, WAVES, compare, median};
use super::staged::StagedSim;
use super::{Simulation, StudyConfig, batch};
use crate::error::{Result, RuntimeError};
use crate::experiment::Difference;
use crate::storage::Build;
use emergence_core::rng::derive_seed;
use emergence_core::society::{FOOD, Pos, Society};
use emergence_core::{PrivateRng, Purpose};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// 从发黄到枯掉的时段数。
pub const NOTICE: u64 = 30;
/// 事先定下的标准：达标率至少领先最好的固定玩法这么多。
pub const LEAD: f64 = 0.10;
/// 救一片总是花 1 份；这里是种一片的价钱与每局的份数，都恰好够种两片。
const RULES: [(usize, usize); 2] = [(1, 2), (2, 4)];
/// 推演时，每种选择各试几次。
const TRIES: u64 = 4;

/// 一局里各种玩法的（多挨饿人数, 用掉的份数）。
type Row = Vec<(f64, f64)>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Move {
    Wait,
    Save,
    Sow,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Style {
    Idle,
    /// 每次发黄时随便找一处种
    Random,
    /// 开局全种在离麦田最远处
    AtOnce,
    /// 每次发黄时种在离麦田最远处
    Sow,
    Save,
    /// 至少百分之几的人靠这片麦田才救，否则种
    Judge(usize),
    /// 同上，否则留着；最后两次发黄时把剩下的种掉
    Hoard(usize),
    /// 救和种，哪个让大家离麦田更近就选哪个
    Closer,
    /// 往后推演再选，用来估计上限
    Foresee,
}

const STYLES: [(Style, &str); 13] = [
    (Style::Idle, "不管"),
    (Style::Random, "随便种"),
    (Style::AtOnce, "开局全种"),
    (Style::Sow, "见黄就种"),
    (Style::Save, "见黄就救"),
    (Style::Judge(20), "两成人靠它才救，否则种"),
    (Style::Judge(35), "三成半人靠它才救，否则种"),
    (Style::Judge(50), "一半人靠它才救，否则种"),
    (Style::Hoard(20), "两成人靠它才救，否则留着"),
    (Style::Hoard(35), "三成半人靠它才救，否则留着"),
    (Style::Hoard(50), "一半人靠它才救，否则留着"),
    (Style::Closer, "救和种选离得近的"),
    (Style::Foresee, "往后推演再选"),
];
const RANDOM: usize = 1;
/// 前几项为固定玩法。
const FIXED: usize = 5;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Rule {
    pub price: usize,
    pub packs: usize,
    pub line: f64,
    /// 达标率最高的固定玩法，差值都以它为参照。
    pub base: usize,
    pub entries: Vec<Entry>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Rescue {
    pub build: Build,
    pub config: StudyConfig,
    pub seeds: Vec<u64>,
    pub games: u64,
    pub rules: Vec<Rule>,
}

pub fn better(e: &Entry) -> bool {
    e.win_gap.mean >= LEAD && e.extra_gap.interval.is_some_and(|[_, high]| high < 0.0)
}

struct Game {
    sim: StagedSim<Society>,
    trial: Trial,
    fate: PrivateRng,
    whim: PrivateRng,
    price: usize,
    /// 正在发黄的格子
    yellow: Vec<Pos>,
}

impl Game {
    /// 种在离麦田最远处；正在发黄的当作已经没了。
    fn gap(&self) -> Vec<Pos> {
        let mut then = self.sim.world().clone();
        then.close(&self.yellow);
        self.sim.world().vacant(then.neediest(), self.trial.plot)
    }

    fn sow(&mut self, tiles: &[Pos]) -> Result<()> {
        self.trial.packs -= self.price;
        self.sim.alter(|w| w.open(FOOD, tiles))
    }

    fn can(&self, m: Move) -> bool {
        match m {
            Move::Wait => true,
            Move::Save => self.trial.packs > 0 && !self.yellow.is_empty(),
            Move::Sow => self.trial.packs >= self.price,
        }
    }

    fn make(&mut self, m: Move) -> Result<()> {
        match m {
            _ if !self.can(m) => Ok(()),
            Move::Wait => Ok(()),
            Move::Save => {
                self.trial.packs -= 1;
                self.yellow.clear();
                Ok(())
            }
            Move::Sow => self.sow(&self.gap()),
        }
    }

    /// 刚发黄时怎么办。
    fn choose(&self, opening: &Opening, style: Style) -> Result<Move> {
        let world = self.sim.world();
        let vital =
            |percent| 100 * world.dependents(&self.yellow) >= percent * world.residents().len();
        let wanted = match style {
            Style::Idle | Style::Random | Style::AtOnce => Move::Wait,
            Style::Sow => Move::Sow,
            Style::Save => Move::Save,
            Style::Judge(p) if vital(p) => Move::Save,
            Style::Judge(_) => Move::Sow,
            Style::Hoard(p) if vital(p) => Move::Save,
            Style::Hoard(_) if self.trial.passed / GAP + 2 >= WAVES => Move::Sow,
            Style::Hoard(_) => Move::Wait,
            Style::Closer if !self.can(Move::Sow) => Move::Save,
            Style::Closer => {
                let sown = world.strain(&self.yellow, &self.gap());
                if world.strain(&[], &[]) <= sown { Move::Save } else { Move::Sow }
            }
            Style::Foresee => self.foresee(opening)?,
        };
        // 看情况的玩家不会把种不起的零头浪费掉
        let short = matches!(style, Style::Judge(_) | Style::Hoard(_)) && !self.can(Move::Sow);
        Ok(if wanted == Move::Sow && short { Move::Save } else { wanted })
    }

    /// 每种选择各往后试几次，之后一律见黄就种（不够就救）。不知道真正会枯哪片。
    fn foresee(&self, opening: &Opening) -> Result<Move> {
        let mut best = (f64::INFINITY, Move::Wait);
        for m in [Move::Wait, Move::Save, Move::Sow].into_iter().filter(|m| self.can(*m)) {
            let mut total = 0.0;
            for k in 0..TRIES {
                // 各选择用同样的几组未来，差别只来自选择
                let seed = derive_seed(opening.seed(), Purpose::Map, 100 + self.trial.passed + k);
                let mut game = Game {
                    sim: opening.resume(&self.sim, seed)?,
                    trial: self.trial.fork(seed),
                    fate: PrivateRng::at(seed, Purpose::Map, 1, 0),
                    whim: PrivateRng::at(seed, Purpose::Map, 2, 0),
                    price: self.price,
                    yellow: self.yellow.clone(),
                };
                game.make(m)?;
                total += game.finish(opening, None)?;
            }
            if total < best.0 {
                best = (total, m);
            }
        }
        Ok(best.1)
    }

    /// 打到结束，返回整局平均挨饿人数。`style` 为空时按推演的后续打法。
    fn finish(&mut self, opening: &Opening, style: Option<Style>) -> Result<f64> {
        let mut begun = style.is_some();
        while !self.trial.over() {
            let t = self.trial.passed;
            // 推演从刚做完选择的时刻接着走，不重复发黄
            if begun && t.is_multiple_of(GAP) && t / GAP < WAVES {
                self.redden()?;
                match style {
                    Some(Style::AtOnce) if t == 0 => {
                        while self.can(Move::Sow) {
                            self.make(Move::Sow)?;
                        }
                    }
                    Some(Style::Random) if self.can(Move::Sow) => {
                        let size = self.sim.world().params().size;
                        let at = [0; 2].map(|_: u16| self.whim.below(size.into()) as u16);
                        self.sow(&self.sim.world().vacant(at, self.trial.plot))?;
                    }
                    Some(style) => {
                        let m = self.choose(opening, style)?;
                        self.make(m)?;
                    }
                    None if self.can(Move::Sow) => self.make(Move::Sow)?,
                    None => self.make(Move::Save)?,
                }
            }
            begun = true;
            if t % GAP == NOTICE {
                let gone = std::mem::take(&mut self.yellow);
                self.sim.alter(|w| w.close(&gone))?;
            }
            self.sim.step()?;
            self.trial.record(self.sim.world());
        }
        Ok(self.trial.average())
    }

    /// 随机一片麦田开始发黄。
    fn redden(&mut self) -> Result<()> {
        let draw = self.fate.below(1 << 20);
        let world = self.sim.world();
        let sites = world.sites().iter().filter(|s| usize::from(s.good) == FOOD);
        let fields: Vec<Pos> = sites.map(|s| s.pos).collect();
        if !fields.is_empty() {
            self.yellow = world.field(fields[draw % fields.len()]);
        }
        Ok(())
    }
}

/// 一局的（比平时多几人挨饿, 用掉的份数）。
fn play(opening: &Opening, style: Style, (price, packs): (usize, usize)) -> Result<(f64, f64)> {
    let (sim, trial) = opening.begin(packs)?;
    let rng = |k| PrivateRng::at(opening.seed(), Purpose::Map, k, 0);
    let mut game = Game { sim, trial, fate: rng(1), whim: rng(2), price, yellow: Vec::new() };
    let average = game.finish(opening, Some(style))?;
    game.sim.audit()?;
    Ok((average - game.trial.usual, (packs - game.trial.packs) as f64))
}

/// `lines` 依次为两种定价的达标线；不给时取“随便种”的中位数。
pub fn run(
    config: &StudyConfig,
    seeds: &[u64],
    games: u64,
    lines: Option<[f64; 2]>,
) -> Result<Rescue> {
    config.validate()?;
    if seeds.is_empty() || games == 0 {
        return Err(RuntimeError::Config("需要种子编号与至少 1 局".into()));
    }
    let shared = Arc::new(config.clone());
    // 依次为世界、局、定价、玩法
    let world = |&seed: &u64| -> Result<Vec<Vec<Row>>> {
        let trained = batch::train::<Society>(&shared, seed)?;
        let (world, policy) = (trained.world().clone(), trained.policy()?);
        let game = |k: u64| {
            let seed = derive_seed(seed, Purpose::Evaluation, k);
            let opening = Opening::new(&shared, &policy, &world, seed, |_, _| {})?;
            let row = |rule| STYLES.par_iter().map(|&(s, _)| play(&opening, s, rule)).collect();
            RULES.into_iter().map(row).collect()
        };
        (0..games).into_par_iter().map(game).collect()
    };
    let worlds: Vec<_> = seeds.par_iter().map(world).collect::<Result<_>>()?;
    let rule = |(i, (price, packs)): (usize, (usize, usize))| {
        let part: Vec<Vec<Row>> =
            worlds.iter().map(|w| w.iter().map(|game| game[i].clone()).collect()).collect();
        let usual = || median(part.iter().flatten().map(|game| game[RANDOM].0).collect());
        let line = lines.map_or_else(usual, |l| l[i]);
        let entries = |base| {
            let labels = STYLES.iter().map(|s| s.1.to_owned()).collect();
            compare(labels, &part, line, base, seeds[0])
        };
        let first = entries(0);
        let base = (0..FIXED).max_by(|&a, &b| first[a].won.total_cmp(&first[b].won)).unwrap_or(0);
        Rule { price, packs, line, base, entries: entries(base) }
    };
    Ok(Rescue {
        build: Build::current(),
        config: config.clone(),
        seeds: seeds.to_vec(),
        games,
        rules: RULES.into_iter().enumerate().map(rule).collect(),
    })
}

pub fn markdown(r: &Rescue) -> String {
    let span = |d: &Difference| {
        let range = d.interval.map_or("—".into(), |[a, b]| format!("[{a:+.2}, {b:+.2}]"));
        format!("{:+.2} {range}", d.mean)
    };
    let mut lines = vec![
        "# 麦田发黄：救还是另种\n".to_owned(),
        format!(
            "- {} 个训练世界 × {} 局；{LENGTH} 时段内发黄 {WAVES} 次，{NOTICE} 时段后枯掉；源码摘要 {}",
            r.seeds.len(),
            r.games,
            r.build.source_digest
        ),
        format!(
            "- 过关标准：看情况的玩法比最好的固定玩法（前 {FIXED} 种之一）达标率高至少 {LEAD:.2}，且多挨饿人数的差值区间低于零"
        ),
    ];
    for rule in &r.rules {
        lines.push(format!(
            "\n## 共 {} 份，救一片 1 份，种一片 {} 份\n\n达标线：比平时最多多 {:.3} 人挨饿；差值以“{}”为参照\n",
            rule.packs, rule.price, rule.line, rule.entries[rule.base].label
        ));
        lines.push(
            "| 玩法 | 多挨饿人数 | 达标率 | 用掉份数 | 多挨饿差值 | 达标率差值 | 过关 |".into(),
        );
        lines.push("|---|---:|---:|---:|---:|---:|---|".into());
        for (i, e) in rule.entries.iter().enumerate() {
            lines.push(format!(
                "| {} | {:.2} | {:.0}% | {:.1} | {} | {} | {} |",
                e.label,
                e.extra,
                100.0 * e.won,
                e.used,
                span(&e.extra_gap),
                span(&e.win_gap),
                if i >= FIXED && better(e) { "✓" } else { "" }
            ));
        }
    }
    lines.join("\n")
}
