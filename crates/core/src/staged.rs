//! 分级动作场景的决策接口：依次选择类型、对象、物品、数量，每级单独采样。
//! 每个选项由少量二值特征描述，估值是这些特征的权重之和。

use crate::AgentId;
use crate::tabular::Outcome;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::fmt::Debug;

/// 每个选项的特征数上限。
pub const WIDTH: usize = 7;

/// 激活的特征编号。编号 0 保留给空位，不对应任何权重。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Features(pub [u32; WIDTH]);

impl Features {
    pub fn of(ids: &[u32]) -> Self {
        let mut all = [0; WIDTH];
        all[..ids.len()].copy_from_slice(ids);
        Self(all)
    }

    pub fn active(&self) -> impl Iterator<Item = u32> + '_ {
        self.0.iter().copied().filter(|&f| f != 0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub choice: u8,
    pub features: Features,
}

/// 某一级全部可行的选项，至少一个，至多 32 个。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Menu {
    pub stage: u8,
    pub options: Vec<Candidate>,
}

/// 一级采样的完整记录，联合概率为各级条件概率之积。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Stage {
    pub stage: u8,
    /// 可行选项及其估值；无估值的基线 `q` 为空。
    pub options: Vec<u8>,
    pub q: Vec<f32>,
    pub choice: u8,
    pub probability: f64,
    pub explored: bool,
}

/// 一名居民一个时段的完整动作。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Plan {
    pub agent: AgentId,
    pub choices: Vec<u8>,
    /// 只含有两个以上可行选项的级。
    pub stages: Vec<Stage>,
}

impl Plan {
    pub fn probability(&self) -> f64 {
        self.stages.iter().map(|s| s.probability).product()
    }
}

/// 每名居民每时段都决策的离散时间世界。`views` 是纯函数。
pub trait StagedEnvironment:
    Clone + Debug + PartialEq + Serialize + DeserializeOwned + Send
{
    type Event: Clone + Debug + PartialEq + Serialize + DeserializeOwned + Send;
    /// 一名居民此刻的局部观测。
    type View: 'static;

    /// 特征编号的上界（不含）。
    fn features(&self) -> usize;
    fn population(&self) -> usize;
    fn tick(&self) -> u64;
    fn views(&self, seed: u64) -> Vec<Self::View>;
    /// 已选前缀之后的下一级；动作已完整时为 `None`。只依据本人观测。
    fn menu(&self, view: &Self::View, prefix: &[u8]) -> Option<Menu>;
    fn settle(&mut self, seed: u64, plans: &[Vec<u8>]) -> Result<Outcome<Self::Event>, String>;
    fn audit(&self) -> Result<(), String>;
}
