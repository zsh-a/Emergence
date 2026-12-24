//! 推进、学习时序、信息隔离与指标口径。

use emergence_runtime::config::Config;
use emergence_runtime::core::*;
use emergence_runtime::experiment::{Ablation, Difference, run_batch};
use emergence_runtime::metrics::{Collector, Metrics};
use emergence_runtime::sim::{Mode, RoundRecord, Seeds, Simulation};
use std::sync::Arc;

const E01: &str = include_str!("../../../config/e01.toml");
const DIRECT: &str = include_str!("../../../config/e01_direct.toml");

fn config() -> Config {
    Config::parse(E01).unwrap()
}

fn training(config: &Config, seed: u64) -> Simulation {
    Simulation::new(Arc::new(config.clone()), Seeds::same(seed), Mode::training()).unwrap()
}

fn run(sim: &mut Simulation, rounds: u64) -> Vec<RoundRecord> {
    (0..rounds).map(|_| sim.step().unwrap()).collect()
}

#[test]
fn config_rejects_mistakes() {
    for (from, to) in [
        ("alpha = 0.10", "alpha = 0.0"),
        ("alpha = 0.10", "alpah = 0.10"),
        ("inventory_capacity = 1", "inventory_capacity = 2"),
        ("auto_consume = true", "auto_consume = false"),
        ("groups = 4", "groups = 3"),
        ("backend = \"ndarray\"", "backend = \"tpu\""),
        ("[0, 1, 2, 3, 4]", "[0, 100]"),
        ("epsilon_start = 0.30", "epsilon_start = 1.5"),
        ("chain_window = 20", "chain_window = 0"),
    ] {
        assert!(E01.contains(from));
        assert!(Config::parse(&E01.replace(from, to)).is_err(), "{to}");
    }
}

#[test]
fn epsilon_decays_linearly_then_holds() {
    let c = config();
    assert_eq!(c.epsilon(1), 0.30);
    assert!((c.epsilon(7501) - 0.175).abs() < 1e-12);
    assert_eq!(c.epsilon(15001), 0.05);
    assert_eq!(c.epsilon(1_000_000), 0.05);
}

/// 整个运行时跑通手工轨迹：第三轮的消费更新了第一轮的动作。
#[test]
fn scripted_trajectory_updates_first_action() {
    let mut c = config();
    (c.policy.alpha, c.policy.gamma_per_round, c.policy.lambda) = (0.1, 0.9, 0.8);
    let script = fixture::indirect_exchange(&c.scenario().unwrap());
    let mut sim = training(&c, 0).with_script(script);
    sim.set_detail(Detail::Entries);
    run(&mut sim, 3);
    let before = sim.snapshot().unwrap();
    assert!(before.has_pending_update());
    assert!(before.policy.table(AgentId(0)).unwrap().0.iter().all(|v| *v == 0.0));
    let record = sim.step().unwrap();
    let state = sim.snapshot().unwrap();
    let q = state.policy.table(AgentId(0)).unwrap().0;
    for (own, shown, expected) in [(0, 3, 0.05184), (3, 2, 0.072), (2, 1, 0.1)] {
        let value = f64::from(q[(own * 4 + shown) * 2 + 1]);
        assert!((value - expected).abs() <= 1e-6, "{value}");
    }
    let update = record.updates.iter().find(|u| u.agent == AgentId(0)).unwrap();
    assert_eq!(update.reward, 1.0);
    assert_eq!(update.entries.as_ref().unwrap().len(), 3);
}

#[test]
fn same_seed_same_events_different_seed_differs() {
    let c = config();
    let a = run(&mut training(&c, 7), 300);
    assert_eq!(a, run(&mut training(&c, 7), 300));
    assert_ne!(a, run(&mut training(&c, 8), 300));
}

