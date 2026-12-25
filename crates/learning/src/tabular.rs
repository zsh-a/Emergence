//! E02、E03 使用的通用表格学习器，与 E01 共用同一张量核心。

use crate::backend::BackendKind;
use crate::table::{Step, Table};
use crate::{SNAPSHOT_FORMAT, SarsaConfig};
use emergence_core::policy::check_len;
use emergence_core::tabular::{Cue, Experience, Pick, Space, greedy_pick};
use emergence_core::{AgentId, Detail, PolicyError, PolicySnapshot, PrivateRng, UpdateRecord};

/// 远低于 f32 对常见 Q 值的分辨率，又远高于次正规数。
const FAINT: f32 = 1e-20;

pub struct TabularSarsa {
    table: Table,
    space: Space,
}

impl TabularSarsa {
    pub fn new(
        config: SarsaConfig,
        backend: BackendKind,
        agents: &[AgentId],
        space: Space,
    ) -> Result<Self, PolicyError> {
        let table = Table::new(config, backend, agents, space.states, space.actions)?;
        Ok(Self { table, space })
    }

    pub fn restore(
        config: SarsaConfig,
        backend: BackendKind,
        space: Space,
        snapshot: &PolicySnapshot,
    ) -> Result<Self, PolicyError> {
        if snapshot.format != SNAPSHOT_FORMAT {
            return Err(PolicyError::Snapshot(format!("格式版本 {}", snapshot.format)));
        }
        let table = Table::from_snapshot(config, backend, space.states, space.actions, snapshot)?;
        Ok(Self { table, space })
    }

    fn cell(&self, cue: &Cue, action: u8) -> Result<usize, PolicyError> {
        let (state, action) = (cue.state as usize, action as usize);
        if state >= self.space.states || action >= self.space.actions || !cue.allows(action) {
            return Err(PolicyError::IllegalAction(cue.agent));
        }
        Ok(state * self.space.actions + action)
    }

    /// 第 i 行只使用第 i 条私有随机流。
    pub fn choose(
        &self,
        cues: &[Cue],
        epsilon: f64,
        rngs: &mut [PrivateRng],
    ) -> Result<Vec<Pick>, PolicyError> {
        check_len("rngs", cues.len(), rngs.len())?;
        if let Some(c) = cues.iter().find(|c| c.state as usize >= self.space.states) {
            return Err(PolicyError::IllegalAction(c.agent));
        }
        let map = self.table.map_rows(cues.iter().map(|c| c.agent))?;
        let at: Vec<_> = map.into_iter().zip(cues.iter().map(|c| c.state as usize)).collect();
        let values = self.table.values(&at)?;
        Ok(cues
            .iter()
            .zip(rngs)
            .zip(values)
            .map(|((&cue, rng), q)| greedy_pick(cue, &q, epsilon, rng))
            .collect())
    }

    /// `next[i]` 为第 i 行已采样的下一动作，`None` 只表示真实终止。
    pub fn learn(
        &mut self,
        rows: &[Experience],
        next: &[Option<&Pick>],
        detail: Detail,
    ) -> Result<Vec<UpdateRecord>, PolicyError> {
        check_len("next", rows.len(), next.len())?;
        let map = self.table.map_rows(rows.iter().map(|r| r.cue.agent))?;
        let mut steps = Vec::with_capacity(rows.len());
        for ((t, next), row) in rows.iter().zip(next).zip(map) {
            if let Some(p) = next.filter(|p| p.cue.agent != t.cue.agent) {
                return Err(PolicyError::UnknownAgent(p.cue.agent));
            }
            steps.push(Step {
                row,
                cell: self.cell(&t.cue, t.action)?,
                next: next.map(|p| self.cell(&p.cue, p.action)).transpose()?,
                reward: t.reward,
                discount: t.discount,
                trace_discount: t.trace_discount,
            });
        }
        let updates = self.table.update(&steps, detail)?;
        Ok(rows
            .iter()
            .zip(next)
            .zip(updates)
            .map(|((t, next), u)| UpdateRecord {
                agent: t.cue.agent,
                reward: t.reward,
                discount: if next.is_some() { t.discount } else { 0.0 },
                q: u.q,
                q_next: u.q_next,
                delta: u.delta,
                terminal: next.is_none(),
                entries: None,
            })
            .collect())
    }

    pub fn drop_faint_traces(&mut self) {
        self.table.drop_faint_traces(FAINT);
    }

    pub fn snapshot(&self) -> Result<PolicySnapshot, PolicyError> {
        self.table.snapshot()
    }
}
