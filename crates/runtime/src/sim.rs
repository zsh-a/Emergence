//! 唯一的推进函数。交互会话、CLI 批跑与重演都调用同一个 [`Simulation::step`]。

use crate::config::Config;
use crate::error::Result;
use emergence_core::fixture::ScriptedRound;
use emergence_core::{
    Action, AgentId, BatchPolicy, Choice, Detail, Event, Item, LocalDecision, LocalTransition,
    Pair, PolicySnapshot, PrivateRng, Purpose, UpdateRecord, World,
};
use emergence_learning::UniformRandom;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// 配对与策略采样使用不同种子，对照世界可以只共享前者。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Seeds {
    pub matching: u64,
    pub policy: u64,
}

impl Seeds {
    pub fn same(seed: u64) -> Self {
        Self { matching: seed, policy: seed }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Mode {
    /// 关闭时完全跳过学习调用。
    pub learning: bool,
    /// 覆盖训练探索率。
    pub epsilon: Option<f64>,
    /// 用随机策略替换、且不参与学习的居民。
    pub replaced: Vec<AgentId>,
}

impl Mode {
    pub fn training() -> Self {
        Self { learning: true, epsilon: None, replaced: Vec::new() }
    }

    pub fn frozen(epsilon: f64) -> Self {
        Self { learning: false, epsilon: Some(epsilon), replaced: Vec::new() }
    }
}

/// 已采样、尚未执行的一轮。上一轮的学习更新此时已经完成。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Prepared {
    round: u64,
    epsilon: f64,
    pairs: Vec<Pair>,
    choices: Vec<Choice>,
    updates: Vec<UpdateRecord>,
}

/// 一轮的完整记录。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RoundRecord {
    pub round: u64,
    pub epsilon: f64,
    pub pairs: Vec<Pair>,
    /// 按居民下标排列；决策编号 = (round − 1) × 人数 + 下标。
    pub choices: Vec<Choice>,
    /// 采样本轮动作之后完成的、属于上一轮决策的学习更新。
    pub updates: Vec<UpdateRecord>,
    pub events: Vec<Event>,
    pub held_after: Vec<Item>,
}

impl RoundRecord {
    pub fn partner(&self, index: usize) -> Option<usize> {
        self.pairs.iter().find_map(|&[a, b]| match index {
            i if i == a => Some(b),
            i if i == b => Some(a),
            _ => None,
        })
    }
}

/// 可继续学习的完整状态。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SimSnapshot {
    pub world: World,
    pub policy: PolicySnapshot,
    pub mode: Mode,
    pub seeds: Seeds,
    pub script: Vec<ScriptedRound>,
    /// 等待下一动作采样后才能完成的学习更新。
    pending: Option<Vec<LocalTransition>>,
    prepared: Option<Prepared>,
}

impl SimSnapshot {
    pub fn round(&self) -> u64 {
        self.world.completed_rounds()
    }

    pub fn has_pending_update(&self) -> bool {
        self.pending.is_some()
    }
}

pub struct Simulation {
    config: Arc<Config>,
    world: World,
    policy: Box<dyn BatchPolicy>,
    mode: Mode,
    seeds: Seeds,
    script: Vec<ScriptedRound>,
    pending: Option<Vec<LocalTransition>>,
    prepared: Option<Prepared>,
    detail: Detail,
}

impl Simulation {
    pub fn new(config: Arc<Config>, seeds: Seeds, mode: Mode) -> Result<Self> {
        let world = World::new(&config.scenario()?);
        let ids: Vec<AgentId> = world.agents().iter().map(|a| a.id).collect();
        let policy = emergence_learning::build(
            config.policy.kind,
            config.sarsa(),
            config.learning.backend,
            &ids,
        )?;
        Ok(Self {
            config,
            world,
            policy,
            mode,
            seeds,
            script: Vec::new(),
            pending: None,
            prepared: None,
            detail: Detail::None,
        })
    }

    /// 从第 1 轮起按脚本执行，脚本用尽后恢复正常配对与采样。仅供演示与验收。
    pub fn with_script(mut self, script: Vec<ScriptedRound>) -> Self {
        self.script = script;
        self
    }

    pub fn set_detail(&mut self, detail: Detail) {
        self.detail = detail;
    }

    pub fn world(&self) -> &World {
        &self.world
    }

    pub fn round(&self) -> u64 {
        self.world.completed_rounds()
    }

    pub fn snapshot(&self) -> Result<SimSnapshot> {
        Ok(SimSnapshot {
            world: self.world.clone(),
            policy: self.policy.snapshot()?,
            mode: self.mode.clone(),
            seeds: self.seeds,
            script: self.script.clone(),
            pending: self.pending.clone(),
            prepared: self.prepared.clone(),
        })
    }

