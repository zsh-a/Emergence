use emergence_core::AgentId;
use emergence_core::staged::{Candidate, Features, Menu};
use emergence_learning::{BackendKind, LinearSarsa, Micro, SarsaConfig};

const F: usize = 5_000;

fn learner(agents: usize, lambda: f32, q_init: f32) -> LinearSarsa {
    let config = SarsaConfig { alpha: 0.1, lambda, q_init };
    LinearSarsa::new(config, BackendKind::NdArray, agents, F).unwrap()
}

fn micro(agent: u32, ids: &[u32], reward: f32, discount: f32, decay: f32) -> Micro {
    Micro { agent: AgentId(agent), features: Features::of(ids), reward, discount, decay }
}

fn value(l: &LinearSarsa, agent: u32, ids: &[u32]) -> f32 {
    let options = vec![Candidate { choice: 0, features: Features::of(ids) }];
    l.values(&[(AgentId(agent), &Menu { stage: 0, options })]).unwrap()[0][0]
}

/// 独立的稠密实现：显式保存整张资格迹，与张量结果逐步比较。
#[test]
fn matches_dense_reference() {
    let (agents, small) = (3usize, 40usize);
    let mut l = learner(agents, 0.8, 2.0);
    let mut w = vec![vec![0f64; small]; agents];
    let mut z = vec![vec![0f64; small]; agents];
    let mut last: Vec<Option<Vec<usize>>> = vec![None; agents];
    let mut x = 7u64;
    let mut next = |n: u64| {
        x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (x >> 33) % n
    };
    for step in 0..200 {
        let mut steps = Vec::new();
        for a in 0..agents {
            if step > 0 && next(4) == 0 {
                continue;
            }
            // 三个互不重叠的块各取一个特征，偶尔缺一个
            let mut ids = vec![1 + next(12) as u32, 13 + next(12) as u32];
            if next(3) > 0 {
                ids.push(25 + next(12) as u32);
            }
            let inside = next(2) == 0;
            let (r, d, t) =
                if inside { (0.0, 1.0, 1.0) } else { (next(5) as f32 * 0.25, 0.9, 0.72) };
            steps.push(micro(a as u32, &ids, r, d, t));
        }
        l.learn(&steps).unwrap();
        for s in &steps {
            let a = s.agent.0 as usize;
            let now: Vec<usize> = s.features.active().map(|f| f as usize).collect();
            let q = |w: &[f64], ids: &[usize]| 2.0 + ids.iter().map(|&i| w[i]).sum::<f64>();
            if let Some(prev) = &last[a] {
                let delta =
                    f64::from(s.reward) + f64::from(s.discount) * q(&w[a], &now) - q(&w[a], prev);
                for i in 0..small {
                    w[a][i] += 0.1 * delta * z[a][i];
                }
            }
            z[a].iter_mut().for_each(|v| *v *= f64::from(s.decay));
            now.iter().for_each(|&i| z[a][i] += 1.0 / now.len() as f64);
            last[a] = Some(now);
        }
    }
    let got = l.snapshot().unwrap();
    for a in 0..agents {
        for i in 0..small {
            let diff = f64::from(got.weights[a * F + i]) - w[a][i];
            // 舍去微弱资格迹与单精度带来的误差
            assert!(diff.abs() < 0.02, "居民 {a} 特征 {i}：差 {diff}");
        }
    }
}

#[test]
fn residents_never_share_experience() {
    let mut l = learner(2, 0.8, 1.0);
    l.learn(&[micro(0, &[3], 0.0, 1.0, 1.0), micro(1, &[3], 0.0, 1.0, 1.0)]).unwrap();
    l.learn(&[micro(0, &[4], 5.0, 0.9, 0.7)]).unwrap();
    assert!((value(&l, 0, &[3]) - (1.0 + 0.1 * (5.0 + 0.9 - 1.0))).abs() < 1e-6);
    assert_eq!(value(&l, 1, &[3]), 1.0);
}

#[test]
fn snapshot_resumes_exactly_and_bad_input_is_rejected() {
    let mut a = learner(2, 0.8, 1.0);
    for k in 0..30 {
        a.learn(&[
            micro(0, &[1 + k % 9, 20], 0.5, 0.9, 0.7),
            micro(1, &[2, 21 + k % 5], 0.1, 1.0, 1.0),
        ])
        .unwrap();
    }
    let s = a.snapshot().unwrap();
    let config = SarsaConfig { alpha: 0.1, lambda: 0.8, q_init: 1.0 };
    let mut b = LinearSarsa::restore(config, BackendKind::NdArray, &s).unwrap();
    for l in [&mut a, &mut b] {
        l.learn(&[micro(0, &[7, 22], 1.0, 0.9, 0.7)]).unwrap();
    }
    assert_eq!(a.snapshot().unwrap(), b.snapshot().unwrap());

    let twice = [micro(0, &[1], 0.0, 1.0, 1.0); 2];
    assert!(a.learn(&twice).is_err(), "同一居民不能在一批中出现两次");
    assert!(a.learn(&[micro(9, &[1], 0.0, 1.0, 1.0)]).is_err());
    assert!(a.learn(&[micro(0, &[F as u32], 0.0, 1.0, 1.0)]).is_err());
    assert!(a.learn(&[micro(0, &[3, 3], 0.0, 1.0, 1.0)]).is_err());
    let mut broken = s;
    broken.weights.pop();
    assert!(LinearSarsa::restore(config, BackendKind::NdArray, &broken).is_err());
}

/// 更新开销，不作断言：`cargo test --release -p emergence-learning --test linear -- --ignored --nocapture`
#[test]
#[ignore = "测速"]
fn update_cost() {
    for agents in [24usize, 200] {
        let mut l = learner(agents, 0.8, 1.0);
        let steps = |k: u32| -> Vec<Micro> {
            (0..agents as u32)
                .map(|a| {
                    micro(
                        a,
                        &[1, 2, 3, 4, 5, 6, 7].map(|f| f * 600 + (k + a) % 500),
                        0.1,
                        0.9,
                        0.75,
                    )
                })
                .collect()
        };
        (0..200).for_each(|k| drop(l.learn(&steps(k)).unwrap()));
        let start = std::time::Instant::now();
        (0..2_000).for_each(|k| drop(l.learn(&steps(k)).unwrap()));
        println!("{agents} 人：每批更新 {:.1} µs", start.elapsed().as_secs_f64() * 1e6 / 2_000.0);
    }
}
