use emergence_core::delivery::*;
use emergence_core::tabular::{Cue, Environment, uniform_pick};
use emergence_core::{AgentId, PrivateRng, Purpose};

fn params() -> DeliveryParams {
    DeliveryParams {
        agents: 12,
        solo_yield: 1,
        anonymous: false,
        forced_partner: false,
        promises: true,
        enforced: false,
    }
}

fn play(w: &mut Delivery, seed: u64, support: fn(&Cue) -> u32) -> (Vec<f64>, Vec<DeliveryEvent>) {
    let tick = w.tick();
    let actions: Vec<u8> = w
        .cues(seed)
        .into_iter()
        .map(|c| {
            let mut rng = PrivateRng::at(seed, Purpose::Policy, tick, c.agent.0.into());
            uniform_pick(c, support(&c), &mut rng).action
        })
        .collect();
    let out = w.settle(seed, &actions).unwrap();
    w.audit().unwrap();
    (out.rewards, out.events)
}

/// 每一份产物恰好被一方消费，效用与总账一致；任一条件下都成立。
#[test]
fn goods_and_utility_are_conserved() {
    let variants = [
        params(),
        DeliveryParams { anonymous: true, ..params() },
        DeliveryParams { forced_partner: true, ..params() },
        DeliveryParams { promises: false, ..params() },
        DeliveryParams { enforced: true, ..params() },
        DeliveryParams { solo_yield: 3, ..params() },
    ];
    for p in variants {
        let mut w = Delivery::new(p.clone()).unwrap();
        let mut utility = 0.0;
        for _ in 0..3000 {
            utility += play(&mut w, 4, |_| u32::MAX).0.iter().sum::<f64>();
        }
        let t = w.totals();
        assert_eq!(t.granted, 6 * 1000);
        assert!(t.processed > 0 && t.used_alone > 0);
        assert_eq!(utility, (t.used_alone * u64::from(p.solo_yield) + 3 * t.processed) as f64);
    }
}

/// 少交没有惩罚：留下全部产物的人当时段拿到 3，发起人拿到 0。
#[test]
fn default_is_allowed_and_remembered() {
    let mut w = Delivery::new(params()).unwrap();
    let greedy = |c: &Cue| if stage(c.state) == 0 { 0b11110 } else { selfish(c) };
    for _ in 0..2 {
        play(&mut w, 1, greedy);
    }
    let deal = w.deals()[0];
    let (rewards, events) = play(&mut w, 1, greedy);
    assert!(events.contains(&DeliveryEvent::Delivered { deal, returned: 0, kept: 3 }));
    assert_eq!(rewards[deal.initiator.0 as usize], 0.0);
    assert_eq!(rewards[deal.processor.0 as usize], 3.0);
    let seen = w.memory(deal.initiator, deal.processor).unwrap()[0];
    assert_eq!((seen.was_initiator, seen.delivered, seen.gained), (true, 0, 0));
    let seen = w.memory(deal.processor, deal.initiator).unwrap()[0];
    assert_eq!((seen.was_initiator, seen.delivered, seen.gained), (false, 0, 3));
}

#[test]
fn enforcement_delivers_the_promise_without_a_decision() {
    let mut w = Delivery::new(DeliveryParams { enforced: true, ..params() }).unwrap();
    for _ in 0..300 {
        let returning = w.tick() % TICKS_PER_CYCLE == 2;
        assert!(!returning || w.cues(9).is_empty());
        for e in play(&mut w, 9, |_| u32::MAX).1 {
            if let DeliveryEvent::Delivered { deal, returned, .. } = e {
                assert_eq!(Some(returned), deal.promised);
            }
        }
    }
}

/// 抢同一加工者时只有一人成交，且不偏向编号小的人。
#[test]
fn conflicts_are_drawn_fairly() {
    let mut w = Delivery::new(params()).unwrap();
    let (mut first, mut total) = (0, 0);
    for _ in 0..9000 {
        for e in play(&mut w, 6, |_| u32::MAX).1 {
            if let DeliveryEvent::Drawn { among, winner, .. } = e
                && among.len() == 2
            {
                total += 1;
                first += usize::from(among[0] == winner);
            }
        }
    }
    let share = first as f64 / total as f64;
    assert!(total > 2000 && (0.46..0.54).contains(&share), "{share} / {total}");
}

#[test]
fn memory_keeps_the_last_eight_and_partners_stay_reachable() {
    let mut w = Delivery::new(params()).unwrap();
    for _ in 0..3000 {
        for e in play(&mut w, 2, |_| u32::MAX).1 {
            if let DeliveryEvent::Met { candidates, previous, .. } = e {
                assert!(candidates.len() == 2 && candidates[0] != candidates[1]);
                assert!(previous.is_none_or(|p| candidates.contains(&p)));
            }
        }
    }
    let lengths: Vec<usize> = (0..12)
        .flat_map(|a| (0..12).map(move |b| (AgentId(a), AgentId(b))))
        .filter_map(|(a, b)| w.memory(a, b).map(|m| m.len()))
        .collect();
    assert!(lengths.iter().all(|&n| n <= 8) && lengths.contains(&8));
}

/// 匿名时，不论历史如何，观测都不含身份或记忆。
#[test]
fn anonymity_hides_history() {
    let mut named = Delivery::new(params()).unwrap();
    let mut hidden = Delivery::new(DeliveryParams { anonymous: true, ..params() }).unwrap();
    let mut informative = 0;
    for _ in 0..600 {
        if hidden.tick().is_multiple_of(TICKS_PER_CYCLE) {
            assert!(hidden.cues(3).iter().all(|c| c.state == 0));
            informative += named.cues(3).iter().filter(|c| c.state != 0).count();
        }
        play(&mut named, 3, |_| u32::MAX);
        play(&mut hidden, 3, |_| u32::MAX);
    }
    assert!(informative > 0);
}

#[test]
fn enforcement_requires_promises() {
    assert!(Delivery::new(DeliveryParams { promises: false, enforced: true, ..params() }).is_err());
    assert!(Delivery::new(DeliveryParams { agents: 7, ..params() }).is_err());
}
