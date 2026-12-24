use crate::SNAPSHOT_FORMAT;
use crate::backend::{BURN_VERSION, BackendKind};
use burn::tensor::{Bool, Device, Int, Tensor, TensorData};
use emergence_core::policy::{check_len, epsilon_greedy};
use emergence_core::{
    ACTIONS, Action, AgentId, BatchPolicy, Choice, Detail, EntryUpdate, LocalDecision,
    LocalObservation, LocalTransition, PolicyError, PolicySnapshot, PrivateRng, STATES,
    TensorSnapshot, UpdateRecord,
};
use serde::{Deserialize, Serialize};

const WIDTH: usize = STATES * ACTIONS;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct SarsaConfig {
    pub alpha: f32,
    pub lambda: f32,
    pub q_init: f32,
}

/// N 名居民各占张量的一行。计算合并，经验不合并：
/// 所有求和只沿状态与动作轴进行。
pub struct BurnSarsa {
    config: SarsaConfig,
    backend: BackendKind,
    device: Device,
    rows: Vec<AgentId>,
    q: Tensor<3>,
    z: Tensor<3>,
}

impl BurnSarsa {
    pub fn new(
        config: SarsaConfig,
        backend: BackendKind,
        agents: &[AgentId],
    ) -> Result<Self, PolicyError> {
        let tensors = TensorSnapshot {
            shape: [agents.len(), STATES, ACTIONS],
            q: vec![config.q_init; agents.len() * WIDTH],
            z: vec![0.0; agents.len() * WIDTH],
        };
        Self::with_tensors(config, backend, agents, &tensors)
    }

    pub fn from_snapshot(
        config: SarsaConfig,
        backend: BackendKind,
        snapshot: &PolicySnapshot,
    ) -> Result<Self, PolicyError> {
        let bad = |m: String| Err(PolicyError::Snapshot(m));
        if snapshot.framework != framework() {
            return bad(format!("框架 {}，当前 {}", snapshot.framework, framework()));
        }
        if snapshot.backend != backend.name() {
            return bad(format!("后端 {}，当前 {}", snapshot.backend, backend.name()));
        }
        let Some(tensors) = &snapshot.tensors else {
            return bad("缺少 Q、Z 张量".into());
        };
        Self::with_tensors(config, backend, &snapshot.rows, tensors)
    }

    fn with_tensors(
        config: SarsaConfig,
        backend: BackendKind,
        rows: &[AgentId],
        t: &TensorSnapshot,
    ) -> Result<Self, PolicyError> {
        let shape = [rows.len(), STATES, ACTIONS];
        if rows.is_empty() || t.shape != shape {
            return Err(PolicyError::Snapshot(format!("形状 {:?}，期望 {shape:?}", t.shape)));
        }
        let mut seen = std::collections::HashSet::with_capacity(rows.len());
        if let Some(id) = rows.iter().find(|id| !seen.insert(id.0)) {
            return Err(PolicyError::DuplicateAgent(*id));
        }
        for (what, values) in [("Q", &t.q), ("Z", &t.z)] {
            check_len(what, rows.len() * WIDTH, values.len())?;
            if values.iter().any(|v| !v.is_finite()) {
                return Err(PolicyError::Snapshot(format!("{what} 含非有限值")));
            }
        }
        let device = backend.device()?;
        let load = |v: &Vec<f32>| Tensor::from_data(TensorData::new(v.clone(), shape), &device);
        Ok(Self { config, backend, rows: rows.to_vec(), q: load(&t.q), z: load(&t.z), device })
    }

    fn row(&self, id: AgentId) -> Result<usize, PolicyError> {
        // 常见情形：行号就是编号
        if self.rows.get(id.0 as usize) == Some(&id) {
            return Ok(id.0 as usize);
        }
        self.rows.iter().position(|&a| a == id).ok_or(PolicyError::UnknownAgent(id))
    }

    /// 输入行到张量行的映射，并拒绝重复居民。
    fn map_rows<'a>(
        &self,
        agents: impl Iterator<Item = &'a LocalObservation>,
    ) -> Result<Vec<usize>, PolicyError> {
        let mut seen = vec![false; self.rows.len()];
        agents
            .map(|obs| {
                let row = self.row(obs.agent)?;
                if std::mem::replace(&mut seen[row], true) {
                    return Err(PolicyError::DuplicateAgent(obs.agent));
                }
                Ok(row)
            })
            .collect()
    }

    fn column(&self, values: Vec<f32>) -> Tensor<3> {
        Tensor::from_data(TensorData::new(values, [self.rows.len(), 1, 1]), &self.device)
    }

    fn mask(&self, values: Vec<f32>) -> Tensor<3> {
        let shape = [self.rows.len(), STATES, ACTIONS];
        Tensor::from_data(TensorData::new(values, shape), &self.device)
    }

    fn flags(&self, values: Vec<bool>) -> Tensor<3, Bool> {
        let shape = [self.rows.len(), 1, 1];
        Tensor::<3, Bool>::from_data(TensorData::new(values, shape), &self.device).expand([
            self.rows.len(),
            STATES,
            ACTIONS,
        ])
    }
}

fn framework() -> String {
    format!("burn {BURN_VERSION}")
}

