//! 从一次消费回溯本人的取得链，或追踪单件物品的转手。

use crate::error::Result;
use crate::sim::RoundRecord;
use emergence_core::{AgentId, BatchId, Event, EventKind, Item};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// 链上的一次交换：在 `round` 交出 `gave`，换到 `got`。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Link {
    pub round: u64,
    pub event: emergence_core::EventId,
    pub partner: AgentId,
    pub gave: Item,
    pub got: Item,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Chain {
    pub agent: AgentId,
    pub consumed_round: u64,
    /// 按时间先后排列，最后一项换到的就是被消费的物品。
    pub links: Vec<Link>,
    /// 已回溯到补货或开局发放。为假表示更早的记录不可用。
    pub complete: bool,
}

impl Chain {
    /// 本次消费之前的中转次数。
    pub fn relays(&self) -> usize {
        self.links.len().saturating_sub(1)
    }
}

/// 居民在该轮通过交换得到的物品。
pub fn acquisition(record: &RoundRecord, agent: AgentId) -> Option<Link> {
    record.events.iter().find_map(|e| match &e.kind {
        EventKind::Exchanged { agents, given } => {
            let me = agents.iter().position(|&a| a == agent)?;
            Some(Link {
                round: record.round,
                event: e.id,
                partner: agents[1 - me],
                gave: given[me],
                got: given[1 - me],
            })
        }
        _ => None,
    })
}

pub fn consumed(record: &RoundRecord, agent: AgentId) -> Option<Item> {
    record.events.iter().find_map(|e| match e.kind {
        EventKind::Consumed { agent: a, item } if a == agent => Some(item),
        _ => None,
    })
}

/// 该轮未消费时返回 `None`。`get` 返回 `None` 表示那一轮的记录不可用。
pub fn trace_consumption(
    agent: AgentId,
    round: u64,
    mut get: impl FnMut(u64) -> Result<Option<Arc<RoundRecord>>>,
) -> Result<Option<Chain>> {
    let Some(record) = get(round)? else { return Ok(None) };
    let Some(mut wanted) = consumed(&record, agent) else { return Ok(None) };
    let mut chain = Chain { agent, consumed_round: round, links: Vec::new(), complete: false };
    let mut at = round;
    while at > 0 {
        let Some(record) = get(at)? else { return Ok(Some(chain)) };
        // 物品来自补货：此前的历史属于上一次消费
        let supplied = |e: &Event| matches!(e.kind, EventKind::Replenished { agent: a, item } if a == agent && item == wanted);
        if record.events.iter().any(supplied) {
            chain.complete = true;
            break;
        }
        if let Some(link) = acquisition(&record, agent).filter(|l| l.got == wanted) {
            wanted = link.gave;
            chain.links.insert(0, link);
        }
        at -= 1;
    }
    // 走到第 0 轮：手中就是开局发放的物品
    chain.complete |= at == 0;
    Ok(Some(chain))
}

/// 单件物品从出现到被消费的全部事件。
pub fn journey(batch: BatchId, records: impl IntoIterator<Item = Arc<RoundRecord>>) -> Vec<Event> {
    let mut out = Vec::new();
    for record in records {
        for event in &record.events {
            let (relevant, last) = match &event.kind {
                EventKind::Exchanged { given, .. } => {
                    (given.iter().any(|i| i.batch == batch), false)
                }
                EventKind::Consumed { item, .. } => (item.batch == batch, true),
                EventKind::Replenished { item, .. } => (item.batch == batch, false),
                _ => (false, false),
            };
            if relevant {
                out.push(event.clone());
                if last {
                    return out;
                }
            }
        }
    }
    out
}
