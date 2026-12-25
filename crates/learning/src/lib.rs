//! 用 Burn 张量执行的批量独立 SARSA(λ)，以及随机、短视基线。
//!
//! 张量与设备对象只在本包内可见，业务层通过 [`build`] 与 [`restore`] 取得策略。

mod backend;
mod baseline;
mod linear;
mod sarsa;
mod table;
mod tabular;

pub use backend::{BURN_VERSION, BackendKind};
pub use baseline::{Myopic, UniformRandom};
pub use linear::{LinearSarsa, LinearSnapshot, Micro};
pub use sarsa::{BurnSarsa, SarsaConfig};
pub use tabular::TabularSarsa;

use emergence_core::{AgentId, BatchPolicy, PolicyError, PolicySnapshot};
use serde::{Deserialize, Serialize};

pub const SNAPSHOT_FORMAT: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PolicyKind {
    #[serde(rename = "independent_sarsa_lambda")]
    Sarsa,
    /// 在合法动作中均匀采样。
    #[serde(rename = "random")]
    Random,
    /// 仅在当轮就能消费时同意。只作对照，不用于训练目标。
    #[serde(rename = "myopic")]
    Myopic,
}

pub fn build(
    kind: PolicyKind,
    config: SarsaConfig,
    backend: BackendKind,
    agents: &[AgentId],
) -> Result<Box<dyn BatchPolicy>, PolicyError> {
    Ok(match kind {
        PolicyKind::Sarsa => Box::new(BurnSarsa::new(config, backend, agents)?),
        PolicyKind::Random => Box::new(UniformRandom::new(agents)),
        PolicyKind::Myopic => Box::new(Myopic::new(agents)),
    })
}

/// 从快照恢复。先校验格式、形状与行映射，再创建张量。
/// 后端与快照不同会被拒绝；跨后端对照须由调用方改写快照并另行标记。
pub fn restore(
    kind: PolicyKind,
    config: SarsaConfig,
    backend: BackendKind,
    snapshot: &PolicySnapshot,
) -> Result<Box<dyn BatchPolicy>, PolicyError> {
    if snapshot.format != SNAPSHOT_FORMAT {
        return Err(PolicyError::Snapshot(format!("格式版本 {}", snapshot.format)));
    }
    let policy: Box<dyn BatchPolicy> = match kind {
        PolicyKind::Sarsa => Box::new(BurnSarsa::from_snapshot(config, backend, snapshot)?),
        PolicyKind::Random => Box::new(UniformRandom::new(&snapshot.rows)),
        PolicyKind::Myopic => Box::new(Myopic::new(&snapshot.rows)),
    };
    let actual = policy.snapshot()?.kind;
    if actual != snapshot.kind {
        return Err(PolicyError::Snapshot(format!("策略类型 {}，期望 {actual}", snapshot.kind)));
    }
    Ok(policy)
}
