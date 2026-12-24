use emergence_core::*;
use emergence_learning::*;

const CFG: SarsaConfig = SarsaConfig { alpha: 0.1, lambda: 0.8, q_init: 0.0 };

fn ids(n: u32) -> Vec<AgentId> {
    (0..n).map(AgentId).collect()
}

fn obs(agent: u32, own: u8, shown: u8) -> LocalObservation {
    LocalObservation {
        agent: AgentId(agent),
        supply: ItemKind(0),
        target: ItemKind(1),
        own: ItemKind(own),
        shown: ItemKind(shown),
    }
}

fn step(agent: u32, own: u8, shown: u8, action: Action, reward: f32) -> LocalTransition {
    LocalTransition {
        obs: obs(agent, own, shown),
        action,
        reward,
        discount: 0.9,
        trace_discount: 0.9,
    }
}

fn chosen(t: &LocalTransition) -> Choice {
    Choice {
        obs: t.obs,
        action: t.action,
        q: None,
        probabilities: [0.5; 2],
        explored: false,
        tied: false,
    }
}

/// 3.2 节中居民 A 的三次选择。
fn trajectory(agent: u32) -> [LocalTransition; 3] {
    [
        step(agent, 0, 3, Action::Accept, 0.0),
        step(agent, 3, 2, Action::Accept, 0.0),
        step(agent, 2, 1, Action::Accept, 1.0),
    ]
}

fn table(p: &dyn BatchPolicy, agent: u32) -> (Vec<f32>, Vec<f32>) {
    let s = p.snapshot().unwrap();
    let (q, z) = s.table(AgentId(agent)).unwrap();
    (q.to_vec(), z.to_vec())
}

fn learn(
    p: &mut dyn BatchPolicy,
    rows: &[LocalTransition],
    next: &[Option<Choice>],
) -> Vec<UpdateRecord> {
    p.learn(rows, next, Detail::Entries).unwrap()
}

fn run_trajectory(lambda: f32) -> BurnSarsa {
    let mut p =
        BurnSarsa::new(SarsaConfig { lambda, ..CFG }, BackendKind::NdArray, &ids(1)).unwrap();
    let t = trajectory(0);
    for i in 0..3 {
        learn(&mut p, &t[i..=i], &[t.get(i + 1).map(chosen)]);
    }
    p
}

fn assert_close(actual: f32, expected: f64) {
    assert!((f64::from(actual) - expected).abs() <= 1e-6, "{actual} ≠ {expected}");
}

#[test]
fn hand_computed_trace_values() {
    let (q, z) = table(&run_trajectory(0.8), 0);
    let at = |own: usize, shown: usize| q[(own * 4 + shown) * 2 + 1];
    assert_close(at(0, 3), 0.05184);
    assert_close(at(3, 2), 0.072);
    assert_close(at(2, 1), 0.1);
    assert_eq!(q.iter().filter(|v| **v != 0.0).count(), 3);
    assert!(z.iter().all(|v| *v == 0.0), "真实终止后资格迹应清空");
}

#[test]
fn lambda_zero_updates_only_last_action() {
    let (q, _) = table(&run_trajectory(0.0), 0);
    assert_close(q[(2 * 4 + 1) * 2 + 1], 0.1);
    assert_eq!(q.iter().filter(|v| **v != 0.0).count(), 1);
}

/// 技术截断保留延续估值，真实终止没有延续项。
#[test]
fn truncation_bootstraps_but_termination_does_not() {
    let make = || {
        BurnSarsa::new(SarsaConfig { q_init: 0.5, ..CFG }, BackendKind::NdArray, &ids(1)).unwrap()
    };
    let t = trajectory(0);
    let (mut cut, mut end) = (make(), make());
    let a = learn(&mut cut, &t[2..], &[Some(chosen(&t[0]))]);
    let b = learn(&mut end, &t[2..], &[None]);
    assert_close(a[0].delta, 1.0 + 0.9 * 0.5 - 0.5);
    assert_close(b[0].delta, 0.5);
    assert!(b[0].terminal && !a[0].terminal);
    assert!(table(&cut, 0).1.iter().any(|v| *v != 0.0));
}

