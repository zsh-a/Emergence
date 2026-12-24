//! 观察器指标。只读取已结算记录，从不写回模拟。每个比率都保留分母。

use crate::sim::RoundRecord;
use emergence_core::{Action, AgentSpec, EventKind, ItemKind, KINDS};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// 带分母的比率。分母为零时没有数值，界面显示“无样本”。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ratio {
    pub hits: u64,
    pub total: u64,
}

impl Ratio {
    pub fn value(self) -> Option<f64> {
        (self.total > 0).then(|| self.hits as f64 / self.total as f64)
    }

    pub fn add(&mut self, hit: bool) {
        self.hits += u64::from(hit);
        self.total += 1;
    }

    pub fn merge(&mut self, other: Self) {
        self.hits += other.hits;
        self.total += other.total;
    }

    pub fn text(self) -> String {
        match self.value() {
            Some(v) => format!("{v:.4}（{}/{}）", self.hits, self.total),
            None => "无样本".into(),
        }
    }
}

/// 单轮计数，足以重建任意窗口的学习曲线。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tally {
    pub agents: u32,
    pub consumed: u32,
    pub exchanges: u32,
    pub relay_opportunities: u32,
    pub relay_accepts: u32,
}

impl Tally {
    pub fn of(record: &RoundRecord) -> Self {
        let mut t = Tally { agents: record.choices.len() as u32, ..Default::default() };
        for c in &record.choices {
            if c.obs.is_relay_opportunity() {
                t.relay_opportunities += 1;
                t.relay_accepts += u32::from(c.action == Action::Accept);
            }
        }
        for e in &record.events {
            match e.kind {
                EventKind::Consumed { .. } => t.consumed += 1,
                EventKind::Exchanged { .. } => t.exchanges += 1,
                _ => {}
            }
        }
        t
    }
}

/// 某一窗口长度下的有效中转统计。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelayWindow {
    pub window: u64,
    /// 窗口内最终通往本人消费的中转取得。
    pub effective: Ratio,
    /// 去除重复倒手的环路之后仍有净进展的部分，分母相同。
    pub net_effective: Ratio,
    /// 记录结束时窗口尚未走完，不计入上面的分母。
    pub censored: u64,
}

