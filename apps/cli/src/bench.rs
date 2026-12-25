//! 粗粒度性能测量。包含设备读回在内的整轮墙钟时间。

use emergence_runtime::config::{Config, LearningDetail};
use emergence_runtime::control::{Op, Outcome, SessionHandle, Speed};
use emergence_runtime::recorder::Recorder;
use emergence_runtime::run::RunSetup;
use emergence_runtime::sim::{Mode, Seeds, Simulation};
use emergence_runtime::storage::Build;
use emergence_runtime::study::{Simulation as _, Study, StudyConfig};
use emergence_runtime::writer::{Faults, LogWriter};
use emergence_runtime::{Result, RuntimeError, with_study};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

fn heading() {
    let b = Build::current();
    println!("构建 {} {} {}（{}）", b.version, b.source_digest, b.profile, b.target);
    println!("处理器 {}", cpu_name());
    if b.profile != "release" {
        println!("注意：这不是 release 构建，数值不能用于性能结论");
    }
}

/// E02、E03、M5 的训练吞吐，不写日志。
pub fn study(path: &Path, ticks: u64) -> Result<()> {
    heading();
    let config = StudyConfig::load(path)?;
    let (population, times) = with_study!(&config.world, W => {
        let world = <W as Study>::from_params(&config.world, 0)?;
        let mode = Mode::training();
        let mut sim =
            <W as Study>::Sim::learner(Arc::new(config.clone()), world, Seeds::same(0), mode)?;
        (sim.population(), measure(ticks, || sim.step().map(|_| ()))?)
    });
    print("训练，无日志", &times, population);
    if let Some(kb) = peak_memory_kb() {
        println!("峰值常驻内存 {:.1} MB", kb as f64 / 1024.0);
    }
    Ok(())
}

pub fn run(config: &Config, rounds: u64) -> Result<()> {
    heading();
    let agents = config.scenario()?.agents.len();

    let mut sim = Simulation::new(Arc::new(config.clone()), Seeds::same(0), Mode::training())?;
    let bare = measure(rounds, || sim.step().map(|_| ()))?;
    print("训练，无日志", &bare, agents);

    let scratch = std::env::temp_dir().join(format!("emergence-bench-{}", std::process::id()));
    let result = logged(config, rounds, agents, &scratch);
    // 目录由本进程创建，名称含进程号
    let _ = std::fs::remove_dir_all(&scratch);
    result?;
    if let Some(kb) = peak_memory_kb() {
        println!("峰值常驻内存 {:.1} MB", kb as f64 / 1024.0);
    }
    Ok(())
}

fn logged(config: &Config, rounds: u64, agents: usize, scratch: &Path) -> Result<()> {
    for detail in [LearningDetail::None, LearningDetail::Entries] {
        let mut config = config.clone();
        config.recording.learning_detail = detail;
        let setup = RunSetup::create(&config, 0, scratch, false)?;
        let path = setup.dir.path.clone();
        let writer = LogWriter::spawn(setup.dir, setup.segments, Faults::default());
        let interval = config.experiment.snapshot_interval_interactive;
        let mut recorder = Recorder::new(setup.sim, writer, interval);
        let started = Instant::now();
        let mut times = measure(rounds, || recorder.step_blocking().map(|_| ()))?;
        recorder.finish().1.map_err(RuntimeError::Unavailable)?;
        times.total = started.elapsed();
        print(&format!("训练，完整日志，学习明细 {detail:?}"), &times, agents);
        println!("    每轮 {:.0} 字节", directory_size(&path) as f64 / rounds as f64);
    }

    let mut session =
        SessionHandle::start(RunSetup::create(config, 1, scratch, false)?, Faults::default())?;
    let mut call = |op: Op| -> Result<Duration> {
        let started = Instant::now();
        let command = session.command(op);
        let id = command.id;
        session.submit(command).map_err(|_| RuntimeError::Unavailable("控制队列已满".into()))?;
        loop {
            let r = session
                .wait_response(Duration::from_secs(10))
                .ok_or_else(|| RuntimeError::Unavailable("会话无响应".into()))?;
            if r.command_id == id {
                if let Outcome::Rejected(e) = r.outcome {
                    return Err(RuntimeError::Unavailable(e));
                }
                return Ok(started.elapsed());
            }
        }
    };
    call(Op::SetSpeed(Speed::Max))?;
    let mut delays = Vec::new();
    for _ in 0..50 {
        call(Op::Resume)?;
        std::thread::sleep(Duration::from_millis(5));
        delays.push(call(Op::Pause)?);
    }
    delays.sort_unstable();
    println!("快进中暂停确认：中位 {:?}，最大 {:?}（50 次）", delays[25], delays[49]);
    Ok(())
}

struct Timing {
    total: Duration,
    /// 升序的单轮耗时。
    each: Vec<Duration>,
}

fn measure(rounds: u64, mut step: impl FnMut() -> Result<()>) -> Result<Timing> {
    let started = Instant::now();
    let mut each = Vec::with_capacity(rounds as usize);
    for _ in 0..rounds {
        let t = Instant::now();
        step()?;
        each.push(t.elapsed());
    }
    let total = started.elapsed();
    each.sort_unstable();
    Ok(Timing { total, each })
}

fn print(name: &str, t: &Timing, agents: usize) {
    let n = t.each.len();
    if n == 0 {
        return println!("{name}：无样本");
    }
    let rate = n as f64 / t.total.as_secs_f64();
    let at = |q: f64| t.each[((n - 1) as f64 * q) as usize];
    println!(
        "{name}：{rate:.0} 轮/秒，{:.0} 次居民决策/秒；单轮 p50 {:?} p95 {:?} p99 {:?}",
        rate * agents as f64,
        at(0.5),
        at(0.95),
        at(0.99)
    );
}

fn directory_size(path: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(path) else { return 0 };
    entries
        .flatten()
        .map(|e| {
            let p: PathBuf = e.path();
            if p.is_dir() { directory_size(&p) } else { e.metadata().map_or(0, |m| m.len()) }
        })
        .sum()
}

fn cpu_name() -> String {
    std::fs::read_to_string("/proc/cpuinfo")
        .ok()
        .and_then(|t| {
            let line = t.lines().find(|l| l.starts_with("model name"))?;
            Some(line.split(':').nth(1)?.trim().to_owned())
        })
        .unwrap_or_else(|| "未知".into())
}

fn peak_memory_kb() -> Option<u64> {
    let text = std::fs::read_to_string("/proc/self/status").ok()?;
    text.lines().find(|l| l.starts_with("VmHWM"))?.split_whitespace().nth(1)?.parse().ok()
}
