use criterion::{Criterion, criterion_group, criterion_main};
use emergence_core::Detail;
use emergence_runtime::config::Config;
use emergence_runtime::sim::{Mode, Seeds, Simulation};
use std::sync::Arc;

fn rounds(c: &mut Criterion) {
    let config = Config::parse(include_str!("../../../config/e01.toml")).unwrap();
    let config = Arc::new(config);
    let make = |mode| Simulation::new(config.clone(), Seeds::same(0), mode).unwrap();
    for (name, mode, detail) in [
        ("train", Mode::training(), Detail::None),
        ("train_entries", Mode::training(), Detail::Entries),
        ("frozen", Mode::frozen(0.0), Detail::None),
    ] {
        let mut sim = make(mode);
        sim.set_detail(detail);
        c.bench_function(name, |b| b.iter(|| sim.step().unwrap()));
    }
}

criterion_group!(benches, rounds);
criterion_main!(benches);
