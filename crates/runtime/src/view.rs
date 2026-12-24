//! 发布给界面的不可变视图。

use crate::metrics::{Ratio, Tally};
use crate::sim::RoundRecord;
use crate::storage::Branch;
use emergence_core::{AgentSpec, Item};
use std::sync::Arc;

/// 学习曲线每个点覆盖的轮数。
pub const CURVE_WINDOW: u64 = 50;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Training,
    Evaluation,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CurvePoint {
    /// 窗口最后一轮。窗口起点固定对齐到 `CURVE_WINDOW` 的倍数。
    pub end_round: u64,
    pub consumption: Ratio,
    pub relay_acceptance: Ratio,
    pub exchanges: u64,
}

impl CurvePoint {
    fn add(&mut self, t: &Tally) {
        self.consumption.merge(Ratio { hits: t.consumed.into(), total: t.agents.into() });
        self.relay_acceptance
            .merge(Ratio { hits: t.relay_accepts.into(), total: t.relay_opportunities.into() });
        self.exchanges += u64::from(t.exchanges);
    }

    pub fn merge(&mut self, other: &CurvePoint) {
        self.end_round = self.end_round.max(other.end_round);
        self.consumption.merge(other.consumption);
        self.relay_acceptance.merge(other.relay_acceptance);
        self.exchanges += other.exchanges;
    }
}

/// 只输出已经走完的窗口。
pub fn curve(tallies: &[Tally]) -> Vec<CurvePoint> {
    tallies
        .as_chunks::<{ CURVE_WINDOW as usize }>()
        .0
        .iter()
        .enumerate()
        .map(|(i, chunk)| {
            let end_round = (i as u64 + 1) * CURVE_WINDOW;
            let mut point = CurvePoint { end_round, ..Default::default() };
            chunk.iter().for_each(|t| point.add(t));
            point
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunInfo {
    pub run_id: String,
    pub branch: Option<Branch>,
    pub scenario: String,
    pub seed: u64,
    pub path: String,
    pub agents: Vec<AgentSpec>,
    pub start_round: u64,
    pub training_rounds: u64,
    /// 前若干轮的配对与动作由手工脚本指定，没有采样。
    pub scripted_rounds: u64,
}

/// 同一时刻的一致快照。界面在一帧内只读取一次并供所有面板使用。
#[derive(Clone, Debug)]
pub struct WorldView {
    pub run: Arc<RunInfo>,
    pub generation: u64,
    pub phase: Phase,
    pub running: bool,
    pub epsilon: f64,
    pub computed_round: u64,
    pub durable_round: u64,
    /// 画面对应的轮次。历史模式下早于 `computed_round`。
    pub displayed_round: u64,
    pub historical: bool,
    pub record: Option<Arc<RoundRecord>>,
    pub held: Arc<Vec<Item>>,
    /// 截至 `displayed_round` 的最近若干轮，按时间升序。
    pub recent: Arc<Vec<Arc<RoundRecord>>>,
    pub curve: Arc<Vec<CurvePoint>>,
    pub storage_error: Option<String>,
    pub notice: Option<String>,
    pub read_only: Option<String>,
}
