//! 分级动作的批量独立 SARSA(λ)，稀疏二值特征上的线性估值。
//!
//! 权重形状 [居民 × 特征]，存为一维。资格迹只记录近期激活过的特征，
//! 衰减到 [`FAINT`] 以下的整步舍去。每名居民只读写自己的一行。

use crate::backend::{BURN_VERSION, BackendKind};
use crate::{SNAPSHOT_FORMAT, SarsaConfig};
use burn::tensor::{Device, IndexingUpdateOp, Int, Tensor, TensorData};
use emergence_core::staged::{Features, Menu};
use emergence_core::{AgentId, PolicyError};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

const FAINT: f32 = 0.01;

/// 一次已采样的单级选择。`reward` 与 `discount` 属于上一次选择到本次之间。
#[derive(Clone, Copy, Debug)]
pub struct Micro {
    pub agent: AgentId,
    pub features: Features,
    pub reward: f32,
    /// 同一时段的各级之间为 1。
    pub discount: f32,
    /// 资格迹衰减。同一时段的各级之间为 1，跨时段为 γλ。
    pub decay: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
struct Trace {
    features: Features,
    weight: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LinearSnapshot {
    pub format: u32,
    pub framework: String,
    pub backend: String,
    pub agents: usize,
    pub features: usize,
    pub weights: Vec<f32>,
    traces: Vec<VecDeque<Trace>>,
}

pub struct LinearSarsa {
    config: SarsaConfig,
    backend: BackendKind,
    device: Device,
    agents: usize,
    features: usize,
    w: Tensor<1>,
    traces: Vec<VecDeque<Trace>>,
}

fn framework() -> String {
    format!("burn {BURN_VERSION}")
}

fn failed(e: impl std::fmt::Debug) -> PolicyError {
    PolicyError::Backend(format!("{e:?}"))
}

impl LinearSnapshot {
    /// 进入另一个世界时清除资格迹，使新经历不更新旧世界的最后一次选择。
    pub fn forget_traces(&mut self) {
        self.traces.iter_mut().for_each(VecDeque::clear);
    }
}

impl LinearSarsa {
    pub fn new(
        config: SarsaConfig,
        backend: BackendKind,
        agents: usize,
        features: usize,
    ) -> Result<Self, PolicyError> {
        let device = backend.device()?;
        let w = Tensor::zeros([agents * features], &device);
        let traces = vec![VecDeque::new(); agents];
        Ok(Self { config, backend, device, agents, features, w, traces })
    }

    pub fn restore(
        config: SarsaConfig,
        backend: BackendKind,
        s: &LinearSnapshot,
    ) -> Result<Self, PolicyError> {
        let bad = |m: String| Err(PolicyError::Snapshot(m));
        if s.format != SNAPSHOT_FORMAT || s.framework != framework() {
            return bad(format!("格式 {}，框架 {}", s.format, s.framework));
        }
        if s.backend != backend.name() {
            return bad(format!("后端 {}，当前 {}", s.backend, backend.name()));
        }
        if s.weights.len() != s.agents * s.features || s.traces.len() != s.agents {
            return bad("权重或资格迹的形状不符".into());
        }
        let fits = |t: &Trace| {
            t.weight.is_finite() && t.features.0.iter().all(|&f| (f as usize) < s.features)
        };
        if s.weights.iter().any(|w| !w.is_finite()) || !s.traces.iter().flatten().all(fits) {
            return bad("含非有限权重或越界特征".into());
        }
        let mut new = Self::new(config, backend, s.agents, s.features)?;
        new.w =
            Tensor::from_data(TensorData::new(s.weights.clone(), [s.weights.len()]), &new.device);
        new.traces = s.traces.clone();
        Ok(new)
    }

    pub fn features(&self) -> usize {
        self.features
    }

    fn row(&self, agent: AgentId) -> Result<usize, PolicyError> {
        let row = agent.0 as usize;
        if row < self.agents { Ok(row) } else { Err(PolicyError::UnknownAgent(agent)) }
    }

    fn check(&self, agent: AgentId, f: &Features) -> Result<(), PolicyError> {
        // 重复特征会让步长归一化失效
        let mut seen: Vec<u32> = f.active().collect();
        let count = seen.len();
        seen.sort_unstable();
        seen.dedup();
        let fits = seen.last().is_some_and(|&f| (f as usize) < self.features);
        if fits && seen.len() == count { Ok(()) } else { Err(PolicyError::IllegalAction(agent)) }
    }

