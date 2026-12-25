//! M5｜统一世界。空间、自由报价、联合生产与资源池在同一个世界内，各自单独开关。

mod joint;
mod menu;
mod rules;
mod settle;
mod shock;
mod view;

pub use menu::{
    CONSUME, DEPOSIT, DROP, DROP_COUNT, GATHER, INVITE, KIND_NAMES, LEAVE, MAKE, MOVE, POOL, QUOTE,
    REST, STAGE_KIND, STAGE_REPLY, WITHDRAW,
};
pub use rules::{autarky, barter};
pub use shock::{HUNGRY, Shock};
pub use view::{Near, PoolSeen, Seen, View};

use crate::{AgentId, PrivateRng, Purpose};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const GOODS: [&str; 5] = ["食物", "木材", "石材", "铁", "工具"];
pub const FOOD: usize = 0;
pub const WOOD: usize = 1;
pub const STONE: usize = 2;
pub const IRON: usize = 3;
pub const TOOL: usize = 4;
pub type Stock = [u32; 5];
pub type Pos = [u16; 2];

pub const FULL: u32 = 10_000;
pub const RESTORE: u32 = 2_500;
const START: u32 = 7_500;
pub const CAPACITY: u32 = 12;
/// 交谈、报价与联合投入的最大距离。
pub const REACH: u32 = 2;
/// 使用共同库存或在制品的最大距离。
pub const TOUCH: u32 = 1;
/// 共用工具离共同库存的最大距离。
pub const TOOL_RANGE: u32 = 4;
/// 一件工具可采集的次数。
pub const TOOL_USES: u32 = 20;
pub const POOL_CAPACITY: u32 = 40;
pub const POOL_MEMBERS: usize = 6;
/// 待领取产出与停工在制品的保留时段数。
pub const HOLD: u64 = 48;
const SITE_MAX: u32 = 6;
const CONTACTS: usize = 16;
const UTILITY_EPS: f64 = 0.1;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SocietyParams {
    pub agents: usize,
    pub size: u16,
    /// 每时段可走的格数，越小运输成本越高。
    pub speed: u32,
    /// 食物多在西半部、木材多在东半部；关闭后均匀分布。
    pub regional: bool,
    /// 每项需求每时段的下降量，万分之一。
    pub decay: u32,
    /// 资源点每隔多少时段恢复 1 单位。
    pub regrow: u64,
    pub trade: bool,
    /// 单次报价每种物品的数量上限，1～4。
    pub max_quantity: u8,
    /// 接受报价或邀请是否占用本时段。
    pub reply_costs_tick: bool,
    /// 他人能否向同一在制品投入。
    pub joint: bool,
    /// 两人以上投入时产出 4 件工具，否则 2 件。
    pub team_advantage: bool,
    pub pool: bool,
    /// 共同库存的存续时段数，0 为不限期。
    pub pool_term: u64,
    /// 共同投入的产出是否留在共同库存；否则立即分给成员。
    pub retain: bool,
    /// 成员能否使用共同库存中的工具。
    pub share_tools: bool,
}

