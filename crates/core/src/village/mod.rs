//! C1｜第一位商人。E01 的可玩变体：主动选人、两格携带、持续饥饿、往来笔记。
//!
//! 玩家与居民遵守同一套规则，看到同样的信息。需求不公开，只能从往来中推断。

mod menu;
mod players;

pub use menu::{PRODUCE, STAGE_ACT, STAGE_ASK, STAGE_GIVE, STAGE_REPLY, VISIT, WAIT};
pub use players::{agreeable, careful, direct, refuser};

use crate::staged::{Menu, StagedEnvironment};
use crate::tabular::Outcome;
use crate::{AgentId, PrivateRng, Purpose};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const GOODS: [&str; 4] = ["苹果", "面包", "铁", "木材"];
/// 饱足度上限。每轮减 1，不浪费时才吃。
pub const FULL: u32 = 12;
const START: u32 = 6;
/// 同一轮最多看到的上门提议。
const OFFERS: usize = 3;
const UTILITY_EPS: f64 = 0.1;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VillageParams {
    pub agents_per_group: usize,
    /// 每轮能拜访的人选数，1～4。为 1 时没有选人的余地。
    pub candidates: usize,
    /// 携带格数，1～2。
    pub slots: usize,
    /// 一餐增加的饱足度，1～6。越小越要频繁换到食物。
    pub meal: u32,
    /// 接受提议是否用掉本轮。关闭后点头没有代价。
    pub reply_costs_round: bool,
    /// 是否记得往来；关闭后笔记始终为空。
    pub memory: bool,
    /// 平均每隔多少轮有一名居民换成新来者；0 表示从不换人。
    pub turnover: u32,
}

impl VillageParams {
    pub fn validate(&self) -> Result<(), String> {
        let ok = |ok: bool, m: &str| if ok { Ok(()) } else { Err(m.to_owned()) };
        ok((2..=100).contains(&self.agents_per_group), "agents_per_group 须在 2～100")?;
        ok((1..=4).contains(&self.candidates), "candidates 须在 1～4")?;
        ok((1..=2).contains(&self.slots), "slots 须在 1～2")?;
        ok((1..=6).contains(&self.meal), "meal 须在 1～6")
    }
}

