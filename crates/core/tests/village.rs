use emergence_core::staged::{Menu, StagedEnvironment, WIDTH};
use emergence_core::village::*;
use emergence_core::{AgentId, PrivateRng, Purpose};

fn params() -> VillageParams {
    VillageParams {
        agents_per_group: 2,
        // 每人都能见到其余多数人，便于安排场景
        candidates: 4,
        slots: 2,
        meal: 4,
        reply_costs_round: true,
        memory: true,
        turnover: 0,
    }
}

fn random_plans(w: &Village, seed: u64) -> Vec<Vec<u8>> {
    let mut rng = PrivateRng::at(seed, Purpose::Policy, w.tick(), 0);
    let mut plan = |v: &View| {
        let mut plan = Vec::new();
        while let Some(m) = w.menu(v, &plan) {
            assert!(!m.options.is_empty() && m.options.len() <= 32);
            for o in &m.options {
                assert!(o.features.0.len() == WIDTH);
                assert!(o.features.0.iter().all(|&f| (f as usize) < w.features()));
            }
            plan.push(m.options[rng.below(m.options.len())].choice);
        }
        plan
    };
    w.views(seed).iter().map(&mut plan).collect()
}

/// 未列出的人不答复也不行动。
fn act(w: &mut Village, seed: u64, plans: &[(usize, Vec<u8>)]) -> Vec<VillageEvent> {
    let mut all = vec![vec![0, WAIT]; w.population()];
    for (i, p) in plans {
        all[*i] = p.clone();
    }
    let events = w.settle(seed, &all).unwrap().events;
    w.audit().unwrap();
    events
}

/// 找一个种子，使甲供给乙所需、且本轮见得到乙；返回（世界, 种子, 甲, 乙, 甲的开价）。
fn meeting() -> (Village, u64, usize, usize, Vec<u8>) {
    let w = Village::new(params(), 1).unwrap();
    for seed in 0..200 {
        for v in w.views(seed) {
            for (k, p) in v.people.iter().enumerate() {
                let other = &w.villagers()[p.id.0 as usize];
                if other.target == v.supply {
                    let plan = vec![0, VISIT + k as u8, v.supply, other.supply];
                    return (w.clone(), seed, v.agent.0 as usize, p.id.0 as usize, plan);
                }
            }
        }
    }
    unreachable!("没有合适的相遇");
}

fn note(w: &Village, me: usize, other: usize) -> Note {
    w.villagers()[me].notes.get(&AgentId(other as u32)).copied().unwrap_or_default()
}

#[test]
fn random_play_conserves_goods() {
    for (slots, turnover, reply_costs_round) in [(1, 0, true), (2, 5, true), (2, 5, false)] {
        let p = VillageParams { slots, turnover, reply_costs_round, ..params() };
        let mut w = Village::new(p, 3).unwrap();
        for _ in 0..500 {
            let plans = random_plans(&w, 9);
            let out = w.settle(9, &plans).unwrap();
            assert!(out.rewards.iter().all(|r| (0.0..=1.0).contains(r)));
            w.audit().unwrap();
        }
    }
}

#[test]
fn accepted_offer_swaps_goods_and_is_remembered() {
    let (mut w, seed, a, b, plan) = meeting();
    let (give, ask) = (plan[2], plan[3]);
    act(&mut w, seed, &[(a, plan)]);
    // 提议在对方答复之前不改变任何人的物品，也不算往来
    assert_eq!(note(&w, a, b).agreed, None);
    let events = act(&mut w, seed, &[(b, vec![1])]);
    let accepted =
        |e: &VillageEvent| matches!(e, VillageEvent::Answered { reply: Reply::Accepted, .. });
    assert!(events.iter().any(accepted));
    assert_eq!(w.villagers()[a].goods[usize::from(ask)], 1);
    let (mine, his) = (note(&w, a, b), note(&w, b, a));
    assert_eq!((mine.deals, mine.agreed, mine.wanted, mine.misses), (1, Some(true), 1 << give, 0));
    assert_eq!((his.deals, his.agreed, his.wanted), (1, Some(true), 1 << ask));
}

