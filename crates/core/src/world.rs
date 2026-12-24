use crate::{
    ACTIONS, Action, AgentId, AgentSpec, BatchId, DecisionId, Event, EventId, EventKind, Item,
    ItemKind, KINDS, PrivateRng, Purpose, Scenario,
};
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// 同轮相遇的两名居民（数组下标）。
pub type Pair = [usize; 2];

/// 居民自己可见的局部投影。对方身份与需求不在其中。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalObservation {
    pub agent: AgentId,
    pub supply: ItemKind,
    pub target: ItemKind,
    pub own: ItemKind,
    pub shown: ItemKind,
}

impl LocalObservation {
    pub fn state(&self) -> usize {
        KINDS * self.own.index() + self.shown.index()
    }

    /// 保留总是合法；同类物品之间不允许交换。
    pub fn legal(&self) -> [bool; ACTIONS] {
        [true, self.own != self.shown]
    }

    /// 面对一件自己不能消费的异类物品。
    pub fn is_relay_opportunity(&self) -> bool {
        self.own != self.shown && self.shown != self.target
    }
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum SettleError {
    #[error("提议属于第 {offered} 轮，当前为第 {current} 轮")]
    Expired { offered: u64, current: u64 },
    #[error("居民 {0} 未同意")]
    NotAuthorized(AgentId),
    #[error("居民 {agent} 并不持有 {batch}")]
    NotHeld { agent: AgentId, batch: BatchId },
    #[error("一次只能交付携带位中的 1 件，居民 {agent} 提议 {quantity} 件")]
    Quantity { agent: AgentId, quantity: u32 },
    #[error("同类物品不可交换")]
    SameKind,
    #[error("交换双方或配对无效")]
    InvalidPair,
    #[error("居民 {0} 的意图不合法")]
    IllegalIntent(AgentId),
    #[error("应结算第 {expected} 轮，收到第 {actual} 轮")]
    Round { expected: u64, actual: u64 },
}

/// 一方在交换中的承诺。
#[derive(Clone, Copy, Debug)]
pub struct Offer {
    pub agent: usize,
    pub batch: BatchId,
    pub quantity: u32,
    pub accepted: bool,
}

/// 每品类的总账。E01 没有生产投入与损耗，两项恒为零但仍参与核对。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ledger {
    pub initial: u64,
    pub generated: u64,
    pub produced: u64,
    pub invested: u64,
    pub consumed: u64,
    pub lost: u64,
    /// 成交通量：交出与收到分别累计，世界总账中应抵消。
    pub given: u64,
    pub received: u64,
}

impl Ledger {
    pub fn expected_stock(&self) -> i128 {
        i128::from(self.initial) + i128::from(self.generated) + i128::from(self.produced)
            - i128::from(self.invested)
            - i128::from(self.consumed)
            - i128::from(self.lost)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct World {
    agents: Vec<AgentSpec>,
    held: Vec<Item>,
    ledger: [Ledger; KINDS],
    completed_rounds: u64,
    next_batch: u64,
    next_event: u64,
}

/// 一轮结算的结果，数组按居民下标排列。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settlement {
    pub events: Vec<Event>,
    pub consumed: Vec<bool>,
}

impl World {
    pub fn new(scenario: &Scenario) -> Self {
        let mut world = Self {
            agents: scenario.agents.clone(),
            held: Vec::with_capacity(scenario.agents.len()),
            ledger: Default::default(),
            completed_rounds: 0,
            next_batch: 0,
            next_event: 0,
        };
        for i in 0..world.agents.len() {
            let item = world.mint(world.agents[i].supply);
            world.ledger[item.kind.index()].initial += 1;
            world.held.push(item);
        }
        world
    }

    pub fn agents(&self) -> &[AgentSpec] {
        &self.agents
    }

    pub fn held(&self) -> &[Item] {
        &self.held
    }

    pub fn completed_rounds(&self) -> u64 {
        self.completed_rounds
    }

    pub fn ledger(&self) -> &[Ledger; KINDS] {
        &self.ledger
    }

    fn mint(&mut self, kind: ItemKind) -> Item {
        let item = Item { batch: BatchId(self.next_batch), kind };
        self.next_batch += 1;
        item
    }

    /// 均匀打乱后按相邻两人配对。只依赖种子和轮次。
    pub fn random_pairs(&self, seed: u64, round: u64) -> Vec<Pair> {
        let mut order: Vec<usize> = (0..self.agents.len()).collect();
        PrivateRng::at(seed, Purpose::Matching, round, 0).shuffle(&mut order);
        order.as_chunks::<2>().0.iter().map(|p| [p[0], p[1]]).collect()
    }

    /// 从同一时刻的世界生成每人的局部投影，按居民下标返回。
    pub fn observe(&self, pairs: &[Pair]) -> Result<Vec<LocalObservation>, SettleError> {
        let partner = self.partners(pairs)?;
        Ok(self
            .agents
            .iter()
            .enumerate()
            .map(|(i, spec)| LocalObservation {
                agent: spec.id,
                supply: spec.supply,
                target: spec.target,
                own: self.held[i].kind,
                shown: self.held[partner[i]].kind,
            })
            .collect())
    }

    /// 校验配对恰好覆盖每人一次，返回每人的对象。
    fn partners(&self, pairs: &[Pair]) -> Result<Vec<usize>, SettleError> {
        let mut partner = vec![usize::MAX; self.agents.len()];
        for &[a, b] in pairs {
            let free = |i: usize| partner.get(i) == Some(&usize::MAX);
            if a == b || !free(a) || !free(b) {
                return Err(SettleError::InvalidPair);
            }
            partner[a] = b;
            partner[b] = a;
        }
        if partner.contains(&usize::MAX) {
            return Err(SettleError::InvalidPair);
        }
        Ok(partner)
    }

