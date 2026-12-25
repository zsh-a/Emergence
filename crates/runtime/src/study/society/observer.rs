//! 统一世界的离线观察指标。来源按先进先出归因，只统计采集品，不含工具。

use super::super::staged::StagedRecord;
use super::super::{Measure, Observer};
use emergence_core::AgentId;
use emergence_core::society::{
    FOOD, FULL, Holder, IRON, POOL, QUOTE, REACH, REST, Reply, STONE, Society, SocietyEvent, TOOL,
    WOOD, distance,
};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// 采集件数少于此数的居民不计入专业化。
const MIN_GATHERED: u64 = 50;
const SPECIALIST: f64 = 0.75;
/// 成交少于此数的世界不计算地点集中度。
const MIN_TRADES: f64 = 20.0;
/// 统计地点集中度的方块边长。
const BLOCK: u16 = 4;
/// 持续生产组织：用共同库存完工至少两次，首末相隔至少这么多时段。
const LASTING: u64 = 24;
/// 多少时段内把同种物品换回给同一人算作倒手。
const UNDO: u64 = 12;

pub const UTILITY: &str = "每时段效用";
pub const TRADES: &str = "每百人·时段成交";
pub const FOREIGN: &str = "他人产品消费占比";
pub const TRANSIT: &str = "转手占比";
pub const UNDONE: &str = "倒手成交占比";
pub const MAIN_SHARE: &str = "主产品采集占比";
pub const COMPLEMENTARY: &str = "互补专业者占比";
pub const PARTNER: &str = "两笔成交同一对象的概率";
pub const PARTNER_FLOW: &str = "按相遇打散的同一对象概率";
pub const PLACE: &str = "成交地点集中度";
pub const PLACE_FLOW: &str = "按人流打散的集中度";
pub const TEAM: &str = "多人投入占比";
pub const TOOLED: &str = "用工具采集占比";
pub const MEMBERS: &str = "共同库存成员占比";
pub const LASTING_ORGS: &str = "持续生产组织数";

#[derive(Clone, Copy, Default)]
struct Lot {
    producer: Option<AgentId>,
    bought: bool,
    depositor: Option<AgentId>,
}

type Lots = [VecDeque<Lot>; 4];

#[derive(Default)]
struct Organization {
    finished: Vec<u64>,
    workers: BTreeSet<AgentId>,
    changed: Option<u64>,
}

#[derive(Default)]
pub struct SocietyObserver {
    n: usize,
    ticks: f64,
    utility: f64,
    shortage: [f64; 2],
    kinds: [u64; 8],
    answers: BTreeMap<u8, u64>,
    trades: u64,
    traded: u64,
    undone: u64,
    /// （交出者, 接收者, 物品）最近一次成交的时段。
    last_given: BTreeMap<(usize, usize, u8), u64>,
    given: u64,
    passed_on: u64,
    eaten: u64,
    foreign: u64,
    held: Vec<Lots>,
    shared: BTreeMap<u32, Lots>,
    gathered: Vec<[u64; 2]>,
    gathers: u64,
    tooled: u64,
    deals: Vec<BTreeMap<usize, u64>>,
    meetings: Vec<u64>,
    met: u64,
    trade_at: BTreeMap<[u16; 2], f64>,
    people_at: BTreeMap<[u16; 2], f64>,
    projects: u64,
    team: u64,
    tools: u64,
    member_ticks: f64,
    withdrawn: u64,
    others_deposit: u64,
    organizations: BTreeMap<u32, Organization>,
    failed: u64,
}

fn take(lots: &mut Lots, good: usize, n: u32) -> Vec<Lot> {
    (0..n).map(|_| lots[good].pop_front().unwrap_or_default()).collect()
}

fn block(pos: [u16; 2]) -> [u16; 2] {
    pos.map(|v| v / BLOCK)
}