/// 与独立的标量实现逐步比对，动作序列随机但固定。
#[test]
fn matches_scalar_reference_on_long_random_trajectory() {
    let n = 12u32;
    let mut p = BurnSarsa::new(CFG, BackendKind::NdArray, &ids(n)).unwrap();
    let mut q = vec![[0.0f64; 32]; n as usize];
    let mut z = q.clone();
    let mut rng = PrivateRng::at(9, Purpose::Matching, 0, 0);
    let mut draw = |agent: u32| {
        let (own, shown) = (rng.below(4) as u8, rng.below(4) as u8);
        let action = Action::ALL[if own == shown { 0 } else { rng.below(2) }];
        step(agent, own, shown, action, rng.below(2) as f32)
    };
    let key = |t: &LocalTransition| t.obs.state() * 2 + t.action.index();
    let mut now: Vec<_> = (0..n).map(&mut draw).collect();
    for _ in 0..300 {
        let next: Vec<_> = (0..n).map(&mut draw).collect();
        let choices: Vec<_> = next.iter().map(|t| Some(chosen(t))).collect();
        learn(&mut p, &now, &choices);
        for i in 0..n as usize {
            let delta = f64::from(now[i].reward) + 0.9 * q[i][key(&next[i])] - q[i][key(&now[i])];
            z[i].iter_mut().for_each(|v| *v *= 0.9 * 0.8);
            z[i][key(&now[i])] += 1.0;
            for k in 0..32 {
                q[i][k] += 0.1 * delta * z[i][k];
            }
        }
        now = next;
    }
    for i in 0..n {
        for (a, b) in table(&p, i).0.iter().zip(q[i as usize]) {
            // 300 步 f32 累积误差
            assert!((f64::from(*a) - b).abs() < 1e-5, "{a} {b}");
        }
    }
}

/// 单独计算、放入 12 人批次、置换行：同一居民的结果逐位相同。
#[test]
fn batch_membership_and_row_order_do_not_matter() {
    let mut solo = BurnSarsa::new(CFG, BackendKind::NdArray, &[AgentId(5)]).unwrap();
    let mut batch = BurnSarsa::new(CFG, BackendKind::NdArray, &ids(12)).unwrap();
    let mut reversed: Vec<_> = ids(12);
    reversed.reverse();
    let mut permuted = BurnSarsa::new(CFG, BackendKind::NdArray, &reversed).unwrap();
    for i in 0..3 {
        // 其他居民走不同的轨迹
        let row = |a: u32| trajectory(a)[if a == 5 { i } else { (i + a as usize) % 3 }];
        let next = |a: u32| {
            (a != 5 || i < 2).then(|| {
                chosen(&trajectory(a)[if a == 5 { i + 1 } else { (i + a as usize + 1) % 3 }])
            })
        };
        learn(&mut solo, &[row(5)], &[next(5)]);
        let rows: Vec<_> = (0..12).map(row).collect();
        let nexts: Vec<_> = (0..12).map(next).collect();
        learn(&mut batch, &rows, &nexts);
        let order = [3u32, 11, 5, 0, 7, 1, 2, 4, 6, 8, 9, 10];
        let rows: Vec<_> = order.map(row).to_vec();
        let nexts: Vec<_> = order.map(next).to_vec();
        learn(&mut permuted, &rows, &nexts);
    }
    assert_eq!(table(&solo, 5), table(&batch, 5));
    for a in 0..12 {
        assert_eq!(table(&permuted, a), table(&batch, a), "居民 {a}");
    }
    // 决策同样与行顺序无关
    let decide = |p: &BurnSarsa, order: &[u32]| {
        let rows: Vec<_> =
            order.iter().map(|&a| LocalDecision { obs: obs(a, 0, 3), epsilon: 0.3 }).collect();
        let mut rngs: Vec<_> =
            order.iter().map(|&a| PrivateRng::at(1, Purpose::Policy, 9, a.into())).collect();
        let mut out = p.choose(&rows, &mut rngs).unwrap();
        out.sort_by_key(|c| c.obs.agent);
        out
    };
    let forward: Vec<u32> = (0..12).collect();
    let backward: Vec<u32> = (0..12).rev().collect();
    assert_eq!(decide(&batch, &forward), decide(&permuted, &backward));
}

/// 只更新 A 时，其他居民的 Q 与 Z 逐位不变。
#[test]
fn inactive_rows_are_untouched() {
    let mut p = BurnSarsa::new(CFG, BackendKind::NdArray, &ids(12)).unwrap();
    let rows: Vec<_> = (0..12).map(|a| trajectory(a)[2]).collect();
    let next: Vec<_> = (0..12).map(|a| Some(chosen(&trajectory(a)[0]))).collect();
    learn(&mut p, &rows, &next);
    let before: Vec<_> = (0..12).map(|a| table(&p, a)).collect();
    learn(&mut p, &[trajectory(0)[0]], &[Some(chosen(&trajectory(0)[1]))]);
    assert_ne!(table(&p, 0), before[0]);
    for a in 1..12 {
        assert_eq!(table(&p, a), before[a as usize]);
    }
}

