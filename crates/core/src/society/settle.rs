//! 单时段结算：先处理上一时段的提议，再按抽签顺序执行其余动作。

use super::*;
use crate::staged::{Menu, StagedEnvironment};
use crate::tabular::Outcome;

pub(super) type Events = Vec<SocietyEvent>;

pub(super) fn person(i: usize) -> AgentId {
    AgentId(i as u32)
}

impl Society {
    fn validate(&self, views: &[View], plans: &[Vec<u8>]) -> Result<(), String> {
        if views.len() != plans.len() {
            return Err(format!("应有 {} 个动作，收到 {}", views.len(), plans.len()));
        }
        for (v, plan) in views.iter().zip(plans) {
            for i in 0..=plan.len() {
                let fits = match (self.menu(v, &plan[..i]), plan.get(i)) {
                    (Some(m), Some(c)) => m.options.iter().any(|o| o.choice == *c),
                    (None, None) => true,
                    _ => false,
                };
                if !fits {
                    return Err(format!("居民 {} 的动作 {plan:?} 在第 {i} 级不合法", v.agent));
                }
            }
        }
        Ok(())
    }

    fn remember(&mut self, me: AgentId, other: AgentId, agreed: bool) {
        let tick = self.tick + 1;
        let contacts = &mut self.residents[me.0 as usize].contacts;
        if !contacts.contains_key(&other) && contacts.len() >= CONTACTS {
            let oldest = contacts.iter().min_by_key(|(id, c)| (c.tick, **id)).map(|(id, _)| *id);
            oldest.map(|id| contacts.remove(&id));
        }
        let c = contacts.entry(other).or_default();
        *c = Contact { deals: c.deals + u32::from(agreed), agreed, tick };
    }

    /// 双方都已同意时执行一笔提议；资源不足则整笔不执行。
    fn conclude(&mut self, p: &Proposal, events: &mut Events) -> bool {
        let [from, to] = [p.from, p.to].map(|a| a.0 as usize);
        if !self.can_accept(to, p) {
            return false;
        }
        match p.terms {
            Some(t) => {
                let (give, ask) = (usize::from(t.give), usize::from(t.ask));
                let (out, back) = (u32::from(t.give_count), u32::from(t.ask_count));
                let r = &self.residents[from];
                if r.stock[give] < out || r.free() + out < back {
                    return false;
                }
                self.residents[from].stock[give] -= out;
                self.residents[to].stock[give] += out;
                self.residents[to].stock[ask] -= back;
                self.residents[from].stock[ask] += back;
            }
            None => {
                let id = match self.residents[from].pool {
                    Some(id) if self.pools[&id].members.len() >= POOL_MEMBERS => return false,
                    Some(id) => id,
                    None => {
                        let id = self.next_pool;
                        self.next_pool += 1;
                        let pool = Pool {
                            pos: self.residents[from].pos,
                            members: vec![p.from],
                            stock: [0; 5],
                            wear: 0,
                            founded: self.tick + 1,
                        };
                        self.pools.insert(id, pool);
                        self.residents[from].pool = Some(id);
                        events.push(SocietyEvent::Joined { agent: p.from, pool: id });
                        id
                    }
                };
                self.residents[to].pool = Some(id);
                self.pools.get_mut(&id).expect("刚确认存在").members.push(p.to);
                events.push(SocietyEvent::Joined { agent: p.to, pool: id });
            }
        }
        true
    }

    fn answer(&mut self, views: &[View], plans: &[Vec<u8>], rng: &mut PrivateRng, e: &mut Events) {
        let proposals = std::mem::take(&mut self.proposals);
        let mut order: Vec<usize> = (0..proposals.len()).collect();
        rng.shuffle(&mut order);
        for index in order {
            let p = proposals[index];
            let (from, to) = (p.from.0 as usize, p.to.0 as usize);
            let seen = views[to].offers.iter().position(|o| o.index == index);
            let near = distance(views[from].pos(self), views[to].pos(self)) <= REACH;
            let reply = match seen {
                Some(k) if usize::from(plans[to][0]) == k + 1 => {
                    if self.conclude(&p, e) {
                        Reply::Accepted
                    } else {
                        Reply::Conflict
                    }
                }
                Some(_) => Reply::Declined,
                None if near && !self.could_accept(&views[to], &p) => Reply::Unable,
                None => Reply::Missed,
            };
            let agreed = reply == Reply::Accepted;
            self.remember(p.from, p.to, agreed);
            if agreed {
                self.remember(p.to, p.from, true);
            }
            let pos = self.residents[to].pos;
            e.push(SocietyEvent::Answered { proposal: p, reply, pos });
        }
    }

