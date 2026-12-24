//! 落盘、恢复、损坏处理与重演验证。

use emergence_runtime::config::{Config, LearningDetail};
use emergence_runtime::recorder::Recorder;
use emergence_runtime::run::{self, RunSetup};
use emergence_runtime::sim::Simulation;
use emergence_runtime::storage::{RunDir, estimate_log_bytes};
use emergence_runtime::writer::{Faults, LogWriter};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

fn config() -> Config {
    Config::parse(include_str!("../../../config/e01.toml")).unwrap()
}

fn record(setup: RunSetup, rounds: u64, faults: Faults) -> (Simulation, Result<u64, String>) {
    let writer = LogWriter::spawn(setup.dir, setup.segments, faults);
    let mut r = Recorder::new(setup.sim, writer, 100);
    for _ in 0..rounds {
        r.step_blocking().unwrap();
    }
    r.finish()
}

fn make(root: &Path, rounds: u64) -> (PathBuf, Simulation) {
    let setup = RunSetup::create(&config(), 0, root, false).unwrap();
    let path = setup.dir.path.clone();
    let (sim, saved) = record(setup, rounds, Faults::default());
    assert_eq!(saved.unwrap(), rounds);
    (path, sim)
}

#[test]
fn recorded_run_replays_exactly() {
    let tmp = tempfile::tempdir().unwrap();
    let (path, _) = make(tmp.path(), 350);
    let v = run::verify(&path).unwrap();
    assert_eq!((v.rounds, v.checkpoints, v.warnings.len()), (350, 4, 0));
}

/// 关闭后继续，与一口气运行的结果完全相同。
#[test]
fn reopened_run_continues_identically() {
    let tmp = tempfile::tempdir().unwrap();
    let (whole, expected) = make(tmp.path(), 350);
    let (path, _) = make(tmp.path(), 137);
    let setup = RunSetup::open(&path).unwrap();
    assert!(setup.read_only.is_none() && setup.warnings.is_empty());
    assert_eq!((setup.sim.round(), setup.tallies.len()), (137, 137));
    let (sim, saved) = record(setup, 213, Faults::default());
    assert_eq!(saved.unwrap(), 350);
    assert_eq!(sim.snapshot().unwrap(), expected.snapshot().unwrap());
    let all = |p: &Path| {
        let dir = RunDir::open(p, false).unwrap();
        let segments = dir.recover().unwrap().segments;
        segments.iter().flat_map(|s| dir.read_segment(s).unwrap()).collect::<Vec<_>>()
    };
    assert_eq!(all(&path), all(&whole));
    assert_eq!(run::verify(&path).unwrap().rounds, 350);
}

#[test]
fn damaged_segment_keeps_verified_prefix_and_original_file() {
    let tmp = tempfile::tempdir().unwrap();
    let (path, _) = make(tmp.path(), 300);
    let victim = path.join("events/seg-0000000101.bin");
    let mut bytes = fs::read(&victim).unwrap();
    let middle = bytes.len() / 2;
    bytes[middle] ^= 0xff;
    fs::write(&victim, &bytes).unwrap();

    // 只读验证不改动任何文件
    let v = run::verify(&path).unwrap();
    assert_eq!(v.rounds, 100);
    assert!(!v.warnings.is_empty());
    assert_eq!(fs::read(&victim).unwrap(), bytes);

    let setup = RunSetup::open(&path).unwrap();
    assert_eq!(setup.sim.round(), 100);
    assert_eq!(fs::read(path.join("events/seg-0000000101.bin.damaged")).unwrap(), bytes);
    let (_, saved) = record(setup, 50, Faults::default());
    assert_eq!(saved.unwrap(), 150);
}

#[test]
fn torn_index_line_is_ignored() {
    let tmp = tempfile::tempdir().unwrap();
    let (path, _) = make(tmp.path(), 300);
    let index = path.join("events/index.txt");
    let text = fs::read_to_string(&index).unwrap();
    fs::write(&index, &text[..text.len() - 6]).unwrap();
    let v = run::verify(&path).unwrap();
    assert_eq!(v.rounds, 200);
    assert_eq!(RunSetup::open(&path).unwrap().sim.round(), 200);
}

#[test]
fn incompatible_archives_are_refused_with_reason() {
    let tmp = tempfile::tempdir().unwrap();
    let (path, _) = make(tmp.path(), 100);
    let manifest = path.join("manifest.toml");
    let text = fs::read_to_string(&manifest).unwrap();
    for (from, to) in [("format = 1", "format = 9"), ("chacha8", "mt19937")] {
        assert!(text.contains(from));
        fs::write(&manifest, text.replace(from, to)).unwrap();
        assert!(RunDir::open(&path, false).is_err(), "{to}");
    }
    fs::write(&manifest, &text).unwrap();
    fs::remove_file(path.join("checkpoints/ckpt-0000000000.bin")).unwrap();
    assert!(run::verify(&path).is_err());
}

#[test]
fn second_writer_is_locked_out() {
    let tmp = tempfile::tempdir().unwrap();
    let (path, _) = make(tmp.path(), 100);
    let first = RunSetup::open(&path).unwrap();
    assert!(RunSetup::open(&path).is_err());
    assert!(RunDir::open(&path, false).is_ok(), "只读查看不受影响");
    drop(first);
    assert!(RunSetup::open(&path).is_ok());
}

/// 写入很慢时只限速，不丢记录。
#[test]
fn slow_disk_applies_backpressure_without_loss() {
    let tmp = tempfile::tempdir().unwrap();
    let setup = RunSetup::create(&config(), 0, tmp.path(), false).unwrap();
    let path = setup.dir.path.clone();
    let faults = Faults { delay: Duration::from_millis(20), ..Default::default() };
    let (_, saved) = record(setup, 1200, faults);
    assert_eq!(saved.unwrap(), 1200);
    assert_eq!(run::verify(&path).unwrap().rounds, 1200);
}

#[test]
fn log_estimate_is_an_upper_bound() {
    for detail in [LearningDetail::None, LearningDetail::Scalars, LearningDetail::Entries] {
        let tmp = tempfile::tempdir().unwrap();
        let mut c = config();
        c.recording.learning_detail = detail;
        let setup = RunSetup::create(&c, 0, tmp.path(), false).unwrap();
        let path = setup.dir.path.clone();
        record(setup, 1000, Faults::default()).1.unwrap();
        let size: u64 = ["events", "checkpoints"]
            .iter()
            .flat_map(|d| fs::read_dir(path.join(d)).unwrap())
            .map(|e| e.unwrap().metadata().unwrap().len())
            .sum();
        let estimate = estimate_log_bytes(&c, 1000);
        assert!(
            size <= estimate && estimate < size * 3,
            "{detail:?}: 实际 {size}，估计 {estimate}"
        );
        assert_eq!(run::verify(&path).unwrap().rounds, 1000);
    }
}
