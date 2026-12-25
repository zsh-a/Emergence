//! 批量独立 SARSA(λ) 的张量核心，形状 [居民, 状态, 动作]。
//! 计算合并，经验不合并：所有求和只沿状态与动作轴进行。

use crate::backend::{BURN_VERSION, BackendKind};
use crate::{SNAPSHOT_FORMAT, SarsaConfig};
use burn::tensor::{Bool, Device, Int, Tensor, TensorData};
use emergence_core::policy::check_len;
use emergence_core::{AgentId, Detail, PolicyError, PolicySnapshot, TensorSnapshot};

pub(crate) struct Table {
    pub config: SarsaConfig,
    backend: BackendKind,
    device: Device,
    rows: Vec<AgentId>,
    shape: [usize; 3],
    q: Tensor<3>,
    z: Tensor<3>,
}

/// 一行的更新输入。`next` 为 `None` 只表示真实终止。
pub(crate) struct Step {
    pub row: usize,
    pub cell: usize,
    pub next: Option<usize>,
    pub reward: f32,
    pub discount: f32,
    pub trace_discount: f32,
}

pub(crate) struct Entry {
    pub cell: usize,
    pub before: f32,
    pub after: f32,
    pub trace: f32,
}

pub(crate) struct Update {
    pub q: f32,
    pub q_next: f32,
    pub delta: f32,
    pub entries: Option<Vec<Entry>>,
}

impl Table {
    pub fn new(
        config: SarsaConfig,
        backend: BackendKind,
        rows: &[AgentId],
        states: usize,
        actions: usize,
    ) -> Result<Self, PolicyError> {
        let shape = [rows.len(), states, actions];
        let size = shape.iter().product();
        let tensors = TensorSnapshot { shape, q: vec![config.q_init; size], z: vec![0.0; size] };
        Self::with_tensors(config, backend, rows, states, actions, &tensors)
    }

    pub fn from_snapshot(
        config: SarsaConfig,
        backend: BackendKind,
        states: usize,
        actions: usize,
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
        Self::with_tensors(config, backend, &snapshot.rows, states, actions, tensors)
    }

    fn with_tensors(
        config: SarsaConfig,
        backend: BackendKind,
        rows: &[AgentId],
        states: usize,
        actions: usize,
        t: &TensorSnapshot,
    ) -> Result<Self, PolicyError> {
        let shape = [rows.len(), states, actions];
        if rows.is_empty() || t.shape != shape {
            return Err(PolicyError::Snapshot(format!("形状 {:?}，期望 {shape:?}", t.shape)));
        }
        let mut seen = std::collections::HashSet::with_capacity(rows.len());
        if let Some(id) = rows.iter().find(|id| !seen.insert(id.0)) {
            return Err(PolicyError::DuplicateAgent(*id));
        }
        for (what, values) in [("Q", &t.q), ("Z", &t.z)] {
            check_len(what, shape.iter().product(), values.len())?;
            if values.iter().any(|v| !v.is_finite()) {
                return Err(PolicyError::Snapshot(format!("{what} 含非有限值")));
            }
        }
        let device = backend.device()?;
        let load = |v: &Vec<f32>| Tensor::from_data(TensorData::new(v.clone(), shape), &device);
        let (q, z) = (load(&t.q), load(&t.z));
        Ok(Self { config, backend, device, rows: rows.to_vec(), shape, q, z })
    }

    fn row(&self, id: AgentId) -> Result<usize, PolicyError> {
        // 常见情形：行号就是编号
        if self.rows.get(id.0 as usize) == Some(&id) {
            return Ok(id.0 as usize);
        }
        self.rows.iter().position(|&a| a == id).ok_or(PolicyError::UnknownAgent(id))
    }

    /// 输入行到张量行的映射，并拒绝重复居民。
    pub fn map_rows(
        &self,
        agents: impl Iterator<Item = AgentId>,
    ) -> Result<Vec<usize>, PolicyError> {
        let mut seen = vec![false; self.rows.len()];
        agents
            .map(|id| {
                let row = self.row(id)?;
                if std::mem::replace(&mut seen[row], true) {
                    return Err(PolicyError::DuplicateAgent(id));
                }
                Ok(row)
            })
            .collect()
    }

    fn column(&self, values: Vec<f32>) -> Tensor<3> {
        Tensor::from_data(TensorData::new(values, [self.rows.len(), 1, 1]), &self.device)
    }

    fn mask(&self, values: Vec<f32>) -> Tensor<3> {
        Tensor::from_data(TensorData::new(values, self.shape), &self.device)
    }

    fn flags(&self, values: Vec<bool>) -> Tensor<3, Bool> {
        Tensor::from_data(TensorData::new(self.spread(values), self.shape), &self.device)
    }

