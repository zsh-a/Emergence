use emergence_core::delivery::Delivery;
use emergence_core::division::Division;
use emergence_core::tabular::Environment;
use emergence_core::{AgentId, Detail};
use emergence_runtime::sim::{Mode, Seeds};
use emergence_runtime::study::sim::Sim;
use emergence_runtime::study::{Study, StudyConfig, batch, report, store};
use std::sync::Arc;

fn config(name: &str) -> StudyConfig {
    let path = format!("{}/../../config/{name}.toml", env!("CARGO_MANIFEST_DIR"));
    let mut c = StudyConfig::load(path.as_ref()).unwrap();
    let e = &mut c.experiment;
    (e.training_ticks, e.evaluation_ticks, e.evaluation_streams) = (600, 300, 2);
    c
}

fn sim<W: Study>(c: &StudyConfig, seed: u64) -> Sim<W> {
    let world = W::from_params(&c.world).unwrap();
    let mut s =
        Sim::learner(Arc::new(c.clone()), world, Seeds::same(seed), Mode::training()).unwrap();
    s.detail = Detail::Scalars;
    s
}

fn resumes<W: Study>(name: &str) {
    let c = config(name);
    let mut original = sim::<W>(&c, 3);
    // 不落在周期边界，保证有跨时段的待完成更新
    for _ in 0..200 {
        original.step().unwrap();
    }
    let mut branch = Sim::restore(Arc::new(c), original.snapshot().unwrap()).unwrap();
    branch.detail = Detail::Scalars;
    for _ in 0..200 {
        let (a, b) = (original.step().unwrap(), branch.step().unwrap());
        assert!(a == b, "第 {} 时段不一致", a.tick);
    }
    assert!(original.snapshot().unwrap() == branch.snapshot().unwrap());
}

#[test]
fn resumed_run_matches_original() {
    resumes::<Division>("e02");
    resumes::<Delivery>("e03");
}

/// 每人的奖励在决策间隔内按时折扣累计，恰好入账一次。
#[test]
fn delayed_reward_is_credited_once() {
    let c = config("e03");
    let gamma = c.gamma();
    let mut s = sim::<Delivery>(&c, 1);
    let mut open: Vec<Option<(f64, i32)>> = vec![None; 12];
    let mut long = 0;
    for _ in 0..600 {
        let r = s.step().unwrap();
        for u in &r.updates {
            let (sum, d) = open[u.agent.0 as usize].take().unwrap();
            assert!((f64::from(u.reward) - sum).abs() < 1e-6);
            assert!((f64::from(u.discount) - gamma.powi(d)).abs() < 1e-6);
            long += u32::from(d > 1);
        }
        for p in &r.picks {
            open[p.cue.agent.0 as usize] = Some((0.0, 0));
        }
        for (o, reward) in open.iter_mut().zip(&r.rewards) {
            if let Some((sum, d)) = o {
                *sum += gamma.powi(*d) * reward;
                *d += 1;
            }
        }
    }
    assert!(long > 100);
}

#[test]
fn frozen_policy_does_not_change() {
    let c = config("e02");
    let trained = batch::train::<Division>(&Arc::new(c.clone()), 0).unwrap();
    let policy = trained.policy().unwrap();
    let world = Division::from_params(&c.world).unwrap();
    let mode = Mode::frozen(0.0);
    let mut s = Sim::transplant(&policy, Arc::new(c), world, Seeds::same(9), mode).unwrap();
    for _ in 0..100 {
        let r = s.step().unwrap();
        assert!(r.updates.is_empty() && r.picks.iter().all(|p| !p.explored));
    }
    assert!(s.policy().unwrap() == policy);
}

fn round_trip<W: Study>(name: &str) {
    let dir = tempfile::tempdir().unwrap();
    let path = store::record::<W>(&config(name), 2, 1500, 300, dir.path()).unwrap();
    assert!(store::is_study(&path));
    // 段边界：1200、训练终点 1500、末尾 1800
    assert_eq!(store::verify::<W>(&path).unwrap(), (1800, 3));
    let records = store::load::<W>(&path).unwrap();
    assert_eq!(records.len(), 1800);
    assert!(records[1500..].iter().all(|r| r.updates.is_empty() && r.epsilon == 0.0));
    assert!(!W::story(&records, None).is_empty());

    let segment = path.join("events/0000001500.bin");
    let mut bytes = std::fs::read(&segment).unwrap();
    *bytes.last_mut().unwrap() ^= 1;
    std::fs::write(&segment, bytes).unwrap();
    assert!(store::verify::<W>(&path).is_err());
    assert!(store::load::<W>(&path).is_err());
}

#[test]
fn archive_replays_and_detects_damage() {
    round_trip::<Division>("e02");
    round_trip::<Delivery>("e03");
}