    /// 原子交换。全部检查通过后才写入，失败时世界不变。
    pub fn exchange(&mut self, round: u64, offers: [Offer; 2]) -> Result<[Item; 2], SettleError> {
        let current = self.completed_rounds + 1;
        if round != current {
            return Err(SettleError::Expired { offered: round, current });
        }
        let [a, b] = offers;
        if a.agent == b.agent || a.agent.max(b.agent) >= self.agents.len() {
            return Err(SettleError::InvalidPair);
        }
        for offer in &offers {
            let agent = self.agents[offer.agent].id;
            if !offer.accepted {
                return Err(SettleError::NotAuthorized(agent));
            }
            if offer.quantity != 1 {
                return Err(SettleError::Quantity { agent, quantity: offer.quantity });
            }
            if self.held[offer.agent].batch != offer.batch {
                return Err(SettleError::NotHeld { agent, batch: offer.batch });
            }
        }
        let given = [self.held[a.agent], self.held[b.agent]];
        if given[0].kind == given[1].kind {
            return Err(SettleError::SameKind);
        }
        self.held.swap(a.agent, b.agent);
        for item in given {
            let ledger = &mut self.ledger[item.kind.index()];
            ledger.given += 1;
            ledger.received += 1;
        }
        Ok(given)
    }

    /// 结算一整轮。输入在修改世界之前全部校验。
    pub fn settle(
        &mut self,
        round: u64,
        pairs: &[Pair],
        actions: &[Action],
    ) -> Result<Settlement, SettleError> {
        let n = self.agents.len();
        let expected = self.completed_rounds + 1;
        if round != expected {
            return Err(SettleError::Round { expected, actual: round });
        }
        let observations = self.observe(pairs)?;
        if actions.len() != n {
            return Err(SettleError::InvalidPair);
        }
        for (obs, action) in observations.iter().zip(actions) {
            if !obs.legal()[action.index()] {
                return Err(SettleError::IllegalIntent(obs.agent));
            }
        }

        let mut events = Vec::with_capacity(pairs.len() * 5);
        let mut consumed = vec![false; n];
        for &pair in pairs {
            self.settle_pair(round, pair, actions, &mut events, &mut consumed)?;
        }
        self.completed_rounds = round;
        Ok(Settlement { events, consumed })
    }

    fn settle_pair(
        &mut self,
        round: u64,
        [a, b]: Pair,
        actions: &[Action],
        events: &mut Vec<Event>,
        consumed: &mut [bool],
    ) -> Result<(), SettleError> {
        let agents = [self.agents[a].id, self.agents[b].id];
        let items = [self.held[a], self.held[b]];
        let met = self.emit(events, round, None, EventKind::Encounter { agents, items });
        for i in [a, b] {
            let kind = EventKind::Intent {
                agent: self.agents[i].id,
                decision: DecisionId(self.decision_id(round, i)),
                action: actions[i],
            };
            self.emit(events, round, Some(met), kind);
        }
        if items[0].kind == items[1].kind {
            self.emit(events, round, Some(met), EventKind::SameKind { agents });
            return Ok(());
        }
        let accepted = [a, b].map(|i| actions[i] == Action::Accept);
        if accepted != [true, true] {
            self.emit(events, round, Some(met), EventKind::Declined { agents, accepted });
            return Ok(());
        }
        let offers = [0, 1].map(|k| Offer {
            agent: [a, b][k],
            batch: items[k].batch,
            quantity: 1,
            accepted: accepted[k],
        });
        let given = self.exchange(round, offers)?;
        let traded = self.emit(events, round, Some(met), EventKind::Exchanged { agents, given });
        for i in [a, b] {
            let (spec, item) = (self.agents[i], self.held[i]);
            if item.kind != spec.target {
                continue;
            }
            self.ledger[item.kind.index()].consumed += 1;
            consumed[i] = true;
            let kind = EventKind::Consumed { agent: spec.id, item };
            let eaten = self.emit(events, round, Some(traded), kind);
            let fresh = self.mint(spec.supply);
            self.ledger[fresh.kind.index()].generated += 1;
            self.held[i] = fresh;
            let kind = EventKind::Replenished { agent: spec.id, item: fresh };
            self.emit(events, round, Some(eaten), kind);
        }
        Ok(())
    }

    /// 决策编号由轮次和居民下标唯一确定。轮次从 1 开始。
    pub fn decision_id(&self, round: u64, index: usize) -> u64 {
        (round - 1) * self.agents.len() as u64 + index as u64
    }

    fn emit(
        &mut self,
        events: &mut Vec<Event>,
        round: u64,
        cause: Option<EventId>,
        kind: EventKind,
    ) -> EventId {
        let id = EventId(self.next_event);
        self.next_event += 1;
        events.push(Event { id, round, cause, kind });
        id
    }

    /// 每品类：现存 = 期初 + 生成 + 生产 − 投入 − 消费 − 损耗，且批次不重复。
    pub fn audit(&self) -> Result<(), String> {
        for (k, ledger) in self.ledger.iter().enumerate() {
            let stock = self.held.iter().filter(|i| i.kind.index() == k).count() as i128;
            if stock != ledger.expected_stock() {
                return Err(format!("G{k} 现存 {stock}，总账应为 {}", ledger.expected_stock()));
            }
            if ledger.given != ledger.received {
                return Err(format!("G{k} 成交通量不抵消"));
            }
        }
        let mut batches: Vec<u64> = self.held.iter().map(|i| i.batch.0).collect();
        batches.sort_unstable();
        batches.dedup();
        if batches.len() != self.held.len() {
            return Err("同一批次出现在多个携带位".into());
        }
        Ok(())
    }
}
