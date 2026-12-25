//! E02、E03 等有限观测场景的运行时：同一推进函数服务批跑、单次记录与重演。

pub mod batch;
pub mod config;
mod delivery;
mod division;
pub mod famine;
pub mod playtest;
pub mod report;
pub mod rescue;
pub mod seat;
pub mod shock;
pub mod sim;
mod society;
pub mod staged;
pub mod store;
mod village;

pub use config::{StudyConfig, WorldParams};

use crate::error::{Result, RuntimeError};
use crate::sim::{Mode, Seeds};
use emergence_core::AgentId;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::sync::Arc;

/// 一项带分母的指标。分母为零时没有值，不填零。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Measure {
    pub name: String,
    pub sum: f64,
    pub weight: f64,
}

impl Measure {
    pub fn new(name: impl Into<String>, sum: impl Into<f64>, weight: impl Into<f64>) -> Self {
        Self { name: name.into(), sum: sum.into(), weight: weight.into() }
    }

    pub fn value(&self) -> Option<f64> {
        (self.weight > 0.0).then(|| self.sum / self.weight)
    }
}

/// 离线观察器。只读已结算的记录，不向策略反馈任何结论。
pub trait Observer<W: Study>: Send {
    fn observe(&mut self, world: &W, record: &RecordOf<W>);
    /// 第一项是该场景的主要指标。
    fn finish(self) -> Vec<Measure>;
}

/// 手写参照策略：由局部观测给出允许动作的掩码，掩码内均匀抽样。
#[derive(Clone, Copy)]
pub struct Rule<S> {
    pub key: &'static str,
    pub label: &'static str,
    pub support: S,
}

/// 一个时段的完整记录。
pub trait Record: Clone + PartialEq + Serialize + DeserializeOwned + Send {
    fn tick(&self) -> u64;
    fn rewards(&self) -> &[f64];
    /// （估值并列、由抽签决定的选择数，有多个可行选项的选择数）。
    fn ties(&self) -> (u32, u32);
}

/// 推进一个世界的模拟器。批跑、归档与重演只通过它访问世界和策略。
pub trait Simulation: Sized + Send {
    type World;
    type Record: Record;
    /// 时段边界上的完整状态。
    type Snapshot: PartialEq + Serialize + DeserializeOwned;
    type Policy: Send + Sync;
    /// 参照规则：由局部观测给出允许选项的掩码。
    type Support: Copy + Send + Sync + 'static;

    fn learner(
        config: Arc<StudyConfig>,
        world: Self::World,
        seeds: Seeds,
        mode: Mode,
    ) -> Result<Self>;
    /// 不学习的参照策略；没有规则时在可行选项中均匀抽样。
    fn reference(
        config: Arc<StudyConfig>,
        world: Self::World,
        support: Option<Self::Support>,
        seeds: Seeds,
        mode: Mode,
    ) -> Self;
    /// 以同一组参数进入另一个世界，不带待完成的更新。
    fn transplant(
        policy: &Self::Policy,
        config: Arc<StudyConfig>,
        world: Self::World,
        seeds: Seeds,
        mode: Mode,
    ) -> Result<Self>;
    /// 冻结参数，从当前世界继续。
    fn freeze(self, epsilon: f64) -> Result<Self>;
    fn substitute(&mut self, support: Option<Self::Support>);
    /// 从此刻起由外部规则替一名居民作选择；他的学习随之暂停。
    fn take_over(&mut self, agent: AgentId, support: Option<Self::Support>);
    fn keep_updates(&mut self);
    fn world(&self) -> &Self::World;
    fn population(&self) -> usize;
    fn audit(&self) -> Result<()>;
    fn policy(&self) -> Result<Self::Policy>;
    fn snapshot(&self) -> Result<Self::Snapshot>;
    fn step(&mut self) -> Result<Self::Record>;
    /// 训练截断：采样下一动作，使最后的经验按延续估值入账。
    fn close(&mut self) -> Result<()>;
    /// 每时段记录与每个检查点的大致字节数，用于写盘前检查空间。
    fn footprint(&self) -> (u64, u64);
}

pub type RecordOf<W> = <<W as Study>::Sim as Simulation>::Record;
pub type SupportOf<W> = <<W as Study>::Sim as Simulation>::Support;

/// 可批量研究的场景。
pub trait Study: Clone + Send + Sync + 'static {
    type Sim: Simulation<World = Self>;
    type Observer: Observer<Self>;
    const TITLE: &'static str;

    /// `seed` 只决定场景的初始布局；没有随机布局的场景忽略它。
    fn from_params(params: &WorldParams, seed: u64) -> Result<Self>;
    fn observer(&self) -> Self::Observer;
    fn rules() -> &'static [Rule<SupportOf<Self>>];
    /// 单因素对照与需要报告的配对差值。
    fn plan(base: &StudyConfig) -> batch::Plan;
    /// 报告中的场景说明，只写口径与可直接计算的事实。
    fn notes(base: &StudyConfig) -> Vec<String>;
    /// 从完整日志中挑出一段可核对的经过。
    fn story(records: &[RecordOf<Self>], agent: Option<AgentId>) -> Vec<String>;
}

pub(crate) fn world_error(e: String) -> RuntimeError {
    RuntimeError::Config(e)
}

/// 按配置中的场景选择具体世界类型。
#[macro_export]
macro_rules! with_study {
    ($params:expr, $w:ident => $body:expr) => {
        match $params {
            $crate::study::WorldParams::Division(_) => {
                type $w = $crate::core::division::Division;
                $body
            }
            $crate::study::WorldParams::Delivery(_) => {
                type $w = $crate::core::delivery::Delivery;
                $body
            }
            $crate::study::WorldParams::Society(_) => {
                type $w = $crate::core::society::Society;
                $body
            }
            $crate::study::WorldParams::Village(_) => {
                type $w = $crate::core::village::Village;
                $body
            }
        }
    };
}