#[test]
fn malformed_batches_are_rejected() {
    let mut p = BurnSarsa::new(CFG, BackendKind::NdArray, &ids(2)).unwrap();
    let t = trajectory(0)[0];
    let before = p.snapshot().unwrap();
    let mut try_learn = |rows: &[LocalTransition], next: &[Option<Choice>]| {
        p.learn(rows, next, Detail::None).unwrap_err()
    };
    assert!(matches!(try_learn(&[t], &[]), PolicyError::Length { .. }));
    assert!(matches!(try_learn(&[t, t], &[None, None]), PolicyError::DuplicateAgent(_)));
    assert!(matches!(try_learn(&[trajectory(9)[0]], &[None]), PolicyError::UnknownAgent(_)));
    let illegal = step(0, 1, 1, Action::Accept, 0.0);
    assert!(matches!(try_learn(&[illegal], &[None]), PolicyError::IllegalAction(_)));
    assert_eq!(p.snapshot().unwrap(), before);
}

#[test]
fn snapshot_round_trip_and_validation() {
    let p = run_trajectory(0.8);
    let good = p.snapshot().unwrap();
    let back = restore(PolicyKind::Sarsa, CFG, BackendKind::NdArray, &good).unwrap();
    assert_eq!(back.snapshot().unwrap(), good);
    let corrupt: [fn(&mut PolicySnapshot); 5] = [
        |s| s.format = 99,
        |s| s.backend = "cuda".into(),
        |s| s.framework = "burn 0.1".into(),
        |s| s.tensors.as_mut().unwrap().shape = [2, 16, 2],
        |s| s.tensors.as_mut().unwrap().q[0] = f32::NAN,
    ];
    for f in corrupt {
        let mut bad = good.clone();
        f(&mut bad);
        assert!(restore(PolicyKind::Sarsa, CFG, BackendKind::NdArray, &bad).is_err());
    }
    assert!(restore(PolicyKind::Random, CFG, BackendKind::NdArray, &good).is_err());
}

#[cfg(not(any(feature = "learn-cuda", feature = "learn-wgpu")))]
#[test]
fn unavailable_backend_is_an_error() {
    for b in [BackendKind::Cuda, BackendKind::Wgpu] {
        assert!(matches!(BurnSarsa::new(CFG, b, &ids(2)), Err(PolicyError::Backend(_))));
    }
}

/// 平局时两个动作各占一半；关闭探索后不受枚举顺序影响。
#[test]
fn ties_are_uniform_and_probabilities_are_honest() {
    let p = BurnSarsa::new(CFG, BackendKind::NdArray, &ids(1)).unwrap();
    let sample = |p: &dyn BatchPolicy, own, shown, epsilon| {
        let mut accepts = 0;
        let mut last = None;
        for round in 0..4000 {
            let mut rng = [PrivateRng::at(3, Purpose::Policy, round, 0)];
            let row = [LocalDecision { obs: obs(0, own, shown), epsilon }];
            let c = p.choose(&row, &mut rng).unwrap()[0];
            accepts += u32::from(c.action == Action::Accept);
            last = Some(c);
        }
        (f64::from(accepts) / 4000.0, last.unwrap())
    };
    let (rate, c) = sample(&p, 0, 3, 0.0);
    assert!((rate - 0.5).abs() < 0.03 && c.tied && !c.explored);
    // 同类物品只能保留
    let (rate, c) = sample(&p, 2, 2, 1.0);
    assert!(rate == 0.0 && c.probabilities == [1.0, 0.0]);
    // 学到偏好后按 ε 混合
    let trained = run_trajectory(0.8);
    let (rate, c) = sample(&trained, 0, 3, 0.2);
    assert!((c.probabilities[1] - 0.9).abs() < 1e-12);
    assert!((rate - 0.9).abs() < 0.02, "{rate}");
}

#[test]
fn baselines_follow_their_definition() {
    let decide = |p: &dyn BatchPolicy, own, shown| {
        let row = [LocalDecision { obs: obs(0, own, shown), epsilon: 1.0 }];
        p.choose(&row, &mut [PrivateRng::at(0, Purpose::Policy, 0, 0)]).unwrap()[0]
    };
    let myopic = Myopic::new(&ids(1));
    assert_eq!(decide(&myopic, 0, 1).action, Action::Accept);
    assert_eq!(decide(&myopic, 0, 3).action, Action::Keep);
    assert_eq!(decide(&myopic, 1, 1).action, Action::Keep);
    let random = UniformRandom::new(&ids(1));
    assert_eq!(decide(&random, 0, 3).probabilities, [0.5, 0.5]);
    assert_eq!(decide(&random, 3, 3).probabilities, [1.0, 0.0]);
}
