//! 分级动作世界的推进函数。每级选择都是一次决策：级间不耗时、无奖励，
//! 奖励只在时段之间产生，由下一次选择完成更新。

use super::{Record, Simulation, StudyConfig, world_error};
use crate::error::{Result, RuntimeError};
use crate::sim::{Mode, Seeds};
use emergence_core::staged::{Menu, Plan, Stage, StagedEnvironment};
use emergence_core::tabular::{Cue, greedy_pick, uniform_pick};
use emergence_core::{AgentId, PrivateRng, Purpose};
use emergence_learning::{LinearSarsa, LinearSnapshot, Micro};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::sync::Arc;

/// 参数依次为局部观测、已选前缀、本级选项。
type Support<W> = fn(&<W as StagedEnvironment>::View, &[u8], &Menu) -> u32;

type Errors = Vec<(AgentId, f32)>;

enum Actor<W: StagedEnvironment> {
    Learned(Box<LinearSarsa>),
    /// 缺省在可行选项中均匀抽样。
    Reference(Option<Support<W>>),
}

/// 上一次有选择余地的决策之后累积的折扣奖励与时段数。
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Due {
    reward: f64,
    elapsed: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StagedRecord<E> {
    pub tick: u64,
    pub epsilon: f64,
    pub plans: Vec<Plan>,
    /// 按发生顺序排列的 TD 误差，仅在保留更新明细时非空。
    pub errors: Errors,
    pub rewards: Vec<f64>,
    pub events: Vec<E>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(bound = "W: StagedEnvironment")]
pub struct StagedSnapshot<W: StagedEnvironment> {
    pub world: W,
    pub policy: LinearSnapshot,
    pub mode: Mode,
    pub seeds: Seeds,
    due: Vec<Due>,
}

pub struct StagedSim<W: StagedEnvironment> {
    config: Arc<StudyConfig>,
    world: W,
    actor: Actor<W>,
    mode: Mode,
    seeds: Seeds,
    due: Vec<Due>,
    decided: Option<(Vec<Plan>, Errors)>,
    keep: bool,
    substitute: Option<Support<W>>,
    /// 真人为下一时段定好的完整选择。
    command: Option<(AgentId, Vec<u8>)>,
}

impl<W: StagedEnvironment> StagedSim<W> {
    fn with_actor(
        config: Arc<StudyConfig>,
        world: W,
        actor: Actor<W>,
        seeds: Seeds,
        mode: Mode,
    ) -> Self {
        let due = vec![Due::default(); world.population()];
        Self {
            config,
            world,
            actor,
            mode,
            seeds,
            due,
            decided: None,
            keep: false,
            substitute: None,
            command: None,
        }
    }

    /// 某人此刻的局部观测，与他决策时所见相同。
    pub fn view(&self, agent: AgentId) -> W::View {
        self.world.views(self.seeds.matching).swap_remove(agent.0 as usize)
    }

    /// 在时段之间从外部改动世界；居民的学习进度不受影响。
    pub fn alter<T>(&mut self, change: impl FnOnce(&mut W) -> T) -> Result<T> {
        if self.decided.is_some() {
            return Err(RuntimeError::Unavailable("已采样下一动作，不在时段边界".into()));
        }
        Ok(change(&mut self.world))
    }

    /// 为被接管的人指定下一时段的完整选择；不合法时拒绝且不改变任何状态。
    pub fn command(&mut self, agent: AgentId, choices: Vec<u8>) -> Result<()> {
        let refuse = |m: &str| Err(RuntimeError::Unavailable(m.into()));
        if !self.mode.replaced.contains(&agent) || self.decided.is_some() {
            return refuse("只能在时段之间指挥被接管的居民");
        }
        let view = self.view(agent);
        for i in 0..=choices.len() {
            let fits = match (self.world.menu(&view, &choices[..i]), choices.get(i)) {
                (Some(m), Some(c)) => m.options.iter().any(|o| o.choice == *c),
                (None, None) => true,
                _ => false,
            };
            if !fits {
                return refuse("选择不完整或不合法");
            }
        }
        self.command = Some((agent, choices));
        Ok(())
    }

    pub fn restore(config: Arc<StudyConfig>, s: StagedSnapshot<W>) -> Result<Self> {
        let n = s.world.population();
        if (s.due.len(), s.policy.agents, s.policy.features) != (n, n, s.world.features()) {
            return Err(RuntimeError::Archive("快照中的居民数或特征数不一致".into()));
        }
        let policy = LinearSarsa::restore(config.sarsa(), config.learning.backend, &s.policy)?;
        let actor = Actor::Learned(Box::new(policy));
        let mut sim = Self::with_actor(config, s.world, actor, s.seeds, s.mode);
        sim.due = s.due;
        Ok(sim)
    }

    fn epsilon(&self) -> f64 {
        self.mode.epsilon.unwrap_or_else(|| self.config.epsilon(self.world.tick() + 1))
    }

    /// 逐级采样所有人的下一动作。学习时，每级选定后立即更新上一次选择。
    fn decide(&mut self) -> Result<()> {
        if self.decided.is_some() {
            return Ok(());
        }
        let tick = self.world.tick() + 1;
        let (epsilon, gamma) = (self.epsilon(), self.config.gamma());
        let views = self.world.views(self.seeds.matching);
        let n = views.len();
        let mut rngs: Vec<PrivateRng> = (0..n as u64)
            .map(|i| PrivateRng::at(self.seeds.policy, Purpose::Policy, tick, i))
            .collect();
        let mut plans: Vec<Plan> = (0..n as u32)
            .map(|i| Plan { agent: AgentId(i), choices: Vec::new(), stages: Vec::new() })
            .collect();
        if let Some((agent, choices)) = self.command.take() {
            self.due[agent.0 as usize] = Due::default();
            plans[agent.0 as usize].choices = choices;
        }
        let mut errors = Vec::new();
        let mut open: Vec<usize> = (0..n).collect();
        loop {
            let mut menus: Vec<(usize, Menu)> = Vec::with_capacity(open.len());
            for &i in &open {
                // 只有一个可行选项时没有选择，不计入学习
                while let Some(menu) = self.world.menu(&views[i], &plans[i].choices) {
                    match menu.options[..] {
                        [only] => plans[i].choices.push(only.choice),
                        _ => {
                            menus.push((i, menu));
                            break;
                        }
                    }
                }
            }
            if menus.is_empty() {
                break;
            }
            let values = match &self.actor {
                Actor::Learned(p) => {
                    let rows: Vec<_> = menus.iter().map(|(i, m)| (AgentId(*i as u32), m)).collect();
                    p.values(&rows)?
                }
                Actor::Reference(_) => vec![Vec::new(); menus.len()],
            };
            let mut steps = Vec::with_capacity(menus.len());
            for ((i, menu), q) in menus.iter().zip(values) {
                let agent = AgentId(*i as u32);
                let legal = u32::MAX >> (32 - menu.options.len());
                let cue = Cue { agent, state: 0, legal };
                let rng = &mut rngs[*i];
                let replaced = self.mode.replaced.contains(&agent);
                let rule = match &self.actor {
                    _ if replaced => Some(self.substitute),
                    Actor::Learned(_) => None,
                    Actor::Reference(rule) => Some(*rule),
                };
                let pick = match rule {
                    None => greedy_pick(cue, &q, epsilon, rng),
                    Some(rule) => {
                        let support =
                            rule.map_or(u32::MAX, |r| r(&views[*i], &plans[*i].choices, menu));
                        uniform_pick(cue, support, rng)
                    }
                };
                let chosen = menu.options[usize::from(pick.action)];
                plans[*i].choices.push(chosen.choice);
                plans[*i].stages.push(Stage {
                    stage: menu.stage,
                    options: menu.options.iter().map(|o| o.choice).collect(),
                    q: pick.q,
                    choice: chosen.choice,
                    probability: pick.probability,
                    explored: pick.explored,
                });
                if replaced {
                    // 被接管期间的经历不进入该居民的学习
                    self.due[*i] = Due::default();
                    continue;
                }
                let due = std::mem::take(&mut self.due[*i]);
                let discount = gamma.powi(due.elapsed as i32) as f32;
                let lambda = if due.elapsed > 0 { self.config.policy.lambda as f32 } else { 1.0 };
                steps.push(Micro {
                    agent,
                    features: chosen.features,
                    reward: due.reward as f32,
                    discount,
                    decay: discount * lambda,
                });
            }
            if self.mode.learning
                && let Actor::Learned(policy) = &mut self.actor
            {
                let deltas = policy.learn(&steps)?;
                if self.keep {
                    errors
                        .extend(steps.iter().zip(deltas).filter_map(|(s, d)| Some((s.agent, d?))));
                }
            }
            open = menus.into_iter().map(|(i, _)| i).collect();
        }
        self.decided = Some((plans, errors));
        Ok(())
    }
}

impl<E> Record for StagedRecord<E>
where
    E: Clone + PartialEq + Serialize + DeserializeOwned + Send,
{
    fn tick(&self) -> u64 {
        self.tick
    }

    fn rewards(&self) -> &[f64] {
        &self.rewards
    }

    fn ties(&self) -> (u32, u32) {
        let all = self.plans.iter().flat_map(|p| &p.stages);
        all.fold((0, 0), |(drawn, n), s| (drawn + u32::from(s.probability < 1.0), n + 1))
    }
}

impl<W: StagedEnvironment> Simulation for StagedSim<W> {
    type World = W;
    type Record = StagedRecord<W::Event>;
    type Snapshot = StagedSnapshot<W>;
    type Policy = LinearSnapshot;
    type Support = Support<W>;

    fn learner(config: Arc<StudyConfig>, world: W, seeds: Seeds, mode: Mode) -> Result<Self> {
        let backend = config.learning.backend;
        let policy =
            LinearSarsa::new(config.sarsa(), backend, world.population(), world.features())?;
        Ok(Self::with_actor(config, world, Actor::Learned(Box::new(policy)), seeds, mode))
    }

    fn reference(
        config: Arc<StudyConfig>,
        world: W,
        support: Option<Support<W>>,
        seeds: Seeds,
        mode: Mode,
    ) -> Self {
        Self::with_actor(config, world, Actor::Reference(support), seeds, mode)
    }

    fn transplant(
        policy: &LinearSnapshot,
        config: Arc<StudyConfig>,
        world: W,
        seeds: Seeds,
        mode: Mode,
    ) -> Result<Self> {
        let due = vec![Due::default(); world.population()];
        let mut policy = policy.clone();
        if mode.learning {
            policy.forget_traces();
        }
        Self::restore(config, StagedSnapshot { world, policy, mode, seeds, due })
    }

    fn freeze(self, epsilon: f64) -> Result<Self> {
        let mut s = self.snapshot()?;
        s.mode = Mode::frozen(epsilon);
        Self::restore(self.config, s)
    }

    fn substitute(&mut self, support: Option<Support<W>>) {
        self.substitute = support;
    }

    fn take_over(&mut self, agent: AgentId, support: Option<Support<W>>) {
        self.mode.replaced.push(agent);
        self.substitute = support;
    }

    fn keep_updates(&mut self) {
        self.keep = true;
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

    fn policy(&self) -> Result<LinearSnapshot> {
        match &self.actor {
            Actor::Learned(p) => Ok(p.snapshot()?),
            _ => Err(RuntimeError::Unavailable("参照策略没有学习状态".into())),
        }
    }

    fn snapshot(&self) -> Result<StagedSnapshot<W>> {
        if self.decided.is_some() {
            return Err(RuntimeError::Unavailable("已采样下一动作，不在时段边界".into()));
        }
        Ok(StagedSnapshot {
            world: self.world.clone(),
            policy: self.policy()?,
            mode: self.mode.clone(),
            seeds: self.seeds,
            due: self.due.clone(),
        })
    }

    fn step(&mut self) -> Result<Self::Record> {
        self.decide()?;
        let (plans, errors) = self.decided.take().expect("decide 之后必有待执行动作");
        let epsilon = self.epsilon();
        let choices: Vec<Vec<u8>> = plans.iter().map(|p| p.choices.clone()).collect();
        let out = self.world.settle(self.seeds.matching, &choices).map_err(world_error)?;
        let gamma = self.config.gamma();
        for (due, reward) in self.due.iter_mut().zip(&out.rewards) {
            due.reward += gamma.powi(due.elapsed as i32) * reward;
            due.elapsed += 1;
        }
        Ok(StagedRecord {
            tick: self.world.tick(),
            epsilon,
            plans,
            errors,
            rewards: out.rewards,
            events: out.events,
        })
    }

    fn close(&mut self) -> Result<()> {
        self.decide()
    }

    fn footprint(&self) -> (u64, u64) {
        let n = self.world.population() as u64;
        // 每时段约三级选择，每级至多十余个估值
        (n * 260, n * (self.world.features() as u64 * 4 + 4_000))
    }
}
