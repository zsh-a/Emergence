//! 局部观测。他人的数量、需求与库存归属都不可见。

use super::*;

const PARTNERS: usize = 4;
const OFFERS: usize = 3;

/// 近处的人：公开展示持有哪几种物品，不含数量。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Near {
    pub id: AgentId,
    pub shows: u32,
    /// 0 从未提议，1 上次成交，2 上次未成交。
    pub last: u32,
    /// 0 从未成交，1 成交 1～3 次，2 更多。
    pub familiar: u32,
}

/// 收到且本人有能力接受的提议。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Seen {
    pub index: usize,
    pub proposal: Proposal,
    pub from: Near,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PoolSeen {
    pub id: u32,
    pub near: bool,
    /// 只有在旁边时才看得到内容。
    pub stock: Stock,
    pub members: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct View {
    pub agent: AgentId,
    pub needs: [u32; 2],
    pub stock: Stock,
    pub free: u32,
    /// 0 无工具，1 有自己的工具，2 可用共同库存的工具。
    pub tool: u32,
    /// 所在格仍有存量的资源种类。
    pub site: Option<u8>,
    /// 食物、木材、石材、铁、最近的人、共同库存的位置与距离。
    pub places: [Option<(Pos, u32)>; 6],
    pub near: Vec<Near>,
    pub offers: Vec<Seen>,
    pub pool: Option<PoolSeen>,
    /// 近处可投入的在制品编号，以及其中是否有他人的投入。
    pub project: Option<(usize, bool)>,
    /// 近处在制品还缺木材、铁；没有在制品但可新开时两项都为真。
    pub wants: [bool; 2],
}

impl Society {
    fn look(&self, me: usize, id: usize) -> Near {
        let contact = self.residents[me].contacts.get(&AgentId(id as u32));
        let shows = |stock: &Stock| (0..5).filter(|&g| stock[g] > 0).fold(0, |m, g| m | 1 << g);
        Near {
            id: AgentId(id as u32),
            shows: shows(&self.residents[id].stock),
            last: contact.map_or(0, |c| if c.agreed { 1 } else { 2 }),
            familiar: contact.map_or(0, |c| c.deals.min(4).div_ceil(3)),
        }
    }

    /// 本人能否履行该提议，只用本人信息判断。
    pub(super) fn can_accept(&self, me: usize, p: &Proposal) -> bool {
        let r = &self.residents[me];
        match p.terms {
            Some(t) => {
                r.stock[usize::from(t.ask)] >= t.ask_count.into()
                    && r.free() + u32::from(t.ask_count) >= t.give_count.into()
            }
            None => r.pool.is_none(),
        }
    }

    pub(super) fn view(&self, me: usize, seed: u64) -> View {
        let r = &self.residents[me];
        let id = AgentId(me as u32);
        let mut places = [None; 6];
        // 等距时按居民错开起点，避免所有人偏向同一方向
        let spin = |i: usize, n: usize| (i + me * 7) % n;
        let mut best = [(u32::MAX, usize::MAX); 4];
        for (i, s) in self.sites.iter().enumerate().filter(|(_, s)| s.stock > 0) {
            let key = (distance(r.pos, s.pos), spin(i, self.sites.len()));
            let g = usize::from(s.good);
            if key < best[g] {
                best[g] = key;
                places[g] = Some((s.pos, key.0));
            }
        }
        let n = self.residents.len();
        let mut around: Vec<(u32, usize, usize)> = Vec::new();
        let mut nearest: Option<(u32, usize, usize)> = None;
        for (i, other) in self.residents.iter().enumerate().filter(|(i, _)| *i != me) {
            let key = (distance(r.pos, other.pos), spin(i, n), i);
            if key.0 <= REACH {
                around.push(key);
            }
            if key.0 > 0 && nearest.is_none_or(|best| key < best) {
                nearest = Some(key);
            }
        }
        around.sort_unstable();
        places[4] = nearest.map(|(d, _, i)| (self.residents[i].pos, d));
        let near = around.iter().take(PARTNERS).map(|&(_, _, i)| self.look(me, i)).collect();

        let pool = r.pool.map(|k| {
            let p = &self.pools[&k];
            let d = distance(r.pos, p.pos);
            places[5] = Some((p.pos, d));
            let near = d <= TOUCH;
            let stock = if near { p.stock } else { [0; 5] };
            PoolSeen { id: k, near, stock, members: p.members.len() }
        });
        let shared = self.params.share_tools
            && r.pool.is_some_and(|k| {
                let p = &self.pools[&k];
                distance(r.pos, p.pos) <= TOOL_RANGE && (p.wear > 0 || p.stock[TOOL] > 0)
            });
        let tool = if r.wear > 0 || r.stock[TOOL] > 0 { 1 } else { 2 * u32::from(shared) };

        let mut offers: Vec<Seen> = self
            .proposals
            .iter()
            .enumerate()
            .filter(|(_, p)| p.to == id && self.can_accept(me, p))
            .filter(|(_, p)| distance(r.pos, self.residents[p.from.0 as usize].pos) <= REACH)
            .map(|(index, p)| Seen { index, proposal: *p, from: self.look(me, p.from.0 as usize) })
            .collect();
        if offers.len() > OFFERS {
            let subject = 1 << 32 | me as u64;
            PrivateRng::at(seed, Purpose::Conflict, self.tick + 1, subject).shuffle(&mut offers);
            offers.truncate(OFFERS);
        }

        let project = self
            .projects
            .iter()
            .enumerate()
            .filter(|(_, p)| distance(p.pos, r.pos) <= TOUCH)
            .find(|(_, p)| self.params.joint || p.owner == id)
            .map(|(i, p)| (i, p.inputs.iter().any(|x| x.worker != id)));
        let vacant = self.projects.iter().all(|p| p.pos != r.pos);
        let wants =
            [WOOD, IRON].map(|g| project.map_or(vacant, |(i, _)| self.projects[i].wants(g)));
        View {
            agent: id,
            needs: r.needs,
            stock: r.stock,
            free: r.free(),
            tool,
            site: self.sites.iter().find(|s| s.pos == r.pos && s.stock > 0).map(|s| s.good),
            places,
            near,
            offers,
            pool,
            project,
            wants,
        }
    }
}