    /// 按时段开始时的观测判断，避免把本时段内的变化误记为缺货。
    fn could_accept(&self, v: &View, p: &Proposal) -> bool {
        match p.terms {
            Some(t) => {
                v.stock[usize::from(t.ask)] >= t.ask_count.into()
                    && v.free + u32::from(t.ask_count) >= t.give_count.into()
            }
            None => v.pool.is_none(),
        }
    }

    fn gather(&mut self, i: usize, served: &mut Vec<u32>) -> Option<SocietyEvent> {
        let r = &self.residents[i];
        let (pos, free, membership) = (r.pos, r.free(), r.pool);
        let site = self.sites.iter().position(|s| s.pos == pos && s.stock > 0)?;
        let good = self.sites[site].good;
        if free == 0 {
            return None;
        }
        let r = &mut self.residents[i];
        let mut tool = false;
        if r.wear > 0 || r.stock[TOOL] > 0 {
            if r.wear == 0 {
                r.stock[TOOL] -= 1;
                r.wear = TOOL_USES;
                self.flows[TOOL].used += 1;
            }
            r.wear -= 1;
            tool = true;
        } else if self.params.share_tools
            && let Some(id) = membership.filter(|id| !served.contains(id))
            && let Some(p) = self.pools.get_mut(&id)
            && distance(pos, p.pos) <= TOOL_RANGE
            && (p.wear > 0 || p.stock[TOOL] > 0)
        {
            if p.wear == 0 {
                p.stock[TOOL] -= 1;
                p.wear = TOOL_USES;
                self.flows[TOOL].used += 1;
            }
            p.wear -= 1;
            served.push(id);
            tool = true;
        }
        if usize::from(good) == IRON && !tool {
            return None;
        }
        let count = (1 + u32::from(tool)).min(self.sites[site].stock).min(self.residents[i].free());
        self.sites[site].stock -= count;
        self.residents[i].stock[usize::from(good)] += count;
        self.flows[usize::from(good)].made += u64::from(count);
        Some(SocietyEvent::Gathered { agent: person(i), good, count, tool })
    }

    fn walk(&mut self, i: usize, target: Pos) {
        let mut steps = self.params.speed;
        let pos = &mut self.residents[i].pos;
        while steps > 0 && *pos != target {
            // 先缩短较长的一边
            let axis = usize::from(pos[1].abs_diff(target[1]) > pos[0].abs_diff(target[0]));
            pos[axis] = if pos[axis] < target[axis] { pos[axis] + 1 } else { pos[axis] - 1 };
            steps -= 1;
        }
    }

    fn act(
        &mut self,
        i: usize,
        view: &View,
        action: &[u8],
        served: &mut Vec<u32>,
        rng: &mut PrivateRng,
        e: &mut Events,
    ) -> Option<()> {
        let agent = person(i);
        match action[0] {
            GATHER => e.push(self.gather(i, served)?),
            MOVE => {
                let (target, _) = view.places[usize::from(action[1])]?;
                self.walk(i, target);
            }
            CONSUME => {
                let good = usize::from(action[1]);
                let r = &mut self.residents[i];
                r.stock[good] = r.stock[good].checked_sub(1)?;
                r.needs[good] = (r.needs[good] + RESTORE).min(FULL);
                self.flows[good].used += 1;
                e.push(SocietyEvent::Consumed { agent, good: good as u8 });
            }
            QUOTE => {
                let to = view.near[usize::from(action[1])].id;
                let terms = Terms {
                    give: action[2],
                    give_count: action[3],
                    ask: action[4],
                    ask_count: action[5],
                };
                self.propose(Proposal { from: agent, to, terms: Some(terms) }, e);
            }
            MAKE => self.make(i, action[1], rng, e)?,
            POOL if action[1] < DEPOSIT => {
                let to = view.near[usize::from(action[1] - INVITE)].id;
                self.propose(Proposal { from: agent, to, terms: None }, e);
            }
            DROP => {
                let good = usize::from(action[1]);
                let r = &mut self.residents[i];
                let count = r.stock[good].min(DROP_COUNT);
                if count == 0 {
                    return None;
                }
                r.stock[good] -= count;
                self.flows[good].lost += u64::from(count);
                e.push(SocietyEvent::Dropped { agent, good: good as u8, count });
            }
            POOL => self.pool_action(i, &action[1..], rng, e)?,
            _ => {}
        }
        Some(())
    }