    pub fn restore(config: Arc<Config>, s: &SimSnapshot) -> Result<Self> {
        let policy = emergence_learning::restore(
            config.policy.kind,
            config.sarsa(),
            config.learning.backend,
            &s.policy,
        )?;
        let agents = config.scenario()?.agents;
        if s.world.agents() != agents {
            return Err(crate::RuntimeError::Archive("快照中的居民与配置不符".into()));
        }
        Ok(Self {
            config,
            world: s.world.clone(),
            policy,
            mode: s.mode.clone(),
            seeds: s.seeds,
            script: s.script.clone(),
            pending: s.pending.clone(),
            prepared: s.prepared.clone(),
            detail: Detail::None,
        })
    }

    /// 从同一训练状态另起一个冻结世界：标准开局，独立的评估随机流。
    pub fn fresh_world(&self, seeds: Seeds, mode: Mode) -> Result<Self> {
        let mut s = self.snapshot()?;
        s.world = World::new(&self.config.scenario()?);
        (s.seeds, s.mode, s.pending, s.prepared) = (seeds, mode, None, None);
        Self::restore(self.config.clone(), &s)
    }

    /// 复制当前世界与策略，换用评估随机流继续运行。
    pub fn continued_world(&self, seeds: Seeds, mode: Mode) -> Result<Self> {
        let mut s = self.snapshot()?;
        (s.seeds, s.mode, s.pending, s.prepared) = (seeds, mode, None, None);
        Self::restore(self.config.clone(), &s)
    }

    /// 观测、采样下一轮动作，并完成上一轮的待处理更新。
    ///
    /// 可重复调用；提前调用不改变后续轨迹。训练在此截断时，
    /// 最后一次经验已按延续估值入账。
    pub fn prepare(&mut self) -> Result<()> {
        let round = self.round() + 1;
        if self.prepared.is_some() {
            return Ok(());
        }
        let scripted = self.script.get(round as usize - 1);
        let pairs = match scripted {
            Some(s) => s.pairs.clone(),
            None => self.world.random_pairs(self.seeds.matching, round),
        };
        let epsilon = self.mode.epsilon.unwrap_or_else(|| self.config.epsilon(round));
        let rows: Vec<LocalDecision> = self
            .world
            .observe(&pairs)?
            .into_iter()
            .map(|obs| LocalDecision { obs, epsilon })
            .collect();
        let stream =
            |id: AgentId| PrivateRng::at(self.seeds.policy, Purpose::Policy, round, id.0.into());
        let mut rngs: Vec<PrivateRng> = rows.iter().map(|r| stream(r.obs.agent)).collect();
        let mut choices = self.policy.choose(&rows, &mut rngs)?;
        for (choice, row) in choices.iter_mut().zip(&rows) {
            let id = row.obs.agent;
            if self.mode.replaced.contains(&id) {
                let random = UniformRandom::new(&[id]);
                *choice = random.choose(&[*row], &mut [stream(id)])?.remove(0);
            }
        }
        if let Some(s) = scripted {
            for (choice, &action) in choices.iter_mut().zip(&s.actions) {
                choice.action = action;
                choice.explored = false;
                choice.probabilities = Action::ALL.map(|a| f64::from(u8::from(a == action)));
            }
        }

        let mut updates = Vec::new();
        if let Some(rows) = &self.pending {
            let next: Vec<Option<Choice>> = rows
                .iter()
                .map(|t| choices.iter().find(|c| c.obs.agent == t.obs.agent).copied())
                .collect();
            updates = self.policy.learn(rows, &next, self.detail)?;
            self.pending = None;
        }
        self.prepared = Some(Prepared { round, epsilon, pairs, choices, updates });
        Ok(())
    }

    /// 完成一轮：采样 → 上一轮学习 → 结算 → 保存待更新的经验。
    pub fn step(&mut self) -> Result<RoundRecord> {
        self.prepare()?;
        let p = self.prepared.take().expect("prepare 之后必有待执行动作");
        let actions: Vec<Action> = p.choices.iter().map(|c| c.action).collect();
        let settled = self.world.settle(p.round, &p.pairs, &actions)?;
        if self.mode.learning {
            let gamma = self.config.policy.gamma_per_round as f32;
            let rows = p
                .choices
                .iter()
                .zip(&settled.consumed)
                .filter(|(c, _)| !self.mode.replaced.contains(&c.obs.agent))
                .map(|(c, &ate)| LocalTransition {
                    obs: c.obs,
                    action: c.action,
                    reward: if ate { 1.0 } else { 0.0 },
                    discount: gamma,
                    trace_discount: gamma,
                })
                .collect();
            self.pending = Some(rows);
        }
        Ok(RoundRecord {
            round: p.round,
            epsilon: p.epsilon,
            pairs: p.pairs,
            choices: p.choices,
            updates: p.updates,
            events: settled.events,
            held_after: self.world.held().to_vec(),
        })
    }
}
