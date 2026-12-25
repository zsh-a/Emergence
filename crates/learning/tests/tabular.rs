use emergence_core::tabular::{Cue, Experience, Pick, Space};
use emergence_core::{AgentId, Detail, PrivateRng, Purpose};
use emergence_learning::{BackendKind, SarsaConfig, TabularSarsa};

const SPACE: Space = Space { states: 5, actions: 3 };
const CONFIG: SarsaConfig = SarsaConfig { alpha: 0.1, lambda: 0.8, q_init: 0.0 };

fn learner(n: u32) -> TabularSarsa {
    let ids: Vec<AgentId> = (0..n).map(AgentId).collect();
    TabularSarsa::new(CONFIG, BackendKind::NdArray, &ids, SPACE).unwrap()
}

fn cue(agent: u32, state: u32) -> Cue {
    Cue { agent: AgentId(agent), state, legal: 0b111 }
}

fn pick(agent: u32, state: u32, action: u8) -> Pick {
    Pick { cue: cue(agent, state), action, q: vec![], probability: 1.0, explored: false }
}

/// 决策间隔不等长：迹按“上次到本次”衰减，延续价值按“本次到下次”折扣。
/// 以独立标量实现逐步核对。
#[test]
fn variable_durations_match_scalar_reference() {
    let mut l = learner(2);
    let (mut q, mut z) = (vec![0.0f64; 15], vec![0.0f64; 15]);
    let gamma: f64 = 0.9;
    let mut since = 0;
    let mut rng = PrivateRng::at(1, Purpose::Policy, 0, 0);
    let (mut s, mut a) = (0usize, 1usize);
    for _ in 0..200 {
        let (d, r) = (1 + rng.below(4) as i32, rng.unit());
        let (s2, a2) = (rng.below(5), rng.below(3));
        let row = Experience {
            cue: cue(0, s as u32),
            action: a as u8,
            reward: r as f32,
            discount: gamma.powi(d) as f32,
            trace_discount: gamma.powi(since) as f32,
        };
        l.learn(&[row], &[Some(&pick(0, s2 as u32, a2 as u8))], Detail::None).unwrap();
        let delta = r + gamma.powi(d) * q[s2 * 3 + a2] - q[s * 3 + a];
        z.iter_mut().for_each(|v| *v *= gamma.powi(since) * 0.8);
        z[s * 3 + a] += 1.0;
        q.iter_mut().zip(&z).for_each(|(q, z)| *q += 0.1 * delta * z);
        (s, a, since) = (s2, a2, d);
    }
    let snapshot = l.snapshot().unwrap();
    let (got, _) = snapshot.table(AgentId(0)).unwrap();
    let error = got.iter().zip(&q).map(|(a, b)| (f64::from(*a) - b).abs()).fold(0.0, f64::max);
    assert!(error < 1e-5, "最大误差 {error}");
    // 另一名居民从未决策，参数保持原值
    assert!(snapshot.table(AgentId(1)).unwrap().0.iter().all(|&v| v == 0.0));
}

#[test]
fn faint_traces_are_dropped_without_touching_values() {
    let mut l = learner(1);
    for i in 0..300 {
        let row = Experience {
            cue: cue(0, u32::from(i == 0)),
            action: 0,
            reward: 1.0,
            discount: 0.9,
            trace_discount: 0.9,
        };
        l.learn(&[row], &[Some(&pick(0, 0, 0))], Detail::None).unwrap();
    }
    let before = l.snapshot().unwrap().tensors.unwrap();
    l.drop_faint_traces();
    let after = l.snapshot().unwrap().tensors.unwrap();
    assert!(before.z[3] > 0.0 && after.z[3] == 0.0 && after.z[0] > 1.0);
    assert_eq!(before.q, after.q);
}

#[test]
fn illegal_or_mismatched_rows_are_rejected() {
    let mut l = learner(2);
    let row =
        |cue: Cue| Experience { cue, action: 2, reward: 0.0, discount: 1.0, trace_discount: 1.0 };
    let masked = Cue { legal: 0b011, ..cue(0, 0) };
    assert!(l.learn(&[row(masked)], &[None], Detail::None).is_err());
    assert!(l.learn(&[row(cue(0, 9))], &[None], Detail::None).is_err());
    assert!(l.learn(&[row(cue(0, 0))], &[Some(&pick(1, 0, 0))], Detail::None).is_err());
    assert!(l.learn(&[row(cue(0, 0)), row(cue(0, 1))], &[None, None], Detail::None).is_err());
}

#[test]
fn choice_respects_mask_and_breaks_ties_evenly() {
    let l = learner(1);
    let c = Cue { legal: 0b101, ..cue(0, 2) };
    let mut hits = [0; 3];
    for t in 0..4000 {
        let mut rng = [PrivateRng::at(8, Purpose::Policy, t, 0)];
        let p = l.choose(&[c], 0.0, &mut rng).unwrap().remove(0);
        assert_eq!(p.probability, 0.5);
        hits[p.action as usize] += 1;
    }
    assert!(hits[1] == 0 && (1850..2150).contains(&hits[0]), "{hits:?}");
}
