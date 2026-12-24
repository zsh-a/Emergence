use crate::error::{IoContext, Result, RuntimeError};
use emergence_core::{Detail, KINDS, Scenario, ScenarioKind};
use emergence_learning::{BackendKind, PolicyKind, SarsaConfig};
use serde::{Deserialize, Serialize};
use std::path::Path;

/// 附录 A 的完整配置。未知字段一律报错，避免拼写错误被静默忽略。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub world: WorldConfig,
    pub learning: LearningConfig,
    pub policy: PolicyConfig,
    pub experiment: ExperimentConfig,
    #[serde(default)]
    pub recording: RecordingConfig,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorldConfig {
    pub scenario: ScenarioKind,
    pub groups: usize,
    pub agents_per_group: usize,
    pub inventory_capacity: u32,
    pub matching: Matching,
    pub exchange: Exchange,
    pub auto_consume: bool,
    pub replenish_on_consumption: bool,
    /// 品类重命名，只用于对称性检查。
    #[serde(default = "identity_permutation")]
    pub item_permutation: [u8; KINDS],
}

fn identity_permutation() -> [u8; KINDS] {
    [0, 1, 2, 3]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Matching {
    RandomPerfect,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Exchange {
    #[serde(rename = "bilateral_1_for_1")]
    BilateralOneForOne,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LearningConfig {
    pub framework: Framework,
    pub backend: BackendKind,
    pub dtype: DType,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Framework {
    Burn,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DType {
    F32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PolicyConfig {
    pub kind: PolicyKind,
    pub alpha: f64,
    pub gamma_per_round: f64,
    pub lambda: f64,
    pub trace: Trace,
    pub q_init: f64,
    pub tie_break: TieBreak,
    pub epsilon_start: f64,
    pub epsilon_end: f64,
    pub epsilon_linear_decay_rounds: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Trace {
    Accumulating,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TieBreak {
    Uniform,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExperimentConfig {
    pub training_rounds: u64,
    pub pilot_seeds: Vec<u64>,
    pub report_seed_start: u64,
    pub report_seed_count: u64,
    pub evaluation_streams: u64,
    pub evaluation_rounds: u64,
    pub evaluation_epsilon: f64,
    pub chain_window: u64,
    #[serde(default = "default_sensitivity")]
    pub chain_window_sensitivity: Vec<u64>,
    pub snapshot_interval_interactive: u64,
}

fn default_sensitivity() -> Vec<u64> {
    vec![10, 40]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecordingConfig {
    pub learning_detail: LearningDetail,
}

impl Default for RecordingConfig {
    fn default() -> Self {
        Self { learning_detail: LearningDetail::Entries }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LearningDetail {
    None,
    Scalars,
    Entries,
}

impl From<LearningDetail> for Detail {
    fn from(d: LearningDetail) -> Self {
        match d {
            LearningDetail::None => Detail::None,
            LearningDetail::Scalars => Detail::Scalars,
            LearningDetail::Entries => Detail::Entries,
        }
    }
}

impl Config {
    pub fn load(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path).context(|| format!("读取 {}", path.display()))?;
        Self::parse(&text)
    }

    pub fn parse(text: &str) -> Result<Self> {
        let config: Self = toml::from_str(text).map_err(|e| RuntimeError::Config(e.to_string()))?;
        config.validate()?;
        Ok(config)
    }

    pub fn validate(&self) -> Result<()> {
        let mut errors = Vec::new();
        let mut require = |ok: bool, message: &str| {
            if !ok {
                errors.push(message.to_owned());
            }
        };
        let (w, p, e) = (&self.world, &self.policy, &self.experiment);
        require(w.inventory_capacity == 1, "E01 只支持 inventory_capacity = 1");
        require(w.auto_consume, "E01 只支持 auto_consume = true");
        require(w.replenish_on_consumption, "E01 只支持 replenish_on_consumption = true");
        let unit = |x: f64| (0.0..=1.0).contains(&x);
        require(p.alpha > 0.0 && p.alpha <= 1.0, "alpha 须在 (0, 1]");
        require(unit(p.gamma_per_round), "gamma_per_round 须在 [0, 1]");
        require(unit(p.lambda), "lambda 须在 [0, 1]");
        require(p.gamma_per_round * p.lambda < 1.0, "gamma × lambda 须小于 1，否则累积迹发散");
        require(p.q_init.is_finite(), "q_init 须为有限值");
        require(unit(p.epsilon_start) && unit(p.epsilon_end), "epsilon 须在 [0, 1]");
        require(unit(e.evaluation_epsilon), "evaluation_epsilon 须在 [0, 1]");
        require(e.training_rounds > 0, "training_rounds 须大于 0");
        require(e.evaluation_rounds > 0, "evaluation_rounds 须大于 0");
        require(e.evaluation_streams > 0, "evaluation_streams 须大于 0");
        require(e.chain_window > 0, "chain_window 须大于 0");
        require(!e.chain_window_sensitivity.contains(&0), "敏感性窗口须大于 0");
        require(e.snapshot_interval_interactive > 0, "snapshot_interval_interactive 须大于 0");
        require(e.report_seed_start.checked_add(e.report_seed_count).is_some(), "报告种子范围溢出");
        let report = e.report_seed_start..e.report_seed_start.saturating_add(e.report_seed_count);
        require(!e.pilot_seeds.iter().any(|s| report.contains(s)), "调试种子与报告种子不得重叠");
        if !errors.is_empty() {
            return Err(RuntimeError::Config(errors.join("；")));
        }
        self.scenario().map(|_| ())
    }

    pub fn scenario(&self) -> Result<Scenario> {
        let w = &self.world;
        Ok(Scenario::new(w.scenario, w.groups, w.agents_per_group, w.item_permutation)?)
    }

    pub fn sarsa(&self) -> SarsaConfig {
        SarsaConfig {
            alpha: self.policy.alpha as f32,
            lambda: self.policy.lambda as f32,
            q_init: self.policy.q_init as f32,
        }
    }

    /// 第 `round` 轮（从 1 起）的训练探索率，线性衰减后保持终值。
    pub fn epsilon(&self, round: u64) -> f64 {
        let p = &self.policy;
        let done = round.saturating_sub(1);
        if done >= p.epsilon_linear_decay_rounds {
            return p.epsilon_end;
        }
        let t = done as f64 / p.epsilon_linear_decay_rounds as f64;
        p.epsilon_start + (p.epsilon_end - p.epsilon_start) * t
    }

    /// 主窗口与敏感性窗口，升序去重。
    pub fn windows(&self) -> Vec<u64> {
        let mut windows = self.experiment.chain_window_sensitivity.clone();
        windows.push(self.experiment.chain_window);
        windows.sort_unstable();
        windows.dedup();
        windows
    }

    pub fn report_seeds(&self) -> Vec<u64> {
        let e = &self.experiment;
        (e.report_seed_start..e.report_seed_start + e.report_seed_count).collect()
    }
}