/// 记录级别只影响日志，不影响轨迹。
#[test]
fn recording_detail_does_not_change_trajectory() {
    let c = config();
    let plain = run(&mut training(&c, 3), 200);
    let mut sim = training(&c, 3);
    sim.set_detail(Detail::Entries);
    for (a, b) in plain.iter().zip(run(&mut sim, 200)) {
        assert_eq!((&a.events, &a.choices), (&b.events, &b.choices));
    }
}

/// 提前采样（训练截断）不改变继续运行的结果。
#[test]
fn prepare_is_idempotent() {
    let c = config();
    let (mut a, mut b) = (training(&c, 1), training(&c, 1));
    for _ in 0..100 {
        b.prepare().unwrap();
        b.prepare().unwrap();
        assert_eq!(a.step().unwrap(), b.step().unwrap());
    }
    assert_eq!(a.snapshot().unwrap(), b.snapshot().unwrap());
}

/// 任意边界恢复后逐轮一致，包括已采样未执行的动作与待完成的更新。
#[test]
fn restore_at_any_boundary() {
    let c = config();
    let mut original = training(&c, 5);
    run(&mut original, 37);
    let after_settle = original.snapshot().unwrap();
    original.prepare().unwrap();
    let after_sampling = original.snapshot().unwrap();
    let expected = run(&mut original, 60);
    for state in [after_settle, after_sampling] {
        let mut copy = Simulation::restore(Arc::new(c.clone()), &state).unwrap();
        assert_eq!(run(&mut copy, 60), expected);
        assert_eq!(copy.snapshot().unwrap(), original.snapshot().unwrap());
    }
}

/// 冻结评估不改参数，关闭探索。
#[test]
fn frozen_evaluation_changes_nothing() {
    let c = config();
    let mut sim = training(&c, 2);
    run(&mut sim, 500);
    let before = sim.snapshot().unwrap();
    let mut eval = sim.fresh_world(Seeds::same(99), Mode::frozen(0.0)).unwrap();
    for r in run(&mut eval, 300) {
        assert!(r.updates.is_empty());
        assert!(r.choices.iter().all(|c| !c.explored));
    }
    let after = eval.snapshot().unwrap();
    assert_eq!(after.policy, before.policy);
    assert!(!after.has_pending_update());
    assert_eq!(sim.snapshot().unwrap(), before);
}

/// 改变不可见居民的策略，在相遇之前不影响其他人的选择。
#[test]
fn choices_depend_only_on_local_information() {
    let c = config();
    let mut normal = training(&c, 4);
    let mode = Mode { replaced: vec![AgentId(11)], ..Mode::training() };
    let mut altered = Simulation::new(Arc::new(c.clone()), Seeds::same(4), mode).unwrap();
    // 受影响的居民集合只能沿接触传播
    let mut touched = [false; 12];
    touched[11] = true;
    let mut untouched_rounds = 0;
    for _ in 0..12 {
        let (a, b) = (normal.step().unwrap(), altered.step().unwrap());
        assert_eq!(a.pairs, b.pairs);
        for &[x, y] in &a.pairs {
            let t = touched[x] || touched[y];
            (touched[x], touched[y]) = (t, t);
        }
        for i in (0..12).filter(|&i| !touched[i]) {
            assert_eq!(a.choices[i], b.choices[i]);
            untouched_rounds += 1;
        }
    }
    assert!(untouched_rounds > 10);
}

/// 置换品类编号后，整个社会的轨迹只差一次重命名。
#[test]
fn item_labels_carry_no_meaning() {
    let base = config();
    let permuted = Ablation::RelabeledItems.apply(&base);
    let map = permuted.world.item_permutation;
    let (a, b) = (run(&mut training(&base, 6), 1500), run(&mut training(&permuted, 6), 1500));
    for (x, y) in a.iter().zip(&b) {
        assert!(x.choices.iter().zip(&y.choices).all(|(p, q)| p.action == q.action));
        let renamed: Vec<u8> = x.held_after.iter().map(|i| map[i.kind.index()]).collect();
        assert_eq!(renamed, y.held_after.iter().map(|i| i.kind.0).collect::<Vec<_>>());
    }
}

