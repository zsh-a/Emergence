//! E02｜分工是否值得。人人都能生产、也都需要两种必需品。
//!
//! 需求与产量用整数定点数，单位分别为万分之一和千分之一。

use crate::tabular::{Cue, Environment, Outcome, Space, check_actions};
use crate::{AgentId, BatchId, Pair, PrivateRng, Purpose};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

pub const TICKS_PER_DAY: u64 = 12;
pub const FULL: u32 = 10_000;
const DECAY: u32 = 400;
const RESTORE: u32 = 2_500;
const START: u32 = 7_500;
const UNIT: u32 = 1_000;
pub const CAPACITY: usize = 8;
/// 效用曲线 ln(1+n/ε)/ln(1+1/ε) 的 ε。
const UTILITY_EPS: f64 = 0.1;

pub const GOODS: [&str; 2] = ["食物", "燃料"];
pub const ACTIONS: usize = 7;
pub const PRODUCE: u8 = 0;
pub const CONSUME: u8 = 2;
/// GIVE + g：交出 1 单位 g，换回 1 单位另一种。
pub const GIVE: u8 = 4;
pub const REST: u8 = 6;
pub const ACTION_NAMES: [&str; ACTIONS] =
    ["生产食物", "生产燃料", "消费食物", "消费燃料", "以食物换燃料", "以燃料换食物", "休息"];

const NEEDS: u32 = 4;
const STOCKS: u32 = 3;
/// 本人需求与存货的组合数；对方展示的内容编码在更高位。
const OWN: u32 = NEEDS * NEEDS * STOCKS * STOCKS;
/// 对方有哪几种可交易。
const SHOWN: u32 = 4;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DivisionParams {
    pub agents: usize,
    /// 每人对两种产品的基础效率，前一半人使用原序，后一半人使用倒序。
    pub efficiency: [f64; 2],
    /// 熟练度随本人对该产品的累计生产时段增长。
    pub skill: bool,
    pub exchange: bool,
    /// 相遇延续两个时段：第一时段的提议在第二时段对搭档可见，搭档回应即成交。
    /// 提议与回应各占本人一个时段。
    pub reply: bool,
}

impl DivisionParams {
    pub fn validate(&self) -> Result<(), String> {
        if self.agents < 2 || !self.agents.is_multiple_of(2) || self.agents > 10_000 {
            return Err(format!("agents 须为 2～10000 的偶数，当前为 {}", self.agents));
        }
        if self.efficiency.iter().any(|e| !(0.01..=8.0).contains(e)) {
            return Err(format!("efficiency 须在 [0.01, 8]，当前为 {:?}", self.efficiency));
        }
        Ok(())
    }
}

