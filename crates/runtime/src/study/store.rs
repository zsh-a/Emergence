//! 单次运行归档：清单、分段记录与检查点，可用同一构建逐时段重演。

use super::sim::{Sim, Snapshot, TickRecord};
use super::{Study, StudyConfig};
use crate::archive::{self, Range, Section};
use crate::error::{IoContext, Result, RuntimeError};
use crate::sim::{Mode, Seeds};
use crate::storage::{self, Build};
use emergence_core::{Detail, RNG_ALGORITHM};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

const FORMAT: u32 = 1;
const SEGMENT: u64 = 1_200;
const KIND: &str = "tabular_study";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StudyManifest {
    pub kind: String,
    pub format: u32,
    pub run_id: String,
    pub seed: u64,
    /// 其中前若干时段为训练，其余为冻结评估。
    pub training_ticks: u64,
    pub frozen_ticks: u64,
    pub rng_algorithm: String,
    pub build: Build,
    pub config: StudyConfig,
}

/// 是否为本模块写出的归档。
pub fn is_study(path: &Path) -> bool {
    fs::read_to_string(path.join("manifest.toml"))
        .ok()
        .and_then(|t| t.parse::<toml::Table>().ok())
        .is_some_and(|t| t.get("kind").and_then(|k| k.as_str()) == Some(KIND))
}

pub fn manifest(path: &Path) -> Result<StudyManifest> {
    let file = path.join("manifest.toml");
    let text = fs::read_to_string(&file).context(|| format!("读取 {}", file.display()))?;
    let m: StudyManifest =
        toml::from_str(&text).map_err(|e| RuntimeError::Archive(e.to_string()))?;
    if m.format != FORMAT {
        return Err(RuntimeError::Archive(format!("格式版本 {}，本程序支持 {FORMAT}", m.format)));
    }
    m.config.validate()?;
    Ok(m)
}

fn segment_path(dir: &Path, kind: &str, last: u64) -> PathBuf {
    dir.join(kind).join(format!("{last:010}.bin"))
}

/// 每段的末时段，最后一段可能较短；训练与冻结的交界必为段边界。
fn boundaries(m: &StudyManifest) -> Vec<u64> {
    let end = m.training_ticks + m.frozen_ticks;
    let mut ends: Vec<u64> = (1..=end / SEGMENT).map(|k| k * SEGMENT).collect();
    ends.extend([m.training_ticks, end]);
    ends.retain(|&t| t > 0);
    ends.sort_unstable();
    ends.dedup();
    ends
}

fn start<W: Study>(m: &StudyManifest) -> Result<Sim<W>> {
    let world = W::from_params(&m.config.world)?;
    let config = Arc::new(m.config.clone());
    let mut sim = Sim::learner(config, world, Seeds::same(m.seed), Mode::training())?;
    sim.detail = Detail::Scalars;
    Ok(sim)
}

/// 训练结束后从同一世界继续，冻结参数并关闭探索。
fn freeze<W: Study>(m: &StudyManifest, sim: Sim<W>) -> Result<Sim<W>> {
    let mut s: Snapshot<W> = sim.snapshot()?;
    s.mode = Mode::frozen(m.config.experiment.evaluation_epsilon);
    Sim::restore(Arc::new(m.config.clone()), s)
}

fn replay<W: Study>(
    m: &StudyManifest,
    mut each: impl FnMut(u64, Vec<TickRecord<W::Event>>, Snapshot<W>) -> Result<()>,
) -> Result<()> {
    let mut sim = start::<W>(m)?;
    let mut done = 0;
    for end in boundaries(m) {
        if done == m.training_ticks {
            sim = freeze(m, sim)?;
        }
        let records = (done..end).map(|_| sim.step()).collect::<Result<Vec<_>>>()?;
        sim.world().audit().map_err(RuntimeError::Archive)?;
        each(end, records, sim.snapshot()?)?;
        done = end;
    }
    Ok(())
}

fn range(first: u64, last: u64) -> Range {
    Range { first_round: first, last_round: last, ..Default::default() }
}

