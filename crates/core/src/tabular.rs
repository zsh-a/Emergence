//! 有限观测场景共用的决策接口。E02、E03 的世界实现 [`Environment`]，
//! 策略只收到本人的状态编号与合法动作掩码。

use crate::{AgentId, PrivateRng};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::fmt::Debug;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Space {
    pub states: usize,
    pub actions: usize,
}

/// 一名居民此刻的局部观测，已编码为状态编号。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cue {
    pub agent: AgentId,
    pub state: u32,
    /// 第 a 位为 1 表示动作 a 合法。
    pub legal: u32,
}

impl Cue {
    pub fn allows(&self, action: usize) -> bool {
        action < 32 && self.legal >> action & 1 == 1
    }
}

/// 已采样且将要执行的动作。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pick {
    pub cue: Cue,
    pub action: u8,
    /// 选择前全部动作的估值；无估值的基线为空。
    pub q: Vec<f32>,
    /// 实际执行动作的采样概率。
    pub probability: f64,
    pub explored: bool,
}

/// 两次决策之间的个体经验，决策间隔可以不等长。
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Experience {
    pub cue: Cue,
    pub action: u8,
    /// 间隔内按时折扣后的累计回报。
    pub reward: f32,
    /// 本次到下次决策的价值折扣。
    pub discount: f32,
    /// 上次到本次决策的时间折扣，用于资格迹衰减。
    pub trace_discount: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Outcome<E> {
    /// 按居民下标排列的本时段生活效用。
    pub rewards: Vec<f64>,
    pub events: Vec<E>,
}

/// 离散时间世界。`cues` 是纯函数，提前调用不改变后续轨迹。
pub trait Environment: Clone + Debug + PartialEq + Serialize + DeserializeOwned + Send {
    type Event: Clone + Debug + PartialEq + Serialize + DeserializeOwned + Send;

    fn space(&self) -> Space;
    fn population(&self) -> usize;
    /// 已完成的时段数。
    fn tick(&self) -> u64;
    /// 下一时段需要决策的居民，按编号升序。
    fn cues(&self, seed: u64) -> Vec<Cue>;
    /// 执行下一时段。`actions` 与 `cues` 逐行对齐。
    fn settle(&mut self, seed: u64, actions: &[u8]) -> Result<Outcome<Self::Event>, String>;
    fn audit(&self) -> Result<(), String>;
}

/// 拒绝数量不符或不合法的动作，使结算不会部分执行。
pub fn check_actions(cues: &[Cue], actions: &[u8]) -> Result<(), String> {
    if cues.len() != actions.len() {
        return Err(format!("应有 {} 个动作，收到 {}", cues.len(), actions.len()));
    }
    match cues.iter().zip(actions).find(|(c, a)| !c.allows(**a as usize)) {
        Some((c, a)) => Err(format!("居民 {} 的动作 {a} 不合法", c.agent)),
        None => Ok(()),
    }
}

/// ε-greedy，并列最大值之间均匀抽样。
pub fn greedy_pick(cue: Cue, q: &[f32], epsilon: f64, rng: &mut PrivateRng) -> Pick {
    let legal = |a: &usize| cue.allows(*a);
    let best = (0..q.len()).filter(legal).map(|a| q[a]).fold(f32::NEG_INFINITY, f32::max);
    let top = (0..q.len()).filter(|a| legal(a) && q[*a] == best).fold(0, |m, a| m | 1 << a);
    let explored = rng.unit() < epsilon;
    let action = draw(if explored { cue.legal } else { top }, rng);
    let share = |mask: u32| f64::from(mask >> action & 1) / f64::from(mask.count_ones());
    let probability = epsilon * share(cue.legal) + (1.0 - epsilon) * share(top);
    Pick { cue, action, q: q.to_vec(), probability, explored }
}

/// 在 `support` 允许的动作中均匀抽样，不使用估值。
pub fn uniform_pick(cue: Cue, support: u32, rng: &mut PrivateRng) -> Pick {
    let support = if support & cue.legal == 0 { cue.legal } else { support & cue.legal };
    let action = draw(support, rng);
    let probability = 1.0 / f64::from(support.count_ones());
    Pick { cue, action, q: Vec::new(), probability, explored: false }
}

fn draw(mask: u32, rng: &mut PrivateRng) -> u8 {
    let k = rng.below(mask.count_ones() as usize);
    (0..32).filter(|a| mask >> a & 1 == 1).nth(k).expect("k 小于置位数") as u8
}
