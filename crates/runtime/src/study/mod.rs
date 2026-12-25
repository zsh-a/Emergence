//! E02、E03 等有限观测场景的运行时：同一推进函数服务批跑、单次记录与重演。

pub mod batch;
pub mod config;
mod delivery;
mod division;
pub mod report;
pub mod sim;
pub mod store;

pub use config::{StudyConfig, WorldParams};

use crate::error::{Result, RuntimeError};
use emergence_core::AgentId;
use emergence_core::tabular::{Cue, Environment};
use serde::{Deserialize, Serialize};
use sim::TickRecord;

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
pub trait Observer<W>: Send {
    fn observe(&mut self, world: &W, record: &TickRecord<<W as Environment>::Event>)
    where
        W: Environment;
    /// 第一项是该场景的主要指标。
    fn finish(self) -> Vec<Measure>;
}

/// 手写参照策略：由局部观测给出允许动作的掩码，掩码内均匀抽样。
#[derive(Clone, Copy)]
pub struct Rule {
    pub key: &'static str,
    pub label: &'static str,
    pub support: fn(&Cue) -> u32,
}

/// 可批量研究的场景。
pub trait Study: Environment {
    type Observer: Observer<Self>;
    const TITLE: &'static str;

    fn from_params(params: &WorldParams) -> Result<Self>;
    fn observer(&self) -> Self::Observer;
    fn rules() -> &'static [Rule];
    /// 单因素对照与需要报告的配对差值。
    fn plan(base: &StudyConfig) -> batch::Plan;
    fn action_name(state: u32, action: u8) -> &'static str;
    /// 报告中的场景说明，只写口径与可直接计算的事实。
    fn notes(base: &StudyConfig) -> Vec<String>;
    /// 从完整日志中挑出一段可核对的经过。
    fn story(records: &[TickRecord<Self::Event>], agent: Option<AgentId>) -> Vec<String>;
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
        }
    };
}