/// 一件产品。生产者身份只供观察器核算来源，不进入任何人的观测。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Unit {
    pub batch: BatchId,
    pub producer: AgentId,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Resident {
    /// 两项需求的满足水平，0～10000。
    pub needs: [u32; 2],
    /// 先进先出：最早取得的先消费、先交出。
    pub stock: [VecDeque<Unit>; 2],
    /// 尚不足 1 单位的产量结转。
    pub carry: [u32; 2],
    /// 各产品累计生产时段。
    pub practice: [u64; 2],
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum DivisionEvent {
    Produced {
        agent: AgentId,
        good: u8,
        units: Vec<Unit>,
    },
    Consumed {
        agent: AgentId,
        good: u8,
        unit: Unit,
    },
    /// `agents[0]` 交出食物，`agents[1]` 交出燃料。
    Exchanged {
        agents: [AgentId; 2],
        given: [Unit; 2],
    },
    /// 报价，等待搭档下一时段回应。
    Offered {
        agent: AgentId,
        partner: AgentId,
        good: u8,
    },
    /// 提出了交换，但对方没有选择对应的一侧。
    Unanswered {
        agent: AgentId,
        partner: AgentId,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tally {
    pub produced: u64,
    pub consumed: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Division {
    params: DivisionParams,
    residents: Vec<Resident>,
    totals: [Tally; 2],
    /// 上一时段提出、等待搭档回应的给出品类。
    offers: Vec<Option<u8>>,
    tick: u64,
    next_batch: u64,
}

impl Division {
    pub fn new(params: DivisionParams) -> Result<Self, String> {
        params.validate()?;
        let resident = Resident {
            needs: [START; 2],
            stock: Default::default(),
            carry: [0; 2],
            practice: [0; 2],
        };
        let n = params.agents;
        Ok(Self {
            params,
            residents: vec![resident; n],
            totals: Default::default(),
            offers: vec![None; n],
            tick: 0,
            next_batch: 0,
        })
    }

    pub fn residents(&self) -> &[Resident] {
        &self.residents
    }

    pub fn residents_mut(&mut self) -> &mut [Resident] {
        &mut self.residents
    }

    pub fn totals(&self) -> [Tally; 2] {
        self.totals
    }

    pub fn pairs(&self, seed: u64) -> Vec<Pair> {
        let mut order: Vec<usize> = (0..self.residents.len()).collect();
        // 需要回应时，相邻两个时段沿用同一次相遇
        let meeting = if self.params.reply { self.tick / 2 * 2 } else { self.tick } + 1;
        PrivateRng::at(seed, Purpose::Matching, meeting, 0).shuffle(&mut order);
        order.as_chunks::<2>().0.to_vec()
    }

    /// 本时段生产 `good` 的产量，千分之一单位。
    pub fn output(&self, agent: usize, good: usize) -> u32 {
        let swapped = agent >= self.residents.len() / 2;
        let base = self.params.efficiency[if swapped { 1 - good } else { good }];
        let practice = self.residents[agent].practice[good] as f64;
        let skill =
            if self.params.skill { 1.0 + 0.5 * (1.0 - (-practice / 50.0).exp()) } else { 1.0 };
        (base * skill * f64::from(UNIT)).round() as u32
    }

    pub fn utility(needs: [u32; 2]) -> f64 {
        let curve = |n: u32| {
            let n = f64::from(n) / f64::from(FULL);
            (1.0 + n / UTILITY_EPS).ln() / (1.0 + 1.0 / UTILITY_EPS).ln()
        };
        (curve(needs[0]) + curve(needs[1])) / 2.0
    }

    /// 只读取本人状态，以及对方公开的“有哪几种可交易”或已提出的报价。
    /// 不允许交换时观测不变，只屏蔽动作。
    fn cue(&self, me: usize, partner: usize) -> Cue {
        let r = &self.residents[me];
        let shown = self.residents[partner].stock.each_ref().map(|s| !s.is_empty());
        let need = |g: usize| (r.needs[g] * NEEDS / FULL).min(NEEDS - 1);
        let stock = |g: usize| (r.stock[g].len() as u32).min(STOCKS - 1);
        let seen = match self.offers[partner] {
            Some(good) => SHOWN + u32::from(good),
            None => u32::from(shown[0]) + 2 * u32::from(shown[1]),
        };
        let state = [(need(0), NEEDS), (need(1), NEEDS), (stock(0), STOCKS), (stock(1), STOCKS)]
            .into_iter()
            .fold(seen, |s, (v, n)| s * n + v);
        let free = CAPACITY - r.stock[0].len() - r.stock[1].len();
        let mut legal = 1 << REST;
        for g in 0..2 {
            let units = (r.carry[g] + self.output(me, g)) / UNIT;
            // 报出的那一件已锁定；报价有效期间不能再提新的交换
            let locked = usize::from(self.offers[me] == Some(g as u8));
            let free_units = r.stock[g].len() > locked;
            let trade = self.params.exchange && self.offers[me].is_none();
            legal |= u32::from(units as usize <= free) << (PRODUCE as usize + g);
            legal |= u32::from(free_units) << (CONSUME as usize + g);
            legal |= u32::from(trade && free_units && shown[1 - g]) << (GIVE as usize + g);
        }
        Cue { agent: AgentId(me as u32), state, legal }
    }
}

/// 自给参照：缺就吃，存货少的先生产，都够就休息。只作可行性对照。
pub fn autarky(cue: &Cue) -> u32 {
    let mut s = cue.state % OWN;
    let mut pop = |n: u32| {
        let v = s % n;
        s /= n;
        v
    };
    let stock = [pop(STOCKS), pop(STOCKS)];
    let need = [pop(NEEDS), pop(NEEDS)];
    // 弹出顺序与编码相反，下标 0 为燃料
    let (stock, need) = ([stock[1], stock[0]], [need[1], need[0]]);
    let hungry = |g: usize| need[g] < NEEDS - 1 && stock[g] > 0;
    match (hungry(0), hungry(1)) {
        (true, true) if need[0] == need[1] => return 3 << CONSUME,
        (true, true) => return 1 << (CONSUME + u8::from(need[1] < need[0])),
        (true, false) => return 1 << CONSUME,
        (false, true) => return 1 << (CONSUME + 1),
        _ => {}
    }
    match stock {
        [a, b] if a.min(b) >= STOCKS - 1 => 1 << REST,
        [a, b] if a == b => 3 << PRODUCE,
        [a, b] => 1 << (PRODUCE + u8::from(b < a)),
    }
}

impl Environment for Division {
    type Event = DivisionEvent;

    fn space(&self) -> Space {
        let seen = if self.params.reply { SHOWN + 2 } else { SHOWN };
        Space { states: (OWN * seen) as usize, actions: ACTIONS }
    }

    fn population(&self) -> usize {
        self.residents.len()
    }

    fn tick(&self) -> u64 {
        self.tick
    }

    fn cues(&self, seed: u64) -> Vec<Cue> {
        let mut partner = vec![0; self.residents.len()];
        for [a, b] in self.pairs(seed) {
            (partner[a], partner[b]) = (b, a);
        }
        (0..partner.len()).map(|i| self.cue(i, partner[i])).collect()
    }

    fn settle(&mut self, seed: u64, actions: &[u8]) -> Result<Outcome<DivisionEvent>, String> {
        check_actions(&self.cues(seed), actions)?;
        let mut events = Vec::new();
        let mut offers = vec![None; self.residents.len()];
        for [a, b] in self.pairs(seed) {
            let gives = |i: usize| (GIVE..REST).contains(&actions[i]).then(|| actions[i] - GIVE);
            // 本时段的提议，或搭档已在上一时段提出、仍然有效的报价
            let side = |i: usize| gives(i).or(self.offers[i]);
            let agreed = (gives(a).is_some() || gives(b).is_some())
                && matches!((side(a), side(b)), (Some(x), Some(y)) if x != y);
            if agreed {
                let (f, u) = if side(a) == Some(0) { (a, b) } else { (b, a) };
                let food = self.residents[f].stock[0].pop_front().ok_or("食物不足")?;
                let fuel = self.residents[u].stock[1].pop_front().ok_or("燃料不足")?;
                self.residents[f].stock[1].push_back(fuel);
                self.residents[u].stock[0].push_back(food);
                let agents = [f, u].map(|i| AgentId(i as u32));
                events.push(DivisionEvent::Exchanged { agents, given: [food, fuel] });
                continue;
            }
            for (i, j) in [(a, b), (b, a)] {
                let [agent, partner] = [i, j].map(|i| AgentId(i as u32));
                match gives(i) {
                    Some(good) if self.params.reply && self.tick.is_multiple_of(2) => {
                        offers[i] = Some(good);
                        events.push(DivisionEvent::Offered { agent, partner, good });
                    }
                    Some(_) => events.push(DivisionEvent::Unanswered { agent, partner }),
                    None if self.offers[i].is_some() => {
                        events.push(DivisionEvent::Unanswered { agent, partner });
                    }
                    None => {}
                }
            }
        }
        for (i, &action) in actions.iter().enumerate() {
            let agent = AgentId(i as u32);
            if action < CONSUME {
                let good = action as usize;
                let output = self.output(i, good);
                let r = &mut self.residents[i];
                r.practice[good] += 1;
                r.carry[good] += output;
                let count = r.carry[good] / UNIT;
                r.carry[good] %= UNIT;
                let first = self.next_batch;
                self.next_batch += u64::from(count);
                let units: Vec<Unit> = (first..self.next_batch)
                    .map(|b| Unit { batch: BatchId(b), producer: agent })
                    .collect();
                r.stock[good].extend(&units);
                self.totals[good].produced += u64::from(count);
                events.push(DivisionEvent::Produced { agent, good: action, units });
            } else if action < GIVE {
                let good = action - CONSUME;
                let r = &mut self.residents[i];
                let unit = r.stock[good as usize].pop_front().ok_or("无可消费的存货")?;
                let need = &mut r.needs[good as usize];
                *need = (*need + RESTORE).min(FULL);
                self.totals[good as usize].consumed += 1;
                events.push(DivisionEvent::Consumed { agent, good, unit });
            }
        }
        let rewards = self
            .residents
            .iter_mut()
            .map(|r| {
                r.needs = r.needs.map(|n| n.saturating_sub(DECAY));
                Self::utility(r.needs)
            })
            .collect();
        self.offers = offers;
        self.tick += 1;
        Ok(Outcome { rewards, events })
    }

    fn audit(&self) -> Result<(), String> {
        for (g, t) in self.totals.iter().enumerate() {
            let held: u64 = self.residents.iter().map(|r| r.stock[g].len() as u64).sum();
            if t.produced != t.consumed + held {
                return Err(format!("{} 总账不平：{t:?}，持有 {held}", GOODS[g]));
            }
        }
        if self.residents.iter().any(|r| r.stock[0].len() + r.stock[1].len() > CAPACITY) {
            return Err("库存超过携带上限".into());
        }
        Ok(())
    }
}
