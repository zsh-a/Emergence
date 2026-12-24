//! 按轮读取历史，并在需要内部状态时从检查点确定性重演。

use crate::chain::{self, Chain};
use crate::config::Config;
use crate::error::{Result, RuntimeError};
use crate::sim::{RoundRecord, SimSnapshot, Simulation};
use crate::storage::read_segment;
use crate::writer::Shared;
use emergence_core::{AgentId, Choice, Detail, UpdateRecord};
use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;

/// 内存中至少保留的最近轮数。
const RECENT: usize = 512;
const CACHED_SEGMENTS: usize = 8;

pub struct History {
    config: Arc<Config>,
    run: PathBuf,
    shared: Arc<Shared>,
    recent: VecDeque<Arc<RoundRecord>>,
    checkpoints: BTreeMap<u64, Arc<SimSnapshot>>,
    cache: VecDeque<Vec<Arc<RoundRecord>>>,
    start_round: u64,
}

/// 更新量来自原始日志还是事后重演。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Recorded,
    Replayed,
}

/// 某次决策对应的表项在后续一次更新中的变化。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Attribution {
    /// 产生奖励的那一轮。
    pub round: u64,
    pub reward: f32,
    pub delta: f32,
    pub trace: f32,
    pub before: f32,
    pub after: f32,
}

#[derive(Clone, Debug)]
pub struct Inspection {
    pub round: u64,
    pub agent: AgentId,
    pub choice: Choice,
    /// 本次决策自身的更新。下一动作尚未采样时为 `None`。
    pub update: Option<(UpdateRecord, Source)>,
    /// 本次决策的表项直到本人下次消费为止的更新。
    pub attribution: Vec<Attribution>,
    /// 采样前的 Q 与资格迹（16×2）。基线策略没有张量。
    pub table: Option<(Vec<f32>, Vec<f32>)>,
    /// 本轮消费时的取得链。
    pub chain: Option<Chain>,
}

impl History {
    pub fn new(
        config: Arc<Config>,
        run: PathBuf,
        shared: Arc<Shared>,
        checkpoints: impl IntoIterator<Item = Arc<SimSnapshot>>,
        start_round: u64,
    ) -> Self {
        Self {
            config,
            run,
            shared,
            recent: VecDeque::new(),
            checkpoints: checkpoints.into_iter().map(|s| (s.round(), s)).collect(),
            cache: VecDeque::new(),
            start_round,
        }
    }

    pub fn push(&mut self, record: Arc<RoundRecord>) {
        self.recent.push_back(record);
        // 未落盘的记录不得丢弃
        while self.recent.len() > RECENT
            && self.recent.front().is_some_and(|r| r.round <= self.shared.durable_round())
        {
            self.recent.pop_front();
        }
    }

    pub fn add_checkpoint(&mut self, snapshot: Arc<SimSnapshot>) {
        self.checkpoints.insert(snapshot.round(), snapshot);
    }

    pub fn start_round(&self) -> u64 {
        self.start_round
    }

    /// 本运行范围之外的轮次返回 `None`。
    pub fn get(&mut self, round: u64) -> Result<Option<Arc<RoundRecord>>> {
        if round <= self.start_round {
            return Ok(None);
        }
        if let Some(first) = self.recent.front().map(|r| r.round)
            && round >= first
        {
            return Ok(self.recent.get((round - first) as usize).cloned());
        }
        let find = |records: &Vec<Arc<RoundRecord>>| {
            let first = records.first()?.round;
            records.get(round.checked_sub(first)? as usize).cloned()
        };
        if let Some(hit) = self.cache.iter().find_map(find) {
            return Ok(Some(hit));
        }
        let Some(segment) = self.shared.segment_for(round) else { return Ok(None) };
        let records = read_segment(&self.run, &segment)?;
        let hit = find(&records);
        if self.cache.len() >= CACHED_SEGMENTS {
            self.cache.pop_front();
        }
        self.cache.push_back(records);
        Ok(hit)
    }

    /// 重演到第 `round` 轮结算完毕、尚未采样下一轮动作的边界。
    pub fn state_at(&mut self, round: u64) -> Result<Simulation> {
        let Some((_, base)) = self.checkpoints.range(..=round).next_back() else {
            return Err(RuntimeError::Unavailable(format!("第 {round} 轮早于本运行的起点")));
        };
        let mut sim = Simulation::restore(self.config.clone(), base)?;
        while sim.round() < round {
            let replayed = sim.step()?;
            let Some(recorded) = self.get(replayed.round)? else {
                return Err(RuntimeError::Unavailable(format!("第 {round} 轮尚未计算")));
            };
            // 更新记录的详细程度可以不同，领域事实必须一致
            if recorded.events != replayed.events || recorded.choices != replayed.choices {
                return Err(RuntimeError::Archive(format!(
                    "重演在第 {} 轮与归档分歧，构建或平台可能不同",
                    replayed.round
                )));
            }
        }
        Ok(sim)
    }

    pub fn inspect(&mut self, round: u64, agent: AgentId) -> Result<Inspection> {
        let missing = || RuntimeError::Unavailable(format!("第 {round} 轮没有居民 {agent} 的决策"));
        let record = self.get(round)?.ok_or_else(missing)?;
        let find = |r: &RoundRecord| r.choices.iter().find(|c| c.obs.agent == agent).copied();
        let choice = find(&record).ok_or_else(missing)?;
        let before = self.state_at(round - 1)?.snapshot()?;
        let table = before.policy.table(agent).map(|(q, z)| (q.to_vec(), z.to_vec()));

        let (mut update, mut attribution) = (None, Vec::new());
        for (made, u, source) in self.updates_until_consumption(round, agent)? {
            let entry =
                u.entries.iter().flatten().find(|e| {
                    usize::from(e.state) == choice.obs.state() && e.action == choice.action
                });
            if let Some(e) = entry {
                attribution.push(Attribution {
                    round: made,
                    reward: u.reward,
                    delta: u.delta,
                    trace: e.trace,
                    before: e.before,
                    after: e.after,
                });
            }
            if made == round {
                update = Some((u, source));
            }
        }
        let chain = chain::trace_consumption(agent, round, |r| self.get(r))?;
        Ok(Inspection { round, agent, choice, update, attribution, table, chain })
    }

    /// 第 `round` 次决策起，直到本人下次消费（最多 40 轮）的更新。
    fn updates_until_consumption(
        &mut self,
        round: u64,
        agent: AgentId,
    ) -> Result<Vec<(u64, UpdateRecord, Source)>> {
        const LIMIT: u64 = 40;
        let mut out = Vec::new();
        let mut replay: Option<Simulation> = None;
        for made in round..round + LIMIT {
            // 第 made 轮决策的更新在采样下一轮动作后完成
            let Some(next) = self.get(made + 1)? else { break };
            let mine = |r: &RoundRecord| r.updates.iter().find(|u| u.agent == agent).cloned();
            let recorded = mine(&next).filter(|u| u.entries.is_some());
            let found = match recorded {
                Some(u) => Some((u, Source::Recorded)),
                None => {
                    let mut sim = match replay.take() {
                        Some(sim) => sim,
                        None => self.state_at(made)?,
                    };
                    sim.set_detail(Detail::Entries);
                    let again = sim.step()?;
                    replay = Some(sim);
                    mine(&again).map(|u| (u, Source::Replayed))
                }
            };
            let Some((u, source)) = found else { break };
            out.push((made, u, source));
            if self.get(made)?.is_some_and(|r| chain::consumed(&r, agent).is_some()) {
                break;
            }
        }
        Ok(out)
    }
}
