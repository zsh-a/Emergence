//! 真人座位：每轮等一个完整的选择，再推进一轮。只交出本人的局部观测与本人经历的事件。

use super::playtest::{Goal, Table};
use super::staged::StagedSim;
use super::{Simulation, StudyConfig};
use crate::error::{Result, RuntimeError};
use emergence_core::AgentId;
use emergence_core::staged::{Menu, StagedEnvironment};
use emergence_core::village::{View, Village, VillageEvent};
use std::sync::Arc;

pub struct Seat {
    table: Table<Village>,
    sim: StagedSim<Village>,
    start: Village,
    me: AgentId,
}

impl Seat {
    /// 训练一个村子，再以新来者身份入座。
    pub fn open(config: &StudyConfig, seed: u64) -> Result<Self> {
        config.validate()?;
        let table = Table::<Village>::prepare(&Arc::new(config.clone()), seed)?;
        let (me, start) = table.game(seed);
        let mut sim = table.sim(start.clone(), 0)?;
        sim.take_over(me, None);
        Ok(Self { table, sim, start, me })
    }

    pub fn me(&self) -> AgentId {
        self.me
    }

    pub fn meal(&self) -> u32 {
        self.start.params().meal
    }

    pub fn view(&self) -> View {
        self.sim.view(self.me)
    }

    pub fn menu(&self, view: &View, prefix: &[u8]) -> Option<Menu> {
        self.sim.world().menu(view, prefix)
    }

    /// 执行一轮，返回与本人有关的事件。不合法的选择被拒绝，世界不变。
    pub fn play(&mut self, choices: Vec<u8>) -> Result<Vec<VillageEvent>> {
        self.sim.command(self.me, choices)?;
        let mut events = self.sim.step()?.events;
        let me = self.me;
        events.retain(|e| match e {
            VillageEvent::Proposed(p) | VillageEvent::Answered { proposal: p, .. } => {
                p.from == me || p.to == me
            }
            VillageEvent::Produced { agent, .. }
            | VillageEvent::Ate { agent }
            | VillageEvent::Replaced { agent }
            | VillageEvent::Failed { agent } => *agent == me,
        });
        // 别人刚发出的提议要到下一轮才上门
        events.retain(|e| !matches!(e, VillageEvent::Proposed(p) if p.to == me));
        Ok(events)
    }

    /// 各模拟玩家从同一座位、同一开局玩同样轮数的进餐次数。
    pub fn rivals(&self, goal: Goal) -> Result<Vec<(&'static str, u32)>> {
        if goal.rounds == 0 {
            return Err(RuntimeError::Config("轮数须大于 0".into()));
        }
        self.table.rivals(&self.start, self.me, goal.rounds)
    }
}