/// 某品类作为中转物的行为代理指标，不声称读到动机。
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MediumUse {
    /// 取得后又转出的居民 / 至少见过该品类（且非本人目标）的居民。
    pub coverage: Ratio,
    /// 见过该品类的非消费者 / 全部非消费者。
    pub exposure: Ratio,
    /// 转手过该品类的组数。
    pub groups: u64,
    pub passes: u64,
    /// 从取得到转出的平均轮数。
    pub mean_holding: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Metrics {
    pub rounds: u64,
    pub consumption: Ratio,
    pub group_consumption: Vec<Ratio>,
    pub agent_consumption: Vec<Ratio>,
    pub relay_acceptance: Ratio,
    pub exchanges: u64,
    pub same_kind_encounters: u64,
    /// 最后四分之一时段的成交数，用于识别停摆。
    pub late_exchanges: u64,
    pub relay: Vec<RelayWindow>,
    pub media: [MediumUse; KINDS],
}

#[derive(Clone, Copy, Debug)]
struct Acquisition {
    round: u64,
    kind: ItemKind,
    relay: bool,
    /// 仍在去环路径上。
    on_path: bool,
}

pub struct Collector {
    agents: Vec<AgentSpec>,
    rounds: u64,
    last: u64,
    consumed: Vec<u64>,
    acceptance: Ratio,
    exchanges: Vec<u64>,
    same_kind: u64,
    windows: Vec<RelayWindow>,
    /// 每人自上次补货以来的取得序列。
    chains: Vec<Vec<Acquisition>>,
    /// 已定论的中转取得，附消费轮次。
    resolved: Vec<(Acquisition, Option<u64>)>,
    exposed: [BTreeSet<usize>; KINDS],
    passed: [BTreeSet<usize>; KINDS],
    holding: [(u64, u64); KINDS],
}

impl Collector {
    pub fn new(agents: &[AgentSpec], windows: &[u64]) -> Self {
        Self {
            agents: agents.to_vec(),
            rounds: 0,
            last: 0,
            consumed: vec![0; agents.len()],
            acceptance: Ratio::default(),
            exchanges: Vec::new(),
            same_kind: 0,
            windows: windows
                .iter()
                .map(|&window| RelayWindow { window, ..Default::default() })
                .collect(),
            chains: vec![Vec::new(); agents.len()],
            resolved: Vec::new(),
            exposed: Default::default(),
            passed: Default::default(),
            holding: Default::default(),
        }
    }

    pub fn observe(&mut self, r: &RoundRecord) {
        self.last = r.round;
        self.rounds += 1;
        for (i, c) in r.choices.iter().enumerate() {
            if c.obs.is_relay_opportunity() {
                self.acceptance.add(c.action == Action::Accept);
            }
            if c.obs.shown != c.obs.target {
                self.exposed[c.obs.shown.index()].insert(i);
            }
        }
        let mut exchanges = 0;
        for event in &r.events {
            match &event.kind {
                EventKind::SameKind { .. } => self.same_kind += 1,
                EventKind::Exchanged { agents, given } => {
                    exchanges += 1;
                    for k in 0..2 {
                        let i = self.index(agents[k]);
                        self.acquire(i, r.round, given[k].kind, given[1 - k].kind);
                    }
                }
                EventKind::Consumed { agent, .. } => {
                    let i = self.index(*agent);
                    self.consumed[i] += 1;
                    let chain = std::mem::take(&mut self.chains[i]);
                    let done = chain.into_iter().filter(|a| a.relay).map(|a| (a, Some(r.round)));
                    self.resolved.extend(done);
                }
                _ => {}
            }
        }
        self.exchanges.push(exchanges);
    }

    fn index(&self, id: emergence_core::AgentId) -> usize {
        self.agents.iter().position(|a| a.id == id).expect("记录中的居民属于本场景")
    }

    fn acquire(&mut self, i: usize, round: u64, gave: ItemKind, got: ItemKind) {
        let spec = self.agents[i];
        let chain = &mut self.chains[i];
        // 转出一件经交换取得的物品，才算一次中转
        if let Some(previous) = chain.last() {
            let k = gave.index();
            self.passed[k].insert(i);
            self.holding[k].0 += round - previous.round;
            self.holding[k].1 += 1;
        }
        // 回到已走过的品类：其后的取得都是没有净进展的环路
        let revisits = |a: &Acquisition| a.on_path && a.kind == got;
        let back_to_start = got == spec.supply;
        let keep =
            if back_to_start { Some(0) } else { chain.iter().position(revisits).map(|p| p + 1) };
        if let Some(keep) = keep {
            chain[keep..].iter_mut().for_each(|a| a.on_path = false);
        }
        chain.push(Acquisition {
            round,
            kind: got,
            relay: got != spec.target,
            on_path: keep.is_none(),
        });
    }

    pub fn finish(mut self) -> Metrics {
        let open = self.chains.iter().flatten().filter(|a| a.relay).map(|a| (*a, None));
        self.resolved.extend(open);
        for (a, eaten) in &self.resolved {
            for w in &mut self.windows {
                // 按取得时间截尾，不看结果，否则会偏向已成功的样本
                if self.last - a.round < w.window {
                    w.censored += 1;
                    continue;
                }
                let within = eaten.is_some_and(|e| e - a.round <= w.window);
                w.effective.add(within);
                w.net_effective.add(within && a.on_path);
            }
        }
        let ratio = |hits: u64| Ratio { hits, total: self.rounds };
        let agent_consumption: Vec<Ratio> = self.consumed.iter().map(|&c| ratio(c)).collect();
        let groups = self.agents.iter().map(|a| a.group as usize + 1).max().unwrap_or(0);
        let mut group_consumption = vec![Ratio::default(); groups];
        let mut consumption = Ratio::default();
        for (a, r) in self.agents.iter().zip(&agent_consumption) {
            group_consumption[a.group as usize].merge(*r);
            consumption.merge(*r);
        }
        let media = std::array::from_fn(|k| {
            let others = self.agents.iter().filter(|a| a.target.index() != k).count() as u64;
            let exposed = self.exposed[k].len() as u64;
            let groups: BTreeSet<u8> =
                self.passed[k].iter().map(|&i| self.agents[i].group).collect();
            let (sum, passes) = self.holding[k];
            MediumUse {
                coverage: Ratio { hits: self.passed[k].len() as u64, total: exposed },
                exposure: Ratio { hits: exposed, total: others },
                groups: groups.len() as u64,
                passes,
                mean_holding: (passes > 0).then(|| sum as f64 / passes as f64),
            }
        });
        let late = self.exchanges.len() - self.exchanges.len() / 4;
        Metrics {
            rounds: self.rounds,
            consumption,
            group_consumption,
            agent_consumption,
            relay_acceptance: self.acceptance,
            exchanges: self.exchanges.iter().sum(),
            same_kind_encounters: self.same_kind,
            late_exchanges: self.exchanges[late..].iter().sum(),
            relay: self.windows,
            media,
        }
    }
}