fn factorial<W: Study>(name: &str, conditions: usize) {
    let mut c = config(name);
    c.experiment.training_ticks = 60;
    c.experiment.evaluation_ticks = 60;
    let plan = W::plan(&c);
    assert_eq!(plan.conditions.len(), conditions);
    for (i, a) in plan.conditions.iter().enumerate() {
        for b in &plan.conditions[..i] {
            assert!(a.key != b.key && a.config != b.config, "{} 与 {} 重复", a.key, b.key);
        }
    }
    let r = batch::run::<W>(&c, &[1, 2], true, |_| {}).unwrap();
    // 条件 + 继续运行 + 随机 + 参照规则
    assert_eq!(r.series.len(), conditions + 2 + W::rules().len());
    assert!(r.series.iter().all(|s| s.seeds.len() == 2));
    let again = batch::run::<W>(&c, &[1, 2], true, |_| {}).unwrap();
    assert!(r == again, "并行调度不应影响结果");
    assert!(report::markdown(&r).contains("配对差值"));
}

#[test]
fn factorial_conditions_are_distinct_and_deterministic() {
    factorial::<Division>("e02", 19);
    factorial::<Delivery>("e03", 9);
}

/// 没有样本的指标没有值，不填零。
#[test]
fn empty_denominators_have_no_value() {
    let c = config("e03");
    let r = batch::run::<Delivery>(&c, &[1], false, |_| {}).unwrap();
    let selfish = r.series.iter().find(|s| s.key == "selfish").unwrap();
    assert_eq!(selfish.mean("委托率"), (Some(0.0), 1));
    assert_eq!(selfish.mean("平均返还"), (None, 0));
    assert_eq!(selfish.mean("每周期效用"), (Some(0.5), 1));
}

/// 替换一人只改变这一个人的行：其余人的策略与随机流不变。
#[test]
fn replaced_resident_neither_learns_nor_uses_values() {
    let c = config("e02");
    let world = Division::from_params(&c.world).unwrap();
    let mode = Mode { replaced: vec![AgentId(4)], ..Mode::frozen(0.0) };
    let mut a = Sim::learner(Arc::new(c.clone()), world.clone(), Seeds::same(1), mode).unwrap();
    let mut b = Sim::learner(Arc::new(c), world, Seeds::same(1), Mode::frozen(0.0)).unwrap();
    let (a, b) = (a.step().unwrap(), b.step().unwrap());
    assert!(a.picks[4].q.is_empty());
    for (i, (x, y)) in a.picks.iter().zip(&b.picks).enumerate().filter(|(i, _)| *i != 4) {
        assert_eq!(x, y, "居民 {i}");
    }
    assert_eq!(
        a.picks.len(),
        Division::population(&Division::from_params(&config("e02").world).unwrap())
    );
}

/// 随机选择不区分候选人是否刚委托过自己；两组分母合起来是全部候选机会。
#[test]
fn turn_taking_is_neutral_for_random_play() {
    let mut c = config("e03");
    (c.experiment.evaluation_ticks, c.experiment.evaluation_streams) = (30_000, 1);
    c.experiment.training_ticks = 1;
    let r = batch::run::<Delivery>(&c, &[1], false, |_| {}).unwrap();
    let random = r.series.iter().find(|s| s.key == "random").unwrap();
    let rate = |name| random.mean(name).0.unwrap();
    let (just, other) = (rate("刚委托过我的候选人选中率"), rate("其他候选人选中率"));
    assert!((just - 0.4).abs() < 0.02 && (other - 0.4).abs() < 0.02, "{just} {other}");
}

/// 把一名居民换成它本来就在使用的规则，结果不变；只有被替换者改用规则。
#[test]
fn substitute_rule_applies_to_replaced_resident_only() {
    let c = Arc::new(config("e03"));
    let run = |replaced: Vec<AgentId>, substitute| {
        let world = Delivery::from_params(&c.world).unwrap();
        let mode = Mode { replaced, ..Mode::frozen(0.0) };
        let mut s = Sim::learner(c.clone(), world, Seeds::same(1), mode).unwrap();
        s.substitute = substitute;
        (0..300).map(|_| s.step().unwrap()).collect::<Vec<_>>()
    };
    let selfish = Delivery::rules()[0];
    let a = AgentId(4);
    let records = run(vec![a], Some(selfish));
    let mine: Vec<_> = records.iter().flat_map(|r| &r.picks).filter(|p| p.cue.agent == a).collect();
    assert!(!mine.is_empty());
    for p in &mine {
        assert_eq!((selfish.support)(&p.cue), 1 << p.action);
        assert_eq!(p.probability, 1.0);
    }
    let others = records.iter().flat_map(|r| &r.picks).filter(|p| p.cue.agent != a);
    assert!(others.map(|p| p.q.len()).all(|n| n == 5));
    assert!(run(Vec::new(), Some(selfish)) == run(Vec::new(), None));
}
