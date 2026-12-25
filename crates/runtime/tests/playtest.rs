use emergence_core::AgentId;
use emergence_core::village::{Village, agreeable};
use emergence_runtime::sim::{Mode, Seeds};
use emergence_runtime::study::playtest::{self, Goal};
use emergence_runtime::study::staged::StagedSim;
use emergence_runtime::study::{Simulation, Study, StudyConfig};
use std::sync::Arc;

fn config() -> StudyConfig {
    let path = format!("{}/../../config/c1.toml", env!("CARGO_MANIFEST_DIR"));
    let mut c = StudyConfig::load(path.as_ref()).unwrap();
    c.experiment.training_ticks = 600;
    c
}

fn learner(c: &StudyConfig) -> StagedSim<Village> {
    let world = Village::from_params(&c.world, 0).unwrap();
    StagedSim::learner(Arc::new(c.clone()), world, Seeds::same(0), Mode::training()).unwrap()
}

#[test]
fn village_run_resumes_exactly() {
    let c = config();
    let mut original = learner(&c);
    for _ in 0..200 {
        original.step().unwrap();
    }
    let mut branch =
        StagedSim::<Village>::restore(Arc::new(c), original.snapshot().unwrap()).unwrap();
    for _ in 0..200 {
        assert!(original.step().unwrap() == branch.step().unwrap());
    }
}

/// 被接管的居民不再学习，其余人照常学习。
#[test]
fn takeover_pauses_only_that_residents_learning() {
    let c = config();
    let me = AgentId(2);
    let mut s = learner(&c);
    s.keep_updates();
    for _ in 0..100 {
        s.step().unwrap();
    }
    s.take_over(me, Some(agreeable));
    let mut others = 0;
    for _ in 0..200 {
        let r = s.step().unwrap();
        assert!(r.errors.iter().all(|(agent, _)| *agent != me));
        others += r.errors.len();
    }
    assert!(others > 0);
}

#[test]
fn playtest_is_deterministic() {
    let goal = Goal { rounds: 12, meals: 2, games: 2 };
    let run = || playtest::run::<Village>(&config(), &[0, 1], goal).unwrap();
    let (a, b) = (run(), run());
    assert_eq!(a, b);
    assert_eq!(a.players.len(), 6);
    assert!(a.players.iter().all(|p| p.worlds.len() == 2));
    assert!(playtest::run::<Village>(&config(), &[], goal).is_err());
}