pub fn record<W: Study>(
    config: &StudyConfig,
    seed: u64,
    training_ticks: u64,
    frozen_ticks: u64,
    out: &Path,
) -> Result<PathBuf> {
    config.validate()?;
    let end = training_ticks
        .checked_add(frozen_ticks)
        .filter(|&t| t > 0)
        .ok_or_else(|| RuntimeError::Config("总时段数须为正且不溢出".into()))?;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let name = W::TITLE.split_whitespace().next().unwrap_or("study").to_lowercase();
    let m = StudyManifest {
        kind: KIND.into(),
        format: FORMAT,
        run_id: format!("{name}-s{seed}-{nanos:x}"),
        seed,
        training_ticks,
        frozen_ticks,
        rng_algorithm: RNG_ALGORITHM.into(),
        build: Build::current(),
        config: config.clone(),
    };
    let dir = out.join(&m.run_id);
    for sub in ["events", "checkpoints"] {
        fs::create_dir_all(dir.join(sub)).context(|| format!("创建 {}", dir.display()))?;
    }
    let world = W::from_params(&config.world)?;
    let space = world.space();
    let n = world.population() as u64;
    // 每条决策：估值 + 定长字段与事件；每个检查点：Q、Z 两个 f32 张量
    let log = end * n * (space.actions as u64 * 4 + 90);
    let tensors = boundaries(&m).len() as u64 * n * (space.states * space.actions) as u64 * 8;
    storage::require_space(&dir, log + tensors)?;
    let text = toml::to_string_pretty(&m).map_err(|e| RuntimeError::Archive(e.to_string()))?;
    archive::write_atomic(&dir.join("manifest.toml"), text.as_bytes())?;
    replay::<W>(&m, |end, records, snapshot| {
        let r = range(records[0].tick, end);
        let bytes = archive::encode(Section::Events, r, &records)?;
        archive::write_atomic(&segment_path(&dir, "events", end), &bytes)?;
        let bytes = archive::encode(Section::Checkpoint, range(end, end), &snapshot)?;
        archive::write_atomic(&segment_path(&dir, "checkpoints", end), &bytes)
    })?;
    Ok(dir)
}

fn read(path: &Path) -> Result<Vec<u8>> {
    fs::read(path).context(|| format!("读取 {}", path.display()))
}

pub fn load<W: Study>(path: &Path) -> Result<Vec<TickRecord<W::Event>>> {
    let m = manifest(path)?;
    let mut all: Vec<TickRecord<W::Event>> = Vec::new();
    for end in boundaries(&m) {
        let bytes = read(&segment_path(path, "events", end))?;
        let (_, records): (_, Vec<TickRecord<W::Event>>) =
            archive::decode(Section::Events, &bytes)?;
        all.extend(records);
    }
    match all.iter().zip(1..).find(|(r, t)| r.tick != *t) {
        Some((r, t)) => {
            Err(RuntimeError::Archive(format!("记录不连续：应为第 {t} 时段，实为 {}", r.tick)))
        }
        None => Ok(all),
    }
}

/// 从头重演并逐项比较，返回（时段数, 检查点数）。
pub fn verify<W: Study>(path: &Path) -> Result<(u64, usize)> {
    let m = manifest(path)?;
    let current = Build::current();
    if m.build.source_digest != current.source_digest {
        return Err(RuntimeError::Archive(format!(
            "归档来自源码摘要 {}，当前为 {}；请用同一构建重演",
            m.build.source_digest, current.source_digest
        )));
    }
    let mut checkpoints = 0;
    replay::<W>(&m, |end, records, snapshot| {
        let bytes = read(&segment_path(path, "events", end))?;
        let (_, stored): (_, Vec<TickRecord<W::Event>>) = archive::decode(Section::Events, &bytes)?;
        if let Some((_, r)) = stored.iter().zip(&records).find(|(a, b)| a != b) {
            return Err(RuntimeError::Archive(format!("第 {} 时段与重演不一致", r.tick)));
        }
        if stored.len() != records.len() {
            return Err(RuntimeError::Archive(format!("截至第 {end} 时段的段长度不符")));
        }
        let bytes = read(&segment_path(path, "checkpoints", end))?;
        let (_, stored): (_, Snapshot<W>) = archive::decode(Section::Checkpoint, &bytes)?;
        if stored != snapshot {
            return Err(RuntimeError::Archive(format!("第 {end} 时段检查点与重演不一致")));
        }
        checkpoints += 1;
        Ok(())
    })?;
    Ok((m.training_ticks + m.frozen_ticks, checkpoints))
}