impl SocietyObserver {
    /// 从中途开始观察时，既有存货来源不明，不计入他人产品或转手。
    pub fn new(world: &Society) -> Self {
        let n = world.residents().len();
        let unknown = |stock: &[u32; 5]| {
            [FOOD, WOOD, STONE, IRON].map(|g| vec![Lot::default(); stock[g] as usize].into())
        };
        Self {
            n,
            gathered: vec![[0; 2]; n],
            deals: vec![BTreeMap::new(); n],
            meetings: vec![0; n * n],
            held: world.residents().iter().map(|r| unknown(&r.stock)).collect(),
            shared: world.pools().iter().map(|(&k, p)| (k, unknown(&p.stock))).collect(),
            ..Self::default()
        }
    }

    fn event(&mut self, tick: u64, event: &SocietyEvent) {
        use SocietyEvent as E;
        let at = |a: &AgentId| a.0 as usize;
        match event {
            E::Answered { proposal: p, reply, pos } => {
                let Some(t) = p.terms else { return };
                *self.answers.entry(*reply as u8).or_default() += 1;
                if *reply != Reply::Accepted {
                    return;
                }
                self.trades += 1;
                self.traded += u64::from(t.give_count) + u64::from(t.ask_count);
                *self.trade_at.entry(block(*pos)).or_default() += 1.0;
                let (a, b) = (at(&p.from), at(&p.to));
                for (x, y) in [(a, b), (b, a)] {
                    *self.deals[x].entry(y).or_default() += 1;
                }
                let legs = [(a, b, t.give), (b, a, t.ask)];
                let back = |&(x, y, g): &(usize, usize, u8)| {
                    self.last_given.get(&(y, x, g)).is_some_and(|&at| tick - at <= UNDO)
                };
                self.undone += u64::from(legs.iter().any(back));
                self.last_given.extend(legs.map(|leg| (leg, tick)));
                let mut moves = Vec::new();
                for (x, y, g, n) in [(a, b, t.give, t.give_count), (b, a, t.ask, t.ask_count)] {
                    if usize::from(g) != TOOL {
                        moves.push((y, g, take(&mut self.held[x], g.into(), n.into())));
                    }
                }
                for (to, g, lots) in moves {
                    self.given += lots.len() as u64;
                    self.passed_on += lots.iter().filter(|l| l.bought).count() as u64;
                    let lots = lots.into_iter().map(|l| Lot { bought: true, ..l });
                    self.held[to][usize::from(g)].extend(lots);
                }
            }
            E::Gathered { agent, good, count, tool } => {
                self.gathers += 1;
                self.tooled += u64::from(*tool);
                if usize::from(*good) <= WOOD {
                    self.gathered[at(agent)][usize::from(*good)] += u64::from(*count);
                }
                let lot = Lot { producer: Some(*agent), ..Lot::default() };
                let lots = std::iter::repeat_n(lot, *count as usize);
                self.held[at(agent)][usize::from(*good)].extend(lots);
            }
            E::Consumed { agent, good } => {
                let lot = take(&mut self.held[at(agent)], (*good).into(), 1)[0];
                self.eaten += 1;
                self.foreign += u64::from(lot.producer.is_some_and(|p| p != *agent));
            }
            E::HandMade { agent } => {
                take(&mut self.held[at(agent)], WOOD, 1);
                take(&mut self.held[at(agent)], STONE, 2);
                self.tools += 1;
            }
            E::Invested { agent, good, from_pool, .. } => {
                let lots = match from_pool {
                    Some(id) => self.shared.entry(*id).or_default(),
                    None => &mut self.held[at(agent)],
                };
                take(lots, (*good).into(), 1);
            }
            E::Completed { inputs, output, .. } => {
                self.projects += 1;
                self.tools += u64::from(*output);
                let workers: BTreeSet<AgentId> = inputs.iter().map(|i| i.worker).collect();
                self.team += u64::from(workers.len() > 1);
                let pools: BTreeSet<u32> = inputs
                    .iter()
                    .filter_map(|i| if let Holder::Pool(id) = i.holder { Some(id) } else { None })
                    .collect();
                for id in pools {
                    let o = self.organizations.entry(id).or_default();
                    o.finished.push(tick);
                    o.workers.extend(&workers);
                }
            }
            E::Moved { agent, pool, good, count } if usize::from(*good) != TOOL => {
                let (g, n) = (usize::from(*good), count.unsigned_abs());
                let shared = self.shared.entry(*pool).or_default();
                let own = &mut self.held[at(agent)];
                if *count > 0 {
                    let lots = take(own, g, n);
                    let lots = lots.into_iter().map(|l| Lot { depositor: Some(*agent), ..l });
                    shared[g].extend(lots);
                } else {
                    let lots = take(shared, g, n);
                    self.withdrawn += u64::from(n);
                    let others = |l: &&Lot| l.depositor.is_some_and(|d| d != *agent);
                    self.others_deposit += lots.iter().filter(others).count() as u64;
                    own[g].extend(lots);
                }
            }
            E::Collected { agent, good } if usize::from(*good) != TOOL => {
                self.held[at(agent)][usize::from(*good)].push_back(Lot::default());
            }
            E::Left { pool, .. } | E::Joined { pool, .. } => {
                let o = self.organizations.entry(*pool).or_default();
                // 组建当时的加入不算更替
                if !o.finished.is_empty() {
                    o.changed = Some(tick);
                }
            }
            E::Dissolved { pool, .. } => {
                self.shared.remove(pool);
            }
            E::Dropped { agent, good, count } if usize::from(*good) != TOOL => {
                take(&mut self.held[at(agent)], (*good).into(), *count);
            }
            E::Failed { .. } => self.failed += 1,
            _ => {}
        }
    }

