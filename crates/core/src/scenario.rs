use crate::{AgentId, ItemKind, KINDS};
use serde::{Deserialize, Serialize};
use thiserror::Error;

pub const SCENARIO_VERSION: &str = "e01/1";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ScenarioKind {
    /// 四组循环需求，初始没有双边直接互补。
    #[serde(rename = "E01_cycle")]
    Cycle,
    /// 两组直接互补，验证实现能否学会简单交换的正向对照。
    #[serde(rename = "E01_direct")]
    Direct,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ScenarioError {
    #[error("{kind:?} 需要 {expected} 组，配置为 {actual}")]
    Groups { kind: ScenarioKind, expected: usize, actual: usize },
    #[error("居民总数须为不小于 2 的偶数才能完全配对，当前为 {0}")]
    Population(usize),
    #[error("item_permutation 必须是 0～3 的一个排列，当前为 {0:?}")]
    Permutation([u8; KINDS]),
}

/// 居民的终身常量。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentSpec {
    pub id: AgentId,
    pub group: u8,
    pub supply: ItemKind,
    pub target: ItemKind,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Scenario {
    pub kind: ScenarioKind,
    pub agents: Vec<AgentSpec>,
}

impl Scenario {
    /// `permutation` 只重命名品类，用于对称性检查；规则不读取品类编号的大小。
    pub fn new(
        kind: ScenarioKind,
        groups: usize,
        agents_per_group: usize,
        permutation: [u8; KINDS],
    ) -> Result<Self, ScenarioError> {
        let expected = match kind {
            ScenarioKind::Cycle => 4,
            ScenarioKind::Direct => 2,
        };
        if groups != expected {
            return Err(ScenarioError::Groups { kind, expected, actual: groups });
        }
        let mut sorted = permutation;
        sorted.sort_unstable();
        if sorted != [0, 1, 2, 3] {
            return Err(ScenarioError::Permutation(permutation));
        }
        let n = groups.saturating_mul(agents_per_group);
        if n < 2 || !n.is_multiple_of(2) || n > u32::MAX as usize {
            return Err(ScenarioError::Population(n));
        }
        let agents = (0..n)
            .map(|i| {
                let group = i / agents_per_group;
                AgentSpec {
                    id: AgentId(i as u32),
                    group: group as u8,
                    supply: ItemKind(permutation[group]),
                    target: ItemKind(permutation[(group + 1) % groups]),
                }
            })
            .collect();
        Ok(Self { kind, agents })
    }
}
