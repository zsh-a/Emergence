use emergence_core::AgentId;
use emergence_core::village::{Village, VillageEvent, agreeable};
use emergence_runtime::sim::{Mode, Seeds};
use emergence_runtime::study::playtest::{self, Goal};
use emergence_runtime::study::seat::Seat;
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

/// 逐轮指定选择与规则接管走同一条路：选择相同，则整个世界的经过相同。
#[test]
fn commanded_choices_match_rule_play_and_bad_ones_change_nothing() {
    let c = config();
    let me = AgentId(2);
    let (mut rule, mut hand) = (learner(&c), learner(&c));
    assert!(hand.command(me, vec![0, 0]).is_err(), "未接管的居民不能指挥");
    rule.take_over(me, Some(agreeable));
    hand.take_over(me, None);
    for _ in 0..100 {
        let a = rule.step().unwrap();
        let before = hand.snapshot().unwrap();
        for bad in [vec![], vec![0], vec![99], vec![0, 0, 0]] {
            assert!(hand.command(me, bad).is_err());
        }
        assert!(hand.snapshot().unwrap() == before);
        hand.command(me, a.plans[2].choices.clone()).unwrap();
        let b = hand.step().unwrap();
        assert!(a.events == b.events && a.rewards == b.rewards);
    }
    assert!(rule.snapshot().unwrap().policy == hand.snapshot().unwrap().policy);
}

#[test]
fn seat_reports_only_own_events() {
    let mut seat = Seat::open(&config(), 7).unwrap();
    let me = seat.me();
    assert!(seat.view().notes.is_empty());
    let mut seen = 0;
    for _ in 0..100 {
        let v = seat.view();
        assert_eq!(v.agent, me);
        let mut plan = Vec::new();
        while let Some(m) = seat.menu(&v, &plan) {
            plan.push(m.options.last().unwrap().choice);
        }
        for e in seat.play(plan).unwrap() {
            seen += 1;
            match e {
                VillageEvent::Proposed(p) => assert_eq!(p.from, me),
                VillageEvent::Answered { proposal: p, .. } => assert!(p.from == me || p.to == me),
                VillageEvent::Produced { agent, .. }
                | VillageEvent::Ate { agent }
                | VillageEvent::Failed { agent } => assert_eq!(agent, me),
                VillageEvent::Replaced { .. } => panic!("试玩期间不应换人"),
            }
        }
    }
    assert!(seen > 0);
}
