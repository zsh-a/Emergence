use emergence_core::division::*;
use emergence_core::tabular::{Environment, uniform_pick};
use emergence_core::{AgentId, PrivateRng, Purpose};

fn params() -> DivisionParams {
    DivisionParams { agents: 24, efficiency: [1.5, 1.0], skill: true, exchange: true, reply: false }
}

fn random_actions(w: &Division, seed: u64) -> Vec<u8> {
    w.cues(seed)
        .into_iter()
        .map(|c| {
            let mut rng = PrivateRng::at(seed, Purpose::Policy, w.tick(), c.agent.0.into());
            uniform_pick(c, u32::MAX, &mut rng).action
        })
        .collect()
}

/// 产量结转与熟练度的手算值：1.5 → 首次 1 件余 0.5，第二次 1.515 → 2 件余 0.015。
#[test]
fn output_carries_fixed_point_remainder() {
    let mut w = Division::new(params()).unwrap();
    for (units, carry) in [(1, 500), (3, 15)] {
        let mut actions = vec![REST; 24];
        actions[0] = PRODUCE;
        w.settle(0, &actions).unwrap();
        let r = &w.residents()[0];
        assert_eq!((r.stock[0].len(), r.carry[0]), (units, carry));
    }
    // 后一半人的强项相反；未练习的一项不受影响
    assert_eq!([w.output(23, 0), w.output(23, 1), w.output(0, 1)], [1000, 1500, 1000]);
}

#[test]
fn needs_decay_and_restore_exactly() {
    let mut w = Division::new(params()).unwrap();
    let mut actions = vec![REST; 24];
    actions[0] = PRODUCE;
    w.settle(0, &actions).unwrap();
    actions[0] = CONSUME;
    w.settle(0, &actions).unwrap();
    assert_eq!(w.residents()[0].needs, [9200, 6700]);
    assert_eq!(w.residents()[1].needs, [6700, 6700]);
    assert_eq!(Division::utility([FULL; 2]), 1.0);
    assert_eq!(Division::utility([0; 2]), 0.0);
}

/// 只有双方选了同一笔交易的两侧才转移；其余情况双方存货都不变。
#[test]
fn exchange_needs_both_sides() {
    let mut w = Division::new(params()).unwrap();
    let [a, b] = w.pairs(5)[0];
    let mut actions = vec![REST; 24];
    (actions[a], actions[b]) = (PRODUCE, PRODUCE + 1);
    w.settle(5, &actions).unwrap();
    // 找到两人再次相遇的种子
    let seed =
        (0..).find(|&s| w.pairs(s).iter().any(|p| p.contains(&a) && p.contains(&b))).unwrap();
    let before = w.residents().to_vec();

    let mut refused = w.clone();
    actions = vec![REST; 24];
    actions[a] = GIVE;
    let out = refused.settle(seed, &actions).unwrap();
    assert_eq!(refused.residents()[a].stock, before[a].stock);
    assert_eq!(refused.residents()[b].stock, before[b].stock);
    assert!(matches!(out.events[..], [DivisionEvent::Unanswered { .. }]));

    actions[b] = GIVE + 1;
    w.settle(seed, &actions).unwrap();
    assert_eq!(w.residents()[a].stock[1][0].producer, AgentId(b as u32));
    assert_eq!(w.residents()[b].stock[0][0].producer, AgentId(a as u32));
    w.audit().unwrap();
}

/// 关闭交换只屏蔽动作，观测与开启时相同。
#[test]
fn disabled_exchange_masks_actions_only() {
    let mut on = Division::new(params()).unwrap();
    let mut off = Division::new(DivisionParams { exchange: false, ..params() }).unwrap();
    let mut masked = 0;
    for _ in 0..200 {
        for (a, b) in on.cues(1).iter().zip(off.cues(1)) {
            assert_eq!(a.state, b.state);
            assert_eq!(b.legal, a.legal & !(0b11 << GIVE));
            masked += u32::from(a.legal != b.legal);
        }
        let actions = random_actions(&off, 1);
        on.settle(1, &actions).unwrap();
        off.settle(1, &actions).unwrap();
    }
    assert!(masked > 0);
}

