use emergence_core::delivery::Delivery;
use emergence_core::division::Division;
use emergence_core::society::{Society, autarky};
use emergence_core::tabular::Environment;
use emergence_core::{AgentId, Detail};
use emergence_runtime::sim::{Mode, Seeds};
use emergence_runtime::study::sim::Sim;
use emergence_runtime::study::staged::StagedSim;
use emergence_runtime::study::{Simulation, Study, StudyConfig, batch, report, store};
use std::sync::Arc;

fn config(name: &str) -> StudyConfig {
    let path = format!("{}/../../config/{name}.toml", env!("CARGO_MANIFEST_DIR"));
    let mut c = StudyConfig::load(path.as_ref()).unwrap();
    let e = &mut c.experiment;
    (e.training_ticks, e.evaluation_ticks, e.evaluation_streams) = (600, 300, 2);
    c
}

fn sim<W: Environment + Study>(c: &StudyConfig, seed: u64) -> Sim<W> {
    let world = W::from_params(&c.world, 0).unwrap();
    let mut s =
        Sim::learner(Arc::new(c.clone()), world, Seeds::same(seed), Mode::training()).unwrap();
    s.detail = Detail::Scalars;
    s
}

fn resumes<W: Environment + Study>(name: &str) {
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
    let world = Division::from_params(&c.world, 0).unwrap();
    let mode = Mode::frozen(0.0);
    let mut s = Sim::transplant(&policy, Arc::new(c), world, Seeds::same(9), mode).unwrap();
    for _ in 0..100 {
        let r = s.step().unwrap();
        assert!(r.updates.is_empty() && r.picks.iter().all(|p| !p.explored));
    }
    assert!(s.policy().unwrap() == policy);
}

fn round_trip<W: Environment + Study<Sim = Sim<W>>>(name: &str) {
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
    factorial::<Society>("m5", 19);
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
    let world = Division::from_params(&c.world, 0).unwrap();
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
        Division::population(&Division::from_params(&config("e02").world, 0).unwrap())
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
        let world = Delivery::from_params(&c.world, 0).unwrap();
        let mode = Mode { replaced, ..Mode::frozen(0.0) };
        let mut s = Sim::learner(c.clone(), world, Seeds::same(1), mode).unwrap();
        s.substitute = substitute;
        (0..300).map(|_| s.step().unwrap()).collect::<Vec<_>>()
    };
    let selfish = Delivery::rules()[0];
    let a = AgentId(4);
    let records = run(vec![a], Some(selfish.support));
    let mine: Vec<_> = records.iter().flat_map(|r| &r.picks).filter(|p| p.cue.agent == a).collect();
    assert!(!mine.is_empty());
    for p in &mine {
        assert_eq!((selfish.support)(&p.cue), 1 << p.action);
        assert_eq!(p.probability, 1.0);
    }
    let others = records.iter().flat_map(|r| &r.picks).filter(|p| p.cue.agent != a);
    assert!(others.map(|p| p.q.len()).all(|n| n == 5));
    assert!(run(Vec::new(), Some(selfish.support)) == run(Vec::new(), None));
}

fn society(c: &StudyConfig, seed: u64) -> StagedSim<Society> {
    let world = Society::from_params(&c.world, seed).unwrap();
    let c = Arc::new(c.clone());
    let mut s = StagedSim::learner(c, world, Seeds::same(seed), Mode::training()).unwrap();
    s.keep_updates();
    s
}

#[test]
fn staged_run_resumes_exactly() {
    let c = config("m5");
    let mut a = society(&c, 3);
    (0..300).for_each(|_| drop(a.step().unwrap()));
    let mut b = StagedSim::restore(Arc::new(c), a.snapshot().unwrap()).unwrap();
    b.keep_updates();
    for _ in 0..300 {
        assert!(a.step().unwrap() == b.step().unwrap());
    }
    assert!(a.snapshot().unwrap() == b.snapshot().unwrap());
}

/// 每级概率与 ε 相符；探索对每个可行选项都有非零概率。
#[test]
fn staged_probabilities_cover_every_option() {
    let mut s = society(&config("m5"), 1);
    let mut deep = 0;
    for _ in 0..400 {
        let r = s.step().unwrap();
        for stage in r.plans.iter().flat_map(|p| &p.stages) {
            assert!(stage.options.len() > 1 && stage.options.len() == stage.q.len());
            let best = stage.q.iter().copied().fold(f32::MIN, f32::max);
            let ties = stage.q.iter().filter(|q| **q == best).count() as f64;
            let at = stage.options.iter().position(|o| *o == stage.choice).unwrap();
            let greedy = if stage.q[at] == best { (1.0 - r.epsilon) / ties } else { 0.0 };
            let expected = r.epsilon / stage.options.len() as f64 + greedy;
            assert!((stage.probability - expected).abs() < 1e-12 && expected > 0.0);
        }
        deep += r.plans.iter().filter(|p| p.stages.len() >= 5).count();
        for p in &r.plans {
            let product: f64 = p.stages.iter().map(|s| s.probability).product();
            assert_eq!(p.probability(), product);
        }
    }
    assert!(deep > 0, "应出现完整的分级报价");
}

