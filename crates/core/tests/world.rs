use emergence_core::world::Offer;
use emergence_core::*;
use proptest::prelude::*;

fn scenario(per_group: usize) -> Scenario {
    Scenario::new(ScenarioKind::Cycle, 4, per_group, [0, 1, 2, 3]).unwrap()
}

/// 3.2 节轨迹：逐轮核对持有物、消费与补货。
#[test]
fn handmade_trajectory_matches_design() {
    for per_group in [1, 3] {
        let s = scenario(per_group);
        let mut w = World::new(&s);
        let idx = |g: usize| g * per_group;
        // (A, B, C, D) 每轮结束后的持有品，以及消费者
        let expected = [
            ([3, 1, 2, 3], vec![idx(3)]),
            ([2, 1, 2, 3], vec![idx(2)]),
            ([0, 1, 2, 3], vec![idx(0), idx(1)]),
        ];
        for (r, (script, (held, eaters))) in
            fixture::indirect_exchange(&s).iter().zip(expected).enumerate()
        {
            let out = w.settle(r as u64 + 1, &script.pairs, &script.actions).unwrap();
            for (g, kind) in held.into_iter().enumerate() {
                assert_eq!(w.held()[idx(g)].kind, ItemKind(kind), "轮 {} 组 {g}", r + 1);
            }
            let got: Vec<usize> = (0..out.consumed.len()).filter(|&i| out.consumed[i]).collect();
            assert_eq!(got, eaters);
            w.audit().unwrap();
        }
    }
}

#[test]
fn failed_exchange_changes_nothing() {
    let mut w = World::new(&scenario(1));
    let before = w.clone();
    let offer = |agent: usize| Offer {
        agent,
        batch: before.held()[agent].batch,
        quantity: 1,
        accepted: true,
    };
    let cases = [
        (1, [Offer { accepted: false, ..offer(0) }, offer(1)]), // 单方拒绝
        (1, [offer(0), Offer { quantity: 2, ..offer(1) }]),     // 超量
        (2, [offer(0), offer(1)]),                              // 轮次不符
        (0, [offer(0), offer(1)]),                              // 过期
        (1, [offer(0), Offer { batch: BatchId(0), ..offer(1) }]), // 交付他人物品
        (1, [offer(0), offer(0)]),
        (1, [offer(0), Offer { agent: 99, ..offer(1) }]),
    ];
    for (round, offers) in cases {
        assert!(w.exchange(round, offers).is_err(), "{offers:?}");
        assert_eq!(w, before);
    }
    assert!(w.exchange(1, [offer(0), offer(1)]).is_ok());
}

#[test]
fn invalid_round_input_is_rejected_atomically() {
    let mut w = World::new(&scenario(1));
    let before = w.clone();
    let keep = [Action::Keep; 4];
    assert!(w.settle(1, &[[0, 1]], &keep).is_err(), "漏人");
    assert!(w.settle(1, &[[0, 1], [1, 2]], &keep).is_err(), "重复");
    assert!(w.settle(2, &[[0, 1], [2, 3]], &keep).is_err(), "跳轮");
    assert!(w.settle(1, &[[0, 1], [2, 3]], &keep[..3]).is_err(), "缺动作");
    assert_eq!(w, before);
}

#[test]
fn same_kind_only_allows_keep() {
    let mut w = World::new(&scenario(2));
    let pairs = [[0, 1], [2, 3], [4, 5], [6, 7]];
    assert_eq!(w.observe(&pairs).unwrap()[0].legal(), [true, false]);
    let mut actions = [Action::Keep; 8];
    actions[0] = Action::Accept;
    assert!(matches!(w.settle(1, &pairs, &actions), Err(SettleError::IllegalIntent(AgentId(0)))));
    let out = w.settle(1, &pairs, &[Action::Keep; 8]).unwrap();
    let same = out.events.iter().filter(|e| matches!(e.kind, EventKind::SameKind { .. }));
    assert_eq!(same.count(), 4);
}

/// 观测只由本人与当前对象的展示品决定。
#[test]
fn observation_ignores_invisible_inventory() {
    let mut a = World::new(&scenario(1));
    let b = a.clone();
    // 在 a 中让 2、3 号换手，0、1 号看不到
    let keep_accept = [Action::Keep, Action::Keep, Action::Accept, Action::Accept];
    a.settle(1, &[[0, 1], [2, 3]], &keep_accept).unwrap();
    assert_ne!(a.held(), b.held());
    let pairs = [[0, 1], [2, 3]];
    assert_eq!(a.observe(&pairs).unwrap()[..2], b.observe(&pairs).unwrap()[..2]);
}

proptest! {
    #[test]
    fn stock_is_conserved(seed: u64, per_group in 1usize..5, choices in prop::collection::vec(any::<u32>(), 1..60)) {
        let s = scenario(per_group);
        let mut w = World::new(&s);
        for (r, bits) in choices.iter().enumerate() {
            let round = r as u64 + 1;
            let pairs = w.random_pairs(seed, round);
            let actions: Vec<Action> = w.observe(&pairs).unwrap().iter().enumerate()
                .map(|(i, o)| if o.legal()[1] && bits >> (i % 32) & 1 == 1 { Action::Accept } else { Action::Keep })
                .collect();
            let out = w.settle(round, &pairs, &actions).unwrap();
            prop_assert!(w.audit().is_ok());
            prop_assert_eq!(w.held().len(), s.agents.len());
            prop_assert!(out.events.windows(2).all(|p| p[0].id.0 + 1 == p[1].id.0));
        }
    }
}