fn read(t: Tensor<3>) -> Result<Vec<f32>, PolicyError> {
    t.try_into_data()
        .map_err(|e| PolicyError::Backend(format!("{e:?}")))?
        .try_to_vec::<f32>()
        .map_err(|e| PolicyError::Backend(format!("{e:?}")))
}

fn sum_sa(t: Tensor<3>) -> Tensor<3> {
    t.sum_dim(2).sum_dim(1)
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
        let map = self.map_rows(rows.iter().map(|r| &r.obs))?;
        // 只读回每人当前观测对应的两个动作值
        let mut index = vec![0i64; self.rows.len() * ACTIONS];
        for (row, &r) in rows.iter().zip(&map) {
            index[r * ACTIONS..(r + 1) * ACTIONS].fill(row.obs.state() as i64);
        }
        let index = Tensor::<3, Int>::from_data(
            TensorData::new(index, [self.rows.len(), 1, ACTIONS]),
            &self.device,
        );
        let values = read(self.q.clone().gather(1, index))?;
        Ok(rows
            .iter()
            .zip(rngs)
            .zip(map)
            .map(|((row, rng), r)| {
                epsilon_greedy(row, [values[r * ACTIONS], values[r * ACTIONS + 1]], rng)
            })
            .collect())
    }

    fn learn(
        &mut self,
        rows: &[LocalTransition],
        next: &[Option<Choice>],
        detail: Detail,
    ) -> Result<Vec<UpdateRecord>, PolicyError> {
        check_len("next", rows.len(), next.len())?;
        let map = self.map_rows(rows.iter().map(|r| &r.obs))?;
        let n = self.rows.len();
        let (mut m, mut m_next) = (vec![0.0f32; n * WIDTH], vec![0.0f32; n * WIDTH]);
        let (mut reward, mut discount, mut decay) = (vec![0.0f32; n], vec![0.0; n], vec![0.0; n]);
        let (mut active, mut terminal) = (vec![false; n], vec![false; n]);
        for ((t, choice), &r) in rows.iter().zip(next).zip(&map) {
            if !t.obs.legal()[t.action.index()] {
                return Err(PolicyError::IllegalAction(t.obs.agent));
            }
            m[r * WIDTH + cell(&t.obs, t.action)] = 1.0;
            reward[r] = t.reward;
            decay[r] = t.trace_discount * self.config.lambda;
            active[r] = true;
            match choice {
                Some(c) if c.obs.agent != t.obs.agent => {
                    return Err(PolicyError::UnknownAgent(c.obs.agent));
                }
                Some(c) => {
                    m_next[r * WIDTH + cell(&c.obs, c.action)] = 1.0;
                    discount[r] = t.discount;
                }
                // 真实终止：无延续价值，本次奖励仍沿资格迹回传
                None => terminal[r] = true,
            }
        }

        let any_terminal = terminal.contains(&true);
        let (m, m_next) = (self.mask(m), self.mask(m_next));
        let q_sa = sum_sa(self.q.clone() * m.clone());
        let q_next = sum_sa(self.q.clone() * m_next);
        let delta = self.column(reward) + self.column(discount) * q_next.clone() - q_sa.clone();
        let z_new = self.column(decay) * self.z.clone() + m;
        let q_new = self.q.clone() + delta.clone() * z_new.clone() * self.config.alpha;

        let active = self.flags(active);
        let before = self.q.clone();
        self.q = self.q.clone().mask_where(active.clone(), q_new);
        let z = self.z.clone().mask_where(active, z_new);
        self.z =
            if any_terminal { z.clone().mask_fill(self.flags(terminal), 0.0) } else { z.clone() };

        if detail == Detail::None {
            return Ok(Vec::new());
        }
        let (q_sa, q_next, delta) = (read(q_sa)?, read(q_next)?, read(delta)?);
        let tables = match detail {
            Detail::Entries => Some((read(before)?, read(self.q.clone())?, read(z)?)),
            _ => None,
        };
        Ok(rows
            .iter()
            .zip(next)
            .zip(map)
            .map(|((t, choice), r)| UpdateRecord {
                agent: t.obs.agent,
                reward: t.reward,
                discount: if choice.is_some() { t.discount } else { 0.0 },
                q: q_sa[r],
                q_next: q_next[r],
                delta: delta[r],
                terminal: choice.is_none(),
                entries: tables.as_ref().map(|(before, after, trace)| {
                    (r * WIDTH..(r + 1) * WIDTH)
                        .filter(|&i| trace[i] != 0.0)
                        .map(|i| EntryUpdate {
                            state: ((i % WIDTH) / ACTIONS) as u8,
                            action: Action::ALL[i % ACTIONS],
                            before: before[i],
                            after: after[i],
                            trace: trace[i],
                        })
                        .collect()
                }),
            })
            .collect())
    }

    fn snapshot(&self) -> Result<PolicySnapshot, PolicyError> {
        Ok(PolicySnapshot {
            format: SNAPSHOT_FORMAT,
            kind: "independent_sarsa_lambda".into(),
            framework: framework(),
            backend: self.backend.name().into(),
            device: format!("{:?}", self.device),
            rows: self.rows.clone(),
            tensors: Some(TensorSnapshot {
                shape: [self.rows.len(), STATES, ACTIONS],
                q: read(self.q.clone())?,
                z: read(self.z.clone())?,
            }),
        })
    }
}
