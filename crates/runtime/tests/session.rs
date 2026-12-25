//! 交互会话：命令语义、CLI 与桌面路径对齐、分支与故障处理。

use emergence_runtime::config::{Config, LearningDetail};
use emergence_runtime::control::*;
use emergence_runtime::core::AgentId;
use emergence_runtime::history::{Inspection, Source};
use emergence_runtime::recorder::Recorder;
use emergence_runtime::run::{self, Change, RunSetup};
use emergence_runtime::sim::RoundRecord;
use emergence_runtime::storage::RunDir;
use emergence_runtime::writer::{Faults, LogWriter};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

fn config() -> Config {
    Config::parse(include_str!("../../../config/e01.toml")).unwrap()
}

fn start(c: &Config, root: &Path, faults: Faults) -> SessionHandle {
    SessionHandle::start(RunSetup::create(c, 0, root, false).unwrap(), faults).unwrap()
}

fn send(s: &SessionHandle, c: Command) -> Response {
    let id = c.id;
    s.submit(c).unwrap();
    loop {
        let r = s.wait_response(Duration::from_secs(20)).expect("会话应当响应");
        if r.command_id == id {
            return r;
        }
    }
}

fn call(s: &mut SessionHandle, op: Op) -> Response {
    let c = s.command(op);
    send(s, c)
}

fn ok(s: &mut SessionHandle, op: Op) -> u64 {
    let r = call(s, op);
    if let Outcome::Rejected(e) = r.outcome {
        panic!("{e}");
    }
    r.applied_round
}

fn rejected(s: &mut SessionHandle, op: Op) -> String {
    match call(s, op).outcome {
        Outcome::Rejected(e) => e,
        _ => panic!("应当拒绝"),
    }
}

fn inspect(s: &mut SessionHandle, round: u64, agent: u32) -> Arc<Inspection> {
    match call(s, Op::Inspect { round, agent: AgentId(agent) }).outcome {
        Outcome::Inspected(i) => i,
        Outcome::Rejected(e) => panic!("{e}"),
        _ => unreachable!(),
    }
}

fn fork(s: &mut SessionHandle, round: u64, change: Change) -> SessionHandle {
    match call(s, Op::Fork { round, change }).outcome {
        Outcome::Forked(f) => f.take().unwrap(),
        Outcome::Rejected(e) => panic!("{e}"),
        _ => unreachable!(),
    }
}

