use crate::{Action, AgentId, DecisionId, EventId, Item};
use serde::{Deserialize, Serialize};

/// 已结算的领域事件。`cause` 指向直接原因，沿它可以回到最初的相遇。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Event {
    pub id: EventId,
    pub round: u64,
    pub cause: Option<EventId>,
    pub kind: EventKind,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum EventKind {
    /// 两人相遇并各自展示手中物品。
    Encounter {
        agents: [AgentId; 2],
        items: [Item; 2],
    },
    /// 居民提交的意图。
    Intent {
        agent: AgentId,
        decision: DecisionId,
        action: Action,
    },
    /// 物品同类，只允许保留。
    SameKind {
        agents: [AgentId; 2],
    },
    /// 至少一方拒绝，没有任何转移。
    Declined {
        agents: [AgentId; 2],
        accepted: [bool; 2],
    },
    /// 原子交换：`given[i]` 由 `agents[i]` 交出，另一方收到。
    Exchanged {
        agents: [AgentId; 2],
        given: [Item; 2],
    },
    Consumed {
        agent: AgentId,
        item: Item,
    },
    Replenished {
        agent: AgentId,
        item: Item,
    },
}

impl EventKind {
    pub fn involves(&self, id: AgentId) -> bool {
        match self {
            Self::Encounter { agents, .. }
            | Self::SameKind { agents }
            | Self::Declined { agents, .. }
            | Self::Exchanged { agents, .. } => agents.contains(&id),
            Self::Intent { agent, .. }
            | Self::Consumed { agent, .. }
            | Self::Replenished { agent, .. } => *agent == id,
        }
    }
}
