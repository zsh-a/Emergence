//! E03｜从认识某人到长期合作。发起人把投入交给加工者，加工者下一时段决定返还多少。
//!
//! 一个周期三个时段：提议 → 答复并加工 → 返还。两半居民逐周期轮换角色。
//! 少交没有系统惩罚；每消费 1 份产物记 1 点效用，不设饱和，因此留下的每一份都有价值。

use crate::tabular::{Cue, Environment, Outcome, Space, check_actions};
use crate::{AgentId, PrivateRng, Purpose};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, VecDeque};

pub const TICKS_PER_CYCLE: u64 = 3;
pub const OUTPUT: u8 = 3;
const MEMORY: usize = 8;
/// 距上次收到交付不超过这么多周期算“近期”。
const RECENT: u64 = 4;
const CODES: u32 = 8;
const NO_HISTORY: u32 = 0;
const ABSENT: u32 = CODES - 1;
const PROMISES: u32 = 3;
const REPLY: u32 = CODES * CODES;
const RETURN: u32 = REPLY + CODES * PROMISES;
const STATES: usize = (RETURN + CODES * PROMISES) as usize;
const ACTIONS: usize = 5;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeliveryParams {
    pub agents: usize,
    /// 发起人自己使用 1 份投入得到的可消费量。
    pub solo_yield: u8,
    /// 每次相遇都抹去可识别身份。
    pub anonymous: bool,
    /// 取消伙伴选择，由环境随机指定一人。
    pub forced_partner: bool,
    /// 提议是否附带约定量。
    pub promises: bool,
    /// 到期自动转移约定量，加工者没有返还决策。
    pub enforced: bool,
}

impl DeliveryParams {
    pub fn validate(&self) -> Result<(), String> {
        if self.agents < 6 || !self.agents.is_multiple_of(2) || self.agents > 10_000 {
            return Err(format!("agents 须为 6～10000 的偶数，当前为 {}", self.agents));
        }
        if !(1..=OUTPUT).contains(&self.solo_yield) {
            return Err(format!("solo_yield 须为 1～{OUTPUT}"));
        }
        if self.enforced && !self.promises {
            return Err("enforced 需要 promises = true，否则没有可执行的约定量".into());
        }
        Ok(())
    }
}

