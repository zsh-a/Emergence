//! 后端对照：在 GPU 上回放固定动作，逐步与 CPU 比较。
//! 不要求自由采样轨迹跨设备相同。用 `gpuctl run -- cargo test ... --features learn-cuda` 运行。
#![cfg(any(feature = "learn-cuda", feature = "learn-wgpu"))]

use emergence_core::*;
use emergence_learning::*;
use std::time::Instant;

/// 首批步数包含内核编译，不计时。
const WARM_UP: usize = 50;

fn compare(gpu: BackendKind, agents: u32, steps: usize) {
    let config = SarsaConfig { alpha: 0.1, lambda: 0.8, q_init: 0.0 };
    let ids: Vec<AgentId> = (0..agents).map(AgentId).collect();
    let mut a = BurnSarsa::new(config, BackendKind::NdArray, &ids).unwrap();
    let mut b = BurnSarsa::new(config, gpu, &ids).unwrap();
    let mut rng = PrivateRng::at(11, Purpose::Matching, 0, 0);
    let mut draw = || -> Vec<LocalTransition> {
        ids.iter()
            .map(|&agent| {
                let kind = |k: usize| ItemKind(k as u8);
                let (own, shown) = (kind(rng.below(4)), kind(rng.below(4)));
                let obs = LocalObservation {
                    agent,
                    supply: ItemKind(0),
                    target: ItemKind(1),
                    own,
                    shown,
                };
                let action = Action::ALL[if own == shown { 0 } else { rng.below(2) }];
                let reward = f32::from(rng.below(5) == 0);
                LocalTransition { obs, action, reward, discount: 0.95, trace_discount: 0.95 }
            })
            .collect()
    };
    let chosen = |t: &LocalTransition| {
        Some(Choice {
            obs: t.obs,
            action: t.action,
            q: None,
            probabilities: [0.5; 2],
            explored: false,
            tied: false,
        })
    };
    let (mut worst, mut first) = (0.0f32, None);
    let (mut cpu_time, mut gpu_time) = (0.0, 0.0);
    let mut now = draw();
    for step in 0..WARM_UP + steps {
        let next = draw();
        let choices: Vec<_> = next.iter().map(chosen).collect();
        // Scalars 会读回结果，因此计时包含设备同步
        let t = Instant::now();
        a.learn(&now, &choices, Detail::Scalars).unwrap();
        let cpu = t.elapsed().as_secs_f64();
        let t = Instant::now();
        b.learn(&now, &choices, Detail::Scalars).unwrap();
        if step >= WARM_UP {
            cpu_time += cpu;
            gpu_time += t.elapsed().as_secs_f64();
        }
        let (x, y) = (a.snapshot().unwrap(), b.snapshot().unwrap());
        if step == 0 {
            println!("设备 {} ↔ {}", x.device, y.device);
        }
        let (x, y) = (x.tensors.unwrap(), y.tensors.unwrap());
        let error =
            x.q.iter()
                .zip(&y.q)
                .chain(x.z.iter().zip(&y.z))
                .map(|(p, q)| (p - q).abs())
                .fold(0.0, f32::max);
        if error > 0.0 && first.is_none() {
            first = Some(step);
        }
        worst = worst.max(error);
        now = next;
    }
    println!(
        "{} · {agents} 人：最大误差 {worst:e}，首次分歧 {first:?}；每次更新含同步 CPU {:.1} µs，GPU {:.1} µs",
        gpu.name(),
        cpu_time * 1e6 / steps as f64,
        gpu_time * 1e6 / steps as f64
    );
    assert!(worst < 1e-4, "{worst}");
}

#[cfg(feature = "learn-cuda")]
#[test]
fn cuda_matches_cpu_on_fixed_actions() {
    for (agents, steps) in [(12, 500), (1200, 200), (12_000, 50)] {
        compare(BackendKind::Cuda, agents, steps);
    }
}

#[cfg(feature = "learn-wgpu")]
#[test]
fn wgpu_matches_cpu_on_fixed_actions() {
    for (agents, steps) in [(12, 500), (1200, 200)] {
        compare(BackendKind::Wgpu, agents, steps);
    }
}
