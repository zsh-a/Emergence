//! 联合生产与共同库存：投入、完工分配、存取、退出与解散。

use super::settle::{Events, person};
use super::*;

impl Society {
    pub(super) fn near_pool(&self, i: usize) -> Option<u32> {
        let r = &self.residents[i];
        r.pool.filter(|id| distance(r.pos, self.pools[id].pos) <= TOUCH)
    }

    pub(super) fn make(
        &mut self,
        i: usize,
        op: u8,
        rng: &mut PrivateRng,
        e: &mut Events,
    ) -> Option<()> {
        let me = person(i);
        if op == 0 {
            let r = &mut self.residents[i];
            if r.stock[WOOD] < 1 || r.stock[STONE] < 2 {
                return None;
            }
            r.stock[WOOD] -= 1;
            r.stock[STONE] -= 2;
            r.stock[TOOL] += 1;
            self.flows[WOOD].used += 1;
            self.flows[STONE].used += 2;
            self.flows[TOOL].made += 1;
            e.push(SocietyEvent::HandMade { agent: me });
            return Some(());
        }
        let good = if op % 2 == 1 { WOOD } else { IRON };
        let shared = if op > 2 { Some(self.near_pool(i)?) } else { None };
        let pos = self.residents[i].pos;
        let open =
            |p: &Project| distance(p.pos, pos) <= TOUCH && (self.params.joint || p.owner == me);
        let at = match self.projects.iter().position(open) {
            Some(k) if self.projects[k].wants(good) => Some(k),
            Some(_) => return None,
            None if self.projects.iter().any(|p| p.pos == pos) => return None,
            None => None,
        };
        let source = match shared {
            Some(id) => &mut self.pools.get_mut(&id)?.stock,
            None => &mut self.residents[i].stock,
        };
        source[good] = source[good].checked_sub(1)?;
        let holder = shared.map_or(Holder::Agent(me), Holder::Pool);
        let input = Input { worker: me, holder, good: good as u8 };
        let touched = self.tick + 1;
        let k = at.unwrap_or_else(|| {
            self.projects.push(Project { pos, owner: me, inputs: Vec::new(), touched });
            self.projects.len() - 1
        });
        self.projects[k].inputs.push(input);
        self.projects[k].touched = touched;
        let pos = self.projects[k].pos;
        e.push(SocietyEvent::Invested { agent: me, good: good as u8, from_pool: shared, pos });
        if self.projects[k].inputs.len() == 4 {
            let project = self.projects.remove(k);
            self.complete(project, rng, e);
        }
        Some(())
    }

    /// 每件投入一份请求权；产出少于投入时抽签。
    fn complete(&mut self, project: Project, rng: &mut PrivateRng, e: &mut Events) {
        let first = project.inputs[0].worker;
        let team = project.inputs.iter().any(|i| i.worker != first);
        let output = if team && self.params.team_advantage { 4 } else { 2 };
        let mut claims: Vec<Holder> = project.inputs.iter().map(|i| i.holder).collect();
        rng.shuffle(&mut claims);
        for holder in claims.into_iter().take(output) {
            self.credit(holder, TOOL, project.pos, rng);
        }
        self.flows[WOOD].used += 2;
        self.flows[IRON].used += 2;
        self.flows[TOOL].made += output as u64;
        let (pos, inputs) = (project.pos, project.inputs);
        e.push(SocietyEvent::Completed { pos, inputs, output: output as u32 });
    }

    /// 把一件物品交给权利人。共同库存解散时已改写它的请求权，此处必然存在。
    pub(super) fn credit(&mut self, holder: Holder, good: usize, pos: Pos, rng: &mut PrivateRng) {
        let owner = match holder {
            Holder::Agent(a) => a,
            Holder::Pool(id) => {
                let pool = self.pools.get_mut(&id).expect("解散时已改写请求权");
                if self.params.retain || good != TOOL {
                    pool.stock[good] += 1;
                    return;
                }
                pool.members[rng.below(pool.members.len())]
            }
        };
        let expires = self.tick + 1 + HOLD;
        self.parcels.push(Parcel { pos, owner, good: good as u8, expires });
    }

    pub(super) fn pool_action(
        &mut self,
        i: usize,
        op: &[u8],
        rng: &mut PrivateRng,
        e: &mut Events,
    ) -> Option<()> {
        let me = person(i);
        let id = self.residents[i].pool?;
        if op[0] == LEAVE {
            self.leave(i, id, rng, e);
            return Some(());
        }
        self.near_pool(i)?;
        let count = u32::from(op[1]);
        let r = &mut self.residents[i];
        let p = self.pools.get_mut(&id)?;
        let (good, signed) = if op[0] < WITHDRAW {
            let g = usize::from(op[0] - DEPOSIT);
            if r.stock[g] < count || p.stock.iter().sum::<u32>() + count > POOL_CAPACITY {
                return None;
            }
            r.stock[g] -= count;
            p.stock[g] += count;
            (g, count as i32)
        } else {
            let g = usize::from(op[0] - WITHDRAW);
            if p.stock[g] < count || r.free() < count {
                return None;
            }
            p.stock[g] -= count;
            r.stock[g] += count;
            (g, -(count as i32))
        };
        e.push(SocietyEvent::Moved { agent: me, pool: id, good: good as u8, count: signed });
        Some(())
    }

    /// 退出者不带走共同库存；只剩一人时解散。
    fn leave(&mut self, i: usize, id: u32, rng: &mut PrivateRng, e: &mut Events) {
        let me = person(i);
        self.residents[i].pool = None;
        let pool = self.pools.get_mut(&id).expect("成员关系已校验");
        pool.members.retain(|m| *m != me);
        e.push(SocietyEvent::Left { agent: me, pool: id });
        if self.pools[&id].members.len() < 2 {
            self.dissolve(id, rng, e);
        }
    }

    /// 存货逐件轮流分给剩余成员；在制品中的共同投入改由抽中的成员持有。
    pub(super) fn dissolve(&mut self, id: u32, rng: &mut PrivateRng, e: &mut Events) {
        let mut pool = self.pools.remove(&id).expect("解散前存在");
        rng.shuffle(&mut pool.members);
        for m in &pool.members {
            self.residents[m.0 as usize].pool = None;
        }
        let mut turn = pool.members.iter().cycle().copied();
        let mut next = || turn.next().expect("至少一名成员");
        for project in &mut self.projects {
            for input in project.inputs.iter_mut().filter(|x| x.holder == Holder::Pool(id)) {
                input.holder = Holder::Agent(next());
            }
        }
        let expires = self.tick + 1 + HOLD;
        for (good, n) in pool.stock.into_iter().enumerate() {
            for _ in 0..n {
                self.parcels.push(Parcel {
                    pos: pool.pos,
                    owner: next(),
                    good: good as u8,
                    expires,
                });
            }
        }
        e.push(SocietyEvent::Dissolved { pool: id, age: self.tick + 1 - pool.founded });
    }
}
