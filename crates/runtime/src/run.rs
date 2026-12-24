//! 创建、打开与分支运行目录，以及重演验证。

use crate::config::Config;
use crate::error::{Result, RuntimeError};
use crate::metrics::Tally;
use crate::sim::{Mode, Seeds, SimSnapshot, Simulation};
use crate::storage::{Branch, Build, Manifest, RunDir, Segment};
use emergence_core::{AgentId, fixture};
use std::path::Path;
use std::sync::Arc;

/// 分支时的单项改动。每次只改一个因素。
#[derive(Clone, Debug, PartialEq)]
pub enum Change {
    /// 零干预，用于检验分支恢复。
    None,
    /// λ = 0。
    NoTraces,
    /// 训练继续，但探索率固定为零。
    NoExploration,
    /// 冻结参数并关闭探索。
    Freeze,
    /// 将一名居民替换为随机策略。
    ReplaceWithRandom(AgentId),
    Alpha(f64),
    Gamma(f64),
}

impl Change {
    pub fn label(&self) -> String {
        match self {
            Self::None => "零干预".into(),
            Self::NoTraces => "关闭资格迹（λ=0）".into(),
            Self::NoExploration => "关闭探索（ε=0，继续学习）".into(),
            Self::Freeze => "冻结评估（ε=0，不学习）".into(),
            Self::ReplaceWithRandom(a) => format!("居民 {a} 替换为随机策略"),
            Self::Alpha(v) => format!("学习率 α={v}"),
            Self::Gamma(v) => format!("折扣 γ={v}"),
        }
    }

    /// 分支时内部状态的保留情况，供界面说明。
    pub fn state_note(&self) -> &'static str {
        match self {
            Self::None | Self::NoExploration | Self::Alpha(_) | Self::Gamma(_) => {
                "保留 Q、资格迹、待完成的更新与随机流"
            }
            Self::NoTraces => "保留 Q 与待完成的更新；旧资格迹在下次更新时归零",
            Self::Freeze => "保留 Q 与随机流；丢弃待完成的更新",
            Self::ReplaceWithRandom(_) => "其余居民全部保留；被替换者停止学习，其 Q 不再使用",
        }
    }
}

/// 起始状态、已有历史与目录。
pub struct RunSetup {
    pub config: Arc<Config>,
    pub dir: Arc<RunDir>,
    pub sim: Simulation,
    pub segments: Vec<Segment>,
    pub checkpoints: Vec<Arc<SimSnapshot>>,
    /// 从父运行或磁盘继承的逐轮计数，第 i 项对应第 i+1 轮。
    pub tallies: Vec<Tally>,
    pub warnings: Vec<String>,
    /// 不可继续推进的原因。
    pub read_only: Option<String>,
}

impl RunSetup {
    pub fn create(config: &Config, seed: u64, root: &Path, scripted: bool) -> Result<Self> {
        config.validate()?;
        let config = Arc::new(config.clone());
        let mut sim = Simulation::new(config.clone(), Seeds::same(seed), Mode::training())?;
        if scripted {
            let scenario = config.scenario()?;
            if config.world.groups != 4 {
                return Err(RuntimeError::Config("手工轨迹需要 E01_cycle 场景".into()));
            }
            sim = sim.with_script(fixture::indirect_exchange(&scenario));
        }
        Self::begin(config, sim, root, None, Vec::new())
    }

    fn begin(
        config: Arc<Config>,
        mut sim: Simulation,
        root: &Path,
        branch: Option<Branch>,
        tallies: Vec<Tally>,
    ) -> Result<Self> {
        sim.set_detail(config.recording.learning_detail.into());
        let start = Arc::new(sim.snapshot()?);
        let dir = RunDir::create(root, Manifest::new(&config, &start, branch))?;
        dir.save_checkpoint(&start)?;
        Ok(Self {
            config,
            dir: Arc::new(dir),
            sim,
            segments: Vec::new(),
            checkpoints: vec![start],
            tallies,
            warnings: Vec::new(),
            read_only: None,
        })
    }

