//! 变时长独立 SARSA(λ) 的唯一推进函数。居民只在自己有决策时更新。

use super::{Record, Simulation, StudyConfig, world_error};
use crate::error::{Result, RuntimeError};
use crate::sim::{Mode, Seeds};
use emergence_core::tabular::{Cue, Environment, Experience, Pick, uniform_pick};
use emergence_core::{AgentId, Detail, PolicySnapshot, PrivateRng, Purpose, UpdateRecord};
use emergence_learning::TabularSarsa;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const FAINT_TRACE_INTERVAL: u64 = 64;

type Support = fn(&Cue) -> u32;

pub enum Actor {
    Learned(Box<TabularSarsa>),
    /// 合法动作中均匀抽样。
    Random,
    Rule(Support),
}

/// 已执行、等待下一次决策才能完成更新的经验。
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pending {
    cue: Cue,
    action: u8,
    reward: f64,
    elapsed: u32,
    /// 上次到本次决策的时段数，首次决策为 0。
    since_previous: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TickRecord<E> {
    pub tick: u64,
    pub epsilon: f64,
    pub picks: Vec<Pick>,
    /// 采样本时段动作之后完成的、属于各人上一次决策的更新。
    pub updates: Vec<UpdateRecord>,
    pub rewards: Vec<f64>,
    pub events: Vec<E>,
}

/// 时段边界上的完整状态，可原样续跑。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(bound = "W: Environment")]
pub struct Snapshot<W: Environment> {
    pub world: W,
    pub policy: PolicySnapshot,
    pub mode: Mode,
    pub seeds: Seeds,
    pending: Vec<Option<Pending>>,
}

pub struct Sim<W: Environment> {
    config: Arc<StudyConfig>,
    world: W,
    actor: Actor,
    mode: Mode,
    seeds: Seeds,
    pending: Vec<Option<Pending>>,
    decided: Option<(Vec<Pick>, Vec<UpdateRecord>)>,
    pub detail: Detail,
    /// 被替换者改用的参照规则，缺省为随机。
    pub substitute: Option<Support>,
}

impl<W: Environment> Sim<W> {
    pub fn learner(config: Arc<StudyConfig>, world: W, seeds: Seeds, mode: Mode) -> Result<Self> {
        let ids: Vec<AgentId> = (0..world.population() as u32).map(AgentId).collect();
        let policy =
            TabularSarsa::new(config.sarsa(), config.learning.backend, &ids, world.space())?;
        Ok(Self::with_actor(config, world, Actor::Learned(Box::new(policy)), seeds, mode))
    }

    pub fn with_actor(
        config: Arc<StudyConfig>,
        world: W,
        actor: Actor,
        seeds: Seeds,
        mode: Mode,
    ) -> Self {
        let pending = vec![None; world.population()];
        Self {
            config,
            world,
            actor,
            mode,
            seeds,
            pending,
            decided: None,
            detail: Detail::None,
            substitute: None,
        }
    }

    pub fn world(&self) -> &W {
        &self.world
    }

    /// 只能在时段边界、尚未采样下一动作时取得。
    pub fn snapshot(&self) -> Result<Snapshot<W>> {
        if self.decided.is_some() {
            return Err(RuntimeError::Unavailable("已采样下一动作，不在时段边界".into()));
        }
        let Actor::Learned(policy) = &self.actor else {
            return Err(RuntimeError::Unavailable("参照策略没有可保存的学习状态".into()));
        };
        Ok(Snapshot {
            world: self.world.clone(),
            policy: policy.snapshot()?,
            mode: self.mode.clone(),
            seeds: self.seeds,
            pending: self.pending.clone(),
        })
    }

    pub fn restore(config: Arc<StudyConfig>, s: Snapshot<W>) -> Result<Self> {
        if s.pending.len() != s.world.population() {
            return Err(RuntimeError::Archive("快照中的居民数不一致".into()));
        }
        let backend = config.learning.backend;
        let policy = TabularSarsa::restore(config.sarsa(), backend, s.world.space(), &s.policy)?;
        let actor = Actor::Learned(Box::new(policy));
        let mut sim = Self::with_actor(config, s.world, actor, s.seeds, s.mode);
        sim.pending = s.pending;
        Ok(sim)
    }

    /// 以同一组参数进入另一个世界，不带待完成的更新。
    pub fn transplant(
        policy: &PolicySnapshot,
        config: Arc<StudyConfig>,
        world: W,
        seeds: Seeds,
        mode: Mode,
    ) -> Result<Self> {
        let pending = vec![None; world.population()];
        Self::restore(config, Snapshot { world, policy: policy.clone(), mode, seeds, pending })
    }

    pub fn policy(&self) -> Result<PolicySnapshot> {
        match &self.actor {
            Actor::Learned(p) => Ok(p.snapshot()?),
            _ => Err(RuntimeError::Unavailable("参照策略没有学习状态".into())),
        }
    }

    fn epsilon(&self) -> f64 {
        self.mode.epsilon.unwrap_or_else(|| self.config.epsilon(self.world.tick() + 1))
    }

    /// 采样下一时段动作，再用更新前的估值完成各人上一次决策的更新。
    /// 训练在此截断时，最后的经验按延续估值入账。
    pub fn decide(&mut self) -> Result<()> {
        if self.decided.is_some() {
            return Ok(());
        }
        let tick = self.world.tick() + 1;
        let cues = self.world.cues(self.seeds.matching);
        let stream =
            |c: &Cue| PrivateRng::at(self.seeds.policy, Purpose::Policy, tick, c.agent.0.into());
        let mut rngs: Vec<PrivateRng> = cues.iter().map(stream).collect();
        let mut picks = match &self.actor {
            _ if cues.is_empty() => Vec::new(),
            Actor::Learned(p) => p.choose(&cues, self.epsilon(), &mut rngs)?,
            Actor::Random => {
                cues.iter().zip(&mut rngs).map(|(c, rng)| uniform_pick(*c, u32::MAX, rng)).collect()
            }
            Actor::Rule(rule) => {
                cues.iter().zip(&mut rngs).map(|(c, rng)| uniform_pick(*c, rule(c), rng)).collect()
            }
        };
        for pick in &mut picks {
            if self.mode.replaced.contains(&pick.cue.agent) {
                let support = self.substitute.map_or(u32::MAX, |r| r(&pick.cue));
                *pick = uniform_pick(pick.cue, support, &mut stream(&pick.cue));
            }
        }

        let mut updates = Vec::new();
        if self.mode.learning
            && let Actor::Learned(policy) = &mut self.actor
        {
            let gamma = self.config.gamma();
            let (mut rows, mut next) = (Vec::new(), Vec::new());
            for pick in &picks {
                // 被接管期间的经历不进入该居民的学习
                if self.mode.replaced.contains(&pick.cue.agent) {
                    continue;
                }
                let Some(p) = &self.pending[pick.cue.agent.0 as usize] else { continue };
                rows.push(Experience {
                    cue: p.cue,
                    action: p.action,
                    reward: p.reward as f32,
                    discount: gamma.powi(p.elapsed as i32) as f32,
                    trace_discount: gamma.powi(p.since_previous as i32) as f32,
                });
                next.push(Some(pick));
            }
            if !rows.is_empty() {
                updates = policy.learn(&rows, &next, self.detail)?;
            }
            // 只取决于时段编号，重演与续跑得到相同结果
            if tick.is_multiple_of(FAINT_TRACE_INTERVAL) {
                policy.drop_faint_traces();
            }
        }
        for pick in &picks {
            let i = pick.cue.agent.0 as usize;
            let since_previous = self.pending[i].as_ref().map_or(0, |p| p.elapsed);
            self.pending[i] = Some(Pending {
                cue: pick.cue,
                action: pick.action,
                reward: 0.0,
                elapsed: 0,
                since_previous,
            });
        }
        self.decided = Some((picks, updates));
        Ok(())
    }

    pub fn step(&mut self) -> Result<TickRecord<W::Event>> {
        self.decide()?;
        let (picks, updates) = self.decided.take().expect("decide 之后必有待执行动作");
        let epsilon = self.epsilon();
        let actions: Vec<u8> = picks.iter().map(|p| p.action).collect();
        let out = self.world.settle(self.seeds.matching, &actions).map_err(world_error)?;
        let gamma = self.config.gamma();
        for (pending, reward) in self.pending.iter_mut().zip(&out.rewards) {
            if let Some(p) = pending {
                p.reward += gamma.powi(p.elapsed as i32) * reward;
                p.elapsed += 1;
            }
        }
        Ok(TickRecord {
            tick: self.world.tick(),
            epsilon,
            picks,
            updates,
            rewards: out.rewards,
            events: out.events,
        })
    }
}

impl<E> Record for TickRecord<E>
where
    E: Clone + PartialEq + Serialize + serde::de::DeserializeOwned + Send,
{
    fn tick(&self) -> u64 {
        self.tick
    }

    fn rewards(&self) -> &[f64] {
        &self.rewards
    }

    fn ties(&self) -> (u32, u32) {
        let open = self.picks.iter().filter(|p| p.cue.legal.count_ones() > 1);
        open.fold((0, 0), |(drawn, all), p| (drawn + u32::from(p.probability < 1.0), all + 1))
    }
}

impl<W: Environment> Simulation for Sim<W> {
    type World = W;
    type Record = TickRecord<W::Event>;
    type Snapshot = Snapshot<W>;
    type Policy = PolicySnapshot;
    type Support = Support;

    fn learner(config: Arc<StudyConfig>, world: W, seeds: Seeds, mode: Mode) -> Result<Self> {
        Sim::learner(config, world, seeds, mode)
    }

    fn reference(
        config: Arc<StudyConfig>,
        world: W,
        support: Option<Support>,
        seeds: Seeds,
        mode: Mode,
    ) -> Self {
        Self::with_actor(config, world, support.map_or(Actor::Random, Actor::Rule), seeds, mode)
    }

    fn transplant(
        policy: &PolicySnapshot,
        config: Arc<StudyConfig>,
        world: W,
        seeds: Seeds,
        mode: Mode,
    ) -> Result<Self> {
        Sim::transplant(policy, config, world, seeds, mode)
    }

    fn freeze(self, epsilon: f64) -> Result<Self> {
        let mut s = self.snapshot()?;
        s.mode = Mode::frozen(epsilon);
        Sim::restore(self.config, s)
    }

    fn substitute(&mut self, support: Option<Support>) {
        self.substitute = support;
    }

    fn take_over(&mut self, agent: AgentId, support: Option<Support>) {
        self.mode.replaced.push(agent);
        self.substitute = support;
    }

    fn keep_updates(&mut self) {
        self.detail = Detail::Scalars;
    }

    fn world(&self) -> &W {
        &self.world
    }

    fn population(&self) -> usize {
        self.world.population()
    }

    fn audit(&self) -> Result<()> {
        self.world.audit().map_err(RuntimeError::Archive)
    }

    fn policy(&self) -> Result<PolicySnapshot> {
        Sim::policy(self)
    }

    fn snapshot(&self) -> Result<Snapshot<W>> {
        Sim::snapshot(self)
    }

    fn step(&mut self) -> Result<Self::Record> {
        Sim::step(self)
    }

    fn close(&mut self) -> Result<()> {
        self.decide()
    }

    fn footprint(&self) -> (u64, u64) {
        let (space, n) = (self.world.space(), self.world.population() as u64);
        // 估值加定长字段与事件；检查点含 Q、Z 两个 f32 张量
        (n * (space.actions as u64 * 4 + 90), n * (space.states * space.actions) as u64 * 8)
    }
}