/// 关于某个人的笔记，全部来自本人经历。物品集合用位掩码表示。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Note {
    /// 最近一次见到他展示的物品。
    pub had: u8,
    /// 他向我要过、或收下过的物品；之后若拒收则移除。
    pub wanted: u8,
    /// 他拒收过的物品；之后若收下则移除。
    pub refused: u8,
    /// 成交次数。
    pub deals: u32,
    /// 最近一次我的提议或他的提议是否成交；没有往来时为空。
    pub agreed: Option<bool>,
    /// 我向他提议后连续未成交的次数，成交后归零。
    pub misses: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Villager {
    pub supply: u8,
    pub target: u8,
    /// 各种物品的件数，总数不超过携带格。
    pub goods: [u8; 4],
    pub satiety: u32,
    pub notes: BTreeMap<AgentId, Note>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Proposal {
    pub from: AgentId,
    pub to: AgentId,
    pub give: u8,
    pub ask: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Reply {
    Accepted,
    Declined,
    /// 对方已没有所要的物品，或上门的人太多没看到。
    Missed,
    /// 双方同意，但物品已在同一轮给了别人。
    Conflict,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum VillageEvent {
    Proposed(Proposal),
    Answered {
        proposal: Proposal,
        reply: Reply,
    },
    Produced {
        agent: AgentId,
        good: u8,
    },
    Ate {
        agent: AgentId,
    },
    /// 原来的居民离开，换成互不相识的新来者。
    Replaced {
        agent: AgentId,
    },
    /// 选择时可行，执行时手里的物品或空格已变化。
    Failed {
        agent: AgentId,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Person {
    pub id: AgentId,
    pub shows: u8,
    pub note: Note,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Visitor {
    pub index: usize,
    pub person: Person,
    pub give: u8,
    pub ask: u8,
}

/// 玩家与居民共用的局部观测。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct View {
    pub agent: AgentId,
    pub supply: u8,
    pub target: u8,
    pub goods: [u8; 4],
    pub free: usize,
    pub satiety: u32,
    pub people: Vec<Person>,
    pub visitors: Vec<Visitor>,
    pub notes: BTreeMap<AgentId, Note>,
    /// 接受提议后本轮是否结束。
    pub reply_costs_round: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Village {
    params: VillageParams,
    villagers: Vec<Villager>,
    proposals: Vec<Proposal>,
    produced: [u64; 4],
    eaten: [u64; 4],
    tick: u64,
}

pub fn mask(goods: &[u8; 4]) -> u8 {
    (0..4).filter(|&g| goods[g] > 0).fold(0, |m, g| m | 1 << g)
}

impl Village {
    /// 物品在供需循环中的次序由 `seed` 决定，编号本身不透露谁需要什么。
    pub fn new(params: VillageParams, seed: u64) -> Result<Self, String> {
        params.validate()?;
        let mut rng = PrivateRng::at(seed, Purpose::Map, 0, 0);
        let mut order = [0u8, 1, 2, 3];
        rng.shuffle(&mut order);
        let mut villagers: Vec<Villager> = (0..4 * params.agents_per_group)
            .map(|i| {
                let (supply, target) = (order[i % 4], order[(i + 1) % 4]);
                let mut goods = [0; 4];
                goods[usize::from(supply)] = 1;
                Villager { supply, target, goods, satiety: START, notes: BTreeMap::new() }
            })
            .collect();
        // 编号不对应供需位置
        rng.shuffle(&mut villagers);
        let mut produced = [0; 4];
        villagers.iter().for_each(|v| produced[usize::from(v.supply)] += 1);
        Ok(Self { params, villagers, proposals: Vec::new(), produced, eaten: [0; 4], tick: 0 })
    }

    pub fn params(&self) -> &VillageParams {
        &self.params
    }

    pub fn villagers(&self) -> &[Villager] {
        &self.villagers
    }

    pub fn utility(satiety: u32) -> f64 {
        let n = f64::from(satiety) / f64::from(FULL);
        (1.0 + n / UTILITY_EPS).ln() / (1.0 + 1.0 / UTILITY_EPS).ln()
    }

    fn person(&self, me: usize, id: AgentId) -> Person {
        Person {
            id,
            shows: mask(&self.villagers[id.0 as usize].goods),
            note: self.villagers[me].notes.get(&id).copied().unwrap_or_default(),
        }
    }

    /// 本轮能拜访的人，随机且不重复。
    fn around(&self, me: usize, seed: u64) -> Vec<Person> {
        let id = AgentId(me as u32);
        let mut rng = PrivateRng::at(seed, Purpose::Matching, self.tick + 1, me as u64);
        let mut others: Vec<AgentId> =
            (0..self.villagers.len() as u32).map(AgentId).filter(|a| *a != id).collect();
        rng.shuffle(&mut others);
        others.truncate(self.params.candidates);
        others.into_iter().map(|a| self.person(me, a)).collect()
    }

    fn view(&self, me: usize, seed: u64) -> View {
        let v = &self.villagers[me];
        let id = AgentId(me as u32);
        let mut visitors: Vec<Visitor> = self
            .proposals
            .iter()
            .enumerate()
            .filter(|(_, p)| p.to == id && v.goods[usize::from(p.ask)] > 0)
            .map(|(index, p)| Visitor {
                index,
                person: self.person(me, p.from),
                give: p.give,
                ask: p.ask,
            })
            .collect();
        let subject = 1 << 32 | me as u64;
        PrivateRng::at(seed, Purpose::Conflict, self.tick + 1, subject).shuffle(&mut visitors);
        visitors.truncate(OFFERS);
        View {
            agent: id,
            supply: v.supply,
            target: v.target,
            goods: v.goods,
            free: self.params.slots - v.goods.iter().sum::<u8>() as usize,
            satiety: v.satiety,
            people: self.around(me, seed),
            visitors,
            notes: v.notes.clone(),
            reply_costs_round: self.params.reply_costs_round,
        }
    }

    /// 只把别人关于 `who` 的笔记换成 `other` 世界中的那份，其余不变。
    pub fn borrow_reputation(&mut self, other: &Self, who: AgentId) {
        for (v, o) in self.villagers.iter_mut().zip(&other.villagers) {
            match o.notes.get(&who) {
                Some(note) => v.notes.insert(who, *note),
                None => v.notes.remove(&who),
            };
        }
    }

    /// 停止换人，供试玩期间保持同一批居民。
    pub fn settle_down(&mut self) {
        self.params.turnover = 0;
    }

    /// 让这个位置换成一名新来者：互不相识，饱足度回到初值，手里的物品留下。
    pub fn newcomer(&mut self, who: AgentId) {
        for v in &mut self.villagers {
            v.notes.remove(&who);
        }
        self.proposals.retain(|p| p.from != who && p.to != who);
        let v = &mut self.villagers[who.0 as usize];
        v.notes.clear();
        v.satiety = START;
    }

    fn note(&mut self, me: AgentId, other: AgentId, write: impl FnOnce(&mut Note)) {
        if self.params.memory {
            write(self.villagers[me.0 as usize].notes.entry(other).or_default());
        }
    }

    /// 双方各写一笔。拒绝只让提议人得知对方不收这件物品。
    fn remember(&mut self, p: &Proposal, reply: Reply) {
        let (give, ask) = (1u8 << p.give, 1u8 << p.ask);
        let agreed = reply == Reply::Accepted;
        self.note(p.from, p.to, |n| {
            n.agreed = Some(agreed);
            n.misses = if agreed { 0 } else { n.misses + 1 };
            match reply {
                Reply::Accepted => {
                    (n.wanted, n.refused) = (n.wanted | give, n.refused & !give);
                    n.deals += 1;
                }
                Reply::Declined => (n.wanted, n.refused) = (n.wanted & !give, n.refused | give),
                Reply::Missed | Reply::Conflict => {}
            }
        });
        self.note(p.to, p.from, |n| {
            (n.wanted, n.refused) = (n.wanted | ask, n.refused & !ask);
            n.agreed = Some(agreed);
            n.deals += u32::from(agreed);
            if agreed {
                n.misses = 0;
            }
        });
    }

    fn swap(&mut self, p: &Proposal) -> bool {
        let [from, to] = [p.from, p.to].map(|a| a.0 as usize);
        let (give, ask) = (usize::from(p.give), usize::from(p.ask));
        if self.villagers[from].goods[give] == 0 || self.villagers[to].goods[ask] == 0 {
            return false;
        }
        for (who, minus, plus) in [(from, give, ask), (to, ask, give)] {
            self.villagers[who].goods[minus] -= 1;
            self.villagers[who].goods[plus] += 1;
        }
        true
    }
}

impl StagedEnvironment for Village {
    type Event = VillageEvent;
    type View = View;

    fn features(&self) -> usize {
        menu::FEATURES
    }

    fn population(&self) -> usize {
        self.villagers.len()
    }

    fn tick(&self) -> u64 {
        self.tick
    }

    fn views(&self, seed: u64) -> Vec<View> {
        (0..self.villagers.len()).map(|i| self.view(i, seed)).collect()
    }

    fn menu(&self, view: &View, prefix: &[u8]) -> Option<Menu> {
        menu::next(view, prefix)
    }

    fn settle(&mut self, seed: u64, plans: &[Vec<u8>]) -> Result<Outcome<VillageEvent>, String> {
        let views = self.views(seed);
        menu::validate(&views, plans)?;
        let mut events = Vec::new();
        // 记下本轮看到的展示，发生在任何物品易手之前
        for v in &views {
            for p in v.people.iter().chain(v.visitors.iter().map(|o| &o.person)) {
                self.note(v.agent, p.id, |n| n.had = p.shows);
            }
        }
        let proposals = std::mem::take(&mut self.proposals);
        let mut order: Vec<usize> = (0..proposals.len()).collect();
        PrivateRng::at(seed, Purpose::Conflict, self.tick + 1, 0).shuffle(&mut order);
        for index in order {
            let p = proposals[index];
            let to = p.to.0 as usize;
            let reply = match views[to].visitors.iter().position(|o| o.index == index) {
                Some(k) if usize::from(plans[to][0]) == k + 1 => {
                    if self.swap(&p) {
                        Reply::Accepted
                    } else {
                        Reply::Conflict
                    }
                }
                Some(_) => Reply::Declined,
                None => Reply::Missed,
            };
            self.remember(&p, reply);
            events.push(VillageEvent::Answered { proposal: p, reply });
        }
        for (view, plan) in views.iter().zip(plans) {
            let agent = view.agent;
            let v = &mut self.villagers[agent.0 as usize];
            // 接受提议用掉本轮时，没有后续动作
            let Some(&act) = plan.get(1) else { continue };
            match act {
                WAIT => {}
                PRODUCE if v.goods.iter().sum::<u8>() as usize >= self.params.slots => {
                    events.push(VillageEvent::Failed { agent });
                }
                PRODUCE => {
                    v.goods[usize::from(v.supply)] += 1;
                    self.produced[usize::from(v.supply)] += 1;
                    events.push(VillageEvent::Produced { agent, good: v.supply });
                }
                _ if v.goods[usize::from(plan[2])] == 0 => {
                    events.push(VillageEvent::Failed { agent });
                }
                visit => {
                    let to = view.people[usize::from(visit - VISIT)].id;
                    let p = Proposal { from: agent, to, give: plan[2], ask: plan[3] };
                    self.proposals.push(p);
                    events.push(VillageEvent::Proposed(p));
                }
            }
        }
        let mut rewards = Vec::with_capacity(self.villagers.len());
        for (i, v) in self.villagers.iter_mut().enumerate() {
            v.satiety = v.satiety.saturating_sub(1);
            let target = usize::from(v.target);
            if v.goods[target] > 0 && v.satiety + self.params.meal <= FULL {
                v.goods[target] -= 1;
                v.satiety += self.params.meal;
                self.eaten[target] += 1;
                events.push(VillageEvent::Ate { agent: AgentId(i as u32) });
            }
            rewards.push(Self::utility(v.satiety));
        }
        self.tick += 1;
        if self.params.turnover > 0 {
            let mut rng = PrivateRng::at(seed, Purpose::Map, self.tick, 0);
            if rng.below(self.params.turnover as usize) == 0 {
                let agent = AgentId(rng.below(self.villagers.len()) as u32);
                self.newcomer(agent);
                events.push(VillageEvent::Replaced { agent });
            }
        }
        Ok(Outcome { rewards, events })
    }

    fn audit(&self) -> Result<(), String> {
        for g in 0..4 {
            let held: u64 = self.villagers.iter().map(|v| u64::from(v.goods[g])).sum();
            if self.produced[g] != self.eaten[g] + held {
                return Err(format!("{} 总账不平", GOODS[g]));
            }
        }
        let over = |v: &Villager| v.goods.iter().sum::<u8>() as usize > self.params.slots;
        if self.villagers.iter().any(over) { Err("超过携带格数".into()) } else { Ok(()) }
    }
}