#[test]
fn refusal_is_remembered_by_both() {
    let (mut w, seed, a, b, plan) = meeting();
    let (give, ask) = (plan[2], plan[3]);
    act(&mut w, seed, &[(a, plan)]);
    act(&mut w, seed, &[]);
    let (mine, his) = (note(&w, a, b), note(&w, b, a));
    assert_eq!((mine.agreed, mine.refused, mine.misses), (Some(false), 1 << give, 1));
    assert_eq!((his.agreed, his.wanted, his.refused), (Some(false), 1 << ask, 0));
}

#[test]
fn forgetful_village_keeps_no_notes() {
    let mut w = Village::new(VillageParams { memory: false, ..params() }, 1).unwrap();
    for _ in 0..50 {
        let plans = random_plans(&w, 2);
        w.settle(2, &plans).unwrap();
    }
    assert!(w.villagers().iter().all(|v| v.notes.is_empty()));
}

/// 接受提议用掉本轮；关闭该规则后仍要选择行动。
#[test]
fn accepting_costs_the_round() {
    for costs in [true, false] {
        let mut w =
            Village::new(VillageParams { reply_costs_round: costs, ..params() }, 1).unwrap();
        let mut seen = false;
        for _ in 0..50 {
            for v in w.views(5).iter().filter(|v| !v.visitors.is_empty()) {
                assert_eq!(w.menu(v, &[1]).is_none(), costs);
                assert!(w.menu(v, &[0]).is_some());
                seen = true;
            }
            let plans = random_plans(&w, 5);
            w.settle(5, &plans).unwrap();
        }
        assert!(seen);
    }
}

#[test]
fn illegal_plans_leave_the_world_unchanged() {
    let mut w = Village::new(params(), 1).unwrap();
    let before = w.clone();
    let mut plans = vec![vec![0, WAIT]; w.population()];
    for bad in [vec![], vec![1], vec![0], vec![0, WAIT, 0], vec![0, 99]] {
        plans[0] = bad;
        assert!(w.settle(1, &plans).is_err());
        assert!(w == before);
    }
}

#[test]
fn newcomer_is_a_stranger_and_reputation_can_be_swapped() {
    let mut w = Village::new(params(), 4).unwrap();
    for _ in 0..100 {
        let plans = random_plans(&w, 4);
        w.settle(4, &plans).unwrap();
    }
    let (me, known) = (AgentId(3), w.clone());
    w.newcomer(me);
    w.audit().unwrap();
    assert!(w.villagers()[3].notes.is_empty());
    assert!(w.villagers().iter().all(|v| !v.notes.contains_key(&me)));
    w.borrow_reputation(&known, me);
    for (now, then) in w.villagers().iter().zip(known.villagers()) {
        assert_eq!(now.notes.get(&me), then.notes.get(&me));
    }
    assert!(w.villagers()[3].notes.is_empty());
}

/// 编号不透露供需：不同种子下同一编号的需求不同。
#[test]
fn identity_does_not_reveal_needs() {
    let targets = |seed| Village::new(params(), seed).unwrap().villagers()[0].target;
    let seen: std::collections::BTreeSet<u8> = (0..40).map(targets).collect();
    assert_eq!(seen.len(), 4);
}

/// 模拟玩家在任何局面都至少选得出一项，且照自己的原则行事。
#[test]
fn players_follow_their_rules() {
    type Player = fn(&View, &[u8], &Menu) -> u32;
    let players: [Player; 4] = [careful, agreeable, direct, refuser];
    let mut w = Village::new(params(), 6).unwrap();
    let mut offers = 0;
    for _ in 0..200 {
        for v in w.views(6) {
            for (i, player) in players.iter().enumerate() {
                let mut plan = Vec::new();
                while let Some(m) = w.menu(&v, &plan) {
                    let support = player(&v, &plan, &m);
                    let picked = m.options.iter().zip(0..).find(|(_, k)| support >> k & 1 == 1);
                    plan.push(picked.expect("规则没有给出选项").0.choice);
                }
                if v.visitors.is_empty() {
                    continue;
                }
                offers += 1;
                match i {
                    1 => assert!(plan[0] > 0),
                    2 if plan[0] > 0 => {
                        assert_eq!(v.visitors[usize::from(plan[0]) - 1].give, v.target);
                    }
                    3 => assert_eq!(plan[0], 0),
                    _ => {}
                }
            }
        }
        let plans = random_plans(&w, 6);
        w.settle(6, &plans).unwrap();
    }
    assert!(offers > 100);
}
