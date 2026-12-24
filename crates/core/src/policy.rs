//! 策略接口。个体侧只见局部观测，学习侧按世界批量更新。

use crate::{ACTIONS, AgentId, LocalObservation, PrivateRng};
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Action {
    Keep = 0,
    Accept = 1,
}

impl Action {
    pub const ALL: [Action; ACTIONS] = [Action::Keep, Action::Accept];

    pub fn index(self) -> usize {
        self as usize
    }
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum PolicyError {
    #[error("输入切片长度不一致：{what} 应为 {expected}，实际为 {actual}")]
    Length { what: &'static str, expected: usize, actual: usize },
    #[error("居民 {0} 不在策略的行映射中")]
    UnknownAgent(AgentId),
    #[error("居民 {0} 在同一批次中出现多次")]
    DuplicateAgent(AgentId),
    #[error("居民 {0} 选择了当前不合法的动作")]
    IllegalAction(AgentId),
    #[error("学习后端不可用：{0}")]
    Backend(String),
    #[error("策略快照不兼容：{0}")]
    Snapshot(String),
}

/// 一名居民在决策时能看到的全部信息。
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct LocalDecision {
    pub obs: LocalObservation,
    pub epsilon: f64,
}

/// 已采样且将要执行的动作，连同采样前的依据。
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Choice {
    pub obs: LocalObservation,
    pub action: Action,
    /// 选择前的动作估值。无估值的基线为 `None`。
    pub q: Option<[f32; ACTIONS]>,
    /// 两个动作的完整采样概率。
    pub probabilities: [f64; ACTIONS],
    /// 是否进入探索分支。探索也可能恰好抽到最大值动作。
    pub explored: bool,
    /// 最大值并列的合法动作是否多于一个。
    pub tied: bool,
}

/// 一次已结算的个体经验。
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct LocalTransition {
    pub obs: LocalObservation,
    pub action: Action,
    pub reward: f32,
    /// 本次到下次决策的价值折扣。
    pub discount: f32,
    /// 上次到本次决策的时间折扣，用于资格迹衰减。
    pub trace_discount: f32,
}

/// 逐次更新记录的详细程度，不影响数值。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Detail {
    /// 不读回任何更新量。
    None,
    /// 每人只记录 TD 标量。
    Scalars,
    /// 另外记录每个资格迹非零的表项。
    Entries,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct EntryUpdate {
    pub state: u8,
    pub action: Action,
    pub before: f32,
    pub after: f32,
    /// 本次更新使用的资格迹（衰减并累积之后）。
    pub trace: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UpdateRecord {
    pub agent: AgentId,
    pub reward: f32,
    pub discount: f32,
    pub q: f32,
    pub q_next: f32,
    pub delta: f32,
    pub terminal: bool,
    /// `None` 表示未按表项级别记录，而不是没有更新。
    pub entries: Option<Vec<EntryUpdate>>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TensorSnapshot {
    pub shape: [usize; 3],
    pub q: Vec<f32>,
    pub z: Vec<f32>,
}

/// 不含任何设备指针的策略状态。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PolicySnapshot {
    pub format: u32,
    pub kind: String,
    pub framework: String,
    pub backend: String,
    pub device: String,
    /// 张量第 i 行对应的居民。
    pub rows: Vec<AgentId>,
    pub tensors: Option<TensorSnapshot>,
}

impl PolicySnapshot {
    /// 某位居民的 (Q, 资格迹)，各 16×2，按行优先排列。
    pub fn table(&self, agent: AgentId) -> Option<(&[f32], &[f32])> {
        let t = self.tensors.as_ref()?;
        let row = self.rows.iter().position(|&a| a == agent)?;
        let width = t.shape[1] * t.shape[2];
        let range = row * width..(row + 1) * width;
        Some((t.q.get(range.clone())?, t.z.get(range)?))
    }
}

pub trait BatchPolicy: Send {
    /// `rows` 与 `rngs` 逐行对齐；第 i 行只能使用第 i 条私有随机流。
    fn choose(
        &self,
        rows: &[LocalDecision],
        rngs: &mut [PrivateRng],
    ) -> Result<Vec<Choice>, PolicyError>;

    /// `next[i]` 是第 i 行已采样并将执行的下一动作；`None` 只表示真实终止。
    fn learn(
        &mut self,
        rows: &[LocalTransition],
        next: &[Option<Choice>],
        detail: Detail,
    ) -> Result<Vec<UpdateRecord>, PolicyError>;

    fn snapshot(&self) -> Result<PolicySnapshot, PolicyError>;
}

pub fn check_len(what: &'static str, expected: usize, actual: usize) -> Result<(), PolicyError> {
    if expected == actual { Ok(()) } else { Err(PolicyError::Length { what, expected, actual }) }
}

/// ε-greedy。只接收本人的动作估值、局部观测和私有随机流。
/// 并列最大值之间均匀抽样，不借助枚举顺序。
pub fn epsilon_greedy(row: &LocalDecision, q: [f32; ACTIONS], rng: &mut PrivateRng) -> Choice {
    let legal = row.obs.legal();
    let best = Action::ALL
        .into_iter()
        .filter(|a| legal[a.index()])
        .map(|a| q[a.index()])
        .fold(f32::NEG_INFINITY, f32::max);
    let greedy = Action::ALL.map(|a| legal[a.index()] && q[a.index()] == best);
    let explored = rng.unit() < row.epsilon;
    let action = pick(if explored { legal } else { greedy }, rng);
    let count = |mask: [bool; ACTIONS]| mask.iter().filter(|&&m| m).count() as f64;
    let share = |mask: [bool; ACTIONS], i: usize| {
        if mask[i] { 1.0 / count(mask) } else { 0.0 }
    };
    let probabilities = std::array::from_fn(|i| {
        row.epsilon * share(legal, i) + (1.0 - row.epsilon) * share(greedy, i)
    });
    Choice { obs: row.obs, action, q: Some(q), probabilities, explored, tied: count(greedy) > 1.0 }
}

/// 在掩码允许的动作中均匀抽样。
pub fn pick(mask: [bool; ACTIONS], rng: &mut PrivateRng) -> Action {
    let options: Vec<Action> = Action::ALL.into_iter().filter(|a| mask[a.index()]).collect();
    options[rng.below(options.len())]
}