    /// 把每行一个值铺满整行。同形状的逐元素运算远快于逐行广播。
    fn spread<T: Copy>(&self, values: Vec<T>) -> Vec<T> {
        let width = self.shape[1] * self.shape[2];
        let mut full = Vec::with_capacity(values.len() * width);
        values.into_iter().for_each(|v| full.resize(full.len() + width, v));
        full
    }

    /// CPU 上读回一列几乎没有代价，铺满后再乘；GPU 上保留广播，避免一次同步。
    fn widen(&self, column: Tensor<3>) -> Result<Tensor<3>, PolicyError> {
        Ok(match self.backend {
            BackendKind::NdArray => self.mask(self.spread(read(column)?)),
            _ => column,
        })
    }

    /// 只读回每行当前状态的动作值，与输入逐行对齐。
    pub fn values(&self, at: &[(usize, usize)]) -> Result<Vec<Vec<f32>>, PolicyError> {
        let [n, _, actions] = self.shape;
        let mut index = vec![0i64; n * actions];
        for &(row, state) in at {
            index[row * actions..(row + 1) * actions].fill(state as i64);
        }
        let index =
            Tensor::<3, Int>::from_data(TensorData::new(index, [n, 1, actions]), &self.device);
        let values = read(self.q.clone().gather(1, index))?;
        Ok(at.iter().map(|&(r, _)| values[r * actions..(r + 1) * actions].to_vec()).collect())
    }

    /// 每行取一个表项，形状 [居民, 1, 1]。
    fn pick(&self, cells: Vec<i64>) -> Tensor<3> {
        let n = self.rows.len();
        let index = Tensor::<3, Int>::from_data(TensorData::new(cells, [n, 1, 1]), &self.device);
        let flat = self.q.clone().reshape([n, self.shape[1] * self.shape[2], 1]);
        flat.gather(1, index)
    }

    /// 未出现在 `steps` 中的行，Q、Z 保持原值。`Detail::None` 时返回空。
    pub fn update(&mut self, steps: &[Step], detail: Detail) -> Result<Vec<Update>, PolicyError> {
        let n = self.rows.len();
        let width = self.shape[1] * self.shape[2];
        let mut m = vec![0.0f32; n * width];
        let (mut cell, mut cell_next) = (vec![0i64; n], vec![0i64; n]);
        let mut continues = vec![0.0f32; n];
        let (mut reward, mut discount, mut decay) = (vec![0.0f32; n], vec![0.0; n], vec![0.0; n]);
        let (mut active, mut terminal) = (vec![false; n], vec![false; n]);
        for s in steps {
            let r = s.row;
            m[r * width + s.cell] = 1.0;
            cell[r] = s.cell as i64;
            reward[r] = s.reward;
            decay[r] = s.trace_discount * self.config.lambda;
            active[r] = true;
            match s.next {
                Some(next) => {
                    cell_next[r] = next as i64;
                    continues[r] = 1.0;
                    discount[r] = s.discount;
                }
                // 真实终止：无延续价值，本次奖励仍沿资格迹回传
                None => terminal[r] = true,
            }
        }

        let any_terminal = terminal.contains(&true);
        let m = self.mask(m);
        // 每行 M 只有一个 1，Σ(Q·M) 就是取出该表项
        let q_sa = self.pick(cell);
        let q_next = self.pick(cell_next) * self.column(continues);
        let delta = self.column(reward) + self.column(discount) * q_next.clone() - q_sa.clone();
        let z_new = self.mask(self.spread(decay)) * self.z.clone() + m;
        let q_new = self.q.clone() + self.widen(delta.clone())? * z_new.clone() * self.config.alpha;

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
        Ok(steps
            .iter()
            .map(|s| Update {
                q: q_sa[s.row],
                q_next: q_next[s.row],
                delta: delta[s.row],
                entries: tables.as_ref().map(|(before, after, trace)| {
                    let offset = s.row * width;
                    (0..width)
                        .filter(|c| trace[offset + c] != 0.0)
                        .map(|cell| Entry {
                            cell,
                            before: before[offset + cell],
                            after: after[offset + cell],
                            trace: trace[offset + cell],
                        })
                        .collect()
                }),
            })
            .collect())
    }

    /// 清除已小到不影响 f32 估值的资格迹。否则它们会停在次正规数上，拖慢之后每次更新。
    pub fn drop_faint_traces(&mut self, below: f32) {
        self.z = self.z.clone().mask_fill(self.z.clone().lower_elem(below), 0.0);
    }

    pub fn snapshot(&self) -> Result<PolicySnapshot, PolicyError> {
        Ok(PolicySnapshot {
            format: SNAPSHOT_FORMAT,
            kind: "independent_sarsa_lambda".into(),
            framework: framework(),
            backend: self.backend.name().into(),
            device: format!("{:?}", self.device),
            rows: self.rows.clone(),
            tensors: Some(TensorSnapshot {
                shape: self.shape,
                q: read(self.q.clone())?,
                z: read(self.z.clone())?,
            }),
        })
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