fn wait(what: &str, mut done: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(Instant::now() < end, "超时：{what}");
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn records(path: &Path) -> Vec<Arc<RoundRecord>> {
    let dir = RunDir::open(path, false).unwrap();
    let r = dir.recover().unwrap();
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    r.segments.iter().flat_map(|s| dir.read_segment(s).unwrap()).collect()
}

fn path(s: &SessionHandle) -> PathBuf {
    s.view().run.path.clone().into()
}

/// 9.9.2：CLI、桌面单步、桌面快进各 1,000 轮，逐轮一致。
#[test]
fn cli_step_and_fast_forward_agree() {
    let tmp = tempfile::tempdir().unwrap();
    let mut c = config();
    c.experiment.training_rounds = 1000;

    let setup = RunSetup::create(&c, 0, tmp.path(), false).unwrap();
    let cli = setup.dir.path.clone();
    let writer = LogWriter::spawn(setup.dir, setup.segments, Faults::default());
    let mut r = Recorder::new(setup.sim, writer, 100);
    (0..1000).for_each(|_| drop(r.step_blocking().unwrap()));
    let (sim, saved) = r.finish();
    saved.unwrap();

    let mut stepping = start(&c, tmp.path(), Faults::default());
    for i in 1..=1000 {
        assert_eq!(ok(&mut stepping, Op::Step(1)), i);
    }
    let mut fast = start(&c, tmp.path(), Faults::default());
    ok(&mut fast, Op::SetSpeed(Speed::Max));
    ok(&mut fast, Op::Resume);
    wait("快进到训练终点", || !fast.view().running);
    assert_eq!(fast.view().computed_round, 1000);

    let expected = records(&cli);
    for session in [stepping, fast] {
        let p = path(&session);
        drop(session);
        assert_eq!(records(&p), expected);
        let state = RunDir::open(&p, false).unwrap().recover().unwrap().checkpoints.pop().unwrap();
        // 第 1000 轮检查点包含策略、资格迹与待完成的更新
        assert_eq!(*state, sim.snapshot().unwrap());
    }
}

/// 9.9.3：第 137 轮零干预分支再跑 100 轮，与原世界一致，父运行不变。
#[test]
fn zero_intervention_fork_matches_parent() {
    let tmp = tempfile::tempdir().unwrap();
    let mut parent = start(&config(), tmp.path(), Faults::default());
    ok(&mut parent, Op::Step(137));
    ok(&mut parent, Op::Pause);
    let mut child = fork(&mut parent, 137, Change::None);
    assert_ne!((&child.run_id, child.generation), (&parent.run_id, parent.generation));
    ok(&mut child, Op::Step(100));
    assert_eq!(parent.view().computed_round, 137, "分支推进不影响父运行");
    ok(&mut parent, Op::Step(100));
    // 稍后从更早的历史位置分支也应重合
    let mut late = fork(&mut parent, 50, Change::None);
    ok(&mut late, Op::Step(187));

    let paths = [path(&parent), path(&child), path(&late)];
    drop((parent, child, late));
    let expected = records(&paths[0]);
    assert_eq!(records(&paths[1]), expected[137..]);
    assert_eq!(records(&paths[2]), expected[50..]);
    for p in paths {
        run::verify(&p).unwrap();
    }
}

#[test]
fn changed_forks_diverge_and_record_lineage() {
    let tmp = tempfile::tempdir().unwrap();
    let mut parent = start(&config(), tmp.path(), Faults::default());
    ok(&mut parent, Op::Step(300));
    ok(&mut parent, Op::Pause);
    for change in [
        Change::NoTraces,
        Change::NoExploration,
        Change::Freeze,
        Change::ReplaceWithRandom(AgentId(4)),
        Change::Alpha(0.3),
        Change::Gamma(0.0),
    ] {
        let label = change.label();
        let mut child = fork(&mut parent, 250, change.clone());
        let view = child.view();
        let branch = view.run.branch.as_ref().unwrap();
        assert_eq!((branch.round, &branch.change), (250, &label));
        assert_eq!(branch.parent, parent.run_id);
        ok(&mut child, Op::Step(150));
        let p = path(&child);
        drop(child);
        assert_eq!(run::verify(&p).unwrap().rounds, 150, "{label}");
        if change == Change::Freeze {
            assert!(records(&p).iter().all(|r| r.updates.is_empty()));
        }
    }
    let missing = Change::ReplaceWithRandom(AgentId(99));
    rejected(&mut parent, Op::Fork { round: 250, change: missing });
    rejected(&mut parent, Op::Fork { round: 301, change: Change::None });
}

#[test]
fn command_semantics() {
    let tmp = tempfile::tempdir().unwrap();
    let mut s = start(&config(), tmp.path(), Faults::default());
    // 重复编号返回原结果，不会再推进一次
    let step = s.command(Op::Step(1));
    assert_eq!(send(&s, step.clone()).applied_round, 1);
    assert_eq!(send(&s, step).applied_round, 1);
    assert_eq!(s.view().computed_round, 1);
    // 旧代次与其他运行的命令
    let mut stale = s.command(Op::Step(1));
    stale.generation += 1000;
    assert!(matches!(send(&s, stale).outcome, Outcome::Rejected(_)));

    ok(&mut s, Op::SetSpeed(Speed::Max));
    ok(&mut s, Op::Resume);
    assert!(rejected(&mut s, Op::Step(1)).contains("暂停"));
    rejected(&mut s, Op::Seek(Some(1)));
    // 暂停确认后不得再推进
    let at = ok(&mut s, Op::Pause);
    std::thread::sleep(Duration::from_millis(30));
    assert_eq!(s.view().computed_round, at);
    wait("暂停后落盘", || s.view().durable_round == at);

    ok(&mut s, Op::Step(30));
    ok(&mut s, Op::Seek(Some(at + 5)));
    let v = s.view();
    assert!(v.historical && v.displayed_round == at + 5 && v.computed_round == at + 30);
    assert_eq!(v.record.as_ref().unwrap().round, at + 5);
    assert_eq!(*v.held, v.record.as_ref().unwrap().held_after);
    rejected(&mut s, Op::Seek(Some(at + 31)));
    // 单步从最新状态继续，历史不会被覆盖
    assert_eq!(ok(&mut s, Op::Step(1)), at + 31);
    assert!(!s.view().historical);
    rejected(&mut s, Op::SetSpeed(Speed::Rate(0.0)));
    assert_eq!(ok(&mut s, Op::Stop), at + 31);
    wait("线程退出", || s.finished());
    assert_eq!(s.view().durable_round, at + 31);
}

/// 检查器数值来自真实记录；未保存明细时由重演补出相同结果并标明来源。
#[test]
fn inspection_recorded_and_replayed_agree() {
    let tmp = tempfile::tempdir().unwrap();
    let full = config();
    let mut lean = config();
    lean.recording.learning_detail = LearningDetail::Scalars;
    let (mut a, mut b) =
        (start(&full, tmp.path(), Faults::default()), start(&lean, tmp.path(), Faults::default()));
    ok(&mut a, Op::Step(900));
    ok(&mut b, Op::Step(900));
    ok(&mut a, Op::Pause);
    ok(&mut b, Op::Pause);
    let mut chains = 0;
    for round in (1..=900).step_by(29) {
        for agent in [0, 7] {
            let (x, y) = (inspect(&mut a, round, agent), inspect(&mut b, round, agent));
            assert_eq!((&x.choice, &x.table, &x.chain), (&y.choice, &y.table, &y.chain));
            assert_eq!(x.attribution, y.attribution);
            let q = &x.table.as_ref().unwrap().0;
            let s = x.choice.obs.state() * 2;
            assert_eq!(x.choice.q, Some([q[s], q[s + 1]]), "Q 表须是采样前的数值");
            if let (Some((u, from)), Some((w, again))) = (&x.update, &y.update) {
                assert_eq!((*from, *again), (Source::Recorded, Source::Replayed));
                assert_eq!(u, w);
                assert_eq!(x.attribution[0].delta, u.delta);
            }
            if let Some(chain) = &x.chain {
                chains += 1;
                assert!(chain.complete);
                assert!(chain.links.windows(2).all(|w| w[0].got == w[1].gave));
            }
        }
    }
    assert!(chains > 0);
    // 最新一轮的更新要等下一动作采样
    assert!(inspect(&mut a, 900, 0).update.is_none());
    rejected(&mut a, Op::Inspect { round: 901, agent: AgentId(0) });
    rejected(&mut a, Op::Inspect { round: 5, agent: AgentId(77) });
}

/// 写失败：暂停、报告、保留记录；重试后无缺口。
#[test]
fn write_failure_pauses_and_recovers() {
    let tmp = tempfile::tempdir().unwrap();
    let failures = Arc::new(AtomicU64::new(0));
    let faults = Faults { failures: failures.clone(), ..Default::default() };
    let mut s = start(&config(), tmp.path(), faults);
    ok(&mut s, Op::Step(150));
    ok(&mut s, Op::Pause);
    wait("首段落盘", || s.view().durable_round == 150);
    failures.store(2, Ordering::Release);
    ok(&mut s, Op::SetSpeed(Speed::Max));
    ok(&mut s, Op::Resume);
    wait("报告写入错误", || s.view().storage_error.is_some() && !s.view().running);
    let v = s.view();
    assert_eq!(v.durable_round, 150);
    assert!(v.computed_round > 150);
    assert!(rejected(&mut s, Op::Step(1)).contains("写入失败"));
    // 第一次重试仍失败，第二次成功
    ok(&mut s, Op::RetryStorage);
    wait("第二次失败", || failures.load(Ordering::Acquire) == 0);
    wait("重试成功", || {
        if s.view().storage_error.is_some() {
            ok(&mut s, Op::RetryStorage);
        }
        // 重试会先清除错误标记，只有新数据落盘才说明写入真的恢复
        s.view().storage_error.is_none() && s.view().durable_round > 150
    });
    let end = ok(&mut s, Op::Step(20));
    ok(&mut s, Op::Pause);
    wait("补齐落盘", || s.view().durable_round == end);
    let p = path(&s);
    drop(s);
    assert_eq!(run::verify(&p).unwrap().rounds, end);
}

/// 未解决的写入错误在停止时如实上报，磁盘停在最后可恢复位置。
#[test]
fn stop_with_unresolved_failure_reports_loss() {
    let tmp = tempfile::tempdir().unwrap();
    let failures = Arc::new(AtomicU64::new(0));
    let faults = Faults { failures: failures.clone(), ..Default::default() };
    let mut s = start(&config(), tmp.path(), faults);
    ok(&mut s, Op::Step(100));
    ok(&mut s, Op::Pause);
    wait("首段落盘", || s.view().durable_round == 100);
    failures.store(u64::MAX, Ordering::Release);
    ok(&mut s, Op::Step(40));
    assert!(rejected(&mut s, Op::Stop).contains("未能全部写入"));
    let p = path(&s);
    drop(s);
    assert_eq!(run::verify(&p).unwrap().rounds, 100);
}

/// 界面不读取回复时，快速切换居民也不会卡住或丢失暂停命令。
#[test]
fn rapid_selection_does_not_block_pause() {
    let tmp = tempfile::tempdir().unwrap();
    let mut s = start(&config(), tmp.path(), Faults::default());
    ok(&mut s, Op::Step(120));
    let mut sent = Vec::new();
    for i in 0..500u32 {
        let c = s.command(Op::Inspect { round: 1 + u64::from(i % 120), agent: AgentId(i % 12) });
        if s.submit(c.clone()).is_ok() {
            sent.push(c.id);
        }
    }
    assert!(sent.len() < 500, "有界队列应当拒绝多余请求");
    let pause = s.command(Op::Pause);
    let id = pause.id;
    s.submit(pause).unwrap();
    let mut answered = Vec::new();
    while !answered.contains(&id) {
        answered.push(s.wait_response(Duration::from_secs(20)).unwrap().command_id);
    }
    while let Some(r) = s.wait_response(Duration::from_millis(500)) {
        answered.push(r.command_id);
    }
    assert!(sent.iter().all(|id| answered.contains(id)), "已接受的请求都要有回复");
}