/// 报价保留一个时段；搭档看得到，回应即成交，提议人无须再占时段。
#[test]
fn offers_can_be_answered_in_the_next_slot() {
    let mut w = Division::new(DivisionParams { reply: true, ..params() }).unwrap();
    // 多个时段后，第 0 对在时段 3 仍是同一次相遇
    let [a, b] = w.pairs(5)[0];
    assert_eq!(w.space().states, 144 * 6);
    let mut actions = vec![REST; 24];
    (actions[a], actions[b]) = (PRODUCE, PRODUCE + 1);
    w.settle(0, &actions).unwrap();
    w.settle(0, &[REST; 24]).unwrap();
    let seed =
        (0..).find(|&s| w.pairs(s).iter().any(|p| p.contains(&a) && p.contains(&b))).unwrap();
    let quiet = w.cues(seed)[b];

    actions = vec![REST; 24];
    actions[a] = GIVE;
    let out = w.settle(seed, &actions).unwrap();
    let [good, me, other] = [0, a as u32, b as u32];
    let (agent, partner) = (AgentId(me), AgentId(other));
    assert_eq!(out.events, [DivisionEvent::Offered { agent, partner, good: good as u8 }]);
    assert_eq!(w.cues(seed)[b].state / 144, 4);
    assert_ne!(w.cues(seed)[b].state, quiet.state);

    // 报出的唯一一件不能再被本人消费或另行报价
    let mine = w.cues(seed)[a];
    assert!(!mine.allows(CONSUME.into()) && !mine.allows(GIVE.into()));

    let mut ignored = w.clone();
    let out = ignored.settle(seed, &[REST; 24]).unwrap();
    assert_eq!(out.events, [DivisionEvent::Unanswered { agent, partner }]);
    assert_eq!(ignored.residents()[a].stock[0].len(), 1);

    actions = vec![REST; 24];
    actions[b] = GIVE + 1;
    let out = w.settle(seed, &actions).unwrap();
    assert!(matches!(out.events[..], [DivisionEvent::Exchanged { .. }]));
    assert_eq!(w.residents()[a].stock[1][0].producer, partner);
    assert!(w.cues(seed).iter().all(|c| c.state / 144 < 4), "报价只保留一个时段");
    w.audit().unwrap();
}

#[test]
fn random_play_conserves_goods_and_capacity() {
    for seed in 0..6 {
        let reply = seed % 2 == 1;
        let mut w = Division::new(DivisionParams { reply, ..params() }).unwrap();
        for _ in 0..1000 {
            w.settle(seed, &random_actions(&w, seed)).unwrap();
            w.audit().unwrap();
        }
        assert!(w.totals().iter().all(|t| t.consumed > 0));
    }
}

#[test]
fn illegal_action_changes_nothing() {
    let mut w = Division::new(params()).unwrap();
    let before = w.clone();
    assert!(w.settle(0, &[CONSUME; 24]).is_err());
    assert!(w.settle(0, &[REST; 3]).is_err());
    assert_eq!(w, before);
}

/// 改变非搭档的一切，以及搭档的需求、熟练度与具体数量，本人观测不变。
#[test]
fn cue_only_sees_what_partner_shows() {
    let mut w = Division::new(params()).unwrap();
    for _ in 0..60 {
        w.settle(2, &random_actions(&w, 2)).unwrap();
    }
    let [me, partner] = w.pairs(2)[0];
    let cue = w.cues(2)[me];
    for (i, r) in w.residents_mut().iter_mut().enumerate().filter(|(i, _)| *i != me) {
        (r.needs, r.practice, r.carry) = ([1, 2], [999, 0], [7, 8]);
        if i == partner {
            for s in r.stock.iter_mut().filter(|s| !s.is_empty()) {
                s.truncate(1);
            }
        } else {
            r.stock.iter_mut().for_each(|s| s.clear());
        }
    }
    assert_eq!(w.cues(2)[me], cue);
}

/// 起始参数下，不交换的人也能长期维持两项需求。
#[test]
fn autarky_is_viable() {
    let base = DivisionParams { skill: false, exchange: false, ..params() };
    for efficiency in [[1.0, 1.0], [1.5, 1.0], [1.5, 0.5]] {
        let mut w = Division::new(DivisionParams { efficiency, ..base.clone() }).unwrap();
        for t in 0..2400 {
            let actions: Vec<u8> = w
                .cues(3)
                .into_iter()
                .map(|c| {
                    let mut rng = PrivateRng::at(3, Purpose::Policy, t, c.agent.0.into());
                    uniform_pick(c, autarky(&c), &mut rng).action
                })
                .collect();
            w.settle(3, &actions).unwrap();
            if t > 48 {
                assert!(w.residents().iter().all(|r| r.needs.iter().all(|&n| n > 2_000)));
            }
        }
    }
}