impl SocietyParams {
    pub fn validate(&self) -> Result<(), String> {
        let ok = |ok: bool, m: &str| if ok { Ok(()) } else { Err(m.to_owned()) };
        ok((2..=1_000).contains(&self.agents), "agents 须在 2～1000")?;
        ok((8..=128).contains(&self.size), "size 须在 8～128")?;
        ok((1..=16).contains(&self.speed), "speed 须在 1～16")?;
        ok((1..=2_000).contains(&self.decay), "decay 须在 1～2000")?;
        ok(self.regrow > 0, "regrow 须大于 0")?;
        ok((1..=4).contains(&self.max_quantity), "max_quantity 须在 1～4")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Site {
    pub pos: Pos,
    pub good: u8,
    pub stock: u32,
}

/// 本人对某个对象的记忆，只来自自己参与的提议。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Contact {
    pub deals: u32,
    /// 最近一次提议是否成交。
    pub agreed: bool,
    pub tick: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Resident {
    pub pos: Pos,
    pub needs: [u32; 2],
    pub stock: Stock,
    /// 手中工具剩余次数。启用后不可再交易。
    pub wear: u32,
    pub pool: Option<u32>,
    pub contacts: BTreeMap<AgentId, Contact>,
}

impl Resident {
    pub fn free(&self) -> u32 {
        CAPACITY.saturating_sub(self.stock.iter().sum())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Terms {
    pub give: u8,
    pub give_count: u8,
    pub ask: u8,
    pub ask_count: u8,
}

/// 只在下一时段有效的提议。`terms` 为空表示邀请共建或加入共同库存。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Proposal {
    pub from: AgentId,
    pub to: AgentId,
    pub terms: Option<Terms>,
}

/// 产出与退回物的权利人。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Holder {
    Agent(AgentId),
    Pool(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Input {
    pub worker: AgentId,
    pub holder: Holder,
    pub good: u8,
}

/// 在制品：木 2、铁 2。每件投入对应一份产出请求权。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Project {
    pub pos: Pos,
    pub owner: AgentId,
    pub inputs: Vec<Input>,
    pub touched: u64,
}

impl Project {
    pub fn wants(&self, good: usize) -> bool {
        self.inputs.iter().filter(|i| usize::from(i.good) == good).count() < 2
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pool {
    pub pos: Pos,
    pub members: Vec<AgentId>,
    pub stock: Stock,
    pub wear: u32,
    pub founded: u64,
}

/// 归属已定、等待本人到场领取的物品，逾期灭失。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Parcel {
    pub pos: Pos,
    pub owner: AgentId,
    pub good: u8,
    pub expires: u64,
}

/// 提议的结局。只有 `Conflict` 属于系统冲突，其余都不是。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Reply {
    Accepted,
    Declined,
    /// 对方缺货、无空位或已有共同库存。提议人只知道未成交。
    Unable,
    /// 对方已走远，或收到的提议过多未看到。
    Missed,
    /// 双方都同意，但资源已被另一笔结算占用。
    Conflict,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum SocietyEvent {
    Answered {
        proposal: Proposal,
        reply: Reply,
        pos: Pos,
    },
    Proposed(Proposal),
    Gathered {
        agent: AgentId,
        good: u8,
        count: u32,
        tool: bool,
    },
    Consumed {
        agent: AgentId,
        good: u8,
    },
    HandMade {
        agent: AgentId,
    },
    Invested {
        agent: AgentId,
        good: u8,
        from_pool: Option<u32>,
        pos: Pos,
    },
    Completed {
        pos: Pos,
        inputs: Vec<Input>,
        output: u32,
    },
    /// 从共同库存取出（`count` 为负）或存入。
    Moved {
        agent: AgentId,
        pool: u32,
        good: u8,
        count: i32,
    },
    Joined {
        agent: AgentId,
        pool: u32,
    },
    Left {
        agent: AgentId,
        pool: u32,
    },
    Dissolved {
        pool: u32,
        age: u64,
    },
    Collected {
        agent: AgentId,
        good: u8,
    },
    /// 主动丢弃，物品灭失。
    Dropped {
        agent: AgentId,
        good: u8,
        count: u32,
    },
    /// 逾期灭失。
    Lost {
        owner: AgentId,
        good: u8,
    },
    /// 选择时可行，执行时资源已被他人或本人的成交占用。
    Failed {
        agent: AgentId,
        kind: u8,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Flow {
    pub made: u64,
    pub used: u64,
    pub lost: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Society {
    params: SocietyParams,
    residents: Vec<Resident>,
    sites: Vec<Site>,
    proposals: Vec<Proposal>,
    projects: Vec<Project>,
    pools: BTreeMap<u32, Pool>,
    parcels: Vec<Parcel>,
    flows: [Flow; 5],
    next_pool: u32,
    tick: u64,
}

pub fn distance(a: Pos, b: Pos) -> u32 {
    u32::from(a[0].abs_diff(b[0])) + u32::from(a[1].abs_diff(b[1]))
}

impl Society {
    /// 地图与出生点由 `seed` 决定，与之后的策略抽样互不影响。
    pub fn new(params: SocietyParams, seed: u64) -> Result<Self, String> {
        params.validate()?;
        let mut rng = PrivateRng::at(seed, Purpose::Map, 0, 0);
        let size = params.size;
        let mut tiles: Vec<Pos> = (0..size).flat_map(|x| (0..size).map(move |y| [x, y])).collect();
        rng.shuffle(&mut tiles);
        let area = tiles.len();
        // 食物、木材各占一成格子，石材、铁各占 4%
        let counts = [area / 10, area / 10, area / 25, area / 25];
        let mut sites = Vec::new();
        for (good, count) in counts.into_iter().enumerate() {
            for k in 0..count {
                // 每十个食物或木材点中有九个在本侧
                let side = (params.regional && good < 2 && k % 10 != 9).then_some(good);
                let fits = |p: &Pos| side.is_none_or(|s| usize::from(p[0] >= size / 2) == s);
                let at = tiles.iter().rposition(fits).ok_or("地图过小，放不下资源点")?;
                let pos = tiles.swap_remove(at);
                sites.push(Site { pos, good: good as u8, stock: SITE_MAX });
            }
        }
        let residents = (0..params.agents)
            .map(|_| Resident {
                pos: [0; 2].map(|_: u16| rng.below(size.into()) as u16),
                needs: [START; 2],
                stock: [0; 5],
                wear: 0,
                pool: None,
                contacts: BTreeMap::new(),
            })
            .collect();
        Ok(Self {
            params,
            residents,
            sites,
            proposals: Vec::new(),
            projects: Vec::new(),
            pools: BTreeMap::new(),
            parcels: Vec::new(),
            flows: Default::default(),
            next_pool: 0,
            tick: 0,
        })
    }

    pub fn params(&self) -> &SocietyParams {
        &self.params
    }

    pub fn residents(&self) -> &[Resident] {
        &self.residents
    }

    /// 仅供构造测试局面；直接增加库存后须同时调用 [`Self::endow`]。
    pub fn residents_mut(&mut self) -> &mut [Resident] {
        &mut self.residents
    }

    /// 给居民补充物品并计入总账。
    pub fn endow(&mut self, agent: usize, stock: Stock) {
        for (g, n) in stock.into_iter().enumerate() {
            self.residents[agent].stock[g] += n;
            self.flows[g].made += u64::from(n);
        }
    }

    pub fn sites(&self) -> &[Site] {
        &self.sites
    }

    pub fn pools(&self) -> &BTreeMap<u32, Pool> {
        &self.pools
    }

    pub fn projects(&self) -> &[Project] {
        &self.projects
    }

    pub fn parcels(&self) -> &[Parcel] {
        &self.parcels
    }

    pub fn utility(needs: [u32; 2]) -> f64 {
        let curve = |n: u32| {
            let n = f64::from(n) / f64::from(FULL);
            (1.0 + n / UTILITY_EPS).ln() / (1.0 + 1.0 / UTILITY_EPS).ln()
        };
        (curve(needs[0]) + curve(needs[1])) / 2.0
    }

    fn check_books(&self) -> Result<(), String> {
        for (g, flow) in self.flows.iter().enumerate() {
            let held = self.residents.iter().map(|r| r.stock[g]).sum::<u32>()
                + self.pools.values().map(|p| p.stock[g]).sum::<u32>()
                + self.parcels.iter().filter(|p| usize::from(p.good) == g).count() as u32
                + self
                    .projects
                    .iter()
                    .flat_map(|p| &p.inputs)
                    .filter(|i| usize::from(i.good) == g)
                    .count() as u32;
            if flow.made != flow.used + flow.lost + u64::from(held) {
                return Err(format!("{} 总账不平：{flow:?}，持有 {held}", GOODS[g]));
            }
        }
        if self.residents.iter().any(|r| r.stock.iter().sum::<u32>() > CAPACITY) {
            return Err("库存超过携带上限".into());
        }
        for (i, r) in self.residents.iter().enumerate() {
            let id = AgentId(i as u32);
            let listed: Vec<u32> = self
                .pools
                .iter()
                .filter(|(_, p)| p.members.contains(&id))
                .map(|(&k, _)| k)
                .collect();
            if listed != r.pool.into_iter().collect::<Vec<_>>() {
                return Err(format!("{id} 的共同库存成员关系不一致"));
            }
        }
        Ok(())
    }
}