fn collect(records: &[RoundRecord], windows: &[u64]) -> Metrics {
    let mut c = Collector::new(&config().scenario().unwrap().agents, windows);
    records.iter().for_each(|r| c.observe(r));
    c.finish()
}

#[test]
fn metrics_on_scripted_trajectory() {
    let c = config();
    let script = fixture::indirect_exchange(&c.scenario().unwrap());
    let mut frozen =
        Simulation::new(Arc::new(c.clone()), Seeds::same(0), Mode::frozen(0.0)).unwrap();
    frozen = frozen.with_script(script);
    let records = run(&mut frozen, 3);
    let m = collect(&records, &[1, 2]);
    // D、C、B、A 各消费一次
    assert_eq!((m.consumption.hits, m.consumption.total), (4, 36));
    assert_eq!(m.exchanges, 3);
    // A 两次中转：第 1 轮取得距记录结束 2 轮，第 2 轮取得距结束 1 轮
    let one = m.relay[0];
    assert_eq!((one.effective.hits, one.effective.total, one.censored), (1, 2, 0));
    let two = m.relay[1];
    assert_eq!((two.effective.hits, two.effective.total, two.censored), (1, 1, 1));
    // G3、G2 各被 A 转手一次
    assert_eq!((m.media[3].passes, m.media[2].passes), (1, 1));
    assert_eq!(m.media[3].mean_holding, Some(1.0));
}

#[test]
fn empty_denominators_are_not_zero() {
    let m = collect(&[], &[20]);
    assert_eq!(m.consumption.value(), None);
    assert_eq!(m.relay[0].effective.value(), None);
    assert_eq!(m.relay_acceptance.text(), "无样本");
}

#[test]
fn paired_difference_statistics() {
    let clear: Vec<_> = (0..20).map(|i| (1.0 + f64::from(i) * 0.01, 0.0)).collect();
    let d = Difference::paired(&clear, 0);
    let [low, high] = d.interval.unwrap();
    assert!(low > 0.9 && low < d.mean && d.mean < high);
    let mixed: Vec<_> = (0..20).map(|i| (if i % 2 == 0 { 1.0 } else { -1.0 }, 0.0)).collect();
    assert_eq!(Difference::paired(&mixed, 0).verdict(), "区间跨零，证据不足");
    assert_eq!(Difference::paired(&clear[..1], 0).interval, None);
}

/// 短视基线在循环场景停摆，在直接互补场景能交易。
#[test]
fn myopic_stalls_in_cycle_but_not_in_direct() {
    let go = |text: &str| {
        let mut c = Config::parse(text).unwrap();
        c.policy.kind = emergence_learning::PolicyKind::Myopic;
        let mut sim = Simulation::new(Arc::new(c), Seeds::same(0), Mode::frozen(0.0)).unwrap();
        run(&mut sim, 300)
            .iter()
            .flat_map(|r| &r.events)
            .filter(|e| matches!(e.kind, EventKind::Consumed { .. }))
            .count()
    };
    assert_eq!(go(E01), 0);
    assert!(go(DIRECT) > 100);
}

/// 批跑结果与线程数、完成顺序无关。
#[test]
fn batch_is_deterministic_across_thread_counts() {
    let mut c = config();
    c.experiment.training_rounds = 400;
    c.experiment.evaluation_rounds = 100;
    c.experiment.evaluation_streams = 2;
    let go = |threads| {
        let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).build().unwrap();
        pool.install(|| run_batch(&c, &[3, 1, 2], &[Ablation::NoTraces], None, |_| {})).unwrap()
    };
    let (one, many) = (go(1), go(4));
    assert_eq!(one, many);
    assert_eq!(one.seeds.iter().map(|s| s.seed).collect::<Vec<_>>(), [3, 1, 2]);
}