    /// 任取某人的两笔成交，对象相同的概率；以及对象按相遇次数随机决定时的期望。
    /// 两者按同样的成交对数加权，成交少时也没有偏差。
    fn partners(&self) -> [Measure; 2] {
        let (mut same, mut flow, mut pairs) = (0.0, 0.0, 0.0);
        for (i, deals) in self.deals.iter().enumerate() {
            let ordered = |n: u64| (n * n.saturating_sub(1)) as f64;
            let weight = ordered(deals.values().sum());
            let row = &self.meetings[i * self.n..(i + 1) * self.n];
            let met = row.iter().sum::<u64>() as f64;
            if weight > 0.0 && met > 0.0 {
                pairs += weight;
                same += deals.values().map(|&n| ordered(n)).sum::<f64>();
                flow += weight * row.iter().map(|&m| (m as f64 / met).powi(2)).sum::<f64>();
            }
        }
        [Measure::new(PARTNER, same, pairs), Measure::new(PARTNER_FLOW, flow, pairs)]
    }

    /// 成交分布的赫芬达尔指数，以及同样多笔成交按人流随机落点时的期望值。
    fn places(&self) -> [Measure; 2] {
        let trades = self.trades as f64;
        let people: f64 = self.people_at.values().sum();
        let squares = |m: &BTreeMap<_, f64>, all: f64| -> f64 {
            m.values().map(|v| (v / all) * (v / all)).sum()
        };
        let enough = f64::from(u8::from(trades >= MIN_TRADES && people > 0.0));
        let (actual, shuffled) = if enough > 0.0 {
            let flow = squares(&self.people_at, people);
            (squares(&self.trade_at, trades), 1.0 / trades + (1.0 - 1.0 / trades) * flow)
        } else {
            (0.0, 0.0)
        };
        [Measure::new(PLACE, actual, enough), Measure::new(PLACE_FLOW, shuffled, enough)]
    }
}

impl Observer<Society> for SocietyObserver {
    fn observe(&mut self, world: &Society, record: &StagedRecord<SocietyEvent>) {
        let residents = world.residents();
        let n = self.n as f64;
        self.ticks += 1.0;
        self.utility += record.rewards.iter().sum::<f64>() / n;
        for plan in &record.plans {
            if let Some(&k) = plan.choices.get(1) {
                self.kinds[usize::from(k)] += 1;
            }
        }
        for e in &record.events {
            self.event(record.tick, e);
        }
        for (i, r) in residents.iter().enumerate() {
            for g in 0..2 {
                self.shortage[g] += (1.0 - f64::from(r.needs[g]) / f64::from(FULL)) / n;
            }
            self.member_ticks += f64::from(u8::from(r.pool.is_some())) / n;
            for (j, other) in residents.iter().enumerate().skip(i + 1) {
                if distance(r.pos, other.pos) <= REACH {
                    self.met += 1;
                    self.meetings[i * self.n + j] += 1;
                    self.meetings[j * self.n + i] += 1;
                    for p in [r.pos, other.pos] {
                        *self.people_at.entry(block(p)).or_default() += 1.0;
                    }
                }
            }
        }
    }

