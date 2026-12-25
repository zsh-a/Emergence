//! E02、E03 的命令实现，由配置或归档中的场景选择。

use emergence_runtime::core::AgentId;
use emergence_runtime::core::village::Village;
use emergence_runtime::study::{
    StudyConfig, WorldParams, batch, famine, playtest, report, rescue, shock, store,
};
use emergence_runtime::{Result, RuntimeError, archive, storage, with_study};
use std::path::Path;
use std::time::Instant;

pub fn run(config: &Path, seed: u64, ticks: Option<u64>, frozen: u64, out: &Path) -> Result<()> {
    let config = StudyConfig::load(config)?;
    let ticks = ticks.unwrap_or(config.experiment.training_ticks);
    let dir =
        with_study!(&config.world, W => store::record::<W>(&config, seed, ticks, frozen, out))?;
    println!("已保存训练 {ticks} 时段、冻结 {frozen} 时段：{}", dir.display());
    Ok(())
}

pub fn batch(
    config: &Path,
    locked: bool,
    ablations: bool,
    pool: &rayon::ThreadPool,
    dir: &Path,
) -> Result<()> {
    let config = StudyConfig::load(config)?;
    let seeds = if locked { config.report_seeds() } else { config.experiment.pilot_seeds.clone() };
    storage::require_space(dir, 64 << 20)?;
    let started = Instant::now();
    let progress = |line: &str| eprintln!("{line}");
    let result = pool.install(
        || with_study!(&config.world, W => batch::run::<W>(&config, &seeds, ablations, progress)),
    )?;
    let text = report::markdown(&result);
    storage::write_json(&dir.join("report.json"), &result)?;
    archive::write_atomic(&dir.join("report.md"), text.as_bytes())?;
    println!("{text}");
    println!("用时 {:.1} 秒，结果保存在 {}", started.elapsed().as_secs_f64(), dir.display());
    Ok(())
}

pub fn playtest(
    config: &Path,
    locked: bool,
    goal: playtest::Goal,
    out: Option<&Path>,
) -> Result<()> {
    let config = StudyConfig::load(config)?;
    if !matches!(config.world, WorldParams::Village(_)) {
        return Err(RuntimeError::Config("目前只有 C1 场景可以试玩".into()));
    }
    let seeds = if locked { config.report_seeds() } else { config.experiment.pilot_seeds.clone() };
    let result = playtest::run::<Village>(&config, &seeds, goal)?;
    println!("{}", playtest::markdown(&result));
    if let Some(path) = out {
        storage::write_json(path, &result)?;
        println!("结果保存在 {}", path.display());
    }
    Ok(())
}

pub fn shock(config: &Path, locked: bool, games: u64, out: Option<&Path>) -> Result<()> {
    let config = StudyConfig::load(config)?;
    if !matches!(config.world, WorldParams::Society(_)) {
        return Err(RuntimeError::Config("只有 M5 场景可以做改动实验".into()));
    }
    let seeds = if locked { config.report_seeds() } else { config.experiment.pilot_seeds.clone() };
    let started = Instant::now();
    let result = shock::run(&config, &seeds, games)?;
    println!("{}", shock::markdown(&result));
    println!("\n用时 {:.1} 秒", started.elapsed().as_secs_f64());
    if let Some(path) = out {
        storage::write_json(path, &result)?;
        println!("结果保存在 {}", path.display());
    }
    Ok(())
}

pub fn famine(
    config: &Path,
    locked: bool,
    games: u64,
    packs: usize,
    line: Option<f64>,
    out: Option<&Path>,
) -> Result<()> {
    let config = StudyConfig::load(config)?;
    if !matches!(config.world, WorldParams::Society(_)) {
        return Err(RuntimeError::Config("只有 M5 场景可以打荒年".into()));
    }
    let seeds = if locked { config.report_seeds() } else { config.experiment.pilot_seeds.clone() };
    let result = famine::run(&config, &seeds, games, packs, line)?;
    println!("{}", famine::markdown(&result));
    if let Some(path) = out {
        storage::write_json(path, &result)?;
        println!("结果保存在 {}", path.display());
    }
    Ok(())
}

pub fn rescue(
    config: &Path,
    locked: bool,
    games: u64,
    lines: Option<[f64; 2]>,
    out: Option<&Path>,
) -> Result<()> {
    let config = StudyConfig::load(config)?;
    if !matches!(config.world, WorldParams::Society(_)) {
        return Err(RuntimeError::Config("只有 M5 场景可以打荒年".into()));
    }
    let seeds = if locked { config.report_seeds() } else { config.experiment.pilot_seeds.clone() };
    let result = rescue::run(&config, &seeds, games, lines)?;
    println!("{}", rescue::markdown(&result));
    if let Some(path) = out {
        storage::write_json(path, &result)?;
        println!("结果保存在 {}", path.display());
    }
    Ok(())
}

pub fn verify(path: &Path) -> Result<()> {
    let m = store::manifest(path)?;
    let (ticks, checkpoints) = with_study!(&m.config.world, W => store::verify::<W>(path))?;
    println!("重演一致：{ticks} 时段，{checkpoints} 个检查点");
    Ok(())
}

pub fn trace(path: &Path, agent: Option<AgentId>, from: u64) -> Result<()> {
    let m = store::manifest(path)?;
    let lines = with_study!(&m.config.world, W => {
        use emergence_runtime::study::Study;
        let mut records = store::load::<W>(path)?;
        records.retain(|r| r.tick >= from);
        if records.is_empty() {
            return Err(RuntimeError::Unavailable(format!("没有第 {from} 时段之后的记录")));
        }
        W::story(&records, agent)
    });
    lines.iter().for_each(|l| println!("{l}"));
    Ok(())
}