    /// 从结算边界另起一个运行。父运行只被读取。
    pub fn fork(
        parent: &Config,
        parent_id: &str,
        mut state: SimSnapshot,
        change: &Change,
        root: &Path,
        tallies: Vec<Tally>,
    ) -> Result<Self> {
        let mut config = parent.clone();
        match *change {
            Change::None => {}
            Change::NoTraces => config.policy.lambda = 0.0,
            Change::Alpha(v) => config.policy.alpha = v,
            Change::Gamma(v) => config.policy.gamma_per_round = v,
            Change::NoExploration => state.mode.epsilon = Some(0.0),
            Change::Freeze => {
                state.mode = Mode { replaced: state.mode.replaced, ..Mode::frozen(0.0) };
            }
            Change::ReplaceWithRandom(a) => {
                if !state.world.agents().iter().any(|s| s.id == a) {
                    return Err(RuntimeError::Unavailable(format!("居民 {a} 不存在")));
                }
                state.mode.replaced.push(a);
            }
        }
        config.validate()?;
        let config = Arc::new(config);
        let mut sim = Simulation::restore(config.clone(), &state)?;
        if *change == Change::Freeze {
            sim = sim.continued_world(state.seeds, state.mode.clone())?;
        }
        let branch =
            Branch { parent: parent_id.to_owned(), round: state.round(), change: change.label() };
        Self::begin(config, sim, root, Some(branch), tallies)
    }

    /// 打开已有归档并恢复到最后一轮。重演与归档不一致时只允许查看。
    pub fn open(path: &Path) -> Result<Self> {
        let dir = RunDir::open(path, true)?;
        let recovered = dir.recover()?;
        let mut warnings = recovered.warnings;
        if dir.manifest.build != Build::current() {
            warnings.push("归档由不同构建生成，已逐轮核对最后一段重演".into());
        }
        let config = Arc::new(dir.manifest.config.clone());
        let mut tallies = vec![Tally::default(); dir.manifest.start_round as usize];
        let base = recovered.checkpoints.last().expect("recover 保证起始检查点存在").clone();
        let mut sim = Simulation::restore(config.clone(), &base)?;
        let mut read_only = None;
        for segment in &recovered.segments {
            for record in dir.read_segment(segment)? {
                tallies.push(Tally::of(&record));
                if record.round <= base.round() || read_only.is_some() {
                    continue;
                }
                let again = sim.step()?;
                if again.events != record.events || again.choices != record.choices {
                    let reason = format!("第 {} 轮重演与归档不一致，只能查看", record.round);
                    warnings.push(reason.clone());
                    read_only = Some(reason);
                }
            }
        }
        if read_only.is_none() {
            dir.repair_index(&recovered.segments)?;
        }
        sim.set_detail(config.recording.learning_detail.into());
        Ok(Self {
            config,
            dir: Arc::new(dir),
            sim,
            segments: recovered.segments,
            checkpoints: recovered.checkpoints,
            tallies,
            warnings,
            read_only,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verification {
    pub rounds: u64,
    pub checkpoints: usize,
    pub warnings: Vec<String>,
}

/// 从起始检查点完整重演，逐轮比较全部记录，并核对沿途检查点与总账。
pub fn verify(path: &Path) -> Result<Verification> {
    let dir = RunDir::open(path, false)?;
    let recovered = dir.recover()?;
    let config = Arc::new(dir.manifest.config.clone());
    let mut sim = Simulation::restore(config.clone(), &recovered.checkpoints[0])?;
    sim.set_detail(config.recording.learning_detail.into());
    let mut checkpoints = recovered.checkpoints[1..].iter().peekable();
    let mut verified = 1;
    let fail = |round: u64, what: &str| {
        Err(RuntimeError::Archive(format!("第 {round} 轮{what}与归档不一致")))
    };
    for segment in &recovered.segments {
        for record in dir.read_segment(segment)? {
            let again = sim.step()?;
            if again != *record {
                return fail(record.round, "重演");
            }
            sim.world().audit().map_err(RuntimeError::Archive)?;
            if let Some(saved) = checkpoints.next_if(|s| s.round() == record.round) {
                if sim.snapshot()? != **saved {
                    return fail(record.round, "检查点");
                }
                verified += 1;
            }
        }
    }
    Ok(Verification {
        rounds: sim.round() - dir.manifest.start_round,
        checkpoints: verified,
        warnings: recovered.warnings,
    })
}