    fn finish(self) -> Vec<Measure> {
        let n = self.n as f64;
        let slots = self.ticks * n;
        let answered: u64 = self.answers.values().sum();
        let reply = |r: Reply| *self.answers.get(&(r as u8)).unwrap_or(&0) as f64;
        let active: Vec<[u64; 2]> =
            self.gathered.iter().copied().filter(|g| g[0] + g[1] >= MIN_GATHERED).collect();
        let share = |g: &[u64; 2], k: usize| g[k] as f64 / (g[0] + g[1]) as f64;
        let main: f64 = active.iter().map(|g| share(g, 0).max(share(g, 1))).sum();
        let experts = |k| active.iter().filter(|g| share(g, k) >= SPECIALIST).count();
        let lasting = |o: &&Organization| {
            let (first, last) = (o.finished.first(), o.finished.last());
            o.workers.len() > 1
                && first.zip(last).is_some_and(|(a, b)| o.finished.len() > 1 && b - a >= LASTING)
        };
        let survived = |o: &&Organization| {
            o.changed.is_some_and(|t| o.finished.last().is_some_and(|&last| last > t))
        };
        let orgs: Vec<&Organization> = self.organizations.values().filter(lasting).collect();
        let kept = orgs.iter().copied().filter(survived).count();
        let [partner, partner_flow] = self.partners();
        let [place, place_flow] = self.places();
        vec![
            Measure::new(UTILITY, self.utility, self.ticks),
            Measure::new("食物缺口", self.shortage[0], self.ticks),
            Measure::new("木材缺口", self.shortage[1], self.ticks),
            Measure::new(FOREIGN, self.foreign as f64, self.eaten as f64),
            Measure::new(MAIN_SHARE, main, active.len() as f64),
            Measure::new(COMPLEMENTARY, 2.0 * experts(0).min(experts(1)) as f64, n),
            Measure::new(TRADES, 100.0 * self.trades as f64, slots),
            Measure::new("每百次近处相遇成交", 100.0 * self.trades as f64, self.met as f64),
            Measure::new("报价成交率", reply(Reply::Accepted), answered as f64),
            Measure::new("报价被拒率", reply(Reply::Declined), answered as f64),
            Measure::new("系统冲突占报价", reply(Reply::Conflict), answered as f64),
            Measure::new("每笔成交件数", self.traded as f64, self.trades as f64),
            Measure::new(TRANSIT, self.passed_on as f64, self.given as f64),
            Measure::new(UNDONE, self.undone as f64, self.trades as f64),
            partner,
            partner_flow,
            place,
            place_flow,
            Measure::new("报价时段占比", self.kinds[usize::from(QUOTE)] as f64, slots),
            Measure::new(TOOLED, self.tooled as f64, self.gathers as f64),
            Measure::new("每千人·时段制成工具", 1000.0 * self.tools as f64, slots),
            Measure::new("每千人·时段联合完工", 1000.0 * self.projects as f64, slots),
            Measure::new(TEAM, self.team as f64, self.projects as f64),
            Measure::new(MEMBERS, self.member_ticks, self.ticks),
            Measure::new("取用他人存入占比", self.others_deposit as f64, self.withdrawn as f64),
            Measure::new(LASTING_ORGS, orgs.len() as f64, 1.0),
            Measure::new("成员更替后仍生产的组织占比", kept as f64, orgs.len() as f64),
            Measure::new("共同库存操作时段占比", self.kinds[usize::from(POOL)] as f64, slots),
            Measure::new("休息时段占比", self.kinds[usize::from(REST)] as f64, slots),
            Measure::new("执行失败占比", self.failed as f64, slots),
        ]
    }
}
