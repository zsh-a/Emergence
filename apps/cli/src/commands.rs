use crate::{Command, study};
use emergence_runtime::chain::{self, Chain};
use emergence_runtime::config::Config;
use emergence_runtime::core::{AgentId, BatchId, EventKind, ItemKind};
use emergence_runtime::experiment::{Ablation, run_batch};
use emergence_runtime::recorder::Recorder;
use emergence_runtime::run::{self, Change, RunSetup};
use emergence_runtime::sim::{RoundRecord, Simulation};
use emergence_runtime::storage::{self, RunDir};
use emergence_runtime::study::playtest::Goal;
use emergence_runtime::study::{StudyConfig, store};
use emergence_runtime::writer::{Faults, LogWriter};
use emergence_runtime::{Result, RuntimeError, archive, report};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

pub fn dispatch(command: Command) -> Result<()> {
    match command {
        Command::Run { config, seed, rounds, out, eval_rounds } => {
            if StudyConfig::handles(&config)? {
                return study::run(&config, seed, rounds, eval_rounds, &out);
            }
            single(&config, seed, rounds, &out, eval_rounds)
        }
        Command::Batch { config, report, ablations, jobs, out } => {
            batch(&config, report, ablations, jobs, &out)
        }
        Command::Play { config, seed, rounds, meals } => {
            crate::play::run(&config, seed, Goal { rounds, meals, games: 1 })
        }
        Command::Playtest { config, report, rounds, meals, games, out } => {
            study::playtest(&config, report, Goal { rounds, meals, games }, out.as_deref())
        }
        Command::Shock { config, report, games, out } => {
            study::shock(&config, report, games, out.as_deref())
        }
        Command::Famine { config, report, games, packs, line, out } => {
            study::famine(&config, report, games, packs.into(), line, out.as_deref())
        }
        Command::Rescue { config, report, games, lines, out } => {
            let lines = lines.and_then(|l| l.try_into().ok());
            study::rescue(&config, report, games, lines, out.as_deref())
        }
        Command::Verify { run } if store::is_study(&run) => study::verify(&run),
        Command::Verify { run } => verify(&run),
        Command::Trace { run, agent, from, .. } if store::is_study(&run) => {
            study::trace(&run, agent.map(AgentId), from)
        }
        Command::Trace { run, agent, from, min_relays, batch } => match batch {
            Some(b) => journey(&run, BatchId(b)),
            None => trace(&run, agent.map(AgentId), from, min_relays),
        },
        Command::Fixture { config } => fixture(&Config::load(&config)?),
        Command::Bench { config, rounds } if StudyConfig::handles(&config)? => {
            crate::bench::study(&config, rounds)
        }
        Command::Bench { config, rounds } => crate::bench::run(&Config::load(&config)?, rounds),
    }
}

/// 运行到指定轮数并等待全部落盘。
pub fn record(setup: RunSetup, rounds: u64) -> Result<(Simulation, PathBuf)> {
    let path = setup.dir.path.clone();
    let needed = storage::estimate_log_bytes(&setup.config, rounds);
    println!("{}：完整日志预计不超过 {:.1} MB", path.display(), needed as f64 / 1e6);
    setup.dir.require_space(needed)?;
    let interval = setup.config.experiment.snapshot_interval_interactive;
    let writer = LogWriter::spawn(setup.dir, setup.segments, Faults::default());
    let mut recorder = Recorder::new(setup.sim, writer, interval);
    for _ in 0..rounds {
        recorder.step_blocking()?;
    }
    let (sim, saved) = recorder.finish();
    let durable = saved.map_err(RuntimeError::Unavailable)?;
    println!("已计算 {} 轮，已保存至第 {durable} 轮", sim.round());
    Ok((sim, path))
}

