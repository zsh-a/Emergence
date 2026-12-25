use crate::config::LearningConfig;
use crate::error::{IoContext, Result, RuntimeError};
use emergence_core::delivery::DeliveryParams;
use emergence_core::division::DivisionParams;
use emergence_core::society::SocietyParams;
use emergence_core::village::VillageParams;
use emergence_learning::SarsaConfig;
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "scenario")]
pub enum WorldParams {
    #[serde(rename = "E02_division")]
    Division(DivisionParams),
    #[serde(rename = "E03_delivery")]
    Delivery(DeliveryParams),
    #[serde(rename = "M5_society")]
    Society(SocietyParams),
    #[serde(rename = "C1_village")]
    Village(VillageParams),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StudyConfig {
    pub world: WorldParams,
    pub learning: LearningConfig,
    pub policy: StudyPolicy,
    pub experiment: StudyExperiment,
}

/// 独立 SARSA(λ)，累积迹，并列均匀抽样；折扣按实际耗时计算。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StudyPolicy {
    pub alpha: f64,
    /// 价值减半所需的时段数。
    pub half_life_ticks: f64,
    pub lambda: f64,
    /// 未尝试过的动作假定每时段能得到的回报；Q 初值为它按半衰期折算的无穷和。
    /// 奖励恒为正时零初值会让最先试过的动作一直占优。
    pub optimism_per_tick: f64,
    pub epsilon_start: f64,
    pub epsilon_end: f64,
    pub epsilon_linear_decay_ticks: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StudyExperiment {
    pub training_ticks: u64,
    pub pilot_seeds: Vec<u64>,
    pub report_seed_start: u64,
    pub report_seed_count: u64,
    pub evaluation_streams: u64,
    pub evaluation_ticks: u64,
    pub evaluation_epsilon: f64,
}

impl StudyConfig {
    pub fn load(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path).context(|| format!("读取 {}", path.display()))?;
        Self::parse(&text)
    }

    pub fn parse(text: &str) -> Result<Self> {
        let config: Self = toml::from_str(text).map_err(|e| RuntimeError::Config(e.to_string()))?;
        config.validate()?;
        Ok(config)
    }

    /// 该配置文件是否属于本模块的场景；E01 仍由原有路径处理。
    pub fn handles(path: &Path) -> Result<bool> {
        let text = std::fs::read_to_string(path).context(|| format!("读取 {}", path.display()))?;
        let table: toml::Table =
            text.parse().map_err(|e: toml::de::Error| RuntimeError::Config(e.to_string()))?;
        let name = table.get("world").and_then(|w| w.get("scenario")).and_then(|s| s.as_str());
        Ok(name.is_some_and(|n| ["E02", "E03", "M5", "C1"].iter().any(|p| n.starts_with(p))))
    }

    pub fn validate(&self) -> Result<()> {
        let mut errors = Vec::new();
        match &self.world {
            WorldParams::Division(p) => errors.extend(p.validate().err()),
            WorldParams::Delivery(p) => errors.extend(p.validate().err()),
            WorldParams::Society(p) => errors.extend(p.validate().err()),
            WorldParams::Village(p) => errors.extend(p.validate().err()),
        }
        let mut require = |ok: bool, message: &str| {
            if !ok {
                errors.push(message.to_owned());
            }
        };
        let (p, e) = (&self.policy, &self.experiment);
        let unit = |x: f64| (0.0..=1.0).contains(&x);
        require(p.alpha > 0.0 && p.alpha <= 1.0, "alpha 须在 (0, 1]");
        require(p.half_life_ticks > 0.0 && p.half_life_ticks.is_finite(), "half_life_ticks 须为正");
        require(unit(p.lambda), "lambda 须在 [0, 1]");
        require((0.0..=100.0).contains(&p.optimism_per_tick), "optimism_per_tick 须在 [0, 100]");
        require(unit(p.epsilon_start) && unit(p.epsilon_end), "epsilon 须在 [0, 1]");
        require(unit(e.evaluation_epsilon), "evaluation_epsilon 须在 [0, 1]");
        require(e.training_ticks > 0, "training_ticks 须大于 0");
        require(e.evaluation_ticks > 0, "evaluation_ticks 须大于 0");
        require(e.evaluation_streams > 0, "evaluation_streams 须大于 0");
        let end = e.report_seed_start.checked_add(e.report_seed_count);
        require(end.is_some(), "报告种子范围溢出");
        let report = e.report_seed_start..end.unwrap_or(u64::MAX);
        require(!e.pilot_seeds.iter().any(|s| report.contains(s)), "调试种子与报告种子不得重叠");
        if errors.is_empty() { Ok(()) } else { Err(RuntimeError::Config(errors.join("；"))) }
    }

    pub fn sarsa(&self) -> SarsaConfig {
        SarsaConfig {
            alpha: self.policy.alpha as f32,
            lambda: self.policy.lambda as f32,
            q_init: (self.policy.optimism_per_tick / (1.0 - self.gamma())) as f32,
        }
    }

    /// 每时段折扣 2^(−1/H)。
    pub fn gamma(&self) -> f64 {
        (-1.0 / self.policy.half_life_ticks).exp2()
    }

    pub fn epsilon(&self, tick: u64) -> f64 {
        let p = &self.policy;
        let done = tick.saturating_sub(1);
        if done >= p.epsilon_linear_decay_ticks {
            return p.epsilon_end;
        }
        let t = done as f64 / p.epsilon_linear_decay_ticks as f64;
        p.epsilon_start + (p.epsilon_end - p.epsilon_start) * t
    }

    pub fn report_seeds(&self) -> Vec<u64> {
        let e = &self.experiment;
        (e.report_seed_start..e.report_seed_start + e.report_seed_count).collect()
    }
}