/// 级间误差不含奖励与折扣；奖励只在下一时段的首次选择时入账一次。
#[test]
fn staged_errors_match_values_seen_at_choice() {
    let mut c = config("m5");
    // 关闭跨时段资格迹且步长极小时，估值几乎不变，误差可由记录直接复算
    c.policy.lambda = 0.0;
    c.policy.alpha = 1e-7;
    let gamma = c.gamma();
    let q0 = c.sarsa().q_init as f64;
    let mut s = society(&c, 2);
    let mut due = vec![None::<(f64, i32)>; 24];
    let mut checked = 0;
    for _ in 0..200 {
        let r = s.step().unwrap();
        let mut expected: Vec<(u32, f64)> = Vec::new();
        for p in &r.plans {
            let a = p.agent.0 as usize;
            for (k, _) in p.stages.iter().enumerate() {
                if k > 0 {
                    expected.push((p.agent.0, 0.0));
                } else if let Some((reward, elapsed)) = due[a] {
                    expected.push((p.agent.0, reward + gamma.powi(elapsed) * q0 - q0));
                }
            }
            if !p.stages.is_empty() {
                due[a] = Some((0.0, 0));
            }
        }
        for a in 0..24u32 {
            let want: Vec<f64> = expected.iter().filter(|e| e.0 == a).map(|e| e.1).collect();
            let got: Vec<f32> = r.errors.iter().filter(|e| e.0.0 == a).map(|e| e.1).collect();
            assert_eq!(want.len(), got.len());
            for (w, g) in want.iter().zip(got) {
                assert!((w - f64::from(g)).abs() < 2e-3, "{w} 与 {g}");
                checked += 1;
            }
        }
        for (d, reward) in due.iter_mut().zip(&r.rewards) {
            if let Some((sum, k)) = d {
                *sum += gamma.powi(*k) * reward;
                *k += 1;
            }
        }
    }
    assert!(checked > 5_000);
}

#[test]
fn society_archive_replays_and_detects_damage() {
    let dir = tempfile::tempdir().unwrap();
    let path = store::record::<Society>(&config("m5"), 2, 1500, 300, dir.path()).unwrap();
    assert_eq!(store::verify::<Society>(&path).unwrap(), (1800, 3));
    let records = store::load::<Society>(&path).unwrap();
    assert!(records[1500..].iter().all(|r| r.errors.is_empty() && r.epsilon == 0.0));
    assert!(records[..1500].iter().any(|r| !r.errors.is_empty()));
    assert!(!Society::story(&records, None).is_empty());
    let segment = path.join("checkpoints/0000001500.bin");
    let mut bytes = std::fs::read(&segment).unwrap();
    *bytes.last_mut().unwrap() ^= 1;
    std::fs::write(&segment, bytes).unwrap();
    assert!(store::verify::<Society>(&path).is_err());
}

/// 参照规则只作用于被替换的人，且冻结评估不改变参数。
#[test]
fn staged_substitute_affects_only_replaced_resident() {
    let c = Arc::new(config("m5"));
    let mut trained = society(&c, 1);
    (0..500).for_each(|_| drop(trained.step().unwrap()));
    let policy = trained.policy().unwrap();
    let world = Society::from_params(&c.world, 1).unwrap();
    let mode = Mode { replaced: vec![AgentId(4)], ..Mode::frozen(0.0) };
    let mut s = StagedSim::transplant(&policy, c, world, Seeds::same(9), mode).unwrap();
    s.substitute(Some(autarky));
    for _ in 0..200 {
        for p in s.step().unwrap().plans {
            assert!(p.stages.iter().all(|s| s.q.is_empty() == (p.agent == AgentId(4))));
        }
    }
    assert!(s.policy().unwrap() == policy);
}

/// 用手工成交核对来源归因：换来的食物算他人产品，12 时段内换回算倒手。
#[test]
fn society_observer_attributes_trades() {
    use emergence_core::society::{Proposal, Reply, SocietyEvent as Event, Terms};
    use emergence_runtime::study::Observer;
    use emergence_runtime::study::staged::StagedRecord;
    let mut world = Society::from_params(&config("m5").world, 0).unwrap();
    // 所有人始终相邻，按相遇打散时 23 个对象机会均等
    world.residents_mut().iter_mut().for_each(|r| r.pos = [0, 0]);
    let mut o = world.observer();
    let [a, b, c] = [0, 1, 2].map(AgentId);
    let gather = |agent, good| Event::Gathered { agent, good, count: 2, tool: false };
    let trade = |from, to, give, ask| Event::Answered {
        proposal: Proposal {
            from,
            to,
            terms: Some(Terms { give, give_count: 1, ask, ask_count: 1 }),
        },
        reply: Reply::Accepted,
        pos: [0, 0],
    };
    let script = [
        vec![gather(a, 0), gather(b, 1), gather(c, 2)],
        // 甲以食物换乙的木材，再把木材转给丙换石材；乙吃掉甲的食物，甲吃自己的
        vec![trade(a, b, 0, 1)],
        vec![trade(a, c, 1, 2), Event::Consumed { agent: b, good: 0 }],
        vec![Event::Consumed { agent: a, good: 0 }],
        // 丙把木材还给甲：倒手
        vec![trade(c, a, 1, 2)],
    ];
    for (events, tick) in script.into_iter().zip(1..) {
        let (plans, errors, rewards) = (Vec::new(), Vec::new(), vec![0.5; 24]);
        o.observe(&world, &StagedRecord { tick, epsilon: 0.0, plans, errors, rewards, events });
    }
    let measures = o.finish();
    let get = |name: &str| {
        let m = measures.iter().find(|m| m.name == name).unwrap();
        (m.sum, m.weight)
    };
    assert_eq!(get("他人产品消费占比"), (1.0, 2.0));
    // 六件交出物中，甲转出的木材、丙转出的木材是换来的；丙最后收回的石材也由甲转出
    assert_eq!(get("转手占比"), (3.0, 6.0));
    assert_eq!(get("倒手成交占比"), (1.0, 3.0));
    // 甲三笔中有两笔对丙，丙两笔都对甲：同一对象的有序对 2 + 2，全部有序对 6 + 2
    assert_eq!(get("两笔成交同一对象的概率"), (4.0, 8.0));
    assert!((get("按相遇打散的同一对象概率").0 - 8.0 / 23.0).abs() < 1e-12);
}