fn single(
    config: &Path,
    seed: u64,
    rounds: Option<u64>,
    out: &Path,
    eval_rounds: u64,
) -> Result<()> {
    let config = Config::load(config)?;
    let setup = RunSetup::create(&config, seed, out, false)?;
    let id = setup.dir.manifest.run_id.clone();
    let rounds = rounds.unwrap_or(config.experiment.training_rounds);
    let (mut sim, _) = record(setup, rounds)?;
    if eval_rounds > 0 {
        sim.prepare()?;
        let state = sim.snapshot()?;
        // 逐轮计数只供界面曲线使用，命令行分支无需继承
        let branch = RunSetup::fork(&config, &id, state, &Change::Freeze, out, Vec::new())?;
        record(branch, eval_rounds)?;
    }
    Ok(())
}

fn batch(config: &Path, locked: bool, ablations: bool, jobs: usize, out: &Path) -> Result<()> {
    let is_study = StudyConfig::handles(config)?;
    let pool = rayon_pool(jobs)?;
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis());
    let name = if locked { "report" } else { "pilot" };
    let dir = out.join(format!("batch-{name}-{stamp:x}"));
    if is_study {
        std::fs::create_dir_all(&dir).map_err(|source| RuntimeError::Io {
            context: format!("创建 {}", dir.display()),
            source,
        })?;
        return study::batch(config, locked, ablations, &pool, &dir);
    }
    let config = Config::load(config)?;
    let seeds = if locked { config.report_seeds() } else { config.experiment.pilot_seeds.clone() };
    let checkpoints = dir.join("checkpoints");
    std::fs::create_dir_all(&checkpoints).map_err(|source| RuntimeError::Io {
        context: format!("创建 {}", dir.display()),
        source,
    })?;
    let chosen: &[Ablation] = if ablations { &Ablation::ALL } else { &[] };
    // 报告 JSON 每个种子约 60 KB，检查点约 5 KB
    storage::require_space(&dir, seeds.len() as u64 * (100_000 + chosen.len() as u64 * 20_000))?;
    let started = Instant::now();
    let result = pool.install(|| {
        run_batch(&config, &seeds, chosen, Some(&checkpoints), |line| eprintln!("{line}"))
    })?;
    let text = report::markdown(&result);
    storage::write_json(&dir.join("report.json"), &result)?;
    archive::write_atomic(&dir.join("report.md"), text.as_bytes())?;
    println!("{text}");
    println!("用时 {:.1} 秒，结果保存在 {}", started.elapsed().as_secs_f64(), dir.display());
    Ok(())
}

fn rayon_pool(jobs: usize) -> Result<rayon::ThreadPool> {
    rayon::ThreadPoolBuilder::new()
        .num_threads(jobs)
        .build()
        .map_err(|e| RuntimeError::Unavailable(e.to_string()))
}

fn verify(path: &Path) -> Result<()> {
    let v = run::verify(path)?;
    for w in &v.warnings {
        println!("注意：{w}");
    }
    println!("重演一致：{} 轮，{} 个检查点", v.rounds, v.checkpoints);
    if v.warnings.is_empty() {
        Ok(())
    } else {
        Err(RuntimeError::Archive("归档不完整，仅上述连续部分通过验证".into()))
    }
}

fn load_records(path: &Path) -> Result<(RunDir, Vec<Arc<RoundRecord>>)> {
    let dir = RunDir::open(path, false)?;
    let recovered = dir.recover()?;
    for w in &recovered.warnings {
        println!("注意：{w}");
    }
    let mut records = Vec::new();
    for segment in &recovered.segments {
        records.extend(dir.read_segment(segment)?);
    }
    Ok((dir, records))
}

fn trace(path: &Path, agent: Option<AgentId>, from: u64, min_relays: usize) -> Result<()> {
    let (dir, records) = load_records(path)?;
    let start = dir.manifest.start_round;
    let get = |round: u64| {
        Ok(round.checked_sub(start + 1).and_then(|i| records.get(i as usize)).cloned())
    };
    for record in records.iter().filter(|r| r.round >= from) {
        for event in &record.events {
            let EventKind::Consumed { agent: eater, .. } = event.kind else { continue };
            if agent.is_some_and(|a| a != eater) {
                continue;
            }
            if let Some(chain) = chain::trace_consumption(eater, record.round, get)?
                && chain.complete
                && chain.relays() >= min_relays
            {
                print_chain(&chain, &records, start);
                return Ok(());
            }
        }
    }
    println!("没有找到符合条件的消费");
    Ok(())
}

