//! 世界规则：局部观测、资源结算、领域事件与策略接口。
//!
//! 本包不知道学习算法、界面或磁盘格式。环境只判断“做得到什么”，
//! 从不评价“值不值得做”。

pub mod delivery;
pub mod division;
pub mod event;
pub mod fixture;
pub mod ids;
pub mod policy;
pub mod rng;
pub mod scenario;
pub mod society;
pub mod staged;
pub mod tabular;
pub mod village;
pub mod world;

pub use event::{Event, EventKind};
pub use ids::{AgentId, BatchId, DecisionId, EventId, Item, ItemKind};
pub use policy::{
    Action, BatchPolicy, Choice, Detail, EntryUpdate, LocalDecision, LocalTransition, PolicyError,
    PolicySnapshot, TensorSnapshot, UpdateRecord,
};
pub use rng::{PrivateRng, Purpose, RNG_ALGORITHM};
pub use scenario::{AgentSpec, Scenario, ScenarioError, ScenarioKind};
pub use world::{Ledger, LocalObservation, Pair, SettleError, Settlement, World};

/// 物品品类数。状态键固定按 4×4 编码，与启用的组数无关。
pub const KINDS: usize = 4;
/// 每名居民的观测状态数：4 × 自己持有品 + 对方展示品。
pub const STATES: usize = KINDS * KINDS;
/// 动作数：保留、同意。
pub const ACTIONS: usize = 2;