/// 亲历的一次交付。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Encounter {
    pub cycle: u64,
    pub was_initiator: bool,
    pub input: u8,
    pub promised: Option<u8>,
    pub delivered: u8,
    pub gained: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Deal {
    pub initiator: AgentId,
    pub processor: AgentId,
    pub promised: Option<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SoloReason {
    Chosen,
    /// 与他人争用同一加工者，抽签未中。
    LostDraw,
    Declined,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum DeliveryEvent {
    /// 发起人本周期可选的对象；`previous` 是其中最近一次合作过的人。
    Met {
        agent: AgentId,
        candidates: Vec<AgentId>,
        previous: Option<AgentId>,
    },
    Proposed(Deal),
    /// 多人找同一加工者时的候选与胜者。
    Drawn {
        processor: AgentId,
        among: Vec<AgentId>,
        winner: AgentId,
    },
    Solo {
        agent: AgentId,
        gained: u8,
        reason: SoloReason,
    },
    Accepted(Deal),
    Delivered {
        deal: Deal,
        returned: u8,
        kept: u8,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Totals {
    pub granted: u64,
    pub used_alone: u64,
    pub processed: u64,
    pub output: u64,
    pub returned: u64,
    pub kept: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Delivery {
    params: DeliveryParams,
    /// 每人对每位伙伴最近 8 次可见事件。
    memory: Vec<BTreeMap<u32, VecDeque<Encounter>>>,
    last_partner: Vec<Option<u32>>,
    /// 本周期进行中的委托；第二时段后只剩已接受的。
    deals: Vec<Deal>,
    totals: Totals,
    tick: u64,
}

impl Delivery {
    pub fn new(params: DeliveryParams) -> Result<Self, String> {
        params.validate()?;
        let n = params.agents;
        Ok(Self {
            params,
            memory: vec![BTreeMap::new(); n],
            last_partner: vec![None; n],
            deals: Vec::new(),
            totals: Totals::default(),
            tick: 0,
        })
    }

    pub fn totals(&self) -> Totals {
        self.totals
    }

    pub fn memory(&self, agent: AgentId, partner: AgentId) -> Option<&VecDeque<Encounter>> {
        self.memory.get(agent.0 as usize)?.get(&partner.0)
    }

    pub fn deals(&self) -> &[Deal] {
        &self.deals
    }

    fn cycle(&self) -> u64 {
        self.tick / TICKS_PER_CYCLE
    }

    fn initiators(&self) -> impl Iterator<Item = u32> + use<> {
        let first = (self.cycle() % 2) as u32;
        (0..self.params.agents as u32).filter(move |i| i % 2 == first)
    }

    /// 上次合作者仍可找到，另加一名随机对象；顺序随机，位置不含信息。
    fn candidates(&self, seed: u64, me: u32) -> Vec<u32> {
        let mut rng = PrivateRng::at(seed, Purpose::Matching, self.tick + 1, me.into());
        let others: Vec<u32> = (0..self.params.agents as u32).filter(|i| i % 2 != me % 2).collect();
        let any = |rng: &mut PrivateRng| others[rng.below(others.len())];
        if self.params.forced_partner {
            return vec![any(&mut rng)];
        }
        let first = any(&mut rng);
        let first = self.last_partner[me as usize].unwrap_or(first);
        let second = loop {
            let c = any(&mut rng);
            if c != first {
                break c;
            }
        };
        let mut both = vec![first, second];
        rng.shuffle(&mut both);
        both
    }

    /// 本人对某人的记忆：上次对方作为加工者交回多少，以及是否近期。
    fn code(&self, me: u32, other: u32) -> u32 {
        if self.params.anonymous {
            return NO_HISTORY;
        }
        let received = self.memory[me as usize]
            .get(&other)
            .and_then(|m| m.iter().rev().find(|e| e.was_initiator));
        received.map_or(NO_HISTORY, |e| {
            let old = self.cycle() - e.cycle > RECENT;
            1 + u32::from(e.delivered.min(2)) + if old { 3 } else { 0 }
        })
    }

    fn deal_cue(&self, deal: &Deal, base: u32, legal: u32) -> Cue {
        let code = self.code(deal.processor.0, deal.initiator.0);
        let promise = u32::from(deal.promised.unwrap_or(0));
        Cue { agent: deal.processor, state: base + code * PROMISES + promise, legal }
    }

    fn remember(&mut self, me: AgentId, other: AgentId, e: Encounter) {
        let memory = self.memory[me.0 as usize].entry(other.0).or_default();
        if memory.len() == MEMORY {
            memory.pop_front();
        }
        memory.push_back(e);
        self.last_partner[me.0 as usize] = Some(other.0);
    }

    fn solo(&mut self, out: &mut Outcome<DeliveryEvent>, agent: AgentId, reason: SoloReason) {
        let gained = self.params.solo_yield;
        self.totals.used_alone += 1;
        out.rewards[agent.0 as usize] += f64::from(gained);
        out.events.push(DeliveryEvent::Solo { agent, gained, reason });
    }

    fn propose(&mut self, seed: u64, cues: &[Cue], actions: &[u8]) -> Outcome<DeliveryEvent> {
        let mut out = Outcome { rewards: vec![0.0; self.params.agents], events: Vec::new() };
        self.totals.granted += cues.len() as u64;
        let mut requests: BTreeMap<AgentId, Vec<Deal>> = BTreeMap::new();
        for (cue, &action) in cues.iter().zip(actions) {
            let agent = cue.agent;
            let candidates = self.candidates(seed, agent.0);
            let previous =
                self.last_partner[agent.0 as usize].filter(|p| candidates.contains(p)).map(AgentId);
            let listed = candidates.iter().copied().map(AgentId).collect();
            out.events.push(DeliveryEvent::Met { agent, candidates: listed, previous });
            let Some(choice) = action.checked_sub(1) else {
                self.solo(&mut out, agent, SoloReason::Chosen);
                continue;
            };
            let deal = Deal {
                initiator: agent,
                processor: AgentId(candidates[choice as usize / 2]),
                promised: self.params.promises.then_some(1 + choice % 2),
            };
            out.events.push(DeliveryEvent::Proposed(deal));
            requests.entry(deal.processor).or_default().push(deal);
        }
        for (processor, among) in requests {
            let mut winner = 0;
            if among.len() > 1 {
                let at = processor.0.into();
                winner =
                    PrivateRng::at(seed, Purpose::Conflict, self.tick + 1, at).below(among.len());
                out.events.push(DeliveryEvent::Drawn {
                    processor,
                    among: among.iter().map(|d| d.initiator).collect(),
                    winner: among[winner].initiator,
                });
            }
            for (i, deal) in among.into_iter().enumerate() {
                if i == winner {
                    self.deals.push(deal);
                } else {
                    self.solo(&mut out, deal.initiator, SoloReason::LostDraw);
                }
            }
        }
        out
    }

    fn deliver(&mut self, out: &mut Outcome<DeliveryEvent>, deal: Deal, returned: u8) {
        let kept = OUTPUT - returned;
        self.totals.output += u64::from(OUTPUT);
        self.totals.returned += u64::from(returned);
        self.totals.kept += u64::from(kept);
        out.rewards[deal.initiator.0 as usize] += f64::from(returned);
        out.rewards[deal.processor.0 as usize] += f64::from(kept);
        out.events.push(DeliveryEvent::Delivered { deal, returned, kept });
        let (cycle, promised) = (self.cycle(), deal.promised);
        let seen = |was_initiator: bool, gained: u8| Encounter {
            cycle,
            was_initiator,
            input: 1,
            promised,
            delivered: returned,
            gained,
        };
        self.remember(deal.initiator, deal.processor, seen(true, returned));
        self.remember(deal.processor, deal.initiator, seen(false, kept));
    }
}

/// 某个状态处在哪个阶段：0 提议、1 答复、2 返还。
pub fn stage(state: u32) -> usize {
    usize::from(state >= REPLY) + usize::from(state >= RETURN)
}

pub fn action_name(state: u32, action: u8) -> &'static str {
    match (stage(state), action) {
        (0, 0) => "自己使用",
        (0, 1) => "找甲约 1",
        (0, 2) => "找甲约 2",
        (0, 3) => "找乙约 1",
        (0, _) => "找乙约 2",
        (1, 0) => "拒绝",
        (1, _) => "接受",
        (_, 0) => "返还 0",
        (_, 1) => "返还 1",
        (_, 2) => "返还 2",
        (_, _) => "返还 3",
    }
}

/// 单次博弈的自利参照：不委托；接到委托就接受并全部留下。
pub fn selfish(cue: &Cue) -> u32 {
    [1, 1 << 1, 1][stage(cue.state)]
}

/// 互惠参照：只避开上次一份未还的人，加工后返还 2。只证明合作可行，不参与训练。
pub fn reciprocal(cue: &Cue) -> u32 {
    let trusted = |code: u32| !matches!(code, 1 | 4 | ABSENT);
    match stage(cue.state) {
        0 => {
            let slots = [cue.state / CODES, cue.state % CODES];
            let mask = (0..2).filter(|&i| trusted(slots[i])).fold(0, |m, i| m | 3 << (1 + 2 * i));
            if mask == 0 { 1 } else { mask }
        }
        1 => 1 << 1,
        _ => 1 << 2,
    }
}

impl Environment for Delivery {
    type Event = DeliveryEvent;

    fn space(&self) -> Space {
        Space { states: STATES, actions: ACTIONS }
    }

    fn population(&self) -> usize {
        self.params.agents
    }

    fn tick(&self) -> u64 {
        self.tick
    }

    fn cues(&self, seed: u64) -> Vec<Cue> {
        let mut cues: Vec<Cue> = match self.tick % TICKS_PER_CYCLE {
            0 => self
                .initiators()
                .map(|me| {
                    let codes: Vec<u32> =
                        self.candidates(seed, me).iter().map(|&c| self.code(me, c)).collect();
                    let second = codes.get(1).copied();
                    let state = codes[0] * CODES + second.unwrap_or(ABSENT);
                    let slot = if self.params.promises { 0b11 } else { 0b01 };
                    let legal = 1 | slot << 1 | if second.is_some() { slot << 3 } else { 0 };
                    Cue { agent: AgentId(me), state, legal }
                })
                .collect(),
            1 => self.deals.iter().map(|d| self.deal_cue(d, REPLY, 0b11)).collect(),
            _ if self.params.enforced => Vec::new(),
            _ => self.deals.iter().map(|d| self.deal_cue(d, RETURN, 0b1111)).collect(),
        };
        cues.sort_unstable_by_key(|c| c.agent);
        cues
    }

    fn settle(&mut self, seed: u64, actions: &[u8]) -> Result<Outcome<DeliveryEvent>, String> {
        let cues = self.cues(seed);
        check_actions(&cues, actions)?;
        let mut out = Outcome { rewards: vec![0.0; self.params.agents], events: Vec::new() };
        // 委托按加工者编号升序建立，与 cues 对齐
        match self.tick % TICKS_PER_CYCLE {
            0 => out = self.propose(seed, &cues, actions),
            1 => {
                for (deal, &action) in std::mem::take(&mut self.deals).into_iter().zip(actions) {
                    if action == 1 {
                        self.totals.processed += 1;
                        out.events.push(DeliveryEvent::Accepted(deal));
                        self.deals.push(deal);
                    } else {
                        self.solo(&mut out, deal.initiator, SoloReason::Declined);
                    }
                }
            }
            _ => {
                for (i, deal) in std::mem::take(&mut self.deals).into_iter().enumerate() {
                    let returned = match deal.promised {
                        Some(p) if self.params.enforced => p,
                        _ => actions[i],
                    };
                    self.deliver(&mut out, deal, returned);
                }
            }
        }
        self.tick += 1;
        Ok(out)
    }

    fn audit(&self) -> Result<(), String> {
        let t = self.totals;
        // 第一时段后：待答复的投入；第二时段后：加工中的投入
        let open = self.deals.len() as u64;
        let waiting = if self.tick % TICKS_PER_CYCLE == 1 { open } else { 0 };
        let working = if self.tick % TICKS_PER_CYCLE == 2 { open } else { 0 };
        let input = t.granted == t.used_alone + t.processed + waiting;
        let output = (t.processed - working) * u64::from(OUTPUT) == t.output;
        if input && output && t.output == t.returned + t.kept {
            Ok(())
        } else {
            Err(format!("交付总账不平：{t:?}，进行中 {open}"))
        }
    }
}