    fn index(&self, ids: Vec<i64>) -> Tensor<1, Int> {
        let n = ids.len();
        Tensor::from_data(TensorData::new(ids, [n]), &self.device)
    }

    /// 每组特征的估值：初值加激活权重之和。
    fn sums(&self, groups: &[(usize, Features)]) -> Result<Vec<f32>, PolicyError> {
        if groups.is_empty() {
            return Ok(Vec::new());
        }
        let ids: Vec<i64> = groups
            .iter()
            .flat_map(|(row, f)| {
                f.active().map(move |f| (row * self.features) as i64 + i64::from(f))
            })
            .collect();
        let read = self.w.clone().gather(0, self.index(ids));
        let values = read.try_into_data().map_err(failed)?.try_to_vec::<f32>().map_err(failed)?;
        let mut values = values.into_iter();
        Ok(groups
            .iter()
            .map(|(_, f)| {
                self.config.q_init + values.by_ref().take(f.active().count()).sum::<f32>()
            })
            .collect())
    }

    /// 每份菜单各选项的估值，与输入逐行对齐。
    pub fn values(&self, menus: &[(AgentId, &Menu)]) -> Result<Vec<Vec<f32>>, PolicyError> {
        let mut groups = Vec::new();
        for (agent, menu) in menus {
            let row = self.row(*agent)?;
            for o in &menu.options {
                self.check(*agent, &o.features)?;
                groups.push((row, o.features));
            }
        }
        let mut flat = self.sums(&groups)?.into_iter();
        Ok(menus.iter().map(|(_, m)| flat.by_ref().take(m.options.len()).collect()).collect())
    }

    /// 用本次选择完成各人上一次选择的更新，再把本次选择记入资格迹。
    /// 返回各行的 TD 误差；首次选择没有可更新的对象。
    pub fn learn(&mut self, steps: &[Micro]) -> Result<Vec<Option<f32>>, PolicyError> {
        let mut seen = vec![false; self.agents];
        let mut groups = Vec::with_capacity(steps.len() * 2);
        for s in steps {
            let row = self.row(s.agent)?;
            self.check(s.agent, &s.features)?;
            if std::mem::replace(&mut seen[row], true) {
                return Err(PolicyError::DuplicateAgent(s.agent));
            }
            if let Some(last) = self.traces[row].back() {
                groups.extend([(row, last.features), (row, s.features)]);
            }
        }
        let mut q = self.sums(&groups)?.into_iter();
        let (mut ids, mut amounts) = (Vec::new(), Vec::new());
        let mut deltas = Vec::with_capacity(steps.len());
        for s in steps {
            let row = s.agent.0 as usize;
            let trace = &mut self.traces[row];
            deltas.push(if trace.is_empty() {
                None
            } else {
                let (before, after) = (q.next().unwrap_or(0.0), q.next().unwrap_or(0.0));
                Some(s.reward + s.discount * after - before)
            });
            if let Some(Some(delta)) = deltas.last() {
                for t in trace.iter() {
                    // 按激活数归一，使步长含义与表格学习一致
                    let step =
                        self.config.alpha * delta * t.weight / t.features.active().count() as f32;
                    for f in t.features.active() {
                        ids.push((row * self.features) as i64 + i64::from(f));
                        amounts.push(step);
                    }
                }
            }
            trace.iter_mut().for_each(|t| t.weight *= s.decay);
            trace.retain(|t| t.weight >= FAINT);
            trace.push_back(Trace { features: s.features, weight: 1.0 });
        }
        if !ids.is_empty() {
            let n = amounts.len();
            let index = self.index(ids);
            let amounts = Tensor::from_data(TensorData::new(amounts, [n]), &self.device);
            // 取走所有权，CPU 后端可原地累加
            let w = std::mem::replace(&mut self.w, Tensor::zeros([1], &self.device));
            self.w = w.scatter(0, index, amounts, IndexingUpdateOp::Add);
        }
        Ok(deltas)
    }

    pub fn snapshot(&self) -> Result<LinearSnapshot, PolicyError> {
        let data = self.w.clone().try_into_data().map_err(failed)?;
        Ok(LinearSnapshot {
            format: SNAPSHOT_FORMAT,
            framework: framework(),
            backend: self.backend.name().into(),
            agents: self.agents,
            features: self.features,
            weights: data.try_to_vec::<f32>().map_err(failed)?,
            traces: self.traces.clone(),
        })
    }
}
