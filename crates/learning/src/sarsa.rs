use crate::backend::BackendKind;
use crate::table::{Step, Table};
use emergence_core::policy::{check_len, epsilon_greedy};
use emergence_core::{
    ACTIONS, Action, AgentId, BatchPolicy, Choice, Detail, EntryUpdate, LocalDecision,
    LocalObservation, LocalTransition, PolicyError, PolicySnapshot, PrivateRng, STATES,
    UpdateRecord,
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct SarsaConfig {
    pub alpha: f32,
    pub lambda: f32,
    pub q_init: f32,
}

/// E01 的学习器：每名居民占张量的一行，状态为（持有品, 展示品）。
pub struct BurnSarsa(Table);

impl BurnSarsa {
    pub fn new(
        config: SarsaConfig,
        backend: BackendKind,
        agents: &[AgentId],
    ) -> Result<Self, PolicyError> {
        Table::new(config, backend, agents, STATES, ACTIONS).map(Self)
    }

    pub fn from_snapshot(
        config: SarsaConfig,
        backend: BackendKind,
        snapshot: &PolicySnapshot,
    ) -> Result<Self, PolicyError> {
        Table::from_snapshot(config, backend, STATES, ACTIONS, snapshot).map(Self)
    }
}

fn cell(obs: &LocalObservation, action: Action) -> usize {
    obs.state() * ACTIONS + action.index()
}

impl BatchPolicy for BurnSarsa {
    fn choose(
        &self,
        rows: &[LocalDecision],
        rngs: &mut [PrivateRng],
    ) -> Result<Vec<Choice>, PolicyError> {
        check_len("rngs", rows.len(), rngs.len())?;
        let map = self.0.map_rows(rows.iter().map(|r| r.obs.agent))?;
        let at: Vec<_> = map.into_iter().zip(rows.iter().map(|r| r.obs.state())).collect();
        let values = self.0.values(&at)?;
        Ok(rows
            .iter()
            .zip(rngs)
            .zip(values)
            .map(|((row, rng), q)| epsilon_greedy(row, [q[0], q[1]], rng))
            .collect())
    }

    fn learn(
        &mut self,
        rows: &[LocalTransition],
        next: &[Option<Choice>],
        detail: Detail,
    ) -> Result<Vec<UpdateRecord>, PolicyError> {
        check_len("next", rows.len(), next.len())?;
        let map = self.0.map_rows(rows.iter().map(|r| r.obs.agent))?;
        let mut steps = Vec::with_capacity(rows.len());
        for ((t, choice), row) in rows.iter().zip(next).zip(map) {
            if !t.obs.legal()[t.action.index()] {
                return Err(PolicyError::IllegalAction(t.obs.agent));
            }
            if let Some(c) = choice.filter(|c| c.obs.agent != t.obs.agent) {
                return Err(PolicyError::UnknownAgent(c.obs.agent));
            }
            steps.push(Step {
                row,
                cell: cell(&t.obs, t.action),
                next: choice.map(|c| cell(&c.obs, c.action)),
                reward: t.reward,
                discount: t.discount,
                trace_discount: t.trace_discount,
            });
        }
        let updates = self.0.update(&steps, detail)?;
        Ok(rows
            .iter()
            .zip(next)
            .zip(updates)
            .map(|((t, choice), u)| UpdateRecord {
                agent: t.obs.agent,
                reward: t.reward,
                discount: if choice.is_some() { t.discount } else { 0.0 },
                q: u.q,
                q_next: u.q_next,
                delta: u.delta,
                terminal: choice.is_none(),
                entries: u.entries.map(|entries| {
                    entries
                        .into_iter()
                        .map(|e| EntryUpdate {
                            state: (e.cell / ACTIONS) as u8,
                            action: Action::ALL[e.cell % ACTIONS],
                            before: e.before,
                            after: e.after,
                            trace: e.trace,
                        })
                        .collect()
                }),
            })
            .collect())
    }

    fn snapshot(&self) -> Result<PolicySnapshot, PolicyError> {
        self.0.snapshot()
    }
}