    fn propose(&mut self, p: Proposal, e: &mut Events) {
        self.proposals.push(p);
        e.push(SocietyEvent::Proposed(p));
    }

    fn expire(&mut self, rng: &mut PrivateRng, e: &mut Events) {
        let now = self.tick + 1;
        if self.params.pool_term > 0 {
            let due = |p: &Pool| now - p.founded >= self.params.pool_term;
            let ids: Vec<u32> =
                self.pools.iter().filter(|(_, p)| due(p)).map(|(&k, _)| k).collect();
            for id in ids {
                self.dissolve(id, rng, e);
            }
        }
        // 停工的在制品退回投入物
        let idle: Vec<Project> =
            self.projects.extract_if(.., |p| now - p.touched >= HOLD).collect();
        for p in idle {
            for i in p.inputs {
                self.credit(i.holder, usize::from(i.good), p.pos, rng);
            }
        }
        let mut kept = Vec::with_capacity(self.parcels.len());
        for p in std::mem::take(&mut self.parcels) {
            let r = &mut self.residents[p.owner.0 as usize];
            if distance(r.pos, p.pos) <= TOUCH && r.free() > 0 {
                r.stock[usize::from(p.good)] += 1;
                e.push(SocietyEvent::Collected { agent: p.owner, good: p.good });
            } else if p.expires <= now {
                self.flows[usize::from(p.good)].lost += 1;
                e.push(SocietyEvent::Lost { owner: p.owner, good: p.good });
            } else {
                kept.push(p);
            }
        }
        self.parcels = kept;
    }
}

impl View {
    /// 回应只涉及上一时段结束时的位置，本时段的移动尚未发生。
    fn pos(&self, world: &Society) -> Pos {
        world.residents[self.agent.0 as usize].pos
    }
}

impl StagedEnvironment for Society {
    type Event = SocietyEvent;
    type View = View;

    fn features(&self) -> usize {
        menu::FEATURES
    }

    fn population(&self) -> usize {
        self.residents.len()
    }

    fn tick(&self) -> u64 {
        self.tick
    }

    fn views(&self, seed: u64) -> Vec<View> {
        (0..self.residents.len()).map(|i| self.view(i, seed)).collect()
    }

    fn menu(&self, view: &View, prefix: &[u8]) -> Option<Menu> {
        self.next_menu(view, prefix)
    }

    fn settle(&mut self, seed: u64, plans: &[Vec<u8>]) -> Result<Outcome<SocietyEvent>, String> {
        let views = self.views(seed);
        self.validate(&views, plans)?;
        let mut rng = PrivateRng::at(seed, Purpose::Conflict, self.tick + 1, 0);
        let mut events = Vec::new();
        self.answer(&views, plans, &mut rng, &mut events);
        let mut order: Vec<usize> = (0..plans.len()).collect();
        rng.shuffle(&mut order);
        let mut served = Vec::new();
        for i in order {
            // 接受提议占用本时段时，动作只有回应一级
            let Some(action) = plans[i].get(1..).filter(|a| !a.is_empty()) else { continue };
            if self.act(i, &views[i], action, &mut served, &mut rng, &mut events).is_none() {
                events.push(SocietyEvent::Failed { agent: person(i), kind: action[0] });
            }
        }
        self.expire(&mut rng, &mut events);
        if (self.tick + 1).is_multiple_of(self.params.regrow) {
            for s in &mut self.sites {
                s.stock = (s.stock + 1).min(SITE_MAX);
            }
        }
        let decay = self.params.decay;
        let rewards = self
            .residents
            .iter_mut()
            .map(|r| {
                r.needs = r.needs.map(|n| n.saturating_sub(decay));
                Self::utility(r.needs)
            })
            .collect();
        self.tick += 1;
        Ok(Outcome { rewards, events })
    }

    fn audit(&self) -> Result<(), String> {
        self.check_books()
    }
}