fn print_chain(chain: &Chain, records: &[Arc<RoundRecord>], start: u64) {
    println!(
        "居民 {} 第 {} 轮的消费，经过 {} 次中转：",
        chain.agent,
        chain.consumed_round,
        chain.relays()
    );
    for link in &chain.links {
        let record = &records[(link.round - start - 1) as usize];
        let choice = record
            .choices
            .iter()
            .find(|c| c.obs.agent == chain.agent)
            .expect("每轮都有全体居民的决策");
        let q = choice.q.map_or("无估值".into(), |[k, a]| format!("Q保留={k:.4} Q同意={a:.4}"));
        println!(
            "  第 {} 轮 {}：与 {} 交换，交出 {}，得到 {}｜{q}｜同意概率 {:.3}{}",
            link.round,
            link.event,
            link.partner,
            link.gave,
            link.got,
            choice.probabilities[1],
            if choice.explored { "｜探索" } else { "" }
        );
    }
}

fn journey(path: &Path, batch: BatchId) -> Result<()> {
    let (_, records) = load_records(path)?;
    let events = chain::journey(batch, records);
    if events.is_empty() {
        println!("记录范围内没有批次 {batch} 的转移");
    }
    for e in events {
        match e.kind {
            EventKind::Exchanged { agents: [a, b], given: [x, y] } => {
                println!("第 {} 轮 {}：{a} 交出 {x}，{b} 交出 {y}", e.round, e.id);
            }
            EventKind::Consumed { agent, item } => {
                println!("第 {} 轮 {}：{agent} 消费 {item}", e.round, e.id);
            }
            EventKind::Replenished { agent, item } => {
                println!("第 {} 轮 {}：{agent} 补货 {item}", e.round, e.id);
            }
            _ => {}
        }
    }
    Ok(())
}

/// 3.2 节轨迹。学习参数按 4.2 节固定为 α=0.1、γ=0.9、λ=0.8。
fn fixture(config: &Config) -> Result<()> {
    use emergence_runtime::core::{Detail, fixture::indirect_exchange};
    use emergence_runtime::sim::{Mode, Seeds};
    let mut config = config.clone();
    let p = &mut config.policy;
    (p.alpha, p.gamma_per_round, p.lambda) = (0.1, 0.9, 0.8);
    config.validate()?;
    let config = Arc::new(config);
    let scenario = config.scenario()?;
    let mut sim = Simulation::new(config.clone(), Seeds::same(0), Mode::training())?
        .with_script(indirect_exchange(&scenario));
    sim.set_detail(Detail::Entries);
    for _ in 0..3 {
        let r = sim.step()?;
        println!("第 {} 轮", r.round);
        for e in &r.events {
            match &e.kind {
                EventKind::Exchanged { agents: [a, b], given: [x, y] } => {
                    println!("  {a} 交出 {x} ⇄ {b} 交出 {y}");
                }
                EventKind::Consumed { agent, item } => println!("  {agent} 消费 {item}"),
                EventKind::Replenished { agent, item } => println!("  {agent} 补货 {item}"),
                _ => {}
            }
        }
        sim.world().audit().map_err(RuntimeError::Archive)?;
    }
    sim.prepare()?;
    let state = sim.snapshot()?;
    let a = scenario.agents[0].id;
    let (q, _) =
        state.policy.table(a).ok_or_else(|| RuntimeError::Unavailable("该策略没有 Q 表".into()))?;
    println!("第 3 轮更新后居民 {a} 的 Q（同意）：");
    for (own, shown) in [(0, 3), (3, 2), (2, 1)] {
        let value = q[(own * 4 + shown) * 2 + 1];
        println!("  持 {} 见 {}：{value:.5}", ItemKind(own as u8), ItemKind(shown as u8));
    }
    Ok(())
}
